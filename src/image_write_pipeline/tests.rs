//! Tests for discovering and emitting archive images incrementally.

use super::*;
use crate::conversion::{ConversionRequest, ConversionTarget};
use crate::test_support::{
    FailAfterReader, MINIMAL_PNG, animated_gif, pipeline_accepting, pipeline_converting,
    temp_test_dir,
};
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::PathBuf;

struct AssertOutputBeforeTailReader {
    cursor: Cursor<Vec<u8>>,
    expected_output: PathBuf,
    checked: bool,
}

impl AssertOutputBeforeTailReader {
    /// Creates a reader that verifies earlier emission after its evidence prefix.
    fn new(data: Vec<u8>, expected_output: PathBuf) -> Self {
        Self {
            cursor: Cursor::new(data),
            expected_output,
            checked: false,
        }
    }
}

impl Read for AssertOutputBeforeTailReader {
    /// Verifies earlier outputs before reading beyond this source's evidence prefix.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cursor.position() >= 1027 && !self.checked {
            assert!(
                self.expected_output.exists(),
                "earlier prepared images should be emitted before the third payload tail"
            );
            self.checked = true;
        }
        self.cursor.read(buffer)
    }
}

/// Writes buffered test fixtures through the scoped production reader seam.
fn write_sources(
    pipeline: &ImageWritePipeline,
    placement: &OutputPlacement,
    sources: Vec<(ArchiveImageSource, Vec<u8>)>,
) -> ImageWriteOutcome {
    pipeline.write_from(placement, |visitor| {
        for (source, data) in sources {
            visitor.visit(source, &mut Cursor::new(data))?;
        }
        Ok(())
    })
}

/// Creates one named buffered source for a pipeline interface test.
fn named_source(data: impl Into<Vec<u8>>, source_name: &str) -> (ArchiveImageSource, Vec<u8>) {
    (ArchiveImageSource::named(source_name), data.into())
}

/// Creates one MIME-labelled buffered source for a pipeline interface test.
fn mime_source(
    data: impl Into<Vec<u8>>,
    source_name: &str,
    mime: &str,
) -> (ArchiveImageSource, Vec<u8>) {
    (
        ArchiveImageSource::named(source_name).with_mime(mime),
        data.into(),
    )
}

/// Runs one required-cover attempt through the required-cover scope.
///
/// Returns the scope's answer to "has this scope written a cover?" after the
/// attempt, beside the facts the scope folded, so a per-attempt test can assert
/// both. An emission failure comes back as the scope's failure, carrying whatever
/// the attempt recorded before it.
fn attempt_required_cover(
    pipeline: &ImageWritePipeline,
    placement: &OutputPlacement,
    manifest_path: &str,
    mime: &str,
    reader: &mut dyn Read,
) -> ImageWriteOutcome<(bool, DocumentExtractionFacts)> {
    let mut has_written_cover = None;
    let result = pipeline.write_required_cover(placement, |cover_scope| {
        cover_scope.attempt(manifest_path, mime, reader)?;
        has_written_cover = Some(cover_scope.has_written_cover());
        Ok(())
    })?;
    Ok((
        has_written_cover.expect("the cover scope should have run its one attempt"),
        result,
    ))
}

/// Proves a defaulted cover is emitted under the format it was defaulted to.
///
/// That the payload defaults to JPEG at all, and that the whole payload is read,
/// are Archive image discovery's facts and are asserted as values there. What
/// only this seam shows is the rest of the journey: the defaulting warning
/// survives the fold into the cover outcome, and the bytes land under the
/// defaulted format's extension rather than the `.png` in the source name.
#[test]
fn required_cover_defaults_unidentified_evidence_to_jpeg_and_emits_it() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-default-jpeg");
    let pipeline = pipeline_accepting([ImageFormat::Jpg]);
    let original = vec![0x5a; 4096];
    let mut reader = Cursor::new(original.clone());

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        "OPS/cover.png",
        "application/octet-stream",
        &mut reader,
    )
    .expect("required cover write should succeed");

    assert!(
        has_written_cover,
        "a readable required cover should be a written cover"
    );
    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().gifs_routed(), 0);
    assert_eq!(result.tally().converted(), 0);
    assert_eq!(result.tally().conversion_skipped(), 0);
    // Recorded as a cover, not as a normal image: that pair is exactly what
    // the outcome accumulator reads off the folded tallies to classify a
    // cover-only run's output as covers (`extraction_run_observation.rs`,
    // `ExtractionRunOutcomeAccumulator::finish`). It holds
    // because the required-cover path records covers, so a change that recorded
    // this image as a normal image would misreport the document as containing
    // normal images — which is what these assertions are here to catch. Do not
    // remove them as unfailable; the invariant they guard belongs to the code
    // under test, not to the fixture.
    assert_eq!(result.tally().covers(), 1);
    assert_eq!(result.tally().normal_images(), 0);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::CoverDefaultToJpeg {
            mime: "application/octet-stream".to_string(),
        }]
    );
    assert_eq!(fs::read(temp_dir.join("sample.jpg")).unwrap(), original);
    assert!(!temp_dir.join("sample.png").exists());
}

/// Pins that a filtered cover leaves the cover search open.
///
/// Discovery cannot produce this fact: it reports that the cover's format was
/// filtered, and whether that leaves the scope without a written cover is the
/// pipeline's. The pair below — a filtered cover and a failed acquisition both
/// write nothing — is the whole contract the EPUB cover hand-over loop is built
/// on, which is why it stays here after the surrounding assertions moved down to
/// Archive image discovery's own tests.
///
/// Rewritten from the old rule, under which a filtered cover completed the cover
/// decision and ended the search (ADR-0023).
#[test]
fn required_cover_filtered_without_emission_leaves_no_written_cover() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-filter");
    let pipeline = pipeline_accepting([ImageFormat::Png]);
    let mut reader = Cursor::new(vec![0xff; 4096]);
    reader.get_mut()[..3].copy_from_slice(b"\xFF\xD8\xFF");

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        "OPS/cover.jpg",
        "image/jpeg",
        &mut reader,
    )
    .expect("format filtering should be a normal cover outcome");

    assert!(
        !has_written_cover,
        "a filtered cover should hand over to the next candidate"
    );
    assert_eq!(result.tally().emitted(), 0);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::UnsupportedCoverFormat {
            format: ImageFormat::Jpg,
        }]
    );
}

/// Pins that a failed acquisition leaves the cover search open.
///
/// The counterpart to the test above: the hand-over loop only tries another
/// candidate because a failed acquisition writes no cover, so the scope's answer
/// is asserted rather than inferred from the warning it happens to carry.
#[test]
fn required_cover_acquisition_failure_permits_another_candidate() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-tail-failure");
    let pipeline = pipeline_accepting([ImageFormat::Jpg]);
    let mut reader = FailAfterReader::new(vec![0; 2048], 1100);

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        "OPS/cover.bin",
        "application/octet-stream",
        &mut reader,
    )
    .expect("a cover acquisition failure should be a typed outcome");

    assert!(
        !has_written_cover,
        "a tail read failure should permit another cover candidate"
    );
    assert_eq!(result.tally().emitted(), 0);
}

/// Proves an unsupported cover conversion still writes the cover, in its original
/// format, as a conversion-skipped cover that the scope reports as written.
///
/// Rewritten from the old rule, under which the attempt completed without writing
/// and with a cover-only warning variant (ADR-0023).
#[test]
fn required_cover_conversion_skip_is_a_written_cover_in_its_original_bytes() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-conversion-skip");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Svg]),
        ConversionTarget::Png,
        None,
    );
    let mut reader = Cursor::new(b"<svg/>".to_vec());

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        "OPS/cover.svg",
        "image/svg+xml",
        &mut reader,
    )
    .expect("unsupported cover conversion should be a normal outcome");

    assert!(
        has_written_cover,
        "a conversion-skipped cover should be a written cover"
    );
    assert_eq!(result.tally().covers(), 1);
    assert_eq!(result.tally().conversion_skipped(), 1);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ConversionSkipped {
            source_name: "OPS/cover.svg".to_string(),
            format: ImageFormat::Svg,
        }]
    );
    assert_eq!(fs::read(temp_dir.join("sample.svg")).unwrap(), b"<svg/>");
}

/// Proves a failed cover conversion still writes the cover in its original bytes,
/// as a conversion-skipped cover whose warning names the cover's source image.
///
/// Rewritten from the old rule, under which the attempt completed without writing
/// and with a cover-only warning variant (ADR-0023).
#[test]
fn required_cover_conversion_failure_is_a_written_cover_in_its_original_bytes() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-conversion-failure");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Png]),
        ConversionTarget::Jpg,
        None,
    );
    let corrupt_png = b"\x89PNG\r\n\x1A\ninvalid";
    let mut reader = Cursor::new(corrupt_png.to_vec());

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        "OPS/cover.png",
        "image/png",
        &mut reader,
    )
    .expect("cover conversion failure should be a normal outcome");

    assert!(
        has_written_cover,
        "a cover written after a failed conversion should be a written cover"
    );
    assert_eq!(result.tally().covers(), 1);
    assert_eq!(result.tally().conversion_skipped(), 1);
    assert!(matches!(
        result.warnings(),
        [DocumentExtractionWarning::ConversionFailed { source_name, detail }]
            if source_name == "OPS/cover.png" && detail == "Failed to decode image"
    ));
    assert_eq!(fs::read(temp_dir.join("sample.png")).unwrap(), corrupt_png);
}

/// Proves an animated GIF under conversion is written whole, as a conversion-skipped
/// image, beside a warning that names it and says why (audit L7, ADR-0034).
///
/// A still GIF in the same document converts, so the test also shows the fallback is
/// decided per image from its bytes, not from the GIF format.
#[test]
fn animated_gif_under_conversion_is_kept_in_its_original_bytes() {
    let temp_dir = temp_test_dir("pipeline", "animated-gif-conversion");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Gif]),
        ConversionTarget::Png,
        None,
    );
    let animated = animated_gif(2);

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![
            named_source(animated.clone(), "word/media/image1.gif"),
            named_source(animated_gif(1), "word/media/image2.gif"),
        ],
    )
    .expect("an animated GIF should be emitted");

    assert_eq!(result.tally().emitted(), 2);
    assert_eq!(result.tally().conversion_skipped(), 1);
    assert_eq!(result.tally().converted(), 1);
    assert!(matches!(
        result.warnings(),
        [DocumentExtractionWarning::AnimatedConversionSkipped { source_name, format: ImageFormat::Gif }]
            if source_name == "word/media/image1.gif"
    ));
    assert_eq!(fs::read(temp_dir.join("sample_1.gif")).unwrap(), animated);
    assert!(temp_dir.join("sample_2.png").exists());
}

/// Proves an animated GIF cover under conversion is a written cover in its original
/// bytes, counted as a conversion-skipped cover, the way ADR-0023 treats any cover
/// whose conversion falls back.
#[test]
fn required_animated_gif_cover_is_a_written_cover_in_its_original_bytes() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-animated-gif");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Gif]),
        ConversionTarget::Jpg,
        None,
    );
    let animated = animated_gif(2);
    let mut reader = Cursor::new(animated.clone());

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        "OPS/cover.gif",
        "image/gif",
        &mut reader,
    )
    .expect("an animated cover should be a normal outcome");

    assert!(has_written_cover);
    assert_eq!(result.tally().covers(), 1);
    assert_eq!(result.tally().conversion_skipped(), 1);
    assert!(matches!(
        result.warnings(),
        [DocumentExtractionWarning::AnimatedConversionSkipped { source_name, .. }]
            if source_name == "OPS/cover.gif"
    ));
    assert_eq!(fs::read(temp_dir.join("sample.gif")).unwrap(), animated);
}

#[test]
fn required_gif_cover_routes_without_conversion() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-gif-routing");
    let gif_dir = temp_dir.join("gifs");
    let output_dir = temp_dir.join("images");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Gif]),
        ConversionTarget::Png,
        Some(gif_dir.clone()),
    );
    let mut reader = Cursor::new(b"GIF89a".to_vec());

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&output_dir, "sample"),
        "OPS/cover.gif",
        "image/gif",
        &mut reader,
    )
    .expect("routed required GIF should be emitted");

    assert!(
        has_written_cover,
        "a cover routed to the GIF destination should be a written cover"
    );
    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().gifs_routed(), 1);
    assert_eq!(result.tally().converted(), 0);
    assert!(result.warnings().is_empty());
    assert_eq!(fs::read(gif_dir.join("sample.gif")).unwrap(), b"GIF89a");
    assert!(!output_dir.exists());
}

/// Proves an emitted file is named from the format its payload was identified as.
///
/// One representative payload rather than one per signature. That every
/// signature is recognized is asserted over values in Archive image discovery's
/// tests, and that every format has the canonical extension it does is asserted
/// in the Image format module's, so a second row here would walk both through a
/// filesystem to learn nothing new. WEBP is chosen because it is nowhere else in
/// this module, and the source is named `.bin` so the emitted name can only have
/// come from the identified format.
///
/// The cost is stated in the ticket and worth repeating: eleven of the twelve
/// formats no longer have a single test walking payload to filename end to end.
/// That composition is sound but it is now a composition, not an observation.
#[test]
fn emitted_file_is_named_from_the_identified_format() {
    let temp_dir = temp_test_dir("pipeline", "format-derived-output-name");
    let pipeline = pipeline_accepting(ImageFormat::all_set());
    let payload = b"RIFF\x00\x00\x00\x00WEBP payload".to_vec();

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![named_source(payload.clone(), "word/media/image.bin")],
    )
    .expect("magic-identified image should be emitted");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().gifs_routed(), 0);
    assert_eq!(result.tally().converted(), 0);
    assert_eq!(result.tally().conversion_skipped(), 0);
    assert!(result.tally().normal_images() > 0);
    assert!(result.warnings().is_empty());
    assert_eq!(fs::read(temp_dir.join("sample.webp")).unwrap(), payload);
}

#[test]
fn magic_evidence_outranks_conflicting_extension_and_mime() {
    let temp_dir = temp_test_dir("pipeline", "magic-precedence");
    let pipeline = pipeline_accepting(ImageFormat::all_set());

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![mime_source(
            MINIMAL_PNG,
            "word/media/image.jpg",
            "image/gif",
        )],
    )
    .expect("magic-identified image should be emitted");

    assert_eq!(result.tally().emitted(), 1);
    assert!(result.warnings().is_empty());
    assert_eq!(fs::read(temp_dir.join("sample.png")).unwrap(), MINIMAL_PNG);
    assert!(!temp_dir.join("sample.jpg").exists());
    assert!(!temp_dir.join("sample.gif").exists());
}

/// Proves a payload larger than the evidence window reaches disk whole.
///
/// The reader-position assertion this test used to carry is Archive image
/// discovery's two-phase-read fact and is asserted over values there. What
/// survives here is the on-disk consequence, and the varying tail is what makes
/// it evidence: a payload rebuilt from the wrong offset cannot compare equal by
/// accident. Incremental *ordering* is a different fact, pinned separately by
/// `earlier_images_are_emitted_before_third_payload_is_fully_read`.
#[test]
fn accepted_source_reuses_its_evidence_prefix_and_emits_the_complete_payload() {
    let temp_dir = temp_test_dir("pipeline", "normal-images");
    let pipeline = pipeline_accepting([ImageFormat::Png]);
    let mut original = vec![0; 4096];
    original[..MINIMAL_PNG.len()].copy_from_slice(MINIMAL_PNG);
    for (index, byte) in original[MINIMAL_PNG.len()..].iter_mut().enumerate() {
        *byte = (index % 251) as u8;
    }
    let mut reader = Cursor::new(original.clone());

    let result = pipeline
        .write_from(&OutputPlacement::new(&temp_dir, "sample"), |visitor| {
            visitor.visit(
                ArchiveImageSource::named("word/media/image.bin"),
                &mut reader,
            )
        })
        .expect("normal image write should succeed");

    assert_eq!(result.tally().emitted(), 1);
    assert!(result.tally().normal_images() > 0);
    assert!(result.warnings().is_empty());
    assert_eq!(fs::read(temp_dir.join("sample.png")).unwrap(), original);
}

/// Proves a discovery outcome that emits nothing contributes nothing to the run.
///
/// *Why* each of these sources is non-emitting — a format outside the allow-set,
/// evidence that identifies no format — is decided in Archive image discovery
/// from the source's Image write purpose, and asserted as values there. This is
/// the part only the fold can show: such an outcome moves no count and claims no
/// normal output.
///
/// It is asserted from the result rather than from the absence of the output
/// directory. The directory is absent before the pipeline runs (see
/// `temp_test_dir`), so checking for it would pass even if nothing ran at all;
/// counts that stayed at zero cannot.
#[test]
fn non_emitting_discovery_outcomes_move_no_counts() {
    let temp_dir = temp_test_dir("pipeline", "non-emitting-outcomes");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![
            // Identified, then filtered out by the allow-set.
            named_source(b"GIF89a payload".as_slice(), "word/media/animation.gif"),
            // No magic, extension or MIME evidence identifies a format.
            named_source(b"<document/>".as_slice(), "word/document.xml"),
        ],
    )
    .expect("non-emitting sources should be a normal pipeline outcome");

    assert_eq!(result.tally().emitted(), 0);
    assert_eq!(result.tally().gifs_routed(), 0);
    assert_eq!(result.tally().converted(), 0);
    assert_eq!(result.tally().conversion_skipped(), 0);
    assert_eq!(result.tally().normal_images(), 0);
    assert!(result.warnings().is_empty());
}

#[test]
fn failed_normal_emission_does_not_report_normal_output() {
    let temp_dir = temp_test_dir("pipeline", "failed-normal-emission-purpose");
    let blocked_output = temp_dir.join("not-a-directory");
    fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
    fs::write(&blocked_output, b"occupied").expect("blocking file should be creatable");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let failure = write_sources(
        &pipeline,
        &OutputPlacement::new(&blocked_output, "sample"),
        vec![named_source(MINIMAL_PNG, "word/media/image.png")],
    )
    .expect_err("failed Image file emission should abort the pipeline");

    assert_eq!(failure.partial.tally().emitted(), 0);
    assert_eq!(failure.partial.tally().normal_images(), 0);
    assert!(!blocked_output.join("sample.png").exists());
}

/// Pins extension-fallback warning order when later payload acquisition fails.
#[test]
fn extension_fallback_warning_precedes_tail_failure_and_later_source_emits() {
    let temp_dir = temp_test_dir("pipeline", "tail-read-failure");
    let pipeline = pipeline_accepting([ImageFormat::Png]);
    let failing_payload = vec![0; 2048];
    let mut failing_source = FailAfterReader::new(failing_payload, 1100);
    let mut valid_source = Cursor::new(MINIMAL_PNG);

    let result = pipeline
        .write_from(&OutputPlacement::new(&temp_dir, "sample"), |visitor| {
            visitor.visit(
                ArchiveImageSource::named("word/media/broken.png").with_mime("image/jpeg"),
                &mut failing_source,
            )?;
            visitor.visit(
                ArchiveImageSource::named("word/media/valid.png"),
                &mut valid_source,
            )?;
            Ok(())
        })
        .expect("a later readable source should still be emitted");

    assert_eq!(result.tally().emitted(), 1);
    assert!(matches!(
        result.warnings(),
        [
            DocumentExtractionWarning::ExtensionFallback {
                source_name: extension_source_name,
                format: ImageFormat::Png,
            },
            DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
                source_name: acquisition_source_name,
                detail,
            }
        ] if extension_source_name == "word/media/broken.png"
            && acquisition_source_name == "word/media/broken.png"
            && detail == "injected archive resource failure"
    ));
    assert_eq!(fs::read(temp_dir.join("sample.png")).unwrap(), MINIMAL_PNG);
    assert!(!temp_dir.join("sample_1.png").exists());
}

#[test]
fn bom_prefixed_svg_at_end_of_evidence_window_is_discovered() {
    let temp_dir = temp_test_dir("pipeline", "svg-evidence-window");
    let pipeline = pipeline_accepting([ImageFormat::Svg]);
    let mut svg = b"\xEF\xBB\xBF".to_vec();
    svg.extend(std::iter::repeat_n(b' ', 1019));
    svg.extend_from_slice(b"<svg>");
    assert_eq!(svg.len(), 1027);

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![named_source(svg.clone(), "word/media/vector.bin")],
    )
    .expect("the full SVG evidence window should be inspected");

    assert_eq!(result.tally().emitted(), 1);
    assert!(result.warnings().is_empty());
    assert_eq!(fs::read(temp_dir.join("sample.svg")).unwrap(), svg);
}

#[test]
fn multiple_sources_keep_discovery_warnings_before_conversion_warnings() {
    let temp_dir = temp_test_dir("pipeline", "phase-ordered-warnings");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Svg, ImageFormat::Png]),
        ConversionTarget::Png,
        None,
    );

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![
            named_source(b"not really svg".as_slice(), "media/first.svg"),
            named_source(b"not really png".as_slice(), "media/second.png"),
        ],
    )
    .expect("both accepted sources should be emitted");

    assert_eq!(result.tally().emitted(), 2);
    assert_eq!(result.tally().conversion_skipped(), 1);
    assert_eq!(
        result.warnings(),
        &[
            DocumentExtractionWarning::ExtensionFallback {
                source_name: "media/first.svg".to_string(),
                format: ImageFormat::Svg,
            },
            DocumentExtractionWarning::ExtensionFallback {
                source_name: "media/second.png".to_string(),
                format: ImageFormat::Png,
            },
            DocumentExtractionWarning::ConversionSkipped {
                source_name: "media/first.svg".to_string(),
                format: ImageFormat::Svg,
            },
        ]
    );
    assert_eq!(
        fs::read(temp_dir.join("sample_1.svg")).unwrap(),
        b"not really svg"
    );
    assert_eq!(
        fs::read(temp_dir.join("sample_2.png")).unwrap(),
        b"not really png"
    );
}

#[test]
fn earlier_images_are_emitted_before_third_payload_is_fully_read() {
    let temp_dir = temp_test_dir("pipeline", "two-image-lookahead");
    let pipeline = pipeline_accepting([ImageFormat::Png]);
    let mut first = Cursor::new(MINIMAL_PNG);
    let mut second = Cursor::new(MINIMAL_PNG);
    let mut third_payload = vec![0; 2048];
    third_payload[..8].copy_from_slice(b"\x89PNG\r\n\x1A\n");
    let mut third = AssertOutputBeforeTailReader::new(third_payload, temp_dir.join("sample_1.png"));

    let result = pipeline
        .write_from(&OutputPlacement::new(&temp_dir, "sample"), |visitor| {
            visitor.visit(ArchiveImageSource::named("first.png"), &mut first)?;
            visitor.visit(ArchiveImageSource::named("second.png"), &mut second)?;
            visitor.visit(ArchiveImageSource::named("third.png"), &mut third)?;
            Ok(())
        })
        .expect("three images should be emitted incrementally");

    assert!(third.checked);
    assert_eq!(result.tally().emitted(), 3);
    assert!(temp_dir.join("sample_1.png").exists());
    assert!(temp_dir.join("sample_2.png").exists());
    assert!(temp_dir.join("sample_3.png").exists());
}

/// Proves extension evidence outranks MIME and returns the exact fallback warning.
#[test]
fn path_extension_outranks_mime_and_emits_fallback_warning() {
    let temp_dir = temp_test_dir("pipeline", "extension-fallback");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![mime_source(
            b"not actually a png".as_slice(),
            "word/media/image.png",
            "image/jpeg",
        )],
    )
    .expect("extension fallback image should be written");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ExtensionFallback {
            source_name: "word/media/image.png".to_string(),
            format: ImageFormat::Png,
        }]
    );
    assert_eq!(
        fs::read(temp_dir.join("sample.png")).unwrap(),
        b"not actually a png"
    );
    assert!(!temp_dir.join("sample.jpg").exists());
}

#[test]
fn every_unreadable_normal_source_warns_whatever_its_name() {
    let temp_dir = temp_test_dir("pipeline", "unreadable-source-warns");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    // A source name never decides where a file is written, so a name carrying
    // `..` is no reason to drop the warning for a source that could not be opened.
    let result = pipeline
        .write_from(&OutputPlacement::new(&temp_dir, "sample"), |visitor| {
            visitor.unreadable(
                ArchiveImageSource::named("../outside.png"),
                "escaping source could not be opened",
            );
            visitor.unreadable(
                ArchiveImageSource::named("word/media/image.png"),
                "ordinary source could not be opened",
            );
            Ok(())
        })
        .expect("unreadable sources should remain non-fatal");

    assert_eq!(result.tally().emitted(), 0);
    assert_eq!(result.tally().normal_images(), 0);
    assert_eq!(
        result.warnings(),
        &[
            DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
                source_name: "../outside.png".to_string(),
                detail: "escaping source could not be opened".to_string(),
            },
            DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
                source_name: "word/media/image.png".to_string(),
                detail: "ordinary source could not be opened".to_string(),
            },
        ]
    );
}

#[test]
fn normal_conversion_skip_writes_original_and_preserves_warning_order() {
    let temp_dir = temp_test_dir("pipeline", "normal-conversion-skip");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Svg]),
        ConversionTarget::Png,
        None,
    );

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![named_source(
            b"not really svg".as_slice(),
            "media/image.svg",
        )],
    )
    .expect("normal conversion skip should preserve original bytes");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().conversion_skipped(), 1);
    assert_eq!(
        result.warnings(),
        &[
            DocumentExtractionWarning::ExtensionFallback {
                source_name: "media/image.svg".to_string(),
                format: ImageFormat::Svg,
            },
            DocumentExtractionWarning::ConversionSkipped {
                source_name: "media/image.svg".to_string(),
                format: ImageFormat::Svg,
            },
        ]
    );
    assert!(temp_dir.join("sample.svg").exists());
}

#[test]
fn normal_conversion_failure_writes_original_and_counts_skip() {
    let temp_dir = temp_test_dir("pipeline", "normal-conversion-failure");
    let original = b"\x89PNG\r\n\x1A\nnot a valid png".to_vec();
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Png]),
        ConversionTarget::Jpg,
        None,
    );

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![named_source(original.clone(), "image.png")],
    )
    .expect("normal conversion failure should preserve original bytes");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().converted(), 0);
    assert_eq!(result.tally().conversion_skipped(), 1);
    assert!(matches!(
        result.warnings(),
        [DocumentExtractionWarning::ConversionFailed { source_name, detail }]
            if source_name == "image.png" && detail == "Failed to decode image"
    ));
    assert_eq!(fs::read(temp_dir.join("sample.png")).unwrap(), original);
}

/// Pins the invariant that an unconfigured Image write policy produces no
/// conversion or GIF-routing counts.
///
/// A GIF is included deliberately: with no GIF destination it must land in the
/// normal output directory and leave `gifs_routed` at zero, which is the half of
/// the invariant a PNG-only fixture cannot observe.
#[test]
fn unconfigured_policy_produces_no_conversion_or_routing_counts() {
    let temp_dir = temp_test_dir("pipeline", "unconfigured-policy-counts");
    let png = MINIMAL_PNG.to_vec();
    let gif = b"GIF89a unrouted payload".to_vec();
    let pipeline = pipeline_accepting([ImageFormat::Png, ImageFormat::Gif]);

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![
            named_source(png.clone(), "media/image1.png"),
            named_source(gif.clone(), "media/image2.gif"),
        ],
    )
    .expect("accepted sources should be written without conversion or routing");

    assert_eq!(result.tally().emitted(), 2);
    assert_eq!(result.tally().converted(), 0);
    assert_eq!(result.tally().conversion_skipped(), 0);
    assert_eq!(result.tally().gifs_routed(), 0);
    assert!(result.tally().normal_images() > 0);
    assert!(result.warnings().is_empty());
    assert_eq!(fs::read(temp_dir.join("sample_1.png")).unwrap(), png);
    assert_eq!(fs::read(temp_dir.join("sample_2.gif")).unwrap(), gif);
}

#[test]
fn matching_conversion_target_preserves_original_without_conversion_count() {
    let temp_dir = temp_test_dir("pipeline", "matching-conversion-target");
    let original = b"accepted through extension fallback".to_vec();
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Png]),
        ConversionTarget::Png,
        None,
    );

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![named_source(original.clone(), "image.png")],
    )
    .expect("matching target should preserve source bytes");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().converted(), 0);
    assert_eq!(result.tally().conversion_skipped(), 0);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ExtensionFallback {
            source_name: "image.png".to_string(),
            format: ImageFormat::Png,
        }]
    );
    assert_eq!(fs::read(temp_dir.join("sample.png")).unwrap(), original);
}

/// Verifies routed GIF emission retains exact bytes and complete count semantics.
#[test]
fn routed_gif_bypasses_conversion() {
    let temp_dir = temp_test_dir("pipeline", "gif-routing");
    let gif_dir = temp_dir.join("gifs");
    let output_dir = temp_dir.join("images");
    let original = b"GIF89a routed payload".to_vec();
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Gif]),
        ConversionTarget::Png,
        Some(gif_dir.clone()),
    );

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&output_dir, "sample"),
        vec![named_source(original.clone(), "media/image.gif")],
    )
    .expect("routed GIF should be written without conversion");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().gifs_routed(), 1);
    assert_eq!(result.tally().converted(), 0);
    assert_eq!(result.tally().conversion_skipped(), 0);
    assert!(result.tally().normal_images() > 0);
    assert!(result.warnings().is_empty());
    assert_eq!(fs::read(gif_dir.join("sample.gif")).unwrap(), original);
    assert!(!output_dir.exists());
}

#[test]
fn mime_is_used_only_after_magic_and_extension_evidence_fail() {
    let temp_dir = temp_test_dir("pipeline", "mime-source");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![mime_source(
            b"unknown bytes".as_slice(),
            "media/image.bin",
            "image/png",
        )],
    )
    .expect("MIME-identified image should be written");

    assert_eq!(result.tally().emitted(), 1);
    assert!(result.warnings().is_empty());
    assert_eq!(
        fs::read(temp_dir.join("sample.png")).unwrap(),
        b"unknown bytes"
    );
}

#[test]
fn constructed_results_carry_their_facts_through_the_fold() {
    let earlier_warning = DocumentExtractionWarning::UnsupportedCoverFormat {
        format: ImageFormat::Emf,
    };
    let later_warning = DocumentExtractionWarning::ConversionFailed {
        source_name: "OPS/cover.png".to_string(),
        detail: "encoder rejected the payload".to_string(),
    };
    // One converted cover first, then three normal images in the three counted
    // roles, so every total draws on the side or sides it should.
    let mut earlier_tally = EmittedImageTally::default();
    earlier_tally.record_cover(TallyRole::Converted);
    let mut earlier = DocumentExtractionFacts::new(earlier_tally, vec![earlier_warning.clone()]);

    let mut later_tally = EmittedImageTally::default();
    later_tally.record_normal_image(TallyRole::RoutedGif);
    later_tally.record_normal_image(TallyRole::Converted);
    later_tally.record_normal_image(TallyRole::ConversionSkipped);
    earlier.append(DocumentExtractionFacts::new(
        later_tally,
        vec![later_warning.clone()],
    ));

    assert_eq!(earlier.tally().covers(), 1);
    assert_eq!(earlier.tally().normal_images(), 3);
    assert_eq!(earlier.tally().emitted(), 4);
    assert_eq!(earlier.tally().gifs_routed(), 1);
    assert_eq!(earlier.tally().converted(), 2);
    assert_eq!(earlier.tally().conversion_skipped(), 1);
    assert_eq!(earlier.warnings(), &[earlier_warning, later_warning]);
}

/// Builds an Image write policy accepting every format, for direct preparation tests.
fn preparation_policy(
    target: Option<ConversionTarget>,
    gif_output: Option<PathBuf>,
) -> ImageWritePolicy {
    let conversion = target.map(|target| {
        ConversionPolicy::try_from(ConversionRequest {
            target,
            quality: None,
            lossless: false,
        })
        .expect("test conversion request should be valid")
    });
    ImageWritePolicy::new(ImageFormat::all_set(), conversion, gif_output)
}

/// Encodes a small, fully decodable PNG so conversion has real pixels to work on.
fn decodable_png() -> Vec<u8> {
    let mut encoded = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::new(2, 2))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .expect("test PNG should encode");
    encoded.into_inner()
}

/// The diagnostic name every [`accepted`] image carries, so a fallback test can
/// check that preparation hands it back for the warning.
const ACCEPTED_SOURCE_NAME: &str = "media/accepted.bin";

/// Builds the accepted image preparation receives from Archive image discovery.
fn accepted(data: &[u8], format: ImageFormat) -> AcceptedImage {
    AcceptedImage {
        source_name: ACCEPTED_SOURCE_NAME.to_string(),
        data: data.to_vec(),
        format,
    }
}

#[test]
fn preparation_routes_a_gif_to_its_destination_before_conversion() {
    let policy = preparation_policy(Some(ConversionTarget::Png), Some(PathBuf::from("gifs")));

    let prepared = prepare_image_for_write(accepted(b"GIF89a", ImageFormat::Gif), &policy);

    assert!(matches!(
        prepared,
        ImagePreparation {
            image: PreparedImage {
                ref data,
                format: ImageFormat::Gif,
                role: EmittedImageRole::RoutedGif(destination),
            },
            conversion_warning: None,
        } if data == b"GIF89a" && destination == Path::new("gifs")
    ));
}

#[test]
fn preparation_converts_a_decodable_source_to_the_target() {
    let policy = preparation_policy(Some(ConversionTarget::Jpg), None);

    let prepared = prepare_image_for_write(accepted(&decodable_png(), ImageFormat::Png), &policy);

    assert!(matches!(
        prepared,
        ImagePreparation {
            image: PreparedImage {
                ref data,
                format: ImageFormat::Jpg,
                role: EmittedImageRole::Converted,
            },
            conversion_warning: None,
        } if data.starts_with(b"\xFF\xD8\xFF")
    ));
}

#[test]
fn preparation_preserves_a_source_already_in_the_target_format() {
    let policy = preparation_policy(Some(ConversionTarget::Png), None);

    let prepared = prepare_image_for_write(accepted(MINIMAL_PNG, ImageFormat::Png), &policy);

    assert!(matches!(
        prepared,
        ImagePreparation {
            image: PreparedImage {
                ref data,
                format: ImageFormat::Png,
                role: EmittedImageRole::Preserved,
            },
            conversion_warning: None,
        } if data == MINIMAL_PNG
    ));
}

#[test]
fn preparation_without_a_conversion_policy_preserves_the_image() {
    let policy = preparation_policy(None, None);

    let prepared = prepare_image_for_write(accepted(MINIMAL_PNG, ImageFormat::Png), &policy);

    assert!(matches!(
        prepared,
        ImagePreparation {
            image: PreparedImage {
                format: ImageFormat::Png,
                role: EmittedImageRole::Preserved,
                ..
            },
            conversion_warning: None,
        }
    ));
}

/// Proves preparation resolves an unsupported conversion itself: the original
/// bytes come back as a conversion-skipped image with one warning naming the source.
///
/// Rewritten from the separate fallback case a visitor had to resolve (ADR-0023).
#[test]
fn preparation_falls_back_to_original_bytes_for_an_unsupported_source() {
    let policy = preparation_policy(Some(ConversionTarget::Png), None);

    let prepared = prepare_image_for_write(accepted(b"<svg/>", ImageFormat::Svg), &policy);

    assert!(matches!(
        prepared,
        ImagePreparation {
            image: PreparedImage {
                ref data,
                format: ImageFormat::Svg,
                role: EmittedImageRole::ConversionSkipped,
            },
            conversion_warning: Some(DocumentExtractionWarning::ConversionSkipped {
                ref source_name,
                format: ImageFormat::Svg,
            }),
        } if source_name == ACCEPTED_SOURCE_NAME && data == b"<svg/>"
    ));
}

/// Proves preparation resolves a failed conversion itself: the original bytes come
/// back as a conversion-skipped image with one warning naming the source and the
/// error's detail.
///
/// Rewritten from the separate fallback case a visitor had to resolve (ADR-0023).
#[test]
fn preparation_falls_back_with_the_error_detail_when_conversion_fails() {
    let policy = preparation_policy(Some(ConversionTarget::Jpg), None);

    let prepared = prepare_image_for_write(accepted(MINIMAL_PNG, ImageFormat::Png), &policy);

    assert!(matches!(
        prepared,
        ImagePreparation {
            image: PreparedImage {
                ref data,
                format: ImageFormat::Png,
                role: EmittedImageRole::ConversionSkipped,
            },
            conversion_warning: Some(DocumentExtractionWarning::ConversionFailed {
                ref source_name,
                ref detail,
            }),
        } if source_name == ACCEPTED_SOURCE_NAME && data == MINIMAL_PNG && !detail.is_empty()
    ));
}

/// Proves an unavailable cover payload leaves no written cover and carries its
/// acquisition warning.
///
/// Nothing is read or written: the adapter could not open the payload, so the
/// pipeline records why and leaves the next candidate to EPUB cover extraction.
#[test]
fn unavailable_required_cover_writes_no_cover_and_keeps_its_acquisition_warning() {
    let temp_dir = temp_test_dir("pipeline", "required-cover-unavailable");
    let pipeline = pipeline_accepting(ImageFormat::all_set());
    let mut has_written_cover = None;

    let result = pipeline
        .write_required_cover(&OutputPlacement::new(&temp_dir, "sample"), |cover_scope| {
            cover_scope.unreadable("OPS/cover.jpg", "entry is missing");
            has_written_cover = Some(cover_scope.has_written_cover());
            Ok(())
        })
        .expect("an unavailable required cover should not fail the cover scope");

    assert_eq!(
        has_written_cover,
        Some(false),
        "an unavailable required cover should leave the cover search open"
    );
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
            source_name: "OPS/cover.jpg".to_string(),
            detail: "entry is missing".to_string(),
        }]
    );
    assert_eq!(result.tally().emitted(), 0);
    assert_eq!(result.tally().normal_images(), 0);
}

/// Proves the cover scope folds normal fallback facts after the cover attempts' facts.
///
/// The fallback's single image is named singularly, as a separate normal-image
/// traversal would name it, and is recorded as a normal image rather than a cover.
#[test]
fn cover_scope_appends_fallback_facts_after_cover_attempt_facts() {
    let temp_dir = temp_test_dir("pipeline", "cover-scope-fallback-order");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = pipeline
        .write_required_cover(&OutputPlacement::new(&temp_dir, "sample"), |cover_scope| {
            cover_scope.unreadable("OPS/cover.jpg", "entry is missing");
            cover_scope.fallback(|visitor| {
                visitor.visit(
                    ArchiveImageSource::named("OPS/page.png"),
                    &mut Cursor::new(b"not actually a png".to_vec()),
                )
            })
        })
        .expect("a fallback that emits should complete the cover scope");

    assert_eq!(
        result.warnings(),
        &[
            DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
                source_name: "OPS/cover.jpg".to_string(),
                detail: "entry is missing".to_string(),
            },
            DocumentExtractionWarning::ExtensionFallback {
                source_name: "OPS/page.png".to_string(),
                format: ImageFormat::Png,
            },
        ]
    );
    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().normal_images(), 1);
    assert_eq!(result.tally().covers(), 0);
    assert_eq!(
        fs::read(temp_dir.join("sample.png")).unwrap(),
        b"not actually a png"
    );
}

/// Proves an emission failure inside fallback keeps the cover attempts' earlier facts.
///
/// A file standing where the output directory should be makes the fallback's lone
/// image fail to emit when its traversal finishes.
#[test]
fn cover_scope_fallback_emission_failure_keeps_earlier_cover_facts() {
    let temp_dir = temp_test_dir("pipeline", "cover-scope-fallback-failure");
    let blocked_output = temp_dir.join("not-a-directory");
    fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
    fs::write(&blocked_output, b"occupied").expect("blocking file should be creatable");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let failure = pipeline
        .write_required_cover(
            &OutputPlacement::new(&blocked_output, "sample"),
            |cover_scope| {
                cover_scope.unreadable("OPS/cover.jpg", "entry is missing");
                cover_scope.fallback(|visitor| {
                    visitor.visit(
                        ArchiveImageSource::named("OPS/page.png"),
                        &mut Cursor::new(b"not actually a png".to_vec()),
                    )
                })
            },
        )
        .expect_err("a failed fallback emission should fail the cover scope");

    assert!(format!("{:#}", failure.error).contains("Failed to create output directory"));
    assert_eq!(
        failure.partial.warnings(),
        &[
            DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
                source_name: "OPS/cover.jpg".to_string(),
                detail: "entry is missing".to_string(),
            },
            DocumentExtractionWarning::ExtensionFallback {
                source_name: "OPS/page.png".to_string(),
                format: ImageFormat::Png,
            },
        ]
    );
    assert_eq!(failure.partial.tally().emitted(), 0);
}

/// Parses a test's Image size limit from its command-line spelling.
fn limit_of(text: &str) -> ImageSizeLimit {
    text.parse().expect("test size limit should parse")
}

/// Returns a PNG-identified payload of `len` bytes whose tail varies with `seed`.
fn png_of_len(len: usize, seed: u8) -> Vec<u8> {
    let mut payload = vec![0; len];
    payload[..MINIMAL_PNG.len()].copy_from_slice(MINIMAL_PNG);
    for (index, byte) in payload[MINIMAL_PNG.len()..].iter_mut().enumerate() {
        *byte = ((index % 251) as u8).wrapping_add(seed);
    }
    payload
}

/// Proves a normal image past the Image size limit warns and takes no place in the
/// numbering, so the images around it are named as if it were absent.
#[test]
fn image_past_the_size_limit_warns_and_the_others_number_without_it() {
    let temp_dir = temp_test_dir("pipeline", "size-limit-normal");
    let pipeline = ImageWritePipeline::new(
        ImageWritePolicy::new(ImageFormat::all_set(), None, None)
            .with_image_size_limit(limit_of("4K")),
    );
    let first = png_of_len(2_000, 1);
    let third = png_of_len(3_000, 3);

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![
            named_source(first.clone(), "word/media/image1.png"),
            named_source(png_of_len(50_000, 2), "word/media/image2.png"),
            named_source(third.clone(), "word/media/image3.png"),
        ],
    )
    .expect("an oversize image should be a warning, not a failure");

    assert_eq!(result.tally().emitted(), 2);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ImageSizeLimitExceeded {
            source_name: "word/media/image2.png".to_string(),
            limit: limit_of("4K"),
        }]
    );
    assert_eq!(fs::read(temp_dir.join("sample_1.png")).unwrap(), first);
    assert_eq!(fs::read(temp_dir.join("sample_2.png")).unwrap(), third);
    assert!(!temp_dir.join("sample_3.png").exists());
}

/// Proves an image that has to be converted is held to the limit before decoding,
/// so it warns for its size and never reaches conversion.
#[test]
fn image_to_convert_past_the_size_limit_warns_before_conversion() {
    let temp_dir = temp_test_dir("pipeline", "size-limit-convert");
    let pipeline = ImageWritePipeline::new(
        preparation_policy(Some(ConversionTarget::Jpg), None).with_image_size_limit(limit_of("4K")),
    );

    let result = write_sources(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        vec![named_source(png_of_len(50_000, 1), "word/media/image1.png")],
    )
    .expect("an oversize image should be a warning, not a failure");

    assert_eq!(result.tally().emitted(), 0);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ImageSizeLimitExceeded {
            source_name: "word/media/image1.png".to_string(),
            limit: limit_of("4K"),
        }]
    );
    assert!(!temp_dir.exists());
}

/// Proves a streamed image that conversion would skip warns only for running short
/// when its source fails, as it did when every source was read before preparing.
///
/// SVG cannot be converted, so preparation keeps its bytes and the visitor streams
/// it; the skip warning has to wait until the source is known to be read through.
#[test]
fn streamed_conversion_skip_that_fails_to_read_warns_only_for_the_read() {
    let temp_dir = temp_test_dir("pipeline", "streamed-skip-unreadable");
    let pipeline = pipeline_converting(
        HashSet::from([ImageFormat::Svg]),
        ConversionTarget::Png,
        None,
    );
    let mut svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\">".to_vec();
    svg.resize(4_096, b' ');
    let mut failing_source = FailAfterReader::new(svg, 2_000);

    let result = pipeline
        .write_from(&OutputPlacement::new(&temp_dir, "sample"), |visitor| {
            visitor.visit(
                ArchiveImageSource::named("word/media/image1.svg"),
                &mut failing_source,
            )
        })
        .expect("a source that fails to read is a warning, not a failure");

    assert_eq!(result.tally().emitted(), 0);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
            source_name: "word/media/image1.svg".to_string(),
            detail: "injected archive resource failure".to_string(),
        }]
    );
    assert!(!temp_dir.exists());
}

/// Proves a required cover past the Image size limit writes no cover, so EPUB cover
/// extraction moves on to its next candidate exactly as after a read failure.
#[test]
fn required_cover_past_the_size_limit_permits_another_candidate() {
    let temp_dir = temp_test_dir("pipeline", "size-limit-cover");
    let pipeline = ImageWritePipeline::new(
        ImageWritePolicy::new(ImageFormat::all_set(), None, None)
            .with_image_size_limit(limit_of("4K")),
    );
    let mut reader = Cursor::new(png_of_len(50_000, 1));

    let (has_written_cover, result) = attempt_required_cover(
        &pipeline,
        &OutputPlacement::new(&temp_dir, "sample"),
        "OPS/cover.png",
        "image/png",
        &mut reader,
    )
    .expect("an oversize cover should be a typed outcome");

    assert!(!has_written_cover);
    assert_eq!(result.tally().emitted(), 0);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::ImageSizeLimitExceeded {
            source_name: "OPS/cover.png".to_string(),
            limit: limit_of("4K"),
        }]
    );
    assert!(!temp_dir.exists());
}

/// Proves every kept-bytes outcome is planned without decoding, which is what lets
/// the visitor stream it, and that only a convertible mismatch needs the bytes.
#[test]
fn preparation_plan_needs_the_bytes_only_for_a_real_conversion() {
    let gif_dir = PathBuf::from("gifs");
    let unconfigured = preparation_policy(None, Some(gif_dir.clone()));
    let converting = preparation_policy(Some(ConversionTarget::Png), Some(gif_dir));

    assert!(matches!(
        plan_preparation("a.png", ImageFormat::Png, &unconfigured),
        PreparationPlan::Original {
            role: EmittedImageRole::Preserved,
            conversion_warning: None
        }
    ));
    assert!(matches!(
        plan_preparation("a.gif", ImageFormat::Gif, &converting),
        PreparationPlan::Original {
            role: EmittedImageRole::RoutedGif(_),
            conversion_warning: None
        }
    ));
    assert!(matches!(
        plan_preparation("a.png", ImageFormat::Png, &converting),
        PreparationPlan::Original {
            role: EmittedImageRole::Preserved,
            conversion_warning: None
        }
    ));
    assert!(matches!(
        plan_preparation("a.emf", ImageFormat::Emf, &converting),
        PreparationPlan::Original {
            role: EmittedImageRole::ConversionSkipped,
            conversion_warning: Some(DocumentExtractionWarning::ConversionSkipped {
                format: ImageFormat::Emf,
                ..
            })
        }
    ));
    assert!(matches!(
        plan_preparation("a.jpg", ImageFormat::Jpg, &converting),
        PreparationPlan::Convert(_)
    ));
}
