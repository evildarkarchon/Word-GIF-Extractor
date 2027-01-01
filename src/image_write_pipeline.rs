//! Image write pipeline for discovering and emitting archive images incrementally.

mod discovery;
mod emission;

use anyhow::{Error, Result};
use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::conversion::{ConversionOutcome, ConversionPolicy};
use crate::document_extraction_warning::DocumentExtractionWarning;
use crate::emitted_image_tally::{EmittedImageTally, TallyRole};
use crate::image_format::ImageFormat;
use crate::image_size_limit::ImageSizeLimit;
use crate::output_placement::OutputPlacement;

pub(crate) use self::discovery::ArchiveImageSource;
use self::discovery::{AcceptedPayload, PendingImage, identify_image};
use self::emission::{ImageFileEmission, StreamStaging};

/// Valid per-run choices interpreted by the Image write pipeline.
///
/// [`PartialEq`] is derived only under `cfg(test)`, so that Extraction run
/// intake's tests can compare the policy intake built; production never compares
/// policies.
#[derive(Debug)]
#[cfg_attr(test, derive(PartialEq))]
pub(crate) struct ImageWritePolicy {
    allowed_formats: HashSet<ImageFormat>,
    conversion: Option<ConversionPolicy>,
    gif_output: Option<PathBuf>,
    image_size_limit: ImageSizeLimit,
}

impl ImageWritePolicy {
    /// Creates the immutable Image write policy for one Extraction run.
    ///
    /// The policy starts with [`ImageSizeLimit::DEFAULT`];
    /// [`Self::with_image_size_limit`] replaces it. The limit is a builder step
    /// rather than a fourth argument because nearly every caller wants the default,
    /// and intake, the one that does not, names the limit where it sets it.
    pub(crate) fn new(
        allowed_formats: HashSet<ImageFormat>,
        conversion: Option<ConversionPolicy>,
        gif_output: Option<PathBuf>,
    ) -> Self {
        Self {
            allowed_formats,
            conversion,
            gif_output,
            image_size_limit: ImageSizeLimit::DEFAULT,
        }
    }

    /// Replaces the Image size limit every archive image source is held to.
    #[must_use]
    pub(crate) fn with_image_size_limit(mut self, limit: ImageSizeLimit) -> Self {
        self.image_size_limit = limit;
        self
    }

    /// Returns whether the policy carries a Conversion policy.
    pub(crate) fn is_conversion_configured(&self) -> bool {
        self.conversion.is_some()
    }

    /// Returns the GIF destination when the policy routes GIFs separately.
    pub(crate) fn gif_destination(&self) -> Option<&Path> {
        self.gif_output.as_deref()
    }
}

/// Opaque facts produced by the Image write pipeline and retained unchanged by
/// a Document extraction outcome (ADR-0017, as amended by ADR-0035 and ADR-0036).
///
/// The facts are the document's Emitted image tally and its ordered Document
/// extraction warnings, and nothing derived from them: the tally records
/// whether each emitted image was a normal image or a cover, so no separate
/// normal-output flag travels beside it.
#[derive(Debug, Default)]
pub(crate) struct DocumentExtractionFacts {
    tally: EmittedImageTally,
    warnings: Vec<DocumentExtractionWarning>,
}

impl DocumentExtractionFacts {
    /// Builds facts from an Emitted image tally and ordered Document extraction warnings.
    ///
    /// There is nothing to validate: a tally can only grow by recording images, so
    /// its totals are consistent however it was built, and
    /// [`DocumentExtractionWarning`] is a structured fact whose terminal wording
    /// belongs to Extraction run presentation (ADR-0017, ADR-0035, ADR-0036).
    pub(crate) fn new(tally: EmittedImageTally, warnings: Vec<DocumentExtractionWarning>) -> Self {
        Self { tally, warnings }
    }

    /// Returns every image emitted before the outcome ended, by purpose and role.
    pub(crate) fn tally(&self) -> EmittedImageTally {
        self.tally
    }

    /// Returns ordered non-fatal warnings produced before the outcome ended.
    pub(crate) fn warnings(&self) -> &[DocumentExtractionWarning] {
        &self.warnings
    }

    /// Appends later facts, adding tallies and preserving warning order.
    ///
    /// Private to the pipeline: the required-cover scope is the only fold of facts
    /// across invocations, so no module outside the pipeline combines them (ADR-0021).
    fn append(&mut self, mut later: Self) {
        self.tally += later.tally;
        self.warnings.append(&mut later.warnings);
    }
}

/// Document-local Image write failure with facts retained before the error.
#[derive(Debug)]
pub(crate) struct ImageWriteFailure {
    pub(crate) partial: DocumentExtractionFacts,
    pub(crate) error: Error,
}

impl ImageWriteFailure {
    /// Creates a failure before any Image write facts have been produced.
    pub(crate) fn empty(error: impl Into<Error>) -> Self {
        Self {
            partial: DocumentExtractionFacts::default(),
            error: error.into(),
        }
    }
}

impl From<Error> for ImageWriteFailure {
    fn from(error: Error) -> Self {
        Self::empty(error)
    }
}

impl fmt::Display for ImageWriteFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(formatter)
    }
}

impl std::error::Error for ImageWriteFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error.source()
    }
}

/// Result of an Image write operation that retains partial facts on failure.
pub(crate) type ImageWriteOutcome<T = DocumentExtractionFacts> =
    std::result::Result<T, ImageWriteFailure>;

/// The role one image takes as the Image write pipeline emits it.
///
/// Exactly one role applies per emitted image, which is what keeps the
/// converted, conversion-skipped and GIF-routed counts from together exceeding
/// the emitted count. `RoutedGif` carries the destination read from the Image
/// write policy at the moment routing was decided, so a routed image and the
/// destination that justifies it cannot be decided apart. The Emitted image
/// tally records the destination-free [`TallyRole`] this maps onto.
#[derive(Debug, Clone, Copy)]
enum EmittedImageRole<'policy> {
    /// A GIF the Image write policy sends to its own destination, unconverted.
    RoutedGif(&'policy Path),
    /// An image the Conversion policy re-encoded to its target.
    Converted,
    /// An image conversion could not take, emitted in its original bytes.
    ConversionSkipped,
    /// An image emitted as extracted, because no Conversion policy was
    /// requested or because conversion preserved an already-matching source.
    /// Neither is counted, and the applicable warning fact carries which.
    Preserved,
}

/// One image ready to emit, its bytes in memory.
struct PreparedImage<'policy> {
    data: Vec<u8>,
    format: ImageFormat,
    role: EmittedImageRole<'policy>,
}

/// One image ready to emit in its original bytes, which are still in its reader.
///
/// Only an image whose bytes preparation keeps unchanged becomes one, so nothing
/// needs the payload whole and Image file emission can copy it straight to its
/// file (ADR-0030). It borrows the reader, so it cannot be held across sources.
struct StreamedImage<'policy, 'reader> {
    payload: AcceptedPayload<'reader>,
    format: ImageFormat,
    role: EmittedImageRole<'policy>,
}

/// How preparation treats one accepted image, decided from its Image format alone.
///
/// Deciding before the payload is read is what lets the staging session stream
/// every image whose bytes are kept, and buffer only those it must convert
/// (ADR-0030, ADR-0038).
enum PreparationPlan<'policy> {
    /// The original bytes are emitted unchanged in `role`, beside the warning that
    /// explains a conversion fallback, when there is one.
    Original {
        role: EmittedImageRole<'policy>,
        conversion_warning: Option<DocumentExtractionWarning>,
    },
    /// The bytes have to be decoded and re-encoded, so the whole payload is needed.
    Convert(&'policy ConversionPolicy),
}

/// Purpose-free result of converting one buffered image under a Conversion policy.
///
/// There is always an image to emit: a conversion that cannot produce the
/// requested bytes is resolved here, once, for every Image write purpose, by
/// emitting the original bytes under their original Image format in the
/// conversion-skipped role (ADR-0023). The warning that explains the fallback
/// travels beside the image, and the staging session records it in conversion
/// phase order; neither visitor has a fallback case left to resolve.
struct ImagePreparation<'policy> {
    /// The image ready to emit, in the role conversion decided.
    image: PreparedImage<'policy>,
    /// The conversion-skipped, animated conversion-skipped or conversion-failed
    /// warning naming the source image, present exactly when conversion fell back
    /// to the original bytes.
    conversion_warning: Option<DocumentExtractionWarning>,
}

impl<'policy> ImagePreparation<'policy> {
    /// Wraps an image that preparation produced without a conversion fallback.
    fn ready(image: PreparedImage<'policy>) -> Self {
        Self {
            image,
            conversion_warning: None,
        }
    }

    /// Resolves a conversion fallback: the original `data` is emitted under
    /// `format` as a conversion-skipped image, beside `warning`.
    fn fell_back(data: Vec<u8>, format: ImageFormat, warning: DocumentExtractionWarning) -> Self {
        Self {
            image: PreparedImage {
                data,
                format,
                role: EmittedImageRole::ConversionSkipped,
            },
            conversion_warning: Some(warning),
        }
    }
}

/// Immutable Image write pipeline configured for one Extraction run.
///
/// It holds nothing but its policy, and stays a type of its own anyway, for the
/// reason [`DocumentExtraction`] stays distinct from its Document extraction
/// policy: the policy is the run's choices, and this is the process that applies
/// them. Merging the two would leave either a policy that writes images or an
/// intake that builds the pipeline itself.
///
/// [`DocumentExtraction`]: crate::document_extraction::DocumentExtraction
pub(crate) struct ImageWritePipeline {
    policy: ImageWritePolicy,
}

impl ImageWritePipeline {
    /// Binds one Image write policy for every document in an Extraction run.
    pub(crate) fn new(policy: ImageWritePolicy) -> Self {
        Self { policy }
    }

    /// Runs one required EPUB cover attempt sequence inside a scoped cover visitor.
    ///
    /// Modelled on [`Self::write_from`]: the caller drives the sequence through the
    /// [`RequiredCoverVisitor`] it is lent, and the pipeline folds every attempt's
    /// facts, and any fallback's after them, into the one outcome returned here. EPUB
    /// cover extraction decides which candidate to attempt and when to stop; it never
    /// combines facts itself.
    ///
    /// # Errors
    ///
    /// Returns an error when `attempts` returns one, which is how an emission failure
    /// in an attempt or in fallback ends the sequence. Every fact recorded before the
    /// failure stays on it, in the order it was recorded; earlier successful writes
    /// are not rolled back.
    pub(crate) fn write_required_cover(
        &self,
        placement: &OutputPlacement,
        attempts: impl FnOnce(&mut RequiredCoverVisitor<'_, '_>) -> Result<()>,
    ) -> ImageWriteOutcome {
        let mut visitor = RequiredCoverVisitor {
            pipeline: self,
            placement,
            facts: DocumentExtractionFacts::default(),
        };
        if let Err(error) = attempts(&mut visitor) {
            return Err(ImageWriteFailure {
                partial: visitor.facts,
                error,
            });
        }
        Ok(visitor.facts)
    }

    /// Discovers, prepares, and writes sources supplied through one scoped traversal.
    ///
    /// Sources are numbered in the order the traversal visits them, which is the
    /// document's own order, under the placement's directory and base name.
    /// The traversal must finish each reader before opening the next archive entry.
    /// Per-resource acquisition failures belong to the visitor and remain non-fatal;
    /// an error returned by the traversal aborts the document.
    ///
    /// Returns phase-ordered warning facts and a tally of files actually written.
    /// Filesystem setup, collision exhaustion, create, write, and flush failures
    /// retain those facts with the error; earlier successful writes are not rolled back.
    pub(crate) fn write_from(
        &self,
        placement: &OutputPlacement,
        traverse: impl FnOnce(&mut ArchiveImageVisitor<'_, '_>) -> Result<()>,
    ) -> ImageWriteOutcome {
        let mut visitor = ArchiveImageVisitor::new(&self.policy, placement);
        if let Err(error) = traverse(&mut visitor) {
            return Err(visitor.into_failure(error));
        }
        visitor.finish()
    }
}

/// Scoped authority for one required EPUB cover attempt sequence.
///
/// It folds the facts of every attempt, unreadable cover and fallback into one
/// Image write outcome in the order they happen, and answers from those same facts
/// whether the sequence has written a cover. Nothing stops an attempt after fallback
/// or after a written cover: ADR-0021 rejected typestate here, because EPUB cover
/// extraction's loop is the only caller and its tests pin the order.
pub(crate) struct RequiredCoverVisitor<'pipeline, 'placement> {
    pipeline: &'pipeline ImageWritePipeline,
    placement: &'placement OutputPlacement,
    facts: DocumentExtractionFacts,
}

impl RequiredCoverVisitor<'_, '_> {
    /// Discovers and writes one required cover from its raw source facts and payload.
    ///
    /// Single-shot, unlike [`ImageWritePipeline::write_from`]: a cover attempt has
    /// one source built with [`ArchiveImageSource::required_cover`] so a caller
    /// cannot hand it a normal source that would enable path-extension fallback.
    /// It runs one private [`ImageStaging`] session recording covers via
    /// [`EmittedImageTally::record_cover`] and folds the resulting outcome into
    /// this scope; whether it wrote a cover is answered afterwards by
    /// [`Self::has_written_cover`]. A lone cover stays buffered inside Image file
    /// emission's undecided lookahead and is named singularly when the session
    /// finishes (ADR-0030, ADR-0038). See
    /// [`ImageWritePipeline::write_required_cover`] for how the sequence ends.
    ///
    /// # Errors
    ///
    /// Returns an error when the cover cannot be emitted. The facts the attempt
    /// recorded before the failure are already folded into the scope, so the caller
    /// only has to propagate the error.
    pub(crate) fn attempt(
        &mut self,
        manifest_path: &str,
        mime: &str,
        reader: &mut dyn Read,
    ) -> Result<()> {
        let source = ArchiveImageSource::required_cover(manifest_path, mime);
        let mut staging = ImageStaging::new(&self.pipeline.policy, self.placement);
        // This path is bound to the required-cover purpose, so it records covers
        // whatever role the image took: a routed GIF cover is a routed cover, and a
        // conversion-skipped cover is a conversion-skipped cover (ADR-0017).
        let outcome = match staging.stage_source(&source, reader, EmittedImageTally::record_cover) {
            Ok(()) => staging.finish(EmittedImageTally::record_cover),
            Err(error) => Err(staging.into_failure(error)),
        };
        self.fold(outcome)
    }

    /// Records a required cover whose payload the EPUB adapter could not acquire.
    ///
    /// An unavailable candidate writes nothing, so it leaves [`Self::has_written_cover`]
    /// as it was and EPUB cover extraction moves on exactly as after an attempt that
    /// wrote nothing.
    pub(crate) fn unreadable(&mut self, manifest_path: &str, error: impl fmt::Display) {
        self.facts
            .warnings
            .push(DocumentExtractionWarning::archive_image_acquisition_failed(
                manifest_path,
                error,
            ));
    }

    /// Reports whether any step of this scope has written a cover.
    ///
    /// Answered from the scope's own folded Emitted image tally (covers recorded > 0),
    /// so it can never disagree with the facts the scope returns. Every written cover
    /// counts, whether converted, conversion-skipped or routed to the GIF destination;
    /// a cover candidate that wrote nothing does not (ADR-0023).
    pub(crate) fn has_written_cover(&self) -> bool {
        self.facts.tally.covers() > 0
    }

    /// Runs normal-image fallback as a traversal against a fresh normal-image visitor.
    ///
    /// The fresh visitor names its images singularly or numbered on its own, exactly
    /// as a separate [`ImageWritePipeline::write_from`] would, and its facts are
    /// appended after every cover-attempt fact already in this scope.
    ///
    /// # Errors
    ///
    /// Returns the traversal's error, which aborts the sequence. The fallback's facts
    /// recorded before it are already folded into the scope.
    pub(crate) fn fallback(
        &mut self,
        traverse: impl FnOnce(&mut ArchiveImageVisitor<'_, '_>) -> Result<()>,
    ) -> Result<()> {
        let outcome = self.pipeline.write_from(self.placement, traverse);
        self.fold(outcome)
    }

    /// Appends one step's facts to this scope and hands back the step's error, if any.
    ///
    /// The single fold every step of the sequence goes through: a successful step's
    /// facts and a failed step's partial facts are both appended in the order they
    /// happen, so the caller only ever sees success or the bare error.
    ///
    /// # Errors
    ///
    /// Returns the failed step's error once its partial facts are in this scope.
    fn fold(&mut self, outcome: ImageWriteOutcome) -> Result<()> {
        match outcome {
            Ok(result) => {
                self.facts.append(result);
                Ok(())
            }
            Err(failure) => {
                self.facts.append(failure.partial);
                Err(failure.error)
            }
        }
    }
}

/// Scoped authority for per-resource discovery, preparation, and ordered emission.
///
/// It delegates its traversal to one private [`ImageStaging`] session bound to
/// the normal-image recording rule, so naming, placement, discovery,
/// preparation, and phase-ordered warning accumulation stay shared with required
/// cover attempts (ADR-0022, ADR-0038). The visitor keeps no Output placement of
/// its own: only Image file emission holds it, and warning facts name source
/// images rather than the placement.
pub(crate) struct ArchiveImageVisitor<'policy, 'placement> {
    staging: ImageStaging<'policy, 'placement>,
}

impl<'policy, 'placement> ArchiveImageVisitor<'policy, 'placement> {
    /// Starts one scoped Archive image discovery traversal.
    fn new(policy: &'policy ImageWritePolicy, placement: &'placement OutputPlacement) -> Self {
        Self {
            staging: ImageStaging::new(policy, placement),
        }
    }

    /// Discovers, prepares and stages one source before releasing its borrowed reader.
    ///
    /// An image whose original bytes are kept is streamed from the reader to its
    /// file; one that has to be converted is buffered first (ADR-0030). Either way
    /// the payload is held to the Image size limit. Source read failures and
    /// payloads past the limit become warning facts and return `Ok(())`. Output
    /// emission failures remain fatal and are returned to the traversal.
    pub(crate) fn visit(
        &mut self,
        source: ArchiveImageSource,
        reader: &mut dyn Read,
    ) -> Result<()> {
        // This visitor is bound to the normal-images purpose, so it records
        // normal images; the role-mapping function supplies only the role. The
        // binding holds because only this pipeline can build a required-cover
        // source, and it never hands one to a visitor (ADR-0017).
        self.staging
            .stage_source(&source, reader, EmittedImageTally::record_normal_image)
    }

    /// Records a source that the document adapter could not open.
    ///
    /// Every such source warns, whatever its name: a source name never decides
    /// where a file is written, so no name is grounds for a silent skip.
    pub(crate) fn unreadable(&mut self, source: ArchiveImageSource, error: impl fmt::Display) {
        self.staging
            .record_unreadable(source.diagnostic_name(), error);
    }

    /// Finishes Image file emission and returns phase-ordered warning facts.
    ///
    /// Finishing writes a still-held-back lone image under the singular name.
    ///
    /// # Errors
    ///
    /// Returns a failure, retaining every fact recorded so far, if that lone image
    /// cannot be emitted.
    fn finish(self) -> ImageWriteOutcome {
        self.staging.finish(EmittedImageTally::record_normal_image)
    }

    /// Retains facts accumulated before a traversal or emission failure.
    fn into_failure(self, error: Error) -> ImageWriteFailure {
        self.staging.into_failure(error)
    }
}

/// One private staging session shared by normal-image traversals and required
/// EPUB cover attempts (ADR-0038).
///
/// Owns the run's Image write policy reference, one Image file emission, the
/// Emitted image tally, and discovery and conversion warnings kept apart while
/// sources arrive so finishing always reports every discovery warning before any
/// conversion warning. Each call site supplies its static recording method
/// (`EmittedImageTally::record_normal_image` or `EmittedImageTally::record_cover`),
/// keeping the Image write purpose bound at compile time (ADR-0017).
struct ImageStaging<'policy, 'placement> {
    policy: &'policy ImageWritePolicy,
    emission: ImageFileEmission<'policy, 'placement>,
    discovery_warnings: Vec<DocumentExtractionWarning>,
    conversion_warnings: Vec<DocumentExtractionWarning>,
    tally: EmittedImageTally,
}

impl<'policy, 'placement> ImageStaging<'policy, 'placement> {
    /// Starts one staging session under `policy` and `placement`.
    fn new(policy: &'policy ImageWritePolicy, placement: &'placement OutputPlacement) -> Self {
        Self {
            policy,
            emission: ImageFileEmission::new(placement),
            discovery_warnings: Vec::new(),
            conversion_warnings: Vec::new(),
            tally: EmittedImageTally::default(),
        }
    }

    /// Identifies, prepares, and stages one source before releasing its reader.
    ///
    /// Kept-bytes sources stream through Image file emission (which buffers a
    /// lone first image while in its undecided lookahead, including a lone
    /// required cover, per ADR-0030); sources that must be converted are
    /// buffered first and converted before staging. Non-fatal read and
    /// size-limit shortfalls become discovery warnings and return `Ok(())`;
    /// output emission errors are returned immediately.
    fn stage_source(
        &mut self,
        source: &ArchiveImageSource,
        reader: &mut dyn Read,
        record: fn(&mut EmittedImageTally, TallyRole),
    ) -> Result<()> {
        let discovered = identify_image(
            source,
            reader,
            &self.policy.allowed_formats,
            self.policy.image_size_limit,
        );
        self.discovery_warnings.extend(discovered.warnings);

        let Some(PendingImage {
            source_name,
            format,
            payload,
        }) = discovered.image
        else {
            return Ok(());
        };

        match plan_preparation(&source_name, format, self.policy) {
            PreparationPlan::Original {
                role,
                conversion_warning,
            } => {
                let staged = self.emission.stage_streamed(
                    StreamedImage {
                        payload,
                        format,
                        role,
                    },
                    tally_recorder(&mut self.tally, record),
                )?;
                match staged {
                    // The fallback warning waits until the source is read through,
                    // so a source that runs short warns once, for running short,
                    // as it did when every source was buffered before preparing.
                    StreamStaging::Staged => {
                        self.conversion_warnings.extend(conversion_warning);
                    }
                    StreamStaging::SourceFellShort(shortfall) => self
                        .discovery_warnings
                        .push(shortfall.into_warning(&source_name)),
                }
                Ok(())
            }
            PreparationPlan::Convert(conversion) => {
                let data = match payload.buffer() {
                    Ok(data) => data,
                    Err(shortfall) => {
                        self.discovery_warnings
                            .push(shortfall.into_warning(&source_name));
                        return Ok(());
                    }
                };
                let prepared = convert_accepted(source_name, data, format, conversion);
                // A conversion fallback's warning goes to the conversion phase, so
                // every discovery warning in the session still precedes it. It
                // names the source image, not the Output placement, so two
                // fallbacks in one document stay distinguishable (ADR-0023).
                self.conversion_warnings.extend(prepared.conversion_warning);
                self.emission
                    .stage(prepared.image, tally_recorder(&mut self.tally, record))
            }
        }
    }

    /// Records a source that the document adapter could not open.
    fn record_unreadable(&mut self, source_name: &str, error: impl fmt::Display) {
        self.discovery_warnings
            .push(DocumentExtractionWarning::archive_image_acquisition_failed(
                source_name,
                error,
            ));
    }

    /// Finishes Image file emission and returns phase-ordered facts.
    ///
    /// Finishing writes a still-held-back lone image under the singular name.
    ///
    /// # Errors
    ///
    /// Returns a failure, retaining every fact recorded so far, if that lone
    /// image cannot be emitted.
    fn finish(self, record: fn(&mut EmittedImageTally, TallyRole)) -> ImageWriteOutcome {
        let Self {
            emission,
            discovery_warnings,
            conversion_warnings,
            mut tally,
            ..
        } = self;
        let finished = emission.finish(tally_recorder(&mut tally, record));
        let result = collect_facts(tally, discovery_warnings, conversion_warnings);
        match finished {
            Ok(()) => Ok(result),
            Err(error) => Err(ImageWriteFailure {
                partial: result,
                error,
            }),
        }
    }

    /// Retains phase-ordered facts accumulated before an error.
    fn into_failure(self, error: Error) -> ImageWriteFailure {
        ImageWriteFailure {
            partial: collect_facts(
                self.tally,
                self.discovery_warnings,
                self.conversion_warnings,
            ),
            error,
        }
    }
}

/// Collects a staging session's tally and phase-ordered warnings.
///
/// Discovery warnings always precede conversion warnings, the phase order every
/// Document extraction facts value reports.
fn collect_facts(
    tally: EmittedImageTally,
    discovery_warnings: Vec<DocumentExtractionWarning>,
    conversion_warnings: Vec<DocumentExtractionWarning>,
) -> DocumentExtractionFacts {
    DocumentExtractionFacts::new(
        tally,
        discovery_warnings
            .into_iter()
            .chain(conversion_warnings)
            .collect(),
    )
}

/// Decides from an accepted image's Image format alone how preparation treats it.
///
/// GIF routing comes first and keeps the original bytes whether or not conversion
/// is configured. Without a Conversion policy every other image is preserved. With
/// one, a source the policy keeps without decoding is preserved, or emitted
/// conversion-skipped beside a warning naming `source_name` when its format cannot
/// be converted, and anything else has to be converted.
fn plan_preparation<'policy>(
    source_name: &str,
    format: ImageFormat,
    policy: &'policy ImageWritePolicy,
) -> PreparationPlan<'policy> {
    // Routing is decided together with the destination it needs, so emission
    // never has to ask the policy a second question it could answer differently.
    if format == ImageFormat::Gif
        && let Some(destination) = policy.gif_destination()
    {
        return PreparationPlan::Original {
            role: EmittedImageRole::RoutedGif(destination),
            conversion_warning: None,
        };
    }

    let Some(conversion) = &policy.conversion else {
        return PreparationPlan::Original {
            role: EmittedImageRole::Preserved,
            conversion_warning: None,
        };
    };

    match conversion.outcome_without_decoding(format) {
        Some(ConversionOutcome::PreservedMatchingSource) => PreparationPlan::Original {
            role: EmittedImageRole::Preserved,
            conversion_warning: None,
        },
        Some(ConversionOutcome::UnsupportedSource(original_format)) => PreparationPlan::Original {
            role: EmittedImageRole::ConversionSkipped,
            conversion_warning: Some(DocumentExtractionWarning::ConversionSkipped {
                source_name: source_name.to_string(),
                format: original_format,
            }),
        },
        // `outcome_without_decoding` never converts and never inspects the bytes, so
        // it cannot report either outcome below; these arms only keep the match
        // exhaustive, and treating them as "needs decoding" is the safe reading.
        Some(ConversionOutcome::Converted(..) | ConversionOutcome::AnimatedSource(_)) | None => {
            PreparationPlan::Convert(conversion)
        }
    }
}

/// Converts one buffered image, falling back to its original bytes when conversion
/// cannot produce the requested ones (ADR-0023).
///
/// The fallback is emitted under the original Image format in the conversion-skipped
/// role, beside one warning naming the source image.
fn convert_accepted<'policy>(
    source_name: String,
    data: Vec<u8>,
    format: ImageFormat,
    conversion: &ConversionPolicy,
) -> ImagePreparation<'policy> {
    match conversion.convert(&data, format) {
        Ok(ConversionOutcome::Converted(converted_bytes, converted_format)) => {
            ImagePreparation::ready(PreparedImage {
                data: converted_bytes,
                format: converted_format,
                role: EmittedImageRole::Converted,
            })
        }
        Ok(ConversionOutcome::PreservedMatchingSource) => ImagePreparation::ready(PreparedImage {
            data,
            format,
            role: EmittedImageRole::Preserved,
        }),
        Ok(ConversionOutcome::UnsupportedSource(original_format)) => ImagePreparation::fell_back(
            data,
            original_format,
            DocumentExtractionWarning::ConversionSkipped {
                source_name,
                format: original_format,
            },
        ),
        // Kept the same way an unsupported source is, so an animated GIF cover is
        // still a written cover (ADR-0023) and is counted among skipped conversions.
        Ok(ConversionOutcome::AnimatedSource(original_format)) => ImagePreparation::fell_back(
            data,
            original_format,
            DocumentExtractionWarning::AnimatedConversionSkipped {
                source_name,
                format: original_format,
            },
        ),
        Err(error) => ImagePreparation::fell_back(
            data,
            format,
            DocumentExtractionWarning::ConversionFailed {
                source_name,
                detail: error.to_string(),
            },
        ),
    }
}

/// Maps an Emitted image role onto the Emitted image tally's destination-free role.
///
/// This is the one place production maps roles for counting (ADR-0017). Both
/// visitors pass their static recording method to [`tally_recorder`], which
/// calls this function with each role Image file emission reports once a file
/// is complete: each caller is statically bound to one Image write purpose, so
/// no runtime purpose value is passed here.
fn tally_role(role: EmittedImageRole<'_>) -> TallyRole {
    // The match stays exhaustive so a new Emitted image role fails to compile
    // here rather than silently defaulting to no count at all.
    match role {
        EmittedImageRole::RoutedGif(_) => TallyRole::RoutedGif,
        EmittedImageRole::Converted => TallyRole::Converted,
        EmittedImageRole::ConversionSkipped => TallyRole::ConversionSkipped,
        EmittedImageRole::Preserved => TallyRole::Preserved,
    }
}

/// Returns the recording callback that counts each completed file via `record`.
///
/// The one home of the recording adapter: the staging session stages and
/// finishes through it with the caller's static recording method, and it maps
/// roles only through [`tally_role`] (ADR-0017). The callback borrows `tally`
/// mutably until it is dropped.
fn tally_recorder(
    tally: &mut EmittedImageTally,
    record: fn(&mut EmittedImageTally, TallyRole),
) -> impl FnMut(EmittedImageRole<'_>) + '_ {
    move |role: EmittedImageRole<'_>| record(tally, tally_role(role))
}

#[cfg(test)]
mod tests;
