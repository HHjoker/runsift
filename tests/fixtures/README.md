# Injected-fault fixtures

Each log contains exactly one injected fault and the lines a human needs to
name it. They are the acceptance set for the diagnosis card: a fixture passes
when the card names the right object, the first failing event, and reports the
structural problem the log has.

| Fixture | Fault | Object | First cause (contains) | Expected gap |
|---|---|---|---|---|
| `broken-record.log` | corrupt record after a sequence gap | `batch_id=4821` | `checksum mismatch` | — |
| `pool-exhaustion.log` | connection pool drained, requests time out | `request_id=r7f2` | `acquire timeout` | — |
| `retry-storm.log` | a retry loop that only ends in abandonment | `task_id=t-88` | `upstream failed` | — |
| `silent-drop.log` | the transform step logs nothing for 90s | `job_id=job-31` | `transform failed` | `log_silence` |
| `clock-skew.log` | a host clock jumps back two hours mid-run | `shard_id=7` | `write failed` | `non_monotonic_timestamps` |

The tests in `tests/fixtures.rs` import each file, build the card, and check
that the first cause is also citable from an 8000-token context, so the
fixtures fail when the card or the budget selection regresses.
