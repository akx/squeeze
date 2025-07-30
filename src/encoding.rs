use anyhow::Result;
use image::DynamicImage;
use tracing::{debug, instrument};
use mozjpeg::{ColorSpace, Compress, Decompress};
use webp::{Encoder, Decoder};
use crate::OutputFormat;

// JPEG functions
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
    let img_buffer =
        image::ImageBuffer::from_raw(d.width() as u32, d.height() as u32, pixels).unwrap();
    Ok(DynamicImage::ImageRgb8(img_buffer))
}

// WebP functions
#[instrument(skip(img), fields(dimensions = %format!("{}x{}", img.width(), img.height()), quality = %quality))]
pub fn webp_into_memory(img: &DynamicImage, quality: f32) -> Result<Vec<u8>> {
    let rgb_img = img.to_rgb8();
    let encoder = Encoder::from_rgb(&rgb_img, img.width(), img.height());
    let encoded = encoder.encode(quality);
    debug!("Compressed to {} bytes", encoded.len());
    Ok(encoded.to_vec())
}

pub fn webp_from_memory(data: &[u8]) -> Result<DynamicImage> {
    let decoder = Decoder::new(data);
    let decoded = decoder.decode().ok_or_else(|| anyhow::anyhow!("Failed to decode WebP"))?;
    
    let img_buffer = image::ImageBuffer::from_raw(
        decoded.width(),
        decoded.height(),
        decoded.to_owned(),
    ).ok_or_else(|| anyhow::anyhow!("Failed to create image buffer from WebP data"))?;
    
    Ok(DynamicImage::ImageRgb8(img_buffer))
}

// Unified encoding/decoding functions
pub fn encode_image(img: &DynamicImage, quality: u8, format: OutputFormat) -> Result<Vec<u8>> {
    match format {
        OutputFormat::Jpeg => jpeg_into_memory(img, quality),
        OutputFormat::Webp => webp_into_memory(img, quality as f32),
    }
}

pub fn decode_image(data: &[u8], format: OutputFormat) -> Result<DynamicImage> {
    match format {
        OutputFormat::Jpeg => jpeg_from_memory(data),
        OutputFormat::Webp => webp_from_memory(data),
    }
}