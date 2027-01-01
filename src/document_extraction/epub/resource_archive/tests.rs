//! Tests for the EPUB resource archive session.

use super::*;
use crate::test_support::{temp_epub_path, write_zip_archive};
use std::cell::Cell;
use std::fs;
use std::path::Path;

/// Marks the first central-directory entry encrypted so ZIP parsing still succeeds.
fn mark_first_entry_encrypted(path: &Path) {
    let mut archive = fs::read(path).expect("test archive should be readable");
    let central_header = archive
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
        .expect("fixture should contain a central-directory header");
    archive[central_header + 8] |= 1;
    fs::write(path, archive).expect("test archive corruption should be writable");
}

/// Sentinel used to verify consumer errors retain their concrete identity.
#[derive(Debug)]
struct ConsumerFailure;

impl fmt::Display for ConsumerFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("sentinel consumer failure")
    }
}

impl std::error::Error for ConsumerFailure {}

#[test]
fn exact_manifest_path_wins_before_percent_decoded_alias() {
    let path = temp_epub_path("resource-archive", "exact-before-decoded");
    write_zip_archive(
        &path,
        &[
            ("OPS/image%20one.png", b"exact"),
            ("OPS/image one.png", b"decoded"),
        ],
    );
    EpubResourceArchive::open(
        &path,
        &[EpubResourceDeclaration::new(
            "image",
            Path::new("OPS/image%20one.png"),
            "image/png",
        )],
        |catalog, mut payloads| {
            let acquired = payloads
                .acquire(&catalog[0], |payload| {
                    let mut data = Vec::new();
                    payload.read_to_end(&mut data)?;
                    Ok(data)
                })
                .expect("reader operation should succeed");
            let ResourceAcquisition::Acquired(data) = acquired else {
                panic!("resource should be available");
            };

            assert_eq!(data, b"exact");
        },
    )
    .expect("resource archive should open");
}

#[test]
fn percent_decoded_aliases_share_archive_resource_identity() {
    let path = temp_epub_path("resource-archive", "decoded-alias-identity");
    write_zip_archive(&path, &[("OPS/image one.png", b"shared")]);
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new("encoded", Path::new("OPS/image%20one.png"), "image/png"),
            EpubResourceDeclaration::new("decoded", Path::new("OPS/image one.png"), "image/png"),
        ],
        |catalog, mut payloads| {
            let encoded = &catalog[0];
            let decoded = &catalog[1];
            assert_eq!(encoded.identity(), decoded.identity());
            let acquired = payloads
                .acquire(encoded, |payload| {
                    let mut data = Vec::new();
                    payload.read_to_end(&mut data)?;
                    Ok(data)
                })
                .expect("reader operation should succeed");
            let ResourceAcquisition::Acquired(data) = acquired else {
                panic!("encoded alias should resolve");
            };
            assert_eq!(data, b"shared");
        },
    )
    .expect("resource archive should open");
}

#[test]
fn unresolved_duplicate_manifest_paths_have_distinct_archive_resource_identities() {
    let path = temp_epub_path("resource-archive", "unresolved-identity");
    write_zip_archive(&path, &[("OPS/other.png", b"other")]);
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new("first", Path::new("OPS/missing.png"), "image/png"),
            EpubResourceDeclaration::new("second", Path::new("OPS/missing.png"), "image/png"),
        ],
        |catalog, _payloads| {
            assert_ne!(catalog[0].identity(), catalog[1].identity());
        },
    )
    .expect("resource archive should open despite unresolved resources");
}

#[test]
fn resources_are_ordered_by_resolved_path_with_manifest_fallback() {
    let path = temp_epub_path("resource-archive", "deterministic-order");
    write_zip_archive(&path, &[("OPS/z.png", b"z"), ("OPS/a one.png", b"a")]);
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new("z", Path::new("OPS/z.png"), "image/png"),
            EpubResourceDeclaration::new("a", Path::new("OPS/a%20one.png"), "image/png"),
            EpubResourceDeclaration::new("missing", Path::new("OPS/missing.png"), "image/png"),
        ],
        |catalog, _payloads| {
            let ids: Vec<_> = catalog.iter().map(EpubResource::id).collect();
            assert_eq!(ids, ["a", "missing", "z"]);
        },
    )
    .expect("resource archive should open");
}

#[test]
fn resource_order_uses_manifest_id_ties_and_retains_equal_declaration_order() {
    let path = temp_epub_path("resource-archive", "deterministic-ties");
    write_zip_archive(&path, &[("OPS/resolved.png", b"resolved")]);
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new("resolved-b", Path::new("OPS/resolved.png"), "resolved-b"),
            EpubResourceDeclaration::new(
                "unresolved-b",
                Path::new("OPS/missing.png"),
                "unresolved-b",
            ),
            EpubResourceDeclaration::new("equal", Path::new("OPS/missing.png"), "equal-first"),
            EpubResourceDeclaration::new("resolved-a", Path::new("OPS/resolved.png"), "resolved-a"),
            EpubResourceDeclaration::new("equal", Path::new("OPS/missing.png"), "equal-second"),
            EpubResourceDeclaration::new(
                "unresolved-a",
                Path::new("OPS/missing.png"),
                "unresolved-a",
            ),
        ],
        |catalog, _payloads| {
            let ordered: Vec<_> = catalog
                .iter()
                .map(|resource| (resource.id(), resource.mime()))
                .collect();
            assert_eq!(
                ordered,
                [
                    ("equal", "equal-first"),
                    ("equal", "equal-second"),
                    ("unresolved-a", "unresolved-a"),
                    ("unresolved-b", "unresolved-b"),
                    ("resolved-a", "resolved-a"),
                    ("resolved-b", "resolved-b"),
                ]
            );
        },
    )
    .expect("resource archive should open");
}

#[test]
fn invalid_percent_encoded_path_is_retained_as_typed_acquisition_failure() {
    let path = temp_epub_path("resource-archive", "invalid-percent-encoding");
    write_zip_archive(&path, &[("OPS/other.png", b"other")]);
    EpubResourceArchive::open(
        &path,
        &[EpubResourceDeclaration::new(
            "invalid",
            Path::new("OPS/image%FF.png"),
            "image/png",
        )],
        |catalog, mut payloads| {
            let unavailable = payloads
                .acquire(&catalog[0], |_| -> Result<()> {
                    panic!("unresolved resource must not invoke the reader operation")
                })
                .expect("reader operation should not fail");

            assert!(matches!(
                unavailable,
                ResourceAcquisition::Unavailable(
                    ResourceUnavailable::InvalidPercentEncoding { .. }
                )
            ));
        },
    )
    .expect("resource archive should open despite unresolved resources");
}

#[test]
fn malformed_percent_escape_is_retained_as_typed_acquisition_failure() {
    let path = temp_epub_path("resource-archive", "malformed-percent-escape");
    write_zip_archive(&path, &[("OPS/other.png", b"other")]);
    EpubResourceArchive::open(
        &path,
        &[EpubResourceDeclaration::new(
            "invalid",
            Path::new("OPS/image%ZZ.png"),
            "image/png",
        )],
        |catalog, mut payloads| {
            let unavailable = payloads
                .acquire(&catalog[0], |_| -> Result<()> {
                    panic!("unresolved resource must not invoke the reader operation")
                })
                .expect("reader operation should not fail");

            assert!(matches!(
                unavailable,
                ResourceAcquisition::Unavailable(
                    ResourceUnavailable::InvalidPercentEncoding { .. }
                )
            ));
        },
    )
    .expect("resource archive should open despite unresolved resources");
}

#[test]
fn unopenable_resource_is_nonfatal_and_does_not_invoke_its_consumer() {
    let path = temp_epub_path("resource-archive", "unopenable-entry");
    write_zip_archive(&path, &[("OPS/image.png", b"payload")]);
    mark_first_entry_encrypted(&path);

    EpubResourceArchive::open(
        &path,
        &[EpubResourceDeclaration::new(
            "image",
            Path::new("OPS/image.png"),
            "image/png",
        )],
        |catalog, mut payloads| {
            let acquisition = payloads
                .acquire(&catalog[0], |_| -> Result<()> {
                    panic!("unopenable resource must not invoke the consumer")
                })
                .expect("entry-open failure should remain non-fatal");
            assert!(matches!(
                acquisition,
                ResourceAcquisition::Unavailable(ResourceUnavailable::EntryOpen { .. })
            ));
        },
    )
    .expect("catalog construction should remain payload-free");
}

#[test]
fn consumer_failure_propagates_with_its_concrete_error_identity() {
    let path = temp_epub_path("resource-archive", "consumer-failure");
    write_zip_archive(&path, &[("OPS/image.png", b"payload")]);

    let error = EpubResourceArchive::open(
        &path,
        &[EpubResourceDeclaration::new(
            "image",
            Path::new("OPS/image.png"),
            "image/png",
        )],
        |catalog, mut payloads| {
            payloads
                .acquire(&catalog[0], |_| -> Result<()> {
                    Err(ConsumerFailure.into())
                })
                .expect_err("consumer failure should remain fatal")
        },
    )
    .expect("resource archive should open");

    assert!(error.downcast_ref::<ConsumerFailure>().is_some());
}

#[test]
fn catalog_acquisition_is_lazy_repeatable_and_keyed_to_its_session() {
    let path = temp_epub_path("resource-archive", "lazy-repeatable");
    write_zip_archive(&path, &[("OPS/image.png", b"payload")]);
    let consumer_calls = Cell::new(0);

    EpubResourceArchive::open(
        &path,
        &[EpubResourceDeclaration::new(
            "image",
            Path::new("OPS/image.png"),
            "image/png",
        )],
        |catalog, mut payloads| {
            let resource = &catalog[0];
            assert_eq!(consumer_calls.get(), 0);

            for _ in 0..2 {
                let acquisition = payloads
                    .acquire(resource, |payload| {
                        consumer_calls.set(consumer_calls.get() + 1);
                        let mut data = Vec::new();
                        payload.read_to_end(&mut data)?;
                        Ok(data)
                    })
                    .expect("consumer operation should succeed");
                let ResourceAcquisition::Acquired(data) = acquisition else {
                    panic!("resolved resource should be acquired");
                };
                assert_eq!(data, b"payload");
            }
        },
    )
    .expect("resource archive session should open");

    assert_eq!(consumer_calls.get(), 2);
}

#[test]
fn reference_escaping_the_archive_root_is_unavailable_with_the_crate_spelling() {
    let path = temp_epub_path("resource-archive", "outside-archive");
    // An entry the escaping reference would reach if it were clamped to the root.
    write_zip_archive(&path, &[("outside.png", b"clamped")]);
    EpubResourceArchive::open(
        &path,
        &[EpubResourceDeclaration::new(
            "escaping",
            Path::new("OEBPS/../../outside.png"),
            "image/png",
        )],
        |catalog, mut payloads| {
            let acquisition = payloads
                .acquire(&catalog[0], |_| -> Result<()> {
                    panic!("an escaping reference must not invoke the consumer")
                })
                .expect("an escaping reference should remain non-fatal");

            let ResourceAcquisition::Unavailable(unavailable) = acquisition else {
                panic!("an escaping reference should be unavailable");
            };
            assert_eq!(
                unavailable,
                ResourceUnavailable::OutsideArchive {
                    manifest_path: "OEBPS/../../outside.png".to_string(),
                }
            );
            assert_eq!(
                unavailable.to_string(),
                "EPUB resource outside the archive: OEBPS/../../outside.png"
            );
        },
    )
    .expect("resource archive should open despite an escaping reference");
}

#[test]
fn parent_relative_reference_shares_identity_with_its_resolved_spelling() {
    let path = temp_epub_path("resource-archive", "dot-segment-identity");
    write_zip_archive(&path, &[("Images/a.png", b"shared")]);
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new("resolved", Path::new("Images/a.png"), "image/png"),
            EpubResourceDeclaration::new("parent", Path::new("OEBPS/../Images/a.png"), "image/png"),
        ],
        |catalog, _payloads| {
            assert_eq!(catalog[0].identity(), catalog[1].identity());
        },
    )
    .expect("resource archive should open");
}

#[test]
fn path_absolute_current_directory_and_parent_relative_references_resolve_and_acquire() {
    let path = temp_epub_path("resource-archive", "relative-reference-acquisition");
    write_zip_archive(
        &path,
        &[
            ("Images/a.png", b"root"),
            ("OEBPS/images/a.png", b"current"),
        ],
    );
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new("path-absolute", Path::new("/Images/a.png"), "image/png"),
            EpubResourceDeclaration::new(
                "current-directory",
                Path::new("OEBPS/./images/a.png"),
                "image/png",
            ),
            EpubResourceDeclaration::new(
                "parent-relative",
                Path::new("OEBPS/../Images/a.png"),
                "image/png",
            ),
        ],
        |catalog, mut payloads| {
            let acquired: Vec<_> = catalog
                .iter()
                .map(|resource| {
                    let acquisition = payloads
                        .acquire(resource, |payload| {
                            let mut data = Vec::new();
                            payload.read_to_end(&mut data)?;
                            Ok(data)
                        })
                        .expect("reader operation should succeed");
                    let ResourceAcquisition::Acquired(data) = acquisition else {
                        panic!("{} should resolve", resource.id());
                    };
                    (resource.id(), resource.manifest_path(), data)
                })
                .collect();

            assert_eq!(
                acquired,
                [
                    ("parent-relative", "Images/a.png", b"root".to_vec()),
                    ("path-absolute", "Images/a.png", b"root".to_vec()),
                    (
                        "current-directory",
                        "OEBPS/images/a.png",
                        b"current".to_vec()
                    ),
                ]
            );
        },
    )
    .expect("resource archive should open");
}

#[test]
fn resolved_path_order_overrides_raw_percent_encoded_and_parent_relative_spellings() {
    let path = temp_epub_path("resource-archive", "resolved-sort-inversions");
    write_zip_archive(
        &path,
        &[
            ("OEBPS/images/a.png", b"a"),
            ("OEBPS/images/z.png", b"z"),
            ("Z/b.png", b"b"),
        ],
    );
    // Raw, `OEBPS/../Z/b.png` (`.` < `i`) and `OEBPS/images/%7A.png` (`%` < `a`) both
    // sort before `OEBPS/images/a.png`; resolved, `OEBPS/images/z.png` and `Z/b.png`
    // both sort after it.
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new(
                "parent-relative-z",
                Path::new("OEBPS/../Z/b.png"),
                "image/png",
            ),
            EpubResourceDeclaration::new(
                "percent-encoded-z",
                Path::new("OEBPS/images/%7A.png"),
                "image/png",
            ),
            EpubResourceDeclaration::new("plain-a", Path::new("OEBPS/images/a.png"), "image/png"),
        ],
        |catalog, _payloads| {
            let ordered: Vec<_> = catalog
                .iter()
                .map(|resource| (resource.id(), resource.manifest_path()))
                .collect();

            assert_eq!(
                ordered,
                [
                    ("plain-a", "OEBPS/images/a.png"),
                    ("percent-encoded-z", "OEBPS/images/%7A.png"),
                    ("parent-relative-z", "Z/b.png"),
                ]
            );
        },
    )
    .expect("resource archive should open");
}

#[test]
fn missing_and_malformed_percent_resources_format_their_diagnostic_display_text() {
    let path = temp_epub_path("resource-archive", "unavailable-display-text");
    write_zip_archive(&path, &[("OEBPS/images/other.png", b"other")]);
    EpubResourceArchive::open(
        &path,
        &[
            EpubResourceDeclaration::new(
                "malformed",
                Path::new("OEBPS/./images/image%ZZ.png"),
                "image/png",
            ),
            EpubResourceDeclaration::new(
                "missing",
                Path::new("OEBPS/images/missing.png"),
                "image/png",
            ),
        ],
        |catalog, mut payloads| {
            let malformed_acquisition = payloads
                .acquire(&catalog[0], |_| -> Result<()> {
                    panic!("a malformed percent escape must not invoke the consumer")
                })
                .expect("malformed percent escape should remain non-fatal");
            let ResourceAcquisition::Unavailable(malformed) = malformed_acquisition else {
                panic!("malformed percent escape should be unavailable");
            };
            assert_eq!(
                malformed,
                ResourceUnavailable::InvalidPercentEncoding {
                    manifest_path: "OEBPS/images/image%ZZ.png".to_string(),
                    detail: "percent escape at byte 18 must contain two hexadecimal digits"
                        .to_string(),
                }
            );
            assert_eq!(
                malformed.to_string(),
                "Invalid UTF-8 percent encoding in EPUB resource OEBPS/images/image%ZZ.png: \
                 percent escape at byte 18 must contain two hexadecimal digits"
            );

            let missing_acquisition = payloads
                .acquire(&catalog[1], |_| -> Result<()> {
                    panic!("a missing resource must not invoke the consumer")
                })
                .expect("missing resource should remain non-fatal");
            let ResourceAcquisition::Unavailable(missing) = missing_acquisition else {
                panic!("missing resource should be unavailable");
            };
            assert_eq!(
                missing,
                ResourceUnavailable::NotFound {
                    manifest_path: "OEBPS/images/missing.png".to_string(),
                }
            );
            assert_eq!(
                missing.to_string(),
                "EPUB resource not found: OEBPS/images/missing.png"
            );
        },
    )
    .expect("resource archive should open despite unresolved resources");
}

#[test]
fn opening_a_missing_file_or_non_zip_archive_fails() {
    let missing_path = temp_epub_path("resource-archive", "missing-archive");
    let open_error = EpubResourceArchive::open(&missing_path, &[], |_, _| ())
        .expect_err("opening a non-existent archive should fail");
    assert!(
        open_error.to_string().contains("Failed to open input file"),
        "unexpected open error: {open_error}"
    );

    let invalid_path = temp_epub_path("resource-archive", "non-zip-archive");
    fs::write(&invalid_path, b"not a ZIP archive")
        .expect("non-ZIP test fixture should be writable");
    let parse_error = EpubResourceArchive::open(&invalid_path, &[], |_, _| ())
        .expect_err("opening a non-ZIP archive should fail");
    assert!(
        parse_error
            .to_string()
            .contains("Failed to read zip archive"),
        "unexpected parse error: {parse_error}"
    );
}
