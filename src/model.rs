use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Evidence bundle schema written by this version of RunSift.
///
/// Version 3 added `Manifest.capture_mode`; version 4 added `Event.seq` and
/// `Manifest.stale_inputs`; version 5 adds structured `Event.fields` and the
/// collection limits `Manifest.omitted_events` / `Manifest.truncated_sources`.
/// All of them are additive, so versions 2 through 4 remain readable.
pub const EVIDENCE_SCHEMA_VERSION: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Critical,
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    #[default]
    Live,
    Import,
}

impl Severity {
    pub fn priority(self) -> u8 {
        match self {
            Self::Critical => 6,
            Self::Error => 5,
            Self::Warn => 4,
            Self::Info => 3,
            Self::Debug => 2,
            Self::Trace => 1,
            Self::Unknown => 0,
        }
    }

    /// Lowercase name used in machine-readable output and queries.
    pub fn label(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Critical => "critical",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CorrelationContext {
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceRef {
    pub artifact: String,
    pub source_path: PathBuf,
    pub byte_start: u64,
    pub byte_end: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_range: Option<[u64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub event_id: String,
    /// Position of this event in the collection order of the run.
    ///
    /// `seq` is the tiebreaker when two events share a timestamp (or have no
    /// timestamp at all, in which case `observed_at` is the same instant for
    /// every event of the run) so the bundle keeps source order instead of
    /// falling back to hash order. Schema 2 bundles have no `seq`; `seq` is
    /// backfilled from the `events.jsonl` line order when they are loaded.
    #[serde(default)]
    pub seq: u64,
    pub context: CorrelationContext,
    pub observed_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<DateTime<Utc>>,
    pub severity: Severity,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logger: Option<String>,
    pub message: String,
    /// Structured fields extracted from a JSON-lines record (or a profile), so
    /// an agent can query them instead of re-parsing the message text.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
    pub evidence: EvidenceRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pattern {
    pub pattern_id: String,
    pub severity: Severity,
    pub template: String,
    pub count: usize,
    pub first_observed_at: DateTime<Utc>,
    pub last_observed_at: DateTime<Utc>,
    pub representative_event_ids: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GitInfo {
    pub root: PathBuf,
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub dirty: bool,
    pub changed_files: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SourceSummary {
    pub path: PathBuf,
    pub initial_size: u64,
    pub final_size: u64,
    pub collected_bytes: u64,
    pub reset_detected: bool,
    pub rotation_detected: bool,
    pub rotation_recovered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<DateTime<Utc>>,
    pub segments: Vec<SourceSegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceSegment {
    pub path: PathBuf,
    pub artifact: String,
    pub byte_start: u64,
    pub byte_end: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestFramework {
    CTest,
    GoogleTest,
    JUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TestStatus {
    Passed,
    Failed,
    Error,
    Skipped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestCase {
    pub test_id: String,
    pub suite: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    pub status: TestStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestReport {
    pub source_path: PathBuf,
    pub artifact: String,
    pub framework: TestFramework,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub errors: usize,
    pub skipped: usize,
    pub tests: Vec<TestCase>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticKind {
    #[serde(rename = "address_sanitizer")]
    Address,
    #[serde(rename = "undefined_behavior_sanitizer")]
    UndefinedBehavior,
    #[serde(rename = "thread_sanitizer")]
    Thread,
}

impl DiagnosticKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Address => "ASan",
            Self::UndefinedBehavior => "UBSan",
            Self::Thread => "TSan",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackFrame {
    pub index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub raw: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Diagnostic {
    pub diagnostic_id: String,
    pub context: CorrelationContext,
    pub kind: DiagnosticKind,
    pub summary: String,
    pub stack_frames: Vec<StackFrame>,
    pub evidence: EvidenceRef,
    pub event_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreDump {
    pub core_id: String,
    pub path: PathBuf,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<DateTime<Utc>>,
    pub format: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DebuggerKind {
    Gdb,
    Lldb,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebuggerReport {
    pub report_id: String,
    pub context: CorrelationContext,
    pub source_path: PathBuf,
    pub artifact: String,
    pub debugger: DebuggerKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    pub stack_frames: Vec<StackFrame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashEvidence {
    pub core_dumps: Vec<CoreDump>,
    pub debugger_reports: Vec<DebuggerReport>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CommandResult {
    pub program: String,
    pub args: Vec<String>,
    pub exit_code: Option<i32>,
    pub success: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    #[serde(default)]
    pub capture_mode: CaptureMode,
    pub run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case_id: Option<String>,
    pub context: CorrelationContext,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub working_directory: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_started_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_finished_at: Option<DateTime<Utc>>,
    pub redacted: bool,
    pub git: Option<GitInfo>,
    pub sources: Vec<SourceSummary>,
    pub event_count: usize,
    pub pattern_count: usize,
    pub test_count: usize,
    pub failed_test_count: usize,
    pub diagnostic_count: usize,
    pub core_dump_count: usize,
    pub debugger_report_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_profile: Option<String>,
    /// Input files that were rejected because they predate this run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_inputs: Vec<PathBuf>,
    /// Events dropped because the run exceeded `--max-events`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted_events: u64,
    /// Sources that were only partially read because they exceeded `--max-log-bytes`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub truncated_sources: Vec<PathBuf>,
    pub artifacts: Vec<String>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}
