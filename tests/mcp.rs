use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

mod support;

fn create_bundle(label: &str) -> PathBuf {
    let directory = support::temp_directory(label);
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("app.log");
    fs::write(
        &log,
        "[2026-08-02T10:00:00Z] [error] record length 18 is invalid\n[2026-08-02T10:00:01Z] [info] done\n",
    )
    .unwrap();
    let output = directory.join("out");
    let status = Command::new(env!("CARGO_BIN_EXE_runsift"))
        .args([
            "import",
            "--output",
            output.to_str().unwrap(),
            log.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let bundle = fs::read_dir(&output)
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();
    let _ = fs::remove_dir_all(directory.join("app.log"));
    bundle
}

fn serve(bundle: &Path, requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_runsift"))
        .args(["mcp", "--bundle", bundle.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        for request in requests {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    drop(child.stdin.take());
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn first_event_id(bundle: &Path) -> String {
    let events = fs::read_to_string(bundle.join("events.jsonl")).unwrap();
    let event: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
    event["event_id"].as_str().unwrap().to_owned()
}

#[test]
fn handshake_lists_the_read_only_tools() {
    let bundle = create_bundle("mcp-handshake");
    let responses = serve(
        &bundle,
        &[
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "0" }
                }
            }),
            serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        ],
    );

    // The notification must not be answered.
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "runsift");
    assert_eq!(responses[0]["result"]["protocolVersion"], "2024-11-05");

    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let names = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        vec![
            "bundle_overview",
            "bundle_context",
            "evidence_cite",
            "evidence_search",
            "evidence_query",
            "diagnosis_card",
            "evidence_compare",
            "code_read",
            "code_grep"
        ]
    );
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object");
    }

    let _ = fs::remove_dir_all(bundle.parent().unwrap());
}

#[test]
fn bundle_overview_and_evidence_cite_answer_from_the_bundle() {
    let bundle = create_bundle("mcp-tools");
    let event_id = first_event_id(&bundle);
    let responses = serve(
        &bundle,
        &[
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "bundle_overview", "arguments": {} }
            }),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": {
                    "name": "evidence_cite",
                    "arguments": { "evidence_id": event_id, "max_chars": 200 }
                }
            }),
        ],
    );

    let overview = &responses[0]["result"]["content"][0]["text"];
    let overview: Value = serde_json::from_str(overview.as_str().unwrap()).unwrap();
    assert_eq!(overview["capture_mode"], "import");
    assert_eq!(overview["schema_version"], 5);
    assert_eq!(overview["counts"]["events"], 2);

    let citation = &responses[1]["result"]["content"][0]["text"];
    let citation: Value = serde_json::from_str(citation.as_str().unwrap()).unwrap();
    assert_eq!(citation["kind"], "event");
    assert!(
        citation["content"]
            .as_str()
            .unwrap()
            .contains("record length 18 is invalid")
    );

    let _ = fs::remove_dir_all(bundle.parent().unwrap());
}

#[test]
fn code_read_and_code_grep_keep_the_agent_on_the_source() {
    let bundle = create_bundle("mcp-code");
    let responses = serve(
        &bundle,
        &[
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": {
                    "name": "code_read",
                    "arguments": { "path": "src/model.rs", "line": 1, "context_lines": 3 }
                }
            }),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "tools/call",
                "params": {
                    "name": "code_grep",
                    "arguments": { "pattern": "EVIDENCE_SCHEMA_VERSION", "path": "src", "limit": 5 }
                }
            }),
        ],
    );

    let read = &responses[0]["result"]["content"][0]["text"];
    let read: Value = serde_json::from_str(read.as_str().unwrap()).unwrap();
    assert!(read["content"].as_str().unwrap().contains("use "));
    assert!(read["total_lines"].as_u64().unwrap() > 10);

    let grep = &responses[1]["result"]["content"][0]["text"];
    let grep: Value = serde_json::from_str(grep.as_str().unwrap()).unwrap();
    let hits = grep["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert!(
        hits.iter()
            .all(|hit| hit["path"].as_str().unwrap().starts_with("src/"))
    );

    let _ = fs::remove_dir_all(bundle.parent().unwrap());
}

#[test]
fn unknown_methods_and_failed_tool_calls_report_json_rpc_errors() {
    let bundle = create_bundle("mcp-errors");
    let responses = serve(
        &bundle,
        &[
            serde_json::json!({ "jsonrpc": "2.0", "id": 30, "method": "does/not/exist" }),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 31,
                "method": "tools/call",
                "params": {
                    "name": "evidence_cite",
                    "arguments": { "evidence_id": "evt_missing" }
                }
            }),
        ],
    );

    assert_eq!(responses[0]["error"]["code"], -32601);
    assert_eq!(responses[1]["error"]["code"], -32602);
    assert!(
        responses[1]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("evt_missing")
    );

    let _ = fs::remove_dir_all(bundle.parent().unwrap());
}

#[test]
fn evidence_query_and_diagnosis_card_share_the_bundle_pipeline() {
    let directory = support::temp_directory("mcp-query");
    fs::create_dir_all(&directory).unwrap();
    let log = directory.join("service.log");
    fs::write(
        &log,
        "level=info msg=\"order charged\" order_id=4821 status=ok ts=2026-09-01T03:00:00.100Z\n\
level=warn msg=\"gateway timeout\" order_id=4821 code=504 ts=2026-09-01T03:00:01.100Z\n\
level=error msg=\"payment declined\" order_id=4821 code=51 ts=2026-09-01T03:00:02.100Z\n",
    )
    .unwrap();
    let output = directory.join("out");
    let status = Command::new(env!("CARGO_BIN_EXE_runsift"))
        .args([
            "import",
            "--output",
            output.to_str().unwrap(),
            log.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(status.status.success());
    let bundle = fs::read_dir(&output)
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();

    let responses = serve(
        &bundle,
        &[
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": {
                    "name": "evidence_query",
                    "arguments": { "entity_keys": true }
                }
            }),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 21,
                "method": "tools/call",
                "params": {
                    "name": "evidence_query",
                    "arguments": { "groups": ["field:code"] }
                }
            }),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 22,
                "method": "tools/call",
                "params": { "name": "diagnosis_card", "arguments": {} }
            }),
        ],
    );

    let keys: Value = serde_json::from_str(
        responses[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(keys["entity_keys"][0]["key"], "order_id");
    assert_eq!(keys["entity_keys"][0]["distinct_values"], 1);

    // `groups` is not a query field: the bad argument must surface as an error,
    // not be silently ignored.
    assert!(
        responses[1]["result"]["isError"].as_bool().unwrap_or(false)
            || responses[1].get("error").is_some()
    );

    let card: Value = serde_json::from_str(
        responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(card["anchor"]["value"], "4821");
    assert_eq!(card["first_cause"]["message"], "payment declined");
    assert_eq!(card["verdict"]["level"], "strong");

    let _ = fs::remove_dir_all(directory);
}

#[test]
fn batch_requests_are_rejected_instead_of_dropped() {
    let bundle = create_bundle("mcp-batch");
    let responses = serve(
        &bundle,
        &[serde_json::json!([
            { "jsonrpc": "2.0", "id": 1, "method": "ping" }
        ])],
    );
    assert_eq!(responses.len(), 1);
    assert_eq!(responses[0]["error"]["code"], -32600);
}

#[test]
fn advertised_schema_bounds_are_enforced() {
    let bundle = create_bundle("mcp-bounds");
    let event = first_event_id(&bundle);
    let responses = serve(
        &bundle,
        &[
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "evidence_cite",
                    "arguments": { "evidence_id": event, "max_chars": 1 }
                }
            }),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "code_read",
                    "arguments": { "path": "Cargo.toml", "line": 1, "context_lines": 4294967295u64 }
                }
            }),
        ],
    );
    // A one-character cut is raised to the documented floor instead of cutting
    // the citation to nothing; an absurd context is capped, not honoured.
    assert!(
        responses[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains(&event)
    );
    assert!(
        responses[1]["result"]["content"][0]["text"]
            .as_str()
            .is_some()
    );
}
