//! Extraction run workflow for document selection, sequencing, and observation.
//!
//! The run sequences documents and reports them, and keeps no counters of its
//! own. Each document's Emitted image tally is folded into an
//! [`ExtractionRunOutcomeAccumulator`], which builds the terminal outcome by
//! construction, so nothing checks the outcome after the fold (ADR-0017, as
//! amended by ADR-0036).

use std::path::{Path, PathBuf};

use crate::document_extraction::{DocumentExtraction, DocumentExtractionOutcome, EpubCoverPolicy};
use crate::document_search_surface::{DocumentSearchSurface, FilesystemSearchSurface};
use crate::document_selection::{
    self, DocumentSelection, DocumentSelectionOptions, EpubFilter, SelectedDocument,
};
use crate::epub_declarations::{EpubDeclarationSource, EpubFileDeclarations};
use crate::extraction_run_observation::{
    ApplicableOutcomeFacts, ExtractionRunObservation, ExtractionRunObserver, ExtractionRunOutcome,
    ExtractionRunOutcomeAccumulator,
};
use crate::image_write_pipeline::ImageWritePolicy;

// The run reads its outcome only as a whole value; these two parts of it are
// named by the in-crate tests, which reach them through `use super::*`.
#[cfg(test)]
use crate::extraction_run_observation::{ConversionFacts, ExtractionOutputKind};

/// Ready-to-execute handoff produced by Extraction run intake, held as plain data.
///
/// The request carries the policies that govern the run — any EPUB cover policy
/// and the Image write policy — as values, and retains no facts derived from
/// either. An Extraction run consumes it by value, derives cover intent and
/// [`ApplicableOutcomeFacts`] directly from those unpacked policies, and builds
/// Document extraction from them (ADR-0036).
///
/// [`PartialEq`] is derived only under `cfg(test)`. It lets intake's tests compare
/// what intake decided against an expected request; production never compares
/// requests, so equality is not part of what the request offers its callers.
#[derive(Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct ExtractionRunRequest {
    selection_inputs: RunSelectionInputs,
    epub_cover_policy: Option<EpubCoverPolicy>,
    image_write_policy: ImageWritePolicy,
}

impl ExtractionRunRequest {
    /// Builds one valid request from normalized inputs and workflow policies.
    pub(crate) fn new(
        inputs: Vec<PathBuf>,
        recursive: bool,
        output: Option<PathBuf>,
        epub_filter: EpubFilter,
        keep_duplicate_epubs: bool,
        epub_cover_policy: Option<EpubCoverPolicy>,
        image_write_policy: ImageWritePolicy,
    ) -> Self {
        Self {
            selection_inputs: RunSelectionInputs {
                inputs,
                recursive,
                output,
                epub_filter,
                keep_duplicate_epubs,
            },
            epub_cover_policy,
            image_write_policy,
        }
    }
}

/// What the run hands Document selection, apart from cover intent.
///
/// Cover intent is absent on purpose: [`run`] derives it directly from the
/// request's EPUB cover policy at the moment the run begins, so it can never
/// disagree with the Document extraction built from that same policy.
///
/// [`PartialEq`] is test-only for the reason given on [`ExtractionRunRequest`].
#[derive(Debug)]
#[cfg_attr(test, derive(PartialEq))]
struct RunSelectionInputs {
    inputs: Vec<PathBuf>,
    recursive: bool,
    output: Option<PathBuf>,
    epub_filter: EpubFilter,
    keep_duplicate_epubs: bool,
}

/// Executes one Extraction run and returns its semantic outcome directly.
///
/// The owned request is consumed exactly once. Selection diagnostics and
/// document-local failures are emitted through the observer and do not make the
/// run fallible or stop later documents. The final observation carries the same
/// outcome returned by this operation, and nothing is observed afterward.
///
/// This entry is the production composition: it unpacks the request, builds
/// Document extraction from the request's policies, and runs it against the real
/// filesystem and real EPUB files. The sequencing itself lives in [`run_with`].
pub(crate) fn run(
    request: ExtractionRunRequest,
    observer: &mut impl ExtractionRunObserver,
) -> ExtractionRunOutcome {
    let ExtractionRunRequest {
        selection_inputs,
        epub_cover_policy,
        image_write_policy,
    } = request;
    // Both facts are derived directly from the unpacked policies here, before
    // `image_write_policy` moves into Document extraction and before the inner
    // function receives anything that can extract, so they are fixed at the
    // moment the run begins rather than cached in the request (ADR-0018, as
    // amended by ADR-0036).
    let cover_only = epub_cover_policy.is_some();
    let applicable_outcome_facts = ApplicableOutcomeFacts::new(
        image_write_policy.is_conversion_configured(),
        image_write_policy.gif_destination().map(Path::to_path_buf),
    );
    // The request carries policies rather than the modules built from them, so
    // that what intake decided stays inspectable; the collaborators exist only
    // from here on.
    let document_extraction = DocumentExtraction::new(epub_cover_policy, image_write_policy);
    run_with(
        selection_inputs,
        cover_only,
        applicable_outcome_facts,
        &FilesystemSearchSurface,
        &EpubFileDeclarations,
        &mut |document| document_extraction.extract(document),
        observer,
    )
}

/// Sequences one Extraction run against whichever collaborators it is given.
///
/// `cover_only` and `applicable_outcome_facts` arrive as values that [`run`]
/// derived directly from the request's unpacked policies before calling this
/// function. They stay separate parameters because cover intent is
/// classification input, not an Applicable outcome fact group (ADR-0018, as
/// amended by ADR-0036).
///
/// `surface` and `declarations` are passed to Document selection unchanged, as
/// two separate seams rather than a `Dependencies`-shaped bundle (ADR-0018);
/// selection itself stays real. Every selected document is passed to `extract`
/// exactly once. `extract`
/// is `FnMut` because Document extraction outcomes are not `Clone`: a scripted
/// adapter hands each one out by value, and `Fn` would force interior
/// mutability on it for no production benefit.
///
/// The contract on observations and the returned outcome is the one documented
/// on [`run`], which is this function's only production caller.
///
/// Document selection reports into the same observer rather than through a
/// second seam, so the run never transports selection facts it does not read.
fn run_with(
    selection_inputs: RunSelectionInputs,
    cover_only: bool,
    applicable_outcome_facts: ApplicableOutcomeFacts,
    surface: &dyn DocumentSearchSurface,
    declarations: &dyn EpubDeclarationSource,
    extract: &mut impl FnMut(SelectedDocument) -> DocumentExtractionOutcome,
    observer: &mut impl ExtractionRunObserver,
) -> ExtractionRunOutcome {
    let RunSelectionInputs {
        inputs,
        recursive,
        output,
        epub_filter,
        keep_duplicate_epubs,
    } = selection_inputs;
    let DocumentSelection {
        documents: selected_documents,
        rejected_inputs,
    } = document_selection::select_documents(
        DocumentSelectionOptions {
            inputs: &inputs,
            recursive,
            output: output.as_deref(),
            epub_filter: &epub_filter,
            epub_only: cover_only,
            keep_duplicate_epubs,
        },
        surface,
        declarations,
        &mut *observer,
    );

    if selected_documents.is_empty() {
        let outcome = ExtractionRunOutcome::NoDocuments { rejected_inputs };
        observer.on_observation(ExtractionRunObservation::Terminal(outcome.clone()));
        return outcome;
    }

    observer.on_observation(ExtractionRunObservation::ExtractionStarted {
        total: selected_documents.len(),
        cover_only,
    });
    let mut outcome_accumulator =
        ExtractionRunOutcomeAccumulator::new(applicable_outcome_facts, rejected_inputs);

    for selected_document in selected_documents {
        // The run retains only observer-facing facts before transferring the
        // selection-owned handoff into Document extraction exactly once.
        let path = selected_document.get_path().to_path_buf();
        let display_name = selected_document.get_display_name().to_string();
        observer.on_observation(ExtractionRunObservation::DocumentStarted {
            path: path.clone(),
            display_name,
        });

        let (facts, error) = match extract(selected_document) {
            DocumentExtractionOutcome::Completed(facts) => (facts, None),
            DocumentExtractionOutcome::Failed { facts, error } => (facts, Some(error)),
        };
        // Warnings are forwarded as structured Document extraction facts in their
        // retained order, before any document error; terminal wording belongs to
        // Extraction run presentation (ADR-0035).
        for warning in facts.get_warnings() {
            observer.on_observation(ExtractionRunObservation::DocumentWarning {
                path: path.clone(),
                warning: warning.clone(),
            });
        }
        outcome_accumulator.fold(facts.get_tally());
        if let Some(error) = error {
            outcome_accumulator.record_failed_document();
            observer.on_observation(ExtractionRunObservation::DocumentError {
                path: path.clone(),
                message: error.to_string(),
            });
        }

        observer.on_observation(ExtractionRunObservation::DocumentFinished { path: path.clone() });
    }

    let outcome = outcome_accumulator.finish(cover_only);
    observer.on_observation(ExtractionRunObservation::Terminal(outcome.clone()));
    outcome
}

#[cfg(test)]
mod tests;
