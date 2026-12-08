use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::{AnalyzeAdapter, AnalyzeArgs, ContextArgs, OpenAiAdapterArgs, OpenAiApi};
use crate::logs::{digest_hex, stable_id};
use crate::model::{
    CaptureMode, CrashEvidence, Diagnostic, EVIDENCE_SCHEMA_VERSION, Event, Manifest, Pattern,
    Severity, TestReport, TestStatus,
};
use crate::redact;

pub const CONTEXT_PROTOCOL: &str = "runsift.diagnostic-context";
pub const CONTEXT_PROTOCOL_VERSION: u32 = 3;
/// Contexts written before the `diagnosis` section existed stay readable.
const MIN_CONTEXT_PROTOCOL_VERSION: u32 = 2;
pub const ANALYSIS_PROTOCOL: &str = "runsift.analysis";
pub const ANALYSIS_PROTOCOL_VERSION: u32 = 1;
const MIN_TOKEN_BUDGET: usize = 600;
/// Budget used when a bundle is analyzed without a recorded context.
pub const DEFAULT_TOKEN_BUDGET: usize = 8_000;
/// Where `analyze` writes the prompt it actually sent.
const SENT_PROMPT_FILE: &str = "ai/prompt.sent.md";

#[derive(Debug)]
pub struct EvidenceBundle {
    pub directory: PathBuf,
    pub manifest: Manifest,
    pub events: Vec<Event>,
    pub patterns: Vec<Pattern>,
    pub tests: Vec<TestReport>,
    pub diagnostics: Vec<Diagnostic>,
    pub crash: CrashEvidence,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticContext {
    pub protocol: String,
    pub protocol_version: u32,
    /// Digest of this context with `generated_at`, `budget.estimated_tokens`, and
    /// `context_sha256` normalized, so rebuilding the same selection yields the
    /// same value and any edit to the file is detectable.
    #[serde(default)]
    pub context_sha256: String,
    pub generated_at: DateTime<Utc>,
    pub source: ContextSource,
    pub budget: ContextBudget,
    pub subject: ContextSubject,
    /// The `runsift card` view: what the bundle says about the failure before a
    /// model reads a single raw event. Additive as of protocol 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnosis: Option<serde_json::Value>,
    pub facts: Vec<ContextFact>,
    pub hypotheses: Vec<ContextHypothesis>,
    pub missing_information: Vec<MissingInformation>,
    pub evidence: Vec<SelectedEvidence>,
    pub response_contract: ResponseContract,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSource {
    pub bundle: PathBuf,
    pub evidence_schema_version: u32,
    pub correlation_id: String,
    pub run_id: Option<String>,
    pub capture_mode: CaptureMode,
    pub case_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextBudget {
    pub max_tokens: usize,
    pub estimated_tokens: usize,
    pub estimator: String,
    pub candidate_count: usize,
    pub selected_count: usize,
    pub omitted_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextSubject {
    pub capture_mode: CaptureMode,
    pub case_id: Option<String>,
    pub command: Option<String>,
    pub success: Option<bool>,
    pub exit_code: Option<i32>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub observed_started_at: Option<DateTime<Utc>>,
    pub observed_finished_at: Option<DateTime<Utc>>,
    pub git_commit: Option<String>,
    pub git_branch: Option<String>,
    pub git_dirty: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextFact {
    pub fact_id: String,
    pub kind: String,
    pub statement: String,
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextHypothesis {
    pub hypothesis_id: String,
    pub statement: String,
    pub evidence_ids: Vec<String>,
    pub verification_needed: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingInformation {
    pub missing_id: String,
    pub description: String,
    pub impact: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelectedEvidence {
    pub evidence_id: String,
    pub kind: String,
    pub priority: u16,
    pub content: String,
    pub source: String,
    pub related_evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseContract {
    pub format: String,
    pub require_evidence_citations: bool,
    pub allowed_evidence_ids: Vec<String>,
    pub schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisResult {
    pub schema_version: u32,
    pub summary: String,
    pub findings: Vec<AnalysisFinding>,
    pub hypotheses: Vec<AnalysisHypothesis>,
    pub missing_information: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisFinding {
    pub title: String,
    pub explanation: String,
    pub severity: AnalysisSeverity,
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisHypothesis {
    pub statement: String,
    pub confidence: AnalysisConfidence,
    pub evidence_ids: Vec<String>,
    pub verification_step: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalysisSeverity {
    Info,
    Warning,
    Error,
    Critical,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalysisConfidence {
    Low,
    Medium,
    High,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AnalysisEnvelope {
    pub protocol: String,
    pub protocol_version: u32,
    pub generated_at: DateTime<Utc>,
    pub source_run_id: String,
    /// Digest of the exact context that produced this analysis.
    pub context_sha256: String,
    /// Digest of the exact prompt that was sent to the adapter.
    pub prompt_sha256: String,
    /// Bundle-relative path of the saved prompt.
    pub prompt_file: String,
    pub adapter: String,
    pub analysis: AnalysisResult,
}

#[derive(Debug)]
struct Candidate {
    evidence: SelectedEvidence,
    fact: ContextFact,
}

pub fn context_command(args: ContextArgs) -> Result<i32> {
    let bundle = EvidenceBundle::load(&args.bundle)?;
    let context = build_context(&bundle, args.token_budget)?;
    if args.stdout {
        serde_json::to_writer_pretty(std::io::stdout().lock(), &context)?;
        println!();
        return Ok(0);
    }

    let directory = args.bundle.join("ai");
    let context_path = args
        .output
        .unwrap_or_else(|| directory.join("context.json"));
    let prompt_path = args
        .prompt_output
        .unwrap_or_else(|| directory.join("prompt.md"));
    ensure_outputs_available(&[&context_path, &prompt_path], args.force)?;
    write_json(&context_path, &context, args.force)?;
    write_text(&prompt_path, &prompt(&context)?, args.force)?;
    eprintln!("runsift: AI context: {}", context_path.display());
    eprintln!("runsift: AI prompt: {}", prompt_path.display());
    Ok(0)
}

pub fn analyze_command(args: AnalyzeArgs) -> Result<i32> {
    let bundle = EvidenceBundle::load(&args.bundle)?;
    let context = resolve_context(&bundle, args.token_budget, args.rebuild_context)?;
    let prompt = prompt(&context)?;
    let prompt_digest = digest_hex(&prompt);
    let output = args
        .output
        .clone()
        .unwrap_or_else(|| args.bundle.join("ai/analysis.json"));
    let prompt_path = args.bundle.join(SENT_PROMPT_FILE);
    ensure_outputs_available(&[&output, &prompt_path], args.force)?;
    // Save the prompt first: if the adapter fails, the exact input is still on
    // disk for a retry or a bug report.
    write_text(&prompt_path, &prompt, args.force)?;
    let (adapter, raw) = match args.adapter {
        AnalyzeAdapter::Local(local) => {
            let label = local
                .command
                .first()
                .map(|value| format!("local:{}", value.to_string_lossy()))
                .unwrap_or_else(|| "local".to_owned());
            (label, run_local(&local.command, &prompt)?)
        }
        AnalyzeAdapter::Openai(openai) => {
            let label = format!("openai:{}", openai.model);
            (label, run_openai(&openai, &prompt)?)
        }
    };
    let analysis = parse_analysis(&raw)?;
    validate_analysis(&analysis, &context)?;
    let envelope = AnalysisEnvelope {
        protocol: ANALYSIS_PROTOCOL.to_owned(),
        protocol_version: ANALYSIS_PROTOCOL_VERSION,
        generated_at: Utc::now(),
        source_run_id: context.source.correlation_id.clone(),
        context_sha256: context.context_sha256.clone(),
        prompt_sha256: prompt_digest,
        prompt_file: SENT_PROMPT_FILE.to_owned(),
        adapter,
        analysis,
    };
    write_json(&output, &envelope, args.force)?;
    eprintln!("runsift: validated AI analysis: {}", output.display());
    eprintln!("runsift: sent prompt: {}", prompt_path.display());
    Ok(0)
}

/// Reuse the recorded context so `analyze` reasons over exactly what `context`
/// published; a rebuild is explicit and auditable.
fn resolve_context(
    bundle: &EvidenceBundle,
    token_budget: Option<usize>,
    rebuild: bool,
) -> Result<DiagnosticContext> {
    let path = bundle.directory.join("ai/context.json");
    if rebuild || !path.exists() {
        return build_context(bundle, token_budget.unwrap_or(DEFAULT_TOKEN_BUDGET));
    }

    let context: DiagnosticContext = read_json(&path)?;
    if context.protocol != CONTEXT_PROTOCOL
        || !(MIN_CONTEXT_PROTOCOL_VERSION..=CONTEXT_PROTOCOL_VERSION)
            .contains(&context.protocol_version)
    {
        bail!(
            "{} uses protocol {} v{}, but this version reads v{} through v{}; pass --rebuild-context to regenerate it",
            path.display(),
            context.protocol,
            context.protocol_version,
            MIN_CONTEXT_PROTOCOL_VERSION,
            CONTEXT_PROTOCOL_VERSION
        );
    }
    if context.source.correlation_id != bundle.manifest.run_id {
        bail!(
            "{} describes run `{}`, not `{}`; pass --rebuild-context to regenerate it",
            path.display(),
            context.source.correlation_id,
            bundle.manifest.run_id
        );
    }
    verify_context_digest(&context)
        .with_context(|| format!("refusing to analyze {}", path.display()))?;
    if let Some(budget) = token_budget {
        if budget != context.budget.max_tokens {
            bail!(
                "{} was generated with a {}-token budget; pass --rebuild-context to regenerate it at {budget} tokens",
                path.display(),
                context.budget.max_tokens
            );
        }
    }
    Ok(context)
}

/// Digest of a context with the volatile fields normalized away.
pub fn context_digest(context: &DiagnosticContext) -> Result<String> {
    let mut canonical = context.clone();
    canonical.generated_at = DateTime::<Utc>::UNIX_EPOCH;
    canonical.budget.estimated_tokens = 0;
    canonical.context_sha256 = String::new();
    Ok(digest_hex(&serde_json::to_string(&canonical)?))
}

/// Fail when a stored context no longer matches its recorded digest.
pub fn verify_context_digest(context: &DiagnosticContext) -> Result<()> {
    if context.context_sha256.is_empty() {
        bail!(
            "context has no `context_sha256` because it was generated by an older RunSift; regenerate it with `runsift context --force` or pass --rebuild-context"
        );
    }
    if context_digest(context)? != context.context_sha256 {
        bail!(
            "context contents do not match `context_sha256`, so it was edited after generation; pass --rebuild-context to regenerate it"
        );
    }
    Ok(())
}

impl EvidenceBundle {
    pub fn load(directory: &Path) -> Result<Self> {
        let manifest: Manifest = read_json(&directory.join("manifest.json"))?;
        if !(2..=EVIDENCE_SCHEMA_VERSION).contains(&manifest.schema_version) {
            bail!(
                "unsupported evidence schema {}, expected 2..={EVIDENCE_SCHEMA_VERSION}",
                manifest.schema_version
            );
        }
        let mut events: Vec<Event> = read_jsonl(&directory.join("events.jsonl"))?;
        if manifest.schema_version < 4 {
            // Schemas 2 and 3 record no `seq`; their file order is the collection order.
            // Schema 4 and later wrote real sequence numbers, so never overwrite them.
            for (index, event) in events.iter_mut().enumerate() {
                event.seq = index as u64;
            }
        }
        let patterns = read_json(&directory.join("patterns.json"))?;
        let tests = read_json(&directory.join("tests.json"))?;
        let diagnostics = read_json(&directory.join("diagnostics.json"))?;
        let crash = read_json(&directory.join("crash.json"))?;
        Ok(Self {
            directory: directory.to_path_buf(),
            manifest,
            events,
            patterns,
            tests,
            diagnostics,
            crash,
        })
    }
}

pub fn build_context(bundle: &EvidenceBundle, token_budget: usize) -> Result<DiagnosticContext> {
    if token_budget < MIN_TOKEN_BUDGET {
        bail!("token budget must be at least {MIN_TOKEN_BUDGET}");
    }
    let diagnosis = crate::card::build(bundle, &[]).summary();
    let diagnosis_ids = diagnosis_evidence_ids(&diagnosis);
    let mut candidates = candidates(bundle);
    // The diagnosis cites events. A citation the model cannot resolve is a
    // broken contract (and `analyze` would reject it), so those candidates are
    // ordered first, ahead of evidence that only scores higher.
    if !diagnosis_ids.is_empty() {
        // The chain can name events that the general ranking skips, such as a
        // progress message that only matters because it followed the first
        // cause. Promote them explicitly instead of failing the budget.
        let known: HashSet<String> = candidates
            .iter()
            .map(|candidate| candidate.evidence.evidence_id.clone())
            .collect();
        for event_id in &diagnosis_ids {
            if known.contains(event_id) {
                continue;
            }
            if let Some(event) = bundle
                .events
                .iter()
                .find(|event| &event.event_id == event_id)
            {
                candidates.push(candidate(
                    event.event_id.clone(),
                    "event",
                    130,
                    truncate(&event.message, 4_000),
                    format!(
                        "{}:{}-{}",
                        event.evidence.artifact, event.evidence.byte_start, event.evidence.byte_end
                    ),
                    Vec::new(),
                ));
            }
        }
        let (mut cited, rest): (Vec<Candidate>, Vec<Candidate>) = candidates
            .into_iter()
            .partition(|candidate| diagnosis_ids.contains(&candidate.evidence.evidence_id));
        cited.extend(rest);
        candidates = cited;
    }
    let candidate_count = candidates.len();
    let mut selected = Vec::new();
    let mut facts = Vec::new();
    let missing = base_missing_information(bundle);
    let mut context = empty_context(bundle, token_budget, candidate_count, missing, diagnosis);
    finish_context(&mut context, candidate_count)?;
    let base_tokens = context.budget.estimated_tokens;
    if base_tokens >= token_budget {
        bail!(
            "token budget {token_budget} is too small for protocol overhead (about {base_tokens} tokens)"
        );
    }
    let mut remaining = token_budget - base_tokens;

    for candidate in candidates {
        let cost = estimate_tokens(&serde_json::to_string(&candidate.evidence)?)
            + estimate_tokens(&serde_json::to_string(&candidate.fact)?);
        if cost <= remaining {
            remaining -= cost;
            selected.push(candidate.evidence);
            facts.push(candidate.fact);
        }
    }

    context.evidence = selected;
    context.facts = facts;
    finish_context(&mut context, candidate_count)?;
    while context.budget.estimated_tokens > token_budget && !context.evidence.is_empty() {
        context.evidence.pop();
        context.facts.pop();
        finish_context(&mut context, candidate_count)?;
    }
    if context.evidence.is_empty() && candidate_count > 0 {
        bail!("token budget {token_budget} leaves no room for evidence; increase --token-budget");
    }
    let allowed: HashSet<&str> = context
        .response_contract
        .allowed_evidence_ids
        .iter()
        .map(String::as_str)
        .collect();
    let uncited: Vec<&str> = diagnosis_ids
        .iter()
        .map(String::as_str)
        .filter(|id| !allowed.contains(id))
        .collect();
    if !uncited.is_empty() {
        bail!(
            "token budget {token_budget} is too small to include the evidence the diagnosis cites ({}); increase --token-budget",
            uncited.join(", ")
        );
    }
    Ok(context)
}

fn empty_context(
    bundle: &EvidenceBundle,
    token_budget: usize,
    candidate_count: usize,
    missing_information: Vec<MissingInformation>,
    diagnosis: serde_json::Value,
) -> DiagnosticContext {
    let command = bundle.manifest.command.as_ref().map(|command| {
        let value = std::iter::once(&command.program)
            .chain(command.args.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        redact::text(&value, bundle.manifest.redacted)
    });
    let git = bundle.manifest.git.as_ref();
    DiagnosticContext {
        protocol: CONTEXT_PROTOCOL.to_owned(),
        protocol_version: CONTEXT_PROTOCOL_VERSION,
        context_sha256: String::new(),
        generated_at: Utc::now(),
        source: ContextSource {
            bundle: bundle.directory.clone(),
            evidence_schema_version: bundle.manifest.schema_version,
            correlation_id: bundle.manifest.run_id.clone(),
            run_id: (bundle.manifest.capture_mode == CaptureMode::Live)
                .then(|| bundle.manifest.run_id.clone()),
            capture_mode: bundle.manifest.capture_mode,
            case_id: bundle.manifest.case_id.clone(),
        },
        budget: ContextBudget {
            max_tokens: token_budget,
            estimated_tokens: 0,
            estimator: "runsift-char-v1 (approximate, provider-independent)".to_owned(),
            candidate_count,
            selected_count: 0,
            omitted_count: candidate_count,
        },
        subject: ContextSubject {
            capture_mode: bundle.manifest.capture_mode,
            case_id: bundle.manifest.case_id.clone(),
            command,
            success: bundle
                .manifest
                .command
                .as_ref()
                .map(|command| command.success),
            exit_code: bundle
                .manifest
                .command
                .as_ref()
                .and_then(|command| command.exit_code),
            started_at: bundle.manifest.started_at,
            finished_at: bundle.manifest.finished_at,
            observed_started_at: bundle.manifest.observed_started_at,
            observed_finished_at: bundle.manifest.observed_finished_at,
            git_commit: git.and_then(|value| value.commit.clone()),
            git_branch: git.and_then(|value| value.branch.clone()),
            git_dirty: git.map(|value| value.dirty),
        },
        // A bundle with no events has nothing to diagnose; say so by omission.
        diagnosis: (!bundle.events.is_empty()).then_some(diagnosis),
        facts: Vec::new(),
        hypotheses: Vec::new(),
        missing_information,
        evidence: Vec::new(),
        response_contract: ResponseContract {
            format: "json".to_owned(),
            require_evidence_citations: true,
            allowed_evidence_ids: Vec::new(),
            schema: analysis_schema(),
        },
    }
}

/// Every `event_id` the diagnosis names, so the contract can promise that each
/// one is citable.
fn diagnosis_evidence_ids(diagnosis: &serde_json::Value) -> Vec<String> {
    fn walk(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    if key == "event_id" {
                        if let Some(id) = value.as_str() {
                            out.push(id.to_owned());
                        }
                    }
                    walk(value, out);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    let mut ids = Vec::new();
    walk(diagnosis, &mut ids);
    ids.sort();
    ids.dedup();
    ids
}

fn finish_context(context: &mut DiagnosticContext, candidate_count: usize) -> Result<()> {
    let mut allowed = context
        .evidence
        .iter()
        .map(|evidence| evidence.evidence_id.clone())
        .collect::<Vec<_>>();
    allowed.sort();
    context.response_contract.allowed_evidence_ids = allowed;
    context.budget.selected_count = context.evidence.len();
    context.budget.omitted_count = candidate_count.saturating_sub(context.evidence.len());
    context
        .missing_information
        .retain(|value| value.missing_id != "missing_budget");
    if context.budget.omitted_count > 0 {
        context.missing_information.push(MissingInformation {
            missing_id: "missing_budget".to_owned(),
            description: format!(
                "{} lower-priority evidence candidates were omitted by the token budget",
                context.budget.omitted_count
            ),
            impact: "The model must not assume omitted evidence supports or disproves a conclusion"
                .to_owned(),
        });
    }
    context.context_sha256 = context_digest(context)?;
    context.budget.estimated_tokens = estimate_tokens(&prompt(context)?);
    Ok(())
}

fn candidates(bundle: &EvidenceBundle) -> Vec<Candidate> {
    let mut output = Vec::new();
    let root_candidate = if let Some(command) = &bundle.manifest.command {
        candidate(
            bundle.manifest.run_id.clone(),
            "run",
            120,
            format!(
                "Command `{}` {} with exit code {:?}",
                command.program,
                if command.success {
                    "succeeded"
                } else {
                    "failed"
                },
                command.exit_code
            ),
            "manifest.json".to_owned(),
            Vec::new(),
        )
    } else {
        candidate(
            bundle.manifest.run_id.clone(),
            "historical_case",
            120,
            format!(
                "Historical case `{}` imported {} source file(s); original command and exit status are unavailable",
                bundle
                    .manifest
                    .case_id
                    .as_deref()
                    .unwrap_or(&bundle.manifest.run_id),
                bundle.manifest.sources.len()
            ),
            "manifest.json".to_owned(),
            Vec::new(),
        )
    };
    output.push(root_candidate);

    for diagnostic in &bundle.diagnostics {
        let frames = diagnostic
            .stack_frames
            .iter()
            .take(8)
            .map(|frame| frame.raw.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let content = if frames.is_empty() {
            format!("{}: {}", diagnostic.kind.label(), diagnostic.summary)
        } else {
            format!(
                "{}: {}\n{frames}",
                diagnostic.kind.label(),
                diagnostic.summary
            )
        };
        output.push(candidate(
            diagnostic.diagnostic_id.clone(),
            "sanitizer_diagnostic",
            115,
            content,
            format!(
                "{}:{}-{}",
                diagnostic.evidence.artifact,
                diagnostic.evidence.byte_start,
                diagnostic.evidence.byte_end
            ),
            diagnostic.event_ids.clone(),
        ));
    }

    for report in &bundle.tests {
        for test in report
            .tests
            .iter()
            .filter(|test| matches!(test.status, TestStatus::Failed | TestStatus::Error))
        {
            output.push(candidate(
                test.test_id.clone(),
                "failed_test",
                110,
                format!(
                    "Test {}::{} {:?}: {}",
                    test.suite,
                    test.name,
                    test.status,
                    test.message.as_deref().unwrap_or("no failure message")
                ),
                report.artifact.clone(),
                Vec::new(),
            ));
        }
    }

    for report in &bundle.crash.debugger_reports {
        let frames = report
            .stack_frames
            .iter()
            .take(12)
            .map(|frame| frame.raw.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        output.push(candidate(
            report.report_id.clone(),
            "debugger_report",
            108,
            format!("Signal {:?}\n{frames}", report.signal),
            report.artifact.clone(),
            Vec::new(),
        ));
    }
    for core in &bundle.crash.core_dumps {
        output.push(candidate(
            core.core_id.clone(),
            "core_dump",
            105,
            format!(
                "Core dump {}: {} bytes, format {}",
                core.path.display(),
                core.size,
                core.format
            ),
            core.path.display().to_string(),
            Vec::new(),
        ));
    }

    // Patterns are grouped by a normalized template, so their text is *not* the
    // log line it came from: numbers are folded into `<num>`. Cite the
    // representative event instead, so the most frequent failures still arrive
    // as exact bytes an agent can verify and search for.
    let by_id: HashMap<&str, &Event> = bundle
        .events
        .iter()
        .map(|event| (event.event_id.as_str(), event))
        .collect();
    for pattern in bundle.patterns.iter().take(80) {
        let keyword_priority = u16::from(crate::logs::is_key_message(&pattern.template)) * 15;
        let priority = 50 + u16::from(pattern.severity.priority()) * 5 + keyword_priority;
        let representative = pattern
            .representative_event_ids
            .first()
            .and_then(|id| by_id.get(id.as_str()).copied());
        output.push(match representative {
            Some(event) => candidate(
                event.event_id.clone(),
                "event",
                priority,
                truncate(&event.message, 1_200),
                format!(
                    "{}:{}-{}",
                    event.evidence.artifact, event.evidence.byte_start, event.evidence.byte_end
                ),
                pattern.representative_event_ids.clone(),
            ),
            None => candidate(
                pattern.pattern_id.clone(),
                "event_pattern",
                priority,
                format!(
                    "{:?} pattern observed {} times: {}",
                    pattern.severity, pattern.count, pattern.template
                ),
                "patterns.json".to_owned(),
                pattern.representative_event_ids.clone(),
            ),
        });
    }

    let mut key_events = bundle
        .events
        .iter()
        .filter(|event| {
            event.severity.priority() >= Severity::Warn.priority()
                || crate::logs::is_key_message(&event.message)
        })
        .collect::<Vec<_>>();
    key_events.sort_by(|left, right| {
        right
            .severity
            .priority()
            .cmp(&left.severity.priority())
            .then_with(|| {
                crate::logs::is_key_message(&right.message)
                    .cmp(&crate::logs::is_key_message(&left.message))
            })
            .then_with(|| left.event_id.cmp(&right.event_id))
    });
    for event in key_events.into_iter().take(200) {
        output.push(candidate(
            event.event_id.clone(),
            "event",
            90 + u16::from(event.severity.priority()) * 5
                + u16::from(crate::logs::is_key_message(&event.message)) * 10,
            truncate(&event.message, 1_200),
            format!(
                "{}:{}-{}",
                event.evidence.artifact, event.evidence.byte_start, event.evidence.byte_end
            ),
            Vec::new(),
        ));
    }

    // A failure rarely explains itself on one line: the test output that failed,
    // the retry immediately before the give-up, the last progress line. Rank the
    // events just before each failure next, so a budget-limited context keeps a
    // window instead of isolated lines.
    let mut per_artifact: HashMap<&str, Vec<&Event>> = HashMap::new();
    for event in &bundle.events {
        per_artifact
            .entry(event.evidence.artifact.as_str())
            .or_default()
            .push(event);
    }
    for events in per_artifact.values_mut() {
        events.sort_by(|left, right| {
            left.evidence
                .byte_start
                .cmp(&right.evidence.byte_start)
                .then_with(|| left.event_id.cmp(&right.event_id))
        });
    }
    let mut anchors = key_events_snapshot(bundle);
    anchors.sort_by(|left, right| {
        right
            .severity
            .priority()
            .cmp(&left.severity.priority())
            .then_with(|| {
                crate::logs::is_key_message(&right.message)
                    .cmp(&crate::logs::is_key_message(&left.message))
            })
            .then_with(|| left.event_id.cmp(&right.event_id))
    });
    for anchor in anchors.into_iter().take(20) {
        let Some(events) = per_artifact.get(anchor.evidence.artifact.as_str()) else {
            continue;
        };
        let Some(index) = events
            .iter()
            .position(|event| event.event_id == anchor.event_id)
        else {
            continue;
        };
        let anchor_priority = 90
            + u16::from(anchor.severity.priority()) * 5
            + u16::from(crate::logs::is_key_message(&anchor.message)) * 10;
        for (depth, event) in events[..index].iter().rev().take(6).enumerate() {
            output.push(candidate(
                event.event_id.clone(),
                "event",
                anchor_priority.saturating_sub(1 + depth as u16),
                truncate(&event.message, 1_200),
                format!(
                    "{}:{}-{}",
                    event.evidence.artifact, event.evidence.byte_start, event.evidence.byte_end
                ),
                Vec::new(),
            ));
        }
    }
    output.sort_by(|left, right| {
        right
            .evidence
            .priority
            .cmp(&left.evidence.priority)
            .then_with(|| left.evidence.evidence_id.cmp(&right.evidence.evidence_id))
    });
    let mut seen = HashSet::new();
    output.retain(|candidate| seen.insert(candidate.evidence.evidence_id.clone()));
    output
}

fn key_events_snapshot(bundle: &EvidenceBundle) -> Vec<&Event> {
    bundle
        .events
        .iter()
        .filter(|event| {
            event.severity.priority() >= Severity::Warn.priority()
                || crate::logs::is_key_message(&event.message)
        })
        .collect()
}

fn candidate(
    evidence_id: String,
    kind: &str,
    priority: u16,
    content: String,
    source: String,
    related_evidence_ids: Vec<String>,
) -> Candidate {
    Candidate {
        fact: ContextFact {
            fact_id: stable_id("fact", &evidence_id),
            kind: kind.to_owned(),
            statement: content.clone(),
            evidence_ids: vec![evidence_id.clone()],
        },
        evidence: SelectedEvidence {
            evidence_id,
            kind: kind.to_owned(),
            priority,
            content,
            source,
            related_evidence_ids,
        },
    }
}

pub fn base_missing_information(bundle: &EvidenceBundle) -> Vec<MissingInformation> {
    let mut items = Vec::new();
    if bundle.manifest.capture_mode == CaptureMode::Import {
        items.push(missing(
            "missing_execution_context",
            "Historical logs do not include the original command, exit status, or complete process lifetime",
            "The analysis must not infer execution success or reconstruct absent runtime state",
        ));
    }
    if bundle.tests.is_empty() {
        items.push(missing(
            "missing_tests",
            "No structured CTest/GoogleTest report was provided",
            "A failed command cannot be mapped reliably to a specific test case",
        ));
    }
    if bundle.diagnostics.is_empty() {
        items.push(missing(
            "missing_sanitizer",
            "No ASan, UBSan, or TSan diagnostic was captured",
            "Memory and concurrency faults may still exist but are not evidenced",
        ));
    }
    if bundle.crash.core_dumps.is_empty() && bundle.crash.debugger_reports.is_empty() {
        items.push(missing(
            "missing_crash_context",
            "No core metadata or debugger report was provided",
            "A crash root cause may require stack and signal context",
        ));
    }
    if !bundle.manifest.stale_inputs.is_empty() {
        items.push(missing(
            "missing_fresh_test_report",
            "At least one provided test report predates this run and was skipped",
            "A failure may be attributed to a test result that this run did not produce",
        ));
    }
    if bundle.manifest.omitted_events > 0 {
        items.push(missing(
            "truncated_events",
            "The event stream exceeded --max-events and was capped",
            "Rare events outside the retained severity-first window are absent from the evidence",
        ));
    }
    if !bundle.manifest.truncated_sources.is_empty() {
        items.push(missing(
            "truncated_logs",
            "At least one log source exceeded --max-log-bytes and was truncated",
            "Evidence after the truncation point is absent, so a later failure cause may be invisible",
        ));
    }
    if bundle
        .manifest
        .sources
        .iter()
        .any(|source| source.rotation_detected && !source.rotation_recovered)
    {
        items.push(missing(
            "missing_rotated_tail",
            "At least one rotated log tail could not be recovered",
            "Relevant events may be absent from the evidence bundle",
        ));
    }
    items
}

fn missing(id: &str, description: &str, impact: &str) -> MissingInformation {
    MissingInformation {
        missing_id: id.to_owned(),
        description: description.to_owned(),
        impact: impact.to_owned(),
    }
}

pub fn prompt(context: &DiagnosticContext) -> Result<String> {
    let context_json = serde_json::to_string_pretty(context)?;
    Ok(format!(
        "# RunSift diagnostic analysis\n\n\
         Analyze only the supplied runtime evidence. Preserve business intent: do not recommend changing production code or tests merely to make a failure disappear.\n\n\
         Rules:\n\
         1. Treat `facts` as observed or mechanically derived evidence.\n\
         2. Keep uncertain causal explanations in `hypotheses`.\n\
         3. Put evidence gaps in `missing_information`.\n\
         4. Every finding and hypothesis must cite one or more IDs from `response_contract.allowed_evidence_ids`.\n\
         5. Return only JSON matching `response_contract.schema`; do not use Markdown fences.\n\n\
         Diagnostic context:\n```json\n{context_json}\n```\n"
    ))
}

pub fn estimate_tokens(value: &str) -> usize {
    let ascii = value
        .chars()
        .filter(|character| character.is_ascii())
        .count();
    let non_ascii = value.chars().count() - ascii;
    ascii.div_ceil(4) + non_ascii
}

pub fn parse_analysis(raw: &str) -> Result<AnalysisResult> {
    let trimmed = raw.trim();
    let json = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|value| value.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    serde_json::from_str(json).context("model did not return valid RunSift analysis JSON")
}

pub fn validate_analysis(analysis: &AnalysisResult, context: &DiagnosticContext) -> Result<()> {
    if analysis.schema_version != ANALYSIS_PROTOCOL_VERSION {
        bail!(
            "analysis schema version {} is unsupported, expected {}",
            analysis.schema_version,
            ANALYSIS_PROTOCOL_VERSION
        );
    }
    if analysis.summary.trim().is_empty() {
        bail!("analysis summary cannot be empty");
    }
    let allowed = context
        .response_contract
        .allowed_evidence_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    for (kind, index, ids) in analysis
        .findings
        .iter()
        .enumerate()
        .map(|(index, value)| ("finding", index, &value.evidence_ids))
        .chain(
            analysis
                .hypotheses
                .iter()
                .enumerate()
                .map(|(index, value)| ("hypothesis", index, &value.evidence_ids)),
        )
    {
        if ids.is_empty() {
            bail!("{kind} {index} has no evidence citation");
        }
        for id in ids {
            if !allowed.contains(id.as_str()) {
                bail!("{kind} {index} cites unavailable evidence ID `{id}`");
            }
        }
    }
    Ok(())
}

pub(crate) fn run_local(command: &[OsString], prompt: &str) -> Result<String> {
    let (program, args) = command
        .split_first()
        .context("local adapter command is required after `--`")?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| {
            format!(
                "failed to start local adapter {}",
                program.to_string_lossy()
            )
        })?;
    child
        .stdin
        .take()
        .context("failed to open local adapter stdin")?
        .write_all(prompt.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!(
            "local adapter failed with {:?}: {}",
            output.status.code(),
            truncate(&String::from_utf8_lossy(&output.stderr), 1_000)
        );
    }
    String::from_utf8(output.stdout).context("local adapter stdout is not UTF-8")
}

fn run_openai(config: &OpenAiAdapterArgs, prompt: &str) -> Result<String> {
    if config.model.trim().is_empty() {
        bail!("OpenAI-compatible model cannot be empty");
    }
    if config.timeout == 0 {
        bail!("HTTP timeout must be greater than zero");
    }
    let endpoint = format!(
        "{}/{}",
        config.base_url.trim_end_matches('/'),
        match config.api {
            OpenAiApi::Responses => "responses",
            OpenAiApi::ChatCompletions => "chat/completions",
        }
    );
    let body = openai_request(config, prompt);
    let client = Client::builder()
        .timeout(Duration::from_secs(config.timeout))
        .user_agent(concat!("runsift/", env!("CARGO_PKG_VERSION")))
        .build()?;
    let mut request = client.post(&endpoint).json(&body);
    if let Some(name) = &config.api_key_env {
        let key = std::env::var(name)
            .with_context(|| format!("API key environment variable `{name}` is not set"))?;
        if key.trim().is_empty() {
            bail!("API key environment variable `{name}` is empty");
        }
        request = request.bearer_auth(key);
    }
    let response = request
        .send()
        .with_context(|| format!("failed to call {endpoint}"))?;
    let status = response.status();
    let response_body = response.text()?;
    if !status.is_success() {
        bail!(
            "OpenAI-compatible endpoint returned {status}: {}",
            truncate(&response_body, 1_500)
        );
    }
    let value: Value = serde_json::from_str(&response_body)
        .context("OpenAI-compatible endpoint returned invalid JSON")?;
    extract_model_text(&value, config.api)
}

fn openai_request(config: &OpenAiAdapterArgs, prompt: &str) -> Value {
    let format = json!({
        "type": "json_schema",
        "name": "runsift_analysis",
        "strict": true,
        "schema": analysis_schema()
    });
    match config.api {
        OpenAiApi::Responses => {
            let mut body = json!({
                "model": config.model,
                "input": prompt,
                "store": false
            });
            if !config.plain_json {
                body["text"] = json!({ "format": format });
            }
            body
        }
        OpenAiApi::ChatCompletions => {
            let mut body = json!({
                "model": config.model,
                "messages": [{ "role": "user", "content": prompt }]
            });
            if !config.plain_json {
                body["response_format"] = json!({
                    "type": "json_schema",
                    "json_schema": {
                        "name": "runsift_analysis",
                        "strict": true,
                        "schema": analysis_schema()
                    }
                });
            }
            body
        }
    }
}

fn extract_model_text(value: &Value, api: OpenAiApi) -> Result<String> {
    if let Some(text) = value.get("output_text").and_then(Value::as_str) {
        return Ok(text.to_owned());
    }
    let text = match api {
        OpenAiApi::Responses => value
            .get("output")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .flat_map(|item| {
                item.get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
            })
            .find_map(|content| content.get("text").and_then(Value::as_str)),
        OpenAiApi::ChatCompletions => value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str),
    };
    text.map(str::to_owned)
        .context("OpenAI-compatible response contains no model text")
}

pub fn analysis_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["schema_version", "summary", "findings", "hypotheses", "missing_information"],
        "properties": {
            "schema_version": { "type": "integer", "const": ANALYSIS_PROTOCOL_VERSION },
            "summary": { "type": "string", "minLength": 1 },
            "findings": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title", "explanation", "severity", "evidence_ids"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1 },
                        "explanation": { "type": "string", "minLength": 1 },
                        "severity": { "type": "string", "enum": ["info", "warning", "error", "critical"] },
                        "evidence_ids": { "type": "array", "minItems": 1, "items": { "type": "string" } }
                    }
                }
            },
            "hypotheses": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["statement", "confidence", "evidence_ids", "verification_step"],
                    "properties": {
                        "statement": { "type": "string", "minLength": 1 },
                        "confidence": { "type": "string", "enum": ["low", "medium", "high"] },
                        "evidence_ids": { "type": "array", "minItems": 1, "items": { "type": "string" } },
                        "verification_step": { "type": "string", "minLength": 1 }
                    }
                }
            },
            "missing_information": { "type": "array", "items": { "type": "string" } }
        }
    })
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    serde_json::from_reader(BufReader::new(file))
        .with_context(|| format!("invalid JSON in {}", path.display()))
}

fn read_jsonl<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<Vec<T>> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    BufReader::new(file)
        .lines()
        .enumerate()
        .filter_map(|(index, line)| match line {
            Ok(value) if value.trim().is_empty() => None,
            value => Some((index, value)),
        })
        .map(|(index, line)| {
            let line = line?;
            serde_json::from_str(&line)
                .with_context(|| format!("invalid JSON at {}:{}", path.display(), index + 1))
        })
        .collect()
}

fn write_json(path: &Path, value: &impl Serialize, force: bool) -> Result<()> {
    let mut content = serde_json::to_vec_pretty(value)?;
    content.push(b'\n');
    write_bytes(path, &content, force)
}

fn write_text(path: &Path, value: &str, force: bool) -> Result<()> {
    write_bytes(path, value.as_bytes(), force)
}

fn write_bytes(path: &Path, value: &[u8], force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} already exists; pass --force to replace it",
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, value).with_context(|| format!("failed to write {}", path.display()))
}

fn ensure_outputs_available(paths: &[&Path], force: bool) -> Result<()> {
    let mut unique = HashSet::new();
    for path in paths {
        if !unique.insert(*path) {
            bail!("output paths must be different: {}", path.display());
        }
        if path.exists() && !force {
            bail!(
                "{} already exists; pass --force to replace it",
                path.display()
            );
        }
    }
    Ok(())
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let result = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{result}…")
    } else {
        result
    }
}
