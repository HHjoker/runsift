//! The documented "A17 lost 10 records" case, as three bundles.
//!
//! A batch that only counts records has no error event, so the evidence that
//! answers "did the fix work" is the stage reconciliation, not a pattern diff.
//! These tests pin all three outcomes the investigation roadmap promises:
//!
//! 1. the complete log locates the shortfall between `queued` and `confirmed`,
//! 2. deleting the confirming line reports missing evidence instead of
//!    borrowing `A170`'s count,
//! 3. comparing before and after says whether the shortfall went away, and
//!    refuses to call a bundle with missing evidence a fix.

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

fn profile() -> String {
    format!("{}/examples/batch-profile.json", env!("CARGO_MANIFEST_DIR"))
}

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}.log", env!("CARGO_MANIFEST_DIR"))
}

static IMPORT_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn import(fixture_name: &str) -> PathBuf {
    // Parallel tests can request the same timestamp, so the counter keeps every
    // bundle in its own directory.
    let nonce = IMPORT_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let directory = support::temp_directory(&format!("a17-{fixture_name}-{nonce}"));
    std::fs::create_dir_all(&directory).unwrap();
    let output = runsift(&[
        "import",
        "--case-id",
        "case",
        "--output",
        directory.to_str().unwrap(),
        &fixture(fixture_name),
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    directory.join("case")
}

fn json(args: &[&str]) -> Value {
    let output = runsift(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check_batch(bundle: &Path) -> Value {
    json(&[
        "inspect",
        bundle.to_str().unwrap(),
        "check-batch",
        "A17",
        "--profile",
        &profile(),
    ])
}

fn cite(bundle: &Path, id: &str) -> String {
    let output = runsift(&["cite", bundle.to_str().unwrap(), id]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn compare(before: &Path, after: &Path, batch: bool) -> Value {
    let mut args = vec![
        "compare",
        before.to_str().unwrap(),
        after.to_str().unwrap(),
        "--json",
    ];
    let profile = profile();
    if batch {
        args.extend(["--batch", "A17", "--profile", profile.as_str()]);
    }
    json(&args)
}

#[test]
fn the_complete_batch_locates_the_stage_that_lost_records() {
    let bundle = import("a17-complete");
    let report = check_batch(&bundle);

    assert_eq!(report["status"], "difference");
    assert_eq!(report["missing_stages"].as_array().unwrap().len(), 0);
    let difference = &report["first_difference"];
    assert_eq!(difference["from_stage"], "queued");
    assert_eq!(difference["to_stage"], "confirmed");
    assert_eq!(difference["expected"], 9800);
    assert_eq!(difference["observed"], 9790);
    assert_eq!(difference["direction"], "shortfall");
    assert_eq!(difference["difference"], 10);

    // Both sides of the difference must resolve to the original bytes: a
    // reconciliation an agent cannot cite is a claim, not evidence.
    let stages = report["stages"].as_array().unwrap();
    let queued = stages
        .iter()
        .find(|stage| stage["stage"] == "queued")
        .unwrap();
    let confirmed = stages
        .iter()
        .find(|stage| stage["stage"] == "confirmed")
        .unwrap();
    assert!(cite(&bundle, queued["event_id"].as_str().unwrap()).contains("count=9800"));
    assert!(cite(&bundle, confirmed["event_id"].as_str().unwrap()).contains("count=9790"));
}

#[test]
fn a_missing_confirmation_reports_missing_evidence_instead_of_substituting() {
    let bundle = import("a17-missing-confirmation");
    let report = check_batch(&bundle);

    assert_eq!(report["status"], "insufficient_evidence");
    assert_eq!(
        report["missing_stages"],
        serde_json::json!(["confirmed"]),
        "the reconciler must name the stage it could not observe"
    );
    assert_eq!(report["first_difference"], Value::Null);
    let confirmed = report["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|stage| stage["stage"] == "confirmed")
        .unwrap();
    assert_eq!(
        confirmed["count"],
        Value::Null,
        "A170's 9800 must not be attributed to A17"
    );
    assert_eq!(confirmed["event_id"], Value::Null);
}

#[test]
fn comparing_with_the_batch_marks_the_shortfall_resolved() {
    let before = import("a17-complete");
    let after = import("a17-fixed");
    let comparison = compare(&before, &after, true);

    assert_eq!(comparison["outcome"], "resolved");
    assert_eq!(comparison["batch"]["batch_id"], "A17");
    assert_eq!(comparison["batch"]["before_status"], "difference");
    assert_eq!(comparison["batch"]["after_status"], "balanced");
    assert_eq!(comparison["batch"]["before_difference"], 10);
    assert!(comparison["batch"].get("after_difference").is_none());
}

#[test]
fn a_fix_that_lost_the_confirming_line_is_not_reported_as_resolved() {
    let before = import("a17-complete");
    let after = import("a17-missing-confirmation");
    let comparison = compare(&before, &after, true);

    assert_eq!(
        comparison["outcome"], "indeterminate",
        "missing evidence must not be scored as a fix"
    );
    assert_eq!(comparison["batch"]["after_status"], "insufficient_evidence");
    assert_eq!(
        comparison["batch"]["after_missing_stages"],
        serde_json::json!(["confirmed"])
    );
}

#[test]
fn without_a_batch_profile_a_count_only_fix_looks_unchanged() {
    // This is the honest limitation the `--batch` flag exists for: the run has
    // no error event, so an event-only comparison cannot see the improvement.
    let before = import("a17-complete");
    let after = import("a17-fixed");
    let comparison = compare(&before, &after, false);

    assert_eq!(comparison["outcome"], "unchanged");
    assert!(comparison.get("batch").is_none());
}
