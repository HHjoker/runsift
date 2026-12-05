use std::fs;
use std::process::{Command, Output};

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

#[test]
fn top_level_help_explains_purpose_output_and_first_command() {
    let output = runsift(&["help"]);
    let help = text(&output);

    assert!(output.status.success());
    assert!(help.contains("captures a program or test run, or imports complete historical logs"));
    assert!(help.contains("QUICK START:"));
    assert!(help.contains("runsift run -- ./build/unit_tests"));
    assert!(help.contains("runsift import --case-id field-4821"));
    assert!(help.contains(".runsift/runs/<run_id>/"));
    assert!(help.contains("summary.md"));
    assert!(help.contains("runsift context .runsift/cases/field-4821"));
    assert!(help.contains("Only the explicit `analyze` and `investigate` commands"));
}

#[test]
fn context_and_analyze_help_make_network_behavior_explicit() {
    let context = text(&runsift(&["context", "--help"]));
    let analyze = text(&runsift(&["analyze", "--help"]));

    assert!(context.contains("This command is local-only"));
    assert!(context.contains("ai/context.json"));
    assert!(analyze.contains("No model is contacted unless this command is explicitly run"));
    assert!(analyze.contains("local"));
    assert!(analyze.contains("openai"));
}

#[test]
fn import_help_explains_historical_and_read_only_behavior() {
    let help = text(&runsift(&["import", "--help"]));

    assert!(help.contains("complete historical log files"));
    assert!(help.contains("never modifies the supplied logs"));
    assert!(help.contains("--recursive"));
    assert!(help.contains("summary.md"));
    assert!(help.contains("runsift context <BUNDLE>"));
}

#[test]
fn import_without_input_shows_useful_help() {
    let output = runsift(&["import"]);
    let help = text(&output);

    assert_eq!(output.status.code(), Some(2));
    assert!(help.contains("Usage: runsift import [OPTIONS] <INPUT>..."));
    assert!(help.contains("Import one historical log"));
    assert!(!help.contains("required arguments were not provided"));
}

#[test]
fn run_without_command_shows_complete_usage_instead_of_a_weak_error() {
    let output = runsift(&["run"]);
    let help = text(&output);

    assert_eq!(output.status.code(), Some(2));
    assert!(help.contains("Usage: runsift run [OPTIONS] -- <COMMAND>..."));
    assert!(help.contains("EVIDENCE INPUTS:"));
    assert!(help.contains("CORRELATION:"));
    assert!(help.contains("EXAMPLES:"));
    assert!(help.contains("The `--` separator is required"));
    assert!(!help.contains("required arguments were not provided"));
}

#[test]
fn run_help_explains_exit_code_and_structured_test_workflow() {
    let output = runsift(&["run", "--help"]);
    let help = text(&output);

    assert!(output.status.success());
    assert!(help.contains("returns the command's original exit code"));
    assert!(help.contains("--test-report build/ctest.xml"));
    assert!(help.contains("--output-junit build/ctest.xml"));
}

#[test]
fn command_must_follow_the_separator() {
    let output = runsift(&["run", "./build/unit_tests"]);
    let message = text(&output);

    assert!(!output.status.success());
    assert!(message.contains("unexpected argument './build/unit_tests'"));
    assert!(message.contains("Usage: runsift run [OPTIONS] -- <COMMAND>..."));
}

#[test]
fn run_redacts_secrets_in_manifest_command_arguments() {
    let directory = support::temp_directory("command-redaction");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_redaction",
        "--",
        "sh",
        "-c",
        "exit 0",
        "api_key=supersecret",
    ]);

    assert!(output.status.success());
    let manifest = fs::read_to_string(directory.join("run_redaction/manifest.json")).unwrap();
    assert!(!manifest.contains("supersecret"));
    assert!(manifest.contains("api_key=<redacted>"));

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn events_without_timestamps_keep_their_collection_order() {
    let directory = support::temp_directory("ordering");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("app.log");
    fs::write(&log, "").unwrap();
    let script = format!(
        "printf 'alpha info one\\nalpha info two\\nbeta error three\\n' >> '{}'",
        log.display()
    );
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_ordering",
        "--log",
        log.to_str().unwrap(),
        "--",
        "sh",
        "-c",
        &script,
    ]);
    assert!(output.status.success(), "{}", text(&output));

    let events = fs::read_to_string(directory.join("run_ordering/events.jsonl")).unwrap();
    let events: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let messages: Vec<&str> = events
        .iter()
        .map(|event| event["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        messages,
        vec!["alpha info one", "alpha info two", "beta error three"]
    );
    // Every event shares one observed_at, so the sequence field is what keeps
    // the ordering stable instead of falling back to a hash of the event ID.
    let sequences: Vec<u64> = events
        .iter()
        .map(|event| event["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(sequences, vec![0, 1, 2]);

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn keep_failure_drops_the_bundle_of_a_successful_run() {
    let directory = support::temp_directory("keep-failure-success");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_kept",
        "--keep",
        "failure",
        "--",
        "sh",
        "-c",
        "exit 0",
    ]);

    assert!(output.status.success());
    assert!(text(&output).contains("evidence bundle skipped (--keep failure)"));
    assert!(!directory.join("run_kept").exists());

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn keep_failure_keeps_the_bundle_of_a_failed_run() {
    let directory = support::temp_directory("keep-failure-failed");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_kept",
        "--keep",
        "failure",
        "--",
        "sh",
        "-c",
        "exit 7",
    ]);

    assert_eq!(output.status.code(), Some(7));
    assert!(directory.join("run_kept/manifest.json").exists());

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn keep_never_drops_the_bundle_even_when_the_command_fails() {
    let directory = support::temp_directory("keep-never");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_dropped",
        "--keep",
        "never",
        "--",
        "sh",
        "-c",
        "exit 7",
    ]);

    assert_eq!(output.status.code(), Some(7));
    assert!(!directory.join("run_dropped").exists());

    let _ = fs::remove_dir_all(directory);
}

#[cfg(unix)]
#[test]
fn signal_death_is_reported_as_128_plus_the_signal() {
    let directory = support::temp_directory("signal");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_signal",
        "--",
        "sh",
        "-c",
        "kill -9 $$",
    ]);

    assert_eq!(output.status.code(), Some(137));
    let manifest = fs::read_to_string(directory.join("run_signal/manifest.json")).unwrap();
    assert!(manifest.contains("\"success\": false"));
    assert!(manifest.contains("\"exit_code\": null"));

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn test_report_written_before_the_run_is_skipped() {
    let directory = support::temp_directory("stale-report");
    fs::create_dir_all(&directory).unwrap();
    let report = directory.join("ctest.xml");
    fs::write(&report, JUNIT_REPORT).unwrap();
    // Backdate the report so it clearly belongs to an earlier invocation.
    let file = fs::OpenOptions::new().write(true).open(&report).unwrap();
    file.set_times(
        fs::FileTimes::new()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120)),
    )
    .unwrap();
    drop(file);

    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_stale",
        "--test-report",
        report.to_str().unwrap(),
        "--",
        "sh",
        "-c",
        "exit 0",
    ]);

    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("predates this run; skipping it"));
    assert_eq!(
        fs::read_to_string(directory.join("run_stale/tests.json"))
            .unwrap()
            .trim(),
        "[]"
    );
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(directory.join("run_stale/manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest["stale_inputs"][0].as_str().unwrap(),
        report.to_str().unwrap()
    );

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn test_report_written_during_the_run_is_imported() {
    let directory = support::temp_directory("fresh-report");
    fs::create_dir_all(&directory).unwrap();
    let report = directory.join("ctest.xml");
    let script = format!("cat > '{}' <<'XML'\n{JUNIT_REPORT}XML\n", report.display());

    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_fresh",
        "--test-report",
        report.to_str().unwrap(),
        "--",
        "sh",
        "-c",
        &script,
    ]);

    assert!(output.status.success(), "{}", text(&output));
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(directory.join("run_fresh/manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["test_count"], 1);
    assert_eq!(manifest["failed_test_count"], 1);

    let _ = fs::remove_dir_all(directory);
}

const JUNIT_REPORT: &str = "<?xml version=\"1.0\"?>
<testsuites tests=\"1\" failures=\"1\" name=\"AllTests\">
  <testsuite name=\"ParserTest\" tests=\"1\">
    <testcase name=\"RejectsBad\" status=\"run\" result=\"completed\">
      <failure message=\"boom\">expected true</failure>
    </testcase>
  </testsuite>
</testsuites>
";

fn read_json(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn max_events_keeps_failures_and_records_the_dropped_count() {
    let directory = support::temp_directory("max-events");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_capped",
        "--max-events",
        "2",
        "--",
        "sh",
        "-c",
        "printf 'info one\\nwarning two\\nerror three\\ninfo four\\n'",
    ]);

    assert!(output.status.success());
    assert!(text(&output).contains("omitted by --max-events"));
    let manifest = read_json(&directory.join("run_capped/manifest.json"));
    assert_eq!(manifest["event_count"], 2);
    assert_eq!(manifest["omitted_events"], 2);
    let events = fs::read_to_string(directory.join("run_capped/events.jsonl")).unwrap();
    assert!(events.contains("error three"));
    assert_eq!(events.lines().count(), 2);

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn max_log_bytes_truncates_a_source_and_records_it_in_the_manifest() {
    let directory = support::temp_directory("max-log-bytes");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_truncated",
        "--max-log-bytes",
        "60",
        "--",
        "sh",
        "-c",
        "printf 'line one is long enough to matter\\nline two is also long enough\\nline three follows\\n'",
    ]);

    assert!(output.status.success());
    assert!(text(&output).contains("exceeded --max-log-bytes"));
    let manifest = read_json(&directory.join("run_truncated/manifest.json"));
    assert_eq!(manifest["truncated_sources"][0], "stdout.log");
    let stdout_log = fs::read_to_string(directory.join("run_truncated/stdout.log")).unwrap();
    assert!(stdout_log.len() <= 60);
    assert!(stdout_log.ends_with('\n'));

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn json_lines_output_is_parsed_into_structured_events() {
    let directory = support::temp_directory("json-lines");
    let output = runsift(&[
        "run",
        "--output",
        directory.to_str().unwrap(),
        "--run-id",
        "run_json",
        "--log-format",
        "json-lines",
        "--",
        "sh",
        "-c",
        r#"printf '{"time":"2026-08-02T10:00:00.100Z","level":50,"msg":"record length 18 is invalid","thread":17}\n{"time":"2026-08-02T10:00:00.200Z","level":30,"msg":"done"}\n'"#,
    ]);

    assert!(output.status.success());
    let events = fs::read_to_string(directory.join("run_json/events.jsonl")).unwrap();
    let first: serde_json::Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
    assert_eq!(first["severity"], "error");
    assert_eq!(first["thread_id"], "17");
    assert_eq!(first["message"], "record length 18 is invalid");
    assert_eq!(first["timestamp"], "2026-08-02T10:00:00.100Z");

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn live_capture_redacts_secret_fields() {
    let directory = support::temp_directory("redact-live");
    fs::create_dir_all(&directory).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_runsift"))
        .args([
            "run",
            "--output",
            directory.to_str().unwrap(),
            "--",
            "sh",
            "-c",
            "printf '%s\\n' 'level=error msg=login password=hunter2 token=tok_live order_id=1'",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());

    let mut found = false;
    for entry in fs::read_dir(&directory).unwrap().flatten() {
        let events = entry.path().join("events.jsonl");
        if !events.exists() {
            continue;
        }
        found = true;
        let content = fs::read_to_string(&events).unwrap();
        assert!(!content.contains("hunter2"), "{content}");
        assert!(!content.contains("tok_live"), "{content}");
        // The message itself is the raw line, so the same rule must apply there.
        let event: serde_json::Value =
            serde_json::from_str(content.lines().next().unwrap()).unwrap();
        assert!(!event["message"].as_str().unwrap().contains("hunter2"));
    }
    assert!(found, "no bundle was written");
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn a_cap_below_one_record_collects_nothing_instead_of_a_fragment() {
    let directory = support::temp_directory("cap-fragment");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("long.log");
    fs::write(&log, format!("{}\n", "x".repeat(2_000))).unwrap();
    let output = runsift(&[
        "import",
        "--output",
        directory.to_str().unwrap(),
        "--max-log-bytes",
        "100",
        log.to_str().unwrap(),
    ]);
    assert!(output.status.success());

    let bundle = fs::read_dir(&directory)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_dir() && path.join("manifest.json").exists())
        .expect("bundle");
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(bundle.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["event_count"], 0);
    let events = fs::read_to_string(bundle.join("events.jsonl")).unwrap();
    assert!(events.trim().is_empty(), "{events}");
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn structured_timestamps_survive_the_encodings_logs_use() {
    let directory = support::temp_directory("timestamp-encodings");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("app.log");
    fs::write(
        &log,
        "ts=20260901123456 msg=basic\n\
         ts='2026-09-01T03:03:44Z' msg=quoted\n\
         ts=1699999999.123 msg=fractional\n",
    )
    .unwrap();
    let output = runsift(&[
        "import",
        "--output",
        directory.to_str().unwrap(),
        log.to_str().unwrap(),
    ]);
    assert!(output.status.success());

    let bundle = fs::read_dir(&directory)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_dir() && path.join("events.jsonl").exists())
        .expect("bundle");
    let events = fs::read_to_string(bundle.join("events.jsonl")).unwrap();
    let timestamps: Vec<String> = events
        .lines()
        .map(|line| {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            event["timestamp"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_default()
        })
        .collect();
    // Events are sorted by timestamp, so assert on the set, not the order.
    assert!(
        timestamps
            .iter()
            .any(|value| value.starts_with("2026-09-01T12:34:56")),
        "{timestamps:?}"
    );
    assert!(
        timestamps
            .iter()
            .any(|value| value.starts_with("2026-09-01T03:03:44")),
        "{timestamps:?}"
    );
    assert!(
        timestamps
            .iter()
            .any(|value| value.starts_with("2023-11-14T")),
        "{timestamps:?}"
    );
    let _ = fs::remove_dir_all(directory);
}

#[test]
fn nested_json_secrets_do_not_reach_the_bundle() {
    let directory = support::temp_directory("json-secrets");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("app.jsonl");
    fs::write(
        &log,
        r#"{"ts":"2026-09-01T03:00:00Z","level":"error","msg":"login failed","password":"hunter2","auth":{"api_key":"NESTEDSECRET"},"headers":{"cookie":"sess=TOPSECRET"}}"#
            .to_string()
            + "\n",
    )
    .unwrap();
    let output = runsift(&[
        "import",
        "--output",
        directory.to_str().unwrap(),
        "--log-format",
        "json-lines",
        log.to_str().unwrap(),
    ]);
    assert!(output.status.success());

    let bundle = fs::read_dir(&directory)
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.is_dir() && path.join("events.jsonl").exists())
        .expect("bundle");
    for artifact in ["events.jsonl", "logs/000-app.jsonl", "patterns.json"] {
        let path = bundle.join(artifact);
        if !path.exists() {
            continue;
        }
        let content = fs::read_to_string(&path).unwrap();
        for secret in ["hunter2", "NESTEDSECRET", "TOPSECRET"] {
            assert!(
                !content.contains(secret),
                "{secret} leaked in {artifact}: {content}"
            );
        }
    }
    let _ = fs::remove_dir_all(directory);
}
