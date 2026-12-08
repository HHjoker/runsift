//! Compare two bundles to answer the only question that matters after a fix:
//! did the failure go away, or did it merely move?
//!
//! RunSift never edits code and never reruns a program. It compares evidence:
//! failing patterns that appeared or disappeared, exit codes, failed tests,
//! sanitizer findings, and the gaps each run reported. The output is
//! deterministic, so it can gate a fix in CI or travel inside a prompt.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::ai::EvidenceBundle;
use crate::card::{self, DiagnosisCard};
use crate::cli::CompareArgs;
use crate::model::{CaptureMode, Severity, TestStatus};

pub const COMPARISON_PROTOCOL: &str = "runsift.comparison";
pub const COMPARISON_PROTOCOL_VERSION: u32 = 1;

/// Failing patterns are compared by normalized template, so two runs can be
/// matched even when their event IDs differ.
#[derive(Debug, Serialize)]
pub struct Comparison {
    pub protocol: &'static str,
    pub protocol_version: u32,
    pub before: RunSummary,
    pub after: RunSummary,
    /// `resolved`, `regressed`, `improved`, `worsened`, `unchanged`, or
    /// `indeterminate` when the second bundle captured nothing to compare.
    pub outcome: &'static str,
    pub summary: String,
    pub exit_code: CodeChange,
    pub failed_tests: TestChange,
    pub failing_events: CountChange,
    pub patterns: PatternChange,
    pub gaps: GapChange,
    /// Present when the caller asked for a batch reconciliation with `--batch`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch: Option<BatchComparison>,
}

/// Stage-count reconciliation for one batch, computed the same way
/// `runsift inspect check-batch` computes it, once per bundle.
#[derive(Debug, Serialize)]
pub struct BatchComparison {
    pub batch_id: String,
    pub before_status: String,
    pub after_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_difference: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after_difference: Option<i64>,
    pub before_missing_stages: Vec<String>,
    pub after_missing_stages: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct RunSummary {
    pub correlation_id: String,
    pub capture_mode: CaptureMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub events: usize,
    pub failing_events: usize,
    pub failed_tests: usize,
    pub sanitizer_findings: usize,
    pub verdict: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_cause: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CodeChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct TestChange {
    pub before: usize,
    pub after: usize,
    pub fixed: Vec<String>,
    pub broken: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct CountChange {
    pub before: usize,
    pub after: usize,
}

#[derive(Debug, Serialize)]
pub struct PatternChange {
    /// Failing patterns that only the second run has.
    pub appeared: Vec<PatternDelta>,
    /// Failing patterns that only the first run has.
    pub disappeared: Vec<PatternDelta>,
    /// Failing patterns both runs share, with different counts.
    pub changed: Vec<PatternDelta>,
}

#[derive(Debug, Serialize)]
pub struct PatternDelta {
    pub template: String,
    pub severity: Severity,
    pub before: usize,
    pub after: usize,
}

#[derive(Debug, Serialize)]
pub struct GapChange {
    /// Gaps the first run reported that the second no longer reports.
    pub resolved: Vec<String>,
    /// Gaps the second run reports that the first did not.
    pub introduced: Vec<String>,
}

struct Snapshot {
    summary: RunSummary,
    card: DiagnosisCard,
    failed_tests: BTreeSet<String>,
    patterns: BTreeMap<String, (Severity, usize)>,
}

pub fn run(args: CompareArgs) -> Result<i32> {
    let before = EvidenceBundle::load(&args.before)?;
    let after = EvidenceBundle::load(&args.after)?;
    let batch = match (&args.batch, &args.profile) {
        (Some(batch_id), Some(profile)) => Some((batch_id.as_str(), profile.as_path())),
        _ => None,
    };
    let comparison = compare_with_batch(&before, &after, batch)?;

    if args.json {
        crate::query::print_json(&serde_json::to_value(&comparison)?)?;
        return Ok(0);
    }
    let markdown = render(&comparison);
    match args.output {
        Some(path) => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                fs::create_dir_all(parent)
                    .with_context(|| format!("failed to create {}", parent.display()))?;
            }
            fs::write(&path, &markdown)
                .with_context(|| format!("failed to write {}", path.display()))?;
            println!("comparison: {}", path.display());
        }
        None => {
            let mut stdout = io::stdout().lock();
            stdout.write_all(markdown.as_bytes())?;
        }
    }
    Ok(0)
}

pub fn compare(before: &EvidenceBundle, after: &EvidenceBundle) -> Comparison {
    compare_with_batch(before, after, None)
        .expect("comparing two loaded bundles without a batch profile cannot fail")
}

/// Compare two bundles, treating an optional batch reconciliation as the
/// failure signal. A batch that only counts records — the documented "A17 lost
/// 10 rows" case — has no error events, so comparing events alone would report
/// `unchanged` while the run is fixed.
pub fn compare_with_batch(
    before: &EvidenceBundle,
    after: &EvidenceBundle,
    batch: Option<(&str, &Path)>,
) -> Result<Comparison> {
    let batch = batch
        .map(|(batch_id, profile)| batch_comparison(before, after, batch_id, profile))
        .transpose()?;
    let before_snapshot = snapshot(before);
    let after_snapshot = snapshot(after);

    let failed_tests = TestChange {
        before: before_snapshot.failed_tests.len(),
        after: after_snapshot.failed_tests.len(),
        fixed: before_snapshot
            .failed_tests
            .difference(&after_snapshot.failed_tests)
            .take(10)
            .cloned()
            .collect(),
        broken: after_snapshot
            .failed_tests
            .difference(&before_snapshot.failed_tests)
            .take(10)
            .cloned()
            .collect(),
    };

    let mut appeared = Vec::new();
    let mut disappeared = Vec::new();
    let mut changed = Vec::new();
    for (template, (severity, after_count)) in &after_snapshot.patterns {
        match before_snapshot.patterns.get(template) {
            None => appeared.push(PatternDelta {
                template: template.clone(),
                severity: *severity,
                before: 0,
                after: *after_count,
            }),
            Some((_, before_count)) if before_count != after_count => changed.push(PatternDelta {
                template: template.clone(),
                severity: *severity,
                before: *before_count,
                after: *after_count,
            }),
            Some(_) => {}
        }
    }
    for (template, (severity, before_count)) in &before_snapshot.patterns {
        if !after_snapshot.patterns.contains_key(template) {
            disappeared.push(PatternDelta {
                template: template.clone(),
                severity: *severity,
                before: *before_count,
                after: 0,
            });
        }
    }
    appeared.sort_by_key(|delta| std::cmp::Reverse(delta.after));
    disappeared.sort_by_key(|delta| std::cmp::Reverse(delta.before));
    changed.sort_by_key(|delta| std::cmp::Reverse(delta.before.abs_diff(delta.after)));

    let before_gaps: BTreeSet<&str> = before_snapshot
        .card
        .gaps
        .iter()
        .map(|gap| gap.id.as_str())
        .collect();
    let after_gaps: BTreeSet<&str> = after_snapshot
        .card
        .gaps
        .iter()
        .map(|gap| gap.id.as_str())
        .collect();
    let gaps = GapChange {
        resolved: before_gaps
            .difference(&after_gaps)
            .map(|gap| (*gap).to_owned())
            .collect(),
        introduced: after_gaps
            .difference(&before_gaps)
            .map(|gap| (*gap).to_owned())
            .collect(),
    };

    let before_score = score(&before_snapshot);
    let after_score = score(&after_snapshot);
    let (outcome, summary) = match &batch {
        Some(batch) => batch_sentence(batch),
        None => {
            let outcome = outcome(after_snapshot.summary.events, before_score, after_score);
            let summary = sentence(
                outcome,
                &before_snapshot.summary,
                &after_snapshot.summary,
                &failed_tests,
                appeared.len(),
                disappeared.len(),
            );
            (outcome, summary)
        }
    };

    Ok(Comparison {
        protocol: COMPARISON_PROTOCOL,
        protocol_version: COMPARISON_PROTOCOL_VERSION,
        before: before_snapshot.summary,
        after: after_snapshot.summary,
        outcome,
        summary,
        exit_code: CodeChange {
            before: before
                .manifest
                .command
                .as_ref()
                .and_then(|command| command.exit_code),
            after: after
                .manifest
                .command
                .as_ref()
                .and_then(|command| command.exit_code),
        },
        failed_tests,
        failing_events: CountChange {
            before: failing_events(before),
            after: failing_events(after),
        },
        patterns: PatternChange {
            appeared,
            disappeared,
            changed,
        },
        gaps,
        batch,
    })
}

fn batch_comparison(
    before: &EvidenceBundle,
    after: &EvidenceBundle,
    batch_id: &str,
    profile: &Path,
) -> Result<BatchComparison> {
    let before_report =
        crate::batch::check(before.events.iter().cloned().map(Ok), batch_id, profile)?;
    let after_report =
        crate::batch::check(after.events.iter().cloned().map(Ok), batch_id, profile)?;
    Ok(BatchComparison {
        batch_id: batch_id.to_owned(),
        before_status: text(&before_report, "status"),
        after_status: text(&after_report, "status"),
        before_difference: difference(&before_report),
        after_difference: difference(&after_report),
        before_missing_stages: stages(&before_report),
        after_missing_stages: stages(&after_report),
    })
}

fn text(report: &serde_json::Value, key: &str) -> String {
    report
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown")
        .to_owned()
}

fn difference(report: &serde_json::Value) -> Option<i64> {
    report.get("first_difference")?.get("difference")?.as_i64()
}

fn stages(report: &serde_json::Value) -> Vec<String> {
    report
        .get("missing_stages")
        .and_then(serde_json::Value::as_array)
        .map(|stages| {
            stages
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// A shortfall is only "resolved" when the after bundle can actually reconcile
/// the batch; a bundle that lost the confirming line must not be scored as a
/// fix, which is exactly the A17 failure mode.
fn batch_sentence(batch: &BatchComparison) -> (&'static str, String) {
    let difference = |value: Option<i64>| match value {
        Some(value) => format!("{value} record(s)"),
        None => "no shortfall".to_owned(),
    };
    match (batch.before_status.as_str(), batch.after_status.as_str()) {
        ("difference", "balanced") => (
            "resolved",
            format!(
                "Batch `{}` reconciles: the {} shortfall is gone",
                batch.batch_id,
                difference(batch.before_difference)
            ),
        ),
        ("balanced", "difference") => (
            "regressed",
            format!(
                "Batch `{}` no longer reconciles: {} shortfall in the second run",
                batch.batch_id,
                difference(batch.after_difference)
            ),
        ),
        ("difference", "difference") => {
            let before = batch.before_difference.unwrap_or(0);
            let after = batch.after_difference.unwrap_or(0);
            let outcome = if after < before {
                "improved"
            } else if after > before {
                "worsened"
            } else {
                "unchanged"
            };
            (
                outcome,
                format!(
                    "Batch `{}` still does not reconcile: {} → {} shortfall",
                    batch.batch_id,
                    difference(batch.before_difference),
                    difference(batch.after_difference)
                ),
            )
        }
        _ => (
            "indeterminate",
            format!(
                "Batch `{}` cannot be compared: before `{}`{} and after `{}`{} — a missing stage is missing evidence, not a fix",
                batch.batch_id,
                batch.before_status,
                missing(&batch.before_missing_stages),
                batch.after_status,
                missing(&batch.after_missing_stages)
            ),
        ),
    }
}

fn missing(stages: &[String]) -> String {
    if stages.is_empty() {
        String::new()
    } else {
        format!(" (missing {})", stages.join(", "))
    }
}

fn snapshot(bundle: &EvidenceBundle) -> Snapshot {
    let card = card::build(bundle, &[]);
    let failed_tests: BTreeSet<String> = bundle
        .tests
        .iter()
        .flat_map(|report| report.tests.iter())
        .filter(|test| matches!(test.status, TestStatus::Failed | TestStatus::Error))
        .map(|test| {
            if test.suite.is_empty() {
                test.name.clone()
            } else {
                format!("{}.{}", test.suite, test.name)
            }
        })
        .collect();
    let patterns: BTreeMap<String, (Severity, usize)> = bundle
        .patterns
        .iter()
        .filter(|pattern| pattern.severity.priority() >= Severity::Error.priority())
        .map(|pattern| (pattern.template.clone(), (pattern.severity, pattern.count)))
        .collect();
    let summary = RunSummary {
        correlation_id: bundle.manifest.run_id.clone(),
        capture_mode: bundle.manifest.capture_mode,
        exit_code: bundle
            .manifest
            .command
            .as_ref()
            .and_then(|command| command.exit_code),
        events: bundle.events.len(),
        failing_events: failing_events(bundle),
        failed_tests: failed_tests.len(),
        sanitizer_findings: bundle.diagnostics.len(),
        verdict: card.verdict.level.to_owned(),
        anchor: card
            .anchor
            .as_ref()
            .map(|anchor| format!("{}={}", anchor.key, anchor.value)),
        first_cause: card
            .first_cause
            .as_ref()
            .map(|cause| cause.template.clone()),
    };
    Snapshot {
        summary,
        card,
        failed_tests,
        patterns,
    }
}

fn failing_events(bundle: &EvidenceBundle) -> usize {
    bundle
        .events
        .iter()
        .filter(|event| event.severity.priority() >= Severity::Error.priority())
        .count()
}

/// How much failure the run carries. Trailing failures count more than a
/// non-zero exit code, because one status can explain itself and the other
/// cannot.
fn score(snapshot: &Snapshot) -> u64 {
    let summary = &snapshot.summary;
    let exit = u64::from(summary.exit_code.is_some_and(|code| code != 0));
    summary.failing_events as u64
        + summary.failed_tests as u64 * 5
        + summary.sanitizer_findings as u64 * 5
        + exit * 10
}

fn outcome(after_events: usize, before: u64, after: u64) -> &'static str {
    if after_events == 0 {
        return "indeterminate";
    }
    match (before > 0, after > 0) {
        (true, false) => "resolved",
        (false, true) => "regressed",
        (true, true) if after < before => "improved",
        (true, true) if after > before => "worsened",
        _ => "unchanged",
    }
}

fn sentence(
    outcome: &str,
    before: &RunSummary,
    after: &RunSummary,
    tests: &TestChange,
    appeared: usize,
    disappeared: usize,
) -> String {
    match outcome {
        "indeterminate" => format!(
            "The second bundle captured no events, so `{}` cannot be compared with `{}`",
            after.correlation_id, before.correlation_id
        ),
        "resolved" => format!(
            "The failure is gone: {} failing event(s) became {}, {} failed test(s) became {}",
            before.failing_events, after.failing_events, tests.before, tests.after
        ),
        "regressed" => format!(
            "A new failure appeared: {} failing event(s) and {tests_after} failed test(s) in the second run",
            after.failing_events,
            tests_after = tests.after
        ),
        "improved" => format!(
            "Failures decreased: {} → {} failing event(s), {} → {} failed test(s), {disappeared} failing pattern(s) disappeared",
            before.failing_events, after.failing_events, tests.before, tests.after
        ),
        "worsened" => format!(
            "Failures increased: {} → {} failing event(s), {} → {} failed test(s), {appeared} new failing pattern(s)",
            before.failing_events, after.failing_events, tests.before, tests.after
        ),
        _ => format!(
            "The failure looks unchanged: {} → {} failing event(s), {} → {} failed test(s)",
            before.failing_events, after.failing_events, tests.before, tests.after
        ),
    }
}

fn delta_line(delta: &PatternDelta) -> String {
    format!(
        "{}× → {}× {} `{}`",
        delta.before,
        delta.after,
        delta.severity.label(),
        delta.template
    )
}

pub fn render(comparison: &Comparison) -> String {
    let mut out = String::new();
    out.push_str("# RunSift comparison\n\n");
    out.push_str(&format!(
        "- outcome: **{}**\n- {}\n",
        comparison.outcome, comparison.summary
    ));
    out.push_str(&format!(
        "- before: `{}` ({}), exit code {}\n",
        comparison.before.correlation_id,
        match comparison.before.capture_mode {
            CaptureMode::Live => "live run",
            CaptureMode::Import => "historical import",
        },
        code(comparison.before.exit_code)
    ));
    out.push_str(&format!(
        "- after: `{}` ({}), exit code {}\n",
        comparison.after.correlation_id,
        match comparison.after.capture_mode {
            CaptureMode::Live => "live run",
            CaptureMode::Import => "historical import",
        },
        code(comparison.after.exit_code)
    ));
    out.push_str(&format!(
        "- failing events: {} → {}\n- failed tests: {} → {}\n",
        comparison.before.failing_events,
        comparison.after.failing_events,
        comparison.failed_tests.before,
        comparison.failed_tests.after
    ));
    if let Some(batch) = &comparison.batch {
        out.push_str(&format!(
            "\n## Batch `{}`\n\n- before: `{}`{} — shortfall {}\n- after: `{}`{} — shortfall {}\n",
            batch.batch_id,
            batch.before_status,
            missing(&batch.before_missing_stages),
            code64(batch.before_difference),
            batch.after_status,
            missing(&batch.after_missing_stages),
            code64(batch.after_difference)
        ));
    }
    for name in &comparison.failed_tests.fixed {
        out.push_str(&format!("- fixed test: {name}\n"));
    }
    for name in &comparison.failed_tests.broken {
        out.push_str(&format!("- newly failing test: {name}\n"));
    }
    if !comparison.patterns.appeared.is_empty() {
        out.push_str("\n## New failing patterns\n\n");
        for delta in &comparison.patterns.appeared {
            out.push_str(&format!("- {}\n", delta_line(delta)));
        }
    }
    if !comparison.patterns.disappeared.is_empty() {
        out.push_str("\n## No longer failing\n\n");
        for delta in &comparison.patterns.disappeared {
            out.push_str(&format!("- {}\n", delta_line(delta)));
        }
    }
    if !comparison.patterns.changed.is_empty() {
        out.push_str("\n## Changed failing patterns\n\n");
        for delta in &comparison.patterns.changed {
            out.push_str(&format!("- {}\n", delta_line(delta)));
        }
    }
    if !comparison.gaps.resolved.is_empty() || !comparison.gaps.introduced.is_empty() {
        out.push_str("\n## Gaps\n\n");
        for gap in &comparison.gaps.resolved {
            out.push_str(&format!("- resolved: `{gap}`\n"));
        }
        for gap in &comparison.gaps.introduced {
            out.push_str(&format!("- introduced: `{gap}`\n"));
        }
    }
    out.push_str("\nRun `runsift card` on either bundle for the full diagnosis card.\n");
    out
}

fn code64(value: Option<i64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "none".to_owned())
}

fn code(value: Option<i32>) -> String {
    value
        .map(|code| code.to_string())
        .unwrap_or_else(|| "unknown".to_owned())
}
