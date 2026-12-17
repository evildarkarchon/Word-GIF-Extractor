//! Document extraction warning: structured non-fatal warning facts from the Image write pipeline.
//!
//! A leaf module whose outward crate dependencies are restricted to leaf value
//! modules ([`ImageFormat`] and [`ImageSizeLimit`]). Archive image discovery, the
//! Image write pipeline, Document extraction, Extraction run observation, and
//! Extraction run presentation all import it, so every dependency edge points into
//! it and neither observation nor presentation imports anything from the Image
//! write pipeline (ADR-0017, as amended by ADR-0035).
//!
//! Warnings carry structured facts only. Terminal wording belongs solely to
//! Extraction run presentation.

use std::fmt;

use crate::image_format::ImageFormat;
use crate::image_size_limit::ImageSizeLimit;

/// Structured, non-fatal, user-observable warning facts produced during Document
/// extraction by the Image write pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DocumentExtractionWarning {
    /// An archive resource could not be acquired or read.
    ArchiveImageAcquisitionFailed { source_name: String, detail: String },
    /// Magic-byte detection failed and identification fell back to the source path extension.
    ExtensionFallback {
        source_name: String,
        format: ImageFormat,
    },
    /// A required EPUB cover's declared MIME could not be identified, so JPEG was assumed.
    CoverDefaultToJpeg { mime: String },
    /// A required EPUB cover's format was excluded by the requested Image formats.
    UnsupportedCoverFormat { format: ImageFormat },
    /// A source's payload ran past the Image size limit, so nothing was written
    /// for it, whatever its Image write purpose (ADR-0030). `source_name` is the
    /// source's diagnostic name.
    ImageSizeLimitExceeded {
        source_name: String,
        limit: ImageSizeLimit,
    },
    /// An image's conversion was unsupported, whatever its Image write purpose.
    /// `source_name` is the source's diagnostic name, so two skipped images in one
    /// document warn apart.
    ConversionSkipped {
        source_name: String,
        format: ImageFormat,
    },
    /// An image was left unconverted because it is animated, and converting it would
    /// keep only its first frame (ADR-0034). It is emitted conversion-skipped, like
    /// [`Self::ConversionSkipped`], and `source_name` names the image the same way.
    AnimatedConversionSkipped {
        source_name: String,
        format: ImageFormat,
    },
    /// An image's conversion failed, whatever its Image write purpose.
    /// `source_name` is the source's diagnostic name, as for [`Self::ConversionSkipped`].
    ConversionFailed { source_name: String, detail: String },
}

impl DocumentExtractionWarning {
    /// Creates one non-fatal archive resource acquisition warning fact.
    pub(crate) fn archive_image_acquisition_failed(
        source_name: impl Into<String>,
        error: impl fmt::Display,
    ) -> Self {
        Self::ArchiveImageAcquisitionFailed {
            source_name: source_name.into(),
            detail: error.to_string(),
        }
    }
}
