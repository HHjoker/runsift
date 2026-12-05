# Protocol stability in 1.0

RunSift `1.0` freezes four interfaces. They may grow optional fields, but
existing fields keep their meaning and existing readers keep working for the
whole `1.x` line.

| Protocol | Name and version | Written by | Frozen document |
|---|---|---|---|
| Evidence bundle | evidence schema `5` | `run`, `import` | [evidence-schema-v5.md](evidence-schema-v5.md) |
| Diagnostic context | `runsift.diagnostic-context` `3` | `context`, `bundle_context` | [diagnostic-context-v3.md](diagnostic-context-v3.md) |
| Analysis envelope | `runsift.analysis` `1` | `analyze` | [diagnostic-context-v3.md](diagnostic-context-v3.md) |
| Comparison | `runsift.comparison` `1` | `compare`, `evidence_compare` | [compare-v1.md](compare-v1.md) |
| MCP surface | transport `2024-11-05`, tools v1 | `mcp` | [mcp-v1.md](mcp-v1.md) |

## What "stable" promises

1. **Additive only.** A `1.x` release may add optional fields, new tool
   arguments (all optional, with the old behavior as default), and new tools.
   Removing a field, renaming one, changing its type, or changing what an
   existing value means requires `2.0`.
2. **Readers stay backward compatible.** A `1.x` binary reads every evidence
   schema from `2` through the current version, and every context protocol from
   `2` through the current version. Old bundles stay citable.
3. **Byte-stable output for the same input.** Given the same bundle and the same
   flags, `card`, `query`, `cite`, `compare`, and `context` produce identical
   JSON. Timestamps that would break this (`generated_at`) are excluded from
   digests, and context digests are computed over the deterministic body.
4. **No hidden execution.** `compare`, `card`, `query`, `cite`, `context`, and
   every MCP tool never run the wrapped command, never call a model, and never
   write into a bundle.

## What it does not promise

- Event and pattern IDs are stable for the same input, not across releases that
  change parsing or normalization rules.
- Timestamps in the analysis envelope and in `prompt.md` metadata are wall-clock
  values and are not part of any digest.
- The Rust library API is not frozen in `1.0`; the CLI and the on-disk formats
  are. Treat the crate as a binary distribution unless you pin a version.
- Windows is not part of the first complete release. Live capture uses Unix
  process groups and signals behind `#[cfg(unix)]`; the evidence format itself
  is platform-neutral, so a Windows port only needs a different capture layer.

## Deprecation

A deprecated flag or field keeps working for the rest of `1.x` and is removed
no earlier than `2.0`. Deprecations are listed in [CHANGELOG.md](../CHANGELOG.md)
in the release that introduces them.

## Versioning

`MAJOR.MINOR.PATCH` follows semver for the CLI and the formats:

- `PATCH`: bug fixes that do not change output for correct inputs.
- `MINOR`: new commands, tools, flags, optional fields.
- `MAJOR`: removal or semantic change of an existing field or flag.
