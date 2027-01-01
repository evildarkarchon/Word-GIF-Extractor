//! Tests for image format conversion.

use super::*;
use crate::test_support::animated_gif;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat as EncodedImageFormat, Rgba, RgbaImage};
use std::io::Cursor;

/// Creates a 2x2 RGBA PNG with transparent pixels for alpha compositing tests
fn create_test_rgba_png() -> Vec<u8> {
    let mut img = RgbaImage::new(2, 2);
    img.put_pixel(0, 0, Rgba([255, 0, 0, 255])); // red, opaque
    img.put_pixel(1, 0, Rgba([0, 255, 0, 128])); // green, 50% alpha
    img.put_pixel(0, 1, Rgba([0, 0, 255, 0])); // blue, fully transparent
    img.put_pixel(1, 1, Rgba([255, 255, 255, 255])); // white, opaque

    let dynamic = DynamicImage::ImageRgba8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic.write_to(&mut buf, EncodedImageFormat::Png).unwrap();
    buf.into_inner()
}

/// Creates a 2x2 RGBA TIFF with transparent and opaque pixels for non-PNG alpha
/// conversion tests.
fn create_test_rgba_tiff() -> Vec<u8> {
    let mut img = RgbaImage::new(2, 2);
    img.put_pixel(0, 0, Rgba([255, 0, 0, 255])); // red, opaque
    img.put_pixel(1, 0, Rgba([0, 255, 0, 128])); // green, 50% alpha
    img.put_pixel(0, 1, Rgba([0, 0, 255, 0])); // blue, fully transparent
    img.put_pixel(1, 1, Rgba([255, 255, 255, 255])); // white, opaque

    let dynamic = DynamicImage::ImageRgba8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic
        .write_to(&mut buf, EncodedImageFormat::Tiff)
        .unwrap();
    buf.into_inner()
}

/// Creates a 4x4 RGB JPEG for testing (no alpha channel)
fn create_test_rgb_jpeg() -> Vec<u8> {
    use image::RgbImage;
    let mut img = RgbImage::new(4, 4);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = image::Rgb([(x * 60) as u8, (y * 60) as u8, 128]);
    }
    let dynamic = DynamicImage::ImageRgb8(img);
    let mut buf = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut buf, 95);
    dynamic.write_with_encoder(encoder).unwrap();
    buf
}

/// Creates a 4x4 BMP for testing
fn create_test_bmp() -> Vec<u8> {
    use image::RgbImage;
    let img = RgbImage::new(4, 4);
    let dynamic = DynamicImage::ImageRgb8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic.write_to(&mut buf, EncodedImageFormat::Bmp).unwrap();
    buf.into_inner()
}

/// Creates a 4x4 GIF for testing
fn create_test_gif() -> Vec<u8> {
    let mut img = RgbaImage::new(4, 4);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = Rgba([(x * 60) as u8, (y * 60) as u8, 128, 255]);
    }
    let dynamic = DynamicImage::ImageRgba8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic.write_to(&mut buf, EncodedImageFormat::Gif).unwrap();
    buf.into_inner()
}

/// Creates a 4x4 TIFF for testing
fn create_test_tiff() -> Vec<u8> {
    use image::RgbImage;
    let mut img = RgbImage::new(4, 4);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = image::Rgb([(x * 60) as u8, (y * 60) as u8, 128]);
    }
    let dynamic = DynamicImage::ImageRgb8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic
        .write_to(&mut buf, EncodedImageFormat::Tiff)
        .unwrap();
    buf.into_inner()
}

/// Creates a 4x4 WebP for testing
fn create_test_webp() -> Vec<u8> {
    use image::RgbImage;
    let mut img = RgbImage::new(4, 4);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = image::Rgb([(x * 60) as u8, (y * 60) as u8, 128]);
    }
    let dynamic = DynamicImage::ImageRgb8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic
        .write_to(&mut buf, EncodedImageFormat::WebP)
        .unwrap();
    buf.into_inner()
}

/// Creates a 256x256 photographic-style test image with smooth gradients.
/// Larger size ensures lossy WebP is smaller than lossless for photographic content.
fn create_photographic_test_image() -> Vec<u8> {
    use image::RgbImage;
    let mut img = RgbImage::new(256, 256);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        *pixel = image::Rgb([x as u8, y as u8, ((x + y) / 2) as u8]);
    }
    let dynamic = DynamicImage::ImageRgb8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic.write_to(&mut buf, EncodedImageFormat::Png).unwrap();
    buf.into_inner()
}

/// Creates a 16x16 RGBA PNG with a large transparent region for alpha compositing tests.
/// Uses a larger image to avoid JPEG cross-pixel color bleeding artifacts.
fn create_alpha_test_png() -> Vec<u8> {
    let mut img = RgbaImage::new(16, 16);
    // Fill entire image with fully transparent pixels
    for (_, _, pixel) in img.enumerate_pixels_mut() {
        *pixel = Rgba([0, 0, 255, 0]); // blue, fully transparent
    }
    // Put a small opaque red region in the top-left corner
    img.put_pixel(0, 0, Rgba([255, 0, 0, 255]));

    let dynamic = DynamicImage::ImageRgba8(img);
    let mut buf = Cursor::new(Vec::new());
    dynamic.write_to(&mut buf, EncodedImageFormat::Png).unwrap();
    buf.into_inner()
}

#[test]
fn plan_decides_every_pre_decode_rule_from_image_format_alone() {
    const UNCONVERTIBLE: [ImageFormat; 3] = [ImageFormat::Svg, ImageFormat::Wmf, ImageFormat::Emf];
    const CONVERTIBLE: [ImageFormat; 7] = [
        ImageFormat::Jpg,
        ImageFormat::Png,
        ImageFormat::Gif,
        ImageFormat::Bmp,
        ImageFormat::Tiff,
        ImageFormat::Webp,
        ImageFormat::Ico,
    ];
    assert_eq!(
        UNCONVERTIBLE.len() + CONVERTIBLE.len(),
        ImageFormat::all().len(),
        "pre-decode test partition should cover every ImageFormat"
    );

    let policies = [
        (
            "default jpg",
            policy(ConversionTarget::Jpg, None, false),
            Some(ImageFormat::Jpg),
        ),
        (
            "explicit quality jpg",
            policy(ConversionTarget::Jpg, Some(85), false),
            None,
        ),
        (
            "png",
            policy(ConversionTarget::Png, None, false),
            Some(ImageFormat::Png),
        ),
        (
            "default webp",
            policy(ConversionTarget::Webp, None, false),
            Some(ImageFormat::Webp),
        ),
        (
            "explicit quality webp",
            policy(ConversionTarget::Webp, Some(85), false),
            None,
        ),
        (
            "lossless webp",
            policy(ConversionTarget::Webp, None, true),
            None,
        ),
    ];

    for (name, conversion_policy, preserved_format) in policies {
        for format in UNCONVERTIBLE {
            assert_eq!(
                conversion_policy.plan(format),
                ConversionPlan::UnsupportedSource,
                "{name}: {format:?} should be planned as UnsupportedSource"
            );
        }

        for format in CONVERTIBLE {
            let plan = conversion_policy.plan(format);
            if Some(format) == preserved_format {
                assert_eq!(
                    plan,
                    ConversionPlan::PreserveMatchingSource,
                    "{name}: {format:?} should be planned as PreserveMatchingSource"
                );
            } else {
                let ConversionPlan::Decode(planned) = plan else {
                    panic!("{name}: {format:?} should be planned as Decode, got {plan:?}");
                };
                // Confirms ConversionPlan and PlannedConversion are Copy + Eq.
                let copied: PlannedConversion = planned;
                assert_eq!(
                    ConversionPlan::Decode(copied),
                    conversion_policy.plan(format),
                    "{name}: planning {format:?} should yield an equal Copy token"
                );
            }
        }
    }
}

#[test]
fn matching_jpeg_is_preserved_when_quality_is_omitted() {
    let policy = ConversionPolicy::try_from(ConversionRequest {
        target: ConversionTarget::Jpg,
        quality: None,
        lossless: false,
    })
    .expect("default JPEG conversion policy should be valid");

    assert_eq!(
        policy.plan(ImageFormat::Jpg),
        ConversionPlan::PreserveMatchingSource
    );
}

#[test]
fn test_jpeg_alpha_compositing_white_background() {
    let png_data = create_alpha_test_png();
    let jpeg_bytes = convert_bytes(
        policy(ConversionTarget::Jpg, None, false),
        &png_data,
        ImageFormat::Png,
        ImageFormat::Jpg,
    );

    // Decode the JPEG result
    let decoded = image::load_from_memory(&jpeg_bytes).expect("should decode JPEG output");
    let rgb = decoded.to_rgb8();

    // Check a pixel in the center of the transparent region (8,8)
    // should be white, not black -- far enough from edges to avoid JPEG bleed
    let pixel = rgb.get_pixel(8, 8);
    assert!(
        pixel[0] >= 250 && pixel[1] >= 250 && pixel[2] >= 250,
        "Transparent pixel should be white (>= 250), got: {:?}",
        pixel
    );
}

#[test]
fn test_jpeg_opaque_no_compositing() {
    let tiff_data = create_test_tiff();
    let output = convert_bytes(
        policy(ConversionTarget::Jpg, None, false),
        &tiff_data,
        ImageFormat::Tiff,
        ImageFormat::Jpg,
    );
    assert!(!output.is_empty(), "Output should not be empty");

    // Decode and verify pixel values are similar (lossy compression allows deviation)
    let decoded = image::load_from_memory(&output).expect("should decode output");
    let rgb = decoded.to_rgb8();
    let pixel = rgb.get_pixel(0, 0);
    // Original pixel at (0,0) was (0, 0, 128) -- allow JPEG lossy deviation
    assert!(
        pixel[2] > 100,
        "Blue channel should be roughly preserved, got: {:?}",
        pixel
    );
}

#[test]
fn test_jpeg_quality_85() {
    let png_data = create_photographic_test_image();

    let result_85 = convert_bytes(
        policy(ConversionTarget::Jpg, Some(85), false),
        &png_data,
        ImageFormat::Png,
        ImageFormat::Jpg,
    );
    let result_75 = convert_bytes(
        policy(ConversionTarget::Jpg, Some(75), false),
        &png_data,
        ImageFormat::Png,
        ImageFormat::Jpg,
    );

    // Different quality settings must produce different byte lengths
    assert_ne!(
        result_85.len(),
        result_75.len(),
        "Quality 85 and 75 must produce different output sizes (proving quality is used)"
    );
}

#[test]
fn test_png_preserves_alpha() {
    let tiff_data = create_test_rgba_tiff();
    let output = convert_bytes(
        policy(ConversionTarget::Png, None, false),
        &tiff_data,
        ImageFormat::Tiff,
        ImageFormat::Png,
    );

    // Decode and check alpha is preserved
    let decoded = image::load_from_memory(&output).expect("should decode PNG output");
    let rgba = decoded.to_rgba8();

    // The fully transparent pixel at (0,1) should still have alpha=0
    let pixel = rgba.get_pixel(0, 1);
    assert_eq!(
        pixel[3], 0,
        "Alpha channel should be preserved: transparent pixel should have alpha=0, got: {}",
        pixel[3]
    );

    // The opaque pixel at (0,0) should still have alpha=255
    let pixel_opaque = rgba.get_pixel(0, 0);
    assert_eq!(
        pixel_opaque[3], 255,
        "Alpha channel should be preserved: opaque pixel should have alpha=255, got: {}",
        pixel_opaque[3]
    );
}

#[test]
fn test_webp_lossy_smaller_than_lossless() {
    let photo_data = create_photographic_test_image();

    let lossy = convert_bytes(
        policy(ConversionTarget::Webp, None, false),
        &photo_data,
        ImageFormat::Png,
        ImageFormat::Webp,
    );
    let lossless = convert_bytes(
        policy(ConversionTarget::Webp, None, true),
        &photo_data,
        ImageFormat::Png,
        ImageFormat::Webp,
    );

    assert!(
        lossy.len() < lossless.len(),
        "Lossy WebP ({} bytes) should be smaller than lossless ({} bytes)",
        lossy.len(),
        lossless.len()
    );
}

#[test]
fn test_webp_lossy_encoding() {
    let png_data = create_test_rgba_png();
    let webp_bytes = convert_bytes(
        policy(ConversionTarget::Webp, None, false),
        &png_data,
        ImageFormat::Png,
        ImageFormat::Webp,
    );
    assert!(!webp_bytes.is_empty(), "WebP output should not be empty");

    // Verify the output is valid WebP by decoding it
    let decoded = image::load_from_memory(&webp_bytes);
    assert!(decoded.is_ok(), "Output should be decodable as valid WebP");
}

#[test]
fn test_format_matrix() {
    let sources = [
        (ImageFormat::Jpg, create_test_rgb_jpeg()),
        (ImageFormat::Png, create_test_rgba_png()),
        (ImageFormat::Gif, create_test_gif()),
        (ImageFormat::Bmp, create_test_bmp()),
        (ImageFormat::Tiff, create_test_tiff()),
        (ImageFormat::Webp, create_test_webp()),
    ];
    let default_targets = [
        (ConversionTarget::Jpg, ImageFormat::Jpg),
        (ConversionTarget::Png, ImageFormat::Png),
        (ConversionTarget::Webp, ImageFormat::Webp),
    ];

    for (src_format, src_data) in &sources {
        for (target, target_format) in default_targets {
            if *src_format == target_format {
                assert_eq!(
                    policy(target, None, false).plan(*src_format),
                    ConversionPlan::PreserveMatchingSource,
                    "{src_format:?} -> {target:?} (default): expected PreserveMatchingSource"
                );
            } else {
                let bytes = convert_bytes(
                    policy(target, None, false),
                    src_data,
                    *src_format,
                    target_format,
                );
                assert!(
                    !bytes.is_empty(),
                    "{src_format:?} -> {target:?}: output should not be empty"
                );
            }
        }

        let explicit_matching_policies: &[(&str, ConversionPolicy)] = match src_format {
            ImageFormat::Jpg => &[(
                "explicit quality",
                policy(ConversionTarget::Jpg, Some(85), false),
            )],
            ImageFormat::Webp => &[
                (
                    "explicit quality",
                    policy(ConversionTarget::Webp, Some(85), false),
                ),
                ("lossless", policy(ConversionTarget::Webp, None, true)),
            ],
            _ => &[],
        };
        for (setting, matching_policy) in explicit_matching_policies {
            let bytes = convert_bytes(*matching_policy, src_data, *src_format, *src_format);
            assert!(
                !bytes.is_empty(),
                "{src_format:?} -> {src_format:?} ({setting}): output should not be empty"
            );
        }
    }
}

/// Encodes a 4x4 image of the given colour type in `encoded`, with a gradient so no
/// channel is flat, and verifies it decodes back as the exact colour type named.
fn create_image_of_color(color: image::ColorType, encoded: EncodedImageFormat) -> Vec<u8> {
    let rgba = RgbaImage::from_fn(4, 4, |x, y| {
        Rgba([(x * 60) as u8, (y * 60) as u8, 128, 64 + (x * 40) as u8])
    });
    let source = DynamicImage::ImageRgba8(rgba);
    let shaped = match color {
        image::ColorType::L8 => DynamicImage::ImageLuma8(source.to_luma8()),
        image::ColorType::La8 => DynamicImage::ImageLumaA8(source.to_luma_alpha8()),
        image::ColorType::L16 => DynamicImage::ImageLuma16(source.to_luma16()),
        image::ColorType::Rgb16 => DynamicImage::ImageRgb16(source.to_rgb16()),
        image::ColorType::Rgba16 => DynamicImage::ImageRgba16(source.to_rgba16()),
        other => panic!("no fixture for colour type {other:?}"),
    };
    let mut buf = Cursor::new(Vec::new());
    shaped.write_to(&mut buf, encoded).unwrap();
    let bytes = buf.into_inner();
    assert_eq!(
        image::load_from_memory(&bytes).unwrap().color(),
        color,
        "the fixture should decode as the colour type it names"
    );
    bytes
}

/// Verifies grayscale, gray-alpha and 16-bit sources convert to every target.
///
/// Lossy WebP once rejected all of these with `Unimplemented`, because the `webp`
/// crate encodes only 8-bit RGB and RGBA; the other targets go through the
/// `image` crate, which converts colour types itself.
#[test]
fn non_rgb8_sources_convert_to_every_target() {
    let sources = [
        (
            image::ColorType::L8,
            ImageFormat::Tiff,
            EncodedImageFormat::Tiff,
        ),
        (
            image::ColorType::La8,
            ImageFormat::Png,
            EncodedImageFormat::Png,
        ),
        (
            image::ColorType::L16,
            ImageFormat::Tiff,
            EncodedImageFormat::Tiff,
        ),
        (
            image::ColorType::Rgb16,
            ImageFormat::Tiff,
            EncodedImageFormat::Tiff,
        ),
        (
            image::ColorType::Rgba16,
            ImageFormat::Tiff,
            EncodedImageFormat::Tiff,
        ),
    ];
    let targets = [
        (
            "jpg",
            policy(ConversionTarget::Jpg, None, false),
            ImageFormat::Jpg,
        ),
        (
            "png",
            policy(ConversionTarget::Png, None, false),
            ImageFormat::Png,
        ),
        (
            "lossy webp",
            policy(ConversionTarget::Webp, None, false),
            ImageFormat::Webp,
        ),
        (
            "lossless webp",
            policy(ConversionTarget::Webp, None, true),
            ImageFormat::Webp,
        ),
    ];

    for (color, source_format, encoded_format) in sources {
        let source = create_image_of_color(color, encoded_format);
        for (name, target_policy, target_format) in targets {
            if source_format == ImageFormat::Png && target_format == ImageFormat::Png {
                assert_eq!(
                    target_policy.plan(source_format),
                    ConversionPlan::PreserveMatchingSource,
                    "{color:?} -> {name}: expected PreserveMatchingSource"
                );
                continue;
            }

            let bytes = convert_bytes(target_policy, &source, source_format, target_format);
            let decoded = image::load_from_memory(&bytes)
                .unwrap_or_else(|error| panic!("{color:?} -> {name}: undecodable: {error}"));
            assert_eq!(
                (decoded.width(), decoded.height()),
                (4, 4),
                "{color:?} -> {name}"
            );
        }
    }
}

/// Verifies lossy WebP keeps an alpha channel when the source has one, and adds
/// none when it does not.
#[test]
fn lossy_webp_alpha_follows_the_source() {
    let webp_policy = policy(ConversionTarget::Webp, None, false);
    for (color, expect_alpha) in [
        (image::ColorType::La8, true),
        (image::ColorType::Rgba16, true),
        (image::ColorType::L8, false),
        (image::ColorType::Rgb16, false),
    ] {
        let source = create_image_of_color(color, EncodedImageFormat::Png);
        let bytes = convert_bytes(webp_policy, &source, ImageFormat::Png, ImageFormat::Webp);
        let decoded = image::load_from_memory(&bytes).expect("output should decode");
        assert_eq!(decoded.color().has_alpha(), expect_alpha, "{color:?}");
    }
}

#[test]
fn conversion_policy_converts_supported_source() {
    let policy = policy(ConversionTarget::Jpg, None, false);
    let png_data = create_test_rgba_png();

    let result = plan_and_convert(policy, &png_data, ImageFormat::Png)
        .expect("PNG to JPEG conversion should succeed");

    assert!(matches!(
        result,
        ConversionOutcome::Converted(bytes, ImageFormat::Jpg) if !bytes.is_empty()
    ));
}

#[test]
fn unsupported_sources_are_planned_without_decoding() {
    let policy = policy(ConversionTarget::Png, None, false);

    for format in [ImageFormat::Svg, ImageFormat::Wmf, ImageFormat::Emf] {
        assert_eq!(
            policy.plan(format),
            ConversionPlan::UnsupportedSource,
            "{format:?} should be planned as UnsupportedSource"
        );
    }
}

/// Verifies an animated GIF is kept for every target rather than cut to one frame.
///
/// Audit finding L7: every target is encoded from one still image, so converting an
/// animated GIF used to write its first frame alone, with nothing to say so.
#[test]
fn animated_gif_is_an_animated_source_for_every_target() {
    let gif = animated_gif(3);

    for (target, quality, lossless) in [
        (ConversionTarget::Jpg, None, false),
        (ConversionTarget::Jpg, Some(90), false),
        (ConversionTarget::Png, None, false),
        (ConversionTarget::Webp, None, false),
        (ConversionTarget::Webp, None, true),
    ] {
        let outcome = plan_and_convert(policy(target, quality, lossless), &gif, ImageFormat::Gif)
            .expect("an animated GIF should not be an error");
        assert!(
            matches!(outcome, ConversionOutcome::AnimatedSource(ImageFormat::Gif)),
            "{target:?} quality {quality:?} lossless {lossless}: {outcome:?}"
        );
    }
}

/// Verifies a one-frame GIF still converts, so only animation changes the outcome.
#[test]
fn still_gif_converts() {
    let outcome = plan_and_convert(
        policy(ConversionTarget::Png, None, false),
        &animated_gif(1),
        ImageFormat::Gif,
    )
    .expect("a still GIF should convert");

    assert!(matches!(
        outcome,
        ConversionOutcome::Converted(_, ImageFormat::Png)
    ));
}

/// Verifies a GIF whose second frame cannot be decoded is not treated as animated.
///
/// Two cases. A still GIF that lost its trailer ends early where a second frame would
/// begin, and a two-frame GIF cut inside its second frame has one frame that decodes.
/// Each converts its first frame, as before; the animation check only claims a GIF
/// whose second frame actually decodes.
#[test]
fn gif_without_a_decodable_second_frame_converts() {
    let mut still_without_trailer = animated_gif(1);
    assert_eq!(still_without_trailer.pop(), Some(b';'), "GIF trailer");
    let mut animated = animated_gif(2);
    animated.truncate(animated.len() - 4);

    for (case, data) in [
        ("still GIF without trailer", still_without_trailer),
        ("second frame cut short", animated),
    ] {
        let outcome = plan_and_convert(
            policy(ConversionTarget::Png, None, false),
            &data,
            ImageFormat::Gif,
        )
        .unwrap_or_else(|error| panic!("{case}: should convert: {error:#}"));
        assert!(
            matches!(outcome, ConversionOutcome::Converted(_, ImageFormat::Png)),
            "{case}: {outcome:?}"
        );
    }
}

#[test]
fn decoder_unsupported_is_a_normal_outcome() {
    let policy = policy(ConversionTarget::Jpg, None, false);
    let fake_svg_data = b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";

    let result = plan_and_convert(policy, fake_svg_data, ImageFormat::Png)
        .expect("decoder-unsupported bytes should not be an error");

    assert!(matches!(
        result,
        ConversionOutcome::UnsupportedSource(ImageFormat::Png)
    ));
}

#[test]
fn converted_outcome_uses_target_image_format() {
    let bmp_data = create_test_bmp();
    let png_policy = policy(ConversionTarget::Png, None, false);
    let png_result = plan_and_convert(png_policy, &bmp_data, ImageFormat::Bmp)
        .expect("BMP to PNG conversion should succeed");
    assert!(matches!(
        png_result,
        ConversionOutcome::Converted(_, ImageFormat::Png)
    ));

    let png_data = create_test_rgba_png();
    let webp_policy = policy(ConversionTarget::Webp, None, false);
    let webp_result = plan_and_convert(webp_policy, &png_data, ImageFormat::Png)
        .expect("PNG to WebP conversion should succeed");
    assert!(matches!(
        webp_result,
        ConversionOutcome::Converted(_, ImageFormat::Webp)
    ));
}

#[test]
fn corrupt_data_is_an_error_when_conversion_runs() {
    let policy = policy(ConversionTarget::Jpg, None, false);
    let corrupt_data = b"\x89PNG\r\n\x1a\nnot an image at all!!!";

    let result = plan_and_convert(policy, corrupt_data, ImageFormat::Png);

    assert!(result.is_err(), "corrupt data should return an error");
}

#[test]
fn explicit_quality_reencodes_matching_jpeg() {
    let policy = policy(ConversionTarget::Jpg, Some(85), false);
    let jpeg_data = create_test_rgb_jpeg();

    let result = plan_and_convert(policy, &jpeg_data, ImageFormat::Jpg)
        .expect("explicit JPEG quality should re-encode matching JPEG");

    assert!(matches!(
        result,
        ConversionOutcome::Converted(_, ImageFormat::Jpg)
    ));
}

#[test]
fn implicit_and_explicit_default_quality_encode_nonmatching_source_identically() {
    let png_data = create_test_rgba_png();
    let implicit = plan_and_convert(
        policy(ConversionTarget::Jpg, None, false),
        &png_data,
        ImageFormat::Png,
    )
    .expect("implicit JPEG quality should convert PNG");
    let explicit = plan_and_convert(
        policy(ConversionTarget::Jpg, Some(85), false),
        &png_data,
        ImageFormat::Png,
    )
    .expect("explicit default JPEG quality should convert PNG");

    let ConversionOutcome::Converted(implicit_bytes, ImageFormat::Jpg) = implicit else {
        panic!("expected implicit JPEG conversion");
    };
    let ConversionOutcome::Converted(explicit_bytes, ImageFormat::Jpg) = explicit else {
        panic!("expected explicit JPEG conversion");
    };
    assert_eq!(implicit_bytes, explicit_bytes);
}

#[test]
fn matching_png_is_always_preserved() {
    let policy = policy(ConversionTarget::Png, None, false);

    assert_eq!(
        policy.plan(ImageFormat::Png),
        ConversionPlan::PreserveMatchingSource
    );
}

#[test]
fn matching_webp_preservation_depends_on_explicit_encoding() {
    let webp_data = create_test_webp();
    let default_policy = policy(ConversionTarget::Webp, None, false);
    assert_eq!(
        default_policy.plan(ImageFormat::Webp),
        ConversionPlan::PreserveMatchingSource
    );

    let quality_policy = policy(ConversionTarget::Webp, Some(85), false);
    assert!(matches!(
        plan_and_convert(quality_policy, &webp_data, ImageFormat::Webp)
            .expect("explicit WebP quality should re-encode matching WebP"),
        ConversionOutcome::Converted(_, ImageFormat::Webp)
    ));

    let lossless_policy = policy(ConversionTarget::Webp, None, true);
    assert!(matches!(
        plan_and_convert(lossless_policy, &webp_data, ImageFormat::Webp)
            .expect("explicit lossless WebP should re-encode matching WebP"),
        ConversionOutcome::Converted(_, ImageFormat::Webp)
    ));
}

#[test]
fn conversion_policy_rejects_invalid_target_settings() {
    assert_eq!(
        ConversionPolicy::try_from(ConversionRequest {
            target: ConversionTarget::Png,
            quality: Some(85),
            lossless: false,
        }),
        Err(ConversionPolicyError::QualityUnsupportedForPng)
    );
    assert_eq!(
        ConversionPolicy::try_from(ConversionRequest {
            target: ConversionTarget::Jpg,
            quality: None,
            lossless: true,
        }),
        Err(ConversionPolicyError::LosslessUnsupportedForTarget {
            target: ConversionTarget::Jpg,
        })
    );
    assert_eq!(
        ConversionPolicy::try_from(ConversionRequest {
            target: ConversionTarget::Webp,
            quality: Some(85),
            lossless: true,
        }),
        Err(ConversionPolicyError::LosslessConflictsWithQuality)
    );
    assert_eq!(
        ConversionPolicy::try_from(ConversionRequest {
            target: ConversionTarget::Jpg,
            quality: Some(0),
            lossless: false,
        }),
        Err(ConversionPolicyError::QualityOutOfRange { quality: 0 })
    );
}

#[test]
fn lossless_webp_conversion_produces_decodable_output() {
    let policy = policy(ConversionTarget::Webp, None, true);
    let photo_data = create_photographic_test_image();

    let result = plan_and_convert(policy, &photo_data, ImageFormat::Png)
        .expect("lossless WebP conversion should succeed");
    let ConversionOutcome::Converted(bytes, ImageFormat::Webp) = result else {
        panic!("expected converted WebP bytes");
    };

    assert!(image::load_from_memory(&bytes).is_ok());
}

/// Constructs a valid policy for tests through the public conversion seam.
fn policy(target: ConversionTarget, quality: Option<u8>, lossless: bool) -> ConversionPolicy {
    ConversionPolicy::try_from(ConversionRequest {
        target,
        quality,
        lossless,
    })
    .expect("test conversion request should be valid")
}

/// Plans conversion for `source_format` through `policy`, asserts that planning
/// routes to decoding, and executes [`PlannedConversion::convert`] on `data`.
fn plan_and_convert(
    policy: ConversionPolicy,
    data: &[u8],
    source_format: ImageFormat,
) -> Result<ConversionOutcome> {
    let plan = policy.plan(source_format);
    let ConversionPlan::Decode(planned) = plan else {
        panic!(
            "expected ConversionPlan::Decode for {source_format:?} under {policy:?}, got {plan:?}"
        );
    };
    planned.convert(data)
}

/// Converts `data` through `policy` and returns the encoded bytes, asserting that
/// planning routes to decode, conversion ran, reported `expected_target`, and
/// produced bytes of that format.
fn convert_bytes(
    policy: ConversionPolicy,
    data: &[u8],
    source_format: ImageFormat,
    expected_target: ImageFormat,
) -> Vec<u8> {
    let outcome = plan_and_convert(policy, data, source_format).unwrap_or_else(|error| {
        panic!("expected {source_format:?} -> {expected_target:?} to succeed: {error:#}")
    });
    let ConversionOutcome::Converted(bytes, actual_target) = outcome else {
        panic!("expected Converted(_, {expected_target:?}) for {source_format:?}, got {outcome:?}");
    };
    assert_eq!(
        actual_target, expected_target,
        "converted outcome should report the requested target format"
    );
    let expected_encoded = match expected_target {
        ImageFormat::Jpg => EncodedImageFormat::Jpeg,
        ImageFormat::Png => EncodedImageFormat::Png,
        ImageFormat::Webp => EncodedImageFormat::WebP,
        other => panic!("unexpected conversion target format {other:?}"),
    };
    assert_eq!(
        image::guess_format(&bytes).expect("converted output should have a recognizable header"),
        expected_encoded,
        "converted bytes should match the requested target format"
    );
    bytes
}

/// Verifies flattening onto white rounds each blended channel to the nearest level
/// rather than truncating it. Every channel value is paired with every alpha, and
/// each result is checked against the blend computed in `f64` and rounded. Channel
/// 1 at alpha 128 blends to 127.502, which truncation turned into 127.
#[test]
fn composite_on_white_rounds_every_channel_and_alpha_to_nearest() {
    let mut source = RgbaImage::new(256, 256);
    for (x, y, pixel) in source.enumerate_pixels_mut() {
        let (channel, alpha) = (x as u8, y as u8);
        *pixel = Rgba([channel, channel, 255 - channel, alpha]);
    }

    let flattened = composite_on_white(&DynamicImage::ImageRgba8(source.clone())).to_rgb8();

    let expected = |channel: u8, alpha: u8| -> u8 {
        let (channel, alpha) = (f64::from(channel), f64::from(alpha));
        ((channel * alpha + 255.0 * (255.0 - alpha)) / 255.0).round() as u8
    };
    for (x, y, pixel) in flattened.enumerate_pixels() {
        let Rgba([r, g, b, a]) = *source.get_pixel(x, y);
        assert_eq!(
            pixel.0,
            [expected(r, a), expected(g, a), expected(b, a)],
            "source {:?}",
            [r, g, b, a]
        );
    }
    assert_eq!(flattened.get_pixel(1, 128).0[0], 128);
}
