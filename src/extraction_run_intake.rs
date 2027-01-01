//! Extraction run intake for turning parsed user options into a ready run.
//!
//! Intake owns the command-line argument structure it consumes and the CLI-facing
//! wording for semantic option-validation errors. That keeps the module graph
//! acyclic — nothing here reaches back up to the crate root, which in turn reaches
//! back down for the module tree — and it keeps the sixteen flags and their
//! validation wording defined in one place. `clap` in the library interface is the
//! accepted cost of that: the alternative is a sixteen-field parallel structure
//! with a mapping to keep in sync.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::path::PathBuf;

use anyhow::Result;
use clap::builder::{PossibleValue, TypedValueParser};
use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Arg, Command, Parser, ValueEnum};

use crate::conversion::{
    ConversionPolicy, ConversionPolicyError, ConversionRequest, ConversionTarget,
};
use crate::document_extraction::EpubCoverPolicy;
use crate::document_selection::EpubFilter;
use crate::extraction_run::ExtractionRunRequest;
use crate::image_format::ImageFormat;
use crate::image_size_limit::ImageSizeLimit;
use crate::image_write_pipeline::ImageWritePolicy;

/// Conversion target spelling accepted by the CLI adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ConversionTargetArg {
    /// JPEG output.
    Jpg,
    /// PNG output.
    Png,
    /// WebP output.
    Webp,
}

impl From<ConversionTargetArg> for ConversionTarget {
    /// Maps CLI target spelling to the Clap-independent conversion target.
    fn from(target: ConversionTargetArg) -> Self {
        match target {
            ConversionTargetArg::Jpg => ConversionTarget::Jpg,
            ConversionTargetArg::Png => ConversionTarget::Png,
            ConversionTargetArg::Webp => ConversionTarget::Webp,
        }
    }
}

/// Parses one `--formats` token into its canonical Image format.
///
/// Spelling belongs to [`ImageFormat::from_user_format`], so the aliases it accepts
/// (`jpeg`, `tif`, any case, a leading dot) are accepted here too, with no second
/// list to keep in step. A mirrored [`ValueEnum`], as [`ConversionTargetArg`] uses,
/// would have to repeat every alias. The canonical extensions are advertised as the
/// possible values, so `--help` lists them and a rejected token's error does too.
#[derive(Debug, Clone, Copy)]
struct ImageFormatArgParser;

impl ImageFormatArgParser {
    /// Returns the canonical spelling of every Image format, in vocabulary order.
    fn canonical_names() -> impl Iterator<Item = &'static str> {
        ImageFormat::all().iter().map(|format| format.extension())
    }
}

impl TypedValueParser for ImageFormatArgParser {
    type Value = ImageFormat;

    /// Accepts a recognized format token and rejects anything else at parse time.
    ///
    /// An unrecognized token is an [`ErrorKind::InvalidValue`] error carrying the
    /// same context `clap` attaches to its own enumerated arguments, so it renders
    /// as `invalid value 'pgn' for '--formats <FORMATS>'` followed by the possible
    /// values, and the process exits with the usage status 2. An empty token, as in
    /// `png,,jpg`, renders as a missing value instead.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidUtf8`] for a token that is not UTF-8, and
    /// [`ErrorKind::InvalidValue`] for one that names no Image format.
    fn parse_ref(
        &self,
        cmd: &Command,
        arg: Option<&Arg>,
        value: &OsStr,
    ) -> Result<Self::Value, clap::Error> {
        let Some(token) = value.to_str() else {
            return Err(clap::Error::new(ErrorKind::InvalidUtf8).with_cmd(cmd));
        };
        if let Some(format) = ImageFormat::from_user_format(token) {
            return Ok(format);
        }

        let mut error = clap::Error::new(ErrorKind::InvalidValue).with_cmd(cmd);
        // The rich formatter only renders an InvalidValue error that carries both
        // the argument and the value; without them it falls back to a bare
        // "invalid value" line that names neither.
        error.insert(
            ContextKind::InvalidArg,
            ContextValue::String(arg.map_or_else(|| "...".to_owned(), ToString::to_string)),
        );
        error.insert(
            ContextKind::InvalidValue,
            ContextValue::String(token.to_owned()),
        );
        error.insert(
            ContextKind::ValidValue,
            ContextValue::Strings(Self::canonical_names().map(str::to_owned).collect()),
        );
        Err(error)
    }

    /// Lists the canonical spellings for help output; aliases stay unadvertised.
    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(Self::canonical_names().map(PossibleValue::new)))
    }
}

/// Parsed user options for one extraction run.
///
/// All fields are private to Extraction run intake: outside this module, an
/// `Args` value is only ever parsed by `clap` and handed to [`crate::run_cli`].
#[derive(Parser, Debug)]
#[command(author, version, about = "Extract images from Office (.docx, .pptx, .xlsx, .vsdx), OpenDocument and EPUB files", long_about = None)]
pub struct Args {
    /// Paths to input documents (.docx, .pptx, .xlsx, .odt, .epub, ...) or directories (defaults to current directory)
    inputs: Vec<PathBuf>,

    /// Paths to input documents (.docx, .pptx, .xlsx, .odt, .epub, ...) or directories (defaults to current directory)
    #[arg(short = 'i', long = "input", num_args = 1..)]
    named_inputs: Vec<PathBuf>,

    /// Optional output directory (defaults to each input file's directory)
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Recursively search for documents if input is a directory
    #[arg(short, long)]
    recursive: bool,

    /// Image formats to extract (e.g., "png,jpg"). Defaults to all supported formats.
    // One value per occurrence, split on commas. An open-ended `num_args` would keep
    // consuming arguments, so `-f png,jpg book.docx` would swallow the document path
    // as a format token and the run would fall back to the current directory.
    // Repeating the flag still accumulates, because `Vec` fields append by default.
    // Every token must name a format: a filter that ignored a typo would widen the
    // run to every format when nothing else was recognized. See ADR-0027.
    #[arg(
        short,
        long,
        value_delimiter = ',',
        num_args = 1,
        action = clap::ArgAction::Append,
        value_parser = ImageFormatArgParser
    )]
    formats: Option<Vec<ImageFormat>>,

    /// Extract only cover image from EPUB files
    #[arg(short = 'c', long)]
    cover_only: bool,

    /// Fallback to extracting all images if cover not found (EPUB only, requires --cover-only)
    #[arg(long, requires = "cover_only")]
    cover_fallback: bool,

    /// Extract only EPUBs whose title contains TITLE (case-insensitive); non-EPUB inputs are skipped
    #[arg(long)]
    title: Option<String>,

    /// Extract only EPUBs whose author contains AUTHOR (case-insensitive); non-EPUB inputs are skipped
    #[arg(long)]
    author: Option<String>,

    /// Process every EPUB, even when several declare the same book
    #[arg(long)]
    keep_duplicates: bool,

    /// Convert extracted images to specified format (jpg, png, webp)
    #[arg(short = 'C', long, conflicts_with = "gif_only")]
    convert: Option<ConversionTargetArg>,

    /// JPEG/WebP encoding quality override (1-100, default: 85)
    #[arg(short = 'q', long, requires = "convert", conflicts_with = "lossless", value_parser = clap::value_parser!(u8).range(1..=100))]
    quality: Option<u8>,

    /// Use lossless WebP encoding instead of lossy
    #[arg(short = 'L', long, requires = "convert", conflicts_with = "quality")]
    lossless: bool,

    /// Extract only GIF files (skip all other image formats)
    // `--formats` conflicts rather than being overridden: `-g -f png` would drop the
    // format list without a word and run GIF-only, which writes nothing. `-f gif` says
    // the same thing as `-g`, so refusing the pair loses no run worth asking for.
    // See ADR-0033.
    #[arg(short = 'g', long, conflicts_with_all = ["convert", "formats"])]
    gif_only: bool,

    /// Separate output directory for GIF files
    #[arg(short = 'G', long)]
    gif_output: Option<PathBuf>,

    /// Skip any image larger than SIZE, with a warning (bytes, or K, M, G binary suffix)
    // The default is the type's own spelling of its default, which a test pins to
    // parse to that value, so `--help` and the policy cannot disagree. Parsing goes
    // through the type's `FromStr`, so a zero, a decimal unit such as `MB` or an
    // overflow is a usage error before anything runs, as ADR-0027 does for format
    // names.
    #[arg(long, value_name = "SIZE", default_value = ImageSizeLimit::DEFAULT_SPELLING)]
    max_image_size: ImageSizeLimit,
}

/// Formats a rejected Conversion policy request with CLI-facing flag wording.
///
/// The flag spellings below are checked against [`Args`] by a guard test, so a
/// renamed flag fails that test instead of leaving this wording stale.
///
/// From the command line, `clap` rejects an out-of-range quality and the
/// quality/lossless conflict before intake runs, so only the other two arms are
/// reached through [`prepare`]. All four stay so the match over
/// [`ConversionPolicyError`] remains exhaustive and every variant keeps
/// CLI-facing wording.
fn format_conversion_policy_error(error: ConversionPolicyError) -> anyhow::Error {
    match error {
        ConversionPolicyError::QualityOutOfRange { quality } => {
            anyhow::anyhow!("--quality must be between 1 and 100 (got {quality})")
        }
        ConversionPolicyError::QualityUnsupportedForPng => anyhow::anyhow!(
            "--quality cannot be used with --convert png (PNG is a lossless format)"
        ),
        ConversionPolicyError::LosslessUnsupportedForTarget { .. } => {
            anyhow::anyhow!("--lossless can only be used with --convert webp")
        }
        ConversionPolicyError::LosslessConflictsWithQuality => {
            anyhow::anyhow!("--lossless cannot be used with --quality")
        }
    }
}

/// Intake result containing one executable request and any defaulted input path.
pub(crate) struct PreparedExtractionRun {
    /// Plain-data request consumed by the Extraction run exactly once.
    pub request: ExtractionRunRequest,
    /// Fallback directory selected when no input path was named.
    pub defaulted_input: Option<PathBuf>,
}

/// Prepares an extraction run from parsed CLI arguments.
///
/// This concentrates input fallback, format selection, GIF-only behavior,
/// conversion defaults, EPUB filters, and production-valid request construction
/// behind one intake interface.
///
/// `current_dir` resolves the fallback input directory, and intake reads no
/// process state of its own. It is called only when no input was named, and only
/// after the conversion request has been validated: a run that names its inputs
/// must keep working from a working directory that can no longer be resolved.
/// Production passes [`std::env::current_dir`].
///
/// # Errors
///
/// Returns a CLI-worded error when the conversion options do not form a valid
/// Conversion policy, and propagates the [`io::Error`] when the fallback
/// directory was needed and `current_dir` failed to resolve it.
pub(crate) fn prepare(
    args: Args,
    current_dir: impl FnOnce() -> io::Result<PathBuf>,
) -> Result<PreparedExtractionRun> {
    let Args {
        inputs,
        named_inputs,
        output,
        recursive,
        formats,
        cover_only,
        cover_fallback,
        title,
        author,
        keep_duplicates,
        convert,
        quality,
        lossless,
        gif_only,
        gif_output,
        max_image_size,
    } = args;

    let conversion = convert
        .map(|target| {
            ConversionPolicy::try_from(ConversionRequest {
                target: target.into(),
                quality,
                lossless,
            })
        })
        .transpose()
        .map_err(format_conversion_policy_error)?;

    let mut all_inputs: Vec<PathBuf> = inputs.into_iter().chain(named_inputs).collect();
    let defaulted_input = if all_inputs.is_empty() {
        let cwd = current_dir()?;
        all_inputs.push(cwd.clone());
        Some(cwd)
    } else {
        None
    };

    let allowed_formats = select_allowed_formats(formats, gif_only);
    // A run that seeks no covers carries no cover policy: the absence is the
    // request for normal images, so there is no value to hand a document kind
    // that has no covers.
    let epub_cover_policy = match (cover_only, cover_fallback) {
        (false, _) => None,
        (true, false) => Some(EpubCoverPolicy::CoverOnly),
        (true, true) => Some(EpubCoverPolicy::CoverThenNormalImages),
    };

    // Intake selects all four Image write policy ingredients, so it assembles the
    // policy here and hands the finished value over. The request keeps it as a
    // value; the Extraction run reads Applicable outcome facts from it and hands
    // it to Document extraction (ADR-0036).
    let image_write_policy = ImageWritePolicy::new(allowed_formats, conversion, gif_output)
        .with_image_size_limit(max_image_size);

    let request = ExtractionRunRequest::new(
        all_inputs,
        recursive,
        output,
        EpubFilter { title, author },
        keep_duplicates,
        epub_cover_policy,
        image_write_policy,
    );

    Ok(PreparedExtractionRun {
        request,
        defaulted_input,
    })
}

/// Resolves the image formats accepted by one extraction run.
///
/// Every token was already parsed into an Image format, so there is nothing left to
/// reject here. No `--formats` flag accepts every format, and `--gif-only` accepts GIF
/// alone. The command line cannot pass both, because the two flags conflict at parse
/// time.
fn select_allowed_formats(
    formats: Option<Vec<ImageFormat>>,
    gif_only: bool,
) -> HashSet<ImageFormat> {
    if gif_only {
        return HashSet::from([ImageFormat::Gif]);
    }
    formats.map_or_else(ImageFormat::all_set, |formats| {
        formats.into_iter().collect()
    })
}

#[cfg(test)]
mod tests;
