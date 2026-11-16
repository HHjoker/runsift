use std::fs;
use std::path::Path;

use anyhow::{Result, bail};
use serde::Serialize;

use crate::ai::EvidenceBundle;
use crate::cli::CiteArgs;
use crate::model::Manifest;

/// One evidence span, resolved back to the bytes that produced it.
#[derive(Debug, Serialize)]
pub struct Citation {
    pub evidence_id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    /// Offsets in `source`, not in the (possibly partial) artifact copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_start: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_end: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub related_evidence_ids: Vec<String>,
    pub content: String,
    pub truncated: bool,
}

pub fn command(args: CiteArgs) -> Result<i32> {
    let bundle = EvidenceBundle::load(&args.bundle)?;
    let citation = cite(&bundle, &args.evidence, args.max_chars)?;

    if args.json {
        serde_json::to_writer_pretty(std::io::stdout().lock(), &citation)?;
        println!();
        return Ok(0);
    }

    println!("evidence: {}", citation.evidence_id);
    println!("kind: {}", citation.kind);
    if let Some(source) = &citation.source {
        match (citation.byte_start, citation.byte_end) {
            (Some(start), Some(end)) => println!("source: {source}:{start}-{end}"),
            _ => println!("source: {source}"),
        }
    }
    if let Some(artifact) = &citation.artifact {
        println!("artifact: {artifact}");
    }
    if !citation.related_evidence_ids.is_empty() {
        println!("related: {}", citation.related_evidence_ids.join(", "));
    }
    if citation.truncated {
        println!("truncated: yes (raise --max-chars to see the whole span)");
    }
    println!("---");
    print!("{}", citation.content);
    if !citation.content.ends_with('\n') {
        println!();
    }
    Ok(0)
}

/// Resolve an evidence ID to the text behind it.
///
/// Events and sanitizer diagnostics carry byte offsets into their source file,
/// so the artifact copy is only usable after subtracting the segment start: log
/// artifacts hold the bytes appended during the run, but the recorded offsets
/// are absolute.
pub fn cite(bundle: &EvidenceBundle, evidence_id: &str, max_chars: usize) -> Result<Citation> {
    if let Some(event) = bundle
        .events
        .iter()
        .find(|event| event.event_id == evidence_id)
    {
        let (start, end) = local_range(
            &bundle.manifest,
            &event.evidence.artifact,
            event.evidence.byte_start,
            event.evidence.byte_end,
        );
        let (content, truncated) = read_span(
            &bundle.directory.join(&event.evidence.artifact),
            start,
            end,
            max_chars,
        )
        .unwrap_or_else(|| truncate_text(&event.message, max_chars));
        return Ok(Citation {
            evidence_id: evidence_id.to_owned(),
            kind: "event".to_owned(),
            source: Some(event.source.clone()),
            artifact: Some(event.evidence.artifact.clone()),
            byte_start: Some(event.evidence.byte_start),
            byte_end: Some(event.evidence.byte_end),
            related_evidence_ids: Vec::new(),
            content,
            truncated,
        });
    }

    if let Some(diagnostic) = bundle
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.diagnostic_id == evidence_id)
    {
        let (start, end) = local_range(
            &bundle.manifest,
            &diagnostic.evidence.artifact,
            diagnostic.evidence.byte_start,
            diagnostic.evidence.byte_end,
        );
        let frames = join_frames(&diagnostic.stack_frames, 8);
        let fallback = if frames.is_empty() {
            format!("{}: {}", diagnostic.kind.label(), diagnostic.summary)
        } else {
            format!(
                "{}: {}\n{frames}",
                diagnostic.kind.label(),
                diagnostic.summary
            )
        };
        let (content, truncated) = read_span(
            &bundle.directory.join(&diagnostic.evidence.artifact),
            start,
            end,
            max_chars,
        )
        .unwrap_or_else(|| truncate_text(&fallback, max_chars));
        return Ok(Citation {
            evidence_id: evidence_id.to_owned(),
            kind: "sanitizer_diagnostic".to_owned(),
            source: Some(diagnostic.evidence.source_path.display().to_string()),
            artifact: Some(diagnostic.evidence.artifact.clone()),
            byte_start: Some(diagnostic.evidence.byte_start),
            byte_end: Some(diagnostic.evidence.byte_end),
            related_evidence_ids: diagnostic.event_ids.clone(),
            content,
            truncated,
        });
    }

    for report in &bundle.tests {
        if let Some(test) = report.tests.iter().find(|test| test.test_id == evidence_id) {
            let message = test.message.as_deref().unwrap_or("(no failure message)");
            let content = format!(
                "{}::{} — {:?}\n{message}",
                test.suite, test.name, test.status
            );
            let (content, truncated) = truncate_text(&content, max_chars);
            return Ok(Citation {
                evidence_id: evidence_id.to_owned(),
                kind: "failed_test".to_owned(),
                source: Some(report.source_path.display().to_string()),
                artifact: Some(report.artifact.clone()),
                byte_start: None,
                byte_end: None,
                related_evidence_ids: Vec::new(),
                content,
                truncated,
            });
        }
    }

    if let Some(pattern) = bundle
        .patterns
        .iter()
        .find(|pattern| pattern.pattern_id == evidence_id)
    {
        let content = format!(
            "{:?} pattern seen {} times between {} and {}: {}",
            pattern.severity,
            pattern.count,
            pattern.first_observed_at,
            pattern.last_observed_at,
            pattern.template
        );
        let (content, truncated) = truncate_text(&content, max_chars);
        return Ok(Citation {
            evidence_id: evidence_id.to_owned(),
            kind: "event_pattern".to_owned(),
            source: Some("patterns.json".to_owned()),
            artifact: None,
            byte_start: None,
            byte_end: None,
            related_evidence_ids: pattern.representative_event_ids.clone(),
            content,
            truncated,
        });
    }

    if let Some(core) = bundle
        .crash
        .core_dumps
        .iter()
        .find(|core| core.core_id == evidence_id)
    {
        let content = format!(
            "core dump {}: {} bytes, format {}",
            core.path.display(),
            core.size,
            core.format
        );
        let (content, truncated) = truncate_text(&content, max_chars);
        return Ok(Citation {
            evidence_id: evidence_id.to_owned(),
            kind: "core_dump".to_owned(),
            source: Some(core.path.display().to_string()),
            artifact: None,
            byte_start: None,
            byte_end: None,
            related_evidence_ids: Vec::new(),
            content,
            truncated,
        });
    }

    if let Some(report) = bundle
        .crash
        .debugger_reports
        .iter()
        .find(|report| report.report_id == evidence_id)
    {
        let frames = join_frames(&report.stack_frames, 12);
        let content = format!(
            "debugger {:?} on {:?}\n{frames}",
            report.debugger, report.signal
        );
        let (content, truncated) = truncate_text(&content, max_chars);
        return Ok(Citation {
            evidence_id: evidence_id.to_owned(),
            kind: "debugger_report".to_owned(),
            source: Some(report.source_path.display().to_string()),
            artifact: Some(report.artifact.clone()),
            byte_start: None,
            byte_end: None,
            related_evidence_ids: Vec::new(),
            content,
            truncated,
        });
    }

    if evidence_id == bundle.manifest.run_id {
        let context = match &bundle.manifest.command {
            Some(command) => format!(
                "command: {}\nexit code: {:?}\nsuccess: {}\n",
                std::iter::once(&command.program)
                    .chain(command.args.iter())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" "),
                command.exit_code,
                command.success
            ),
            None => {
                let mode = match bundle.manifest.capture_mode {
                    crate::model::CaptureMode::Live => "live",
                    crate::model::CaptureMode::Import => "import",
                };
                format!("command: none ({mode} evidence)\n")
            }
        };
        let content = format!(
            "{context}started: {}\nfinished: {}\nworking directory: {}",
            bundle.manifest.started_at,
            bundle.manifest.finished_at,
            bundle.manifest.working_directory.display()
        );
        let (content, truncated) = truncate_text(&content, max_chars);
        return Ok(Citation {
            evidence_id: evidence_id.to_owned(),
            kind: "run".to_owned(),
            source: Some("manifest.json".to_owned()),
            artifact: None,
            byte_start: None,
            byte_end: None,
            related_evidence_ids: Vec::new(),
            content,
            truncated,
        });
    }

    bail!(
        "evidence ID `{evidence_id}` was not found in {}; IDs come from events.jsonl, patterns.json, tests.json, diagnostics.json, crash.json, or the run ID in manifest.json",
        bundle.directory.display()
    )
}

/// Offset of `byte_start` inside the artifact copy of a source file.
fn local_range(manifest: &Manifest, artifact: &str, start: u64, end: u64) -> (u64, u64) {
    let base = manifest
        .sources
        .iter()
        .flat_map(|source| source.segments.iter())
        .find(|segment| segment.artifact == artifact)
        .map(|segment| segment.byte_start)
        .unwrap_or(0);
    (start.saturating_sub(base), end.saturating_sub(base))
}

fn read_span(path: &Path, start: u64, end: u64, max_chars: usize) -> Option<(String, bool)> {
    let bytes = fs::read(path).ok()?;
    let start = start.min(bytes.len() as u64) as usize;
    let end = (end.min(bytes.len() as u64) as usize).max(start);
    let span = &bytes[start..end];
    let limit = max_chars.saturating_mul(4).min(span.len());
    let text = String::from_utf8_lossy(&span[..limit]).into_owned();
    Some(truncate_text(&text, max_chars))
}

fn truncate_text(value: &str, max_chars: usize) -> (String, bool) {
    let mut chars = value.chars();
    let content: String = chars.by_ref().take(max_chars).collect();
    (content, chars.next().is_some())
}

fn join_frames(frames: &[crate::model::StackFrame], limit: usize) -> String {
    frames
        .iter()
        .take(limit)
        .map(|frame| frame.raw.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
