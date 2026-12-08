use std::collections::BTreeMap;
use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, Utc};
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::cli::LogFormat;
use crate::fields;
use crate::model::{
    CorrelationContext, Event, EvidenceRef, Severity, SourceSegment, SourceSummary,
};
use crate::profile::LogProfile;
use crate::redact;

/// `[Sun Dec 04 04:47:44 2005]` — Apache's error log and many proxies.
static APACHE_TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\[(?P<value>[A-Z][a-z]{2} [A-Z][a-z]{2} +\d{1,2} \d{2}:\d{2}:\d{2} \d{4})\]")
        .unwrap()
});
/// `081109 203615 148` — Hadoop and other C tools print MMDDYY HHMMSS msec.
static COMPACT_TIMESTAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?P<date>\d{6}) (?P<time>\d{6}) \d+\b").unwrap());
static TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\[?(?P<value>\d{4}-\d{2}-\d{2}[ T]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?)",
    )
    .unwrap()
});
static SEVERITY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[\s\[=])(trace|debug|info|warn|warning|err|error|critical|fatal)(?:[\]\s:]|$)",
    )
    .unwrap()
});
static THREAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\[(?:thread|tid)?[ =:]*(?P<value>[0-9a-fx]+)\]").unwrap());
static KEY_SIGNAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(error|failed?|failure|fatal|panic|exception|timeout|corrupt(?:ed|ion)?|invalid|mismatch|dropped|missing|lost|abort(?:ed)?|segmentation fault|sigsegv)\b",
    )
    .unwrap()
});

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

#[cfg(not(unix))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity;

#[derive(Debug)]
pub struct Snapshot {
    path: PathBuf,
    initial_size: u64,
    identity: Option<FileIdentity>,
}

#[derive(Debug)]
pub struct Delta {
    pub artifact: String,
    pub content: String,
    pub events: Vec<Event>,
    original_bytes: u64,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct CollectedSource {
    pub deltas: Vec<Delta>,
    pub summary: SourceSummary,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct ImportedLog {
    pub content: Vec<u8>,
    pub raw_content: String,
    pub events: Vec<Event>,
    pub summary: SourceSummary,
    pub truncated: bool,
}

/// A record boundary inside one captured or imported byte buffer.
///
/// `start` and `end` are byte offsets into the buffer, not into the file, so a
/// source that only read a prefix still produces offsets relative to that
/// prefix. This is the only thing a format implementation has to provide; the
/// rest of the pipeline is format-agnostic.
#[derive(Debug)]
pub struct RawRecord {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Splits a byte buffer into candidate log records.
///
/// Implementations are cheap and stateless so that adding a format means
/// adding a source, not touching the event, pattern, or evidence pipeline.
pub trait RecordSource {
    fn split(&self, content: &[u8]) -> Vec<RawRecord>;
}

/// Text logs: one record starts at a timestamp, a severity token, or a line
/// that is not a continuation of the previous record.
pub struct TextSource<'a> {
    pub profile: Option<&'a LogProfile>,
}

impl RecordSource for TextSource<'_> {
    fn split(&self, content: &[u8]) -> Vec<RawRecord> {
        let mut records = Vec::new();
        let mut current: Option<RawRecord> = None;
        let mut offset = 0;

        for line in content.split_inclusive(|byte| *byte == b'\n') {
            let line_start = offset;
            offset += line.len();
            let line_end = offset;
            let line = String::from_utf8_lossy(line);
            let trimmed = line.trim_end_matches(['\r', '\n']);
            let starts_record = self
                .profile
                .and_then(|value| value.captures(trimmed))
                .is_some()
                || TIMESTAMP.is_match(trimmed)
                || SEVERITY.is_match(trimmed)
                || current.is_none()
                || !is_continuation(trimmed);

            if starts_record {
                if let Some(record) = current.take() {
                    records.push(record);
                }
                current = Some(RawRecord {
                    start: line_start,
                    end: line_end,
                    text: trimmed.to_owned(),
                });
            } else if let Some(record) = current.as_mut() {
                record.end = line_end;
                record.text.push('\n');
                record.text.push_str(trimmed);
            }
        }

        if let Some(record) = current {
            records.push(record);
        }
        records
    }
}

/// Structured logs: every non-empty line is one JSON object.
pub struct JsonLinesSource;

impl RecordSource for JsonLinesSource {
    fn split(&self, content: &[u8]) -> Vec<RawRecord> {
        let mut records = Vec::new();
        let mut offset = 0;
        for line in content.split_inclusive(|byte| *byte == b'\n') {
            let start = offset;
            offset += line.len();
            let text = String::from_utf8_lossy(line)
                .trim_end_matches(['\r', '\n'])
                .to_owned();
            if text.trim().is_empty() {
                continue;
            }
            records.push(RawRecord {
                start,
                end: offset,
                text,
            });
        }
        records
    }
}

pub fn snapshot(path: PathBuf) -> Snapshot {
    let metadata = path.metadata().ok();
    Snapshot {
        initial_size: metadata.as_ref().map_or(0, |value| value.len()),
        identity: metadata.as_ref().and_then(file_identity),
        path,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn collect(
    snapshot: Snapshot,
    artifact_prefix: &str,
    observed_at: DateTime<Utc>,
    redact_enabled: bool,
    profile: Option<&LogProfile>,
    format: LogFormat,
    max_bytes: Option<u64>,
    context: &CorrelationContext,
) -> Result<CollectedSource> {
    let current_metadata = snapshot.path.metadata().ok();
    let current_identity = current_metadata.as_ref().and_then(file_identity);
    let final_size = current_metadata.as_ref().map_or(0, |value| value.len());
    let reset_detected = snapshot.identity == current_identity
        && current_metadata
            .as_ref()
            .is_some_and(|metadata| metadata.len() < snapshot.initial_size);
    let rotation_detected = snapshot.identity.is_some() && snapshot.identity != current_identity;
    let mut requests = Vec::<(PathBuf, u64)>::new();
    let mut rotation_recovered = false;

    if rotation_detected {
        if let Some(rotated) = find_identity(&snapshot.path, snapshot.identity) {
            let start = rotated
                .metadata()
                .map(|metadata| snapshot.initial_size.min(metadata.len()))
                .unwrap_or(0);
            requests.push((rotated, start));
            rotation_recovered = true;
        }
        if current_metadata.is_some() {
            requests.push((snapshot.path.clone(), 0));
        }
    } else if current_metadata.is_some() {
        requests.push((
            snapshot.path.clone(),
            if reset_detected {
                0
            } else {
                snapshot.initial_size
            },
        ));
    }

    if requests.is_empty() {
        bail!(
            "log {} is unavailable after the command",
            snapshot.path.display()
        );
    }

    let multiple = requests.len() > 1;
    let mut deltas = Vec::with_capacity(requests.len());
    let mut segments = Vec::with_capacity(requests.len());
    let mut collected_bytes = 0_u64;
    let mut truncated = false;
    for (index, (path, start)) in requests.into_iter().enumerate() {
        let artifact = segment_artifact(artifact_prefix, index, &path, multiple);
        let delta = read_delta(
            &path,
            artifact.clone(),
            start,
            observed_at,
            redact_enabled,
            profile,
            format,
            max_bytes,
            context,
        )?;
        truncated |= delta.truncated;
        let byte_end = start + delta.original_bytes;
        collected_bytes += delta.original_bytes;
        segments.push(SourceSegment {
            path,
            artifact,
            byte_start: start,
            byte_end,
        });
        deltas.push(delta);
    }

    Ok(CollectedSource {
        deltas,
        truncated,
        summary: SourceSummary {
            path: snapshot.path,
            initial_size: snapshot.initial_size,
            final_size,
            collected_bytes,
            reset_detected,
            rotation_detected,
            rotation_recovered,
            sha256: None,
            modified_at: current_metadata
                .and_then(|metadata| metadata.modified().ok())
                .map(DateTime::<Utc>::from),
            segments,
        },
    })
}

#[allow(clippy::too_many_arguments)]
pub fn import_file(
    path: &Path,
    artifact: String,
    imported_at: DateTime<Utc>,
    redact_enabled: bool,
    profile: Option<&LogProfile>,
    format: LogFormat,
    max_bytes: Option<u64>,
    context: &CorrelationContext,
) -> Result<ImportedLog> {
    let before = path
        .metadata()
        .with_context(|| format!("failed to inspect historical log {}", path.display()))?;
    let (bytes, truncated) = read_capped(path, 0, max_bytes)?;
    let after = path
        .metadata()
        .with_context(|| format!("failed to inspect historical log {}", path.display()))?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        bail!(
            "historical log {} changed during import; retry after the file is stable",
            path.display()
        );
    }
    let raw_content = String::from_utf8_lossy(&bytes).into_owned();
    // A record with no parseable timestamp is observed when the file was
    // written, not when we imported it; otherwise it sorts after every dated line.
    let observed_at = before
        .modified()
        .ok()
        .map(DateTime::<Utc>::from)
        .unwrap_or(imported_at);
    let options = ParseOptions {
        observed_at,
        redact_enabled,
        profile,
        format,
        context,
    };
    let mut events = parse_event_bytes(path, &artifact, 0, &bytes, &options);
    let sha256 = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let size = before.len();
    let collected = bytes.len() as u64;
    let content = if redact_enabled {
        let content = redact::text(&raw_content, true).into_bytes();
        map_artifact_ranges(&bytes, &content, &mut events);
        content
    } else {
        for event in &mut events {
            event.evidence.artifact_range =
                Some([event.evidence.byte_start, event.evidence.byte_end]);
        }
        bytes
    };

    Ok(ImportedLog {
        content,
        raw_content,
        events,
        truncated,
        summary: SourceSummary {
            path: path.to_path_buf(),
            initial_size: size,
            final_size: size,
            collected_bytes: collected,
            reset_detected: false,
            rotation_detected: false,
            rotation_recovered: false,
            sha256: Some(sha256),
            modified_at: after.modified().ok().map(DateTime::<Utc>::from),
            segments: vec![SourceSegment {
                path: path.to_path_buf(),
                artifact,
                byte_start: 0,
                byte_end: collected,
            }],
        },
    })
}

fn map_artifact_ranges(original: &[u8], artifact: &[u8], events: &mut [Event]) {
    let mut source_end = 0;
    let mut artifact_end = 0;
    let mut ranges = Vec::with_capacity(events.len());
    let mut advance = |end| {
        let text = String::from_utf8_lossy(&original[source_end..end]);
        let redacted = redact::text(&text, true);
        let next = artifact_end + redacted.len();
        if artifact.get(artifact_end..next) != Some(redacted.as_bytes()) {
            return None;
        }
        source_end = end;
        artifact_end = next;
        Some(next as u64)
    };
    for event in events.iter() {
        let Some(start) = advance(event.evidence.byte_start as usize) else {
            return;
        };
        let Some(end) = advance(event.evidence.byte_end as usize) else {
            return;
        };
        ranges.push([start, end]);
    }
    // Redaction can span multiple records. Publish ranges only if the slices
    // collectively reproduce the full-file redaction.
    if advance(original.len()) == Some(artifact.len() as u64) {
        for (event, range) in events.iter_mut().zip(ranges) {
            event.evidence.artifact_range = Some(range);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn parse_events(
    source_path: &Path,
    artifact: &str,
    base_offset: u64,
    content: &str,
    observed_at: DateTime<Utc>,
    profile: Option<&LogProfile>,
    format: LogFormat,
    redact_enabled: bool,
    context: &CorrelationContext,
) -> Vec<Event> {
    let options = ParseOptions {
        observed_at,
        redact_enabled,
        profile,
        format,
        context,
    };
    parse_event_bytes(
        source_path,
        artifact,
        base_offset,
        content.as_bytes(),
        &options,
    )
}

/// Keep at most `cap` events.
///
/// Warnings, errors, and critical events are kept first because they are the
/// evidence a diagnostic conclusion depends on; the remaining budget goes to
/// the most recent events, where crash output lives. Returns the number of
/// events that were dropped.
pub fn limit_events(events: &mut Vec<Event>, cap: usize) -> u64 {
    if events.len() <= cap {
        return 0;
    }
    let total = events.len();
    let mut keep = vec![false; total];
    let mut kept = 0;
    for (index, event) in events.iter().enumerate() {
        if kept == cap {
            break;
        }
        if event.severity.priority() >= 4 {
            keep[index] = true;
            kept += 1;
        }
    }
    for index in (0..total).rev() {
        if kept == cap {
            break;
        }
        if !keep[index] {
            keep[index] = true;
            kept += 1;
        }
    }
    let mut index = 0;
    events.retain(|_| {
        let selected = keep[index];
        index += 1;
        selected
    });
    (total - kept) as u64
}

pub fn is_key_message(message: &str) -> bool {
    KEY_SIGNAL.is_match(message)
}

struct ParseOptions<'a> {
    observed_at: DateTime<Utc>,
    redact_enabled: bool,
    profile: Option<&'a LogProfile>,
    format: LogFormat,
    context: &'a CorrelationContext,
}

fn parse_event_bytes(
    source_path: &Path,
    artifact: &str,
    base_offset: u64,
    content: &[u8],
    options: &ParseOptions<'_>,
) -> Vec<Event> {
    let records = match options.format {
        LogFormat::Text => TextSource {
            profile: options.profile,
        }
        .split(content),
        LogFormat::JsonLines => JsonLinesSource.split(content),
    };

    records
        .into_iter()
        .filter(|record| !record.text.trim().is_empty())
        .map(|record| {
            let fields = match options.format {
                LogFormat::Text => options
                    .profile
                    .and_then(|value| profile_fields(value, &record.text))
                    .unwrap_or_else(|| default_fields(&record.text)),
                // A line that is not JSON must still become an event: falling
                // back to text parsing keeps mixed streams diagnosable.
                LogFormat::JsonLines => {
                    json_fields(&record.text).unwrap_or_else(|| default_fields(&record.text))
                }
            };
            // Structured logs often write the time as a field instead of a line
            // prefix, e.g. `ts=2026-09-01T03:03:44.650Z`.
            let timestamp = fields
                .timestamp
                .or_else(|| timestamp_from_fields(&fields.fields));
            let message = redact::text(
                &display_message(&fields.message, &fields.fields),
                options.redact_enabled,
            );
            // Field values are queryable, so a secret hidden in one is as
            // exposed as a secret in the message text.
            let structured: BTreeMap<String, String> = fields
                .fields
                .into_iter()
                .map(|(key, value)| {
                    let value = if options.redact_enabled && redact::is_secret_key(&key) {
                        "<redacted>".to_owned()
                    } else {
                        redact::text(&value, options.redact_enabled)
                    };
                    (key, value)
                })
                .collect();
            let absolute_start = base_offset + record.start as u64;
            let absolute_end = base_offset + record.end as u64;
            let event_id = stable_id(
                "evt",
                &format!(
                    "{}:{absolute_start}:{absolute_end}:{message}",
                    source_path.display()
                ),
            );

            Event {
                event_id,
                seq: 0,
                context: options.context.clone(),
                observed_at: options.observed_at,
                timestamp,
                severity: fields.severity,
                source: source_path.display().to_string(),
                thread_id: fields.thread_id,
                logger: fields.logger,
                message,
                fields: structured,
                evidence: EvidenceRef {
                    artifact: artifact.to_owned(),
                    source_path: source_path.to_owned(),
                    byte_start: absolute_start,
                    byte_end: absolute_end,
                    artifact_range: None,
                },
            }
        })
        .collect()
}

struct EventFields {
    timestamp: Option<DateTime<Utc>>,
    severity: Severity,
    thread_id: Option<String>,
    logger: Option<String>,
    message: String,
    fields: BTreeMap<String, String>,
}

fn profile_fields(profile: &LogProfile, raw_message: &str) -> Option<EventFields> {
    let first_line = raw_message.lines().next().unwrap_or(raw_message);
    let captures = profile.captures(first_line)?;
    let mut message = captures.name("message")?.as_str().to_owned();
    for continuation in raw_message.lines().skip(1) {
        message.push('\n');
        message.push_str(continuation);
    }
    Some(EventFields {
        timestamp: captures
            .name("timestamp")
            .and_then(|value| profile.timestamp(value.as_str())),
        severity: captures
            .name("level")
            .map(|value| parse_severity(value.as_str()))
            .unwrap_or(Severity::Unknown),
        thread_id: captures
            .name("thread")
            .map(|value| value.as_str().to_owned()),
        logger: captures
            .name("logger")
            .map(|value| value.as_str().to_owned()),
        fields: fields::extract(&message),
        message,
    })
}

fn default_fields(raw_message: &str) -> EventFields {
    EventFields {
        timestamp: extract_timestamp(raw_message),
        severity: extract_severity(raw_message),
        thread_id: THREAD
            .captures(raw_message)
            .and_then(|captures| captures.name("value"))
            .map(|value| value.as_str().to_owned()),
        logger: None,
        fields: fields::extract(raw_message),
        message: raw_message.to_owned(),
    }
}

/// Structured (JSON-lines) records: pull the well-known keys out and keep the
/// rest as queryable fields.
fn json_fields(raw_message: &str) -> Option<EventFields> {
    let value: serde_json::Value = serde_json::from_str(raw_message).ok()?;
    let object = value.as_object()?;
    let text = |key: &str| -> Option<String> {
        match object.get(key)? {
            serde_json::Value::String(value) => Some(value.clone()),
            serde_json::Value::Number(value) => Some(value.to_string()),
            serde_json::Value::Bool(value) => Some(value.to_string()),
            _ => None,
        }
    };
    let lookup = |keys: &[&str]| keys.iter().find_map(|key| text(key));

    let message = lookup(&["message", "msg", "event", "text", "log"])
        .unwrap_or_else(|| raw_message.to_owned());
    let timestamp = TIMESTAMP_KEYS
        .iter()
        .find_map(|key| object.get(*key).and_then(parse_json_timestamp));
    let severity = SEVERITY_KEYS
        .iter()
        .find_map(|key| object.get(*key).and_then(parse_json_severity))
        .unwrap_or(Severity::Unknown);
    let thread_id = lookup(THREAD_KEYS);
    let logger = lookup(LOGGER_KEYS);

    let mut fields = BTreeMap::new();
    for (key, value) in object {
        if STRUCTURED_KEYS.contains(&key.as_str()) {
            continue;
        }
        let rendered = match value {
            serde_json::Value::String(value) => value.clone(),
            serde_json::Value::Number(value) => value.to_string(),
            serde_json::Value::Bool(value) => value.to_string(),
            serde_json::Value::Null => continue,
            other => serde_json::to_string(other).ok()?,
        };
        if rendered.len() <= 256 {
            fields.insert(key.clone(), rendered);
        }
        if fields.len() >= 24 {
            break;
        }
    }

    Some(EventFields {
        timestamp,
        severity,
        thread_id,
        logger,
        message,
        fields,
    })
}

const TIMESTAMP_KEYS: &[&str] = &["timestamp", "time", "ts", "@timestamp", "datetime", "date"];
const SEVERITY_KEYS: &[&str] = &[
    "level",
    "severity",
    "lvl",
    "loglevel",
    "log_level",
    "priority",
];
const THREAD_KEYS: &[&str] = &["thread", "thread_id", "tid", "thread_name"];
const LOGGER_KEYS: &[&str] = &["logger", "name", "module", "target", "component"];
const STRUCTURED_KEYS: &[&str] = &[
    "message",
    "msg",
    "event",
    "text",
    "log",
    "timestamp",
    "time",
    "ts",
    "@timestamp",
    "datetime",
    "date",
    "level",
    "severity",
    "lvl",
    "loglevel",
    "log_level",
    "priority",
    "thread",
    "thread_id",
    "tid",
    "thread_name",
    "logger",
    "name",
    "module",
    "target",
    "component",
];

fn parse_json_severity(value: &serde_json::Value) -> Option<Severity> {
    match value {
        serde_json::Value::String(value) => {
            let severity = parse_severity(value);
            (severity != Severity::Unknown).then_some(severity)
        }
        // Bunyan and syslog style numeric levels.
        serde_json::Value::Number(number) => {
            let level = number.as_i64()?;
            let severity = match level {
                60..=i64::MAX => Severity::Critical,
                50..=59 => Severity::Error,
                40..=49 => Severity::Warn,
                30..=39 => Severity::Info,
                20..=29 => Severity::Debug,
                10..=19 => Severity::Trace,
                _ => return None,
            };
            Some(severity)
        }
        _ => None,
    }
}

fn parse_json_timestamp(value: &serde_json::Value) -> Option<DateTime<Utc>> {
    match value {
        serde_json::Value::String(text) => parse_text_timestamp(text),
        serde_json::Value::Number(number) => {
            if let Some(raw) = number.as_i64() {
                let (seconds, nanos) = if raw >= 1_000_000_000_000_000_000 {
                    (raw / 1_000_000_000, (raw % 1_000_000_000) as u32)
                } else if raw >= 1_000_000_000_000_000 {
                    (raw / 1_000_000, ((raw % 1_000_000) * 1_000) as u32)
                } else if raw >= 100_000_000_000 {
                    (raw / 1_000, ((raw % 1_000) * 1_000_000) as u32)
                } else {
                    (raw, 0)
                };
                return DateTime::from_timestamp(seconds, nanos);
            }
            let seconds = number.as_f64()?;
            let whole = seconds.floor();
            let nanos = ((seconds - whole) * 1_000_000_000.0).round() as u32;
            DateTime::from_timestamp(whole as i64, nanos)
        }
        _ => None,
    }
}

/// RFC 3339 first, then the common "no offset" layouts. A timestamp without a
/// zone is read as UTC so that ordering stays correct within a run.
fn parse_text_timestamp(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(value) = DateTime::parse_from_rfc3339(text) {
        return Some(value.with_timezone(&Utc));
    }
    for format in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y/%m/%d %H:%M:%S%.f",
    ] {
        if let Ok(value) = chrono::NaiveDateTime::parse_from_str(text, format) {
            return Some(value.and_utc());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn read_delta(
    path: &Path,
    artifact: String,
    start: u64,
    observed_at: DateTime<Utc>,
    redact_enabled: bool,
    profile: Option<&LogProfile>,
    format: LogFormat,
    max_bytes: Option<u64>,
    context: &CorrelationContext,
) -> Result<Delta> {
    let (bytes, truncated) = read_capped(path, start, max_bytes)?;
    let raw = String::from_utf8_lossy(&bytes);
    let content = redact::text(&raw, redact_enabled);
    let options = ParseOptions {
        observed_at,
        redact_enabled,
        profile,
        format,
        context,
    };
    let events = parse_event_bytes(path, &artifact, start, &bytes, &options);
    Ok(Delta {
        artifact,
        content,
        events,
        original_bytes: bytes.len() as u64,
        truncated,
    })
}

/// Read at most `max_bytes` starting at `start`.
///
/// A capped read stops at the last complete line so a truncated buffer never
/// produces a half record whose byte range looks valid.
fn read_capped(path: &Path, start: u64, max_bytes: Option<u64>) -> Result<(Vec<u8>, bool)> {
    let mut file =
        File::open(path).with_context(|| format!("failed to open log {}", path.display()))?;
    file.seek(SeekFrom::Start(start))?;
    let total = file
        .metadata()
        .map(|metadata| metadata.len())
        .unwrap_or(start);
    let remaining = total.saturating_sub(start);
    let truncated = max_bytes.is_some_and(|cap| remaining > cap);
    let mut bytes = Vec::new();
    match max_bytes {
        Some(cap) => {
            file.take(cap).read_to_end(&mut bytes)?;
        }
        None => {
            file.read_to_end(&mut bytes)?;
        }
    }
    if truncated {
        match bytes.iter().rposition(|byte| *byte == b'\n') {
            Some(end) => bytes.truncate(end + 1),
            // The cap ended inside the first record: keep nothing rather than
            // publish a fragment whose byte range looks valid.
            None => bytes.clear(),
        }
    }
    Ok((bytes, truncated))
}

fn segment_artifact(prefix: &str, index: usize, path: &Path, multiple: bool) -> String {
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("application.log")
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if multiple {
        format!("{prefix}-{index:03}-{name}")
    } else {
        format!("{prefix}-{name}")
    }
}

#[cfg(unix)]
fn file_identity(metadata: &Metadata) -> Option<FileIdentity> {
    use std::os::unix::fs::MetadataExt;

    Some(FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(not(unix))]
fn file_identity(_: &Metadata) -> Option<FileIdentity> {
    None
}

fn find_identity(path: &Path, expected: Option<FileIdentity>) -> Option<PathBuf> {
    let expected = expected?;
    let parent = path.parent()?;
    fs::read_dir(parent)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|candidate| {
            candidate != path
                && candidate
                    .metadata()
                    .ok()
                    .and_then(|metadata| file_identity(&metadata))
                    == Some(expected)
        })
}

fn is_continuation(line: &str) -> bool {
    let trimmed = line.trim_start();
    line.starts_with([' ', '\t'])
        || trimmed.starts_with("at ")
        || trimmed.starts_with('#')
        || trimmed.starts_with("Caused by:")
        || trimmed.starts_with("Stack trace:")
        || trimmed.starts_with("...")
}

fn extract_timestamp(message: &str) -> Option<DateTime<Utc>> {
    if let Some(captures) = APACHE_TIMESTAMP.captures(message) {
        if let Some(value) = captures.name("value") {
            if let Ok(parsed) =
                chrono::NaiveDateTime::parse_from_str(value.as_str(), "%a %b %d %H:%M:%S %Y")
            {
                return Some(parsed.and_utc());
            }
        }
    }
    if let Some(captures) = COMPACT_TIMESTAMP.captures(message) {
        let date = captures
            .name("date")
            .map(|value| value.as_str())
            .unwrap_or_default();
        let time = captures
            .name("time")
            .map(|value| value.as_str())
            .unwrap_or_default();
        if let Ok(parsed) =
            chrono::NaiveDateTime::parse_from_str(&format!("{date} {time}"), "%y%m%d %H%M%S")
        {
            return plausible(parsed.and_utc());
        }
    }
    let value = TIMESTAMP
        .captures(message)?
        .name("value")?
        .as_str()
        .to_owned();

    if let Ok(timestamp) = DateTime::parse_from_rfc3339(&value.replace(' ', "T")) {
        return Some(timestamp.with_timezone(&Utc));
    }
    // Logs that print local time without an offset are common; reading them as
    // UTC keeps ordering intact even though the absolute label is approximate.
    parse_text_timestamp(&value)
}

/// Text logs usually prefix the time, but structured text often writes it as a
/// field (`ts=...`, `time=...`, `created_at=...`). Without it every event falls
/// back to the wall clock and ordering becomes collection order.
fn timestamp_from_fields(fields: &BTreeMap<String, String>) -> Option<DateTime<Utc>> {
    let mut best: Option<DateTime<Utc>> = None;
    for (key, value) in fields {
        let lower = key.to_ascii_lowercase();
        let wanted = TIMESTAMP_KEYS.contains(&lower.as_str())
            || lower.ends_with("_at")
            || lower.ends_with("_time")
            || lower.ends_with("_ts");
        if !wanted {
            continue;
        }
        let Some(parsed) = parse_any_timestamp(value) else {
            continue;
        };
        match best {
            Some(current) if current <= parsed => {}
            _ => best = Some(parsed),
        }
    }
    best
}

/// The time value of a structured line, by any of the encodings logs use.
fn parse_any_timestamp(text: &str) -> Option<DateTime<Utc>> {
    let text = text.trim().trim_matches(['"', '\'']);
    if text.is_empty() {
        return None;
    }
    if let Some(parsed) = parse_text_timestamp(text) {
        return plausible(parsed);
    }
    // ISO basic format (`20260901123456`) is common in C strftime output.
    if text.len() == 14 && text.bytes().all(|byte| byte.is_ascii_digit()) {
        if let Ok(value) = chrono::NaiveDateTime::parse_from_str(text, "%Y%m%d%H%M%S") {
            return plausible(value.and_utc());
        }
    }
    // Fractional epochs (`1699999999.123`) appear in text logs too.
    if text.len() >= 9 && text.contains('.') {
        let raw: f64 = text.parse().ok()?;
        let seconds = raw.trunc() as i64;
        let nanos = ((raw - raw.trunc()) * 1_000_000_000.0) as u32;
        return plausible(DateTime::from_timestamp(seconds, nanos)?);
    }
    // Epoch seconds, milliseconds, microseconds, nanoseconds.
    if text.len() >= 9 && text.bytes().all(|byte| byte.is_ascii_digit()) {
        let raw: i64 = text.parse().ok()?;
        let (seconds, nanos) = if raw >= 1_000_000_000_000_000_000 {
            (raw / 1_000_000_000, (raw % 1_000_000_000) as u32)
        } else if raw >= 1_000_000_000_000_000 {
            (raw / 1_000_000, ((raw % 1_000_000) * 1_000) as u32)
        } else if raw >= 100_000_000_000 {
            (raw / 1_000, ((raw % 1_000) * 1_000_000) as u32)
        } else {
            (raw, 0)
        };
        return plausible(DateTime::from_timestamp(seconds, nanos)?);
    }
    None
}

/// Reject values that parse but cannot be log times: a 14-digit `20260901123456`
/// read as millisecond-epoch lands in the year 2612 and sorts after everything.
fn plausible(value: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let year = value.year();
    (1970..=2100).contains(&year).then_some(value)
}

/// Structured text logs repeat the prefix on every line; the `msg` field is the
/// part written for a human. The raw line stays reachable through `cite`.
fn display_message(raw: &str, fields: &BTreeMap<String, String>) -> String {
    for key in ["msg", "message", "event", "text", "log"] {
        if let Some(value) = fields.get(key)
            && !value.trim().is_empty()
        {
            return value.clone();
        }
    }
    raw.to_owned()
}

fn extract_severity(message: &str) -> Severity {
    let Some(value) = SEVERITY
        .captures(message)
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str())
    else {
        return Severity::Unknown;
    };
    parse_severity(value)
}

fn parse_severity(value: &str) -> Severity {
    match value.to_ascii_lowercase().as_str() {
        "trace" => Severity::Trace,
        "debug" => Severity::Debug,
        "info" => Severity::Info,
        "warn" | "warning" => Severity::Warn,
        "err" | "error" => Severity::Error,
        "critical" | "fatal" => Severity::Critical,
        _ => Severity::Unknown,
    }
}

pub fn stable_id(prefix: &str, value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut short = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(short, "{byte:02x}");
    }
    format!("{prefix}_{short}")
}

/// Full SHA-256 of a value as lowercase hex.
pub fn digest_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut full = String::with_capacity(64);
    for byte in digest.iter() {
        use std::fmt::Write;
        let _ = write!(full, "{byte:02x}");
    }
    full
}
