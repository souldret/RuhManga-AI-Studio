//! Generates the deterministic `add_self_f32.onnx` smoke-test fixture.
//!
//! Usage:
//! `cargo run -p ruhmanga-inference --example generate_smoke_fixture`

use std::path::PathBuf;
use std::process::ExitCode;

use ruhmanga_inference::build_add_self_f32_onnx_bytes;

fn main() -> ExitCode {
    let fixture_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("add_self_f32.onnx");

    if let Some(parent) = fixture_path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        eprintln!(
            "error: failed to create fixture directory `{}`: {err}",
            parent.display()
        );
        return ExitCode::FAILURE;
    }

    let bytes = build_add_self_f32_onnx_bytes();
    if let Err(err) = std::fs::write(&fixture_path, &bytes) {
        eprintln!(
            "error: failed to write fixture `{}`: {err}",
            fixture_path.display()
        );
        return ExitCode::FAILURE;
    }

    println!(
        "Generated {} ({} bytes)",
        fixture_path.display(),
        bytes.len()
    );
    ExitCode::SUCCESS
}
