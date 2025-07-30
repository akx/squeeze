use image::{DynamicImage, Rgb, RgbImage};
use rand::prelude::*;

pub fn generate_xor_pattern(width: u32, height: u32) -> DynamicImage {
    let mut img = RgbImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            let value = ((x ^ y) % 256) as u8;
            img.put_pixel(x, y, Rgb([value, value, value]));
        }
    }

    DynamicImage::ImageRgb8(img)
}

pub fn generate_gradient(width: u32, height: u32) -> DynamicImage {
    let mut img = RgbImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            let r = ((x as f32 / width as f32) * 255.0) as u8;
            let g = ((y as f32 / height as f32) * 255.0) as u8;
            let b = (((x + y) as f32 / (width + height) as f32) * 255.0) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }

    DynamicImage::ImageRgb8(img)
}

pub fn generate_noisy_gradient(width: u32, height: u32, noise_level: f32) -> DynamicImage {
    let mut img = RgbImage::new(width, height);
    let mut rng = StdRng::seed_from_u64(42); // Fixed seed for reproducible tests

    for y in 0..height {
        for x in 0..width {
            let base_r = ((x as f32 / width as f32) * 255.0) as u8;
            let base_g = ((y as f32 / height as f32) * 255.0) as u8;
            let base_b = (((x + y) as f32 / (width + height) as f32) * 255.0) as u8;

            let noise = (rng.random::<f32>() - 0.5) * 2.0 * noise_level * 255.0;

            let r = (base_r as f32 + noise).clamp(0.0, 255.0) as u8;
            let g = (base_g as f32 + noise).clamp(0.0, 255.0) as u8;
            let b = (base_b as f32 + noise).clamp(0.0, 255.0) as u8;

            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }

    DynamicImage::ImageRgb8(img)
}

pub fn generate_checkerboard(width: u32, height: u32, square_size: u32) -> DynamicImage {
    let mut img = RgbImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            let checker_x = (x / square_size) % 2;
            let checker_y = (y / square_size) % 2;
            let color = if (checker_x + checker_y) % 2 == 0 {
                255
            } else {
                0
            };
            img.put_pixel(x, y, Rgb([color, color, color]));
        }
    }

    DynamicImage::ImageRgb8(img)
}

pub fn generate_solid_color(width: u32, height: u32, color: [u8; 3]) -> DynamicImage {
    let mut img = RgbImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            img.put_pixel(x, y, Rgb(color));
        }
    }

    DynamicImage::ImageRgb8(img)
}
