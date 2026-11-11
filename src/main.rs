use crate::image_processing::{ResizeArgs, resize_image};
use crate::optimize::OptimizeArgs;
use anyhow::{Context, Result};
use clap::{ArgGroup, Args, Parser, ValueEnum};
use humansize::{DECIMAL, format_size};
use image::{ColorType, DynamicImage, GenericImageView, ImageBuffer, open};
use parse_size::parse_size;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use tracing::{info, instrument};
use tracing_subscriber::prelude::*;

#[cfg(feature = "clipboard")]
use arboard::Clipboard;

mod encoding;
mod image_processing;
mod optimize;
mod png_read;

#[cfg(test)]
mod test_utils;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ImageFormat {
    #[value(alias = "jpg")]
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

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PrecisionLossPolicy {
    Allow,
    Warn,
    Forbid,
}

fn channel_bit_depth(color: ColorType) -> Result<u8> {
    // image::ColorType is #[non_exhaustive]; the wildcard is required by rustc.
    // We fail loudly on unknown variants so a future `image` crate upgrade
    // doesn't silently misclassify a new pixel format.
    match color {
        ColorType::L8 | ColorType::La8 | ColorType::Rgb8 | ColorType::Rgba8 => Ok(8),
        ColorType::L16 | ColorType::La16 | ColorType::Rgb16 | ColorType::Rgba16 => Ok(16),
        ColorType::Rgb32F | ColorType::Rgba32F => Ok(32),
        other => anyhow::bail!("Unsupported pixel format: {other:?}"),
    }
}

fn check_precision_loss(img: &DynamicImage, policy: PrecisionLossPolicy) -> Result<()> {
    let bits = channel_bit_depth(img.color())?;
    if bits != 8 {
        let msg = format!(
            "Input has {bits}-bit channels; will be narrowed to 8-bit for encoding (precision loss)."
        );
        match policy {
            PrecisionLossPolicy::Allow => {}
            PrecisionLossPolicy::Warn => eprintln!("Warning: {msg}"),
            PrecisionLossPolicy::Forbid => {
                anyhow::bail!("{msg} Pass --precision-loss=allow to proceed.")
            }
        }
    }
    Ok(())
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

    pub fn extension(&self) -> &'static str {
        match self {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
            ImageFormat::Png => "png",
        }
    }
}

#[derive(Debug, Args)]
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

#[derive(Debug, Parser)]
#[command(author, version, about, long_about = None)]
#[command(group(ArgGroup::new("output_target").required(true).args(["output", "output_format"])))]
pub struct Cli {
    #[clap(flatten)]
    input: InputArgs,

    /// Output image file
    #[arg(short, long)]
    pub output: Option<PathBuf>,

    /// Output format; output file name is derived from the input file name
    #[arg(short = 'O', long, value_enum, conflicts_with = "clipboard")]
    pub output_format: Option<ImageFormat>,

    /// Allow overwriting existing output file
    #[arg(long, short_alias = 'f', default_value_t = false)]
    pub overwrite: bool,

    /// Target width
    #[arg(long, conflicts_with_all = &["longer_side", "shorter_side"])]
    pub width: Option<u32>,

    /// Target height
    #[arg(long, conflicts_with_all = &["longer_side", "shorter_side"])]
    pub height: Option<u32>,

    /// Target length for the longer side
    #[arg(long, visible_aliases = &["larger-side", "max-side", "longer-size"])]
    pub longer_side: Option<u32>,

    /// Target length for the shorte side
    #[arg(long, visible_aliases = &["smaller-side", "min-side", "shorter-size"])]
    pub shorter_side: Option<u32>,

    /// Quantize size to be divisible by this value
    #[arg(long, default_value_t = 1)]
    pub quantize_size: u32,

    /// Only resize if would shrink the image from original
    #[arg(long, default_value_t = false, conflicts_with = "only_enlarge")]
    pub only_shrink: bool,

    /// Only resize if would enlarge the image from original
    #[arg(long, default_value_t = false, conflicts_with = "only_shrink")]
    pub only_enlarge: bool,

    /// Do not keep aspect ratio (when only --width or --height is specified)
    #[arg(long, default_value_t = false)]
    pub ignore_aspect: bool,

    /// Use slower but better optimizations (what exactly is implementation-defined)
    #[arg(long, default_value_t = false)]
    pub slow: bool,

    /// JPEG/WEBP quality (1-100)
    #[arg(long)]
    pub quality: Option<u8>,

    /// Minimum similarity value
    #[arg(long)]
    pub min_similarity: Option<f64>,

    /// Minimum sharpening strength (requires --min-similarity)
    #[arg(
        long,
        default_value_t = 0f32,
        hide_default_value = true,
        requires = "min_similarity"
    )]
    pub min_sharpen: f32,

    /// Maximum sharpening strength (requires --min-similarity)
    #[arg(
        long,
        default_value_t = 0f32,
        hide_default_value = true,
        requires = "min_similarity"
    )]
    pub max_sharpen: f32,

    /// Maximum output file size (bytes or with suffixes like K, M, G)
    #[arg(long, value_parser=parse_size_s)]
    pub max_size: Option<u64>,

    /// Refuse to save if output would be larger than original
    #[arg(long, default_value_t = false)]
    pub refuse_larger: bool,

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

    /// Policy for inputs that would be narrowed to 8-bit (e.g. 16-bit PNGs)
    #[arg(long, value_enum, default_value_t = PrecisionLossPolicy::Warn)]
    pub precision_loss: PrecisionLossPolicy,
}

struct InputInfo {
    input_name: String,
    original_size: u64,
    image: DynamicImage,
    png_chunks: Option<Vec<png_read::PngChunk>>,
}

fn read_input(ii: &InputArgs, read_png_chunks: bool) -> Result<InputInfo> {
    if let Some(input) = &ii.file {
        let input_format =
            ImageFormat::from_path(input).ok_or(anyhow::anyhow!("Invalid input format"))?;
        let original_size = std::fs::metadata(input)?.len();
        let image = open(input)?;
        let png_chunks = if read_png_chunks {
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

fn resolve_output_path(cli: &Cli) -> Result<PathBuf> {
    if let Some(output) = &cli.output {
        return Ok(output.clone());
    }
    if let Some(format) = cli.output_format {
        let input = cli
            .input
            .file
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("--output-format requires an input file"))?;
        return Ok(input.with_extension(format.extension()));
    }
    anyhow::bail!("No output option provided");
}

#[instrument]
fn process_image(cli: &Cli) -> Result<()> {
    let output = resolve_output_path(cli)?;
    let output: &Path = &output;
    if output.exists() && !cli.overwrite {
        println!("Output file {} already exists, skipping", output.display());
        return Ok(());
    }

    let output_format =
        ImageFormat::from_path(output).ok_or(anyhow::anyhow!("Invalid output format"))?;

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
        output.display()
    );
    check_precision_loss(&img, cli.precision_loss)?;
    let ra = ResizeArgs {
        width: cli.width,
        height: cli.height,
        longer_side: cli.longer_side,
        quantize_size: cli.quantize_size,
        shorter_side: cli.shorter_side,
        ignore_aspect_ratio: cli.ignore_aspect,
        resize_if: if cli.only_enlarge {
            image_processing::ResizeIf::IfWouldEnlarge
        } else if cli.only_shrink {
            image_processing::ResizeIf::IfWouldShrink
        } else {
            image_processing::ResizeIf::Always
        },
    };
    let resized_img = match resize_image(&img, &ra) {
        Some(resized) => {
            drop(img);
            resized
        }
        None => img,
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
        slow: cli.slow,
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

    std::fs::write(output, &cv.compressed_data)?;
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

fn maybe_configure_logging(cli: &Cli) -> Result<()> {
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
    Ok(())
}

#[instrument]
fn main() -> Result<()> {
    let cli = Cli::parse();
    maybe_configure_logging(&cli)?;
    process_image(&cli)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::generate_xor_pattern;
    use tempfile::tempdir;

    #[test]
    fn test_cli_xor_checkerboard_resize_with_similarity() {
        // Create temporary directory
        let temp_dir = tempdir().unwrap();
        let input_path = temp_dir.path().join("input.png");
        let output_path = temp_dir.path().join("output.jpg");

        // Generate 512x512 XOR pattern
        let img = generate_xor_pattern(512, 512);
        img.save(&input_path).unwrap();

        // Parse CLI from command-line string
        let cli = Cli::parse_from([
            "squeeze",
            "-i",
            input_path.to_str().unwrap(),
            "-o",
            output_path.to_str().unwrap(),
            "--width=300",
            "--height=250",
            "--ignore-aspect",
            "--max-size=150K",
            "--min-similarity=0.95",
        ]);

        // Process the image
        process_image(&cli).unwrap();

        // Verify output exists
        assert!(output_path.exists());

        // Verify output is a valid JPEG
        let output_img = image::open(&output_path).unwrap();
        assert_eq!(output_img.dimensions(), (300, 250));
        // Verify file size is reasonable (compressed)
        let output_size = std::fs::metadata(&output_path).unwrap().len();
        let input_size = std::fs::metadata(&input_path).unwrap().len();
        assert!(output_size < input_size);
    }

    #[test]
    fn test_output_format_derives_output_path() {
        let temp_dir = tempdir().unwrap();
        let input_path = temp_dir.path().join("foo.png");
        generate_xor_pattern(64, 64).save(&input_path).unwrap();

        let cli = Cli::parse_from(["squeeze", "-i", input_path.to_str().unwrap(), "-O", "webp"]);
        assert_eq!(
            resolve_output_path(&cli).unwrap(),
            temp_dir.path().join("foo.webp")
        );
        process_image(&cli).unwrap();
        assert!(temp_dir.path().join("foo.webp").exists());

        let cli = Cli::parse_from(["squeeze", "-i", "a/b.c.png", "-O", "jpg"]);
        assert_eq!(
            resolve_output_path(&cli).unwrap(),
            PathBuf::from("a/b.c.jpg")
        );
    }

    #[test]
    fn test_output_and_output_format_conflict() {
        assert!(
            Cli::try_parse_from(["squeeze", "-i", "a.png", "-o", "a.jpg", "-O", "webp"]).is_err()
        );
        assert!(Cli::try_parse_from(["squeeze", "-i", "a.png"]).is_err());
        assert!(Cli::try_parse_from(["squeeze", "--clipboard", "-O", "webp"]).is_err());
    }

    #[test]
    fn test_png_text_chunk_preservation() {
        use crate::encoding::encode_png;
        use crate::png_read::{PngChunk, parse_png_chunks};
        use png::chunk::ChunkType;
        use std::io::Cursor;

        // Create temporary directory
        let temp_dir = tempdir().unwrap();
        let input_path = temp_dir.path().join("input_with_text.png");
        let output_path = temp_dir.path().join("output_with_text.png");

        // Generate a simple test image (256x256)
        let img = generate_xor_pattern(256, 256);

        // Create custom tEXt chunk
        let text_key = b"TestKey";
        let text_value = b"TestValue123";
        let mut text_data = Vec::new();
        text_data.extend_from_slice(text_key);
        text_data.push(0); // null separator
        text_data.extend_from_slice(text_value);

        let text_chunk = PngChunk {
            chunk_type: ChunkType(*b"tEXt"),
            data: text_data,
            before_idat: false,
        };

        // Encode PNG with the tEXt chunk using encode_png
        let png_data = encode_png(
            &img,
            None,
            crate::encoding::DitherMode::None,
            Some(&[text_chunk.clone()]),
            false,
        )
        .unwrap();

        // Write the PNG with tEXt chunk to file
        std::fs::write(&input_path, &png_data).unwrap();

        // Process through squeeze (PNG -> PNG)
        let cli = Cli::parse_from([
            "squeeze",
            "-i",
            input_path.to_str().unwrap(),
            "-o",
            output_path.to_str().unwrap(),
            "--overwrite",
        ]);

        process_image(&cli).unwrap();

        // Verify output exists
        assert!(output_path.exists());

        // Read output PNG and verify tEXt chunk is present
        let mut reader = Cursor::new(std::fs::read(&output_path).unwrap());
        let chunks = parse_png_chunks(&mut reader).unwrap();

        // Find the tEXt chunk
        let text_chunk = chunks
            .iter()
            .find(|c| &c.chunk_type.0 == b"tEXt")
            .expect("tEXt chunk should be preserved in output PNG");

        // Verify the content of the tEXt chunk
        let null_pos = text_chunk
            .data
            .iter()
            .position(|&b| b == 0)
            .expect("tEXt chunk should have null separator");

        let key = &text_chunk.data[..null_pos];
        let value = &text_chunk.data[null_pos + 1..];

        assert_eq!(key, b"TestKey");
        assert_eq!(value, b"TestValue123");
    }
}
