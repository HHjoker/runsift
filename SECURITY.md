# Security policy

RunSift reads logs and process output that frequently contains credentials,
tokens, paths, and customer data. It is designed for local use on a developer
machine or CI runner; it does not upload anything by itself.

## Supported versions

Security fixes land on the latest `1.x` release. Older pre-`1.0` releases are
not supported.

## Reporting a vulnerability

Report privately through GitHub's security advisory feature on
`github.com/HHjoker/runsift` (Security → Advisories → Report a vulnerability).
Do not open a public issue for a leak or a bypass. Please include:

- the RunSift version and platform,
- the smallest input that reproduces the problem (a log line shape is enough;
  never paste the real secret),
- whether the leak reaches `events.jsonl`, `patterns.json`, `summary.md`,
  `logs/*`, `ai/context.json`, or an MCP response.

Expect an acknowledgement within a few days. Fixes are released as `1.x` patch
versions with a note in [CHANGELOG.md](CHANGELOG.md).

## What redaction covers

Default redaction is applied to captured stdout/stderr, imported log text, and
structured field values, before anything is written to a bundle:

- bearer, basic, and `auth token` style credentials;
- JWT-shaped tokens;
- PEM private key blocks;
- `key=value`, `key: value`, and JSON-shaped credentials whose key contains
  `secret`, `token`, `password`, `passwd`, `api_key`, `access_key`,
  `private_key`, `authorization`, `cookie`, or `session_key`, including
  underscore-joined and nested JSON forms.

## What it does not guarantee

- Redaction is best effort. An unrecognized format, an obfuscated value, or a
  credential in a free-text sentence can still pass through.
- Evidence offsets point at the **original** artifact bytes, and artifacts are
  copies of what RunSift read. Treat a bundle as sensitive even after
  redaction, and scrub or delete it before sharing.
- `--no-redact` (when available) disables the default pass and is for trusted
  inputs only.
- The MCP server is local stdio; it does not authenticate clients. Do not expose
  it over a network socket.

## Operational advice

- Keep bundles out of public artifacts unless you have reviewed them.
- `runsift cite` and the MCP tools return original bytes; that is the point, and
  it is also why a bundle is as sensitive as the logs it came from.
- On shared CI, restrict artifact retention for bundles from untrusted inputs.
