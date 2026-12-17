//! Word Image Extractor - extraction of images from Office documents and EPUB files.
//!
//! This library treats Office documents (Office Open XML and OpenDocument files) and
//! EPUB files as ZIP archives and extracts image files
//! matching specified formats. It owns the whole module tree, including the terminal
//! presentation of a run; `src/main.rs` links against it and adds nothing but
//! argument parsing.
//!
//! # Interface
//!
//! Every module below is crate-private, and the only items reachable from outside are
//! the four exported here:
//!
//! - [`Args`], the parsed command-line options,
//! - [`run_cli`], which performs one run and renders it,
//! - [`TerminalOutput`], the destination it renders into,
//! - [`Capture`], the readback for a destination that captured instead of printing.
//!
//! Everything else — the Extraction run observation stream, its observer and the
//! outcome and fact types it carries, the Extraction run request, and the
//! conversion target and policy error — is crate-private. One observation
//! vocabulary covers the whole run, Document selection included, so there is no
//! second selection vocabulary to duplicate into presentation-neutral equivalents
//! at the boundary.
//!
//! [`Args`] is re-exported from Extraction run intake rather than defined here. Intake
//! owns the type it takes as input, so no production module imports the crate root and
//! the sixteen flags are declared once. Its fields are private to Extraction run
//! intake: outside that module it can only be parsed and handed to [`run_cli`].
//!
//! Nothing here should be widened to let a test reach in — in-crate tests stay in-crate
//! for exactly that reason, and a test whose subject lives in the library belongs in the
//! library with it. A test that needs to see what a run said takes
//! [`TerminalOutput::captured`] instead, or [`TerminalOutput::captured_without_terminal`]
//! to see what a run says when standard error is not a terminal and the progress
//! display is hidden.

mod conversion;
mod document_extraction;
mod document_extraction_warning;
mod document_search_surface;
mod document_selection;
mod emitted_image_tally;
mod epub_declarations;
mod extraction_run;
mod extraction_run_intake;
mod extraction_run_observation;
mod extraction_run_presentation;
mod image_format;
mod image_size_limit;
mod image_write_pipeline;
mod office_package;
mod output_placement;
#[cfg(test)]
mod test_support;

use std::process::ExitCode;

use anyhow::Result;

use crate::extraction_run_intake::PreparedExtractionRun;
use crate::extraction_run_presentation::ExtractionRunPresentation;

pub use crate::extraction_run_intake::Args;
pub use crate::extraction_run_presentation::{Capture, TerminalOutput};

/// Runs one extraction end to end and renders it to the supplied destination.
///
/// This is the whole of what the binary does after `clap` has parsed its
/// arguments. Intake failures are returned rather than rendered here: the process
/// exit path already prints a returned error, and returning one keeps the failure
/// wording out of the destination a caller is capturing.
///
/// A run that got past intake returns its exit status: [`ExitCode::FAILURE`]
/// exactly when at least one selected document failed to extract or one requested
/// input was rejected as missing or unsupported -- the same runs that printed an
/// error line -- and [`ExitCode::SUCCESS`] otherwise, including when no documents
/// or no images were found: finding nothing is an answer rather than a failure.
/// ADR-0028 records the rule.
pub fn run_cli(args: Args, output: TerminalOutput) -> Result<ExitCode> {
    let PreparedExtractionRun {
        request,
        defaulted_input,
    } = extraction_run_intake::prepare(args, std::env::current_dir)?;

    let mut presentation = ExtractionRunPresentation::new(output);
    if let Some(path) = defaulted_input {
        presentation.render_defaulted_input(&path);
    }
    let outcome = extraction_run::run(request, &mut presentation);

    Ok(if outcome.reported_an_error() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
