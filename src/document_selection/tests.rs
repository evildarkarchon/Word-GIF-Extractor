//! Tests for Document selection.
//!
//! Discovery behaviour is asserted against a declared Document search surface
//! rather than a staged temporary directory: a link whose target is gone, a
//! directory that cannot be opened and an entry that stopped being a directory
//! are all values here. That the real surface reports those conditions the way
//! the operating system does is a separate question, answered by the conformance
//! tests beside `FilesystemSearchSurface` itself.
//!
//! EPUB declarations reach the world through their own seam, so the filtering,
//! deduplication and identity tests declare what each EPUB says rather than
//! building a ZIP to say it. Nothing in this file touches disk.

use super::*;
use crate::document_search_surface::InspectedKind;
use crate::extraction_run_observation::{
    DocumentDiscoveryScope, EpubDeclarationPurpose, ExtractionRunObservation,
};
use crate::test_support::{DeclaredEpubDeclarations, InMemorySearchSurface, RecordingRunObserver};

/// Selects against a declared surface with default options and records the run.
///
/// Every EPUB is unreadable to the default declaration source, which is correct
/// for the discovery tests: none of them declares an EPUB it expects to be read.
fn select_against(
    surface: &InMemorySearchSurface,
    inputs: &[&str],
    recursive: bool,
) -> (Vec<SelectedDocument>, RecordingRunObserver) {
    select_declared(
        surface,
        &DeclaredEpubDeclarations::new(),
        &EpubFilter::default(),
        inputs,
        recursive,
    )
}

/// The run-policy choices a selection test varies, with every one off by default.
#[derive(Default)]
struct SelectionPolicy<'a> {
    filter: Option<&'a EpubFilter>,
    recursive: bool,
    epub_only: bool,
    keep_duplicate_epubs: bool,
}

/// Selects against a declared surface and declaration source under one policy.
fn select_with(
    surface: &InMemorySearchSurface,
    declarations: &DeclaredEpubDeclarations,
    inputs: &[&str],
    policy: SelectionPolicy<'_>,
) -> (Vec<SelectedDocument>, RecordingRunObserver) {
    let (selection, observer) = select_whole(surface, declarations, inputs, policy);
    (selection.documents, observer)
}

/// Selects like [`select_with`] but returns the whole [`DocumentSelection`],
/// for the tests that assert the rejected-input count beside the documents.
fn select_whole(
    surface: &InMemorySearchSurface,
    declarations: &DeclaredEpubDeclarations,
    inputs: &[&str],
    policy: SelectionPolicy<'_>,
) -> (DocumentSelection, RecordingRunObserver) {
    let inputs: Vec<PathBuf> = inputs.iter().map(PathBuf::from).collect();
    let no_filter = EpubFilter::default();
    let mut observer = RecordingRunObserver::default();
    let selected = select_documents(
        DocumentSelectionOptions {
            inputs: &inputs,
            recursive: policy.recursive,
            output: None,
            epub_filter: policy.filter.unwrap_or(&no_filter),
            epub_only: policy.epub_only,
            keep_duplicate_epubs: policy.keep_duplicate_epubs,
        },
        surface,
        declarations,
        &mut observer,
    );
    (selected, observer)
}

/// Selects with default options and returns the whole selection, rejected inputs included.
fn select_counting_rejections(
    surface: &InMemorySearchSurface,
    inputs: &[&str],
) -> (DocumentSelection, RecordingRunObserver) {
    select_whole(
        surface,
        &DeclaredEpubDeclarations::new(),
        inputs,
        SelectionPolicy::default(),
    )
}

/// Selects against a declared surface and declaration source under one filter.
fn select_declared(
    surface: &InMemorySearchSurface,
    declarations: &DeclaredEpubDeclarations,
    filter: &EpubFilter,
    inputs: &[&str],
    recursive: bool,
) -> (Vec<SelectedDocument>, RecordingRunObserver) {
    select_with(
        surface,
        declarations,
        inputs,
        SelectionPolicy {
            filter: Some(filter),
            recursive,
            ..SelectionPolicy::default()
        },
    )
}

/// Selects against a declared surface for a run in which only EPUBs are eligible.
fn select_epub_only(
    surface: &InMemorySearchSurface,
    declarations: &DeclaredEpubDeclarations,
    inputs: &[&str],
    recursive: bool,
) -> (Vec<SelectedDocument>, RecordingRunObserver) {
    select_with(
        surface,
        declarations,
        inputs,
        SelectionPolicy {
            recursive,
            epub_only: true,
            ..SelectionPolicy::default()
        },
    )
}

/// Selects against declared declarations with no EPUB filter, so only deduplication acquires.
fn select_against_declared(
    surface: &InMemorySearchSurface,
    declarations: &DeclaredEpubDeclarations,
    inputs: &[&str],
) -> (Vec<SelectedDocument>, RecordingRunObserver) {
    select_declared(surface, declarations, &EpubFilter::default(), inputs, false)
}

/// Returns the title filter the EPUB fixtures below are written against.
fn magic_title_filter() -> EpubFilter {
    EpubFilter {
        title: Some("magic".to_string()),
        author: None,
    }
}

/// Returns the source path of each selected document, in selection order.
fn selected_paths(selected: &[SelectedDocument]) -> Vec<&Path> {
    selected.iter().map(SelectedDocument::get_path).collect()
}

#[test]
fn select_documents_reports_scanning_through_its_public_interface() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/book.docx")
        .with_file("root/notes.txt");

    let (selected, observer) = select_against(&surface, &["root"], false);

    assert_eq!(selected.len(), 1);
    assert_eq!(
        observer.selection_progress(),
        vec![
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RequestedInputs,
                discovered: 0
            },
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RequestedInputs,
                discovered: 1
            },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RequestedInputs,
                discovered: 1
            },
        ]
    );
    assert!(observer.selection_diagnostics().is_empty());
}

#[test]
fn select_documents_reports_missing_input_as_a_structured_diagnostic() {
    let surface = InMemorySearchSurface::new();

    let (selection, observer) = select_counting_rejections(&surface, &["missing.docx"]);

    assert!(selection.documents.is_empty());
    assert_eq!(selection.rejected_inputs, NonZeroUsize::new(1));
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::MissingInput {
            path: PathBuf::from("missing.docx")
        }]
    );
}

/// Verifies a named file without a supported extension is rejected, not passed over.
///
/// Audit finding M4: `report.doc` or `book.mobi` used to vanish without a word,
/// leaving only a summary that read as though the file held nothing.
#[test]
fn select_documents_rejects_a_named_file_of_an_unsupported_kind() {
    let surface = InMemorySearchSurface::new()
        .with_file("report.doc")
        .with_file("book.mobi")
        .with_file("readable.docx");

    let (selection, observer) =
        select_counting_rejections(&surface, &["report.doc", "book.mobi", "readable.docx"]);

    assert_eq!(
        selected_paths(&selection.documents),
        vec![Path::new("readable.docx")]
    );
    assert_eq!(selection.rejected_inputs, NonZeroUsize::new(2));
    // Both are root diagnostics, so they precede the discovery phase in input order.
    assert_eq!(
        observer.observations[..2],
        [
            ExtractionRunObservation::UnsupportedInput {
                path: PathBuf::from("report.doc")
            },
            ExtractionRunObservation::UnsupportedInput {
                path: PathBuf::from("book.mobi")
            },
        ]
    );
}

/// Verifies the extension check is the same case-insensitive one discovery applies.
///
/// Both fixtures are DOCX: an EPUB would add an unreadable-declarations diagnostic
/// under the default declaration source, which is not what this test is about.
#[test]
fn select_documents_accepts_a_named_document_whatever_the_extension_case() {
    let surface = InMemorySearchSurface::new()
        .with_file("REPORT.DOCX")
        .with_file("Notes.Docx");

    let (selection, observer) =
        select_counting_rejections(&surface, &["REPORT.DOCX", "Notes.Docx"]);

    assert_eq!(selection.documents.len(), 2);
    assert_eq!(selection.rejected_inputs, None);
    assert!(observer.selection_diagnostics().is_empty());
}

/// Returns the Office package of each selected Office document, in selection order,
/// and `None` for an EPUB.
fn selected_packages(selected: &[SelectedDocument]) -> Vec<Option<OfficePackage>> {
    selected
        .iter()
        .map(|document| match document {
            SelectedDocument::Office(document) => Some(document.package),
            SelectedDocument::Epub(_) => None,
        })
        .collect()
}

/// Verifies every Office suite is a document kind, and carries its package to extraction.
///
/// A directory search turns up each suite in encounter order, which the in-memory
/// surface makes name order. The flat OpenDocument
/// and legacy binary files beside them are not archives, so they are passed over in
/// silence like any other unsupported file a search finds.
#[test]
fn select_documents_selects_every_office_suite_with_its_package() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/report.docx")
        .with_file("root/slides.pptx")
        .with_file("root/budget.xlsx")
        .with_file("root/plan.vsdx")
        .with_file("root/notes.odt")
        .with_file("root/flat.fodt")
        .with_file("root/legacy.doc");

    let (selection, observer) = select_counting_rejections(&surface, &["root"]);

    assert_eq!(
        selected_paths(&selection.documents),
        vec![
            Path::new("root/budget.xlsx"),
            Path::new("root/notes.odt"),
            Path::new("root/plan.vsdx"),
            Path::new("root/report.docx"),
            Path::new("root/slides.pptx"),
        ]
    );
    assert_eq!(
        selected_packages(&selection.documents),
        vec![
            Some(OfficePackage::Excel),
            Some(OfficePackage::OpenDocument),
            Some(OfficePackage::Visio),
            Some(OfficePackage::Word),
            Some(OfficePackage::PowerPoint),
        ]
    );
    assert_eq!(selection.rejected_inputs, None);
    assert!(observer.selection_diagnostics().is_empty());
}

/// Verifies a named Office document of any suite is accepted, whatever its case.
#[test]
fn select_documents_accepts_a_named_office_document_of_any_suite() {
    let surface = InMemorySearchSurface::new()
        .with_file("Slides.PPSX")
        .with_file("macros.xlsm")
        .with_file("drawing.odg");

    let (selection, observer) =
        select_counting_rejections(&surface, &["Slides.PPSX", "macros.xlsm", "drawing.odg"]);

    assert_eq!(
        selected_packages(&selection.documents),
        vec![
            Some(OfficePackage::PowerPoint),
            Some(OfficePackage::Excel),
            Some(OfficePackage::OpenDocument),
        ]
    );
    assert_eq!(selection.rejected_inputs, None);
    assert!(observer.selection_diagnostics().is_empty());
}

/// Verifies naming an unsupported file rejects it even when a named directory holds it.
///
/// The directory search alone would pass over `notes.txt` in silence; naming it is
/// what makes it an error, and naming it once rejects it once.
#[test]
fn select_documents_rejects_a_named_unsupported_file_inside_a_named_directory() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/notes.txt")
        .with_file("root/book.docx");

    let (selection, observer) = select_counting_rejections(&surface, &["root", "root/notes.txt"]);

    assert_eq!(
        selected_paths(&selection.documents),
        vec![Path::new("root/book.docx")]
    );
    assert_eq!(selection.rejected_inputs, NonZeroUsize::new(1));
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::UnsupportedInput {
            path: PathBuf::from("root/notes.txt")
        }]
    );
}

/// Verifies the diagnostics that are not rejections leave the count empty.
///
/// An uninspectable named input and a named DOCX in an EPUB-only run are both
/// reported, but neither is counted: ADR-0028 counts only an input that is missing
/// or of an unsupported kind.
#[test]
fn select_documents_counts_no_rejection_for_other_selection_diagnostics() {
    let surface = InMemorySearchSurface::new()
        .with_link("broken-link", None)
        .with_file("report.docx");

    let (selection, observer) = select_whole(
        &surface,
        &DeclaredEpubDeclarations::new(),
        &["broken-link", "report.docx"],
        SelectionPolicy {
            epub_only: true,
            ..SelectionPolicy::default()
        },
    );

    assert!(selection.documents.is_empty());
    assert_eq!(selection.rejected_inputs, None);
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [
            ExtractionRunObservation::DocumentDiscoveryFailed { .. },
            ExtractionRunObservation::SkippedNonEpubInput { .. },
        ]
    ));
}

#[test]
fn select_documents_reports_broken_requested_link_and_continues_to_supported_sibling() {
    let surface = InMemorySearchSurface::new()
        .with_link("broken-link", None)
        .with_file("notes.txt")
        .with_file("readable.docx");

    let (selected, observer) = select_against(
        &surface,
        &["broken-link", "notes.txt", "readable.docx"],
        false,
    );

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    // A link whose target is gone is an inspection failure, never a missing input:
    // the path is there, and only its target is not. The named `notes.txt` is
    // rejected as unsupported, also before the phase opens (ADR-0028).
    assert!(matches!(
        observer.observations.as_slice(),
        [
            ExtractionRunObservation::DocumentDiscoveryFailed { path, detail },
            ExtractionRunObservation::UnsupportedInput { path: unsupported },
            ExtractionRunObservation::DiscoveringDocuments { discovered: 0, .. },
            ExtractionRunObservation::DiscoveringDocuments { discovered: 1, .. },
            ExtractionRunObservation::DocumentDiscoveryFinished { discovered: 1, .. },
        ] if path == Path::new("broken-link")
            && !detail.is_empty()
            && unsupported == Path::new("notes.txt")
    ));
}

#[test]
fn select_documents_rejects_an_inspectable_object_that_is_neither_file_nor_directory() {
    let surface = InMemorySearchSurface::new()
        .with_other("device")
        .with_file("readable.docx");

    let (selection, observer) = select_counting_rejections(&surface, &["device", "readable.docx"]);

    // An object that is neither a file nor a directory is not a failure to inspect
    // and not a missing input, but the user named it and nothing can be done with
    // it, so it is rejected like an unsupported file (ADR-0028).
    assert_eq!(
        selected_paths(&selection.documents),
        vec![Path::new("readable.docx")]
    );
    assert_eq!(selection.rejected_inputs, NonZeroUsize::new(1));
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::UnsupportedInput {
            path: PathBuf::from("device")
        }]
    );
}

/// Verifies that a nested inspection failure stays ordered inside active scanning.
#[test]
fn select_documents_reports_broken_nested_link_before_later_supported_input() {
    let surface = InMemorySearchSurface::new()
        .with_directory("requested")
        .with_link("requested/broken-link", None)
        .with_file("requested/notes.txt")
        .with_file("readable.docx");

    let (selected, observer) = select_against(&surface, &["requested", "readable.docx"], false);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    assert!(matches!(
        observer.observations.as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments { discovered: 0, .. },
            ExtractionRunObservation::DocumentDiscoveryFailed { path, detail },
            ExtractionRunObservation::DiscoveringDocuments { discovered: 1, .. },
            ExtractionRunObservation::DocumentDiscoveryFinished { discovered: 1, .. },
        ] if path == Path::new("requested/broken-link") && !detail.is_empty()
    ));
}

/// Verifies recursive inspection diagnoses one broken nested link at encounter position.
#[test]
fn select_documents_reports_broken_nested_link_once_during_recursive_scanning() {
    let surface = InMemorySearchSurface::new()
        .with_directory("requested")
        .with_link("requested/broken-link", None)
        .with_file("readable.docx");

    let (selected, observer) = select_against(&surface, &["requested", "readable.docx"], true);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    assert!(matches!(
        observer.observations.as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
            ExtractionRunObservation::DocumentDiscoveryFailed { path, detail },
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
        ] if path == Path::new("requested/broken-link") && !detail.is_empty()
    ));
}

/// Verifies an all-failed recursive scan still finishes with an explicit zero count.
#[test]
fn select_documents_finishes_recursive_scanning_at_zero_after_failure() {
    let surface = InMemorySearchSurface::new()
        .with_directory("requested")
        .with_link("requested/broken-link", None);

    let (selected, observer) = select_against(&surface, &["requested"], true);

    assert!(selected.is_empty());
    assert!(matches!(
        observer.observations.as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
            ExtractionRunObservation::DocumentDiscoveryFailed { path, detail },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
        ] if path == Path::new("requested/broken-link") && !detail.is_empty()
    ));
}

/// Verifies requested-root fallback and continuation when opening a directory fails.
#[test]
fn select_documents_reports_directory_open_failure_and_continues_to_supported_input() {
    // A directory that classifies but will not open is what a directory removed
    // between classification and opening leaves behind.
    let surface = InMemorySearchSurface::new()
        .with_listing_failure("unopenable")
        .with_file("readable.docx");

    let (selected, observer) = select_against(&surface, &["unopenable", "readable.docx"], false);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    assert!(matches!(
        observer.observations.as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments { discovered: 0, .. },
            ExtractionRunObservation::DocumentDiscoveryFailed { path, detail },
            ExtractionRunObservation::DiscoveringDocuments { discovered: 1, .. },
            ExtractionRunObservation::DocumentDiscoveryFinished { discovered: 1, .. },
        ] if path == Path::new("unopenable") && !detail.is_empty()
    ));
}

/// Verifies an unopenable directory reached through a link fails against the link.
#[test]
fn select_documents_reports_open_failure_of_a_linked_unopenable_directory() {
    // The directory that will not open is the link's target, so the failure only
    // surfaces if the request resolves before it is applied. Discovery names the
    // path it asked for, which is the link.
    let surface = InMemorySearchSurface::new()
        .with_listing_failure("target")
        .with_link("requested", Some("target"))
        .with_file("readable.docx");

    let (selected, observer) = select_against(&surface, &["requested", "readable.docx"], false);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [ExtractionRunObservation::DocumentDiscoveryFailed { path, detail }]
            if path == Path::new("requested") && !detail.is_empty()
    ));
}

/// Verifies recursive traversal of a link to an unopenable directory fails against the link.
#[test]
fn select_documents_reports_recursive_traversal_failure_of_a_linked_unopenable_directory() {
    let surface = InMemorySearchSurface::new()
        .with_listing_failure("target")
        .with_link("requested", Some("target"))
        .with_file("readable.docx");

    let (selected, observer) = select_against(&surface, &["requested", "readable.docx"], true);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [ExtractionRunObservation::DocumentDiscoveryFailed { path, detail }]
            if path == Path::new("requested") && !detail.is_empty()
    ));
}

/// Verifies recursive traversal reports an unopenable root and continues to a later input.
#[test]
fn select_documents_reports_recursive_root_traversal_failure_and_continues() {
    let surface = InMemorySearchSurface::new()
        .with_listing_failure("unopenable")
        .with_file("readable.docx");

    let (selected, observer) = select_against(&surface, &["unopenable", "readable.docx"], true);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    assert!(matches!(
        observer.observations.as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
            ExtractionRunObservation::DocumentDiscoveryFailed { path, detail },
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
        ] if path == Path::new("unopenable") && !detail.is_empty()
    ));
}

/// Verifies distinct recursive failures are each reported once in encounter order.
#[test]
fn select_documents_orders_distinct_recursive_failures_before_later_progress() {
    let surface = InMemorySearchSurface::new()
        .with_directory("first")
        .with_link("first/broken-link", None)
        .with_listing_failure("second-unopenable")
        .with_file("readable.docx");

    let (selected, observer) = select_against(
        &surface,
        &["first", "second-unopenable", "readable.docx"],
        true,
    );

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("readable.docx"));
    assert!(matches!(
        observer.observations.as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
            ExtractionRunObservation::DocumentDiscoveryFailed {
                path: first_path,
                detail: first_detail,
            },
            ExtractionRunObservation::DocumentDiscoveryFailed {
                path: second_path,
                detail: second_detail,
            },
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
        ] if first_path == Path::new("first/broken-link")
            && !first_detail.is_empty()
            && second_path == Path::new("second-unopenable")
            && !second_detail.is_empty()
    ));
}

/// Verifies a broken recursive entry does not suppress a readable sibling candidate.
#[test]
fn select_documents_keeps_readable_nested_sibling_after_recursive_failure() {
    let surface = InMemorySearchSurface::new()
        .with_directory("requested")
        .with_link("requested/broken-link", None)
        .with_file("requested/readable.docx");

    let (selected, observer) = select_against(&surface, &["requested"], true);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("requested/readable.docx"));
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [ExtractionRunObservation::DocumentDiscoveryFailed { path, detail }]
            if path == Path::new("requested/broken-link") && !detail.is_empty()
    ));
    assert!(matches!(
        observer.selection_progress().last(),
        Some(ExtractionRunObservation::DocumentDiscoveryFinished {
            scope: DocumentDiscoveryScope::RecursiveDirectories,
            discovered: 1
        })
    ));
}

/// Verifies that a supported nested file link remains eligible without recursive scanning.
#[test]
fn select_documents_keeps_nested_supported_file_link_eligible() {
    let surface = InMemorySearchSurface::new()
        .with_directory("requested")
        .with_directory("targets")
        .with_file("targets/target.docx")
        .with_link("requested/linked.docx", Some("targets/target.docx"));

    let (selected, observer) = select_against(&surface, &["requested"], false);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("requested/linked.docx"));
    assert!(observer.selection_diagnostics().is_empty());
    assert!(matches!(
        observer.selection_progress().as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments { discovered: 0, .. },
            ExtractionRunObservation::DiscoveringDocuments { discovered: 1, .. },
            ExtractionRunObservation::DocumentDiscoveryFinished { discovered: 1, .. },
        ]
    ));
}

/// Verifies recursive scanning still admits a nested link to a supported regular file.
#[test]
fn select_documents_keeps_nested_supported_file_link_eligible_when_recursive() {
    let surface = InMemorySearchSurface::new()
        .with_directory("requested")
        .with_directory("targets")
        .with_file("targets/target.docx")
        .with_link("requested/linked.docx", Some("targets/target.docx"));

    let (selected, observer) = select_against(&surface, &["requested"], true);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("requested/linked.docx"));
    assert!(observer.selection_diagnostics().is_empty());
    assert!(matches!(
        observer.selection_progress().as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
        ]
    ));
}

#[test]
fn select_documents_follows_requested_directory_link_during_recursive_scanning() {
    let surface = InMemorySearchSurface::new()
        .with_directory("target")
        .with_file("target/linked.docx")
        .with_link("requested-link", Some("target"));

    let (selected, observer) = select_against(&surface, &["requested-link"], true);

    // The discovered document is named under the requested link, not under the
    // target it resolves to, so output placement follows what the user asked for.
    assert_eq!(selected.len(), 1);
    assert_eq!(
        selected[0].get_path(),
        Path::new("requested-link/linked.docx")
    );
    assert!(observer.selection_diagnostics().is_empty());
    assert!(matches!(
        observer.selection_progress().as_slice(),
        [
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 1
            },
        ]
    ));
}

/// Verifies recursive scanning does not widen scope through a nested directory link.
#[test]
fn select_documents_does_not_follow_nested_directory_link_when_recursive() {
    let surface = InMemorySearchSurface::new()
        .with_directory("requested")
        .with_directory("target")
        .with_file("target/outside.docx")
        .with_link("requested/nested-link", Some("target"));

    let (selected, observer) = select_against(&surface, &["requested"], true);

    assert!(selected.is_empty());
    assert!(observer.selection_diagnostics().is_empty());
    assert_eq!(
        observer.selection_progress(),
        vec![
            ExtractionRunObservation::DiscoveringDocuments {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
            ExtractionRunObservation::DocumentDiscoveryFinished {
                scope: DocumentDiscoveryScope::RecursiveDirectories,
                discovered: 0
            },
        ]
    );
}

/// Verifies a branch is abandoned when its directory entry no longer names a directory.
#[test]
fn select_documents_abandons_a_recursive_branch_that_stopped_being_a_directory() {
    // The entry enumerated as a directory and inspects as a file, which is what a
    // directory replaced between enumeration and inspection leaves behind. Its
    // former contents must not be traversed using the stale classification.
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_stale_directory("root/stale", InspectedKind::File)
        .with_file("root/stale/hidden.docx");

    let (selected, observer) = select_against(&surface, &["root"], true);

    assert!(selected.is_empty());
    assert!(observer.selection_diagnostics().is_empty());
}

/// Verifies an abandoned branch reports nothing, including a failure that has no path.
#[test]
fn select_documents_abandons_a_recursive_branch_including_its_pathless_failures() {
    // A traversal that never opens the stale branch never reaches the failing
    // directory below it, so no diagnostic may arrive from inside it. A failure
    // carrying no path is the case that gets this wrong: there is no path to
    // compare against the abandoned branch, only the branch that produced it.
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_stale_directory("root/stale", InspectedKind::File)
        .with_pathless_listing_failure("root/stale/deep");

    let (selected, observer) = select_against(&surface, &["root"], true);

    assert!(selected.is_empty());
    assert!(observer.selection_diagnostics().is_empty());
}

/// Verifies a branch is abandoned once, without a second failure, when inspection fails.
#[test]
fn select_documents_abandons_a_recursive_branch_whose_inspection_failed() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_stale_directory_inspection_failure("root/stale")
        .with_file("root/stale/hidden.docx");

    let (selected, observer) = select_against(&surface, &["root"], true);

    assert!(selected.is_empty());
    // One failed inspection is reported once; opening the same directory is not
    // attempted afterwards, so no second failure follows it.
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [ExtractionRunObservation::DocumentDiscoveryFailed { path, detail }]
            if path == Path::new("root/stale") && !detail.is_empty()
    ));
}

/// Verifies a traversal failure with no path is attributed to the nearest known directory.
#[test]
fn select_documents_attributes_a_pathless_failure_to_the_nearest_known_directory() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_directory("root/branch")
        .with_pathless_listing_failure("root/branch/deep");

    let (selected, observer) = select_against(&surface, &["root"], true);

    assert!(selected.is_empty());
    // The failure knows its depth but not its path, so discovery names the
    // deepest directory it had already confirmed above that depth.
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [ExtractionRunObservation::DocumentDiscoveryFailed { path, detail }]
            if path == Path::new("root/branch") && !detail.is_empty()
    ));
}

/// Verifies a directory that opens but fails on one entry is reported and read to the end.
#[test]
fn select_documents_reports_an_unreadable_directory_entry_and_keeps_listing() {
    // Opening a directory succeeded, so the failure has no path of its own and is
    // attributed to the directory being listed. The entries after it still count,
    // in both flat and recursive traversals.
    let surface = InMemorySearchSurface::new()
        .with_unreadable_entry("root")
        .with_file("root/book.docx");

    for recursive in [false, true] {
        let (selected, observer) = select_against(&surface, &["root"], recursive);

        assert_eq!(
            selected_paths(&selected),
            [Path::new("root/book.docx")],
            "recursive: {recursive}"
        );
        assert!(
            matches!(
                observer.selection_diagnostics().as_slice(),
                [ExtractionRunObservation::DocumentDiscoveryFailed { path, detail }]
                    if path == Path::new("root") && !detail.is_empty()
            ),
            "recursive: {recursive}"
        );
    }
}

/// Verifies an unreadable entry inside a nested subdirectory is attributed to that subdirectory.
#[test]
fn select_documents_reports_an_unreadable_nested_directory_entry_and_keeps_traversing() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_unreadable_entry("root/nested")
        .with_file("root/nested/book.docx")
        .with_file("root/sibling.docx");

    let (selected, observer) = select_against(&surface, &["root"], true);

    assert_eq!(
        selected_paths(&selected),
        [
            Path::new("root/nested/book.docx"),
            Path::new("root/sibling.docx"),
        ]
    );
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [ExtractionRunObservation::DocumentDiscoveryFailed { path, detail }]
            if path == Path::new("root/nested") && !detail.is_empty()
    ));
}

/// Verifies abandoning a stale directory also drops any unreadable entry beneath it.
#[test]
fn select_documents_abandons_an_unreadable_entry_inside_a_stale_directory() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_stale_directory("root/stale", InspectedKind::File)
        .with_unreadable_entry("root/stale")
        .with_file("root/stale/hidden.docx")
        .with_file("root/sibling.docx");

    let (selected, observer) = select_against(&surface, &["root"], true);

    assert_eq!(selected_paths(&selected), [Path::new("root/sibling.docx")]);
    assert!(observer.selection_diagnostics().is_empty());
}

#[test]
fn select_documents_keeps_scanning_silent_when_no_inputs_are_requested() {
    let surface = InMemorySearchSurface::new();

    let (selected, observer) = select_against(&surface, &[], false);

    assert!(selected.is_empty());
    assert!(observer.selection_progress().is_empty());
    assert!(observer.selection_diagnostics().is_empty());
}

#[test]
fn select_documents_respects_recursive_scanning_through_its_public_interface() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_directory("root/nested")
        .with_file("root/root.docx")
        .with_file("root/nested/nested.epub")
        .with_file("root/ignored.txt");

    let (non_recursive, _) = select_against(&surface, &["root"], false);
    assert_eq!(non_recursive.len(), 1);

    let (recursive, observer) = select_against(&surface, &["root"], true);
    assert_eq!(recursive.len(), 2);
    assert!(
        observer
            .selection_progress()
            .iter()
            .any(|progress| matches!(
                progress,
                ExtractionRunObservation::DiscoveringDocuments {
                    scope: DocumentDiscoveryScope::RecursiveDirectories,
                    ..
                } | ExtractionRunObservation::DocumentDiscoveryFinished {
                    scope: DocumentDiscoveryScope::RecursiveDirectories,
                    ..
                }
            ))
    );
}

#[test]
fn epub_only_selection_diagnoses_a_requested_docx() {
    let surface = InMemorySearchSurface::new().with_file("doc.docx");

    let (selected, observer) = select_epub_only(
        &surface,
        &DeclaredEpubDeclarations::new(),
        &["doc.docx"],
        false,
    );

    assert!(selected.is_empty());
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::SkippedNonEpubInput {
            path: PathBuf::from("doc.docx")
        }]
    );
}

/// Every Office suite is ineligible in an EPUB-only run, not only Word documents.
#[test]
fn epub_only_selection_diagnoses_a_requested_office_document_of_any_suite() {
    let surface = InMemorySearchSurface::new()
        .with_file("slides.pptx")
        .with_file("notes.odt");

    let (selected, observer) = select_epub_only(
        &surface,
        &DeclaredEpubDeclarations::new(),
        &["slides.pptx", "notes.odt"],
        false,
    );

    assert!(selected.is_empty());
    assert_eq!(
        observer.selection_diagnostics(),
        vec![
            ExtractionRunObservation::SkippedNonEpubInput {
                path: PathBuf::from("slides.pptx")
            },
            ExtractionRunObservation::SkippedNonEpubInput {
                path: PathBuf::from("notes.odt")
            },
        ]
    );
}

#[test]
fn epub_only_selection_drops_a_traversed_docx_in_silence() {
    // The user named a directory, not the DOCX inside it. Diagnosing every
    // non-EPUB a traversal turns up would make a recursive run over a documents
    // folder unreadable, so a traversed candidate is dropped the way a
    // filter-rejected EPUB is: accounted for by the discovery count, and silent.
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/book.epub")
        .with_file("root/document.docx");
    let declarations = DeclaredEpubDeclarations::new().with_declarations(
        "root/book.epub",
        Some("Test Author"),
        Some("Magic Book"),
    );

    let (selected, observer) = select_epub_only(&surface, &declarations, &["root"], true);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_display_name(), "Test Author - Magic Book");
    assert!(observer.selection_diagnostics().is_empty());
}

/// Verifies an EPUB filter alone makes only EPUBs eligible, as `epub_only` does.
///
/// A title or author filter asks for particular books, and an Office document can
/// never match one, so without this rule `--author nobody ./docs` would extract
/// every DOCX in the folder (ADR-0033). The named DOCX is diagnosed and the
/// traversed one dropped in silence, the same split a cover run makes. An author-only filter is
/// used so the rule is seen not to hang on the title.
#[test]
fn an_epub_filter_alone_makes_only_epubs_eligible() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/book.epub")
        .with_file("root/traversed.docx")
        .with_file("named.docx");
    let declarations = DeclaredEpubDeclarations::new().with_declarations(
        "root/book.epub",
        Some("Test Author"),
        Some("Magic Book"),
    );
    let filter = EpubFilter {
        title: None,
        author: Some("test".to_string()),
    };

    let (selected, observer) = select_with(
        &surface,
        &declarations,
        &["root", "named.docx"],
        SelectionPolicy {
            filter: Some(&filter),
            ..SelectionPolicy::default()
        },
    );

    assert_eq!(selected_paths(&selected), [Path::new("root/book.epub")]);
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::SkippedNonEpubInput {
            path: PathBuf::from("named.docx")
        }]
    );
}

#[test]
fn epub_only_selection_diagnoses_a_requested_docx_once_when_its_directory_is_also_requested() {
    // The DOCX is discovered twice — once through the directory, once as the file
    // the user named — and the two candidates are equal as paths. Only the second
    // was named, so exactly one diagnostic is owed; the traversal hit stays silent.
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/document.docx");

    let (selected, observer) = select_epub_only(
        &surface,
        &DeclaredEpubDeclarations::new(),
        &["root", "root/document.docx"],
        true,
    );

    assert!(selected.is_empty());
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::SkippedNonEpubInput {
            path: PathBuf::from("root/document.docx")
        }]
    );
}

/// Pins ADR-0019's rule that a path is one candidate, whichever way it was reached.
///
/// The DOCX is sighted twice: once through the requested directory and once as
/// the file the user named. Selecting it twice used to extract it twice and write
/// a second copy of every image under collision suffixes. Both recursion settings
/// are covered to pin both direct-only and recursive directory traversal.
#[test]
fn select_documents_selects_a_docx_once_when_its_directory_is_also_requested() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/report.docx");

    for recursive in [false, true] {
        let (selected, observer) =
            select_against(&surface, &["root", "root/report.docx"], recursive);

        let paths = selected_paths(&selected);
        assert_eq!(
            paths,
            [Path::new("root/report.docx")],
            "recursive: {recursive}"
        );
        assert!(
            observer.selection_diagnostics().is_empty(),
            "recursive: {recursive}"
        );
    }
}

/// Pins that naming the same DOCX twice selects it once (ADR-0019).
#[test]
fn select_documents_selects_a_docx_named_twice_once() {
    let surface = InMemorySearchSurface::new().with_file("report.docx");

    let (selected, observer) = select_against(&surface, &["report.docx", "report.docx"], false);

    let paths = selected_paths(&selected);
    assert_eq!(paths, [Path::new("report.docx")]);
    assert!(observer.selection_diagnostics().is_empty());
}

/// Pins that collapsing repeat sightings compares whole paths, not file names.
///
/// Document identity's path key is the case-folded file name, which would make
/// these two one document. They are different files, so both are selected.
#[test]
fn select_documents_keeps_same_named_docx_files_in_different_directories() {
    let surface = InMemorySearchSurface::new()
        .with_directory("a")
        .with_directory("b")
        .with_file("a/report.docx")
        .with_file("b/report.docx");

    let (selected, observer) = select_against(&surface, &["a/report.docx", "b/report.docx"], false);

    let paths = selected_paths(&selected);
    assert_eq!(
        paths,
        [Path::new("a/report.docx"), Path::new("b/report.docx")]
    );
    assert!(observer.selection_diagnostics().is_empty());
}

/// Pins that an EPUB reached twice is one file to filtering and deduplication.
///
/// Seeing the same file twice is not finding two files that are the same book, so
/// the repeat sighting must not reach deduplication and be reported as a removed
/// duplicate, and its declarations must be acquired once (ADR-0019).
#[test]
fn select_documents_checks_an_epub_reached_twice_once() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/book.epub");
    let declarations = DeclaredEpubDeclarations::new().with_declarations(
        "root/book.epub",
        Some("Test Author"),
        Some("Magic Book"),
    );

    let (selected, observer) = select_declared(
        &surface,
        &declarations,
        &magic_title_filter(),
        &["root", "root/book.epub"],
        false,
    );

    assert_eq!(selected.len(), 1);
    let progress = observer.selection_progress();
    assert!(
        progress.contains(&ExtractionRunObservation::EpubFilteringFinished {
            checked: 1,
            total: 1,
            matching: 1,
        }),
        "unexpected selection progress: {progress:?}"
    );
    assert!(
        progress.contains(&ExtractionRunObservation::EpubDeduplicationFinished {
            checked: 1,
            total: 1,
            duplicates_found: 0,
            unique_remaining: 1,
        }),
        "unexpected selection progress: {progress:?}"
    );
    assert_eq!(
        declarations.acquisitions(),
        vec![PathBuf::from("root/book.epub")]
    );
    assert!(observer.selection_diagnostics().is_empty());
}

/// Pins the order of the Selected documents: EPUBs first, then other documents,
/// each in encounter order (ADR-0019).
///
/// Every DOCX here is encountered before the EPUB that follows it, so plain
/// encounter order would put a DOCX first. The order is kept deliberately: Image
/// file emission claims names first come, first served, so extraction order decides
/// which of two documents sharing an Output placement gets the unsuffixed names.
/// The filtered run is covered too, because each EPUB phase that runs is a place the
/// order could be lost. A filter makes only EPUBs eligible (ADR-0033), so there the
/// DOCX files are skipped and the EPUBs must still keep their encounter order.
#[test]
fn select_documents_selects_epubs_before_other_documents_each_in_encounter_order() {
    let surface = InMemorySearchSurface::new()
        .with_file("first.docx")
        .with_file("first.epub")
        .with_file("second.docx")
        .with_file("second.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_declarations("first.epub", Some("First Creator"), Some("Magic One"))
        .with_declarations("second.epub", Some("Second Creator"), Some("Magic Two"));
    let inputs = ["first.docx", "first.epub", "second.docx", "second.epub"];

    let (selected, observer) = select_declared(
        &surface,
        &declarations,
        &EpubFilter::default(),
        &inputs,
        false,
    );
    assert_eq!(
        selected_paths(&selected),
        [
            Path::new("first.epub"),
            Path::new("second.epub"),
            Path::new("first.docx"),
            Path::new("second.docx"),
        ]
    );
    assert!(observer.selection_diagnostics().is_empty());

    let (selected, _) = select_declared(
        &surface,
        &declarations,
        &magic_title_filter(),
        &inputs,
        false,
    );
    assert_eq!(
        selected_paths(&selected),
        [Path::new("first.epub"), Path::new("second.epub")]
    );
}

/// Verifies a filtered run with no EPUB opens no EPUB phase.
///
/// The requested DOCX is ineligible under a filter (ADR-0033), so selection skips it
/// with a diagnostic, and with no EPUB left there is nothing to filter or deduplicate.
#[test]
fn select_documents_skips_epub_filter_progress_when_no_epubs_are_selected() {
    let surface = InMemorySearchSurface::new().with_file("doc.docx");
    let filter = EpubFilter {
        title: Some("needle".to_string()),
        author: None,
    };

    let (selected, observer) = select_declared(
        &surface,
        &DeclaredEpubDeclarations::new(),
        &filter,
        &["doc.docx"],
        false,
    );

    assert!(selected.is_empty());
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::SkippedNonEpubInput {
            path: PathBuf::from("doc.docx")
        }]
    );
    assert!(
        !observer
            .selection_progress()
            .iter()
            .any(|progress| matches!(
                progress,
                ExtractionRunObservation::FilteringEpubs { .. }
                    | ExtractionRunObservation::EpubFilteringFinished { .. }
                    | ExtractionRunObservation::DeduplicatingEpubs { .. }
                    | ExtractionRunObservation::EpubDeduplicationFinished { .. }
            ))
    );
}

#[test]
fn select_documents_reports_ordered_monotonic_phase_snapshots() {
    let surface = InMemorySearchSurface::new()
        .with_directory("root")
        .with_file("root/book.epub")
        .with_file("root/document.docx");
    let declarations = DeclaredEpubDeclarations::new().with_declarations(
        "root/book.epub",
        Some("Test Author"),
        Some("Magic Book"),
    );

    let (selected, observer) = select_declared(
        &surface,
        &declarations,
        &magic_title_filter(),
        &["root"],
        false,
    );

    // Discovery still counts the DOCX it found; the filter then makes it ineligible
    // (ADR-0033), and a traversed document is dropped without a diagnostic.
    assert_eq!(selected.len(), 1);
    // Each phase is read as (count, is_final), which is what the running and
    // finished variants together say: monotonic counts, one terminating entry.
    let discovery: Vec<_> = observer
        .selection_progress()
        .iter()
        .filter_map(|observation| match observation {
            ExtractionRunObservation::DiscoveringDocuments { discovered, .. } => {
                Some((*discovered, false))
            }
            ExtractionRunObservation::DocumentDiscoveryFinished { discovered, .. } => {
                Some((*discovered, true))
            }
            _ => None,
        })
        .collect();
    let filtering: Vec<_> = observer
        .selection_progress()
        .iter()
        .filter_map(|observation| match observation {
            ExtractionRunObservation::FilteringEpubs { checked, .. } => Some((*checked, false)),
            ExtractionRunObservation::EpubFilteringFinished { checked, .. } => {
                Some((*checked, true))
            }
            _ => None,
        })
        .collect();
    let deduplicating: Vec<_> = observer
        .selection_progress()
        .iter()
        .filter_map(|observation| match observation {
            ExtractionRunObservation::DeduplicatingEpubs { checked, .. } => Some((*checked, false)),
            ExtractionRunObservation::EpubDeduplicationFinished { checked, .. } => {
                Some((*checked, true))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        discovery,
        vec![(0, false), (1, false), (2, false), (2, true)]
    );
    assert_eq!(filtering, vec![(0, false), (1, false), (1, true)]);
    assert_eq!(deduplicating, vec![(0, false), (1, false), (1, true)]);

    let is_filtering = |observation: &ExtractionRunObservation| {
        matches!(
            observation,
            ExtractionRunObservation::FilteringEpubs { .. }
                | ExtractionRunObservation::EpubFilteringFinished { .. }
        )
    };
    let first_filter = observer
        .selection_progress()
        .iter()
        .position(is_filtering)
        .expect("filter progress should be reported");
    let last_scan = observer
        .selection_progress()
        .iter()
        .rposition(|observation| {
            matches!(
                observation,
                ExtractionRunObservation::DiscoveringDocuments { .. }
                    | ExtractionRunObservation::DocumentDiscoveryFinished { .. }
            )
        })
        .expect("scan progress should be reported");
    let first_dedup = observer
        .selection_progress()
        .iter()
        .position(|observation| {
            matches!(
                observation,
                ExtractionRunObservation::DeduplicatingEpubs { .. }
                    | ExtractionRunObservation::EpubDeduplicationFinished { .. }
            )
        })
        .expect("deduplication progress should be reported");
    let last_filter = observer
        .selection_progress()
        .iter()
        .rposition(is_filtering)
        .expect("filter progress should be reported");
    assert!(last_scan < first_filter);
    assert!(last_filter < first_dedup);
    assert!(observer.selection_diagnostics().is_empty());
}

#[test]
fn select_documents_reports_filtering_declaration_failure_and_skips_deduplication() {
    let surface = InMemorySearchSurface::new().with_file("invalid.epub");
    let declarations = DeclaredEpubDeclarations::new().with_unreadable("invalid.epub");
    let filter = EpubFilter {
        title: Some("needle".to_string()),
        author: None,
    };

    let (selected, observer) =
        select_declared(&surface, &declarations, &filter, &["invalid.epub"], false);

    assert!(selected.is_empty());
    assert!(matches!(
        observer.selection_diagnostics().as_slice(),
        [ExtractionRunObservation::UnreadableEpubDeclarations {
            path,
            purpose: EpubDeclarationPurpose::Filtering,
            detail,
        }] if path == Path::new("invalid.epub") && !detail.is_empty()
    ));
    assert!(
        observer
            .selection_progress()
            .iter()
            .any(|progress| matches!(
                progress,
                ExtractionRunObservation::EpubFilteringFinished {
                    checked: 1,
                    total: 1,
                    matching: 0,
                    ..
                }
            ))
    );
    assert!(
        !observer
            .selection_progress()
            .iter()
            .any(|progress| matches!(
                progress,
                ExtractionRunObservation::DeduplicatingEpubs { .. }
                    | ExtractionRunObservation::EpubDeduplicationFinished { .. }
            ))
    );
}

#[test]
fn select_documents_orders_filter_diagnostic_before_progress_advances_and_finish() {
    let surface = InMemorySearchSurface::new()
        .with_file("invalid.epub")
        .with_file("valid.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_unreadable("invalid.epub")
        .with_declarations("valid.epub", Some("Test Author"), Some("Magic Book"));

    let (selected, observer) = select_declared(
        &surface,
        &declarations,
        &magic_title_filter(),
        &["invalid.epub", "valid.epub"],
        false,
    );

    assert_eq!(selected.len(), 1);
    let filtering_facts: Vec<_> = observer
        .observations
        .iter()
        .filter(|fact| {
            matches!(
                fact,
                ExtractionRunObservation::FilteringEpubs { .. }
                    | ExtractionRunObservation::EpubFilteringFinished { .. }
                    | ExtractionRunObservation::UnreadableEpubDeclarations {
                        purpose: EpubDeclarationPurpose::Filtering,
                        ..
                    }
            )
        })
        .collect();

    assert_eq!(filtering_facts.len(), 5);
    assert!(matches!(
        filtering_facts[0],
        ExtractionRunObservation::FilteringEpubs {
            checked: 0,
            matching: 0,
            ..
        }
    ));
    assert!(matches!(
        filtering_facts[1],
        ExtractionRunObservation::UnreadableEpubDeclarations {
                path,
                purpose: EpubDeclarationPurpose::Filtering,
                ..
            } if path == Path::new("invalid.epub")
    ));
    assert!(matches!(
        filtering_facts[2],
        ExtractionRunObservation::FilteringEpubs {
            checked: 1,
            matching: 0,
            ..
        }
    ));
    assert!(matches!(
        filtering_facts[3],
        ExtractionRunObservation::FilteringEpubs {
            checked: 2,
            matching: 1,
            ..
        }
    ));
    assert!(matches!(
        filtering_facts[4],
        ExtractionRunObservation::EpubFilteringFinished {
            checked: 2,
            matching: 1,
            ..
        }
    ));

    let filter_finished = observer
        .observations
        .iter()
        .position(|fact| matches!(fact, ExtractionRunObservation::EpubFilteringFinished { .. }))
        .expect("filtering should finish");
    let dedup_started = observer
        .observations
        .iter()
        .position(|fact| {
            matches!(
                fact,
                ExtractionRunObservation::DeduplicatingEpubs { .. }
                    | ExtractionRunObservation::EpubDeduplicationFinished { .. }
            )
        })
        .expect("deduplication should start for the matching EPUB");
    assert!(filter_finished < dedup_started);
}

#[test]
fn select_documents_orders_dedupe_diagnostic_before_progress_advances_and_finish() {
    let surface = InMemorySearchSurface::new()
        .with_file("invalid.epub")
        .with_file("valid.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_unreadable("invalid.epub")
        .with_declarations("valid.epub", Some("Test Author"), Some("Magic Book"));

    // No filter is requested, so deduplication is the first phase to acquire declarations.
    let (selected, observer) =
        select_against_declared(&surface, &declarations, &["invalid.epub", "valid.epub"]);

    assert_eq!(selected.len(), 2);
    let deduplication_facts: Vec<_> = observer
        .observations
        .iter()
        .filter(|fact| {
            matches!(
                fact,
                ExtractionRunObservation::DeduplicatingEpubs { .. }
                    | ExtractionRunObservation::EpubDeduplicationFinished { .. }
                    | ExtractionRunObservation::UnreadableEpubDeclarations {
                        purpose: EpubDeclarationPurpose::Deduplication,
                        ..
                    }
            )
        })
        .collect();

    assert_eq!(deduplication_facts.len(), 5);
    assert!(matches!(
        deduplication_facts[0],
        ExtractionRunObservation::DeduplicatingEpubs {
            checked: 0,
            unique_remaining: 0,
            ..
        }
    ));
    assert!(matches!(
        deduplication_facts[1],
        ExtractionRunObservation::UnreadableEpubDeclarations {
                path,
                purpose: EpubDeclarationPurpose::Deduplication,
                ..
            } if path == Path::new("invalid.epub")
    ));
    assert!(matches!(
        deduplication_facts[2],
        ExtractionRunObservation::DeduplicatingEpubs {
            checked: 1,
            unique_remaining: 1,
            ..
        }
    ));
    assert!(matches!(
        deduplication_facts[3],
        ExtractionRunObservation::DeduplicatingEpubs {
            checked: 2,
            unique_remaining: 2,
            ..
        }
    ));
    assert!(matches!(
        deduplication_facts[4],
        ExtractionRunObservation::EpubDeduplicationFinished {
            checked: 2,
            duplicates_found: 0,
            unique_remaining: 2,
            ..
        }
    ));
}

#[test]
fn resolves_output_dir_uses_global_when_set() {
    let global = Path::new("/out");
    let resolved = resolve_output_dir(Path::new("subdir/doc.docx"), Some(global));
    assert_eq!(resolved, PathBuf::from("/out"));
}

#[test]
fn resolves_output_dir_beside_file_in_subdir() {
    let resolved = resolve_output_dir(Path::new("subdir/doc.docx"), None);
    assert_eq!(resolved, PathBuf::from("subdir"));
}

#[test]
fn resolves_output_dir_bare_filename_defaults_to_dot() {
    let resolved = resolve_output_dir(Path::new("doc.docx"), None);
    assert_eq!(resolved, PathBuf::from("."));
}

#[test]
fn resolves_output_dir_absolute_input() {
    let input = Path::new("/books/sample.epub");
    let resolved = resolve_output_dir(input, None);
    assert_eq!(resolved, Path::new("/books"));
}

#[test]
fn select_documents_deduplicates_matching_readable_epub_declarations() {
    let surface = InMemorySearchSurface::new()
        .with_file("first.epub")
        .with_file("second.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_declarations("first.epub", Some("Shared Creator"), Some("Shared Title"))
        .with_declarations("second.epub", Some("Shared Creator"), Some("Shared Title"));

    let (selected, observer) =
        select_against_declared(&surface, &declarations, &["first.epub", "second.epub"]);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_path(), Path::new("first.epub"));
    assert!(observer.selection_progress().iter().any(|progress| {
        matches!(
            progress,
            ExtractionRunObservation::EpubDeduplicationFinished {
                duplicates_found: 1,
                unique_remaining: 1,
                ..
            }
        )
    }));
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::SkippedDuplicateEpub {
            path: PathBuf::from("second.epub"),
            duplicate_of: PathBuf::from("first.epub"),
        }]
    );
}

/// Pins the serial case from the audit: issues share a creator and title, not an identifier.
#[test]
fn select_documents_keeps_every_issue_of_a_serial() {
    let issues = [
        "weekly-2026-01.epub",
        "weekly-2026-02.epub",
        "weekly-2026-03.epub",
    ];
    let surface = issues
        .iter()
        .fold(InMemorySearchSurface::new(), |surface, issue| {
            surface.with_file(*issue)
        });
    let declarations =
        issues
            .iter()
            .fold(DeclaredEpubDeclarations::new(), |declarations, issue| {
                declarations.with_identified_declarations(
                    *issue,
                    Some(&format!("urn:uuid:{issue}")),
                    Some("The Weekly"),
                    Some("The Weekly"),
                )
            });

    let (selected, observer) = select_against_declared(&surface, &declarations, &issues);

    assert_eq!(selected_paths(&selected), issues.map(Path::new));
    assert!(observer.selection_diagnostics().is_empty());
}

/// Pins that true copies, which share an identifier as well as a creator and title, are
/// still recognized, and that the second copy is named with the first.
#[test]
fn select_documents_skips_a_copy_that_declares_the_same_identifier() {
    let surface = InMemorySearchSurface::new()
        .with_directory("library")
        .with_directory("downloads")
        .with_file("library/book.epub")
        .with_file("downloads/book (1).epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_identified_declarations(
            "library/book.epub",
            Some("isbn:9780000000000"),
            Some("Author"),
            Some("Title"),
        )
        .with_identified_declarations(
            "downloads/book (1).epub",
            Some("ISBN:9780000000000"),
            Some("author"),
            Some("TITLE"),
        );

    let (selected, observer) = select_against_declared(
        &surface,
        &declarations,
        &["library/book.epub", "downloads/book (1).epub"],
    );

    assert_eq!(selected_paths(&selected), [Path::new("library/book.epub")]);
    assert_eq!(
        observer.selection_diagnostics(),
        vec![ExtractionRunObservation::SkippedDuplicateEpub {
            path: PathBuf::from("downloads/book (1).epub"),
            duplicate_of: PathBuf::from("library/book.epub"),
        }]
    );
}

/// Pins the creator-only case from the audit: an author's untitled books are not one book.
#[test]
fn select_documents_keeps_books_that_declare_only_the_same_creator() {
    let surface = InMemorySearchSurface::new()
        .with_file("first.epub")
        .with_file("second.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_declarations("first.epub", Some("Jane Doe"), None)
        .with_declarations("second.epub", Some("Jane Doe"), None);

    let (selected, observer) =
        select_against_declared(&surface, &declarations, &["first.epub", "second.epub"]);

    assert_eq!(
        selected_paths(&selected),
        [Path::new("first.epub"), Path::new("second.epub")]
    );
    assert!(observer.selection_diagnostics().is_empty());
}

/// Pins the opt-out: duplicates are all kept, and each still gets its declared identity.
///
/// The phase still runs, because it is where an EPUB no filter read acquires the
/// declarations its display name and output base name are built from.
#[test]
fn keeping_duplicates_selects_every_epub_under_its_declared_identity() {
    let surface = InMemorySearchSurface::new()
        .with_file("first.epub")
        .with_file("second.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_declarations("first.epub", Some("Shared Creator"), Some("Shared Title"))
        .with_declarations("second.epub", Some("Shared Creator"), Some("Shared Title"));

    let (selected, observer) = select_with(
        &surface,
        &declarations,
        &["first.epub", "second.epub"],
        SelectionPolicy {
            keep_duplicate_epubs: true,
            ..SelectionPolicy::default()
        },
    );

    let display_names: Vec<_> = selected
        .iter()
        .map(SelectedDocument::get_display_name)
        .collect();
    assert_eq!(
        display_names,
        [
            "Shared Creator - Shared Title",
            "Shared Creator - Shared Title"
        ]
    );
    assert!(observer.selection_diagnostics().is_empty());
    assert!(observer.selection_progress().contains(
        &ExtractionRunObservation::EpubDeduplicationFinished {
            checked: 2,
            total: 2,
            duplicates_found: 0,
            unique_remaining: 2,
        }
    ));
}

/// Pins ADR-0024's ordering for the new diagnostic: it precedes the running observation
/// that records the skipped EPUB.
#[test]
fn select_documents_orders_the_duplicate_diagnostic_before_the_progress_that_counts_it() {
    let surface = InMemorySearchSurface::new()
        .with_file("first.epub")
        .with_file("second.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_declarations("first.epub", Some("Creator"), Some("Title"))
        .with_declarations("second.epub", Some("Creator"), Some("Title"));

    let (_, observer) =
        select_against_declared(&surface, &declarations, &["first.epub", "second.epub"]);

    let deduplication_facts: Vec<_> = observer
        .observations
        .iter()
        .filter(|fact| {
            matches!(
                fact,
                ExtractionRunObservation::DeduplicatingEpubs { .. }
                    | ExtractionRunObservation::EpubDeduplicationFinished { .. }
                    | ExtractionRunObservation::SkippedDuplicateEpub { .. }
            )
        })
        .cloned()
        .collect();
    assert_eq!(
        deduplication_facts,
        vec![
            ExtractionRunObservation::DeduplicatingEpubs {
                checked: 0,
                total: 2,
                duplicates_found: 0,
                unique_remaining: 0,
            },
            ExtractionRunObservation::DeduplicatingEpubs {
                checked: 1,
                total: 2,
                duplicates_found: 0,
                unique_remaining: 1,
            },
            ExtractionRunObservation::SkippedDuplicateEpub {
                path: PathBuf::from("second.epub"),
                duplicate_of: PathBuf::from("first.epub"),
            },
            ExtractionRunObservation::DeduplicatingEpubs {
                checked: 2,
                total: 2,
                duplicates_found: 1,
                unique_remaining: 1,
            },
            ExtractionRunObservation::EpubDeduplicationFinished {
                checked: 2,
                total: 2,
                duplicates_found: 1,
                unique_remaining: 1,
            },
        ]
    );
}

/// Pins that a blank title with no creator is no declaration at all.
///
/// The `epub` crate reports an empty `<dc:title/>` as a present, empty value. Dedupe
/// used to key on presence alone, so every such book shared one empty key and all
/// but the first were dropped as duplicates even though each displayed under its
/// own filename.
#[test]
fn select_documents_keeps_distinct_epubs_whose_only_declaration_is_a_blank_title() {
    let surface = InMemorySearchSurface::new()
        .with_file("first.epub")
        .with_file("second.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_declarations("first.epub", None, Some(""))
        .with_declarations("second.epub", None, Some(""));

    let (selected, observer) =
        select_against_declared(&surface, &declarations, &["first.epub", "second.epub"]);

    let display_names: Vec<_> = selected
        .iter()
        .map(SelectedDocument::get_display_name)
        .collect();
    assert_eq!(display_names, ["first.epub", "second.epub"]);
    assert!(observer.selection_diagnostics().is_empty());
}

/// Pins the same-name case from the audit: a file name is never evidence of a duplicate.
///
/// Both EPUBs fall back to a path identity named `book.epub`, which used to be their
/// duplicate key, so the second was dropped although it is a different file.
#[test]
fn unreadable_epubs_sharing_a_file_name_in_different_directories_are_both_kept() {
    let surface = InMemorySearchSurface::new()
        .with_directory("first")
        .with_directory("second")
        .with_file("first/book.epub")
        .with_file("second/book.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_unreadable("first/book.epub")
        .with_unreadable("second/book.epub");

    let (selected, observer) = select_against_declared(
        &surface,
        &declarations,
        &["first/book.epub", "second/book.epub"],
    );

    let display_names: Vec<_> = selected
        .iter()
        .map(SelectedDocument::get_display_name)
        .collect();
    assert_eq!(display_names, ["book.epub", "book.epub"]);
    assert!(observer.selection_progress().iter().any(|progress| {
        matches!(
            progress,
            ExtractionRunObservation::EpubDeduplicationFinished {
                duplicates_found: 0,
                unique_remaining: 2,
                ..
            }
        )
    }));
    assert_eq!(
        observer
            .selection_diagnostics()
            .iter()
            .filter(|diagnostic| matches!(
                diagnostic,
                ExtractionRunObservation::UnreadableEpubDeclarations {
                    purpose: EpubDeclarationPurpose::Deduplication,
                    ..
                }
            ))
            .count(),
        2
    );
}

#[test]
fn select_documents_uses_declaration_derived_display_name() {
    let surface = InMemorySearchSurface::new().with_file("sample.epub");
    let declarations = DeclaredEpubDeclarations::new().with_declarations(
        "sample.epub",
        Some("Tester"),
        Some("Magic Test"),
    );

    let (selected, _) = select_against_declared(&surface, &declarations, &["sample.epub"]);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].get_display_name(), "Tester - Magic Test");
}

/// Verifies the declaration retention rule: what filtering retained is not acquired again.
#[test]
fn deduplication_reuses_the_declarations_filtering_retained() {
    let surface = InMemorySearchSurface::new().with_file("book.epub");
    let declarations = DeclaredEpubDeclarations::new().with_declarations(
        "book.epub",
        Some("Test Author"),
        Some("Magic Book"),
    );

    let (selected, _) = select_declared(
        &surface,
        &declarations,
        &magic_title_filter(),
        &["book.epub"],
        false,
    );

    // Both phases ran and both needed the declarations, but only filtering asked
    // for them. Before this seam existed the reuse was invisible to any assertion.
    assert_eq!(selected.len(), 1);
    assert_eq!(
        declarations.acquisitions(),
        vec![PathBuf::from("book.epub")]
    );
}

/// Verifies deduplication acquires exactly once per candidate when no filter ran.
#[test]
fn deduplication_acquires_each_candidate_once_when_no_filter_ran() {
    let surface = InMemorySearchSurface::new()
        .with_file("first.epub")
        .with_file("second.epub");
    let declarations = DeclaredEpubDeclarations::new()
        .with_declarations("first.epub", Some("First Creator"), Some("First Title"))
        .with_declarations("second.epub", Some("Second Creator"), Some("Second Title"));

    let (selected, _) =
        select_against_declared(&surface, &declarations, &["first.epub", "second.epub"]);

    assert_eq!(selected.len(), 2);
    assert_eq!(
        declarations.acquisitions(),
        vec![PathBuf::from("first.epub"), PathBuf::from("second.epub")]
    );
}
