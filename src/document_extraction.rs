//! Per-document extraction policy, dispatch, and outcomes.

mod epub;
mod office;

use std::fmt;

use crate::document_extraction_warning::DocumentExtractionWarning;
use crate::document_selection::SelectedDocument;
use crate::emitted_image_tally::EmittedImageTally;
use crate::image_write_pipeline::{ImageWritePipeline, ImageWritePolicy, ImageWriteResult};

/// The per-run choice to extract a required EPUB cover, and its fallback.
///
/// There is no variant for "extract normal images": that is the absence of a
/// cover policy, so a run seeking no covers carries no value here at all. A
/// three-way enum with a normal-images variant would let cover intent reach a
/// document kind that has no covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EpubCoverPolicy {
    /// Extract one required cover and emit nothing when there is none.
    CoverOnly,
    /// Extract one required cover, falling back to normal images when there is none.
    CoverThenNormalImages,
}

/// Immutable Document extraction module configured for one Extraction run.
pub(crate) struct DocumentExtraction {
    cover_policy: Option<EpubCoverPolicy>,
    image_write_pipeline: ImageWritePipeline,
}

impl DocumentExtraction {
    /// Binds Document extraction and Image write policy for every selected document.
    pub(crate) fn new(
        cover_policy: Option<EpubCoverPolicy>,
        image_write_policy: ImageWritePolicy,
    ) -> Self {
        Self {
            cover_policy,
            image_write_pipeline: ImageWritePipeline::new(image_write_policy),
        }
    }

    /// Consumes one selected document and dispatches its authoritative variant.
    ///
    /// Document-local errors are returned as failed outcomes so the Extraction
    /// run can continue processing later documents.
    pub(crate) fn extract(&self, document: SelectedDocument) -> DocumentExtractionOutcome {
        let result = match document {
            SelectedDocument::Office(document) => {
                let (path, package, placement) = document.into_extraction_parts();
                office::process_file(&path, package, &placement, &self.image_write_pipeline)
            }
            SelectedDocument::Epub(document) => {
                epub::extract(document, self.cover_policy, &self.image_write_pipeline)
            }
        };

        match result {
            Ok(result) => DocumentExtractionOutcome::Completed(
                DocumentExtractionFacts::from_image_write_result(result),
            ),
            Err(failure) => DocumentExtractionOutcome::Failed {
                facts: DocumentExtractionFacts::from_image_write_result(failure.partial),
                error: DocumentExtractionError::from_source(failure.error),
            },
        }
    }
}

/// Opaque facts retained by one completed or failed Document extraction.
///
/// The facts are the document's Emitted image tally and its ordered Document
/// extraction warnings, and nothing derived from them: what the document's output
/// was for is read off the tally's normal-image and cover totals by whoever needs
/// it (ADR-0017), and both the tally and the structured warnings live in leaf
/// modules shared across the seam without translation (ADR-0035).
#[derive(Debug)]
pub(crate) struct DocumentExtractionFacts {
    tally: EmittedImageTally,
    warnings: Vec<DocumentExtractionWarning>,
}

impl DocumentExtractionFacts {
    /// Hands over the pipeline's tally and structured warnings directly.
    fn from_image_write_result(result: ImageWriteResult) -> Self {
        Self {
            tally: result.tally,
            warnings: result.warnings,
        }
    }

    /// Builds facts from a tally and Document extraction warnings, for tests that script an outcome.
    ///
    /// Nothing is bypassed by assembling the value directly: a tally can only grow
    /// by recording images, so it carries no invariant left to check, and
    /// [`DocumentExtractionWarning`] is a structured fact whose terminal wording is
    /// owned by Extraction run presentation (ADR-0017, as amended by ADR-0035).
    #[cfg(test)]
    pub(crate) fn fabricated(
        tally: EmittedImageTally,
        warnings: Vec<DocumentExtractionWarning>,
    ) -> Self {
        Self { tally, warnings }
    }

    /// Returns every image this document emitted before the outcome ended, by purpose and role.
    pub(crate) fn get_tally(&self) -> EmittedImageTally {
        self.tally
    }

    /// Returns ordered non-fatal warnings produced before the outcome ended.
    pub(crate) fn get_warnings(&self) -> &[DocumentExtractionWarning] {
        &self.warnings
    }
}

/// Opaque document-local failure exposed by Document extraction.
#[derive(Debug)]
pub(crate) struct DocumentExtractionError {
    source: anyhow::Error,
}

impl DocumentExtractionError {
    /// Preserves the contextual source chain while sealing its concrete type.
    fn from_source(source: anyhow::Error) -> Self {
        Self { source }
    }

    /// Builds an error from a fabricated underlying cause, for tests that script a failure.
    ///
    /// Delegates to the production conversion so a scripted failure seals its
    /// source exactly as an extracted one does.
    #[cfg(test)]
    pub(crate) fn fabricated(source: anyhow::Error) -> Self {
        Self::from_source(source)
    }
}

impl fmt::Display for DocumentExtractionError {
    /// Formats the preserved document-local error context.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.source.fmt(formatter)
    }
}

impl std::error::Error for DocumentExtractionError {
    /// Returns the preserved underlying error chain.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.source.as_ref())
    }
}

/// Terminal result of extracting one selected document.
pub(crate) enum DocumentExtractionOutcome {
    /// Extraction completed with its retained document-level facts.
    Completed(DocumentExtractionFacts),
    /// Extraction failed after retaining document-level facts already produced.
    Failed {
        /// Document extraction facts produced before the failure.
        facts: DocumentExtractionFacts,
        /// Opaque contextual document-local error.
        error: DocumentExtractionError,
    },
}

#[cfg(test)]
mod tests;
