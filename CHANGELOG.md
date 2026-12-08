# Changelog

All notable changes to RunSift are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project
follows [semantic versioning](https://semver.org/spec/v2.0.0.html) for the CLI
and on-disk formats. See [docs/protocols.md](docs/protocols.md) for what the
`1.x` stability promise covers.

## [1.2.0] - 2026-12-08

Evidence selection and `runsift compare` gained what an external evaluation
found missing. The evaluation used [LogChunks](https://github.com/au6677415-svg/LogChunks_RCA)
(96 real CI failures with human-labelled snippets) and the repository's own A17
shortfall case; the numbers are in
[docs/logchunks-eval.zh-CN.md](docs/logchunks-eval.zh-CN.md). No on-disk format
broke: evidence schema `5`, context protocol `3`, analysis `1`, comparison `1`,
and MCP v1 are unchanged; `comparison` only gained an optional `batch` object.

### Fixed

- Pattern evidence now carries the **original bytes and message of a
  representative event** instead of the normalized template. A template folds
  `order_id=4821` into `<num>`, so its text could never match the log line it
  summarized; the evidence also cites bytes that resolve back to
  `events.jsonl`. On the LogChunks set this moved within-budget snippet coverage
  from 0.245 to 0.336 against a keyword-line baseline of 0.227.
- Events carrying failure keywords rank above pattern summaries, and each
  failure anchor contributes up to six preceding events, so the lines explaining
  a failure are selected instead of an isolated error line.
- Evidence content is truncated at 1,200 characters instead of 4,000, fitting
  more evidence into the same token budget.

### Added

- `runsift compare --batch <ID> --profile <PATH>`: reconciles a batch in both
  bundles through the batch profile and decides the outcome from the stage
  counts. A reconciling shortfall before and none after is `resolved`, the
  reverse is `regressed`, and a missing confirming stage on either side is
  `indeterminate` — a gap in the evidence is not a fix. Without `--batch` a
  count-only failure still compares as `unchanged`.
- `tests/a17.rs`: the five A17 acceptance cases (complete, missing
  confirmation, fixed, incomplete fix, no batch profile) as integration tests.
- `tests/selection.rs`: evidence selection keeps verbatim failure lines, the
  lines right before a failure, and failure text in logs with no severity
  column.
- `examples/logchunks-fetch.sh` and `examples/logchunks-eval.py`: fetch the
  LogChunks data and reproduce the evaluation, including keyword-line and
  contiguous-segment baselines within the same byte budget.

## [1.1.0] - 2026-12-08

Template normalization and timestamp parsing improved after evaluating RunSift on
[LogHub](https://github.com/logpai/loghub) samples; see
[docs/loghub-eval.zh-CN.md](docs/loghub-eval.zh-CN.md) for the measurements. No
on-disk format changed: evidence schema `5`, context protocol `3`, analysis `1`,
comparison `1`, and MCP v1 are unchanged.

### Fixed

- Patterns no longer keep a digit run inside an identifier (`blk_-6952295868487656571`,
  `R02-M1-N0`) or a signed number (`-1`) as part of the template. On the 2,000-line
  LogHub HDFS sample this dropped the pattern count from 1,131 to 22 against 14
  ground-truth templates; BGL went from 1,831 to 461 against 120, and Windows from
  951 to 74 against 50.
- Syslog and Apache wall-clock headers (`Jun 14 15:16:01`,
  `[Sun Dec 04 04:47:44 2005]`) are folded into `<timestamp>` when normalizing a
  message, instead of giving one template per minute.

### Added

- Parses Apache error-log timestamps (`[Sun Dec 04 04:47:44 2005]`) and compact
  Hadoop/C timestamps (`081109 203615 148`, read as `YYMMDD HHMMSS`). Logs whose
  header has no year (syslog) or puts the epoch mid-line (BGL) are still reported
  as `missing_timestamps` rather than given a guessed year.
- `examples/loghub-eval.sh`: imports a directory of labelled log samples and
  prints a TSV of verdict, timestamps, pattern count, ground-truth template count,
  anchor, first cause, and gaps.

## [1.0.0] - 2026-12-05

The first complete release: capture or import a failure, turn it into
structured, citable evidence, name the object and the first failing event,
compare a fix against the failing run, and hand an agent a read-only surface for
all of it — without running a model by default.

### Frozen

- Evidence schema `5` ([docs/evidence-schema-v5.md](docs/evidence-schema-v5.md)).
  Bundles with schema `2`–`4` remain readable.
- Diagnostic context protocol `3` and analysis envelope protocol `1`
  ([docs/diagnostic-context-v3.md](docs/diagnostic-context-v3.md)). Context
  protocol `2` is still accepted.
- Comparison protocol `1` ([docs/compare-v1.md](docs/compare-v1.md)).
- MCP surface v1 ([docs/mcp-v1.md](docs/mcp-v1.md)): nine read-only tools.
- Stability rules and deprecation policy ([docs/protocols.md](docs/protocols.md)).

### Added

- `runsift compare <before> <after>`: resolved / improved / unchanged /
  worsened / regressed / indeterminate, with exit-code, failed-test, failing
  event, pattern, and gap changes. Evidence-only; it never re-runs a command.
- Diagnosis card `chain`: retry, cascade, recovery, terminal, or progress
  classification for the events after the first cause.
- Diagnosis card `stalls`: silent windows of 30 seconds or more inside the
  failing object's timeline.
- `card --baseline <bundle>`: marks recurring patterns and lists new versus
  no-longer-failing ones.
- `non_monotonic_timestamps` gap: backwards clocks are detected in captured
  byte order, not timestamp order.
- Five injected-fault fixtures under `tests/fixtures/` and `tests/fixtures.rs`
  acceptance tests: first-cause recall inside an 8,000-token context, verdicts,
  gaps, and deterministic card output.
- `CONTRIBUTING.md` and `SECURITY.md`.

### Changed

- The `README` now documents the `1.x` stability boundary instead of warning
  that formats may change before `1.0`.

## [0.9.0] - 2026-12-05

### Added

- `compare` command and `evidence_compare` MCP tool, comparison protocol `1`.
- Card failure chain, silent windows, baseline-aware pattern counts, and
  byte-order clock-skew detection.
- Injected-fault fixtures and acceptance tests.

## [0.8.1] - 2026-12-05

### Fixed

- Secret redaction bypasses: underscore keys (`SECRET_KEY`), JSON keys
  (`"password": ...`), nested JSON values, Basic auth, and `auth Token`
  headers are now redacted.
- Live capture no longer records structured credential fields in clear text.
- The diagnosis in `context.json` only cites evidence that is inside the token
  budget; diagnosis evidence is selected first and a too-small budget is an
  actionable error instead of a broken contract.
- Timeline truncation, cross-object first causes, anchor tie-breaking,
  top-pattern ordering, unattributed-failure accounting, and multi-entity
  requests.
- Truncated sources no longer produce half a record; timestamps accept more
  encodings and are rejected outside 1970–2100.
- MCP batch requests return `-32600` instead of being dropped, and advertised
  argument bounds are enforced.

## [0.8.0] - 2026-12-05

> Note: the CI run for this tag fails on a lint that newer clippy versions added
> (`unnecessary_sort_by`); the code fix shipped in `0.8.1`. Use `0.8.1` or newer.

### Added

- Structured extraction of `key=value` and JSON-lines fields, including
  timestamp and message discovery from fields.
- `runsift query`: field/entity filters, grouping (`field:<key>`,
  `--entities`), and JSON output.
- `runsift card`: verdict and coverage, anchor object, candidate first cause,
  signals, timeline, impact, and gaps.
- `diagnosis` section in the AI context (context protocol `3`).
- MCP tools `evidence_query` and `diagnosis_card`.

## [0.7.0] - 2026-12-05

### Added

- `--max-events`, `--max-log-bytes`, bounded collection, and recorded
  `omitted_events` / `truncated_sources`.
- `RecordSource` parsing interface and `--log-format json-lines`.
- Read-only MCP stdio server with bundle, evidence, and source tools.
- `event.fields`, evidence schema `5`.

## [0.6.0] - 2026-11-16

### Added

- Verifiable evidence: `event.seq`, `context_sha256`, `prompt_sha256`,
  `prompt.sent.md`, `--rebuild-context` reuse of `ai/context.json`, and
  `runsift cite`.
- Test-report freshness checks and `stale_inputs`.
- Signal-faithful exit codes (`128 + N`) and internal errors as `70`.

## [0.5.0] - 2026-11-14

### Added

- Historical log import, read-only evidence inspection, case batches, and
  local investigation.
