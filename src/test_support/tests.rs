//! Tests for the shared test fixtures whose behaviour other tests rely on.

use super::*;

use std::panic::{self, AssertUnwindSafe};

/// Verifies a passing test's directory is removed with everything in it.
#[test]
fn temp_test_path_removes_a_populated_directory_when_dropped() {
    let temp_dir = temp_test_dir("test-support", "removes-directory");
    let path = temp_dir.to_path_buf();
    fs::create_dir_all(temp_dir.join("nested")).expect("nested directory should be creatable");
    fs::write(temp_dir.join("nested").join("file.bin"), b"payload")
        .expect("nested file should be writable");

    drop(temp_dir);

    assert!(
        !path.exists(),
        "a passing test's directory should be removed"
    );
}

/// Verifies a passing test's single file is removed.
#[test]
fn temp_test_path_removes_a_file_when_dropped() {
    let temp_epub = temp_epub_path("test-support", "removes-file");
    let path = temp_epub.to_path_buf();
    fs::write(&temp_epub, b"not an epub").expect("temporary file should be writable");

    drop(temp_epub);

    assert!(!path.exists(), "a passing test's file should be removed");
}

/// Verifies a path nothing was created at drops without complaint.
#[test]
fn temp_test_path_accepts_a_path_that_was_never_created() {
    let temp_dir = temp_test_dir("test-support", "never-created");
    assert!(!temp_dir.exists());

    drop(temp_dir);
}

/// Verifies a failing test keeps what it left behind for inspection.
///
/// The panic is caught so this test can look afterwards; the guard sees the same
/// unwinding a failing assertion would cause. The kept directory is removed by
/// hand at the end, since keeping it is the behaviour under test.
#[test]
fn temp_test_path_keeps_the_directory_of_a_failing_test() {
    let temp_dir = temp_test_dir("test-support", "keeps-on-failure");
    let path = temp_dir.to_path_buf();
    fs::create_dir_all(&temp_dir).expect("temporary directory should be creatable");

    let unwound = panic::catch_unwind(AssertUnwindSafe(move || {
        let _held = temp_dir;
        panic!("a failing assertion inside the test");
    }));

    assert!(unwound.is_err());
    assert!(path.exists(), "a failing test's directory should be kept");
    fs::remove_dir_all(&path).expect("kept directory should be removable by hand");
}

/// Verifies sweep mode accepts valid flags and closed values wrapped in prose punctuation,
/// and permits text that names no flags at all.
#[test]
fn cli_flag_verifier_accepts_punctuation_wrapped_valid_flags_and_values() {
    let verifier = CliFlagVerifier::for_args();

    assert_eq!(
        verifier.assert_valid_flags(
            "plain message with -c short flag, my--file.epub, and ..--cover-only"
        ),
        0
    );
    assert_eq!(
        verifier.assert_valid_flags(
            "Hints: (requires --cover-only), [--keep-duplicates], \"--max-image-size\", '--lossless'. `--recursive`; --gif-only:"
        ),
        6
    );
    assert_eq!(
        verifier.assert_valid_flags(
            "Use (--convert png), '--convert webp.', --convert=jpg, --formats=png,jpg, --formats png,jpg, or --max-image-size=512."
        ),
        6
    );
}

/// Runs `action`, asserting it panics and returning its panic message.
fn assert_panics(action: impl FnOnce(), context: &str) -> String {
    let Err(payload) = panic::catch_unwind(AssertUnwindSafe(action)) else {
        panic!("expected panic: {context}");
    };
    if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else {
        String::new()
    }
}

/// Verifies unknown or malformed `--<long>` flag names fail verification.
#[test]
fn cli_flag_verifier_rejects_unknown_long_flags() {
    let verifier = CliFlagVerifier::for_args();

    for (sample, expected_flag) in [
        ("use --no-such-flag to continue", "--no-such-flag"),
        ("(requires --renamed-cover-only)", "--renamed-cover-only"),
        ("typo --cover_only", "--cover_only"),
        ("trailing hyphen --cover-only-", "--cover-only-"),
        ("triple hyphen ---cover-only", "---cover-only"),
    ] {
        let message = assert_panics(
            || {
                verifier.assert_valid_flags(sample);
            },
            sample,
        );
        assert!(
            message.contains("which Args does not define") && message.contains(expected_flag),
            "unexpected panic for {sample:?}: {message}"
        );
    }
}

/// Verifies invalid or missing values on flags with closed possible values fail verification.
#[test]
fn cli_flag_verifier_rejects_invalid_or_missing_closed_possible_values() {
    let verifier = CliFlagVerifier::for_args();

    for (sample, expected_reason) in [
        (
            "cannot combine with --convert gif",
            "which Args does not accept",
        ),
        ("try (--convert bmp)", "which Args does not accept"),
        ("use --convert=tiff", "which Args does not accept"),
        ("leading dot --convert .png", "which Args does not accept"),
        (
            "leading dot inline --convert=.jpg",
            "which Args does not accept",
        ),
        (
            "leading comma inline --formats=,png",
            "which Args does not accept",
        ),
        ("missing value at end --convert", "without its value"),
        ("missing value in parens (--convert)", "without its value"),
        ("empty inline value --convert=", "without its value"),
        (
            "empty inline value on open-ended flag --max-image-size=",
            "without its value",
        ),
        (
            "empty inline value in parens (--quality=)",
            "without its value",
        ),
        ("invalid format --formats pgn", "which Args does not accept"),
        (
            "mixed invalid format --formats png,pgn",
            "which Args does not accept",
        ),
        (
            "switch with inline value --cover-only=yes",
            "defines it as a switch",
        ),
    ] {
        let message = assert_panics(
            || {
                verifier.assert_valid_flags(sample);
            },
            sample,
        );
        assert!(
            message.contains(expected_reason),
            "unexpected panic for {sample:?}: {message}"
        );
    }
}

/// Verifies non-vacuous mode accepts text naming at least one valid flag and rejects
/// flag-free inputs so a broken scanner cannot pass silently.
#[test]
fn cli_flag_verifier_non_vacuous_mode_rejects_flag_free_inputs() {
    let verifier = CliFlagVerifier::for_args();

    assert_eq!(
        verifier.assert_names_valid_flags("Warning: skipped (use --keep-duplicates)"),
        1
    );

    for sample in [
        "",
        "plain warning without any flag",
        "uses short flag -c only",
        "path/to/my--book.epub",
        "prose with bare -- separator",
        "..--cover-only",
    ] {
        let message = assert_panics(
            || {
                verifier.assert_names_valid_flags(sample);
            },
            sample,
        );
        assert!(
            message.contains("names no CLI flag to check"),
            "unexpected panic for {sample:?}: {message}"
        );
    }
}
