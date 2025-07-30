use crate::image_processing::{ResizeArgs, resize_image};
use crate::optimize::OptimizeArgs;
use anyhow::{Context, Result};
use clap::{Args, Parser};
use humansize::{DECIMAL, format_size};
use image::{DynamicImage, GenericImageView, ImageBuffer, open};
use parse_size::parse_size;
use std::fmt::Display;
use std::path::PathBuf;
use tracing::{info, instrument};
use tracing_subscriber::prelude::*;

#[cfg(feature = "clipboard")]
use arboard::Clipboard;

mod cli;
mod encoding;
mod image_processing;
mod optimize;
mod png_read;

#[derive(Debug, Clone, Copy)]
pub enum ImageFormat {
    Jpeg,
    Webp,
    Png,
}

impl Display for ImageFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageFormat::Jpeg => write!(f, "JPEG"),
            ImageFormat::Webp => write!(f, "WEBP"),
            ImageFormat::Png => write!(f, "PNG"),
        }
    }
}

impl ImageFormat {
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase());
        match ext.as_deref() {
            Some("jpg") | Some("jpeg") => Some(ImageFormat::Jpeg),
            Some("webp") => Some(ImageFormat::Webp),
            Some("png") => Some(ImageFormat::Png),
            _ => None,
        }
    }
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct InputArgs {
    /// Input image file
    #[arg(short = 'i', long = "input", conflicts_with = "clipboard")]
    pub file: Option<PathBuf>,

    /// Input from clipboard (if no input file is provided)
    #[arg(long, conflicts_with = "file")]
    pub clipboard: bool,
}

fn parse_size_s(s: &str) -> Result<u64, String> {
    parse_size(s).map_err(|e| e.to_string())
}

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
pub struct Cli {
    #[clap(flatten)]
    input: InputArgs,

    /// Output image file
    #[arg(short, long)]
    pub output: PathBuf,

    /// Allow overwriting existing output file
    #[arg(long, default_value_t = false)]
    pub overwrite: bool,

    /// Target width
    #[arg(long, conflicts_with = "longer_side")]
    pub width: Option<u32>,

    /// Target height
    #[arg(long, conflicts_with = "longer_side")]
    pub height: Option<u32>,

    /// Target length for the longer side
    #[arg(long, visible_aliases = &["larger-side", "max-side", "longer-size"])]
    pub longer_side: Option<u32>,

    /// Quantize size to be divisible by this value
    #[arg(long, default_value_t = 1)]
    pub quantize_size: u32,

    /// Only resize if would shrink the image from original
    #[arg(long, default_value_t = false, conflicts_with = "only_enlarge")]
    pub only_shrink: bool,

    /// Only resize if would enlarge the image from original
    #[arg(long, default_value_t = false, conflicts_with = "only_shrink")]
    pub only_enlarge: bool,

    /// JPEG/WEBP quality (1-100)
    #[arg(long)]
    pub quality: Option<u8>,

    /// Minimum similarity value
    #[arg(long)]
    pub min_similarity: Option<f64>,

    /// Minimum sharpening strength (requires --min-similarity)
    #[arg(long, default_value_t = 0f32, requires = "min_similarity")]
    pub min_sharpen: f32,

    /// Maximum sharpening strength (requires --min-similarity)
    #[arg(long, default_value_t = 0f32, requires = "min_similarity")]
    pub max_sharpen: f32,

    /// Maximum output file size in bytes
    #[arg(long, value_parser=parse_size_s)]
    pub max_size: Option<u64>,

    /// Be somewhat verbose.
    #[arg(long, conflicts_with = "debug")]
    pub verbose: bool,

    /// Enable debug logging with performance tracing
    #[arg(long)]
    pub debug: bool,

    /// Number of colors for PNG quantization (2-256)
    #[arg(long)]
    pub png_colors: Option<u16>,

    /// Dither when reducing colors
    #[arg(long, default_value_t = false)]
    pub png_dither: bool,

    /// Refuse to save if output would be larger than original
    #[arg(long, default_value_t = false)]
    pub refuse_larger: bool,
}

struct InputInfo {
    input_name: String,
    original_size: u64,
    image: DynamicImage,
    png_chunks: Option<Vec<png_read::PngChunk>>,
}

fn read_input(ii: &InputArgs, is_png_output: bool) -> Result<InputInfo> {
    if let Some(input) = &ii.file {
        let input_format =
            ImageFormat::from_path(input).ok_or(anyhow::anyhow!("Invalid input format"))?;
        let original_size = std::fs::metadata(input)?.len();
        let image = open(input)?;
        let png_chunks = if is_png_output {
            if matches!(input_format, ImageFormat::Png) {
                let mut reader = std::fs::File::open(input)?;
                let chunks = png_read::parse_png_chunks(&mut reader)?;
                drop(reader);
                let chunk_names = chunks
                    .iter()
                    .map(|c| String::from_utf8_lossy(&c.chunk_type.0))
                    .collect::<Vec<_>>();
                info!(
                    "Found {} PNG chunks to preserve: {:?}",
                    chunks.len(),
                    chunk_names
                );
                Some(chunks)
            } else {
                None
            }
        } else {
            None
        };
        return Ok(InputInfo {
            input_name: input.to_string_lossy().to_string(),
            original_size,
            image,
            png_chunks,
        });
    }
    #[cfg(feature = "clipboard")]
    if ii.clipboard {
        let mut clipboard = Clipboard::new()?;
        let image = clipboard.get_image()?;
        let original_size = image.bytes.len() as u64;
        let image = ImageBuffer::from_raw(
            image.width.try_into()?,
            image.height.try_into()?,
            image.bytes.into_owned(),
        )
        .ok_or_else(|| anyhow::anyhow!("Image can't be empty"))?;
        let image = DynamicImage::ImageRgba8(image);
        return Ok(InputInfo {
            input_name: "(clipboard)".to_string(),
            original_size,
            image,
            png_chunks: None,
        });
    }
    anyhow::bail!("No input option provided");
}

#[instrument]
fn main() -> Result<()> {
    let cli = Cli::parse();

    if cli.verbose {
        // Configure basic logging
        tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .init();
        info!("Starting squeeze image processor (verbose mode)");
    } else if cli.debug {
        tracing_subscriber::registry()
            .with(
                tracing_tree::HierarchicalLayer::new(2)
                    .with_bracketed_fields(true)
                    .with_timer(tracing_tree::time::Uptime::default())
                    .with_verbose_exit(false)
                    .with_verbose_entry(true),
            )
            .with(
                tracing_subscriber::EnvFilter::from_default_env()
                    .add_directive("squeeze=debug".parse()?),
            )
            .init();
        info!("Starting squeeze image processor (debug mode)");
    }

    if cli.output.exists() && !cli.overwrite {
        println!(
            "Output file {} already exists, skipping",
            cli.output.display()
        );
        return Ok(());
    }

    let output_format =
        ImageFormat::from_path(&cli.output).ok_or(anyhow::anyhow!("Invalid output format"))?;

    let is_png_output = matches!(output_format, ImageFormat::Png);
    if is_png_output {
        if cli.max_size.is_some() {
            anyhow::bail!("Maximum size (--max-size) cannot be used with PNG output");
        }
        if cli.quality.is_some() {
            anyhow::bail!("JPEG quality (--quality) cannot be used with PNG output");
        }
        if cli.min_similarity.is_some() {
            anyhow::bail!("Minimum similarity (--min-similarity) cannot be used with PNG output");
        }
        if cli.min_sharpen != 0.0 || cli.max_sharpen != 0.0 {
            anyhow::bail!(
                "Sharpening options (--min-sharpen, --max-sharpen) cannot be used with PNG output"
            );
        }
        if cli.png_dither && cli.png_colors.is_none() {
            anyhow::bail!("Dithering (--png-dither) requires --png-colors to be set");
        }
    } else if cli.png_colors.is_some() {
        anyhow::bail!("PNG color quantization (--png-colors) can only be used with PNG output");
    }
    let InputInfo {
        png_chunks,
        original_size,
        image: img,
        input_name,
    } = read_input(&cli.input, is_png_output)?;
    let (width, height) = img.dimensions();
    println!(
        "Processing image: {input_name} ({width}×{height}, {}) → {}",
        format_size(original_size, DECIMAL),
        cli.output.display()
    );
    let ra = ResizeArgs {
        width: cli.width,
        height: cli.height,
        longer_side: cli.longer_side,
        quantize_size: cli.quantize_size,
        resize_if: if cli.only_enlarge {
            image_processing::ResizeIf::IfWouldEnlarge
        } else if cli.only_shrink {
            image_processing::ResizeIf::IfWouldShrink
        } else {
            image_processing::ResizeIf::Always
        },
    };
    let resized_img = if ra.is_some() {
        match resize_image(&img, ra) {
            Some(resized) => {
                drop(img);
                resized
            }
            None => img,
        }
    } else {
        img
    };
    let (target_width, target_height) = resized_img.dimensions();
    let optimize_args = OptimizeArgs {
        quality: cli.quality,
        min_similarity: cli.min_similarity,
        min_sharpen: cli.min_sharpen,
        max_sharpen: cli.max_sharpen,
        max_size: cli.max_size,
        format: output_format,
        png_chunks,
        png_colors: cli.png_colors,
        png_dither: cli.png_dither,
    };
    let algo_and_cv = optimize::optimize(&resized_img, &optimize_args)
        .with_context(|| format!("{input_name} failed optimization"))?;
    drop(resized_img);
    let cv = algo_and_cv.compressed_version;
    let new_size = cv.compressed_data.len() as u64;

    // Check if output would be larger than original
    if cli.refuse_larger && new_size > original_size {
        println!(
            "Refusing to save: output would be {} (larger than original {})",
            format_size(new_size, DECIMAL),
            format_size(original_size, DECIMAL)
        );
        return Ok(());
    }

    std::fs::write(&cli.output, &cv.compressed_data)?;
    let new_size_percentage = (new_size as f64 / original_size as f64) * 100.0;
    println!("{}: {}", algo_and_cv.algorithm, cv);
    if width != target_width || height != target_height {
        println!("Resized: {width}×{height} → {target_width}×{target_height}");
    }
    println!(
        "Size: {} → {} ({new_size_percentage:.2}%)",
        format_size(original_size, DECIMAL),
        format_size(new_size, DECIMAL),
    );

    Ok(())
}
