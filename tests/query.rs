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

fn structured_log() -> Vec<&'static str> {
    vec![
        r#"level=info msg="order charged" order_id=4821 amount_cents=1999 status=ok ts=2026-09-01T03:00:00.100Z"#,
        r#"level=info msg="order charged" order_id=4822 amount_cents=500 status=ok ts=2026-09-01T03:00:01.100Z"#,
        r#"level=warn msg="gateway timeout" order_id=4821 attempt=1 code=504 status=retry ts=2026-09-01T03:00:02.100Z"#,
        r#"level=warn msg="gateway timeout" order_id=4821 attempt=2 code=504 status=retry ts=2026-09-01T03:00:03.100Z"#,
        r#"level=error msg="payment declined" order_id=4821 code=51 status=failed expected=1999 actual=0 ts=2026-09-01T03:00:04.100Z"#,
        r#"level=critical msg="order abandoned" order_id=4821 code=51 status=abandoned retries=2 ts=2026-09-01T03:00:05.100Z"#,
    ]
}

#[test]
fn text_key_value_pairs_become_queryable_fields() {
    let bundle = import("fields", &structured_log());
    let events = fs::read_to_string(bundle.join("events.jsonl")).unwrap();
    let first: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();

    assert_eq!(first["fields"]["order_id"], "4821");
    assert_eq!(first["fields"]["amount_cents"], "1999");
    assert_eq!(first["fields"]["status"], "ok");
    // The human message is the `msg` field, not the whole raw line.
    assert_eq!(first["message"], "order charged");
    // A `ts` field is a real timestamp, so ordering is not left to collection order.
    assert_eq!(first["timestamp"], "2026-09-01T03:00:00.100Z");
}

#[test]
fn secrets_in_field_values_are_redacted() {
    let bundle = import(
        "field-redaction",
        &[r#"level=info msg="login" order_id=1 password=hunter2 token=hunter3"#],
    );
    let events = fs::read_to_string(bundle.join("events.jsonl")).unwrap();
    assert!(!events.contains("hunter2"), "{events}");
    assert!(!events.contains("hunter3"), "{events}");
    assert!(events.contains("<redacted>"), "{events}");
}

#[test]
fn query_follows_one_object_through_its_timeline() {
    let bundle = import("query-entity", &structured_log());
    let output = runsift(&[
        "query",
        bundle.to_str().unwrap(),
        "--entity",
        "order_id=4821",
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(result["matched"], 5);
    let events = result["events"].as_array().unwrap();
    assert_eq!(events.len(), 5);
    assert_eq!(events[0]["timestamp"], "2026-09-01T03:00:00.100Z");
    assert_eq!(events[4]["severity"], "critical");
}

#[test]
fn query_groups_by_a_field_and_reports_errors_per_group() {
    let bundle = import("query-group", &structured_log());
    let output = runsift(&[
        "query",
        bundle.to_str().unwrap(),
        "--group-by",
        "field:code",
        "--json",
    ]);
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let groups = result["groups"][0]["groups"].as_array().unwrap();

    assert_eq!(groups[0]["key"], "504");
    assert_eq!(groups[0]["count"], 2);
    assert_eq!(groups[0]["error_count"], 0);
}

#[test]
fn query_lists_entity_keys_with_distinct_value_counts() {
    let bundle = import("query-keys", &structured_log());
    let output = runsift(&["query", bundle.to_str().unwrap(), "--entities", "--json"]);
    assert!(output.status.success());
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    let keys = result["entity_keys"].as_array().unwrap();

    assert_eq!(keys[0]["key"], "order_id");
    assert_eq!(keys[0]["distinct_values"], 2);
    assert_eq!(keys[0]["values"][0]["value"], "4821");
    assert_eq!(keys[0]["values"][0]["errors"], 2);
}

#[test]
fn card_names_the_object_and_the_first_failure() {
    let bundle = import("card-strong", &structured_log());
    let output = runsift(&["card", bundle.to_str().unwrap(), "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let card: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(card["verdict"]["level"], "strong");
    assert_eq!(card["anchor"]["key"], "order_id");
    assert_eq!(card["anchor"]["value"], "4821");
    assert_eq!(card["anchor"]["errors"], 2);
    assert_eq!(card["first_cause"]["message"], "payment declined");
    assert_eq!(card["first_cause"]["details"]["code"], "51");
    // The warnings that preceded the failure are what makes it a story.
    let signals = card["signals"].as_array().unwrap();
    assert_eq!(signals.len(), 2);
    assert_eq!(signals[0]["message"], "gateway timeout");
    assert_eq!(card["impact"]["affected_entity_values"], 1);
    let timeline = card["timeline"].as_array().unwrap();
    assert_eq!(timeline.len(), 5);
    assert!(card["gaps"].as_array().unwrap().iter().all(|gap| {
        !matches!(
            gap["id"].as_str().unwrap_or_default(),
            "no_entity_key" | "unstructured_lines"
        )
    }));
}

#[test]
fn card_reports_why_an_unstructured_log_cannot_be_analyzed() {
    let bundle = import(
        "card-weak",
        &[
            "2026-09-01 03:00:00.100 INFO order 4821 charged 1999 cents for user u1",
            "2026-09-01 03:00:05.100 ERROR payment declined for order 4821",
            "2026-09-01 03:00:05.200 CRITICAL order abandoned",
        ],
    );
    let output = runsift(&["card", bundle.to_str().unwrap(), "--json"]);
    assert!(output.status.success());
    let card: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(card["verdict"]["level"], "weak");
    assert_eq!(card["coverage"]["with_fields"], 0);
    let gaps: Vec<&str> = card["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["id"].as_str().unwrap())
        .collect();
    assert!(gaps.contains(&"no_entity_key"), "{gaps:?}");
    assert!(gaps.contains(&"unstructured_lines"), "{gaps:?}");
    // It still answers what it can: the failing events and their order.
    assert_eq!(card["symptom"]["error_events"], 2);
    assert!(
        card["first_cause"]["message"]
            .as_str()
            .unwrap()
            .contains("payment declined")
    );
}

#[test]
fn card_writes_markdown_and_every_id_resolves_with_cite() {
    let bundle = import("card-markdown", &structured_log());
    let card_path = bundle.parent().unwrap().join("card.md");
    let output = runsift(&[
        "card",
        bundle.to_str().unwrap(),
        "--output",
        card_path.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let markdown = fs::read_to_string(&card_path).unwrap();
    assert!(markdown.contains("## First cause candidate"));
    assert!(markdown.contains("## Gaps"));

    let cited_id = markdown
        .split('`')
        .skip(1)
        .step_by(2)
        .find(|token| token.starts_with("evt_"))
        .expect("the card names an event id");
    let cite = runsift(&["cite", bundle.to_str().unwrap(), cited_id, "--json"]);
    assert!(
        cite.status.success(),
        "{}",
        String::from_utf8_lossy(&cite.stderr)
    );
}

#[test]
fn card_accepts_an_explicit_object() {
    let bundle = import("card-anchor-override", &structured_log());
    let output = runsift(&[
        "card",
        bundle.to_str().unwrap(),
        "--entity",
        "order_id=4822",
        "--json",
    ]);
    assert!(output.status.success());
    let card: Value = serde_json::from_slice(&output.stdout).unwrap();

    assert_eq!(card["anchor"]["value"], "4822");
    assert_eq!(card["anchor"]["events"], 1);
    // Nothing failed on that order, so the card refuses to borrow another
    // object's failure and reports the gap instead.
    assert!(card["first_cause"].is_null());
    let gaps: Vec<&str> = card["gaps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|gap| gap["id"].as_str().unwrap())
        .collect();
    assert!(gaps.contains(&"object_has_no_failures"), "{gaps:?}");
}
