//! EPUB Document extraction: declaration acquisition, EPUB cover extraction,
//! and normal-image traversal beside the EPUB resource archive.
//!
//! [`extract`] is the sole entry point into EPUB Document extraction
//! (ADR-0040). It acquires or reuses retained EPUB declarations, opens one
//! scoped [`EpubResourceArchive`] session, and runs either normal-image
//! traversal ([`visit_all_images`]) or concrete EPUB cover extraction
//! ([`extract_required_cover`]) directly against the real session and the
//! real Image write pipeline (ADR-0021). A usable cover means a written
//! cover (ADR-0023), and cover fallback reuses [`visit_all_images`] against
//! the fresh visitor lent by the pipeline's required-cover scope while
//! excluding every already-attempted Archive resource identity.

mod resource_archive;

use anyhow::Result;
use std::collections::HashSet;
use std::path::Path;

use super::EpubCoverPolicy;
use crate::document_selection::SelectedEpub;
use crate::epub_declarations::{EpubDeclarations, EpubFileDeclarations};
use crate::image_write_pipeline::{
    ArchiveImageSource, ArchiveImageVisitor, ImageWriteOutcome, ImageWritePipeline,
};
use crate::output_placement::OutputPlacement;

use self::resource_archive::{
    ArchiveResourceIdentity, EpubPayloadReader, EpubResource, EpubResourceArchive,
    ResourceAcquisition,
};

/// Common JPEG file extensions for filename-based cover lookup.
const JPEG_EXTENSIONS: &[&str] = &["jpg", "jpeg", "jpe", "jfif"];

/// Consumes one authoritative Selected EPUB and applies any EPUB cover policy.
///
/// No cover policy means normal images, which is why this is the only document
/// kind that receives the value at all.
///
/// Retained declarations remain authoritative; when selection retained none, extraction
/// retries declaration acquisition without revising the selected output placement or base
/// name. Resource payloads are read through an independently opened archive with scoped
/// readers, and any partial Image write facts are preserved by the returned outcome.
///
/// # Errors
///
/// Returns an error when EPUB declarations cannot be acquired, the resource archive cannot
/// be opened, or collision-safe output emission cannot create or complete a file.
pub(super) fn extract(
    document: SelectedEpub,
    cover_policy: Option<EpubCoverPolicy>,
    pipeline: &ImageWritePipeline,
) -> ImageWriteOutcome {
    let (input_path, placement, retained_declarations) = document.into_extraction_parts();
    // This reacquisition stays on the real file reader rather than a substitutable
    // declaration source: extraction opens the archive for its payloads regardless,
    // so a substitute would isolate nothing.
    let declarations = EpubDeclarations::retained_or_acquire(
        retained_declarations,
        &input_path,
        &EpubFileDeclarations,
    )
    .map_err(anyhow::Error::new)?;
    // Payloads are read through an independent direct ZIP handle, even when
    // declaration facts were retained earlier by Document selection: `EpubDoc`
    // buffers each resource whole, while this handle lets Archive image discovery
    // inspect bounded evidence and fully load only accepted resources.
    EpubResourceArchive::open(
        &input_path,
        declarations.resources(),
        |catalog, mut payloads| match cover_policy {
            None => pipeline.write_from(&placement, |visitor| {
                visit_all_images(catalog, &mut payloads, &HashSet::new(), visitor)
            }),
            Some(cover_policy) => extract_required_cover(
                catalog,
                &mut payloads,
                pipeline,
                &placement,
                declarations.cover_id(),
                cover_policy,
            ),
        },
    )?
}

/// Extracts one required EPUB cover and optionally falls back to normal images.
///
/// The declared metadata cover precedes the first deterministic JPEG-family
/// filename candidate. Archive resource identities are recorded before attempts,
/// suppress aliases, and exclude every attempted payload from normal fallback.
/// The search stops as soon as the cover scope reports a written cover; a candidate
/// that writes nothing hands over to the next. When the candidates run out without a
/// written cover, fallback runs only when `cover_policy` asks for normal images.
///
/// # Errors
///
/// Returns an error when cover or fallback emission fails. Facts from earlier cover
/// attempts and successful normal-image writes remain attached to the failure.
fn extract_required_cover<'session>(
    catalog: &[EpubResource<'session>],
    payloads: &mut EpubPayloadReader<'session>,
    pipeline: &ImageWritePipeline,
    placement: &OutputPlacement,
    declared_cover_id: Option<&str>,
    cover_policy: EpubCoverPolicy,
) -> ImageWriteOutcome {
    let metadata_cover = declared_cover(catalog, declared_cover_id);
    let filename_cover = find_cover_by_filename(catalog);
    let mut attempted_identities = HashSet::new();

    pipeline.write_required_cover(placement, |cover_scope| {
        for candidate in [metadata_cover, filename_cover].into_iter().flatten() {
            if !attempted_identities.insert(candidate.identity()) {
                continue;
            }

            // An emission failure inside the attempt comes back through `acquire`
            // unchanged and ends the sequence; the attempt has already folded the
            // facts it recorded before failing into the cover scope.
            let acquisition = payloads.acquire(candidate, |payload| {
                cover_scope.attempt(candidate.manifest_path(), candidate.mime(), payload)
            })?;
            if let ResourceAcquisition::Unavailable(error) = acquisition {
                cover_scope.unreadable(candidate.manifest_path(), error);
            }
            // A usable cover means a written cover (ADR-0023): a filtered, an
            // unreadable and a missing candidate all write nothing, so each hands over
            // to the next candidate the same way, and only a written cover stops here.
            if cover_scope.has_written_cover() {
                return Ok(());
            }
        }

        match cover_policy {
            EpubCoverPolicy::CoverOnly => Ok(()),
            EpubCoverPolicy::CoverThenNormalImages => cover_scope.fallback(|visitor| {
                visit_all_images(catalog, payloads, &attempted_identities, visitor)
            }),
        }
    })
}

/// Finds the catalog entry whose manifest identifier is the EPUB's declared cover.
fn declared_cover<'catalog, 'session>(
    catalog: &'catalog [EpubResource<'session>],
    declared_cover_id: Option<&str>,
) -> Option<&'catalog EpubResource<'session>> {
    declared_cover_id.and_then(|id| catalog.iter().find(|resource| resource.id() == id))
}

/// Searches for a cover image by filename when the declared cover identity fails.
///
/// Looks for files named "cover" (case-insensitive) with common JPEG extensions.
/// Returns the first matching deterministic manifest candidate.
fn find_cover_by_filename<'catalog, 'session>(
    catalog: &'catalog [EpubResource<'session>],
) -> Option<&'catalog EpubResource<'session>> {
    catalog.iter().find(|resource| {
        let path = Path::new(resource.manifest_path());
        let file_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase());
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase());

        file_stem.as_deref() == Some("cover")
            && extension
                .as_deref()
                .is_some_and(|ext| JPEG_EXTENSIONS.contains(&ext))
    })
}

/// Visits every non-excluded catalog resource in deterministic resolved-path
/// order against one normal-image visitor.
///
/// Both normal-image extraction in [`extract`] and cover fallback in
/// [`extract_required_cover`] run this traversal, keeping one definition of
/// normal-image visiting. Weak labels are intentional inputs: byte-first
/// Archive image discovery can recover images from resources whose extension
/// and MIME type do not identify them. Cover fallback passes attempted Archive
/// resource identities so aliases are not revisited.
///
/// # Errors
///
/// Returns an error only when output emission fails; per-resource lookup and
/// read failures are recorded on the visitor and traversal continues.
fn visit_all_images<'session>(
    catalog: &[EpubResource<'session>],
    payloads: &mut EpubPayloadReader<'session>,
    excluded_identities: &HashSet<ArchiveResourceIdentity<'session>>,
    visitor: &mut ArchiveImageVisitor<'_, '_>,
) -> Result<()> {
    for resource in catalog {
        if excluded_identities.contains(&resource.identity()) {
            continue;
        }
        visit_resource(payloads, resource, visitor)?;
    }
    Ok(())
}

/// Builds the normal-image source facts used by shared archive traversal.
fn normal_source(resource: &EpubResource<'_>) -> ArchiveImageSource {
    ArchiveImageSource::named(resource.manifest_path()).with_mime(resource.mime())
}

/// Visits one normal-image catalog resource while keeping its payload borrow scoped.
///
/// # Errors
///
/// Returns an error when the pipeline cannot emit an accepted image. Resource
/// lookup, open, and read failures are recorded on the visitor and return `Ok(())`.
fn visit_resource<'session>(
    payloads: &mut EpubPayloadReader<'session>,
    resource: &EpubResource<'session>,
    visitor: &mut ArchiveImageVisitor<'_, '_>,
) -> Result<()> {
    let source = normal_source(resource);
    let acquisition =
        payloads.acquire(resource, |payload| visitor.visit(source.clone(), payload))?;
    if let ResourceAcquisition::Unavailable(error) = acquisition {
        visitor.unreadable(source, error);
    }

    Ok(())
}

#[cfg(test)]
mod tests;
