#!/usr/bin/env python3
"""Measure whether RunSift's selected evidence covers a known failure snippet.

This is the evaluation from docs/logchunks-eval.zh-CN.md: it does **not** call a
model. For every labelled build in the LogChunks sample it:

1. imports the log into a bundle,
2. asks `runsift context --token-budget 8000` for its evidence (the first five
   entries are the selection under test),
3. resolves each selected entry with `runsift cite` (this is the "can I get
   back to the original bytes" check),
4. builds two baselines over the same log: the first five lines that match a
   failure keyword, and the five highest-scoring fixed-size segments,
5. checks how much of the human-labelled RCA snippet each selection covers.

Matching is line based: the snippet is split into distinctive lines, ANSI codes
are removed, whitespace is collapsed, and a line counts as covered when it
appears verbatim in the selected text. Coverage is the fraction of snippet lines
found; a build is a hit when at least one line is found.

Usage:
    examples/logchunks-eval.py --logs-dir /tmp/LogChunks_RCA/Datasets \
        --runsift target/release/runsift --out /tmp/logchunks-eval.json

The dataset is the LogChunks sample mirrored at
https://github.com/au6677415-svg/LogChunks_RCA (see
examples/logchunks-fetch.sh).
"""

from __future__ import annotations

import argparse
import csv
import glob
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

ANSI = re.compile(r"\x1b\[[0-9;]*[A-Za-z]|\[\d{1,3}(?:;\d+)*m")
KEYWORD = re.compile(
    r"error|fail|exception|panic|assert|fatal|denied|timeout|undefined|cannot|unable",
    re.IGNORECASE,
)
SPACES = re.compile(r"\s+")


def normalize(text: str) -> str:
    text = ANSI.sub("", text)
    for escaped, plain in (("&gt;", ">"), ("&lt;", "<"), ("&amp;", "&")):
        text = text.replace(escaped, plain)
    return text


def normalized_lines(text: str) -> list[str]:
    return [SPACES.sub(" ", line).strip() for line in normalize(text).splitlines()]


def probe_lines(snippet: str, minimum: int = 12) -> list[str]:
    """The snippet lines worth searching for."""
    lines = normalized_lines(snippet)
    wanted = [line for line in lines if len(line) >= minimum]
    return wanted or [line for line in lines if line]


def coverage(probe: list[str], selected: list[str]) -> float:
    if not probe:
        return 0.0
    haystack = "\n".join(selected)
    found = sum(1 for line in probe if line in haystack)
    return found / len(probe)


def run_cli(binary: str, *args: str, check: bool = True) -> str:
    result = subprocess.run(
        [binary, *args], capture_output=True, text=True, check=False
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            f"runsift {' '.join(args)} failed ({result.returncode}): "
            f"{result.stderr.strip()[:300]}"
        )
    return result.stdout


def evaluate_build(
    runsift: str, log_path: str, snippet: str, workdir: str, budget: int
) -> dict:
    case_id = os.path.splitext(os.path.basename(log_path))[0]
    bundle_root = os.path.join(workdir, case_id)
    shutil.rmtree(bundle_root, ignore_errors=True)
    run_cli(runsift, "import", "--case-id", case_id, "--output", bundle_root, log_path)
    bundle = os.path.join(bundle_root, case_id)
    probe = probe_lines(snippet)

    used_budget = budget
    while True:
        try:
            context = json.loads(
                run_cli(
                    runsift,
                    "context",
                    bundle,
                    "--token-budget",
                    str(used_budget),
                    "--force",
                    "--stdout",
                )
            )
            break
        except RuntimeError as error:
            # The diagnosis cites events; a budget below their size is a hard
            # error by design. Record the escalation instead of hiding the build.
            if "too small to include the evidence the diagnosis cites" not in str(error):
                raise
            if used_budget >= 64_000:
                raise
            used_budget *= 2
    all_entries = context.get("evidence", [])
    evidence = all_entries[:5]
    cited = []
    for entry in evidence:
        try:
            citation = json.loads(
                run_cli(runsift, "cite", bundle, entry["evidence_id"], "--json")
            )
        except Exception as error:  # noqa: BLE001 - record, do not abort the run
            cited.append({"evidence_id": entry["evidence_id"], "error": str(error)})
            continue
        cited.append(
            {
                "evidence_id": entry["evidence_id"],
                "kind": entry.get("kind"),
                "bytes": len(citation.get("content", "")),
                "content": citation.get("content", ""),
            }
        )

    selected = []
    selected_bytes = 0
    all_bytes = 0
    for citation in cited:
        if "content" not in citation:
            continue
        selected.extend(normalized_lines(citation["content"]))
        selected_bytes += len(citation["content"])
        all_bytes += len(citation["content"])

    # Where the labelled lines actually live: anywhere in the bundle's selection,
    # which event carried them, and at which rank they first appear.
    all_selected = list(selected)
    for entry in all_entries[5:60]:
        try:
            citation = json.loads(
                run_cli(runsift, "cite", bundle, entry["evidence_id"], "--json")
            )
        except Exception:  # noqa: BLE001 - a citation that fails is simply not counted
            continue
        content = citation.get("content", "")
        all_selected.extend(normalized_lines(content))
        all_bytes += len(content)

    matched_rank = None
    for index, entry in enumerate(all_entries[:60], 1):
        try:
            citation = json.loads(
                run_cli(runsift, "cite", bundle, entry["evidence_id"], "--json")
            )
        except Exception:  # noqa: BLE001
            continue
        haystack = "\n".join(normalized_lines(citation.get("content", "")))
        if any(line in haystack for line in probe):
            matched_rank = index
            break

    events_path = os.path.join(bundle, "events.jsonl")
    matched_severities = []
    parsed_events = 0
    if os.path.exists(events_path):
        for line in open(events_path, encoding="utf-8", errors="replace"):
            line = line.strip()
            if not line:
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            parsed_events += 1
            message = "\n".join(normalized_lines(event.get("message", "")))
            if any(item in message for item in probe):
                matched_severities.append(event.get("severity"))

    log_text = open(log_path, encoding="utf-8", errors="replace").read()
    log_lines = normalized_lines(log_text)
    probe = probe_lines(snippet)
    log_size = max(len(log_text), 1)
    gt_in_log, _ = coverage(probe, log_lines), True

    keyword_hits = [line for line in log_lines if KEYWORD.search(line)][:5]

    lines_per_segment = max(5, selected_bytes // 5 // 80) if selected_bytes else 40
    segments = []
    for start in range(0, len(log_lines), lines_per_segment):
        chunk = log_lines[start : start + lines_per_segment]
        score = sum(1 for line in chunk if KEYWORD.search(line))
        segments.append((score, start, chunk))
    segments.sort(key=lambda item: (-item[0], item[1]))
    segment_hits = [line for _, _, chunk in segments[:5] for line in chunk]

    def stats(haystack: list[str]) -> tuple[float, bool]:
        value = coverage(probe, haystack)
        return value, value > 0

    rs_cov, rs_hit = stats(selected)
    rs_all_cov, rs_all_hit = stats(all_selected)

    # Equal-byte baselines: everything the product would put in front of a model,
    # compared against cheap selections of the same size.
    budget_bytes = max(all_bytes, 1)
    keyword_budget: list[str] = []
    used = 0
    for line in log_lines:
        if used >= budget_bytes:
            break
        if KEYWORD.search(line):
            keyword_budget.append(line)
            used += len(line) + 1
    segment_budget: list[str] = []
    used = 0
    for _, _, chunk in segments:
        if used >= budget_bytes:
            break
        segment_budget.extend(chunk)
        used += sum(len(line) + 1 for line in chunk)
    kwb_cov, kwb_hit = stats(keyword_budget)
    segb_cov, segb_hit = stats(segment_budget)
    kw_cov, kw_hit = stats(keyword_hits)
    seg_cov, seg_hit = stats(segment_hits)

    return {
        "build": case_id,
        "log": log_path,
        "events": context.get("evidence") is not None and len(context.get("evidence", [])),
        "verdict": (context.get("diagnosis") or {}).get("verdict"),
        "gaps": [gap.get("id") for gap in (context.get("diagnosis") or {}).get("gaps", [])],
        "budget": used_budget,
        "budget_escalated": used_budget != budget,
        "estimated_tokens": context.get("budget", {}).get("estimated_tokens"),
        "evidence": len(context.get("evidence", [])),
        "cited": cited,
        "probe_lines": len(probe),
        "selected_bytes": selected_bytes,
        "log_bytes": log_size,
        "compression": round(selected_bytes / log_size, 6),
        "runsift_coverage": round(rs_cov, 4),
        "runsift_hit": rs_hit,
        "runsift_all_coverage": round(rs_all_cov, 4),
        "runsift_all_hit": rs_all_hit,
        "matched_rank": matched_rank,
        "gt_in_log": round(gt_in_log, 4),
        "parsed_events": parsed_events,
        "matched_event_severities": matched_severities,
        "all_bytes": all_bytes,
        "keyword_budget_coverage": round(kwb_cov, 4),
        "keyword_budget_hit": kwb_hit,
        "segment_budget_coverage": round(segb_cov, 4),
        "segment_budget_hit": segb_hit,
        "keyword_coverage": round(kw_cov, 4),
        "keyword_hit": kw_hit,
        "segment_coverage": round(seg_cov, 4),
        "segment_hit": seg_hit,
    }


def load_cases(datasets: str) -> list[dict]:
    ground_truth = os.path.join(datasets, "ground_truth.csv")
    logs = {
        os.path.splitext(os.path.basename(path))[0]: path
        for path in glob.glob(
            os.path.join(datasets, "LogChunksBuilds", "*", "*", "*.log")
        )
    }
    cases = []
    seen = set()
    with open(ground_truth, newline="", encoding="utf-8") as handle:
        for row in csv.DictReader(handle):
            build = (row.get("Build_id") or "").strip()
            snippet = (row.get("Ground truth/RCA Human Labelled") or "").strip()
            if not build or build in seen or build not in logs or not snippet:
                continue
            seen.add(build)
            cases.append(
                {
                    "build": build,
                    "repository": row.get("Repository", ""),
                    "log": logs[build],
                    "snippet": snippet,
                }
            )
    return cases


def summarise(results: list[dict]) -> dict:
    def mean(key: str) -> float:
        values = [row[key] for row in results if row.get(key) is not None]
        return round(sum(values) / len(values), 4) if values else 0.0

    return {
        "cases": len(results),
        "runsift_hit_rate": round(sum(1 for row in results if row["runsift_hit"]) / len(results), 4),
        "keyword_hit_rate": round(sum(1 for row in results if row["keyword_hit"]) / len(results), 4),
        "segment_hit_rate": round(sum(1 for row in results if row["segment_hit"]) / len(results), 4),
        "mean_runsift_coverage": mean("runsift_coverage"),
        "mean_keyword_coverage": mean("keyword_coverage"),
        "mean_segment_coverage": mean("segment_coverage"),
        "runsift_all_hit_rate": round(sum(1 for row in results if row["runsift_all_hit"]) / len(results), 4),
        "keyword_budget_hit_rate": round(sum(1 for row in results if row["keyword_budget_hit"]) / len(results), 4),
        "segment_budget_hit_rate": round(sum(1 for row in results if row["segment_budget_hit"]) / len(results), 4),
        "mean_runsift_all_coverage": mean("runsift_all_coverage"),
        "mean_keyword_budget_coverage": mean("keyword_budget_coverage"),
        "mean_segment_budget_coverage": mean("segment_budget_coverage"),
        "mean_all_bytes": mean("all_bytes"),
        "mean_gt_in_log": mean("gt_in_log"),
        "events_matching_rate": round(
            sum(1 for row in results if row.get("matched_event_severities")) / len(results), 4
        ),
        "mean_compression": mean("compression"),
        "mean_evidence": mean("evidence"),
        "budget_escalated": sum(1 for row in results if row.get("budget_escalated")),
    }


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--logs-dir", required=True, help="LogChunks Datasets directory")
    parser.add_argument("--runsift", default="target/release/runsift")
    parser.add_argument("--out", default="logchunks-eval.json")
    parser.add_argument("--budget", type=int, default=8000)
    parser.add_argument("--limit", type=int, default=0)
    args = parser.parse_args()

    runsift_path = os.path.abspath(args.runsift)
    cases = load_cases(args.logs_dir)
    if args.limit:
        cases = cases[: args.limit]
    print(f"evaluating {len(cases)} labelled builds", file=sys.stderr)

    results = []
    workdir = tempfile.mkdtemp(prefix="logchunks-")
    try:
        for index, case in enumerate(cases, 1):
            try:
                row = evaluate_build(
                    runsift_path, case["log"], case["snippet"], workdir, args.budget
                )
            except Exception as error:  # noqa: BLE001 - one bad build must not stop the run
                row = {"build": case["build"], "log": case["log"], "error": str(error)}
            row["repository"] = case["repository"]
            results.append(row)
            print(
                f"[{index}/{len(cases)}] {case['build']} "
                f"runsift={row.get('runsift_hit')} "
                f"keyword={row.get('keyword_hit')} "
                f"segment={row.get('segment_hit')} "
                f"budget={row.get('budget')} "
                f"cov={row.get('runsift_coverage')}",
                file=sys.stderr,
            )
    finally:
        shutil.rmtree(workdir, ignore_errors=True)

    document = {"summary": summarise([row for row in results if "error" not in row]), "results": results}
    with open(args.out, "w", encoding="utf-8") as handle:
        json.dump(document, handle, indent=2, ensure_ascii=False)
    print(json.dumps(document["summary"], indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
