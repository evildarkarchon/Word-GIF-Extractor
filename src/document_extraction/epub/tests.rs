//! Tests for EPUB file processing.

use super::*;
use crate::conversion::ConversionTarget;
use crate::document_extraction::EpubCoverPolicy;
use crate::document_extraction_warning::DocumentExtractionWarning;
use crate::document_search_surface::FilesystemSearchSurface;
use crate::document_selection::{
    DocumentSelectionOptions, EpubFilter, SelectedDocument, SelectedEpub, select_documents,
};
use crate::epub_declarations::EpubFileDeclarations;
use crate::image_format::ImageFormat;
use crate::image_write_pipeline::{ImageWriteFailure, ImageWritePolicy};
use crate::test_support::{
    MINIMAL_PNG, SilentExtractionRunObserver, TempTestPath, acquisition_failure_sources,
    corrupt_stored_payload, file_names_in, pipeline_accepting, pipeline_converting, temp_test_dir,
    valid_png, write_epub_fixture, write_epub_with_one_image, write_stored_epub_fixture,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Manifest item declaration `(id, href, media type, properties)` for an EPUB fixture.
type ManifestEntry<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

/// Archive payload entry `(archive path, bytes)` for an EPUB fixture.
type ArchiveEntry<'a> = (&'a str, &'a [u8]);

/// PNG magic bytes followed by invalid payload data so Archive image discovery identifies
/// PNG while Conversion policy decoding fails.
const CORRUPT_PNG: &[u8] = b"\x89PNG\r\n\x1A\nnot-a-valid-png";

/// The warning each filtered PNG cover candidate leaves behind.
const FILTERED_PNG_COVER_WARNING: DocumentExtractionWarning =
    DocumentExtractionWarning::UnsupportedCoverFormat {
        format: ImageFormat::Png,
    };

/// A JPEG payload whose magic bytes identify it and whose tail makes it unique.
fn jpeg(tag: &str) -> Vec<u8> {
    let mut payload = b"\xFF\xD8\xFF".to_vec();
    payload.extend_from_slice(tag.as_bytes());
    payload
}

/// The non-fatal warning recorded for a declared EPUB resource absent from the archive.
fn not_found(source_name: &str) -> DocumentExtractionWarning {
    DocumentExtractionWarning::archive_image_acquisition_failed(
        source_name,
        format!("EPUB resource not found: {source_name}"),
    )
}

/// Writes a regular file at `parent/name` so directory creation against that path fails.
fn write_blocking_file(parent: &Path, name: &str) -> PathBuf {
    let path = parent.join(name);
    fs::write(&path, b"not a directory").expect("blocking file should be creatable");
    path
}

/// Asserts that `failure` failed while creating an output directory during Image file emission.
#[track_caller]
fn assert_output_directory_creation_failed(failure: &ImageWriteFailure) {
    assert!(
        format!("{:#}", failure.error).contains("Failed to create output directory"),
        "unexpected failure: {:#}",
        failure.error
    );
}

/// Obtains one owned [`SelectedEpub`] handoff through production Document selection.
fn select_epub(epub_path: &Path, output_directory: &Path) -> SelectedEpub {
    let mut observer = SilentExtractionRunObserver;
    let epub_path = epub_path.to_path_buf();
    let selected = select_documents(
        DocumentSelectionOptions {
            inputs: std::slice::from_ref(&epub_path),
            recursive: false,
            output: Some(output_directory),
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
    .expect("EPUB fixture should be selected");

    match selected {
        SelectedDocument::Epub(document) => document,
        SelectedDocument::Office(_) => panic!("EPUB fixture should retain its selected kind"),
    }
}

/// Temporary workspace, EPUB archive, and Output placement directory for one EPUB
/// Document extraction test.
///
/// Owns the [`TempTestPath`] guard so the workspace stays on disk until the test
/// returns.
struct EpubFixture {
    temp_dir: TempTestPath,
    epub_path: PathBuf,
    output_directory: PathBuf,
}

impl EpubFixture {
    /// Creates a workspace with an empty output directory created up front so an
    /// empty listing is evidence that nothing was emitted.
    fn workspace(test_name: &str) -> Self {
        let temp_dir = temp_test_dir("epub", test_name);
        let epub_path = temp_dir.join("sample.epub");
        let output_directory = temp_dir.join("out");
        fs::create_dir_all(&output_directory).expect("output directory should be creatable");
        Self {
            temp_dir,
            epub_path,
            output_directory,
        }
    }

    /// Writes a deflated EPUB fixture with title `Test` and no creator.
    fn new(test_name: &str, manifest: &[ManifestEntry<'_>], archive: &[ArchiveEntry<'_>]) -> Self {
        let fixture = Self::workspace(test_name);
        write_epub_fixture(&fixture.epub_path, manifest, archive);
        fixture
    }

    /// Writes an uncompressed EPUB fixture with title `Magic Test` and creator `Tester`.
    fn stored(
        test_name: &str,
        manifest: &[ManifestEntry<'_>],
        archive: &[ArchiveEntry<'_>],
    ) -> Self {
        let fixture = Self::workspace(test_name);
        write_stored_epub_fixture(&fixture.epub_path, manifest, archive);
        fixture
    }

    /// Writes a navigable EPUB declaring one image resource with its payload present.
    fn with_one_image(test_name: &str, href: &str, mime: &str, data: &[u8]) -> Self {
        let fixture = Self::workspace(test_name);
        write_epub_with_one_image(&fixture.epub_path, href, mime, data);
        fixture
    }

    /// Writes an EPUB whose two cover candidates are both filtered out under a JPEG-only
    /// run, beside one JPEG normal image.
    ///
    /// Both candidates are magic-less payloads at `.jpg` paths declared `image/png`. A
    /// required cover never takes evidence from its path, so each is a PNG cover and is
    /// filtered; as a normal image the `.jpg` extension would identify it and it would be
    /// written. That difference is what makes the fallback's identity exclusion visible.
    fn with_two_filtered_covers(test_name: &str) -> Self {
        Self::new(
            test_name,
            &[
                ("cover", "images/art.jpg", "image/png", Some("cover-image")),
                ("filename-cover", "images/cover.jpg", "image/png", None),
                ("page", "images/page.jpg", "image/jpeg", None),
            ],
            &[
                ("OEBPS/images/art.jpg", b"declared cover without magic"),
                ("OEBPS/images/cover.jpg", b"filename cover without magic"),
                ("OEBPS/images/page.jpg", b"\xFF\xD8\xFFpage"),
            ],
        )
    }

    /// Writes an EPUB fixture whose Output placement directory is occupied by a regular
    /// file, forcing directory creation during Image file emission to fail.
    fn with_blocked_output_directory(
        test_name: &str,
        manifest: &[ManifestEntry<'_>],
        archive: &[ArchiveEntry<'_>],
    ) -> Self {
        let temp_dir = temp_test_dir("epub", test_name);
        fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
        let epub_path = temp_dir.join("sample.epub");
        let output_directory = write_blocking_file(&temp_dir, "blocked-output");
        write_epub_fixture(&epub_path, manifest, archive);
        Self {
            temp_dir,
            epub_path,
            output_directory,
        }
    }

    /// Obtains one owned [`SelectedEpub`] handoff through production Document selection.
    fn select(&self) -> SelectedEpub {
        select_epub(&self.epub_path, &self.output_directory)
    }

    /// Selects this fixture through production Document selection and runs [`extract`].
    fn extract(
        &self,
        cover_policy: Option<EpubCoverPolicy>,
        pipeline: &ImageWritePipeline,
    ) -> ImageWriteOutcome {
        extract(self.select(), cover_policy, pipeline)
    }

    /// Reads the emitted bytes of `name` from the fixture's Output placement directory.
    fn read_output(&self, name: &str) -> Vec<u8> {
        fs::read(self.output_directory.join(name)).expect("emitted image should be readable")
    }

    /// Returns the sorted file names emitted directly into the Output placement directory.
    fn output_file_names(&self) -> Vec<String> {
        file_names_in(&self.output_directory)
    }
}

#[test]
fn declared_cover_resource_is_acquired_and_emitted_as_one_file() {
    let cover = b"\xFF\xD8\xFFdeclared-cover";
    // The declared cover deliberately resolves after another resource, so it is not
    // the catalog's first entry: an extraction that reached for the wrong catalog entry
    // would acquire the wrong payload rather than fail.
    let fixture = EpubFixture::stored(
        "declared-cover-end-to-end",
        &[
            ("page", "images/a.png", "image/png", None),
            (
                "metadata-cover",
                "images/b.jpg",
                "image/jpeg",
                Some("cover-image"),
            ),
        ],
        &[
            ("OEBPS/images/a.png", MINIMAL_PNG),
            ("OEBPS/images/b.jpg", cover),
        ],
    );
    let pipeline = pipeline_accepting([ImageFormat::Jpg, ImageFormat::Png]);

    let result = fixture
        .extract(Some(EpubCoverPolicy::CoverOnly), &pipeline)
        .expect("a declared cover should be acquired and emitted");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().normal_images(), 0);
    assert!(result.warnings().is_empty());
    assert_eq!(fixture.read_output("Tester - Magic Test.jpg"), cover);
    assert_eq!(fixture.output_file_names(), ["Tester - Magic Test.jpg"]);
}

#[test]
fn extracts_epub_resource_by_magic_before_declared_extension_and_mime() {
    let fixture = EpubFixture::with_one_image(
        "magic-before-labels",
        "images/mislabeled.jpg",
        "image/jpeg",
        MINIMAL_PNG,
    );
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = fixture
        .extract(None, &pipeline)
        .expect("EPUB extraction should succeed");

    assert_eq!(result.tally().emitted(), 1);
    assert!(
        fixture
            .output_directory
            .join("Tester - Magic Test.png")
            .exists()
    );
    assert!(
        !fixture
            .output_directory
            .join("Tester - Magic Test.jpg")
            .exists()
    );
}

#[test]
fn extracts_epub_resource_by_magic_without_declared_image_hints() {
    let fixture = EpubFixture::with_one_image(
        "magic-without-hints",
        "images/mislabeled.bin",
        "application/octet-stream",
        MINIMAL_PNG,
    );
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = fixture
        .extract(None, &pipeline)
        .expect("EPUB extraction should succeed");

    assert_eq!(result.tally().emitted(), 1);
    assert!(
        fixture
            .output_directory
            .join("Tester - Magic Test.png")
            .exists()
    );
}

#[test]
fn missing_manifest_resource_warns_and_later_image_is_extracted() {
    let fixture = EpubFixture::stored(
        "missing-resource-continues",
        &[
            ("missing", "images/a.png", "image/png", None),
            ("valid", "images/b.png", "image/png", None),
        ],
        &[("OEBPS/images/b.png", MINIMAL_PNG)],
    );
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = fixture
        .extract(None, &pipeline)
        .expect("a missing resource should not abort the EPUB");

    assert_eq!(result.tally().emitted(), 1);
    assert!(matches!(
        result.warnings(),
        [DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
            source_name,
            detail,
        }] if source_name == "OEBPS/images/a.png"
            && detail == "EPUB resource not found: OEBPS/images/a.png"
    ));
    assert_eq!(fixture.read_output("Tester - Magic Test.png"), MINIMAL_PNG);
}

#[test]
fn epub_batch_output_uses_resolved_path_order() {
    let mut first_by_path = MINIMAL_PNG.to_vec();
    first_by_path.push(1);
    let mut second_by_path = MINIMAL_PNG.to_vec();
    second_by_path.push(2);
    let fixture = EpubFixture::stored(
        "resolved-path-order",
        &[
            ("z", "images/z.png", "image/png", None),
            ("a", "images/a.png", "image/png", None),
        ],
        &[
            ("OEBPS/images/z.png", &second_by_path),
            ("OEBPS/images/a.png", &first_by_path),
        ],
    );
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = fixture
        .extract(None, &pipeline)
        .expect("EPUB extraction should succeed");

    assert_eq!(result.tally().emitted(), 2);
    assert_eq!(
        fixture.read_output("Tester - Magic Test_1.png"),
        first_by_path
    );
    assert_eq!(
        fixture.read_output("Tester - Magic Test_2.png"),
        second_by_path
    );
}

#[test]
fn archive_open_failure_after_selection_is_a_fatal_extraction_error() {
    let fixture = EpubFixture::with_one_image(
        "archive-open-failure",
        "images/image.png",
        "image/png",
        MINIMAL_PNG,
    );
    let selected = fixture.select();
    fs::remove_file(&fixture.epub_path).expect("selected EPUB should be removable");
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let failure =
        extract(selected, None, &pipeline).expect_err("archive-open failure should be fatal");

    assert!(
        failure
            .error
            .to_string()
            .contains("Failed to open input file"),
        "unexpected failure: {}",
        failure.error
    );
    assert_eq!(failure.partial.tally().emitted(), 0);
}

/// Proves that several distinct manifest spellings resolve to one Archive resource identity.
///
/// `images/cover%2Ejpg`, `images/cover.jpg` and `images/cover%2ejpg` are three declared
/// references to a single archive payload, so exactly one of them is ever acquired and
/// the rest are excluded from normal fallback.
#[test]
fn aliasing_manifest_spellings_resolve_to_one_archive_identity() {
    let corrupt_cover = b"uniquely corrupt cover payload";
    let fixture = EpubFixture::stored(
        "aliasing-cover-identity",
        &[
            (
                "metadata-cover",
                "images/cover%2Ejpg",
                "image/jpeg",
                Some("cover-image"),
            ),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            ("non-cover-alias", "images/cover%2ejpg", "image/jpeg", None),
            ("page", "images/page.png", "image/png", None),
        ],
        &[
            ("OEBPS/images/cover.jpg", corrupt_cover),
            ("OEBPS/images/page.png", MINIMAL_PNG),
        ],
    );
    corrupt_stored_payload(&fixture.epub_path, corrupt_cover);
    let pipeline = pipeline_accepting([ImageFormat::Jpg, ImageFormat::Png]);

    let result = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect("one failed resolved cover should allow batch fallback");

    // One acquisition warning for three spellings is the observable form of one identity:
    // the two aliases were neither attempted again nor revisited by normal fallback.
    assert_eq!(result.warnings().len(), 1, "{:?}", result.warnings());
    assert_eq!(
        acquisition_failure_sources(result.warnings()),
        vec!["OEBPS/images/cover%2Ejpg"]
    );
    assert_eq!(result.tally().emitted(), 1);
    assert!(result.tally().normal_images() > 0);
    assert_eq!(fixture.read_output("Tester - Magic Test.png"), MINIMAL_PNG);
    assert_eq!(fixture.output_file_names(), ["Tester - Magic Test.png"]);
}

/// Extracts normal images from an EPUB declaring one image by `href` and storing it at
/// `entry`, then asserts it was emitted as the only file with no warnings.
///
/// Every fixture's package document is `OEBPS/content.opf`, so `href` is relative to
/// `OEBPS/` unless it is path-absolute.
fn assert_reference_is_emitted(test_name: &str, href: &str, entry: &str) {
    let fixture = EpubFixture::stored(
        test_name,
        &[("image", href, "image/png", None)],
        &[(entry, MINIMAL_PNG)],
    );
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = fixture
        .extract(None, &pipeline)
        .expect("EPUB extraction should succeed");

    assert_eq!(result.tally().emitted(), 1, "{href} should be emitted");
    assert!(result.warnings().is_empty(), "{:?}", result.warnings());
    assert_eq!(fixture.read_output("Tester - Magic Test.png"), MINIMAL_PNG);
}

#[test]
fn parent_relative_reference_from_package_directory_is_emitted() {
    assert_reference_is_emitted(
        "parent-relative-reference",
        "../Images/a.png",
        "Images/a.png",
    );
}

#[test]
fn path_absolute_reference_resolves_against_the_archive_root() {
    assert_reference_is_emitted("path-absolute-reference", "/Images/a.png", "Images/a.png");
}

#[test]
fn current_directory_reference_is_emitted() {
    assert_reference_is_emitted(
        "current-directory-reference",
        "./images/a.png",
        "OEBPS/images/a.png",
    );
}

#[test]
fn escaping_reference_warns_and_later_image_is_extracted() {
    // From `OEBPS/`, two `..` segments climb above the archive root. The escaping
    // reference sorts before the valid one (`.` precedes `i`), so the valid image is
    // the later one and must survive the warning.
    let fixture = EpubFixture::stored(
        "escaping-reference-warns",
        &[
            ("escaping", "../../outside.png", "image/png", None),
            ("valid", "images/b.png", "image/png", None),
        ],
        &[("OEBPS/images/b.png", MINIMAL_PNG)],
    );
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = fixture
        .extract(None, &pipeline)
        .expect("an escaping reference should not abort the EPUB");

    assert_eq!(result.tally().emitted(), 1);
    assert!(
        matches!(
            result.warnings(),
            [DocumentExtractionWarning::ArchiveImageAcquisitionFailed {
                source_name,
                detail,
            }] if source_name == "OEBPS/../../outside.png"
                && detail == "EPUB resource outside the archive: OEBPS/../../outside.png"
        ),
        "{:?}",
        result.warnings()
    );
    assert_eq!(fixture.read_output("Tester - Magic Test.png"), MINIMAL_PNG);
}

#[test]
fn the_declared_cover_is_attempted_before_the_filename_candidate() {
    // The filename candidate deliberately sorts earlier in the catalog, so an attempt
    // order that merely followed catalog order would attempt it first.
    let fixture = EpubFixture::new(
        "declared-before-filename",
        &[
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            (
                "metadata-cover",
                "images/z-art.png",
                "image/png",
                Some("cover-image"),
            ),
        ],
        &[],
    );
    let pipeline = pipeline_accepting([ImageFormat::Jpg, ImageFormat::Png]);

    let result = fixture
        .extract(Some(EpubCoverPolicy::CoverOnly), &pipeline)
        .expect("retried cover candidates should complete without fallback");

    assert_eq!(
        result.warnings(),
        &[
            not_found("OEBPS/images/z-art.png"),
            not_found("OEBPS/images/cover.jpg"),
        ]
    );
    assert_eq!(result.tally().emitted(), 0);
}

#[test]
fn the_filename_cover_is_the_first_deterministic_jpeg_family_candidate() {
    for (extension, should_match) in [
        ("jpg", true),
        ("jpeg", true),
        ("jpe", true),
        ("jfif", true),
        ("png", false),
        ("gif", false),
        ("webp", false),
        ("bmp", false),
    ] {
        let href = format!("images/CoVeR.{extension}");
        let entry = format!("OEBPS/images/CoVeR.{extension}");
        let payload = jpeg("filename-candidate");
        let fixture = EpubFixture::new(
            &format!("filename-extension-{extension}"),
            &[("filename-candidate", &href, "image/jpeg", None)],
            &[(entry.as_str(), &payload)],
        );
        let pipeline = pipeline_accepting([ImageFormat::Jpg]);

        let result = fixture
            .extract(Some(EpubCoverPolicy::CoverOnly), &pipeline)
            .expect("a filename-cover decision should complete normally");

        // An attempted candidate is a readable JPEG, so attempting it writes it; a
        // candidate the heuristic rejects is never read and leaves no trace.
        let expected_files = if should_match {
            vec!["Test.jpg".to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            fixture.output_file_names(),
            expected_files,
            "unexpected filename-cover decision for .{extension}"
        );
        assert_eq!(result.tally().covers(), usize::from(should_match));
        assert!(result.warnings().is_empty(), "{:?}", result.warnings());
    }

    // Two JPEG-family covers: the earlier catalog entry wins, so the decision is fixed
    // by the catalog's deterministic ordering rather than by which one is found first.
    let first = jpeg("first-cover");
    let later = jpeg("later-cover");
    let fixture = EpubFixture::new(
        "filename-first-deterministic",
        &[
            ("later", "z/cover.jpg", "image/jpeg", None),
            ("first", "a/cover.jpeg", "image/jpeg", None),
        ],
        &[
            ("OEBPS/a/cover.jpeg", &first),
            ("OEBPS/z/cover.jpg", &later),
        ],
    );
    let pipeline = pipeline_accepting([ImageFormat::Jpg]);

    let result = fixture
        .extract(Some(EpubCoverPolicy::CoverOnly), &pipeline)
        .expect("the first deterministic filename candidate should complete the decision");

    assert_eq!(result.tally().covers(), 1);
    assert_eq!(fixture.output_file_names(), vec!["Test.jpg".to_string()]);
    assert_eq!(fixture.read_output("Test.jpg"), first);
}

/// Pins that a written cover ends the search before the filename candidate and fallback.
///
/// Rewritten from the completed-is-terminal rule, under which a filtered cover also
/// ended the search having written nothing. A usable cover now means a written cover
/// (ADR-0023): the filtered case moved to
/// `a_filtered_declared_cover_hands_over_to_the_filename_candidate`, and these cases
/// are the covers whose conversion fell back, which are written all the same.
#[test]
fn a_written_cover_is_terminal_before_the_filename_candidate_and_fallback() {
    // An unsupported cover conversion and a failed cover conversion both write the
    // cover in its original bytes as a conversion-skipped cover (ADR-0023), and EPUB
    // cover extraction must treat that written cover as final, whatever warning came
    // with it.
    let cases = [
        (
            "conversion-skipped",
            "images/art.svg",
            "OEBPS/images/art.svg",
            "image/svg+xml",
            b"<svg/>".as_slice(),
            pipeline_converting(
                [ImageFormat::Svg, ImageFormat::Jpg],
                ConversionTarget::Png,
                None,
            ),
            DocumentExtractionWarning::ConversionSkipped {
                source_name: "OEBPS/images/art.svg".to_string(),
                format: ImageFormat::Svg,
            },
            "Test.svg",
        ),
        (
            "conversion-failed",
            "images/art.png",
            "OEBPS/images/art.png",
            "image/png",
            CORRUPT_PNG,
            pipeline_converting(
                [ImageFormat::Png, ImageFormat::Jpg],
                ConversionTarget::Jpg,
                None,
            ),
            DocumentExtractionWarning::ConversionFailed {
                source_name: "OEBPS/images/art.png".to_string(),
                detail: "Failed to decode image".to_string(),
            },
            "Test.png",
        ),
    ];
    for (
        case,
        cover_href,
        cover_entry,
        cover_mime,
        cover_payload,
        pipeline,
        warning,
        written_cover,
    ) in cases
    {
        let filename_cover = jpeg("filename-cover");
        let page = jpeg("page");
        let fixture = EpubFixture::new(
            &format!("written-is-terminal-{case}"),
            &[
                (
                    "metadata-cover",
                    cover_href,
                    cover_mime,
                    Some("cover-image"),
                ),
                ("filename-cover", "images/cover.jpg", "image/jpeg", None),
                ("page", "images/page.jpg", "image/jpeg", None),
            ],
            &[
                (cover_entry, cover_payload),
                ("OEBPS/images/cover.jpg", &filename_cover),
                ("OEBPS/images/page.jpg", &page),
            ],
        );

        let result = fixture
            .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
            .expect("a written cover should end the decision normally");

        // Both the filename candidate and the fallback page are readable JPEGs the
        // pipeline accepts, so reaching either would have written a file of its own
        // beside the declared cover.
        assert_eq!(fixture.output_file_names(), vec![written_cover], "{case}");
        assert_eq!(fixture.read_output(written_cover), cover_payload, "{case}");
        assert_eq!(result.warnings(), &[warning], "{case}");
        assert_eq!(result.tally().covers(), 1, "{case}");
        assert_eq!(result.tally().conversion_skipped(), 1, "{case}");
        assert_eq!(result.tally().converted(), 0, "{case}");
        assert_eq!(result.tally().normal_images(), 0, "{case}");
    }
}

/// Pins that a declared cover filtered out by the allowed formats hands over.
///
/// Rewritten from the `filtered` case of the old completed-is-terminal table, which
/// asserted that the filtered cover ended the search with nothing written. The
/// filtered cover writes nothing, so the filename candidate is attempted and written;
/// that written cover then ends the search before fallback reaches the page (ADR-0023).
#[test]
fn a_filtered_declared_cover_hands_over_to_the_filename_candidate() {
    let filename_cover = jpeg("filename-cover");
    let page = jpeg("page");
    let fixture = EpubFixture::new(
        "filtered-hands-over",
        &[
            (
                "metadata-cover",
                "images/art.png",
                "image/png",
                Some("cover-image"),
            ),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            ("page", "images/page.jpg", "image/jpeg", None),
        ],
        &[
            ("OEBPS/images/art.png", MINIMAL_PNG),
            ("OEBPS/images/cover.jpg", &filename_cover),
            ("OEBPS/images/page.jpg", &page),
        ],
    );
    let pipeline = pipeline_accepting([ImageFormat::Jpg]);

    let result = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect("a filtered declared cover should hand over normally");

    assert_eq!(fixture.output_file_names(), vec!["Test.jpg".to_string()]);
    assert_eq!(fixture.read_output("Test.jpg"), filename_cover);
    assert_eq!(
        result.warnings(),
        &[DocumentExtractionWarning::UnsupportedCoverFormat {
            format: ImageFormat::Png,
        }]
    );
    assert_eq!(result.tally().covers(), 1);
    assert_eq!(result.tally().normal_images(), 0);
}

#[test]
fn an_unreadable_declared_cover_hands_over_to_the_filename_candidate() {
    let unreadable_cover = jpeg("uniquely corrupt declared cover");
    let filename_cover = jpeg("filename-cover");
    let fixture = EpubFixture::stored(
        "unreadable-declared-hands-over",
        &[
            (
                "metadata-cover",
                "images/art.jpg",
                "image/jpeg",
                Some("cover-image"),
            ),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
        ],
        &[
            ("OEBPS/images/art.jpg", &unreadable_cover),
            ("OEBPS/images/cover.jpg", &filename_cover),
        ],
    );
    corrupt_stored_payload(&fixture.epub_path, &unreadable_cover);
    let pipeline = pipeline_accepting([ImageFormat::Jpg]);

    let result = fixture
        .extract(Some(EpubCoverPolicy::CoverOnly), &pipeline)
        .expect("an unreadable declared cover should allow the filename candidate");

    assert_eq!(result.tally().emitted(), 1);
    assert_eq!(result.tally().normal_images(), 0);
    assert_eq!(result.warnings().len(), 1, "{:?}", result.warnings());
    assert_eq!(
        acquisition_failure_sources(result.warnings()),
        vec!["OEBPS/images/art.jpg"]
    );
    assert_eq!(
        fixture.read_output("Tester - Magic Test.jpg"),
        filename_cover
    );
}

#[test]
fn cover_retry_warnings_precede_the_normal_fallback_warning() {
    let fixture = EpubFixture::new(
        "retry-warnings-before-fallback",
        &[
            (
                "metadata-cover",
                "images/missing.png",
                "image/png",
                Some("cover-image"),
            ),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            ("page", "images/page.png", "image/png", None),
        ],
        &[("OEBPS/images/page.png", b"not actually a png")],
    );
    let pipeline = pipeline_accepting([ImageFormat::Png]);

    let result = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect("unreadable cover candidates should allow normal fallback");

    // Each unreadable candidate warns once, so fallback did not revisit either one.
    assert_eq!(
        result.warnings(),
        &[
            not_found("OEBPS/images/missing.png"),
            not_found("OEBPS/images/cover.jpg"),
            DocumentExtractionWarning::ExtensionFallback {
                source_name: "OEBPS/images/page.png".to_string(),
                format: ImageFormat::Png,
            },
        ]
    );
    assert_eq!(result.tally().emitted(), 1);
    assert!(result.tally().normal_images() > 0);
    assert_eq!(fixture.output_file_names(), vec!["Test.png".to_string()]);
}

#[test]
fn cover_retries_precede_partial_normal_fallback_facts() {
    // The singular-versus-numbered lookahead emits the converted PNG only once the GIF
    // arrives, and then fails routing the GIF into a destination a file occupies.
    // Before either, fallback visits a declared page with no archive entry, so the
    // partial facts carry a fallback warning whose place after the cover retries'
    // warnings shows the order the scope folded them in.
    let first = valid_png();
    let fixture = EpubFixture::new(
        "retries-before-partial-fallback",
        &[
            (
                "metadata-cover",
                "images/missing.png",
                "image/png",
                Some("cover-image"),
            ),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            ("absent-page", "images/absent.png", "image/png", None),
            ("first", "images/first.png", "image/png", None),
            ("second", "images/second.gif", "image/gif", None),
        ],
        &[
            ("OEBPS/images/first.png", &first),
            ("OEBPS/images/second.gif", b"GIF89a"),
        ],
    );
    let blocked_gif_destination = write_blocking_file(&fixture.temp_dir, "blocked-gifs");
    let pipeline = pipeline_converting(
        [ImageFormat::Png, ImageFormat::Gif, ImageFormat::Jpg],
        ConversionTarget::Jpg,
        Some(blocked_gif_destination),
    );

    let failure = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect_err("a fallback emission failure should retain earlier normal output");

    assert_output_directory_creation_failed(&failure);
    assert_eq!(failure.partial.tally().emitted(), 1);
    assert_eq!(failure.partial.tally().converted(), 1);
    assert_eq!(failure.partial.tally().gifs_routed(), 0);
    assert_eq!(failure.partial.tally().conversion_skipped(), 0);
    assert!(failure.partial.tally().normal_images() > 0);
    assert_eq!(
        failure.partial.warnings(),
        &[
            not_found("OEBPS/images/missing.png"),
            not_found("OEBPS/images/cover.jpg"),
            not_found("OEBPS/images/absent.png"),
        ]
    );
    assert_eq!(fixture.output_file_names(), vec!["Test_1.jpg".to_string()]);
}

#[test]
fn a_routed_gif_fact_precedes_a_later_normal_fallback_failure() {
    // The GIF waits on the lookahead until the PNG arrives; it is then routed into its
    // own destination before the PNG fails against an output directory a file occupies.
    let fixture = EpubFixture::with_blocked_output_directory(
        "routed-gif-before-fallback-failure",
        &[
            (
                "metadata-cover",
                "images/missing.png",
                "image/png",
                Some("cover-image"),
            ),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            ("animation", "images/a.gif", "image/gif", None),
            ("page", "images/b.png", "image/png", None),
        ],
        &[
            ("OEBPS/images/a.gif", b"GIF89a"),
            ("OEBPS/images/b.png", MINIMAL_PNG),
        ],
    );
    let gif_dir = fixture.temp_dir.join("gifs");
    let pipeline = ImageWritePipeline::new(ImageWritePolicy::new(
        HashSet::from([ImageFormat::Gif, ImageFormat::Png]),
        None,
        Some(gif_dir.clone()),
    ));

    let failure = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect_err("a later normal emission failure should retain the routed GIF");

    assert_output_directory_creation_failed(&failure);
    assert_eq!(failure.partial.tally().emitted(), 1);
    assert_eq!(failure.partial.tally().gifs_routed(), 1);
    assert_eq!(failure.partial.tally().converted(), 0);
    assert!(failure.partial.tally().normal_images() > 0);
    // The cover warnings come first: the routed GIF is a fallback fact, and fallback
    // ran only after both cover candidates had been tried.
    assert_eq!(
        failure.partial.warnings(),
        &[
            not_found("OEBPS/images/missing.png"),
            not_found("OEBPS/images/cover.jpg"),
        ]
    );
    assert_eq!(fs::read(gif_dir.join("Test_1.gif")).unwrap(), b"GIF89a");
}

#[test]
fn a_fatal_cover_emission_stops_the_filename_candidate_and_normal_fallback() {
    let filename_cover = jpeg("filename-cover");
    let fixture = EpubFixture::new(
        "fatal-cover-emission-stops",
        &[
            (
                "metadata-cover",
                "images/art.gif",
                "image/gif",
                Some("cover-image"),
            ),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            ("page", "images/page.png", "image/png", None),
        ],
        &[
            ("OEBPS/images/art.gif", b"GIF89a"),
            ("OEBPS/images/cover.jpg", &filename_cover),
            ("OEBPS/images/page.png", MINIMAL_PNG),
        ],
    );
    let blocked_gif_destination = write_blocking_file(&fixture.temp_dir, "blocked-gifs");
    let pipeline = ImageWritePipeline::new(ImageWritePolicy::new(
        HashSet::from([ImageFormat::Gif, ImageFormat::Jpg, ImageFormat::Png]),
        None,
        Some(blocked_gif_destination),
    ));

    let failure = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect_err("a fatal cover emission should abort the decision");

    assert_output_directory_creation_failed(&failure);
    assert_eq!(failure.partial.tally().emitted(), 0);
    assert_eq!(failure.partial.tally().gifs_routed(), 0);
    assert_eq!(failure.partial.tally().normal_images(), 0);
    assert!(failure.partial.warnings().is_empty());
    // The filename candidate and the fallback page both write into the output
    // directory, which stayed empty, so neither was reached.
    assert!(fixture.output_file_names().is_empty());
}

#[test]
fn a_cover_emission_error_propagates_with_its_retained_facts() {
    let fixture = EpubFixture::with_blocked_output_directory(
        "cover-emission-error-retains-facts",
        &[
            (
                "metadata-cover",
                "images/missing.png",
                "image/png",
                Some("cover-image"),
            ),
            (
                "filename-cover",
                "images/cover.jpg",
                "application/octet-stream",
                None,
            ),
            ("page", "images/page.png", "image/png", None),
        ],
        &[
            ("OEBPS/images/cover.jpg", &[0x5a; 64]),
            ("OEBPS/images/page.png", b"not actually a png"),
        ],
    );
    let pipeline = pipeline_accepting([ImageFormat::Jpg, ImageFormat::Png]);

    let failure = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect_err("an emission failure must abort cover extraction");

    assert_output_directory_creation_failed(&failure);
    assert_eq!(failure.partial.tally().emitted(), 0);
    // Fallback would have added the page's extension-fallback warning, so its absence
    // shows the failed cover emission ended the sequence.
    assert_eq!(
        failure.partial.warnings(),
        &[
            not_found("OEBPS/images/missing.png"),
            DocumentExtractionWarning::CoverDefaultToJpeg {
                mime: "application/octet-stream".to_string(),
            },
        ]
    );
}

/// Verifies that two EPUB normal images that both fail conversion give two warnings
/// that tell the images apart, because each names its source image rather than the
/// document both share.
#[test]
fn epub_normal_image_conversion_warnings_name_each_source_image() {
    let fixture = EpubFixture::new(
        "epub-conversion-warning-sources",
        &[
            ("first", "images/first.png", "image/png", None),
            ("second", "images/second.png", "image/png", None),
        ],
        &[
            ("OEBPS/images/first.png", CORRUPT_PNG),
            ("OEBPS/images/second.png", CORRUPT_PNG),
        ],
    );
    let pipeline = pipeline_converting([ImageFormat::Png], ConversionTarget::Jpg, None);

    let facts = fixture
        .extract(None, &pipeline)
        .expect("EPUB extraction with failing conversions should complete");

    assert_eq!(facts.tally().conversion_skipped(), 2);
    assert_eq!(
        facts.warnings(),
        &[
            DocumentExtractionWarning::ConversionFailed {
                source_name: "OEBPS/images/first.png".to_string(),
                detail: "Failed to decode image".to_string(),
            },
            DocumentExtractionWarning::ConversionFailed {
                source_name: "OEBPS/images/second.png".to_string(),
                detail: "Failed to decode image".to_string(),
            },
        ]
    );
}

/// Verifies that when every cover candidate writes nothing, `CoverThenNormalImages`
/// falls back to normal images, excluding every attempted cover payload.
///
/// Both covers are filtered, so neither was a usable cover (ADR-0023). Writing either
/// again as a normal image would add a file and an extension-fallback warning.
#[test]
fn epub_cover_fallback_runs_when_no_candidate_writes_a_cover() {
    let fixture = EpubFixture::with_two_filtered_covers("epub-no-written-cover-falls-back");
    let pipeline = pipeline_accepting([ImageFormat::Jpg]);

    let facts = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect("filtered cover candidates should fall back and complete");

    assert_eq!(
        facts.warnings(),
        &[FILTERED_PNG_COVER_WARNING, FILTERED_PNG_COVER_WARNING]
    );
    assert_eq!(facts.tally().normal_images(), 1);
    assert_eq!(facts.tally().covers(), 0);
    assert_eq!(fixture.output_file_names(), ["Test.jpg"]);
    assert_eq!(fixture.read_output("Test.jpg"), b"\xFF\xD8\xFFpage");
}

/// Verifies that when every cover candidate writes nothing under `CoverOnly`, nothing
/// is written and each passed-over candidate's warning explains why.
#[test]
fn epub_cover_only_writes_nothing_when_no_candidate_writes_a_cover() {
    let fixture = EpubFixture::with_two_filtered_covers("epub-no-written-cover-cover-only");
    let pipeline = pipeline_accepting([ImageFormat::Jpg]);

    let facts = fixture
        .extract(Some(EpubCoverPolicy::CoverOnly), &pipeline)
        .expect("filtered cover candidates should complete without output");

    assert_eq!(
        facts.warnings(),
        &[FILTERED_PNG_COVER_WARNING, FILTERED_PNG_COVER_WARNING]
    );
    assert_eq!(facts.tally().normal_images(), 0);
    assert_eq!(facts.tally().covers(), 0);
    assert!(fixture.output_file_names().is_empty());
}

/// Verifies that a declared GIF cover routed to the GIF destination is a written
/// cover, so it ends the search before the filename candidate and fallback.
///
/// Routing writes nothing into the output directory; counting only files there would
/// have handed over to `cover.jpg` and produced a second cover.
#[test]
fn epub_routed_gif_cover_ends_the_search_before_the_filename_candidate_and_fallback() {
    let fixture = EpubFixture::new(
        "epub-routed-gif-cover-is-written",
        &[
            ("cover", "images/art.gif", "image/gif", Some("cover-image")),
            ("filename-cover", "images/cover.jpg", "image/jpeg", None),
            ("page", "images/page.jpg", "image/jpeg", None),
        ],
        &[
            ("OEBPS/images/art.gif", b"GIF89a"),
            ("OEBPS/images/cover.jpg", b"\xFF\xD8\xFFfilename cover"),
            ("OEBPS/images/page.jpg", b"\xFF\xD8\xFFpage"),
        ],
    );
    let gif_dir = fixture.temp_dir.join("gifs");
    let pipeline = ImageWritePipeline::new(ImageWritePolicy::new(
        HashSet::from([ImageFormat::Gif, ImageFormat::Jpg]),
        None,
        Some(gif_dir.clone()),
    ));

    let facts = fixture
        .extract(Some(EpubCoverPolicy::CoverThenNormalImages), &pipeline)
        .expect("a routed GIF cover should complete");

    assert!(facts.warnings().is_empty());
    assert_eq!(facts.tally().normal_images(), 0);
    assert_eq!(facts.tally().covers(), 1);
    assert_eq!(facts.tally().gifs_routed(), 1);
    assert_eq!(file_names_in(&gif_dir), ["Test.gif"]);
    assert!(
        fixture.output_file_names().is_empty(),
        "neither the filename cover nor the fallback page should be written"
    );
}
