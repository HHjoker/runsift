# Migrating to RunSift 1.0

`1.0` does not break bundles written by `0.6`–`0.9`; it freezes them instead.
This guide lists what changed, what still works, and what to do if you wrote
scripts against pre-`1.0` behavior.

## Bundles you already have

| Written by | Evidence schema | Still readable | Notes |
|---|---|---|---|
| `0.6.x` | 4 | yes | `seq` is present; `fields` is absent |
| `0.7.x`–`0.9.x` | 5 | yes | fully understood |
| `0.5.x` | 3 | yes | `seq` is backfilled from file order |
| `0.3.x`–`0.4.x` | 2 | yes | no `capture_mode`; treated as `live` only when a command is present |

Nothing has to be migrated. A bundle is a directory of plain files; `1.0` only
adds readers.

## Contexts and analyses you already have

- `ai/context.json` from `0.8`/`0.9` uses diagnostic-context protocol `3` and is
  read as-is.
- Contexts from `0.6`/`0.7` use protocol `2`, which `1.0` still accepts.
- `ai/analysis.json` uses analysis protocol `1` in every release so far; it is
  unchanged.
- If you want the new `diagnosis` section (chain, stalls, baseline), regenerate:
  `runsift context <bundle> --force`.

## Command-line changes to know about

| Change | What to do |
|---|---|
| `runsift card` now emits `chain`, `stalls`, and (with `--baseline`) `baseline` | Nothing; new optional keys |
| `runsift compare` is new | Use it on two existing bundles; it never re-runs anything |
| `query --limit` is validated as `1..=100` | Pass a value in range; `0` is now an error |
| MCP advertises nine tools | Clients that listed tools dynamically need no change; hard-coded lists need `evidence_compare` |
| `runsift mcp` rejects JSON-RPC batches with `-32600` | Send one request per line |
| Internal errors still exit `70`; wrapped commands still exit `128 + N` on signals | Nothing |

## Scripts that parse JSON

The four stable JSON surfaces are:

- evidence bundle files (`manifest.json`, `events.jsonl`, `patterns.json`),
- `ai/context.json` (`runsift.diagnostic-context` `3`),
- `ai/analysis.json` (`runsift.analysis` `1`),
- `runsift compare --json` (`runsift.comparison` `1`).

All may gain optional keys, and arrays are sorted deterministically. Parse by
key, ignore unknown keys, and do not assume field order or the absence of new
optional fields.

## If you embedded the library

The Rust API is not covered by the stability promise in `1.0`. Pin an exact
version (`runsift = "=1.0.0"`) and expect small signature changes between
minor releases. The CLI and the on-disk formats are the stable boundary.

## Windows

Not supported in `1.0`. The evidence format is platform-neutral; live capture
uses Unix process groups and signals behind `#[cfg(unix)]`, so a port only needs
a different capture layer. Import, query, card, compare, context, cite, and the
MCP server do not depend on Unix process control and are the natural first
targets if you want to run on Windows.
