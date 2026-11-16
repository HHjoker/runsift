use std::fs;
use std::process::{Command, Output};

use serde_json::Value;

mod support;

fn runsift(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_runsift"))
        .args(args)
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A bundle whose log existed before the run and grew by one line during it,
/// which is where absolute source offsets and artifact-local offsets diverge.
fn bundle_with_appended_log(label: &str) -> (std::path::PathBuf, String) {
    let directory = support::temp_directory(label);
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("app.log");
    fs::write(&log, "preexisting line\n").unwrap();
    let script = format!(
        "printf '[2026-08-02T10:00:00Z] [error] record length 18 is invalid\\n' >> '{}'",
        log.display()
    );
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_cite",
        "--log",
        log.to_str().unwrap(),
        "--",
        "sh",
        "-c",
        &script,
    ]);
    assert!(output.status.success(), "{}", text(&output));
    let bundle = directory.join("run_cite");
    (bundle, "run_cite".to_owned())
}

#[test]
fn cites_the_source_bytes_of_a_log_event_at_its_original_offset() {
    let (bundle, _) = bundle_with_appended_log("cite-event");
    let events = fs::read_to_string(bundle.join("events.jsonl")).unwrap();
    let event: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
    let event_id = event["event_id"].as_str().unwrap().to_owned();

    let output = runsift(&["cite", bundle.to_str().unwrap(), &event_id]);
    let cite = text(&output);

    assert!(output.status.success(), "{cite}");
    assert!(cite.contains("kind: event"));
    assert!(cite.contains("record length 18 is invalid"));
    // The artifact only holds the appended bytes: if the segment base were
    // ignored, this pre-existing line would leak into the window instead.
    assert!(!cite.contains("preexisting line"));

    let json = runsift(&["cite", bundle.to_str().unwrap(), &event_id, "--json"]);
    assert!(json.status.success());
    let cited: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(cited["kind"], "event");
    assert_eq!(
        cited["content"].as_str().unwrap().trim(),
        "[2026-08-02T10:00:00Z] [error] record length 18 is invalid"
    );
    assert!(cited["byte_start"].as_u64().unwrap() >= 17);

    let _ = fs::remove_dir_all(bundle.parent().unwrap());
}

#[test]
fn cites_a_pattern_and_a_run() {
    let (bundle, run_id) = bundle_with_appended_log("cite-pattern");

    let patterns: Value =
        serde_json::from_str(&fs::read_to_string(bundle.join("patterns.json")).unwrap()).unwrap();
    let pattern_id = patterns[0]["pattern_id"].as_str().unwrap().to_owned();
    let pattern = text(&runsift(&["cite", bundle.to_str().unwrap(), &pattern_id]));
    assert!(pattern.contains("kind: event_pattern"));
    assert!(pattern.contains("record length <num> is invalid"));

    let run = text(&runsift(&["cite", bundle.to_str().unwrap(), &run_id]));
    assert!(run.contains("kind: run"));
    assert!(run.contains("command: sh"));
    assert!(run.contains("success: true"));

    let _ = fs::remove_dir_all(bundle.parent().unwrap());
}

#[test]
fn unknown_evidence_ids_explain_where_ids_come_from() {
    let (bundle, _) = bundle_with_appended_log("cite-missing");
    let output = runsift(&["cite", bundle.to_str().unwrap(), "evt_deadbeef"]);

    assert_eq!(output.status.code(), Some(70));
    let message = text(&output);
    assert!(message.contains("evt_deadbeef"));
    assert!(message.contains("events.jsonl"));
    assert!(message.contains("manifest.json"));

    let _ = fs::remove_dir_all(bundle.parent().unwrap());
}
