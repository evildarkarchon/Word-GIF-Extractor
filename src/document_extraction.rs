//! Per-document extraction policy, dispatch, and outcomes.

mod epub;
mod office;

use std::fmt;

use crate::document_selection::SelectedDocument;
pub(crate) use crate::image_write_pipeline::DocumentExtractionFacts;
use crate::image_write_pipeline::{ImageWritePipeline, ImageWritePolicy};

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
            Ok(facts) => DocumentExtractionOutcome::Completed(facts),
            Err(failure) => DocumentExtractionOutcome::Failed {
                facts: failure.partial,
                error: DocumentExtractionError::from_source(failure.error),
            },
        }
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
