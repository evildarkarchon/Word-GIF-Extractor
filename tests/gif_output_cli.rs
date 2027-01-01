//! End-to-end `--gif-output` CLI behaviour across `run_cli` (ADR-0041).
//!
//! Closes the end-to-end GIF destination check left out of scope by ADR-0018 by
//! pinning all three user-visible contracts across ADR-0003's four-item external
//! library interface: plain routing with shared document ordinals and summary,
//! routing both still and animated GIFs unconverted ahead of Conversion policy,
//! and leaving the GIF destination uncreated while omitting the routing clause
//! when a run emits no GIFs.

mod support;

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use word_image_extractor::Capture;

use support::{
    MINIMAL_PNG, TempTestPath, animated_gif, run_captured, sorted_file_names, temp_test_dir,
    test_jpeg, write_docx,
};

/// Output directory, GIF destination, and captured streams from one `--gif-output` CLI run.
///
/// Owns the [`TempTestPath`] guard so the temporary workspace stays on disk until the
/// test returns.
struct GifOutputRun {
    _temp_dir: TempTestPath,
    output_dir: PathBuf,
    gif_dir: PathBuf,
    capture: Capture,
}

/// Writes `sample.docx` under a fresh temporary directory, runs the CLI with
/// `--output`, `--gif-output`, and any `extra` flags, and asserts the run succeeds.
#[track_caller]
fn run_with_gif_output(case: &str, entries: &[(&str, &[u8])], extra: &[&str]) -> GifOutputRun {
    let temp_dir = temp_test_dir("gif-output", case);
    let output_dir = temp_dir.join("output");
    let gif_dir = temp_dir.join("gifs");
    fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
    let input_path = temp_dir.join("sample.docx");
    write_docx(&input_path, entries);

    let input = input_path.to_string_lossy();
    let output = output_dir.to_string_lossy();
    let gif_output = gif_dir.to_string_lossy();
    let mut arguments = vec![
        input.as_ref(),
        "--output",
        output.as_ref(),
        "--gif-output",
        gif_output.as_ref(),
    ];
    arguments.extend_from_slice(extra);

    let (result, capture) = run_captured(&arguments);
    assert_eq!(
        result.expect("intake should accept --output with --gif-output"),
        ExitCode::SUCCESS
    );

    GifOutputRun {
        _temp_dir: temp_dir,
        output_dir,
        gif_dir,
        capture,
    }
}

/// Verifies `--gif-output` routes GIFs in their original bytes while sharing
/// document-wide ordinals with non-GIF images and printing the routing summary.
#[test]
fn gif_output_routes_gifs_with_shared_document_ordinals_and_summary() {
    let gif = animated_gif(1);
    let run = run_with_gif_output(
        "plain-routing",
        &[
            ("word/media/image1.png", MINIMAL_PNG),
            ("word/media/image2.gif", &gif),
        ],
        &[],
    );

    assert_eq!(run.capture.stderr(), "", "unexpected standard error");
    assert_eq!(sorted_file_names(&run.output_dir), ["sample_1.png"]);
    assert_eq!(
        fs::read(run.output_dir.join("sample_1.png")).expect("emitted PNG should be readable"),
        MINIMAL_PNG
    );
    assert_eq!(sorted_file_names(&run.gif_dir), ["sample_2.gif"]);
    assert_eq!(
        fs::read(run.gif_dir.join("sample_2.gif")).expect("routed GIF should be readable"),
        gif
    );
    assert_eq!(
        run.capture.stdout().lines().collect::<Vec<_>>(),
        [format!(
            "Extracted 2 image(s), routed 1 GIF(s) to {} from 1 document(s)",
            run.gif_dir.display()
        )]
    );
}

/// Verifies `--gif-output` paired with `--convert png` routes both still and
/// animated GIFs in their original bytes ahead of conversion with zero warnings.
#[test]
fn gif_output_routes_still_and_animated_gifs_unconverted_ahead_of_conversion() {
    let jpeg = test_jpeg();
    let still_gif = animated_gif(1);
    let animated = animated_gif(3);
    let run = run_with_gif_output(
        "routing-before-conversion",
        &[
            ("word/media/image1.jpg", &jpeg),
            ("word/media/image2.gif", &still_gif),
            ("word/media/image3.gif", &animated),
        ],
        &["--convert", "png"],
    );

    // Routing happens before conversion is considered (ADR-0034), so neither the
    // still GIF nor the animated GIF triggers conversion or an animated-GIF warning.
    assert_eq!(run.capture.stderr(), "", "unexpected standard error");
    assert_eq!(sorted_file_names(&run.output_dir), ["sample_1.png"]);
    let converted =
        fs::read(run.output_dir.join("sample_1.png")).expect("converted PNG should be readable");
    assert_ne!(converted, jpeg);
    assert_eq!(
        image::guess_format(&converted)
            .expect("converted output should have a recognizable image header"),
        image::ImageFormat::Png
    );
    image::load_from_memory(&converted).expect("converted PNG should be decodable");
    assert_eq!(
        sorted_file_names(&run.gif_dir),
        ["sample_2.gif", "sample_3.gif"]
    );
    assert_eq!(
        fs::read(run.gif_dir.join("sample_2.gif")).expect("routed still GIF should be readable"),
        still_gif
    );
    assert_eq!(
        fs::read(run.gif_dir.join("sample_3.gif")).expect("routed animated GIF should be readable"),
        animated
    );
    assert_eq!(
        run.capture.stdout().lines().collect::<Vec<_>>(),
        [format!(
            "Extracted 3 image(s), converted 1, skipped 0, routed 2 GIF(s) to {} from 1 document(s)",
            run.gif_dir.display()
        )]
    );
}

/// Verifies a run emitting no GIFs leaves the `--gif-output` directory uncreated
/// on disk and omits the GIF-routing clause from standard output.
#[test]
fn gif_output_leaves_destination_uncreated_and_omits_routing_summary_without_gifs() {
    let run = run_with_gif_output("zero-gifs", &[("word/media/image1.png", MINIMAL_PNG)], &[]);

    assert_eq!(run.capture.stderr(), "", "unexpected standard error");
    assert_eq!(sorted_file_names(&run.output_dir), ["sample.png"]);
    assert_eq!(
        fs::read(run.output_dir.join("sample.png")).expect("emitted PNG should be readable"),
        MINIMAL_PNG
    );
    assert!(
        !run.gif_dir.exists(),
        "GIF destination directory should not be created when no GIFs are routed"
    );
    assert_eq!(
        run.capture.stdout().lines().collect::<Vec<_>>(),
        ["Extracted 1 image(s) from 1 document(s)"]
    );
}
