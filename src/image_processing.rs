use image::{DynamicImage, GenericImageView};
use tracing::{info, instrument};

#[derive(Debug, Eq, PartialEq, Default)]
pub enum ResizeIf {
    #[default]
    Always,
    IfWouldEnlarge,
    IfWouldShrink,
}

#[derive(Debug, Eq, PartialEq)]
pub struct ResizeArgs {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub longer_side: Option<u32>,
    pub shorter_side: Option<u32>,
    pub resize_if: ResizeIf,
    pub quantize_size: u32,
    pub ignore_aspect_ratio: bool,
}

impl Default for ResizeArgs {
    fn default() -> Self {
        Self {
            width: None,
            height: None,
            longer_side: None,
            shorter_side: None,
            resize_if: ResizeIf::Always,
            quantize_size: 1,
            ignore_aspect_ratio: false,
        }
    }
}

#[instrument(skip(img), fields(original_size = %format!("{}x{}", img.width(), img.height())))]
pub fn resize_image(img: &DynamicImage, ra: &ResizeArgs) -> Option<DynamicImage> {
    let orig_dimensions = img.dimensions();
    let (width, height) = orig_dimensions;
    let (target_width, target_height) = get_target_size(orig_dimensions, ra);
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
    Some(img.resize_exact(
        target_width,
        target_height,
        image::imageops::FilterType::Lanczos3,
    ))
}

fn resize_to_longer_shorter(width: u32, height: u32, target_size: u32, longer: bool) -> (u32, u32) {
    let is_width_longer = width > height;
    let scale_width = if longer {
        is_width_longer
    } else {
        !is_width_longer
    };

    if scale_width {
        let ratio = height as f32 / width as f32;
        (target_size, (target_size as f32 * ratio).round() as u32)
    } else {
        let ratio = width as f32 / height as f32;
        ((target_size as f32 * ratio).round() as u32, target_size)
    }
}

fn get_target_size(orig_dimensions: (u32, u32), ra: &ResizeArgs) -> (u32, u32) {
    let (width, height) = orig_dimensions;
    let (target_width, target_height) = {
        if let Some(longer_side) = ra.longer_side {
            resize_to_longer_shorter(width, height, longer_side, true)
        } else if let Some(shorter_side) = ra.shorter_side {
            resize_to_longer_shorter(width, height, shorter_side, false)
        } else if ra.ignore_aspect_ratio {
            (ra.width.unwrap_or(width), ra.height.unwrap_or(height))
        } else {
            match (ra.width, ra.height) {
                (Some(w), Some(h)) => {
                    // Scale to fit within bounds, preserving aspect ratio
                    let scale_x = w as f32 / width as f32;
                    let scale_y = h as f32 / height as f32;
                    let scale = scale_x.min(scale_y);
                    (
                        (width as f32 * scale).round() as u32,
                        (height as f32 * scale).round() as u32,
                    )
                }
                (Some(w), None) => {
                    let scale = w as f32 / width as f32;
                    (w, (height as f32 * scale).round() as u32)
                }
                (None, Some(h)) => {
                    let scale = h as f32 / height as f32;
                    ((width as f32 * scale).round() as u32, h)
                }
                (None, None) => (width, height),
            }
        }
    };

    if ra.quantize_size > 1 {
        let quantized_width = target_width.div_ceil(ra.quantize_size) * ra.quantize_size;
        let quantized_height = target_height.div_ceil(ra.quantize_size) * ra.quantize_size;
        if quantized_width != target_width || quantized_height != target_height {
            info!(
                "Quantizing: {}x{} -> {}x{}",
                target_width, target_height, quantized_width, quantized_height
            );
            return (quantized_width, quantized_height);
        }
    }
    (target_width, target_height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::generate_solid_color;

    #[test]
    fn test_resize_to_longer_shorter() {
        assert_eq!(resize_to_longer_shorter(400, 200, 100, true), (100, 50));
        assert_eq!(resize_to_longer_shorter(200, 400, 100, true), (50, 100));
        assert_eq!(resize_to_longer_shorter(400, 200, 100, false), (200, 100));
        assert_eq!(resize_to_longer_shorter(200, 400, 100, false), (100, 200));
    }

    #[test]
    fn test_get_target_size_longer_side() {
        let ra = ResizeArgs {
            longer_side: Some(100),
            ..Default::default()
        };
        assert_eq!(get_target_size((400, 200), &ra), (100, 50));
        assert_eq!(get_target_size((200, 400), &ra), (50, 100));
    }

    #[test]
    fn test_get_target_size_shorter_side() {
        let ra = ResizeArgs {
            shorter_side: Some(100),
            ..Default::default()
        };
        assert_eq!(get_target_size((400, 200), &ra), (200, 100));
        assert_eq!(get_target_size((200, 400), &ra), (100, 200));
    }

    #[test]
    fn test_get_target_size_width_only() {
        let ra = ResizeArgs {
            width: Some(100),
            ..Default::default()
        };
        assert_eq!(get_target_size((400, 200), &ra), (100, 50));
        assert_eq!(get_target_size((200, 400), &ra), (100, 200));
    }

    #[test]
    fn test_get_target_size_height_only() {
        let ra = ResizeArgs {
            height: Some(100),
            ..Default::default()
        };
        assert_eq!(get_target_size((400, 200), &ra), (200, 100));
        assert_eq!(get_target_size((200, 400), &ra), (50, 100));
    }

    #[test]
    fn test_get_target_size_fit_within_bounds() {
        let ra = ResizeArgs {
            width: Some(100),
            height: Some(100),
            ..Default::default()
        };
        // Wide image: constrained by width
        assert_eq!(get_target_size((400, 200), &ra), (100, 50));
        // Tall image: constrained by height
        assert_eq!(get_target_size((200, 400), &ra), (50, 100));
        // Square image: scales to bounds
        assert_eq!(get_target_size((400, 400), &ra), (100, 100));
    }

    #[test]
    fn test_get_target_size_ignore_aspect_ratio() {
        let ra = ResizeArgs {
            width: Some(100),
            height: Some(200),
            ignore_aspect_ratio: true,
            ..Default::default()
        };
        assert_eq!(get_target_size((400, 200), &ra), (100, 200));
        assert_eq!(get_target_size((200, 400), &ra), (100, 200));
    }

    #[test]
    fn test_get_target_size_quantize() {
        let ra = ResizeArgs {
            width: Some(105),
            quantize_size: 16,
            ..Default::default()
        };
        // 105x52.5 -> 105x53 -> quantized to 112x64
        assert_eq!(get_target_size((400, 200), &ra), (112, 64));
    }

    #[test]
    fn test_get_target_size_no_change() {
        let ra = ResizeArgs::default();
        assert_eq!(get_target_size((400, 200), &ra), (400, 200));
    }

    #[test]
    fn test_resize_specific_dimensions() {
        let img = generate_solid_color(100, 200, [128, 128, 128]);

        let args = ResizeArgs {
            width: Some(50),
            height: Some(100),
            ..ResizeArgs::default()
        };

        let resized = resize_image(&img, &args).unwrap();
        assert_eq!(resized.dimensions(), (50, 100));
    }
}
