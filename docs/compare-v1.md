# Comparison protocol v1

`runsift compare` answers one question: **did the failure go away, or did it
move?** It compares two evidence bundles that already exist and never re-runs
either command, so the answer is a statement about captured evidence rather
than a fresh test result.

- Protocol name: `runsift.comparison`
- Protocol version: `1`
- Produced by: `runsift compare <before> <after>` and the MCP tool
  `evidence_compare`
- Written to: stdout, or the file given with `-o`/`--output` when `--json` is
  absent

## Inputs

Two bundle directories produced by `runsift run`, `runsift import`, or another
RunSift release that writes evidence schema `2` or newer. Both are loaded with
the same reader as `context`/`card`, so a schema mismatch is an error instead of
a silent empty comparison.

## Output

```json
{
  "protocol": "runsift.comparison",
  "protocol_version": 1,
  "before": { "correlation_id": "…", "capture_mode": "live", "exit_code": 7,
              "events": 203, "failing_events": 3, "failed_tests": 1,
              "sanitizer_findings": 1, "verdict": "strong",
              "anchor": "order_id=4821", "first_cause": "payment declined" },
  "after":  { "correlation_id": "…", "capture_mode": "live", "exit_code": 0,
              "events": 198, "failing_events": 0, "failed_tests": 0,
              "sanitizer_findings": 0, "verdict": "strong",
              "anchor": null, "first_cause": null },
  "outcome": "resolved",
  "summary": "2 failing events before, 0 after",
  "exit_code": { "before": 7, "after": 0 },
  "failed_tests": { "before": 1, "after": 0, "fixed": ["Suite.Case"], "broken": [] },
  "failing_events": { "before": 2, "after": 0 },
  "patterns": {
    "appeared": [],
    "disappeared": [ { "template": "acquire timeout", "severity": "error" } ],
    "changed": [ { "template": "retry <num>", "severity": "warn", "before": 8, "after": 0 } ]
  },
  "gaps": { "resolved": ["missing_tests"], "introduced": [] }
}
```

`outcome` is one of:

| Value | Meaning |
|---|---|
| `resolved` | The before-run had failing evidence, the after-run has none |
| `regressed` | The before-run was clean, the after-run has failing evidence |
| `improved` | Both have failures, and the after-run scores lower |
| `worsened` | Both have failures, and the after-run scores higher |
| `unchanged` | Both have the same score |
| `indeterminate` | The after-run captured zero events; absence of evidence is not a fix |

The score is deliberately simple and documented: failing events, plus five per
failed test case, plus five per sanitizer finding, plus ten when the exit code
is non-zero. It only exists to order two already-failing runs; it is not a
quality metric.

## Determinism

Field order follows the Rust struct definitions; arrays are sorted (patterns by
template, tests by name, gaps by ID). The same two bundles always produce
byte-identical JSON, so comparisons can be stored, diffed, or hashed.

## Limits

- No baseline discovery: `compare` never guesses which run was "good".
- No timing claims: it reports captured evidence, not the absence of bugs.
- Changed counts are compared per normalized template, not per event identity.
