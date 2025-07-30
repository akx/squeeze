use image::{DynamicImage, GenericImageView};
use tracing::{info, instrument};

#[derive(Debug)]
pub struct ResizeArgs {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub longer_side: Option<u32>,
}

impl ResizeArgs {
    pub fn is_some(&self) -> bool {
        self.width.is_some() || self.height.is_some() || self.longer_side.is_some()
    }
}

#[instrument(skip(img), fields(original_size = %format!("{}x{}", img.width(), img.height())))]
pub fn resize_image(img: &DynamicImage, ra: ResizeArgs) -> DynamicImage {
    let (width, height) = img.dimensions();
    let (target_width, target_height) = if let Some(longer_side) = ra.longer_side {
        info!("Resizing to longer side: {}", longer_side);
        if width > height {
            let ratio = height as f32 / width as f32;
            (longer_side, (longer_side as f32 * ratio) as u32)
        } else {
            let ratio = width as f32 / height as f32;
            ((longer_side as f32 * ratio) as u32, longer_side)
        }
    } else {
        let target = (ra.width.unwrap_or(width), ra.height.unwrap_or(height));
        info!("Resizing to specific dimensions: {}x{}", target.0, target.1);
        target
    };
    info!("Resize: {}x{} -> {}x{}", width, height, target_width, target_height);
    img.resize(
        target_width,
        target_height,
        image::imageops::FilterType::Lanczos3,
    )
}
