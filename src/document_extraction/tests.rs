//! Tests for per-document extraction policy, dispatch, and outcomes.

use super::*;
use crate::conversion::{ConversionPolicy, ConversionRequest, ConversionTarget};
use crate::document_extraction_warning::DocumentExtractionWarning;
use crate::document_search_surface::FilesystemSearchSurface;
use crate::document_selection::{DocumentSelectionOptions, EpubFilter, select_documents};
use crate::epub_declarations::EpubFileDeclarations;
use crate::image_format::ImageFormat;
use crate::image_write_pipeline::ImageWritePolicy;
use crate::test_support::{
    SilentExtractionRunObserver, policy_accepting, temp_test_dir, write_docx, write_epub_image,
    write_epub_with_resources,
};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// Constructs a production Conversion policy for operation-level fixtures.
fn conversion_policy(target: ConversionTarget) -> ConversionPolicy {
    ConversionPolicy::try_from(ConversionRequest {
        target,
        quality: None,
        lossless: false,
    })
    .expect("test conversion policy should be valid")
}

/// Returns the document's normal-image and cover totals, which together say what its output was for.
///
/// `(n, 0)` with `n > 0` is output that included normal images, `(0, n)` is
/// covers only, and `(0, 0)` is nothing emitted (ADR-0017).
fn normal_images_and_covers(facts: &DocumentExtractionFacts) -> (usize, usize) {
    let tally = facts.tally();
    (tally.normal_images(), tally.covers())
}

/// A payload whose magic bytes identify it as a PNG but which cannot be decoded, so
/// it passes Archive image discovery and then fails conversion.
const CORRUPT_PNG: &[u8] = b"\x89PNG\r\n\x1A\nnot an image at all";

/// Obtains one extraction handoff through the production Document selection operation.
fn select_one_document(input_path: &Path, output_dir: &Path) -> SelectedDocument {
    let mut observer = SilentExtractionRunObserver;
    let input_path = input_path.to_path_buf();
    select_documents(
        DocumentSelectionOptions {
            inputs: std::slice::from_ref(&input_path),
            recursive: false,
            output: Some(output_dir),
            epub_filter: &EpubFilter::default(),
            epub_only: false,
            keep_duplicate_epubs: false,
        },
        &FilesystemSearchSurface,
        &EpubFileDeclarations,
        &mut observer,
    )
    .documents
    .into_iter()
    .next()
    .expect("document fixture should be selected")
}

// `docx_uses_normal_images_when_policy_requests_an_epub_cover` lived here. It
// handed a cover policy to a DOCX and asserted the policy was dropped; that is
// now unconstructible, because a cover policy only reaches the EPUB arm. The
// user-visible half of its claim — a DOCX in a cover-only run still emits its
// normal images — moved up to `extraction_run::tests`, where a run can hold
// both document kinds at once.

#[test]
fn failed_extraction_retains_document_extraction_facts() {
    let temp_dir = temp_test_dir("document-extraction", "partial-failure");
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");
    let input_path = temp_dir.join("sample.docx");
    let output_dir = temp_dir.join("output");
    let blocked_gif_output = temp_dir.join("blocked-gifs");
    fs::write(&blocked_gif_output, b"not a directory")
        .expect("blocked GIF destination should be creatable");
    write_docx(
        &input_path,
        &[
            ("word/media/first.png", b"not actually a png"),
            ("word/media/second.gif", b"GIF89a"),
        ],
    );

    let extraction = DocumentExtraction::new(
        None,
        ImageWritePolicy::new(
            HashSet::from([ImageFormat::Png, ImageFormat::Gif]),
            None,
            Some(blocked_gif_output),
        ),
    );
    let document = select_one_document(&input_path, &output_dir);

    let DocumentExtractionOutcome::Failed { facts, error } = extraction.extract(document) else {
        panic!("blocked GIF destination should fail Document extraction");
    };

    assert_eq!(normal_images_and_covers(&facts), (1, 0));
    assert_eq!(
        facts.warnings(),
        &[DocumentExtractionWarning::ExtensionFallback {
            source_name: "word/media/first.png".to_string(),
            format: ImageFormat::Png,
        }]
    );
    assert!(
        error
            .to_string()
            .contains("Failed to create output directory")
    );
    assert!(output_dir.join("sample_1.png").exists());
}

#[test]
fn docx_warnings_keep_source_format_detail_multiplicity_and_phase_order() {
    let temp_dir = temp_test_dir("document-extraction", "docx-warnings");
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");
    let input_path = temp_dir.join("sample.docx");
    let output_dir = temp_dir.join("output");
    write_docx(
        &input_path,
        &[
            ("word/media/extension.png", b"extension-only payload"),
            ("word/media/corrupt-one.png", CORRUPT_PNG),
            ("word/media/corrupt-two.png", CORRUPT_PNG),
            (
                "word/media/vector.svg",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
            ),
        ],
    );
    let extraction = DocumentExtraction::new(
        None,
        ImageWritePolicy::new(
            HashSet::from([ImageFormat::Png, ImageFormat::Svg]),
            Some(conversion_policy(ConversionTarget::Jpg)),
            None,
        ),
    );
    let document = select_one_document(&input_path, &output_dir);

    let DocumentExtractionOutcome::Completed(facts) = extraction.extract(document) else {
        panic!("warning-producing DOCX extraction should complete");
    };

    let tally = facts.tally();
    assert_eq!(tally.emitted(), 4);
    assert_eq!(tally.converted(), 0);
    assert_eq!(tally.conversion_skipped(), 4);
    assert_eq!(
        facts.warnings(),
        &[
            DocumentExtractionWarning::ExtensionFallback {
                source_name: "word/media/extension.png".to_string(),
                format: ImageFormat::Png,
            },
            DocumentExtractionWarning::ConversionSkipped {
                source_name: "word/media/extension.png".to_string(),
                format: ImageFormat::Png,
            },
            DocumentExtractionWarning::ConversionFailed {
                source_name: "word/media/corrupt-one.png".to_string(),
                detail: "Failed to decode image".to_string(),
            },
            DocumentExtractionWarning::ConversionFailed {
                source_name: "word/media/corrupt-two.png".to_string(),
                detail: "Failed to decode image".to_string(),
            },
            DocumentExtractionWarning::ConversionSkipped {
                source_name: "word/media/vector.svg".to_string(),
                format: ImageFormat::Svg,
            },
        ]
    );
}

#[test]
fn epub_cover_output_is_classified_as_covers_only() {
    let temp_dir = temp_test_dir("document-extraction", "epub-cover-purpose");
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");
    let input_path = temp_dir.join("sample.epub");
    let output_dir = temp_dir.join("output");
    write_epub_image(
        &input_path,
        "images/art.jpg",
        Some("cover-image"),
        b"\xFF\xD8\xFF",
    );
    let extraction = DocumentExtraction::new(
        Some(EpubCoverPolicy::CoverOnly),
        policy_accepting([ImageFormat::Jpg]),
    );
    let document = select_one_document(&input_path, &output_dir);

    let DocumentExtractionOutcome::Completed(result) = extraction.extract(document) else {
        panic!("valid EPUB cover extraction should complete");
    };

    assert_eq!(normal_images_and_covers(&result), (0, 1));
    assert!(output_dir.join("Test.jpg").exists());
}

#[test]
fn epub_cover_fallback_is_classified_as_normal_images() {
    let temp_dir = temp_test_dir("document-extraction", "epub-fallback-purpose");
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");
    let input_path = temp_dir.join("sample.epub");
    let output_dir = temp_dir.join("output");
    write_epub_image(&input_path, "images/interior.jpg", None, b"\xFF\xD8\xFF");
    let extraction = DocumentExtraction::new(
        Some(EpubCoverPolicy::CoverThenNormalImages),
        policy_accepting([ImageFormat::Jpg]),
    );
    let document = select_one_document(&input_path, &output_dir);

    let DocumentExtractionOutcome::Completed(result) = extraction.extract(document) else {
        panic!("EPUB cover fallback should complete");
    };

    assert_eq!(normal_images_and_covers(&result), (1, 0));
    assert!(output_dir.join("Test.jpg").exists());
}

#[test]
fn normal_policy_extracts_epub_images_through_document_extraction() {
    let temp_dir = temp_test_dir("document-extraction", "epub-normal-images");
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");
    let input_path = temp_dir.join("sample.epub");
    let output_dir = temp_dir.join("output");
    write_epub_image(
        &input_path,
        "images/interior.jpg",
        Some("cover-image"),
        b"\xFF\xD8\xFF",
    );
    let extraction = DocumentExtraction::new(None, policy_accepting([ImageFormat::Jpg]));
    let document = select_one_document(&input_path, &output_dir);

    let DocumentExtractionOutcome::Completed(result) = extraction.extract(document) else {
        panic!("normal EPUB extraction should complete");
    };

    assert_eq!(normal_images_and_covers(&result), (1, 0));
    assert!(output_dir.join("Test.jpg").exists());
}

#[test]
fn retained_epub_declarations_are_authoritative_during_extraction() {
    let temp_dir = temp_test_dir("document-extraction", "retained-epub-declarations");
    let input_path = temp_dir.join("sample.epub");
    let output_dir = temp_dir.join("output");
    let selected_payload = b"\xFF\xD8\xFFselected";
    let replacement_payload = b"\xFF\xD8\xFFreplacement";
    let archive_resources = [
        ("OEBPS/images/selected.jpg", selected_payload.as_slice()),
        (
            "OEBPS/images/replacement.jpg",
            replacement_payload.as_slice(),
        ),
    ];
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");
    write_epub_with_resources(&input_path, "images/selected.jpg", None, &archive_resources);
    let mut observer = SilentExtractionRunObserver;
    let selected = select_documents(
        DocumentSelectionOptions {
            inputs: std::slice::from_ref(&input_path),
            recursive: false,
            output: Some(&output_dir),
            epub_filter: &EpubFilter::default(),
            epub_only: false,
            keep_duplicate_epubs: false,
        },
        &FilesystemSearchSurface,
        &EpubFileDeclarations,
        &mut observer,
    )
    .documents;
    assert_eq!(selected.len(), 1);

    write_epub_with_resources(
        &input_path,
        "images/replacement.jpg",
        None,
        &archive_resources,
    );
    let extraction = DocumentExtraction::new(None, policy_accepting([ImageFormat::Jpg]));

    let document = selected
        .into_iter()
        .next()
        .expect("EPUB fixture should be selected");
    let DocumentExtractionOutcome::Completed(result) = extraction.extract(document) else {
        panic!("retained EPUB declarations should support extraction");
    };

    assert_eq!(normal_images_and_covers(&result), (1, 0));
    assert_eq!(
        fs::read(output_dir.join("Test.jpg")).expect("selected image should be readable"),
        selected_payload
    );
}

#[test]
fn selection_declaration_failure_is_retried_without_revising_selected_identity() {
    let temp_dir = temp_test_dir("document-extraction", "retry-epub-declarations");
    let input_path = temp_dir.join("sample.epub");
    let output_dir = temp_dir.join("output");
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");
    fs::write(&input_path, b"not an EPUB").expect("invalid EPUB should be writable");
    let mut observer = SilentExtractionRunObserver;
    let selected = select_documents(
        DocumentSelectionOptions {
            inputs: std::slice::from_ref(&input_path),
            recursive: false,
            output: Some(&output_dir),
            epub_filter: &EpubFilter::default(),
            epub_only: false,
            keep_duplicate_epubs: false,
        },
        &FilesystemSearchSurface,
        &EpubFileDeclarations,
        &mut observer,
    )
    .documents;
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_display_name(), "sample.epub");

    write_epub_image(
        &input_path,
        "images/recovered.jpg",
        None,
        b"\xFF\xD8\xFFrecovered",
    );
    let extraction = DocumentExtraction::new(None, policy_accepting([ImageFormat::Jpg]));

    let document = selected
        .into_iter()
        .next()
        .expect("EPUB fixture should be selected");
    let DocumentExtractionOutcome::Completed(result) = extraction.extract(document) else {
        panic!("Document extraction should retry unavailable EPUB declarations");
    };

    assert_eq!(normal_images_and_covers(&result), (1, 0));
    assert_eq!(
        fs::read(output_dir.join("sample.jpg")).expect("recovered image should be readable"),
        b"\xFF\xD8\xFFrecovered"
    );
}

/// Verifies a fabricated error keeps its contextual source chain, as an extracted one does.
#[test]
fn fabricated_error_preserves_its_source_chain() {
    let error = DocumentExtractionError::fabricated(
        anyhow::anyhow!("archive vanished").context("Failed to open document"),
    );

    assert_eq!(error.to_string(), "Failed to open document");
    let chain = std::iter::successors(Some(&error as &dyn std::error::Error), |error| {
        error.source()
    })
    .map(ToString::to_string)
    .collect::<Vec<_>>();
    assert!(
        chain.iter().any(|message| message == "archive vanished"),
        "the underlying cause should stay reachable: {chain:?}"
    );
}
