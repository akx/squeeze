use crate::ImageFormat;
use crate::png_read::PngChunk;
use anyhow::{Context, Result};
use color_quant::NeuQuant;
use image::DynamicImage;
use image::imageops::{dither, index_colors};
use mozjpeg::{ColorSpace, Compress, Decompress};
use png::{Compression, Encoder as PngEncoder, Writer};
use tracing::{Level, debug, instrument, span};
use webp::{Decoder, Encoder};

#[instrument(skip(img), fields(dimensions = %format!("{}x{}", img.width(), img.height()), quality = %quality))]
pub fn jpeg_into_memory(img: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut comp = Compress::new(ColorSpace::JCS_RGB);
    comp.set_size(img.width() as usize, img.height() as usize);
    comp.set_quality(quality as f32);
    let mut comp = comp.start_compress(Vec::new())?;
    comp.write_scanlines(img.to_rgb8().as_raw())?;
    let writer = comp.finish()?;
    Ok(writer)
}

pub fn jpeg_from_memory(data: &[u8]) -> Result<DynamicImage> {
    let d = Decompress::new_mem(data)?;
    let mut d = d.rgb()?;
    let pixels = d.read_scanlines()?;
    let img_buffer = image::ImageBuffer::from_raw(d.width() as u32, d.height() as u32, pixels)
        .ok_or_else(|| anyhow::anyhow!("Failed to create image buffer from JPEG data"))?;
    Ok(DynamicImage::ImageRgb8(img_buffer))
}

// WebP functions
#[instrument(skip(img), fields(dimensions = %format!("{}x{}", img.width(), img.height()), quality = %quality))]
pub fn webp_into_memory(img: &DynamicImage, quality: f32) -> Result<Vec<u8>> {
    let owned;
    let img = match img {
        DynamicImage::ImageRgb8(_) | DynamicImage::ImageRgba8(_) => img,
        other if other.color().has_alpha() => {
            owned = DynamicImage::ImageRgba8(other.to_rgba8());
            &owned
        }
        other => {
            owned = DynamicImage::ImageRgb8(other.to_rgb8());
            &owned
        }
    };
    match Encoder::from_image(img) {
        Ok(encoder) => Ok(encoder.encode(quality).to_owned()),
        Err(e) => Err(anyhow::anyhow!("Failed to create WebP encoder: {}", e)),
    }
}

pub fn webp_from_memory(data: &[u8]) -> Result<DynamicImage> {
    let decoder = Decoder::new(data);
    let decoded = decoder.decode().context("Failed to decode image")?;
    Ok(decoded.to_image())
}

fn png_from_memory(data: &[u8]) -> Result<DynamicImage> {
    let img = image::load_from_memory(data).context("Failed to decode PNG image")?;
    Ok(img)
}

#[derive(Debug, Copy, Clone)]
pub enum DitherMode {
    None,
    FloydSteinberg,
}

pub fn encode_png(
    img: &DynamicImage,
    colors: Option<u16>,
    dither_mode: DitherMode,
    chunks: Option<&[PngChunk]>,
    use_oxipng: bool,
) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let width = img.width();
    let height = img.height();
    let mut encoder = PngEncoder::new(&mut output, width, height);

    encoder.set_compression(if use_oxipng {
        Compression::NoCompression
    } else {
        Compression::Fast
    });

    let (pre_chunks, post_chunks): (Vec<_>, Vec<_>) = chunks
        .unwrap_or_default()
        .iter()
        .partition(|c| c.before_idat);

    if let Some(colors) = colors {
        if !(2..=256).contains(&colors) {
            anyhow::bail!("Color count must be between 2 and 256, got {}", colors);
        }

        let rgba_img = img.to_rgba8();
        let pixels = rgba_img.as_raw();

        let quantizer = NeuQuant::new(10, colors as usize, pixels);
        let rgba_palette = quantizer.color_map_rgba();

        let mut rgb_palette = Vec::with_capacity(colors as usize * 3);
        let mut alpha_values = Vec::with_capacity(colors as usize);
        let mut has_transparency = false;

        for rgba in rgba_palette.chunks_exact(4) {
            rgb_palette.extend_from_slice(&[rgba[0], rgba[1], rgba[2]]);
            alpha_values.push(rgba[3]);
            if rgba[3] < 255 {
                has_transparency = true;
            }
        }

        let indexed_data = match dither_mode {
            DitherMode::None => index_colors(&rgba_img, &quantizer).into_raw(),
            DitherMode::FloydSteinberg => {
                let mut dithered_img = rgba_img.clone();
                dither(&mut dithered_img, &quantizer);
                index_colors(&dithered_img, &quantizer).into_raw()
            }
        };

        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(rgb_palette);

        if has_transparency {
            encoder.set_trns(alpha_values);
        }
        let mut writer = encoder.write_header()?;
        write_chunks(&mut writer, &pre_chunks)?;
        writer.write_image_data(&indexed_data)?;
        write_chunks(&mut writer, &post_chunks)?;
    } else {
        // TODO: PNG supports 16-bit channels natively; we could preserve Rgb16/Rgba16
        // inputs losslessly here instead of narrowing to 8-bit.
        match img {
            DynamicImage::ImageRgba8(_) => {
                encoder.set_color(png::ColorType::Rgba);
                encoder.set_depth(png::BitDepth::Eight);
                let mut writer = encoder.write_header()?;
                write_chunks(&mut writer, &pre_chunks)?;
                writer.write_image_data(img.to_rgba8().as_raw())?;
                write_chunks(&mut writer, &post_chunks)?;
            }
            _ => {
                encoder.set_color(png::ColorType::Rgb);
                encoder.set_depth(png::BitDepth::Eight);
                let mut writer = encoder.write_header()?;
                write_chunks(&mut writer, &pre_chunks)?;
                writer.write_image_data(img.to_rgb8().as_raw())?;
                write_chunks(&mut writer, &post_chunks)?;
            }
        }
    };

    if use_oxipng {
        let oxi_span = span!(Level::DEBUG, "oxipng_optimization").entered();
        let mut oxi_opt = oxipng::Options::max_compression();
        oxi_opt.force = true;
        oxi_opt.strip = oxipng::StripChunks::None;
        let oxi_output =
            oxipng::optimize_from_memory(&output, &oxi_opt).context("Failed to optimize PNG")?;
        drop(oxi_span);
        debug!("Oxipng: (png {} / oxi {})", output.len(), oxi_output.len());
        if oxi_output.len() < output.len() {
            return Ok(oxi_output);
        }
    }
    Ok(output)
}

fn write_chunks(writer: &mut Writer<&mut Vec<u8>>, chunks: &Vec<&PngChunk>) -> Result<()> {
    for chunk in chunks {
        debug!("Writing chunk {:?}", chunk);
        writer.write_chunk(chunk.chunk_type, &chunk.data)?;
    }
    Ok(())
}

pub fn encode_image(img: &DynamicImage, quality: u8, format: ImageFormat) -> Result<Vec<u8>> {
    match format {
        ImageFormat::Jpeg => jpeg_into_memory(img, quality),
        ImageFormat::Webp => webp_into_memory(img, quality as f32),
        ImageFormat::Png => unreachable!("This function shouldn't be called for PNGs"),
    }
}

pub fn decode_image(data: &[u8], format: ImageFormat) -> Result<DynamicImage> {
    match format {
        ImageFormat::Jpeg => jpeg_from_memory(data),
        ImageFormat::Webp => webp_from_memory(data),
        ImageFormat::Png => png_from_memory(data),
    }
}
