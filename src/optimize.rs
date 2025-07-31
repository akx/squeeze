use anyhow::Result;
use image::DynamicImage;
use rayon::prelude::*;
use std::fmt::Display;
use tracing::{Level, debug, info, instrument, span};

use crate::ImageFormat;
use crate::encoding::{DitherMode, decode_image, encode_image, encode_png};
use crate::png_read::PngChunk;

#[derive(Clone)]
pub struct CompressedVersion {
    pub quality: u8,
    pub similarity: Option<f64>,
    pub compressed_data: Vec<u8>,
    pub params: String,
}

pub struct CompressedVersionAndAlgorithm {
    pub compressed_version: CompressedVersion,
    pub algorithm: String,
}

impl Display for CompressedVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "quality={}, size={}",
            self.quality,
            self.compressed_data.len()
        )?;
        if self.similarity.is_some() {
            write!(f, ", similarity={}", self.similarity.unwrap())?;
        }
        if !self.params.is_empty() {
            write!(f, ", params={}", self.params)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct OptimizeArgs {
    pub quality: Option<u8>,
    pub min_similarity: Option<f64>,
    pub min_sharpen: f32,
    pub max_sharpen: f32,
    pub max_size: Option<usize>,
    pub format: ImageFormat,
    pub png_chunks: Option<Vec<PngChunk>>,
    pub png_colors: Option<u16>,
    pub png_dither: bool,
}

#[instrument(skip(img), fields(similarity = %optimize_args.min_similarity.unwrap_or(0.0), min_sharpen = %optimize_args.min_sharpen, max_sharpen = %optimize_args.max_sharpen))]
pub fn find_best_sharpened_quality(
    img: &DynamicImage,
    optimize_args: &OptimizeArgs,
) -> Result<Option<CompressedVersion>> {
    let target_similarity = optimize_args.min_similarity.unwrap();
    let min_sharpen_10x = (optimize_args.min_sharpen * 10.0).round() as u32;
    let max_sharpen_10x = (optimize_args.max_sharpen * 10.0).round() as u32;
    info!(
        "Testing {} sharpening levels from {} to {}",
        max_sharpen_10x - min_sharpen_10x + 1,
        optimize_args.min_sharpen,
        optimize_args.max_sharpen
    );

    let records: Vec<CompressedVersion> = (min_sharpen_10x..=max_sharpen_10x)
        .into_par_iter()
        .map(|strength_10x| {
            let strength = strength_10x as f32 / 10.0;
            let sharpened_img = img.unsharpen(strength, 1);
            let params = format!("sharpen={strength}");
            let sharpen_args = OptimizeArgs {
                quality: optimize_args.quality,
                min_similarity: Some(target_similarity),
                min_sharpen: optimize_args.min_sharpen,
                max_sharpen: optimize_args.max_sharpen,
                max_size: optimize_args.max_size,
                format: optimize_args.format,
                png_chunks: optimize_args.png_chunks.clone(),
                png_colors: optimize_args.png_colors,
                png_dither: optimize_args.png_dither,
            };
            find_best_quality(&sharpened_img, &sharpen_args, &params)
        })
        .filter_map(|res| res.ok())
        .flatten()
        .collect();

    if records.is_empty() {
        return Ok(None);
    }

    let min_size = records
        .iter()
        .map(|r| r.compressed_data.len())
        .min()
        .unwrap_or(usize::MAX);

    let best_in_class: Vec<CompressedVersion> = records
        .into_iter()
        .filter(|r| r.compressed_data.len() <= (min_size as f64 * 1.1) as usize)
        .collect();

    for rec in &best_in_class {
        debug!("Candidate: {rec}");
    }
    info!(
        "Found {} candidates within 10% of minimum size",
        best_in_class.len()
    );

    Ok(best_in_class.into_iter().max_by(|a, b| {
        a.similarity
            .unwrap()
            .partial_cmp(&b.similarity.unwrap())
            .unwrap()
    }))
}

#[instrument(skip(img, optimize_args), fields(similarity = ?optimize_args.min_similarity, max_size = ?optimize_args.max_size, params = %params))]
pub fn find_best_quality(
    img: &DynamicImage,
    optimize_args: &OptimizeArgs,
    params: &str,
) -> Result<Option<CompressedVersion>> {
    // Try with a likely range first
    if let Some(res) = _find_best_quality_inner(img, optimize_args, params, 50, 99)? {
        return Ok(Some(res));
    }
    info!("No suitable quality found in initial range, trying wider range 1-51");
    _find_best_quality_inner(img, optimize_args, params, 1, 51)
}

fn _find_best_quality_inner(
    img: &DynamicImage,
    optimize_args: &OptimizeArgs,
    params: &str,
    initial_low: i32,
    initial_high: i32,
) -> Result<Option<CompressedVersion>> {
    let mut low = initial_low;
    let mut high = initial_high;
    let mut best: Option<CompressedVersion> = None;

    let orig_rgb8 = img.to_rgb8();

    while low <= high {
        let mid = low + (high - low) / 2;
        if mid == 0 {
            break;
        }
        let compressed_data = encode_image(img, mid as u8, optimize_args.format)?;
        if let Some(max_size) = optimize_args.max_size {
            if compressed_data.len() > max_size {
                high = mid - 1;
                continue;
            }
        }
        let _span =
            span!(Level::DEBUG, "similarity_check", quality = %mid, params = %params).entered();
        let similarity_score = image_compare::rgb_hybrid_compare(
            &orig_rgb8,
            &decode_image(&compressed_data, optimize_args.format)?.to_rgb8(),
        )?
        .score;
        debug!(
            "Quality {}: size={}, similarity={:.4}",
            mid,
            compressed_data.len(),
            similarity_score
        );
        let rec = CompressedVersion {
            quality: mid as u8,
            compressed_data,
            similarity: Some(similarity_score),
            params: params.to_string(),
        };
        if let Some(target_similarity) = optimize_args.min_similarity {
            if rec.similarity.unwrap() > target_similarity {
                best = Some(rec);
                high = mid - 1;
            } else {
                low = mid + 1;
            }
        } else {
            best = Some(rec);
            low = mid + 1;
        }
    }
    Ok(best)
}

#[instrument(skip(resized_img))]
pub fn optimize(
    resized_img: &DynamicImage,
    optimize_args: &OptimizeArgs,
) -> Result<CompressedVersionAndAlgorithm> {
    // Handle PNG separately since it's lossless
    if matches!(optimize_args.format, ImageFormat::Png) {
        let dither_mode = if optimize_args.png_dither {
            DitherMode::FloydSteinberg
        } else {
            DitherMode::None
        };
        let compressed_data = encode_png(
            resized_img,
            optimize_args.png_colors,
            dither_mode,
            optimize_args.png_chunks.as_deref(),
        )?;
        let params = if let Some(colors) = optimize_args.png_colors {
            match dither_mode {
                DitherMode::FloydSteinberg => {
                    format!("quantized to {colors} colors with dithering")
                }
                DitherMode::None => format!("quantized to {colors} colors without dithering"),
            }
        } else {
            String::from("lossless")
        };
        let compressed_version = CompressedVersion {
            compressed_data,
            similarity: None,
            quality: 0, // Quality is not applicable for PNG
            params,
        };
        return Ok(CompressedVersionAndAlgorithm {
            algorithm: "PNG encoding".to_string(),
            compressed_version,
        });
    }
    if let Some(min_similarity) = optimize_args.min_similarity {
        let (algorithm, compressed_version) =
            if optimize_args.min_sharpen < optimize_args.max_sharpen {
                (
                    format!("best with similarity >= {min_similarity}"),
                    find_best_sharpened_quality(resized_img, optimize_args)?,
                )
            } else {
                (
                    format!("smallest with similarity >= {min_similarity}"),
                    find_best_quality(resized_img, optimize_args, "")?,
                )
            };
        if let Some(compressed_version) = compressed_version {
            let algorithm = if let Some(max_size) = optimize_args.max_size {
                format!("{algorithm} and max size {max_size}")
            } else {
                algorithm
            };
            return Ok(CompressedVersionAndAlgorithm {
                algorithm,
                compressed_version,
            });
        }
        anyhow::bail!("No suitable quality found for target similarity {min_similarity}");
    }
    if let Some(max_size) = optimize_args.max_size {
        let compressed_version = find_best_quality(resized_img, optimize_args, "")?;
        if let Some(compressed_version) = compressed_version {
            return Ok(CompressedVersionAndAlgorithm {
                algorithm: format!("find with max size {max_size}"),
                compressed_version,
            });
        }
        anyhow::bail!(
            "No suitable quality found for target size {}",
            optimize_args.max_size.unwrap()
        );
    }
    let compressed_data = encode_image(
        resized_img,
        optimize_args.quality.unwrap_or(90),
        optimize_args.format,
    )?;
    let compressed_version = CompressedVersion {
        compressed_data,
        similarity: None,
        quality: optimize_args.quality.unwrap_or(90),
        params: String::from(""),
    };
    Ok(CompressedVersionAndAlgorithm {
        algorithm: format!(
            "{} with quality {}",
            optimize_args.format, compressed_version.quality
        ),
        compressed_version,
    })
}
