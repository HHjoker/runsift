//! Evidence selection must prefer exact bytes over summaries and must keep the
//! lines around a failure.
//!
//! These tests came out of the LogChunks evaluation
//! (`docs/logchunks-eval.zh-CN.md`): labelled failure snippets are contiguous
//! output, and a context made only of normalized templates and isolated error
//! lines does not cover them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

mod support;

fn runsift(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_runsift"))
        .args(args)
        .output()
        .unwrap()
}

fn write_log(path: &Path, lines: &[&str]) {
    fs::write(path, format!("{}\n", lines.join("\n"))).unwrap();
}

fn import(label: &str, lines: &[&str]) -> PathBuf {
    let directory = support::temp_directory(label);
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("service.log");
    write_log(&log, lines);
    let output = runsift(&[
        "import",
        "--case-id",
        "case",
        "--output",
        directory.to_str().unwrap(),
        log.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    directory.join("case")
}

/// Everything the context would put in front of a model, concatenated.
fn selected_text(bundle: &Path, budget: &str) -> String {
    let output = runsift(&[
        "context",
        bundle.to_str().unwrap(),
        "--token-budget",
        budget,
        "--force",
        "--stdout",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let context: Value = serde_json::from_slice(&output.stdout).unwrap();
    context["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|evidence| evidence["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n---\n")
}

#[test]
fn repeated_failures_are_cited_as_original_bytes_not_templates() {
    // The pattern template folds both numbers, so the template text can never
    // appear in the log. The evidence has to carry the event's own bytes.
    let bundle = import(
        "exact-pattern",
        &[
            "2026-09-01T03:03:44Z INFO started",
            "2026-09-01T03:03:45Z ERROR payment declined code=51 order_id=4821",
            "2026-09-01T03:03:46Z ERROR payment declined code=51 order_id=4822",
            "2026-09-01T03:03:47Z ERROR payment declined code=51 order_id=4823",
            "2026-09-01T03:03:48Z INFO done",
        ],
    );
    let text = selected_text(&bundle, "8000");
    assert!(
        text.contains("order_id=4821") || text.contains("order_id=4822"),
        "expected a verbatim declined line, got: {text}"
    );
    assert!(
        !text.contains("payment declined code=<num> order_id=<num>"),
        "a template is a summary, not citable evidence: {text}"
    );
}

#[test]
fn context_keeps_the_lines_just_before_the_failure() {
    let bundle = import(
        "neighbors",
        &[
            "2026-09-01T03:03:40Z INFO loading config",
            "2026-09-01T03:03:41Z INFO opening database",
            "2026-09-01T03:03:42Z INFO reading record 4819",
            "2026-09-01T03:03:43Z INFO reading record 4820",
            "2026-09-01T03:03:44Z ERROR checksum mismatch at record 4821",
            "2026-09-01T03:03:45Z ERROR parser failed",
        ],
    );
    let text = selected_text(&bundle, "8000");
    assert!(text.contains("checksum mismatch"), "{text}");
    assert!(
        text.contains("reading record 4820"),
        "the event right before the failure explains it: {text}"
    );
}

#[test]
fn failure_text_is_selected_even_when_the_log_has_no_severity_levels() {
    // CI logs frequently carry no level token at all. Severity ranking cannot
    // see those lines; the keyword signal has to carry them.
    let bundle = import(
        "no-levels",
        &[
            "make[1]: Entering directory '/build'",
            "compiling module a",
            "compiling module b",
            "gcc -o app main.o util.o",
            "make[1]: error: cannot open shared object file libfoo.so.3",
            "make[1]: Leaving directory '/build'",
        ],
    );
    let text = selected_text(&bundle, "8000");
    assert!(
        text.contains("cannot open shared object file"),
        "expected the failure line in the selection: {text}"
    );
}
