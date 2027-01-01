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
use std::process::ExitCode;

use support::{
    MINIMAL_PNG, animated_gif, run_captured, sorted_file_names, temp_test_dir, test_jpeg,
    write_docx,
};

/// Verifies `--gif-output` routes GIFs in their original bytes while sharing
/// document-wide ordinals with non-GIF images and printing the routing summary.
#[test]
fn gif_output_routes_gifs_with_shared_document_ordinals_and_summary() {
    let temp_dir = temp_test_dir("gif-output", "plain-routing");
    let output_dir = temp_dir.join("output");
    let gif_dir = temp_dir.join("gifs");
    fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
    let input_path = temp_dir.join("sample.docx");
    let gif = animated_gif(1);
    write_docx(
        &input_path,
        &[
            ("word/media/image1.png", MINIMAL_PNG),
            ("word/media/image2.gif", &gif),
        ],
    );

    let (result, capture) = run_captured(&[
        input_path.to_string_lossy().as_ref(),
        "--output",
        output_dir.to_string_lossy().as_ref(),
        "--gif-output",
        gif_dir.to_string_lossy().as_ref(),
    ]);

    assert_eq!(
        result.expect("intake should accept --output with --gif-output"),
        ExitCode::SUCCESS
    );
    assert_eq!(capture.stderr(), "", "unexpected standard error");
    assert_eq!(sorted_file_names(&output_dir), ["sample_1.png"]);
    assert_eq!(
        fs::read(output_dir.join("sample_1.png")).expect("emitted PNG should be readable"),
        MINIMAL_PNG
    );
    assert_eq!(sorted_file_names(&gif_dir), ["sample_2.gif"]);
    assert_eq!(
        fs::read(gif_dir.join("sample_2.gif")).expect("routed GIF should be readable"),
        gif
    );
    assert_eq!(
        capture.stdout().lines().collect::<Vec<_>>(),
        [format!(
            "Extracted 2 image(s), routed 1 GIF(s) to {} from 1 document(s)",
            gif_dir.display()
        )]
    );
}

/// Verifies `--gif-output` paired with `--convert png` routes both still and
/// animated GIFs in their original bytes ahead of conversion with zero warnings.
#[test]
fn gif_output_routes_still_and_animated_gifs_unconverted_ahead_of_conversion() {
    let temp_dir = temp_test_dir("gif-output", "routing-before-conversion");
    let output_dir = temp_dir.join("output");
    let gif_dir = temp_dir.join("gifs");
    fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
    let input_path = temp_dir.join("sample.docx");
    let jpeg = test_jpeg();
    let still_gif = animated_gif(1);
    let animated = animated_gif(3);
    write_docx(
        &input_path,
        &[
            ("word/media/image1.jpg", &jpeg),
            ("word/media/image2.gif", &still_gif),
            ("word/media/image3.gif", &animated),
        ],
    );

    let (result, capture) = run_captured(&[
        input_path.to_string_lossy().as_ref(),
        "--output",
        output_dir.to_string_lossy().as_ref(),
        "--gif-output",
        gif_dir.to_string_lossy().as_ref(),
        "--convert",
        "png",
    ]);

    assert_eq!(
        result.expect("intake should accept --gif-output with --convert png"),
        ExitCode::SUCCESS
    );
    // Routing happens before conversion is considered (ADR-0034), so neither the
    // still GIF nor the animated GIF triggers conversion or an animated-GIF warning.
    assert_eq!(capture.stderr(), "", "unexpected standard error");
    assert_eq!(sorted_file_names(&output_dir), ["sample_1.png"]);
    let converted =
        fs::read(output_dir.join("sample_1.png")).expect("converted PNG should be readable");
    assert_ne!(converted, jpeg);
    assert_eq!(
        image::guess_format(&converted)
            .expect("converted output should have a recognizable image header"),
        image::ImageFormat::Png
    );
    image::load_from_memory(&converted).expect("converted PNG should be decodable");
    assert_eq!(
        sorted_file_names(&gif_dir),
        ["sample_2.gif", "sample_3.gif"]
    );
    assert_eq!(
        fs::read(gif_dir.join("sample_2.gif")).expect("routed still GIF should be readable"),
        still_gif
    );
    assert_eq!(
        fs::read(gif_dir.join("sample_3.gif")).expect("routed animated GIF should be readable"),
        animated
    );
    assert_eq!(
        capture.stdout().lines().collect::<Vec<_>>(),
        [format!(
            "Extracted 3 image(s), converted 1, skipped 0, routed 2 GIF(s) to {} from 1 document(s)",
            gif_dir.display()
        )]
    );
}

/// Verifies a run emitting no GIFs leaves the `--gif-output` directory uncreated
/// on disk and omits the GIF-routing clause from standard output.
#[test]
fn gif_output_leaves_destination_uncreated_and_omits_routing_summary_without_gifs() {
    let temp_dir = temp_test_dir("gif-output", "zero-gifs");
    let output_dir = temp_dir.join("output");
    let gif_dir = temp_dir.join("gifs");
    fs::create_dir_all(&temp_dir).expect("temporary test directory should be creatable");
    let input_path = temp_dir.join("sample.docx");
    write_docx(&input_path, &[("word/media/image1.png", MINIMAL_PNG)]);

    let (result, capture) = run_captured(&[
        input_path.to_string_lossy().as_ref(),
        "--output",
        output_dir.to_string_lossy().as_ref(),
        "--gif-output",
        gif_dir.to_string_lossy().as_ref(),
    ]);

    assert_eq!(
        result.expect("intake should accept --gif-output on a document without GIFs"),
        ExitCode::SUCCESS
    );
    assert_eq!(capture.stderr(), "", "unexpected standard error");
    assert_eq!(sorted_file_names(&output_dir), ["sample.png"]);
    assert_eq!(
        fs::read(output_dir.join("sample.png")).expect("emitted PNG should be readable"),
        MINIMAL_PNG
    );
    assert!(
        !gif_dir.exists(),
        "GIF destination directory should not be created when no GIFs are routed"
    );
    assert_eq!(
        capture.stdout().lines().collect::<Vec<_>>(),
        ["Extracted 1 image(s) from 1 document(s)"]
    );
}
