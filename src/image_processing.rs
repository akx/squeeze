use image::{DynamicImage, GenericImageView};
use tracing::{info, instrument};

#[derive(Debug)]
pub enum ResizeIf {
    Always,
    IfWouldEnlarge,
    IfWouldShrink,
}

#[derive(Debug)]
pub struct ResizeArgs {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub longer_side: Option<u32>,
    pub resize_if: ResizeIf,
}

impl ResizeArgs {
    pub fn is_some(&self) -> bool {
        self.width.is_some() || self.height.is_some() || self.longer_side.is_some()
    }
}

#[instrument(skip(img), fields(original_size = %format!("{}x{}", img.width(), img.height())))]
pub fn resize_image(img: &DynamicImage, ra: ResizeArgs) -> Option<DynamicImage> {
    let (width, height) = img.dimensions();
    let (target_width, target_height) = if let Some(longer_side) = ra.longer_side {
        if width > height {
            let ratio = height as f32 / width as f32;
            (longer_side, (longer_side as f32 * ratio) as u32)
        } else {
            let ratio = width as f32 / height as f32;
            ((longer_side as f32 * ratio) as u32, longer_side)
        }
    } else {
        (ra.width.unwrap_or(width), ra.height.unwrap_or(height))
    };
    let source_size = width * height;
    let target_size = target_width * target_height;
    if matches!(ra.resize_if, ResizeIf::IfWouldEnlarge) && (target_size < source_size) {
        info!(
            "only-if-would-enlarge: doing nothing as target {}x{} is smaller than original {}x{}",
            target_width, target_height, width, height
        );
        return None;
    }
    if matches!(ra.resize_if, ResizeIf::IfWouldShrink) && (target_size > source_size) {
        info!(
            "only-if-would-shrink: doing nothing as target {}x{} is larger than original {}x{}",
            target_width, target_height, width, height
        );
        return None;
    }

    info!(
        "Resize: {}x{} -> {}x{}",
        width, height, target_width, target_height
    );
    Some(img.resize(
        target_width,
        target_height,
        image::imageops::FilterType::Lanczos3,
    ))
}
