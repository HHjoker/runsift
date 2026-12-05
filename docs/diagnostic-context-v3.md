# RunSift diagnostic context protocol v3

`runsift.diagnostic-context` version `3` is the current handoff for live
captures and historical incident imports. It is built from evidence schema
versions `2` through `5`. Version `2` contexts remain readable; the only
difference is that version `3` adds the `diagnosis` section.

## What version 3 adds

A context used to open with raw evidence, which forced the model to spend its
budget rediscovering what the bundle already knew. Version 3 puts the
`runsift card` conclusion first, under `diagnosis`:

```json
"diagnosis": {
  "verdict": "strong",
  "reasons": ["100% of events carry structured fields"],
  "coverage": {
    "events": 412,
    "with_fields": 412,
    "with_entity": 412,
    "field_ratio": 1.0,
    "entity_ratio": 1.0,
    "timestamp_ratio": 1.0
  },
  "outcome": "`./payment-service --scenario decline` failed with exit code 7",
  "exit_code": 7,
  "failed_tests": [],
  "error_events": 2,
  "first_cause": {
    "event_id": "evt_1a2b3c4d",
    "observed_at": "2026-09-01T03:00:04.100Z",
    "severity": "error",
    "message": "payment declined",
    "details": { "order_id": "4821", "code": "51", "expected": "1999", "actual": "0" },
    "reason": "first failing event in the bundle"
  },
  "anchor": {
    "key": "order_id",
    "value": "4821",
    "events": 11,
    "errors": 2,
    "authoritative": true
  },
  "before_the_failure": [],
  "affected_entity_values": 1,
  "top_patterns": [{ "template": "payment declined code=<code> order=<num>", "count": 206 }],
  "field_distributions": [{ "key": "code", "values": [{ "value": "51", "events": 2, "errors": 1 }] }],
  "gaps": [{ "id": "missing_tests", "description": "No structured CTest/GoogleTest report was provided" }]
}
```

The section is compact on purpose: it carries no timeline and no raw text beyond
short excerpts. Every `event_id` in it is present in
`response_contract.allowed_evidence_ids`, so a model can cite the conclusion and
a reader can resolve it with `runsift cite`.

## Invariants

- `run`, `import`, `context`, and `card` perform no model or network call.
- Historical import never invents a command, exit status, Git revision, or
  process lifetime. Those fields are `null` and the gap is listed under
  `missing_information`.
- `facts` are observations or deterministic transformations of bundle data.
- `diagnosis` is deterministic for a given bundle: it is computed from parsed
  events, not from a model and not from wall-clock time.
- RunSift leaves `hypotheses` empty; inference belongs to the analyzer.
- Every model finding and hypothesis must cite at least one selected evidence
  ID from `response_contract.allowed_evidence_ids`.
- `context_sha256` covers every context field except `generated_at`,
  `budget.estimated_tokens`, and itself, so rebuilding a context from the same
  bundle always reproduces the same digest. The diagnosis is part of the digest.
- `budget.estimated_tokens` includes the diagnosis, so it is never silently free.
- The diagnosis cites evidence, so that evidence is promoted ahead of other
  candidates: a budget too small to hold the first cause is rejected with an
  actionable error instead of shipping a context whose conclusion cannot be
  cited. Budgets below roughly 2000 tokens rarely fit a diagnosis plus its
  evidence; the protocol minimum of 600 is a floor, not a working budget.
- `analyze` reuses the bundle's `ai/context.json` after verifying that digest and
  the recorded protocol; a version 2 context is accepted, a context from another
  protocol is rejected with a `--rebuild-context` remedy.

## Shape

The rest of the document is unchanged from
[version 2](diagnostic-context-v2.md): `source`, `budget`, `subject`, `facts`,
`hypotheses`, `missing_information`, `evidence`, and `response_contract`. The
`diagnosis` field appears between `subject` and `facts`, and is omitted entirely
when a bundle carries no events.
