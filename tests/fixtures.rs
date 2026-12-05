//! Acceptance tests over the injected-fault fixtures in `tests/fixtures/`.
//!
//! Each fixture is a small log with exactly one fault. A fixture passes when
//! the card names the right object and the first failing event, reports the
//! structural problem of the log, and the first cause is still citable from an
//! 8000-token context. These tests fail when the card or budget selection
//! regresses, which is the whole point of keeping the fixtures in the tree.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

mod support;

struct Case {
    fixture: &'static str,
    anchor: &'static str,
    cause: &'static str,
    gap: Option<&'static str>,
}

const CASES: [Case; 5] = [
    Case {
        fixture: "broken-record",
        anchor: "batch_id=4821",
        cause: "checksum mismatch",
        gap: None,
    },
    Case {
        fixture: "pool-exhaustion",
        anchor: "request_id=r7f2",
        cause: "acquire timeout",
        gap: None,
    },
    Case {
        fixture: "retry-storm",
        anchor: "task_id=t-88",
        cause: "upstream failed",
        gap: None,
    },
    Case {
        fixture: "silent-drop",
        anchor: "job_id=job-31",
        cause: "transform failed",
        gap: Some("log_silence"),
    },
    Case {
        fixture: "clock-skew",
        anchor: "shard_id=7",
        cause: "write failed",
        gap: Some("non_monotonic_timestamps"),
    },
];

fn runsift(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_runsift"))
        .args(args)
        .output()
        .unwrap()
}

fn import_fixture(fixture: &str) -> PathBuf {
    let directory = support::temp_directory(fixture);
    fs::create_dir_all(&directory).unwrap();
    let log = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("{fixture}.log"));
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

fn card_json(bundle: &Path) -> Value {
    let output = runsift(&["card", bundle.to_str().unwrap(), "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn injected_faults_are_diagnosed_and_citable_within_budget() {
    for case in CASES {
        let bundle_path = import_fixture(case.fixture);
        let bundle = runsift::ai::EvidenceBundle::load(&bundle_path).unwrap();
        let card = runsift::card::build(&bundle, &[]);

        assert_eq!(card.verdict.level, "strong", "{}", case.fixture);
        let anchor = card.anchor.as_ref().expect("an anchor");
        assert_eq!(
            format!("{}={}", anchor.key, anchor.value),
            case.anchor,
            "{}",
            case.fixture
        );
        let cause = card.first_cause.as_ref().expect("a first cause");
        assert!(
            cause.message.contains(case.cause),
            "{}: `{}` does not contain `{}`",
            case.fixture,
            cause.message,
            case.cause
        );
        assert!(
            card.timeline
                .iter()
                .any(|entry| entry.event_id == cause.event_id),
            "{}: the first cause is missing from its own timeline",
            case.fixture
        );
        let ids: Vec<&str> = card.gaps.iter().map(|gap| gap.id.as_str()).collect();
        if let Some(gap) = case.gap {
            assert!(ids.contains(&gap), "{}: missing gap {gap}", case.fixture);
        }

        // The card's conclusion must survive the token budget: a model that
        // repeats the first cause has to be able to cite it.
        let context = runsift::ai::build_context(&bundle, 8_000).unwrap();
        assert!(
            context
                .response_contract
                .allowed_evidence_ids
                .contains(&cause.event_id),
            "{}: the first cause is not citable from an 8000-token context",
            case.fixture
        );
        assert!(
            context.budget.estimated_tokens <= 8_000,
            "{}: context estimate {} exceeds the budget",
            case.fixture,
            context.budget.estimated_tokens
        );
        let diagnosis = context.diagnosis.expect("the context carries the card");
        assert_eq!(
            diagnosis["first_cause"]["event_id"],
            cause.event_id.as_str()
        );
    }
}

#[test]
fn card_output_is_deterministic_for_the_same_bundle() {
    let bundle_path = import_fixture("pool-exhaustion");
    assert_eq!(card_json(&bundle_path), card_json(&bundle_path));
}

#[test]
fn compare_reports_a_resolved_failure_and_names_the_pattern_that_left() {
    let directory = support::temp_directory("compare-resolved");
    fs::create_dir_all(&directory).unwrap();
    let before_log = directory.join("before.log");
    let after_log = directory.join("after.log");
    fs::write(
        &before_log,
        "2026-09-01T03:00:00.000Z level=info msg=\"request accepted\" request_id=r1\n\
         2026-09-01T03:00:01.000Z level=error msg=\"acquire timeout\" request_id=r1 code=POOL_TIMEOUT status=failed\n\
         2026-09-01T03:00:02.000Z level=critical msg=\"request abandoned\" request_id=r1 status=abandoned\n",
    )
    .unwrap();
    fs::write(
        &after_log,
        "2026-09-01T04:00:00.000Z level=info msg=\"request accepted\" request_id=r1\n\
         2026-09-01T04:00:01.000Z level=info msg=\"request completed\" request_id=r1 status=ok\n",
    )
    .unwrap();

    for (name, log) in [("before", &before_log), ("after", &after_log)] {
        let output = runsift(&[
            "import",
            "--case-id",
            name,
            "--output",
            directory.join(name).to_str().unwrap(),
            log.to_str().unwrap(),
        ]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let output = runsift(&[
        "compare",
        directory.join("before/before").to_str().unwrap(),
        directory.join("after/after").to_str().unwrap(),
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let comparison: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(comparison["outcome"], "resolved");
    assert_eq!(comparison["failing_events"]["before"], 2);
    assert_eq!(comparison["failing_events"]["after"], 0);
    let disappeared = comparison["patterns"]["disappeared"].as_array().unwrap();
    assert!(
        disappeared.iter().any(|delta| delta["template"]
            .as_str()
            .unwrap()
            .contains("acquire timeout")),
        "the pattern that stopped failing is not named: {disappeared:?}"
    );
}

#[test]
fn compare_reports_a_regression_when_the_fix_introduces_a_failure() {
    let directory = support::temp_directory("compare-regressed");
    fs::create_dir_all(&directory).unwrap();
    let before_log = directory.join("before.log");
    let after_log = directory.join("after.log");
    fs::write(
        &before_log,
        "2026-09-01T03:00:00.000Z level=info msg=\"request accepted\" request_id=r1\n\
         2026-09-01T03:00:01.000Z level=info msg=\"request completed\" request_id=r1 status=ok\n",
    )
    .unwrap();
    fs::write(
        &after_log,
        "2026-09-01T04:00:00.000Z level=info msg=\"request accepted\" request_id=r1\n\
         2026-09-01T04:00:01.000Z level=error msg=\"acquire timeout\" request_id=r1 code=POOL_TIMEOUT status=failed\n",
    )
    .unwrap();
    for (name, log) in [("before", &before_log), ("after", &after_log)] {
        let output = runsift(&[
            "import",
            "--case-id",
            name,
            "--output",
            directory.join(name).to_str().unwrap(),
            log.to_str().unwrap(),
        ]);
        assert!(output.status.success());
    }
    let output = runsift(&[
        "compare",
        directory.join("before/before").to_str().unwrap(),
        directory.join("after/after").to_str().unwrap(),
        "--json",
    ]);
    assert!(output.status.success());
    let comparison: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(comparison["outcome"], "regressed");
    assert_eq!(
        comparison["patterns"]["appeared"].as_array().unwrap().len(),
        1
    );
}
