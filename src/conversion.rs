//! Image format conversion module
//!
//! Provides byte-in, byte-out image format conversion. Decodes source image
//! bytes using the `image` crate and re-encodes to a target format (JPEG, PNG,
//! or WebP). Handles alpha compositing for JPEG conversion and provides lossy
//! WebP encoding via the `webp` crate.
//!
//! Every target is encoded from one still image, so converting an animated GIF would
//! keep only its first frame. An animated GIF is therefore never converted: it is
//! reported as [`ConversionOutcome::AnimatedSource`] and kept in its original bytes
//! (ADR-0034).

use anyhow::{Context, Result};
use image::codecs::gif::GifDecoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageError, Limits, RgbImage};
use std::io::Cursor;

use crate::image_format::ImageFormat;

const DEFAULT_QUALITY: u8 = 85;

/// A format that the conversion module can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversionTarget {
    /// JPEG output.
    Jpg,
    /// PNG output.
    Png,
    /// WebP output.
    Webp,
}

/// Raw, CLI-independent facts used to construct a valid Conversion policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConversionRequest {
    /// Requested output target.
    pub target: ConversionTarget,
    /// Explicit JPEG or lossy WebP quality, when supplied.
    pub quality: Option<u8>,
    /// Whether WebP output should use lossless encoding.
    pub lossless: bool,
}

/// Why a raw conversion request cannot become a valid Conversion policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversionPolicyError {
    /// Quality must be within the encoder-supported range.
    QualityOutOfRange { quality: u8 },
    /// PNG has no configurable quality setting.
    QualityUnsupportedForPng,
    /// Lossless encoding is only available for WebP.
    LosslessUnsupportedForTarget { target: ConversionTarget },
    /// Lossless WebP and lossy WebP quality are mutually exclusive.
    LosslessConflictsWithQuality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConversionMode {
    Jpeg {
        quality: u8,
        // Explicit quality 85 must re-encode matching JPEGs, while an omitted
        // quality also uses 85 for other sources but preserves matching bytes.
        reencode_matching: bool,
    },
    Png,
    WebpLossy {
        quality: u8,
        // The same explicitness rule applies to lossy WebP quality.
        reencode_matching: bool,
    },
    WebpLossless,
}

impl ConversionMode {
    /// Returns the canonical Image format produced by this mode.
    fn target_format(self) -> ImageFormat {
        match self {
            Self::Jpeg { .. } => ImageFormat::Jpg,
            Self::Png => ImageFormat::Png,
            Self::WebpLossy { .. } | Self::WebpLossless => ImageFormat::Webp,
        }
    }
}

/// A validated target encoding and its matching-source preservation behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConversionPolicy {
    mode: ConversionMode,
}

/// Format-only decision made before any image payload bytes are read (ADR-0039).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversionPlan {
    /// Original bytes should be preserved because source and target match and no
    /// encoding setting was explicitly requested.
    PreserveMatchingSource,
    /// The source Image format cannot be decoded for conversion.
    UnsupportedSource,
    /// The outcome depends on the payload bytes; buffer and hand them to the
    /// planned conversion token.
    Decode(PlannedConversion),
}

/// A format-validated conversion step ready to decode and encode buffered bytes
/// (ADR-0039).
///
/// Produced only by [`ConversionPolicy::plan`], so matching-source preservation
/// and format-level unconvertibility have already been ruled out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlannedConversion {
    mode: ConversionMode,
    source_format: ImageFormat,
}

/// Observable post-decode result of executing a [`PlannedConversion`] on buffered
/// image bytes.
#[derive(Debug)]
pub(crate) enum ConversionOutcome {
    /// New bytes were encoded in the requested target format.
    Converted(Vec<u8>, ImageFormat),
    /// The buffered bytes were rejected as unsupported by the available decoders.
    UnsupportedSource(ImageFormat),
    /// The source is animated, and converting it would keep only its first frame,
    /// so its original bytes should be kept. Only a GIF is recognized as animated.
    AnimatedSource(ImageFormat),
}

impl TryFrom<ConversionRequest> for ConversionPolicy {
    type Error = ConversionPolicyError;

    /// Validates a raw request and constructs a target-specific Conversion policy.
    fn try_from(request: ConversionRequest) -> std::result::Result<Self, Self::Error> {
        if let Some(quality) = request.quality
            && !(1..=100).contains(&quality)
        {
            return Err(ConversionPolicyError::QualityOutOfRange { quality });
        }

        let mode = match request.target {
            ConversionTarget::Jpg => {
                if request.lossless {
                    return Err(ConversionPolicyError::LosslessUnsupportedForTarget {
                        target: request.target,
                    });
                }
                ConversionMode::Jpeg {
                    quality: request.quality.unwrap_or(DEFAULT_QUALITY),
                    reencode_matching: request.quality.is_some(),
                }
            }
            ConversionTarget::Png => {
                if request.quality.is_some() {
                    return Err(ConversionPolicyError::QualityUnsupportedForPng);
                }
                if request.lossless {
                    return Err(ConversionPolicyError::LosslessUnsupportedForTarget {
                        target: request.target,
                    });
                }
                ConversionMode::Png
            }
            ConversionTarget::Webp => {
                if request.lossless && request.quality.is_some() {
                    return Err(ConversionPolicyError::LosslessConflictsWithQuality);
                }
                if request.lossless {
                    ConversionMode::WebpLossless
                } else {
                    ConversionMode::WebpLossy {
                        quality: request.quality.unwrap_or(DEFAULT_QUALITY),
                        reencode_matching: request.quality.is_some(),
                    }
                }
            }
        };

        Ok(Self { mode })
    }
}

impl ConversionPolicy {
    /// Decides from the source Image format alone whether this policy keeps
    /// the original bytes or must inspect and decode the payload (ADR-0030,
    /// ADR-0039).
    ///
    /// Matching-source preservation takes precedence over convertibility,
    /// followed by format convertibility, returning [`ConversionPlan::Decode`]
    /// when the outcome depends on the payload bytes. The Image write pipeline
    /// calls this before reading the payload so preserved and unconvertible
    /// sources stream unchanged without buffering.
    pub(crate) fn plan(&self, source_format: ImageFormat) -> ConversionPlan {
        if source_format == self.mode.target_format() && self.preserves_matching_source() {
            return ConversionPlan::PreserveMatchingSource;
        }

        if !source_format.can_convert() {
            return ConversionPlan::UnsupportedSource;
        }

        ConversionPlan::Decode(PlannedConversion {
            mode: self.mode,
            source_format,
        })
    }

    /// Returns whether matching source bytes should bypass codec work.
    fn preserves_matching_source(&self) -> bool {
        match self.mode {
            ConversionMode::Jpeg {
                reencode_matching, ..
            }
            | ConversionMode::WebpLossy {
                reencode_matching, ..
            } => !reencode_matching,
            ConversionMode::Png => true,
            ConversionMode::WebpLossless => false,
        }
    }
}

impl PlannedConversion {
    /// Decodes and converts buffered image bytes without deciding write fallback
    /// behavior.
    ///
    /// Animated GIFs and decoder-unsupported payloads are returned as normal
    /// outcomes. Decoder or encoder failures are returned as errors for the Image
    /// write pipeline to interpret.
    pub(crate) fn convert(self, data: &[u8]) -> Result<ConversionOutcome> {
        // Animation is a property of the bytes, not the format, so it can only be
        // asked here, after `ConversionPolicy::plan` has sent this image down the
        // decode path. No target matches GIF, so a GIF always reaches this point.
        if self.source_format == ImageFormat::Gif && is_animated_gif(data) {
            return Ok(ConversionOutcome::AnimatedSource(self.source_format));
        }

        // Stage 1 - Decode: detect format from magic bytes and decode
        let img = match image::load_from_memory(data) {
            Ok(img) => img,
            Err(ImageError::Unsupported(_)) => {
                return Ok(ConversionOutcome::UnsupportedSource(self.source_format));
            }
            Err(e) => return Err(e).context("Failed to decode image"),
        };

        // Stage 2 & 3 - Alpha compositing (JPEG only) and Encode
        let encoded = match self.mode {
            ConversionMode::Jpeg { quality, .. } => {
                let img_for_encode = if img.color().has_alpha() {
                    composite_on_white(&img)
                } else {
                    img
                };
                encode_jpeg(&img_for_encode, quality)?
            }
            ConversionMode::Png => encode_png(&img)?,
            ConversionMode::WebpLossy { quality, .. } => encode_webp_lossy(&img, quality)?,
            ConversionMode::WebpLossless => encode_webp_lossless(&img)?,
        };

        Ok(ConversionOutcome::Converted(
            encoded,
            self.mode.target_format(),
        ))
    }
}

/// Returns whether `data` is a GIF that holds more than one frame.
///
/// At most two frames are decoded, because the only question is whether a second one
/// exists. A GIF that cannot be read that far counts as still: a damaged first frame
/// then fails in the normal decode with its own error, and a damaged second frame
/// leaves a first frame that converts exactly as it did before. Only a frame that
/// decodes makes the GIF animated, so a still GIF missing its trailer is not one.
fn is_animated_gif(data: &[u8]) -> bool {
    let Ok(mut decoder) = GifDecoder::new(Cursor::new(data)) else {
        return false;
    };
    // `GifDecoder::new` starts with no allocation limit, while the normal decode goes
    // through `load_from_memory`, which applies the default one. Applying it here too
    // keeps this check from allocating what the conversion itself would refuse.
    if decoder.set_limits(Limits::default()).is_err() {
        return false;
    }
    let mut frames = decoder.into_frames();
    let mut next_frame_decodes = || frames.next().is_some_and(|frame| frame.is_ok());
    next_frame_decodes() && next_frame_decodes()
}

/// Composites an RGBA image onto a white background, producing an RGB image.
///
/// For each pixel, blends the source color against white (255, 255, 255)
/// using the alpha channel value, rounding each channel to the nearest level.
/// Fully transparent pixels become white and opaque pixels keep their color.
fn composite_on_white(img: &DynamicImage) -> DynamicImage {
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut rgb = RgbImage::new(width, height);

    // Walks both raw buffers in step rather than through `put_pixel`, which
    // bounds-checks every coordinate. Both buffers hold exactly `width * height`
    // pixels, so neither has a remainder to ignore.
    let (out_pixels, _) = rgb.as_chunks_mut::<3>();
    let (source_pixels, _) = rgba.as_chunks::<4>();
    for (out, &[r, g, b, a]) in out_pixels.iter_mut().zip(source_pixels) {
        let alpha = u16::from(a);
        *out = [r, g, b].map(|channel| blend_on_white(u16::from(channel), alpha));
    }

    DynamicImage::ImageRgb8(rgb)
}

/// Blends one channel value over white at `alpha`, rounded to the nearest level.
///
/// Integer arithmetic keeps the result exact: the `+ 127` turns the division's
/// floor into rounding, and no tie can occur because the true blend is a whole
/// number divided by 255, which never ends in exactly one half. The numerator is
/// at most `255 * 255 + 127`, so it fits in a `u16`, and the quotient is at most
/// 255, so the narrowing cast cannot truncate.
fn blend_on_white(channel: u16, alpha: u16) -> u8 {
    ((channel * alpha + 255 * (255 - alpha) + 127) / 255) as u8
}

/// Encodes a DynamicImage as JPEG with the specified quality.
///
/// Uses `JpegEncoder::new_with_quality` to control output quality (1-100).
fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut buf, quality);
    img.write_with_encoder(encoder)
        .context("Failed to encode JPEG")?;
    Ok(buf)
}

/// Encodes a DynamicImage as PNG (lossless, preserves alpha channel).
fn encode_png(img: &DynamicImage) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let encoder = PngEncoder::new(&mut buf);
    img.write_with_encoder(encoder)
        .context("Failed to encode PNG")?;
    Ok(buf)
}

/// Encodes a DynamicImage as lossless WebP using the image crate's built-in encoder.
fn encode_webp_lossless(img: &DynamicImage) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let encoder = WebPEncoder::new_lossless(&mut buf);
    img.write_with_encoder(encoder)
        .context("Failed to encode lossless WebP")?;
    Ok(buf)
}

/// Encodes a DynamicImage as lossy WebP using the `webp` crate.
///
/// The source is first normalized to 8-bit RGBA when it carries alpha and to 8-bit
/// RGB otherwise. `webp::Encoder::from_image` accepts only those two layouts and
/// returns `Err("Unimplemented")` for grayscale, gray-alpha and every 16-bit or
/// float image, which left common grayscale scans unconverted. The `image` crate's
/// own encoders (JPEG, PNG, lossless WebP) convert colour types themselves, so only
/// this path needs it. The quality parameter controls lossy compression (1-100,
/// where 100 is highest quality).
fn encode_webp_lossy(img: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let (width, height) = (img.width(), img.height());
    let webp_data = if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        webp::Encoder::from_rgba(rgba.as_raw(), width, height).encode(quality as f32)
    } else {
        let rgb = img.to_rgb8();
        webp::Encoder::from_rgb(rgb.as_raw(), width, height).encode(quality as f32)
    };
    Ok(webp_data.to_vec())
}

#[cfg(test)]
mod tests;
