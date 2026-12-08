# RunSift

English | [简体中文](README.zh-CN.md)

> Turn a live failure or historical log set into compact, traceable engineering
> evidence for developers and AI.

RunSift is a local-first, model-agnostic diagnostic context tool. It can wrap a
live test or program command, or import complete historical logs when a problem
cannot be reproduced. Both paths turn unstructured text into structured events,
high-signal patterns, traceable evidence, and a readable summary.

The `run`, `import`, and `context` commands do not call an AI model or modify
source evidence. Model access happens only through an explicit `analyze`
command and adapter. This keeps the fundamental problem separate: giving humans
and downstream AI concise, verifiable evidence of what happened.

> [!IMPORTANT]
> RunSift `1.0` freezes the on-disk formats and the CLI surface. Evidence schema
> `5`, diagnostic-context protocol `3`, comparison protocol `1`, and the MCP
> surface are stable for the whole `1.x` line: only optional fields may be
> added. Bundles with schema `2`–`4` remain readable, and contexts written with
> protocol `2` are still accepted. The Rust library API is not frozen; see
> [docs/protocols.md](docs/protocols.md) for exactly what is promised.

## Why RunSift?

After a test or program fails, developers often face:

- thousands of lines across stdout, stderr, and application logs;
- repeated errors whose dynamic parameters make them look unrelated;
- test output, application logs, and source revisions stored separately;
- credentials or private data embedded in logs;
- AI that can read the code but cannot see what happened at runtime;
- conclusions that cannot be traced back to exact source evidence.

RunSift does not replace CTest, spdlog, an observability platform, or an AI
assistant. It connects them:

```text
live command                 historical incident
├── stdout / stderr          ├── one or more log files
├── spdlog files             ├── directories
├── Git revision             ├── test/debugger reports
└── exit status              └── core metadata
          │
          ▼
       RunSift
├── live capture or full-file import
├── event parsing
├── multiline reconstruction
├── secret redaction
├── dynamic-field normalization
├── recurring-pattern aggregation
└── evidence references
          │
          ▼
local evidence bundle
├── human review
├── AI analysis
├── CI follow-up steps
└── other analysis tools
```

## Implemented

| Capability | Current behavior |
|---|---|
| Command wrapper | Runs any command and preserves its exit code |
| Process output | Streams and captures stdout and stderr |
| Incremental logs | Collects only bytes appended while the command runs |
| spdlog parsing | Detects common timestamps, levels, and thread IDs |
| Multiline events | Joins indented lines and common stack-trace forms |
| Pattern aggregation | Normalizes timestamps, numbers, addresses, UUIDs, and IPs |
| Evidence tracing | Adds stable IDs, original paths, and byte offsets |
| Default redaction | Redacts bearer/basic auth, JWTs, PEM private keys, and `key=value` or JSON credentials (`SECRET_KEY`, `client_secret`, `"password": ...`), in messages, fields, and copied artifacts |
| Git context | Records repository, commit, branch, and changed files |
| Dual output | Generates JSON/JSONL for tools and Markdown for humans |
| CI compatibility | Returns the wrapped command's exit code |
| Signal fidelity | A command killed by signal `N` exits as `128 + N`, not as a generic failure |
| Retention control | `--keep failure` or `--keep never` skips writing a bundle for successful runs |
| Structured extraction | Turns `key=value` pairs and JSON-lines keys into queryable event fields |
| Field queries | Filters by field, entity, severity, or text; groups by severity, logger, thread, source, pattern, minute, or field |
| Entity listing | Reports which objects appear in the log and how many values each one has |
| Diagnosis card | Names the object, the first failing event, the warnings before it, and what the evidence cannot answer |
| Failure chain | Classifies the events after the first cause as retry, cascade, recovery, terminal, or progress |
| Silent windows | Reports gaps of 30 seconds or more inside the failing object's own timeline |
| Baseline comparison | `--baseline <bundle>` marks patterns that are recurring rather than new |
| Before/after comparison | `compare <before> <after>` states resolved, improved, unchanged, worsened, regressed, or indeterminate |

These features are useful without an AI model. RunSift can be used purely as a
failed-run organizer and log compactor.

Historical evidence import is a first-class entry point:

| Capability | Current behavior |
|---|---|
| Complete-file import | Reads all bytes from existing logs without rerunning the program |
| Files and directories | Imports multiple paths, immediate directory files, or nested files with `--recursive` |
| Source integrity | Records original path, size, modification time, SHA-256, and byte-addressable evidence; when a source is capped, `collected_bytes`, the segment range, and the SHA-256 all describe the collected prefix and the source is listed in `truncated_sources` |
| Key information | Highlights WARN+, sanitizer output, and failure-related keywords even without an explicit level |
| Developer summary | Produces source inventory, time range, severity counts, key-event timeline, and recurring patterns |
| Case correlation | Groups historical evidence under a stable `case_id` without inventing a command or exit status |
| Atomic output | Publishes a bundle only after every requested input is processed successfully |

Phase two adds C++-specific engineering context:

| Capability | Current behavior |
|---|---|
| CTest and GoogleTest | Imports JUnit XML into stable test-case records |
| spdlog profiles | Parses project formats through a named-capture JSON profile |
| Sanitizers | Extracts ASan, UBSan, and TSan findings and stack frames |
| Crash context | Records core metadata and imports GDB/LLDB text reports |
| Correlation | Propagates `run_id`, `batch_id`, and `test_id` into evidence |
| Log rotation | Uses file identity on Unix-like systems to recover both sides of rename-based rotation |

Phase three turns that evidence into a controlled AI handoff:

| Capability | Current behavior |
|---|---|
| Token budget | Selects higher-priority evidence under a deterministic approximate budget |
| Context protocol | Separates facts, hypotheses, missing information, evidence, and response rules |
| Evidence citations | Rejects model findings and hypotheses that cite unavailable evidence IDs |
| Local adapter | Sends the generated prompt to an explicit local process over stdin |
| OpenAI-compatible adapter | Supports Responses by default and Chat Completions as a compatibility mode |
| Tool integration | Emits context as JSON on stdout for agents, CI, and custom tools |
| Verifiable handoff | Records `context_sha256` and `prompt_sha256`, and writes the exact prompt that was sent |
| Context reuse | `analyze` reuses the bundle's `ai/context.json`; `--rebuild-context` regenerates it |
| Direct evidence lookup | `cite` prints the source bytes and text behind any evidence ID |

Large logs are the normal case, not the exception. The next layer keeps the
bundle bounded and lets an agent query it instead of pasting it into a prompt:

| Capability | Current behavior |
|---|---|
| Bounded events | `--max-events` caps the parsed stream, keeps WARN and above first, and records `omitted_events` |
| Bounded logs | `--max-log-bytes` caps every source at a whole line and records `truncated_sources` |
| Structured logs | `--log-format json-lines` reads one JSON object per line into typed event fields |
| Explicit gaps | Truncation is reported through `missing_information`, never silently absorbed |
| MCP server | `runsift mcp` serves read-only tools over MCP stdio; nothing is executed, written, or sent to a model |
| Code binding | Stack frames carry `file:line`, and the `code_read` / `code_grep` tools turn that into the actual source |

A bundle that holds bytes is not yet an answer. The next layer extracts structure
and turns it into a conclusion a person or an agent can check:

| Capability | Current behavior |
|---|---|
| Structured extraction | `key=value` pairs in text logs and JSON objects both become typed `Event.fields` |
| Timestamps from fields | A `ts=` / `timestamp=` field orders events even when the line does not start with a time |
| Object tracing | `query --entity order_id=4821` returns one object's ordered timeline |
| Aggregation | `query --group-by field:code` turns twenty thousand lines into counts per value |
| Entity inventory | `query --entities` reports which keys identify an object and how many distinct values each key has; `--min-severity`, `--since`, `--grep`, and `--field` still apply |
| Diagnosis card | `card` prints the symptom, the anchor object, the first cause, the signals before it, the timeline, the impact, and the gaps |
| Coverage verdict | The card says `strong`, `partial`, or `weak` with reasons, so a reader knows whether to trust the rest |
| Explicit absence | A selected object with no failure events yields a `null` first cause plus an `object_has_no_failures` gap instead of borrowing another object's failure |
| Card in context | `ai/context.json` carries the card under `diagnosis`, so a model reads the conclusion before the raw events |

The criteria behind these sections, and what still counts as a gap, are documented
in [log analysis design](docs/log-analysis-design.zh-CN.md).

## Quick start

### Requirements

- Rust 1.85 or newer (Edition 2024)
- Linux, macOS, or another platform supported by the current dependencies
- Git is optional; RunSift also works outside a Git repository

### Build

```bash
git clone https://github.com/HHjoker/runsift.git
cd runsift
cargo build --release
```

The executable is generated at:

```text
target/release/runsift
```

### Import historical logs

Import one log that came back from a field incident:

```bash
./target/release/runsift import \
  --case-id field-4821 \
  /path/to/application.log
```

The original file is read-only. RunSift writes a new bundle under
`.runsift/cases/field-4821/` and prints the path to its `summary.md`.

Import several logs or a directory tree:

```bash
./target/release/runsift import \
  --case-id customer-crash-4821 \
  --recursive \
  ./field-logs/ ./gateway.log
```

Attach related evidence when available:

```bash
./target/release/runsift import application.log \
  --test-report gtest-results.xml \
  --debugger-report gdb-backtrace.txt \
  --core core.1234
```

Read the developer view, then optionally build local AI context:

```bash
less .runsift/cases/field-4821/summary.md

./target/release/runsift context \
  .runsift/cases/field-4821 \
  --token-budget 8000
```

### Capture a CTest run

Assume the C++ application writes spdlog output to
`build/logs/application.log`:

```bash
touch build/logs/application.log

./target/release/runsift run \
  --log build/logs/application.log \
  --output .runsift/runs \
  -- \
  ctest --test-dir build --output-on-failure
```

Everything after `--` is the original command. If CTest returns exit code `8`,
RunSift writes the evidence bundle and also returns `8`, making it safe to use
inside CI without hiding failures. Add `--keep failure` to skip writing a
bundle when the command succeeds, or `--keep never` when your CI system already
stores logs, so storage does not grow with every green run.

### Capture a regular executable

```bash
./target/release/runsift run \
  --log ./logs/service.log \
  -- \
  ./build/bin/service --config ./config/test.yaml
```

Without `--log`, RunSift still captures stdout, stderr, the exit status, and
Git context:

```bash
./target/release/runsift run -- ./build/bin/unit_tests
```

### Capture multiple log files

```bash
./target/release/runsift run \
  --log ./logs/parser.log \
  --log ./logs/statistics.log \
  --log ./logs/error.log \
  -- \
  ctest --test-dir build --output-on-failure
```

### Capture structured C++ test and runtime evidence

CTest can generate a JUnit XML report while RunSift captures the same run:

```bash
./target/release/runsift run \
  --test-report build/ctest-results.xml \
  --batch-id ci-4821 \
  -- \
  ctest --test-dir build \
    --output-on-failure \
    --output-junit build/ctest-results.xml
```

GoogleTest works with its XML output:

```bash
./target/release/runsift run \
  --test-report build/gtest-results.xml \
  --test-id parser-suite \
  -- \
  ./build/parser_tests --gtest_output=xml:build/gtest-results.xml
```

A test report is imported only when it was modified during the run or within
2 seconds before it started. Anything older is skipped and listed under
`stale_inputs` in `manifest.json`, so a leftover XML file cannot pass itself off
as this run's result.

ASan, UBSan, and TSan findings written to stderr are detected automatically.
Existing core dumps and debugger reports can be attached with `--core` and
`--debugger-report`:

```bash
runsift run \
  --core build/core.1234 \
  --debugger-report build/lldb-backtrace.txt \
  -- \
  ./build/parser_tests
```

RunSift records core metadata but does not copy a potentially large core file
or execute a debugger. The supplied GDB/LLDB text report is redacted and copied
into the bundle.

### Ask a bundle questions

Once a bundle exists, query it without loading the whole log:

```bash
# Which keys identify an object in this log, and how many values each has?
runsift query .runsift/runs/<run_id> --entities

# One object's timeline, in time order.
runsift query .runsift/runs/<run_id> --entity order_id=4821

# Errors only, grouped by the `code` field.
runsift query .runsift/cases/<case_id> --min-severity error --group-by field:code

# Machine-readable form for a script or an agent.
runsift query .runsift/runs/<run_id> --entity order_id=4821 --json
```

`--json` emits `runsift.event-query` v1. Matching events include their evidence
IDs, so any returned line can be resolved with `runsift cite`.

### Read the diagnosis card

```bash
runsift card .runsift/runs/<run_id>
runsift card .runsift/runs/<run_id> --output diagnosis.md   # also write Markdown
runsift card .runsift/runs/<run_id> --entity order_id=4821  # start from a chosen object
```

The card is built without a model and without executing anything. It states how
much of the log is structured enough to analyze, names the object the failure
falls on, picks the earliest failing event as a candidate cause (and says how
many failures preceded it), lists warnings within thirty seconds before it,
replays that object's timeline around the cause (instead of the first forty
lines), classifies what happened afterwards as retry, cascade, recovery,
terminal, or progress, reports silent windows of thirty seconds or more inside
that object's own timeline, separates new failures from recurring ones when a
baseline bundle is given, and lists what the evidence cannot answer. Every ID in
the card resolves through `runsift cite`.

```bash
runsift card .runsift/runs/<run_id> --baseline .runsift/runs/<last_good_run>
```

The card also refuses to blame the wrong object: with an explicit
`--entity order_id=404` that never fails, `first_cause` stays empty and the
card reports `requested_object_not_found` instead of borrowing another object's
failure.

### Compare a fix against the failing run

```bash
runsift compare .runsift/runs/<before> .runsift/runs/<after>
runsift compare before/ after/ --json
runsift compare before/ after/ -o comparison.md

# a batch that only counts records has no error event: reconcile it explicitly
runsift compare before/ after/ --batch A17 --profile examples/batch-profile.json
```

The comparison is evidence-only: both bundles must already exist, and no
command is re-run. It reports the outcome (`resolved`, `improved`, `unchanged`,
`worsened`, `regressed`, or `indeterminate` when the after-run captured no
events), the exit-code change, failed test cases that were fixed or broken, the
number of failing events, the patterns that appeared, disappeared, or changed
count, and the gaps that were closed or introduced. JSON output uses
`runsift.comparison` protocol version `1` (see
[docs/compare-v1.md](docs/compare-v1.md)).

### Build AI-ready context locally

After `run` or `import` creates a bundle, select its highest-signal evidence
under an approximate token budget:

```bash
runsift context .runsift/runs/<run_id> --token-budget 8000
```

For a historical case, pass `.runsift/cases/<case_id>` instead.

This writes `ai/context.json` and `ai/prompt.md`. It is local-only and does not
contact a model. The context records a `context_sha256` covering its contents
(but not the generation timestamp or token estimate), so a later reader can
check that it was not edited. For a machine-readable tool interface:

```bash
runsift context .runsift/runs/<run_id> --stdout
```

The context contains the diagnosis section described by `runsift card`, observed
facts, an intentionally empty hypothesis list, known evidence gaps, selected
evidence, and the exact response schema. The diagnosis is added before the raw
evidence, so even a small budget carries the conclusion. See the
[diagnostic context protocol](docs/diagnostic-context-v3.md).

### Analyze through an explicit adapter

Use any local command that reads a prompt from stdin and returns RunSift
analysis JSON on stdout:

```bash
runsift analyze .runsift/runs/<run_id> local -- \
  ollama run qwen3
```

Or use an OpenAI-compatible endpoint:

```bash
export OPENAI_API_KEY="..."

runsift analyze .runsift/runs/<run_id> openai \
  --model <MODEL> \
  --api-key-env OPENAI_API_KEY
```

The Responses API shape is the default. Use `--api chat-completions` for a
compatible server that only implements that endpoint. RunSift validates the
returned JSON and refuses to write findings or hypotheses without citations to
evidence selected into the context.

`analyze` reuses the `ai/context.json` already in the bundle instead of
rebuilding it, verifies its digest, and writes the exact prompt to
`ai/prompt.sent.md` before the adapter starts. `ai/analysis.json` records
`context_sha256`, `prompt_sha256`, and `prompt_file` alongside the analysis, so
you can prove what the model was shown. Pass `--rebuild-context` to regenerate
the context, for example after changing `--token-budget`.

## Exit codes

- `0`: the wrapped command succeeded;
- otherwise the wrapped command's own exit code, unchanged;
- `128 + N`: the command was killed by signal `N` (for example `137` for
  `SIGKILL`);
- `70`: RunSift itself failed (bad input, unreadable bundle, invalid analysis);
- `2`: command-line usage error.

`--keep` only controls whether a bundle is written; it never changes the exit
code.

## Evidence bundle

Live runs and historical cases use separate parent directories but share the
same downstream evidence interface:

```text
.runsift/runs/
└── run_<UTC-time>_<process-id>/
    ├── manifest.json
    ├── summary.md
    ├── events.jsonl
    ├── patterns.json
    ├── tests.json
    ├── diagnostics.json
    ├── crash.json
    ├── stdout.log
    ├── stderr.log
    ├── ai/
    │   ├── context.json
    │   ├── prompt.md
    │   ├── prompt.sent.md
    │   └── analysis.json
    ├── debugger/
    │   └── 000-lldb-backtrace.txt
    ├── tests/
    │   └── 000-ctest-results.xml
    └── logs/
        ├── 000-application.log
        └── 001-error.log

.runsift/cases/
└── case_<UTC-time>_<process-id>/
    ├── manifest.json
    ├── summary.md
    ├── events.jsonl
    ├── patterns.json
    ├── tests.json
    ├── diagnostics.json
    ├── crash.json
    └── logs/
        ├── 000-application.log
        └── 001-application.log.1
```

### `manifest.json`

Contains deterministic capture or import metadata:

- `schema_version` (currently `5`) and any skipped `stale_inputs`;
- `omitted_events` and `truncated_sources`, the explicit record of what the size
  limits removed;
- `capture_mode` (`live` or `import`);
- `run_id` for live evidence or `case_id` for historical evidence;
- optional command, arguments, and exit code when a live command was captured;
- optional `batch_id` and `test_id`;
- processing and observed-log time ranges;
- working directory;
- optional Git commit, branch, and working-tree state for live capture;
- original source paths, sizes, modification times, SHA-256 values, and copied artifacts;
- log sizes before and after collection;
- structured test, sanitizer, core, and debugger counts;
- generated artifact names.

### `events.jsonl`

Contains one structured event per line:

```json
{
  "event_id": "evt_3adf68923eead391",
  "seq": 0,
  "context": {
    "run_id": "run_ci_4821",
    "batch_id": "ci_4821",
    "test_id": "parser_suite"
  },
  "timestamp": "2026-07-30T02:00:01Z",
  "severity": "error",
  "source": "/var/log/application.log",
  "thread_id": "17",
  "logger": "parser",
  "message": "invalid record length 18 at offset 8192",
  "evidence": {
    "artifact": "logs/000-application.log",
    "source_path": "/var/log/application.log",
    "byte_start": 420,
    "byte_end": 527
  }
}
```

Events parsed from JSON-lines add a `fields` object with the remaining scalar
keys (request IDs, service names, batch numbers) that do not map to a first
class field.

Events are ordered by parsed timestamp, then by observation time, then by
`seq`, the collection order. Logs without timestamps therefore stay in file
order instead of falling back to a hash of the event ID.

Downstream findings should cite `event_id` instead of returning unverifiable
natural-language claims.

### `patterns.json`

Groups events whose structures match even when dynamic values differ:

```text
invalid record length 18 at offset 8192
invalid record length 21 at offset 17664
```

becomes:

```text
invalid record length <num> at offset <num>
```

Each pattern retains its count, severity, first and last observation times
(taken from event timestamps when the log has them), and representative event
IDs.

### `summary.md`

Provides a directly readable report containing:

- evidence type and source inventory;
- historical log time range when reliable timestamps exist;
- severity counts and high-signal event timeline;
- live command, exit status, and Git context when available;
- high-signal event patterns;
- representative evidence IDs;
- evidence-tracing guidance.

### C++ evidence files

- `tests.json` contains CTest/GoogleTest cases, status, duration, failure
  details, stable `test_id` values, and a reference to the redacted source XML
  copied under `tests/`.
- `diagnostics.json` contains structured ASan, UBSan, and TSan findings with
  stack frames and byte-addressable evidence.
- `crash.json` contains lightweight core-dump metadata and parsed GDB/LLDB
  reports.
- `ai/context.json` and `ai/prompt.md` contain the local, budgeted model handoff;
  `ai/analysis.json` is created only after an explicit adapter call and
  citation validation; `ai/prompt.sent.md` is the exact prompt the adapter
  received.

### `cite`: read evidence in context

Every ID in a bundle can be resolved back to the bytes that produced it:

```bash
runsift cite .runsift/runs/<run_id> evt_3adf68923eead391
runsift cite .runsift/runs/<run_id> evt_3adf68923eead391 --json
```

The output names the source file and byte range, then prints the original text
(redacted like the rest of the bundle). It resolves event, pattern, test,
sanitizer, core-dump, debugger-report, and run IDs, and `--max-chars` widens or
narrows the window.

### `mcp`: give an agent a read-only evidence surface

`runsift mcp` speaks the Model Context Protocol over stdin/stdout. An agent can
page through evidence and source instead of receiving the whole log:

```bash
runsift mcp --bundle .runsift/runs/<run_id>
```

| Tool | Purpose |
|---|---|
| `bundle_overview` | Compressed manifest: mode, command, exit code, sources, counts, limits |
| `bundle_context` | Build the token-budgeted diagnostic context without writing files |
| `evidence_cite` | Resolve one evidence ID to the exact artifact bytes |
| `evidence_search` | Search event messages, including INFO and unknown levels |
| `evidence_query` | Run a field/entity filter with grouping over the bundle |
| `evidence_compare` | Compare two bundles and return the same JSON as `runsift compare --json` |
| `diagnosis_card` | Return the diagnosis card as JSON, optionally anchored on an entity |
| `code_read` | Read source lines around a stack-frame `file:line` |
| `code_grep` | Search source with a regular expression and return `path:line` hits |

The server is read-only by construction: it never runs the wrapped command,
never calls a model adapter, and never writes into the bundle. A failed tool
call returns a JSON-RPC error; server misconfiguration exits `70`. JSON-RPC
batches are rejected with `-32600` rather than ignored, and the bounds the
server advertises (`max_chars`, `context_lines`, `limit`) are enforced.

## spdlog compatibility

RunSift currently uses heuristic parsing for common spdlog-style records:

```text
[2026-07-30T10:00:00+08:00] [error] [thread 17] parse failed
  at parser.cpp:42
```

For best results, include at least:

```text
timestamp | level | thread ID | module or logger | message
```

Timestamps with an explicit timezone are normalized to UTC. Common
timezone-less layouts (`%Y-%m-%d %H:%M:%S%.f`, `%Y-%m-%dT%H:%M:%S%.f`,
`%Y/%m/%d %H:%M:%S%.f`, Apache's `[Sun Dec 04 04:47:44 2005]`, and the compact
`YYMMDD HHMMSS` header Hadoop and C tools print) are interpreted as UTC and
marked as such; RunSift never guesses an unknown offset. Logs whose header has
no year at all (syslog) or keeps the epoch mid-line (BGL) are reported under
`missing_timestamps` instead of being given a guessed year.

The parsing and template behavior is measured against
[LogHub](https://github.com/logpai/loghub) samples; the method, results, and the
remaining gaps are in
[docs/loghub-eval.zh-CN.md](docs/loghub-eval.zh-CN.md).

Evidence selection is measured separately on
[LogChunks](https://github.com/au6677415-svg/LogChunks_RCA): 96 real CI failures
whose logs carry a human-labelled snippet explaining the failure. Within the same
byte budget RunSift's evidence covers 0.336 of those snippets against 0.227 for a
recency-blind keyword-line search, and 0.455 for a contiguous-segment baseline —
snippets are contiguous output, and that is the gap the measurements point at.
The method and numbers are in
[docs/logchunks-eval.zh-CN.md](docs/logchunks-eval.zh-CN.md).

### JSON-lines logs

`--log-format json-lines` accepts services that emit one JSON object per line
(bunyan, zap, logrus, and similar):

```bash
runsift import --log-format json-lines --output .runsift/cases/api api.log
```

`time`/`timestamp`/`ts` becomes the event timestamp, numeric `level` follows
bunyan/syslog thresholds (60+ critical, 50 error, 40 warn, 30 info, 20 debug,
10 trace), `msg`/`message` becomes the text, and the remaining scalar keys are
kept under `fields` (at most 24 keys, 256 bytes each). A line that is not valid
JSON degrades to a plain-text event instead of being dropped.


For a project-specific format, provide a JSON profile:

```bash
runsift run \
  --log build/logs/application.log \
  --log-profile examples/spdlog-profile.json \
  -- \
  ./build/parser_tests
```

The same profile can parse historical files:

```bash
runsift import --log-profile examples/spdlog-profile.json ./field-logs
```

The regular expression must define named `level` and `message` captures. It may
also define `timestamp`, `thread`, and `logger`. `timestamp_format` uses chrono
format syntax; a timezone is required when the timestamp itself has no offset.
See [`examples/spdlog-profile.json`](examples/spdlog-profile.json).

## Security and privacy

Generated bundles apply basic redaction by default for:

- `Authorization: Bearer ...`
- JWTs
- `api_key`
- `access_token` / `auth_token`
- `password` / `passwd`
- `secret`

The same redaction is applied to captured command arguments and is applied
again while building AI context, including when reading an older bundle.

Redaction can be disabled for a trusted, local-only workflow:

```bash
runsift run --no-redact -- ./build/bin/unit_tests
```

Review the bundle before uploading or sharing it. Pattern-based redaction
cannot guarantee removal of every project-specific secret.

`run`, `import`, and `context` never upload evidence. `import` does not modify
its source files and hashes the original bytes before writing redacted copies.
`analyze local` invokes only the provided process. `analyze openai` sends the
generated prompt to the configured base URL; API keys are read from the named
environment variable and are not stored in the bundle.

Original logs remain in their original locations. Evidence byte offsets refer
to those original files. If redaction changes text length, those offsets do not
refer to the redacted copies inside the bundle.

## Design principles

### Local first

Phase one requires no server, database, account, or cloud platform.

### Model agnostic

Bundles can be consumed by any AI, IDE, CI system, or custom analysis tool.
Core collection does not depend on a model provider.

### Facts before inference

RunSift-generated context keeps observed facts separate from model-generated
hypotheses and names missing information explicitly. A model may propose a root
cause, but its claims must cite selected evidence.

### Derived data never replaces evidence

Patterns and Markdown summaries are derived views. Important findings should
remain traceable to original events.

### Low intrusion

Phase one works through an external command wrapper and file reads. It does not
require replacing spdlog or modifying C++ business logic.

## Current limitations

- `run` collects only bytes appended while its wrapped command runs; use
  `import` to read complete existing files.
- Historical import currently accepts regular files and directories. Compressed
  `.gz`, `.zip`, and `.tar.gz` inputs are not yet expanded.
- A source file must remain stable while it is read; RunSift rejects files whose
  size or modification time changes during import.
- Imported text is processed in memory. `--max-events` and `--max-log-bytes`
  bound that memory, and anything dropped is recorded, but RunSift is not a
  streaming log platform.
- Offset-less timestamps are assumed to be UTC. If the producer used another
  zone, the timeline is shifted consistently but not corrected; pass a
  `--log-profile` with `timezone` when the format is known.
- Rotation families are accepted as multiple files but are not yet inferred or
  reordered by filename when their records lack timestamps.
- A shrinking file is treated as truncation or rotation and read from byte
  zero.
- Rename-based rotation recovery uses file identity on Unix-like systems and
  scans only the watched file's immediate directory.
- Copy-truncate rotation can be detected, but bytes written and removed before
  final collection cannot be recovered.
- CTest support currently consumes its JUnit XML output, not legacy
  `Testing/*/Test.xml`.
- GDB/LLDB must be run separately; RunSift imports their text reports and does
  not execute debugger commands.
- Core files are described but intentionally not copied into the bundle.
- Full source code and Git diffs are not copied into the bundle.
- Token counts use a deterministic provider-independent estimate, not a model's
  exact tokenizer.
- The OpenAI adapter is deliberately small and does not implement retries,
  streaming, conversation state, or provider-specific tool calls.
- `runsift mcp` exposes the read-only tool surface. It does not symbolicate raw
  addresses: stack frames are trusted only where the producer already emitted
  `file:line`.
- Windows builds, but CI and the integration tests currently assume a POSIX
  shell.
- `card` verdicts and the first-cause candidate are heuristic. Thresholds are
  experience-based, not calibrated against a labeled corpus yet.
- Entity keys come from parsed `key=value` pairs or structured JSON. A pure free
  text log yields no anchor and a `weak` verdict rather than a guessed one.
- There is no baseline comparison yet, so "this is new" versus "this is normal"
  still needs a person; `compare <before> <after>` is the next planned step.
- RunSift validates evidence IDs and response shape, but cannot prove that a
  model's interpretation is logically correct.
- RunSift never modifies source code.
- Collection and aggregation remain in-memory with hard caps. The first
  complete release targets Linux and macOS; Windows is not part of that scope.

## Roadmap

### Phase one: local evidence bundles

- [x] Wrap arbitrary commands
- [x] Capture stdout, stderr, and exit status
- [x] Incrementally collect selected log files
- [x] Parse common spdlog records
- [x] Reconstruct multiline events
- [x] Aggregate recurring patterns
- [x] Apply basic redaction
- [x] Record Git metadata
- [x] Generate JSONL, JSON, and Markdown bundles

### Phase two: C++ engineering context

- [x] Structured CTest and GoogleTest results
- [x] Configurable spdlog profiles
- [x] ASan, UBSan, and TSan parsers
- [x] GDB/LLDB and core-dump metadata
- [x] Context correlation using `run_id`, `test_id`, and `batch_id`
- [x] More reliable log-rotation tracking

### Phase three: AI context gateway

- [x] Evidence selection under a token budget
- [x] Explicit separation of facts, hypotheses, and missing information
- [x] Stable diagnostic context protocol for AI
- [x] Local-model and OpenAI-compatible adapters
- [x] Machine-readable CLI tool interface (`context --stdout`)
- [x] Required evidence citations in analysis results
- [x] Recorded context and prompt provenance for every analysis
- [x] `cite` for resolving evidence back to source bytes
- [x] Signal-accurate exit codes and `--keep` retention control

### Phase four: historical incident evidence

- [x] Complete historical log-file import
- [x] Multi-file and recursive-directory input
- [x] Source SHA-256, metadata, artifact, and byte-offset provenance
- [x] Historical time range and high-signal developer summary
- [x] Historical evidence support in `context` and `analyze`
- [x] Optional test, debugger, and core evidence attachment
- [ ] Compressed archive input
- [ ] Explicit incident anchors and time windows
- [ ] Rotation-family inference without timestamps

### Phase five: bounded capture, structured queries, and agent tools — delivered through 0.9

- [x] `--max-events` and `--max-log-bytes` with explicit `omitted_events` / `truncated_sources`
- [x] `--log-format json-lines` as the second structured source
- [x] `RecordSource` split from capture so a new format does not touch the collection loop
- [x] Read-only MCP stdio server: `bundle_overview`, `bundle_context`, `evidence_cite`, `evidence_search`, `evidence_query`, `diagnosis_card`, `code_read`, `code_grep`
- [x] Code binding from stack-frame `file:line` to source
- [x] `key=value` extraction, `query` (filter, group, entity inventory), and the `card` conclusion view
- [x] Coverage verdict and explicit gaps that say why a log cannot be analyzed
- [x] Diagnosis section inside the diagnostic context (protocol 3)
- [ ] Baseline diff against prior successful runs
- [ ] `failure_chain` product with stall and gap detection
- [ ] `runsift compare <before> <after>` verification loop

### Phase six: comparison and protocol stability — delivered in 1.0

- `runsift compare <before> <after>` with `runsift.comparison` protocol `1`
- Failure chains, silent windows, and baseline-aware pattern counts in the card
- Five injected-fault fixtures that assert first-cause recall inside an
  8,000-token context
- Frozen evidence, context, comparison, and MCP protocols, with the stability
  rules in [docs/protocols.md](docs/protocols.md) and the change history in
  [CHANGELOG.md](CHANGELOG.md)

### Phase seven: general ecosystem

- [ ] JUnit, pytest, and cargo test adapters
- [ ] CI integrations
- [ ] OpenTelemetry compatibility
- [ ] Pluggable inputs, parsers, and outputs

The roadmap communicates direction, not compatibility or delivery commitments.

## Stability and changes

- [Protocol stability in 1.0](docs/protocols.md): what the `1.x` promise covers
  and how deprecations work.
- [Evidence schema v5](docs/evidence-schema-v5.md): the frozen bundle format.
- [Migrating from 0.x](docs/migration-1.0.md), [changelog](CHANGELOG.md),
  [contributing](CONTRIBUTING.md), and [security policy](SECURITY.md).

## Development

The crate keeps production code and tests separate:

```text
src/
├── lib.rs          # reusable collection and parsing library
├── main.rs         # thin CLI entry point
└── *.rs            # production modules
tests/
├── support/        # shared test utilities
└── *.rs            # black-box integration tests
```

```bash
cargo fmt -- --check
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
```

The repository includes a simulated failed run:

```bash
mkdir -p /tmp/runsift-demo

./target/release/runsift run \
  --log /tmp/runsift-demo/application.log \
  --output /tmp/runsift-demo/runs \
  -- \
  sh examples/demo_failure.sh /tmp/runsift-demo/application.log
```

The example deliberately returns a non-zero exit code to verify that RunSift
does not mask a failed test.

The historical-import path can be exercised without running an application:

```bash
./target/release/runsift import \
  --case-id historical-demo \
  --output /tmp/runsift-cases \
  examples/historical_failure.log

less /tmp/runsift-cases/historical-demo/summary.md
```

Phase two has a C++-context demo with GoogleTest XML, a custom spdlog profile,
and a simulated ASan report:

```bash
mkdir -p /tmp/runsift-phase2
touch /tmp/runsift-phase2/application.log

./target/release/runsift run \
  --log /tmp/runsift-phase2/application.log \
  --log-profile examples/spdlog-profile.json \
  --test-report /tmp/runsift-phase2/gtest.xml \
  --output /tmp/runsift-phase2/runs \
  --batch-id demo-batch \
  --test-id parser-suite \
  -- \
  sh examples/demo_phase2_failure.sh \
    /tmp/runsift-phase2/application.log \
    /tmp/runsift-phase2/gtest.xml
```

Use the generated directory to exercise phase three without contacting a
model:

```bash
runsift context /tmp/runsift-phase2/runs/<run_id> --token-budget 8000
```

The same bundle answers questions and prints a conclusion:

```bash
runsift query /tmp/runsift-phase2/runs/<run_id> --entities
runsift query /tmp/runsift-phase2/runs/<run_id> --min-severity error --group-by field:code
runsift card /tmp/runsift-phase2/runs/<run_id>
```

## Contributing

RunSift is at an early stage. The following contributions are particularly
valuable:

- anonymized failure logs from real projects;
- CTest, GoogleTest, and spdlog format samples;
- edge cases involving rotation, crashes, and concurrent output;
- feedback on the evidence schema and privacy policy;
- build and test results from different platforms;
- fixtures that verify important root-cause evidence survives compaction.

Before submitting logs, remove private data. When opening an issue, include:

1. the command that was run;
2. the expected behavior;
3. the actual behavior;
4. a minimal log sample;
5. the operating system and Rust version.

## License

RunSift is licensed under the [Apache License 2.0](LICENSE).
