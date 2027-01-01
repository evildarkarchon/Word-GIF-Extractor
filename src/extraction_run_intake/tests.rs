//! Tests for the argument structure and for turning parsed user options into one ready
//! Extraction run request.

use super::*;
use crate::test_support::{CliFlagVerifier, no_fallback_directory};
use clap::{CommandFactory, Parser};
use std::cell::Cell;

/// Fallback directory the resolver in [`prepare_from`] hands to intake.
///
/// Deliberately not the process working directory, so a test seeing it in
/// `defaulted_input` knows the path came from the injected resolver and not from
/// a matching read of process state.
const FALLBACK_DIRECTORY: &str = "fallback-directory";

/// Prepares a run from argument strings with a resolver that always succeeds.
fn prepare_from<const N: usize>(args: [&str; N]) -> PreparedExtractionRun {
    let args = Args::try_parse_from(args).expect("test args should parse");
    prepare(args, || Ok(PathBuf::from(FALLBACK_DIRECTORY)))
        .expect("extraction run intake should succeed")
}

/// Prepares a run that names its inputs, with a resolver that panics if asked.
///
/// Named-input tests never need the fallback directory; [`no_fallback_directory`]
/// makes a regression there loud.
fn prepare_named<'a>(args: impl IntoIterator<Item = &'a str>) -> PreparedExtractionRun {
    let args = Args::try_parse_from(args).expect("test args should parse");
    prepare(args, no_fallback_directory).expect("extraction run intake should succeed")
}

/// Builds a valid Conversion policy for test expectations.
fn conversion_policy(
    target: ConversionTarget,
    quality: Option<u8>,
    lossless: bool,
) -> ConversionPolicy {
    ConversionPolicy::try_from(ConversionRequest {
        target,
        quality,
        lossless,
    })
    .expect("test conversion request should be valid")
}

/// Asserts that `args` fail at parse time with the exact `clap` error kind and
/// usage exit status 2, returning the error for callers that also inspect its
/// rendered wording.
#[track_caller]
fn assert_parse_rejection(args: &[&str], expected_kind: clap::error::ErrorKind) -> clap::Error {
    let error = Args::try_parse_from(args).expect_err("invalid arguments should not parse");
    assert_eq!(error.kind(), expected_kind, "{args:?}");
    assert_eq!(error.exit_code(), 2, "{args:?}");
    error
}

/// Expected [`ExtractionRunRequest`] starting from the no-flags defaults for one or
/// more inputs.
///
/// The request is compared whole, so a test proves both that the flags it passes
/// reach their intended fields and that every other field stays at its default.
struct ExpectedRequest {
    inputs: Vec<PathBuf>,
    recursive: bool,
    output: Option<PathBuf>,
    epub_filter: EpubFilter,
    keep_duplicate_epubs: bool,
    epub_cover_policy: Option<EpubCoverPolicy>,
    image_write_policy: ImageWritePolicy,
}

impl ExpectedRequest {
    /// Starts from the no-flags request for `inputs`.
    fn for_inputs<const N: usize>(inputs: [&str; N]) -> Self {
        Self {
            inputs: inputs.into_iter().map(PathBuf::from).collect(),
            recursive: false,
            output: None,
            epub_filter: EpubFilter::default(),
            keep_duplicate_epubs: false,
            epub_cover_policy: None,
            image_write_policy: accepting_formats(ImageFormat::all_set()),
        }
    }

    /// Starts from the no-flags request for a single `book.epub` input.
    fn for_book() -> Self {
        Self::for_inputs(["book.epub"])
    }

    /// Expects recursive directory traversal.
    fn recursive(mut self) -> Self {
        self.recursive = true;
        self
    }

    /// Expects the given output directory.
    fn output(mut self, path: &str) -> Self {
        self.output = Some(PathBuf::from(path));
        self
    }

    /// Expects the given EPUB filter.
    fn epub_filter(mut self, epub_filter: EpubFilter) -> Self {
        self.epub_filter = epub_filter;
        self
    }

    /// Expects duplicate EPUBs to be kept.
    fn keep_duplicate_epubs(mut self) -> Self {
        self.keep_duplicate_epubs = true;
        self
    }

    /// Expects the given EPUB cover policy.
    fn epub_cover_policy(mut self, epub_cover_policy: EpubCoverPolicy) -> Self {
        self.epub_cover_policy = Some(epub_cover_policy);
        self
    }

    /// Expects the given Image write policy.
    fn image_write_policy(mut self, image_write_policy: ImageWritePolicy) -> Self {
        self.image_write_policy = image_write_policy;
        self
    }

    /// Finalizes the expected [`ExtractionRunRequest`].
    fn build(self) -> ExtractionRunRequest {
        ExtractionRunRequest::new(
            self.inputs,
            self.recursive,
            self.output,
            self.epub_filter,
            self.keep_duplicate_epubs,
            self.epub_cover_policy,
            self.image_write_policy,
        )
    }
}

/// The Image write policy of a run passing no conversion or GIF flags.
fn accepting_formats(allowed_formats: HashSet<ImageFormat>) -> ImageWritePolicy {
    ImageWritePolicy::new(allowed_formats, None, None)
}

#[test]
fn combines_positional_and_named_inputs() {
    let prepared = prepare_named([
        "test",
        "first.docx",
        "--input",
        "second.docx",
        "--output",
        "output",
    ]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_inputs(["first.docx", "second.docx"])
            .output("output")
            .build()
    );
}

#[test]
fn named_input_accepts_multiple_paths() {
    let prepared = prepare_named(["test", "--input", "first.docx", "second.docx"]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_inputs(["first.docx", "second.docx"]).build()
    );
}

#[test]
fn defaults_to_current_directory_when_inputs_are_empty() {
    let prepared = prepare_from(["test"]);

    assert_eq!(
        prepared.defaulted_input,
        Some(PathBuf::from(FALLBACK_DIRECTORY))
    );
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_inputs([FALLBACK_DIRECTORY]).build()
    );
}

#[test]
fn recursive_reaches_the_extraction_run_request() {
    let prepared = prepare_named(["test", "book.epub", "--recursive"]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book().recursive().build()
    );
}

#[test]
fn keep_duplicates_reaches_the_extraction_run_request() {
    let prepared = prepare_named(["test", "book.epub", "--keep-duplicates"]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book().keep_duplicate_epubs().build()
    );
}

/// Verifies an unresolvable fallback directory preserves its underlying `io::Error`.
#[test]
fn reports_an_unresolvable_fallback_directory() {
    let args = Args::try_parse_from(["test"]).expect("test args should parse");

    let error = match prepare(args, || {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "working directory was removed",
        ))
    }) {
        Ok(_) => panic!("an unresolvable fallback directory should fail intake"),
        Err(error) => error,
    };

    let io_error = error
        .downcast_ref::<io::Error>()
        .expect("fallback directory failure should preserve io::Error");
    assert_eq!(io_error.kind(), io::ErrorKind::NotFound);
    assert_eq!(io_error.to_string(), "working directory was removed");
}

/// Verifies a run that names its input never asks for the fallback directory.
///
/// Every named-input test already passes a resolver that panics when called; this
/// one states the rule outright, and counts rather than panics so that a failure
/// reads as the rule it breaks.
#[test]
fn named_inputs_never_resolve_the_fallback_directory() {
    let args = Args::try_parse_from(["test", "book.epub"]).expect("test args should parse");
    let resolutions = Cell::new(0);

    let prepared = prepare(args, || {
        resolutions.set(resolutions.get() + 1);
        Ok(PathBuf::from(FALLBACK_DIRECTORY))
    })
    .expect("extraction run intake should succeed");

    assert_eq!(resolutions.get(), 0);
    assert!(prepared.defaulted_input.is_none());
}

/// Verifies recognized tokens, aliases included, become exactly the requested formats.
///
/// Spelling is [`ImageFormat::from_user_format`]'s subject; this pins only that the
/// parser hands its answer through, so `jpeg` and `JPG` both mean JPEG and a run
/// requesting two formats accepts those two and no others.
#[test]
fn parses_requested_formats_including_aliases() {
    let prepared = prepare_named(["test", "book.epub", "--formats", "png,jpeg,JPG"]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .image_write_policy(accepting_formats(HashSet::from([
                ImageFormat::Png,
                ImageFormat::Jpg,
            ])))
            .build()
    );
}

/// Verifies `--formats` placed before the input takes only its own value.
///
/// An open-ended value count once made `-f png,jpg file.docx` read the document
/// path as a third format token, leaving no input and retargeting the run at the
/// current directory.
#[test]
fn formats_before_the_input_leaves_the_input_positional() {
    for flag in ["-f", "--formats"] {
        let prepared = prepare_named(["test", flag, "png,jpg", "file.docx"]);

        assert!(
            prepared.defaulted_input.is_none(),
            "{flag} should leave the document path positional instead of falling back"
        );
        assert_eq!(
            prepared.request,
            ExpectedRequest::for_inputs(["file.docx"])
                .image_write_policy(accepting_formats(HashSet::from([
                    ImageFormat::Png,
                    ImageFormat::Jpg,
                ])))
                .build(),
            "{flag} should take exactly one comma-separated value"
        );
    }
}

/// Verifies repeating `--formats` accumulates rather than replaces.
#[test]
fn repeated_formats_flags_accumulate() {
    let prepared = prepare_named(["test", "-f", "png", "--formats", "jpg,gif", "book.epub"]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .image_write_policy(accepting_formats(HashSet::from([
                ImageFormat::Png,
                ImageFormat::Jpg,
                ImageFormat::Gif,
            ])))
            .build()
    );
}

/// Verifies `--formats` with no value is a parse error rather than an empty filter.
///
/// An empty argument counts as no value too: a filter accepting nothing would write
/// nothing, and one accepting everything would ignore the flag.
#[test]
fn formats_requires_a_value() {
    for args in [&["test", "--formats"][..], &["test", "--formats", ""][..]] {
        assert_parse_rejection(args, clap::error::ErrorKind::InvalidValue);
    }
}

/// Verifies an unrecognized token is a usage error that names it and lists the formats.
///
/// It used to be ignored with a warning, and when nothing else was recognized the
/// run widened to every format, the opposite of a filter. See ADR-0027.
#[test]
fn rejects_an_unrecognized_format_at_parse_time() {
    let error = assert_parse_rejection(
        &["test", "book.epub", "--formats", "pgn"],
        clap::error::ErrorKind::InvalidValue,
    );

    let rendered = error.to_string();
    assert!(
        rendered.contains("invalid value 'pgn' for '--formats <FORMATS>'"),
        "the error should name the token and the flag:\n{rendered}"
    );
    assert!(
        rendered.contains("[possible values: jpg, png, gif, bmp, tiff, svg, wmf, emf, webp, ico]"),
        "the error should list every canonical format name:\n{rendered}"
    );
}

/// Verifies one bad token rejects the whole flag, even beside recognized ones.
///
/// Dropping only the bad token would quietly run a narrower filter than the one
/// typed, which is still a run the user did not ask for.
#[test]
fn rejects_an_unrecognized_format_among_recognized_ones() {
    for value in ["png,pgn,jpg", "png,"] {
        assert_parse_rejection(
            &["test", "book.epub", "--formats", value],
            clap::error::ErrorKind::InvalidValue,
        );
    }
}

#[test]
fn gif_only_builds_a_gif_only_policy() {
    let prepared = prepare_named(["test", "book.epub", "--gif-only"]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .image_write_policy(accepting_formats(HashSet::from([ImageFormat::Gif])))
            .build()
    );
}

/// Verifies `--gif-only` with `--formats` is a usage error, in either order and spelling.
///
/// `--gif-only` used to override the format list without notice, so `-g -f png` ran a
/// GIF-only extraction that wrote nothing. Even `-f gif` is refused: it asks for what
/// `-g` already does, and allowing only the agreeing pair would make the rule depend
/// on the list's contents.
#[test]
fn gif_only_conflicts_with_formats() {
    for args in [
        ["test", "book.epub", "--gif-only", "--formats", "png"],
        ["test", "book.epub", "-f", "png,jpg", "-g"],
        ["test", "book.epub", "-g", "-f", "gif"],
    ] {
        assert_parse_rejection(&args, clap::error::ErrorKind::ArgumentConflict);
    }
}

/// Verifies `--convert` alone builds each target's Conversion policy with no overrides.
///
/// What each policy's defaults are is Conversion policy's own subject; this pins
/// only that intake passes no quality or lossless setting the user did not ask for.
#[test]
fn builds_default_conversion_policy() {
    for (spelling, target) in [
        ("jpg", ConversionTarget::Jpg),
        ("png", ConversionTarget::Png),
        ("webp", ConversionTarget::Webp),
    ] {
        let prepared = prepare_named(["test", "book.epub", "--convert", spelling]);
        let conversion = conversion_policy(target, None, false);

        assert!(prepared.defaulted_input.is_none(), "--convert {spelling}");
        assert_eq!(
            prepared.request,
            ExpectedRequest::for_book()
                .image_write_policy(ImageWritePolicy::new(
                    ImageFormat::all_set(),
                    Some(conversion),
                    None,
                ))
                .build(),
            "--convert {spelling}"
        );
    }
}

/// Verifies explicit `--quality` overrides, including the 1 and 100 bounds, reach
/// Conversion policy for lossy targets.
#[test]
fn quality_override_reaches_conversion_policy() {
    for (spelling, target, quality_arg, quality) in [
        ("jpg", ConversionTarget::Jpg, "1", 1),
        ("jpg", ConversionTarget::Jpg, "90", 90),
        ("jpg", ConversionTarget::Jpg, "100", 100),
        ("webp", ConversionTarget::Webp, "90", 90),
    ] {
        let prepared = prepare_named([
            "test",
            "book.epub",
            "--convert",
            spelling,
            "--quality",
            quality_arg,
        ]);
        let conversion = conversion_policy(target, Some(quality), false);

        assert!(
            prepared.defaulted_input.is_none(),
            "--convert {spelling} --quality {quality_arg}"
        );
        assert_eq!(
            prepared.request,
            ExpectedRequest::for_book()
                .image_write_policy(ImageWritePolicy::new(
                    ImageFormat::all_set(),
                    Some(conversion),
                    None,
                ))
                .build(),
            "--convert {spelling} --quality {quality_arg}"
        );
    }
}

/// Verifies `--lossless` with `--convert webp` builds the lossless WebP Conversion policy.
#[test]
fn lossless_webp_reaches_conversion_policy() {
    let prepared = prepare_named(["test", "book.epub", "--convert", "webp", "--lossless"]);
    let conversion = conversion_policy(ConversionTarget::Webp, None, true);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .image_write_policy(ImageWritePolicy::new(
                ImageFormat::all_set(),
                Some(conversion),
                None,
            ))
            .build()
    );
}

/// Verifies `--quality` values outside `1..=100` are rejected at parse time.
#[test]
fn rejects_out_of_range_quality_at_parse_time() {
    for quality in ["0", "101"] {
        assert_parse_rejection(
            &["test", "--convert", "jpg", "--quality", quality],
            clap::error::ErrorKind::ValueValidation,
        );
    }
}

/// Verifies flags that depend on another flag are rejected at parse time when passed alone.
#[test]
fn rejects_flags_missing_their_required_companion_at_parse_time() {
    let cases: &[&[&str]] = &[
        &["test", "--quality", "90"],
        &["test", "--lossless"],
        &["test", "--cover-fallback"],
    ];

    for args in cases {
        assert_parse_rejection(args, clap::error::ErrorKind::MissingRequiredArgument);
    }
}

/// Verifies mutually exclusive conversion and GIF flags are rejected at parse time.
#[test]
fn rejects_conflicting_conversion_and_gif_flags_at_parse_time() {
    let cases: &[&[&str]] = &[
        &["test", "--convert", "jpg", "--gif-only"],
        &["test", "--gif-only", "--convert", "jpg"],
        &["test", "--convert", "webp", "--lossless", "--quality", "90"],
        &["test", "--convert", "webp", "--quality", "90", "--lossless"],
    ];

    for args in cases {
        assert_parse_rejection(args, clap::error::ErrorKind::ArgumentConflict);
    }
}

#[test]
fn cover_only_builds_the_cover_only_policy() {
    let prepared = prepare_named(["test", "book.epub", "--cover-only"]);

    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .epub_cover_policy(EpubCoverPolicy::CoverOnly)
            .build()
    );
}

#[test]
fn cover_fallback_builds_the_cover_then_normal_images_policy() {
    let prepared = prepare_named(["test", "book.epub", "--cover-only", "--cover-fallback"]);

    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .epub_cover_policy(EpubCoverPolicy::CoverThenNormalImages)
            .build()
    );
}

#[test]
fn title_and_author_reach_the_epub_filter() {
    let prepared = prepare_named([
        "test",
        "book.epub",
        "--title",
        "Magic",
        "--author",
        "Tester",
    ]);

    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .epub_filter(EpubFilter {
                title: Some("Magic".to_string()),
                author: Some("Tester".to_string()),
            })
            .build()
    );
}

#[test]
fn gif_output_reaches_the_image_write_policy() {
    let prepared = prepare_named(["test", "book.epub", "--gif-output", "gifs"]);

    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .image_write_policy(ImageWritePolicy::new(
                ImageFormat::all_set(),
                None,
                Some(PathBuf::from("gifs")),
            ))
            .build()
    );
}

#[test]
fn gif_only_and_gif_output_compose_in_image_write_policy() {
    let prepared = prepare_named(["test", "book.epub", "--gif-only", "--gif-output", "gifs"]);

    assert!(prepared.defaulted_input.is_none());
    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .image_write_policy(ImageWritePolicy::new(
                HashSet::from([ImageFormat::Gif]),
                None,
                Some(PathBuf::from("gifs")),
            ))
            .build()
    );
}

/// Verifies every short flag produces the same Extraction run request as its long form.
///
/// Covers all ten short flags (`-i`, `-o`, `-r`, `-f`, `-c`, `-C`, `-q`, `-L`, `-g`, `-G`)
/// across three non-conflicting combinations so short-flag bindings stay pinned through
/// `prepare` without duplicating every long-flag request test.
#[test]
fn short_flags_match_their_long_forms() {
    let pairs: &[(&[&str], &[&str])] = &[
        (
            &[
                "test",
                "-i",
                "first.docx",
                "second.docx",
                "-o",
                "out",
                "-r",
                "-f",
                "png,jpg",
                "-c",
                "-C",
                "jpg",
                "-q",
                "90",
                "-G",
                "gifs",
            ],
            &[
                "test",
                "--input",
                "first.docx",
                "second.docx",
                "--output",
                "out",
                "--recursive",
                "--formats",
                "png,jpg",
                "--cover-only",
                "--convert",
                "jpg",
                "--quality",
                "90",
                "--gif-output",
                "gifs",
            ],
        ),
        (
            &["test", "-i", "book.epub", "-C", "webp", "-L"],
            &[
                "test",
                "--input",
                "book.epub",
                "--convert",
                "webp",
                "--lossless",
            ],
        ),
        (
            &["test", "-i", "book.epub", "-g", "-G", "gifs"],
            &[
                "test",
                "--input",
                "book.epub",
                "--gif-only",
                "--gif-output",
                "gifs",
            ],
        ),
    ];

    for (short, long) in pairs {
        let short_prepared = prepare_named(short.iter().copied());
        let long_prepared = prepare_named(long.iter().copied());

        assert!(short_prepared.defaulted_input.is_none(), "{short:?}");
        assert!(long_prepared.defaulted_input.is_none(), "{long:?}");
        assert_eq!(
            short_prepared.request, long_prepared.request,
            "short flags {short:?} should match long flags {long:?}"
        );
    }
}

#[test]
fn max_image_size_reaches_the_image_write_policy() {
    let prepared = prepare_named(["test", "book.epub", "--max-image-size", "64M"]);

    assert_eq!(
        prepared.request,
        ExpectedRequest::for_book()
            .image_write_policy(
                ImageWritePolicy::new(ImageFormat::all_set(), None, None)
                    .with_image_size_limit("67108864".parse().expect("test limit should parse")),
            )
            .build()
    );
}

/// Verifies an unset flag leaves the policy at the 256 MiB default, and that
/// `--help` prints that default from the same value.
#[test]
fn max_image_size_defaults_to_256_mebibytes() {
    let prepared = prepare_named(["test", "book.epub"]);
    let explicit = prepare_named(["test", "book.epub", "--max-image-size", "256M"]);

    assert_eq!(prepared.request, explicit.request);
    let help = Args::command().render_long_help().to_string();
    assert!(
        help.contains("[default: 256M]"),
        "--help should print the default limit:\n{help}"
    );
}

/// Verifies a limit that cannot be one is a usage error before anything runs.
///
/// Zero would skip every image, `MB` would be read as binary when it says decimal,
/// and an overflow names no size at all; each is refused at parse time, as an
/// unrecognized format name is (ADR-0027).
#[test]
fn rejects_an_unusable_max_image_size_at_parse_time() {
    for value in ["0", "256MB", "1.5G", "big", "99999999999G"] {
        let error = assert_parse_rejection(
            &["test", "book.epub", "--max-image-size", value],
            clap::error::ErrorKind::ValueValidation,
        );
        let rendered = error.to_string();
        assert!(
            rendered.contains(&format!(
                "invalid value '{value}' for '--max-image-size <SIZE>'"
            )),
            "the error should name the value and the flag:\n{rendered}"
        );
    }
}

#[test]
fn test_quality_with_png_error() {
    let args = Args::try_parse_from(["test", "--convert", "png", "--quality", "90"]).unwrap();
    let err_msg = prepare(args, no_fallback_directory)
        .err()
        .expect("PNG quality should fail semantic intake")
        .to_string();
    assert!(
        err_msg.contains("--quality cannot be used with --convert png"),
        "Error was: {}",
        err_msg
    );
}

#[test]
fn test_lossless_with_jpg_error() {
    let args = Args::try_parse_from(["test", "--convert", "jpg", "--lossless"]).unwrap();
    let err_msg = prepare(args, no_fallback_directory)
        .err()
        .expect("JPEG lossless should fail semantic intake")
        .to_string();
    assert!(
        err_msg.contains("--lossless can only be used with --convert webp"),
        "Error was: {}",
        err_msg
    );
}

#[test]
fn test_lossless_with_png_error() {
    let args = Args::try_parse_from(["test", "--convert", "png", "--lossless"]).unwrap();
    let err_msg = prepare(args, no_fallback_directory)
        .err()
        .expect("PNG lossless should fail semantic intake")
        .to_string();
    assert!(
        err_msg.contains("--lossless can only be used with --convert webp"),
        "Error was: {}",
        err_msg
    );
}

/// Verifies every flag the intake error wording names is a flag `Args` defines.
///
/// A renamed field or `long` override would otherwise leave this wording naming
/// a flag that no longer exists, with nothing failing to compile. This formats
/// all four Conversion policy arms -- including the two `clap` pre-empts on the
/// command line -- and resolves every `--name` it finds, plus the value that
/// follows a flag with a closed set of values, against the command definition
/// itself.
#[test]
fn intake_error_wording_names_only_flags_args_defines() {
    let verifier = CliFlagVerifier::for_args();
    let errors = [
        ConversionPolicyError::QualityOutOfRange { quality: 0 },
        ConversionPolicyError::QualityUnsupportedForPng,
        ConversionPolicyError::LosslessUnsupportedForTarget {
            target: ConversionTarget::Jpg,
        },
        ConversionPolicyError::LosslessConflictsWithQuality,
    ];

    for error in errors {
        let message = format_conversion_policy_error(error).to_string();
        verifier.assert_names_valid_flags(&message);
    }
}

/// Verifies `Args` passes `clap`'s consistency checks and every `--flag` mentioned in
/// authored command and argument help prose is a flag `Args` defines.
///
/// Generated usage placeholders (such as `[OPTIONS]` or `--formats <FORMATS>`) are
/// excluded because `clap` derives them directly from the argument definitions; only
/// authored descriptions can drift out of sync when a flag is renamed or removed.
#[test]
fn args_help_prose_names_only_flags_args_defines() {
    Args::command().debug_assert();

    let command = Args::command();
    let verifier = CliFlagVerifier::for_args();
    let mut verified_flags = 0;

    for text in [
        command.get_about(),
        command.get_long_about(),
        command.get_before_help(),
        command.get_before_long_help(),
        command.get_after_help(),
        command.get_after_long_help(),
    ]
    .into_iter()
    .flatten()
    {
        verified_flags += verifier.assert_valid_flags(&text.to_string());
    }

    let mut cover_fallback_flags = 0;
    for argument in command.get_arguments() {
        let mut argument_flags = 0;
        for text in [argument.get_help(), argument.get_long_help()]
            .into_iter()
            .flatten()
        {
            argument_flags += verifier.assert_valid_flags(&text.to_string());
        }
        if argument.get_long() == Some("cover-fallback") {
            cover_fallback_flags += argument_flags;
        }
        verified_flags += argument_flags;
    }

    assert!(
        cover_fallback_flags > 0,
        "--cover-fallback help prose should name at least one CLI flag (such as --cover-only)"
    );
    assert!(
        verified_flags > 0,
        "authored Args help prose should name at least one CLI flag to verify"
    );
}
