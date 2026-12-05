use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::ai::{self, EvidenceBundle};
use crate::cite;
use crate::cli::InspectQuery;
use crate::cli::McpArgs;
use crate::inspect;
use crate::model::EVIDENCE_SCHEMA_VERSION;

const PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_CODE_READ_BYTES: usize = 100_000;
const MAX_GREP_FILES: usize = 5_000;
const MAX_GREP_FILE_BYTES: u64 = 1_048_576;

/// Serve a Model Context Protocol session on stdin/stdout.
///
/// Every tool is read-only. The server never executes the wrapped command,
/// never calls a model adapter, and never writes into the bundle.
pub fn run(args: McpArgs) -> Result<i32> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let default_bundle = args.bundle;

    for line in stdin.lock().lines() {
        let line = line.context("failed to read MCP request")?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(trimmed) else {
            write_message(
                &mut stdout,
                &json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": "parse error" }
                }),
            )?;
            continue;
        };
        if request.is_array() {
            // JSON-RPC batching is not supported; dropping the request would
            // leave the client waiting for a response forever.
            write_message(
                &mut stdout,
                &json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": "batch requests are not supported" }
                }),
            )?;
            continue;
        }
        let id = request.get("id").cloned();
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let params = request.get("params").cloned().unwrap_or(Value::Null);

        let response = match method.as_str() {
            "initialize" => Some(ok_response(
                id.clone(),
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": {
                        "name": "runsift",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )),
            "notifications/initialized" => None,
            "ping" => Some(ok_response(id.clone(), json!({}))),
            "tools/list" => Some(ok_response(id.clone(), json!({ "tools": tools() }))),
            "tools/call" => Some(match call_tool(&params, default_bundle.as_deref()) {
                Ok(result) => ok_response(id.clone(), result),
                Err(error) => error_response(id.clone(), -32602, &format!("{error:#}")),
            }),
            other => Some(error_response(
                id.clone(),
                -32601,
                &format!("unknown method {other}"),
            )),
        };

        // Notifications carry no id and must not be answered.
        if let Some(response) = response {
            if id.is_some() {
                write_message(&mut stdout, &response)?;
            }
        }
    }
    Ok(0)
}

fn ok_response(id: Option<Value>, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Option<Value>, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn write_message(stdout: &mut io::Stdout, message: &Value) -> Result<()> {
    serde_json::to_writer(&mut *stdout, message)?;
    writeln!(stdout)?;
    stdout.flush()?;
    Ok(())
}

fn tools() -> Value {
    json!([
        {
            "name": "bundle_overview",
            "description": "Summarize an evidence bundle: capture mode, command, exit code, sources, counts, and truncation limits. Call this first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bundle": { "type": "string", "description": "Evidence bundle directory." }
                }
            }
        },
        {
            "name": "bundle_context",
            "description": "Build the token-budgeted diagnostic context (facts, hypotheses, missing information, ranked evidence) from a bundle without writing files.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bundle": { "type": "string" },
                    "token_budget": { "type": "integer", "minimum": 600 }
                }
            }
        },
        {
            "name": "evidence_cite",
            "description": "Resolve one evidence ID to the exact artifact bytes behind it. Use this before making any claim.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bundle": { "type": "string" },
                    "evidence_id": { "type": "string" },
                    "max_chars": { "type": "integer", "minimum": 100 }
                },
                "required": ["evidence_id"]
            }
        },
        {
            "name": "evidence_search",
            "description": "Search event messages by literal substring, including INFO and unknown levels.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bundle": { "type": "string" },
                    "text": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                },
                "required": ["text"]
            }
        },
        {
            "name": "evidence_query",
            "description": "Filter, group, or list entity keys over the bundle's structured fields. Use this to ask 'which codes', 'how many objects', or 'what did order 4821 do' instead of reading events one by one.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bundle": { "type": "string" },
                    "fields": { "type": "array", "items": { "type": "string" }, "description": "key=value conditions on event fields; key= means the key exists." },
                    "entities": { "type": "array", "items": { "type": "string" }, "description": "key=value conditions on entity keys, e.g. order_id=4821." },
                    "min_severity": { "type": "string", "enum": ["trace", "debug", "info", "warn", "error", "critical"] },
                    "grep": { "type": "string", "description": "Literal substring of the message." },
                    "since": { "type": "string", "description": "RFC 3339 lower bound." },
                    "until": { "type": "string", "description": "RFC 3339 upper bound." },
                    "group_by": { "type": "array", "items": { "type": "string" }, "description": "severity, logger, thread, source, pattern, minute, or field:<key>." },
                    "entity_keys": { "type": "boolean", "description": "Return the entity-key summary instead of events." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }
        },
        {
            "name": "diagnosis_card",
            "description": "Deterministic first pass over the bundle: verdict on whether the log can be analyzed, symptom, anchor object, first cause candidate, timeline, impact, and gaps. Every ID it returns resolves with evidence_cite.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bundle": { "type": "string" },
                    "entities": { "type": "array", "items": { "type": "string" }, "description": "Optional key=value overrides; without them the card picks the object named by a failing event." }
                }
            }
        },
        {
            "name": "evidence_compare",
            "description": "Compare two bundles and report whether a failure was resolved, regressed, improved, or unchanged: failing patterns appeared/disappeared, exit codes, failed tests, and gaps. Use it to verify a fix instead of rerunning anything.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "before": { "type": "string", "description": "Bundle captured before the fix." },
                    "after": { "type": "string", "description": "Bundle captured after the fix." }
                },
                "required": ["before", "after"]
            }
        },
        {
            "name": "code_read",
            "description": "Read source lines around a location, for the file:line a stack frame or log line points at.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "line": { "type": "integer", "minimum": 1 },
                    "context_lines": { "type": "integer", "minimum": 0, "maximum": 200 }
                },
                "required": ["path"]
            }
        },
        {
            "name": "code_grep",
            "description": "Search source files with a regular expression and return path:line hits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pattern": { "type": "string" },
                    "path": { "type": "string", "description": "File or directory; defaults to the working directory." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                },
                "required": ["pattern"]
            }
        }
    ])
}

fn call_tool(params: &Value, default_bundle: Option<&Path>) -> Result<Value> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing tool name"))?;
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    match name {
        "bundle_overview" => {
            let bundle = resolve_bundle(&arguments, default_bundle)?;
            let overview = overview(&bundle)?;
            Ok(tool_text(&serde_json::to_string_pretty(&overview)?))
        }
        "bundle_context" => {
            let bundle = resolve_bundle(&arguments, default_bundle)?;
            let evidence = EvidenceBundle::load(&bundle)?;
            let budget = arguments
                .get("token_budget")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(ai::DEFAULT_TOKEN_BUDGET);
            let context = ai::build_context(&evidence, budget)?;
            Ok(tool_text(&serde_json::to_string_pretty(&context)?))
        }
        "evidence_cite" => {
            let bundle = resolve_bundle(&arguments, default_bundle)?;
            let evidence_id = string_argument(&arguments, "evidence_id")?;
            let max_chars = arguments
                .get("max_chars")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(6_000)
                .max(100);
            let evidence = EvidenceBundle::load(&bundle)?;
            let citation = cite::cite(&evidence, &evidence_id, max_chars)?;
            Ok(tool_text(&serde_json::to_string_pretty(&citation)?))
        }
        "evidence_search" => {
            let bundle = resolve_bundle(&arguments, default_bundle)?;
            let text = string_argument(&arguments, "text")?;
            let limit = arguments
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .clamp(1, 100) as u32;
            let result = inspect::query(&bundle, InspectQuery::Search { text, limit })?;
            Ok(tool_text(&serde_json::to_string_pretty(&result)?))
        }
        "evidence_query" => {
            let bundle = resolve_bundle(&arguments, default_bundle)?;
            // `bundle` steers the server, it is not a query field; strict
            // parsing makes a misspelled field an error instead of a no-op.
            let mut query = arguments.clone();
            if let Some(object) = query.as_object_mut() {
                object.remove("bundle");
            }
            let request: crate::query::QueryRequest = serde_json::from_value(query)
                .map_err(|error| anyhow!("invalid query request: {error}"))?;
            let answer = crate::query::execute(&bundle, &request)?;
            Ok(tool_text(&serde_json::to_string_pretty(&answer.to_json())?))
        }
        "diagnosis_card" => {
            let bundle = resolve_bundle(&arguments, default_bundle)?;
            let entities: Vec<(String, String)> = arguments
                .get("entities")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(|item| {
                            item.split_once('=')
                                .map(|(key, value)| {
                                    (key.trim().to_owned(), value.trim().to_owned())
                                })
                                .ok_or_else(|| anyhow!("`{item}` is not KEY=VALUE"))
                        })
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?
                .unwrap_or_default();
            let evidence = EvidenceBundle::load(&bundle)?;
            let card = crate::card::build(&evidence, &entities);
            Ok(tool_text(&serde_json::to_string_pretty(
                &serde_json::to_value(&card)?,
            )?))
        }
        "evidence_compare" => {
            let before = string_argument(&arguments, "before")?;
            let after = string_argument(&arguments, "after")?;
            let before_bundle = EvidenceBundle::load(Path::new(&before))?;
            let after_bundle = EvidenceBundle::load(Path::new(&after))?;
            let comparison = crate::compare::compare(&before_bundle, &after_bundle);
            Ok(tool_text(&serde_json::to_string_pretty(
                &serde_json::to_value(&comparison)?,
            )?))
        }
        "code_read" => {
            let path = string_argument(&arguments, "path")?;
            let line = arguments.get("line").and_then(Value::as_u64);
            let context_lines = arguments
                .get("context_lines")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .min(200) as usize;
            let result = code_read(Path::new(&path), line, context_lines)?;
            Ok(tool_text(&serde_json::to_string_pretty(&result)?))
        }
        "code_grep" => {
            let pattern = string_argument(&arguments, "pattern")?;
            let path = arguments
                .get("path")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let limit = arguments
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .clamp(1, 100) as usize;
            let result = code_grep(&path, &pattern, limit)?;
            Ok(tool_text(&serde_json::to_string_pretty(&result)?))
        }
        other => bail!("unknown tool {other}"),
    }
}

fn tool_text(text: &str) -> Value {
    json!({
        "content": [ { "type": "text", "text": text } ],
        "isError": false
    })
}

fn resolve_bundle(arguments: &Value, default_bundle: Option<&Path>) -> Result<PathBuf> {
    if let Some(value) = arguments.get("bundle").and_then(Value::as_str) {
        return Ok(PathBuf::from(value));
    }
    default_bundle
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("no bundle given and the server has no --bundle default"))
}

fn string_argument(arguments: &Value, key: &str) -> Result<String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("missing string argument {key}"))
}

/// A compact manifest view: enough to steer the next query, small enough to
/// stay in the model's context.
fn overview(bundle: &Path) -> Result<Value> {
    let manifest: crate::model::Manifest =
        serde_json::from_reader(fs::File::open(bundle.join("manifest.json"))?)?;
    if !(2..=EVIDENCE_SCHEMA_VERSION).contains(&manifest.schema_version) {
        bail!(
            "unsupported evidence schema {}, expected 2..={EVIDENCE_SCHEMA_VERSION}",
            manifest.schema_version
        );
    }
    let command = manifest.command.as_ref().map(|command| {
        json!({
            "program": command.program,
            "args": command.args,
            "exit_code": command.exit_code,
            "success": command.success
        })
    });
    Ok(json!({
        "bundle": bundle.display().to_string(),
        "schema_version": manifest.schema_version,
        "capture_mode": manifest.capture_mode,
        "run_id": manifest.run_id,
        "case_id": manifest.case_id,
        "started_at": manifest.started_at,
        "finished_at": manifest.finished_at,
        "command": command,
        "git": manifest.git.as_ref().map(|git| json!({
            "commit": git.commit,
            "branch": git.branch,
            "dirty": git.dirty,
            "changed_files": git.changed_files
        })),
        "sources": manifest.sources.iter().map(|source| json!({
            "path": source.path,
            "initial_size": source.initial_size,
            "final_size": source.final_size,
            "collected_bytes": source.collected_bytes,
            "sha256": source.sha256
        })).collect::<Vec<_>>(),
        "counts": {
            "events": manifest.event_count,
            "patterns": manifest.pattern_count,
            "tests": manifest.test_count,
            "failed_tests": manifest.failed_test_count,
            "diagnostics": manifest.diagnostic_count,
            "core_dumps": manifest.core_dump_count,
            "debugger_reports": manifest.debugger_report_count
        },
        "limits": {
            "omitted_events": manifest.omitted_events,
            "truncated_sources": manifest.truncated_sources
        },
        "stale_inputs": manifest.stale_inputs,
        "artifacts": manifest.artifacts
    }))
}

fn code_read(path: &Path, line: Option<u64>, context_lines: usize) -> Result<Value> {
    let metadata =
        fs::metadata(path).with_context(|| format!("failed to inspect {}", path.display()))?;
    if !metadata.is_file() {
        bail!("{} is not a regular file", path.display());
    }
    let content =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let center = line.unwrap_or(1).max(1) as usize;
    let start = center.saturating_sub(context_lines).max(1);
    let end = (center + context_lines).min(total.max(1));
    let mut rendered = String::new();
    for (index, text) in lines.iter().enumerate() {
        let number = index + 1;
        if number < start || number > end {
            continue;
        }
        rendered.push_str(&format!("{number:>6}\t{text}\n"));
        if rendered.len() >= MAX_CODE_READ_BYTES {
            rendered.push_str("... (truncated)\n");
            break;
        }
    }
    Ok(json!({
        "path": path.display().to_string(),
        "start_line": start,
        "end_line": end,
        "total_lines": total,
        "content": rendered
    }))
}

fn code_grep(root: &Path, pattern: &str, limit: usize) -> Result<Value> {
    let regex = regex::Regex::new(pattern).context("invalid regular expression")?;
    let mut hits = Vec::new();
    let mut visited = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        if hits.len() >= limit || visited >= MAX_GREP_FILES {
            break;
        }
        let metadata = match fs::metadata(&path) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if metadata.is_dir() {
            let skip = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    matches!(
                        name,
                        ".git" | "target" | "node_modules" | ".runsift" | "dist" | "build"
                    )
                });
            if skip {
                continue;
            }
            if let Ok(entries) = fs::read_dir(&path) {
                for entry in entries.flatten() {
                    stack.push(entry.path());
                }
            }
            continue;
        }
        if !metadata.is_file() || metadata.len() > MAX_GREP_FILE_BYTES {
            continue;
        }
        visited += 1;
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        for (index, line) in content.lines().enumerate() {
            if !regex.is_match(line) {
                continue;
            }
            hits.push(json!({
                "path": path.display().to_string(),
                "line": index + 1,
                "text": line
            }));
            if hits.len() >= limit {
                break;
            }
        }
    }
    Ok(json!({
        "pattern": pattern,
        "root": root.display().to_string(),
        "hits": hits,
        "truncated": visited >= MAX_GREP_FILES
    }))
}

/// Keep the helper public so tests can assert the tool surface without a
/// subprocess.
pub fn tool_names() -> Vec<String> {
    tools()
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
