#!/usr/bin/env bash
#
# Evaluate a run of RunSift against labelled log datasets.
#
# LogHub (https://github.com/logpai/loghub) ships 2k-line samples next to a
# `<dataset>_2k.log_templates.csv` ground truth. This script imports every
# `<DATASET>.log` in a directory and prints one TSV row per dataset:
#
#   dataset  verdict  events  timestamps  patterns  templates  anchor  first cause  gaps
#
# `timestamps` is how many events got a parsed timestamp; `templates` is the
# ground-truth template count (blank when the csv is missing). Download the
# samples first:
#
#   mkdir -p /tmp/loghub && cd /tmp/loghub
#   for d in HDFS BGL Apache Linux OpenSSH Zookeeper Windows Mac; do
#     gh api "repos/logpai/loghub/contents/$d/${d}_2k.log" -H "Accept: application/vnd.github.raw" > "$d.log"
#     gh api "repos/logpai/loghub/contents/$d/${d}_2k.log_templates.csv" -H "Accept: application/vnd.github.raw" > "${d}_templates.csv"
#   done
#
# Usage: examples/loghub-eval.sh <logs-dir> [output-dir]
# Set RUNSIFT to test another binary.

set -euo pipefail

logs_dir=${1:?usage: loghub-eval.sh <logs-dir> [output-dir]}
output_dir=${2:-"${logs_dir}/runsift-bundles"}
runsift=${RUNSIFT:-"$(dirname "$0")/../target/release/runsift"}

if ! command -v jq >/dev/null 2>&1; then
    echo "jq is required to summarise the bundles" >&2
    exit 1
fi

mkdir -p "${output_dir}"
printf 'dataset\tverdict\tevents\ttimestamps\tpatterns\ttemplates\tanchor\tfirst_cause\tgaps\n'

for log in "${logs_dir}"/*.log; do
    dataset=$(basename "${log}" .log)
    case_id=$(printf '%s' "${dataset}" | tr '[:upper:] ' '[:lower:]-')
    bundle="${output_dir}/${case_id}"
    rm -rf "${bundle}"

    "${runsift}" import --case-id "${case_id}" --output "${bundle}" "${log}" >/dev/null 2>&1
    bundle="${bundle}/${case_id}"

    card=$("${runsift}" card "${bundle}" --json 2>/dev/null)
    events=$(jq -s 'length' "${bundle}/events.jsonl" 2>/dev/null || echo 0)
    timestamps=$(jq -s 'map(select(.timestamp != null)) | length' "${bundle}/events.jsonl" 2>/dev/null || echo 0)
    patterns=$(jq 'length' "${bundle}/patterns.json" 2>/dev/null || echo 0)
    templates=""
    ground_truth="${logs_dir}/${dataset}_templates.csv"
    if [ -f "${ground_truth}" ]; then
        templates=$(($(wc -l <"${ground_truth}") - 1))
    fi

    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
        "${dataset}" \
        "$(jq -r '.verdict.level // "-"' <<<"${card}")" \
        "${events}" \
        "${timestamps}" \
        "${patterns}" \
        "${templates}" \
        "$(jq -r 'if .anchor then (.anchor.key + "=" + .anchor.value) else "-" end' <<<"${card}")" \
        "$(jq -r '(.first_cause.message // "-") | .[0:48]' <<<"${card}")" \
        "$(jq -r '[.gaps[].id] | join(",")' <<<"${card}")"
done
