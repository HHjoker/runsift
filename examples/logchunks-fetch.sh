#!/usr/bin/env bash
# Download the LogChunks sample used by examples/logchunks-eval.py.
#
# The upstream archive lives on Zenodo, which is not reachable from every
# network. This script fetches the GitHub mirror instead. Both carry the same
# three files the evaluation needs: the logs, build_ids.csv, and ground_truth.csv
# (the human-labelled RCA snippet per build).
#
# Usage:
#   examples/logchunks-fetch.sh /tmp/LogChunks_RCA
#
# Requires the GitHub CLI (`gh`) and Python. The mirror has ~120 blobs; the
# script downloads them one by one because a full `git clone` often times out
# on networks that throttle github.com:443.

set -euo pipefail

target="${1:-/tmp/LogChunks_RCA}"
repo="au6677415-svg/LogChunks_RCA"

mkdir -p "$target"
cd "$target"

fetch() {
  local path="$1"
  mkdir -p "$(dirname "$path")"
  if [ ! -s "$path" ]; then
    gh api "repos/$repo/contents/$path" -H "Accept: application/vnd.github.raw" > "$path"
  fi
}

fetch "Datasets/ground_truth.csv"
fetch "Datasets/build_ids.csv"

python3 - "$target" <<'PY'
import json
import subprocess
import sys
from pathlib import Path

target = Path(sys.argv[1])
repo = "au6677415-svg/LogChunks_RCA"
listing = subprocess.run(
    ["gh", "api", f"repos/{repo}/git/trees/HEAD?recursive=1"],
    capture_output=True,
    text=True,
    check=True,
)
tree = json.loads(listing.stdout)
logs = [
    entry["path"]
    for entry in tree["tree"]
    if entry["type"] == "blob" and entry["path"].startswith("Datasets/LogChunksBuilds/")
]
print(f"{len(logs)} log files", file=sys.stderr)
total = len(logs)
for index, path in enumerate(logs, 1):
    local = target / path
    if local.exists() and local.stat().st_size > 0:
        continue
    local.parent.mkdir(parents=True, exist_ok=True)
    data = subprocess.run(
        ["gh", "api", f"repos/{repo}/contents/{path}", "-H", "Accept: application/vnd.github.raw"],
        capture_output=True,
        check=True,
    ).stdout
    local.write_bytes(data)
    print(f"[{index}/{total}] {path} ({len(data)} bytes)", file=sys.stderr)
PY

echo "downloaded into $target"
echo "next: python3 examples/logchunks-eval.py --logs-dir $target/Datasets \\"
echo "        --runsift target/release/runsift --out /tmp/logchunks-eval.json"
