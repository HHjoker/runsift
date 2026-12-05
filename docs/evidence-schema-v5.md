# Evidence schema v5

This document freezes the on-disk bundle format that RunSift `1.0` writes and
reads. Schema version `5` was introduced in `0.7.0` and is unchanged in `1.0.0`.

Bundles with schema versions `2`, `3`, and `4` remain readable. A reader must
not assume that fields added in later versions are present; every field marked
*optional* below is absent or `null` in older bundles.

## Version history

| Schema | Release | Added |
|---|---|---|
| 2 | 0.3.0 | `correlation` context (`run_id`, optional `batch_id` / `test_id`) |
| 3 | 0.5.0 | `manifest.capture_mode` (`live` or `import`) |
| 4 | 0.6.0 | `event.seq`, `manifest.stale_inputs` |
| 5 | 0.7.0 | `event.fields`, `manifest.omitted_events`, `manifest.truncated_sources` |

## Layout

```
<bundle>/
  manifest.json
  events.jsonl
  patterns.json
  summary.md
  logs/
    000-<name>.log
  tests/
    000-<name>.xml
  debugger/
    <name>.txt
  ai/                      # written by context / analyze, not by run
    context.json
    prompt.md
    prompt.sent.md
    analysis.json
```

`logs/`, `tests/`, and `debugger/` are optional. `events.jsonl` is one JSON
object per line and is always present, even when it is empty.

## `manifest.json`

| Field | Type | Notes |
|---|---|---|
| `schema_version` | number | `5` for new bundles; readers accept `2`–`5` |
| `capture_mode` | string | `live` or `import`; absent in schema `2` |
| `run_id` | string | Stable ID of the captured run |
| `case_id` | string? | Set by `import --case-id` |
| `context` | object | `{run_id, batch_id?, test_id?}` (schema `2`+); `correlation_id` mirrors `run_id` |
| `started_at`, `finished_at` | timestamp | UTC, RFC 3339 |
| `working_directory` | string | Directory the command ran in |
| `command` | object? | Live runs only: `program`, `args`, `exit_code`, `success`, `duration_ms` |
| `redacted` | bool | Whether default redaction was applied to captured text |
| `git` | object? | `root`, `commit`, `branch`, `dirty`, `changed_files` |
| `sources` | array | `path`, sizes, `collected_bytes`, reset/rotation flags, segments, `sha256` |
| `event_count`, `pattern_count` | number | Counts after capping |
| `test_count`, `failed_test_count` | number | Imported CTest/JUnit cases |
| `diagnostic_count`, `core_dump_count`, `debugger_report_count` | number | C++ evidence |
| `log_profile` | object? | `--log-profile` timestamps/levels |
| `stale_inputs` | string[] | Inputs older than the run (schema `4`+, omitted when empty) |
| `omitted_events` | number | Events dropped by `--max-events` (schema `5`, omitted when `0`) |
| `truncated_sources` | string[] | Sources capped by `--max-log-bytes` (schema `5`, omitted when empty) |
| `artifacts` | string[] | Bundle-relative files that were written |

`correlation_id` is the documented name of a run's identity in the AI context
protocol; the manifest field is `run_id` and the two values always match.

## `events.jsonl`

| Field | Type | Notes |
|---|---|---|
| `event_id` | string | `evt_` + 16 hex chars; stable for the same input |
| `context` | object | `{run_id, batch_id?, test_id?}` (schema `2`); `correlation_id` mirrors `run_id` |
| `seq` | number | Capture order within the bundle (schema `4`+) |
| `observed_at` | timestamp | When RunSift saw the bytes; used when the line has no timestamp |
| `timestamp` | timestamp? | Parsed from the line, never invented |
| `severity` | string | `trace`/`debug`/`info`/`warn`/`error`/`critical`/`unknown` |
| `source` | string | Logical source name (for example `stdout`, `stderr`, a log path) |
| `thread_id`, `logger` | string? | Parsed when present |
| `message` | string | The message a human reads; for JSON-lines it is `msg`/`message`/… |
| `fields` | object | Structured `key=value` or JSON scalar fields (schema `5`, omitted when empty) |
| `evidence` | object | `artifact`, `source_path`, `byte_start`, `byte_end`, optional `artifact_range` |

Events are written in `(timestamp or observed_at, seq)` order. `byte_start` and
`byte_end` always refer to the artifact on disk, so `cite` can return the exact
bytes even when `message` was normalized or redacted.

## `patterns.json`

Each pattern has `pattern_id`, `severity`, `template`, `count`,
`first_observed_at`, `last_observed_at`, and `representative_event_ids`. The
template is a normalized form of the message: timestamps, numbers, hex
addresses, UUIDs, IPs, and (schema `5`) structured field values become
placeholders. Patterns are therefore stable across runs, which is what makes
baseline and comparison meaningful.

## Compatibility rules

1. A reader accepts `2 <= schema_version <= 5`. It never rejects an older
   bundle for missing newer fields.
2. A reader backfills `seq` from file order only when `schema_version < 4`, so
   a schema `4` bundle with real capture order is never renumbered.
3. `fields` is redacted before it is written: values whose key looks like a
   credential become `<redacted>`, and every other value runs through the same
   text redactor as messages.
4. Adding an optional field is a compatible change and does not bump the
   schema version when the field can be derived. Anything that changes the
   meaning of an existing field requires a new version.
5. The AI context protocol reads this format through `ai::EvidenceBundle::load`;
   `CONTEXT_PROTOCOL_VERSION` is independent and versioned separately.

## Migration

Use `runsift import` to rebuild old raw logs, or keep old bundles: they stay
readable. `ai/context.json` written by `0.8`–`0.9` uses context protocol `3`,
which `1.0` still reads. Re-generating a context from an old bundle is always
safe; `analyze --rebuild-context` does it in place.
