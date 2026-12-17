# Handoff Note: Unguarded CLI Flag Mentions Outside Extraction Run Intake

Deferred from Candidate 1 (consolidating CLI intake, flag validation wording, and `run_cli`) to keep that refactor tightly scoped.

## Findings

Two run-time message templates outside `src/extraction_run_intake.rs` hardcode CLI flag names with no compile-time link or `clap` guard test tying them back to `Args`:

1. **`--keep-duplicates` in Extraction run presentation**
   - Location: `src/extraction_run_presentation.rs:769` (rendering `ExtractionRunObservation::SkippedDuplicateEpub`).
   - Risk: Renaming the `keep_duplicates` flag in `Args` leaves this terminal hint stale without failing any test.

2. **`--max-image-size` in Document extraction**
   - Location: `src/document_extraction.rs:210` (`DocumentExtractionWarning::from_image_write_warning` for `ImageWriteWarning::ImageSizeLimitExceeded`).
   - Risk: CLI flag wording leaks two modules down into Document extraction (past Extraction run and Extraction run presentation) and is unguarded against `Args` flag renames.

## Suggested Follow-up Directions

- Decide whether run-time hints naming CLI flags belong exclusively in Extraction run presentation (moving `--max-image-size` wording out of Document extraction, or separating structured warning facts from CLI hint wording).
- Extend a lightweight `clap::Command` flag-name check (or centralize CLI flag constants) to cover any run-time diagnostic/warning wording that names a `--flag`, so renames fail `cargo test`.
- Optionally file this as a `needs-triage` GitHub issue on `evildarkarchon/Word-GIF-Extractor` per `docs/agents/issue-tracker.md`.
