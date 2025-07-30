use crate::image_processing::{ResizeArgs, resize_image};
use crate::optimize::OptimizeArgs;
use anyhow::Result;
use clap::Parser;
use image::{GenericImageView, open};
use std::path::PathBuf;
use tracing::{info, instrument};
use tracing_subscriber::prelude::*;

mod cli;
mod encoding;
mod image_processing;
mod optimize;

#[derive(Debug, Clone, Copy)]
pub enum OutputFormat {
    Jpeg,
    Webp,
}

impl OutputFormat {
    pub fn from_path(path: &std::path::Path) -> Option<Self> {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase());
        match ext.as_deref() {
            Some("jpg") | Some("jpeg") => Some(OutputFormat::Jpeg),
            Some("webp") => Some(OutputFormat::Webp),
            _ => None,
        }
    }
}

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
pub struct Cli {
    /// Input image file
    #[arg(short, long)]
    pub input: PathBuf,

    /// Output image file
    #[arg(short, long)]
    pub output: PathBuf,

    /// Target width
    #[arg(long)]
    pub width: Option<u32>,

    /// Target height
    #[arg(long)]
    pub height: Option<u32>,

    /// Target length for the longer side
    #[arg(long)]
    pub longer_side: Option<u32>,

    /// JPEG quality (1-100)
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
    #[arg(long)]
    pub max_size: Option<usize>,

    /// Enable debug logging with performance tracing
    #[arg(long)]
    pub debug: bool,
}

#[instrument]
fn main() -> Result<()> {
    let cli = Cli::parse();

    // Initialize tracing subscriber based on debug flag
    if cli.debug {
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

    let original_size = std::fs::metadata(&cli.input)?.len();
    let img = open(&cli.input)?;
    let (width, height) = img.dimensions();
    if cli.debug {
        info!("Loading image from {:?}", cli.input);
        info!(
            "Original image: {}x{} pixels, {} bytes",
            width, height, original_size
        );
    }
    let ra = ResizeArgs {
        width: cli.width,
        height: cli.height,
        longer_side: cli.longer_side,
    };
    let resized_img = if ra.is_some() {
        if cli.debug {
            info!("Resizing image with parameters: {:?}", ra);
        }
        resize_image(&img, ra)
    } else {
        if cli.debug {
            info!("No resize needed");
        }
        img
    };
    let (target_width, target_height) = resized_img.dimensions();
    if cli.debug {
        info!("Target dimensions: {}x{}", target_width, target_height);
    }

    let output_format =
        OutputFormat::from_path(&cli.output).ok_or(anyhow::anyhow!("Invalid output format"))?;

    let optimize_args = OptimizeArgs {
        quality: cli.quality,
        min_similarity: cli.min_similarity,
        min_sharpen: cli.min_sharpen,
        max_sharpen: cli.max_sharpen,
        max_size: cli.max_size,
        format: output_format,
    };

    if cli.debug {
        info!("Starting optimization with args: {:?}", optimize_args);
    }
    let algo_and_cv = optimize::optimize(&resized_img, &optimize_args)?;
    let cv = algo_and_cv.compressed_version;
    if cli.debug {
        info!("Writing output to {:?}", cli.output);
    }
    std::fs::write(&cli.output, &cv.compressed_data)?;
    let new_size = std::fs::metadata(&cli.output)?.len();
    let new_size_percentage = (new_size as f64 / original_size as f64) * 100.0;
    println!("{}: {}", algo_and_cv.algorithm, cv);
    println!("Dimensions: {width}x{height} -> {target_width}x{target_height}");
    println!("Size: {original_size} bytes -> {new_size} bytes ({new_size_percentage:.2}%)");

    Ok(())
}
