# Contributing to RunSift

Thanks for looking. RunSift is a small, dependency-light Rust project with a
strong bias toward verifiable output: no hidden execution, no hidden model
calls, and no claim without an evidence ID behind it.

## Getting started

```bash
git clone https://github.com/HHjoker/runsift
cd runsift
cargo build
cargo test
```

Requirements: Rust `1.85` or newer (edition 2024). The project runs on Linux and
macOS; Windows is not supported in the first complete release.

## Before you send a change

Run all three; CI runs exactly these on Ubuntu and macOS:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`clippy` on newer toolchains can add lints the local toolchain does not know;
if CI fails on a lint that is not reproducible locally, fix it rather than
allowing the warning.

## What belongs in a change

- **A failing test first.** Bug fixes need a test that fails before the fix and
  passes after it. Integration tests live in `tests/` and drive the real binary.
- **Fixtures over mocks.** For parsing changes, add a small log to
  `tests/fixtures/` with a comment describing the fault, and assert on the
  card, query, or context result rather than on internal structures.
- **No new dependency without a reason.** The dependency list is deliberately
  short; a new crate must replace existing code or unlock a capability that
  cannot be written in a hundred lines.
- **No hidden side effects.** Commands that are documented as read-only must
  not write to a bundle, run the wrapped command, or call a model. If a new
  command needs to do one of those, it needs its own name and documentation.

## Changing a protocol

Evidence schema, context protocol, comparison protocol, and the MCP surface are
frozen for `1.x`. Adding an optional field is allowed; changing or removing an
existing field requires a major release and a migration note in
[docs/protocols.md](docs/protocols.md) and `CHANGELOG.md`.

When you add a field:

1. Make it optional with `#[serde(default, skip_serializing_if = ...)]`.
2. Keep readers tolerant of older bundles (see
   [docs/evidence-schema-v5.md](docs/evidence-schema-v5.md)).
3. Update the protocol document, `CHANGELOG.md`, and both READMEs if the field
   is user-visible.

## Code style

- Comments explain **why**, not what. A comment that repeats the code is noise.
- Prefer returning errors over panicking. `bail!` with an actionable message is
  better than `unwrap`.
- Keep user-facing messages in English; the Chinese README is a translation,
  not a separate source of truth.
- Deterministic output matters: sort collections before serializing and keep
  wall-clock timestamps out of digests.

## Commits and pull requests

- One logical change per commit; the message states the problem and the fix.
- Reference the issue or incident when there is one.
- Pull requests should say what was tested and include the commands you ran.

## Reporting a bug

Include the RunSift version (`runsift --version`), the command you ran, the
bundle's `manifest.json` (redact paths if needed), and the evidence IDs that
show the problem. If the bug is about redaction, do **not** paste the leaked
secret; describe its shape.
