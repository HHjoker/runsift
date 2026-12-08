# RunSift MCP tool surface v1

`runsift mcp` serves a read-only Model Context Protocol endpoint on stdin/stdout
(JSON-RPC 2.0, one message per line). It is meant for coding agents that can
already run commands: instead of pasting a whole log into a prompt, the agent
asks for the bundle overview, drills into one evidence ID, then reads the source
location a stack frame points at.

## Transport and lifecycle

```bash
runsift mcp --bundle .runsift/runs/<run_id>
```

- Protocol version: `2024-11-05` (initialize).
- Methods: `initialize`, `notifications/initialized`, `ping`, `tools/list`,
  `tools/call`.
- Notifications (no `id`) are never answered.
- Unknown method: JSON-RPC `-32601`; malformed JSON: `-32700`; failed tool
  call: `-32602` with the tool's own error text.
- Batch requests (a JSON array) are refused with `-32600`; this server speaks
  one message per line and a batch would otherwise wait forever for a reply.
- Advertised bounds are enforced, not decorative: `evidence_cite.max_chars` is
  raised to its floor of 100, `code_read.context_lines` is capped at 200, and
  `limit` is clamped to 1-100.
- The process exits `0` at EOF on stdin and `70` if the server itself fails.
- Every tool call may carry `bundle`; `--bundle` supplies the default.

## Invariants

- Nothing is executed: the wrapped command is not re-run.
- No model adapter is called; `analyze` is not exposed.
- Nothing is written into the bundle. `bundle_context` returns the context as
  text and does not create `ai/context.json`.
- Evidence claims are backed by `evidence_cite`, which returns the recorded
  artifact bytes, not a re-rendered message.

## Tools

| Tool | Arguments | Returns |
|---|---|---|
| `bundle_overview` | `bundle?` | Compact manifest: capture mode, run/case ID, command and exit code, Git, sources with sizes and SHA-256, event/pattern/test/diagnostic counts, `omitted_events`, `truncated_sources`, `stale_inputs`, artifacts |
| `bundle_context` | `bundle?`, `token_budget?` (min 600) | Diagnostic context protocol v3 JSON (diagnosis, facts, hypotheses, missing information, ranked evidence, response contract) |
| `evidence_cite` | `evidence_id`, `bundle?`, `max_chars?` | The citation record: kind, source path, byte range, artifact, related IDs, original text with `truncated` flag |
| `evidence_search` | `text`, `bundle?`, `limit?` (1-100) | Matching events in bundle order, including INFO and unknown levels |
| `evidence_query` | `fields?`, `entities?`, `min_severity?`, `grep?`, `since?`, `until?`, `group_by?`, `entity_keys?`, `limit?`, `bundle?` | The same answer as `runsift query --json`: filter echo, matched and returned counts, groups, matching events with evidence IDs. Unknown arguments are rejected instead of ignored |
| `diagnosis_card` | `entities?` (`["order_id=4821"]`), `bundle?` | The `runsift card` JSON: verdict, coverage, symptom, anchor, first cause, signals, timeline, failure chain, silent windows, impact, baseline, gaps |
| `evidence_compare` | `before`, `after` (both required), `bundle?` | The same JSON as `runsift compare --json`: `runsift.comparison` protocol `1`, outcome, exit-code/test/event/pattern/gap changes |
| `code_read` | `path`, `line?`, `context_lines?` (0-200) | Numbered source lines around the location, capped at 100 KB |
| `code_grep` | `pattern`, `path?`, `limit?` (1-100) | `path:line` hits, skipping `.git`, `target`, `node_modules`, `.runsift`, `dist`, and `build` |

## Why the surface is small

- `bundle_overview` is intentionally lossy: it is a routing summary, not
  evidence. Anything a conclusion depends on must come from `evidence_cite` or
  `bundle_context`.
- `evidence_search` exists because earlier interfaces only surfaced WARN+ and
  failed tests; many incidents are explained by an INFO line just before the
  failure.
- `evidence_compare` is evidence-only: it never re-runs either command, so it
  cannot fake a fix. Its outcome is a statement about captured evidence, not a
  test verdict. Batch reconciliation (`compare --batch`) is a CLI-only option:
  the server does not take a profile path, so an agent comparing count-only
  batches calls `inspect check-batch` through `evidence_query`'s sibling
  workflow or asks the person to run the CLI.
- `code_read` and `code_grep` are the "code binding" half of the loop: stack
  frames already carry `file:line`, and these tools let the agent verify the
  claim against the source revision recorded in the bundle.
- There is no `analyze` tool: the connected agent is the model. RunSift's job
  is to supply verifiable evidence and a place to look, not to produce a second
  opinion.

## Client example

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"agent","version":"0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"bundle_overview","arguments":{}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"evidence_cite","arguments":{"evidence_id":"evt_3adf68923eead391","max_chars":2000}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code_read","arguments":{"path":"src/parser.cpp","line":42,"context_lines":10}}}
```

Tool results use MCP content blocks: one `text` block whose text is JSON.
