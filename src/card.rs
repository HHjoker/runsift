//! A deterministic diagnosis card for one bundle.
//!
//! A bundle answers "here is everything that happened". A person asking for help
//! needs a shorter answer: what broke, on what object, what happened first, how
//! wide it is, and what the evidence cannot tell us. `context` builds that
//! answer for a model under a token budget; the card builds it for a human and
//! for an agent that wants a starting point, and it never calls a model.
//!
//! Every claim in the card carries an evidence ID, so `runsift cite` can resolve
//! it back to the original bytes. Nothing here guesses: when the log cannot
//! support a conclusion, the card reports the gap instead.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::json;

use crate::redact;

use crate::ai::{EvidenceBundle, MissingInformation, base_missing_information};
use crate::cli::CardArgs;
use crate::fields;
use crate::model::{CaptureMode, Event, Severity, TestStatus};
use crate::pattern;
use crate::query::{EntityKey, entity_summary};

pub const CARD_PROTOCOL: &str = "runsift.diagnosis-card";
pub const CARD_PROTOCOL_VERSION: u32 = 1;

const MAX_TIMELINE: usize = 40;
const MAX_SIGNALS: usize = 5;
const MAX_PATTERNS: usize = 5;
const MAX_ENTITY_KEYS: usize = 3;
const MAX_ENTITY_VALUES: usize = 5;
/// A warning this close to the first failure is part of the same story.
const SIGNAL_WINDOW_SECONDS: i64 = 30;
/// A message is already too long to read in a table past this many characters.
const EXCERPT_CHARS: usize = 240;
const MAX_SUMMARY_VALUES: usize = 8;

#[derive(Debug, Serialize)]
pub struct DiagnosisCard {
    pub protocol: &'static str,
    pub protocol_version: u32,
    pub correlation_id: String,
    pub capture_mode: CaptureMode,
    /// Whether the log itself can support aggregation at all.
    pub verdict: Verdict,
    pub coverage: Coverage,
    pub symptom: Symptom,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_cause: Option<Cause>,
    pub signals: Vec<Signal>,
    pub timeline: Vec<TimelineEntry>,
    pub impact: Impact,
    pub gaps: Vec<Gap>,
}

#[derive(Debug, Serialize)]
pub struct Verdict {
    /// `strong`, `partial`, or `weak`.
    pub level: &'static str,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Coverage {
    pub events: usize,
    pub with_fields: usize,
    pub with_entity: usize,
    pub with_timestamp: usize,
    pub field_ratio: f64,
    pub entity_ratio: f64,
    pub timestamp_ratio: f64,
}

#[derive(Debug, Serialize)]
pub struct Symptom {
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub failed_tests: Vec<String>,
    pub error_events: usize,
    pub critical_events: usize,
    pub sanitizer_findings: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_error: Option<EventRef>,
}

#[derive(Debug, Serialize)]
pub struct EventRef {
    pub event_id: String,
    pub observed_at: DateTime<Utc>,
    pub severity: Severity,
    pub template: String,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Anchor {
    pub key: String,
    pub value: String,
    pub events: usize,
    pub errors: usize,
    /// False when the anchor was inferred from non-error events because no
    /// failing event identified an object.
    pub authoritative: bool,
}

#[derive(Debug, Serialize)]
pub struct Cause {
    pub event_id: String,
    pub observed_at: DateTime<Utc>,
    pub severity: Severity,
    pub template: String,
    pub message: String,
    /// Non-entity fields of the failing event: the `code`, `status`, and
    /// expected/actual values that make the message checkable.
    pub details: BTreeMap<String, String>,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct Signal {
    pub event_id: String,
    pub observed_at: DateTime<Utc>,
    pub severity: Severity,
    pub template: String,
    pub message: String,
    pub relation: String,
}

#[derive(Debug, Serialize)]
pub struct TimelineEntry {
    pub event_id: String,
    pub observed_at: DateTime<Utc>,
    pub severity: Severity,
    pub template: String,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct Impact {
    /// How many distinct values of the entity key appear among failing events.
    pub affected_entity_values: usize,
    pub by_severity: Vec<GroupCount>,
    pub top_patterns: Vec<PatternCount>,
    pub field_distributions: Vec<FieldDistribution>,
    pub entities: Vec<EntityKey>,
}

#[derive(Debug, Serialize)]
pub struct GroupCount {
    pub key: String,
    pub events: usize,
    pub errors: usize,
}

#[derive(Debug, Serialize)]
pub struct PatternCount {
    pub template: String,
    pub severity: Severity,
    pub count: usize,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub event_id: String,
}

#[derive(Debug, Serialize)]
pub struct FieldDistribution {
    pub key: String,
    pub values: Vec<ValueCount>,
}

#[derive(Debug, Serialize)]
pub struct ValueCount {
    pub value: String,
    pub events: usize,
    pub errors: usize,
}

#[derive(Debug, Serialize)]
pub struct Gap {
    pub id: String,
    pub description: String,
    pub impact: String,
}

pub fn run(args: CardArgs) -> Result<i32> {
    let bundle = EvidenceBundle::load(&args.bundle)?;
    let overrides = parse_pairs(&args.entity)?;
    let card = build(&bundle, &overrides);

    if args.json {
        crate::query::print_json(&serde_json::to_value(&card)?)?;
        return Ok(0);
    }
    let markdown = render(&card);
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
            println!("diagnosis card: {}", path.display());
        }
        None => {
            let mut stdout = io::stdout().lock();
            stdout.write_all(markdown.as_bytes())?;
        }
    }
    Ok(0)
}

pub fn build(bundle: &EvidenceBundle, overrides: &[(String, String)]) -> DiagnosisCard {
    let events = &bundle.events;
    let coverage = coverage(events);
    let verdict = verdict(&coverage);

    let errors: Vec<&Event> = events
        .iter()
        .filter(|event| event.severity.priority() >= Severity::Error.priority())
        .collect();
    let critical = events
        .iter()
        .filter(|event| event.severity == Severity::Critical)
        .count();
    let first_error = errors
        .iter()
        .min_by_key(|event| (event.timestamp.unwrap_or(event.observed_at), event.seq))
        .copied();

    let symptom = Symptom {
        outcome: symptom_outcome(bundle),
        exit_code: bundle
            .manifest
            .command
            .as_ref()
            .and_then(|command| command.exit_code),
        failed_tests: failed_tests(bundle),
        error_events: errors.len(),
        critical_events: critical,
        sanitizer_findings: bundle.diagnostics.len(),
        first_error: first_error.map(event_ref),
    };

    let anchor = select_anchor(events, &errors, overrides);
    // An explicitly selected object with nothing failing on it must not borrow
    // another object's failure.
    let first_cause = if anchor
        .as_ref()
        .is_some_and(|anchor| anchor.authoritative && anchor.errors == 0)
    {
        None
    } else {
        first_error.map(|event| Cause {
            details: detail_fields(&event.fields),
            event_id: event.event_id.clone(),
            observed_at: event.timestamp.unwrap_or(event.observed_at),
            severity: event.severity,
            template: template(event),
            message: excerpt(&event.message),
            reason: cause_reason(event, &errors),
        })
    };

    let signals = anchor
        .as_ref()
        .and_then(|anchor| {
            first_cause
                .as_ref()
                .map(|cause| signals_before(events, anchor, &cause.event_id))
        })
        .unwrap_or_default();

    let timeline = match &anchor {
        Some(anchor) => timeline_for(events, |event| {
            event.fields.get(&anchor.key).map(String::as_str) == Some(anchor.value.as_str())
        }),
        None => timeline_for(events, |event| {
            event.severity.priority() >= Severity::Error.priority()
        }),
    };

    let impact = impact(bundle, &errors, anchor.as_ref(), events);
    let gaps = gaps(bundle, &coverage, &errors, anchor.as_ref());

    let mut card = DiagnosisCard {
        protocol: CARD_PROTOCOL,
        protocol_version: CARD_PROTOCOL_VERSION,
        correlation_id: bundle.manifest.run_id.clone(),
        capture_mode: bundle.manifest.capture_mode,
        verdict,
        coverage: coverage.clone(),
        symptom,
        anchor,
        first_cause,
        signals,
        timeline,
        impact,
        gaps,
    };
    // A live bundle is redacted at capture time, but imported raw logs and
    // hand-written bundles may not be; the card is an output surface, so scrub
    // text that is still raw.
    scrub(&mut card, bundle.manifest.redacted);
    card
}

fn coverage(events: &[Event]) -> Coverage {
    let with_fields = events
        .iter()
        .filter(|event| !event.fields.is_empty())
        .count();
    let with_entity = events.iter().filter(|event| has_entity(event)).count();
    let with_timestamp = events
        .iter()
        .filter(|event| event.timestamp.is_some())
        .count();
    Coverage {
        events: events.len(),
        with_fields,
        with_entity,
        with_timestamp,
        field_ratio: ratio(with_fields, events.len()),
        entity_ratio: ratio(with_entity, events.len()),
        timestamp_ratio: ratio(with_timestamp, events.len()),
    }
}

fn verdict(coverage: &Coverage) -> Verdict {
    let mut reasons = Vec::new();
    if coverage.events == 0 {
        return Verdict {
            level: "weak",
            reasons: vec!["The bundle contains no events".to_owned()],
        };
    }
    if coverage.field_ratio < 0.5 {
        reasons.push(format!(
            "{}% of events carry no structured field, so they cannot be grouped or filtered",
            percent(1.0 - coverage.field_ratio)
        ));
    } else {
        reasons.push(format!(
            "{}% of events carry structured fields",
            percent(coverage.field_ratio)
        ));
    }
    if coverage.entity_ratio == 0.0 {
        reasons.push(
            "no event carries an entity key (*_id), so a failure cannot be tied to one object"
                .to_owned(),
        );
    } else if coverage.entity_ratio < 0.2 {
        reasons.push(format!(
            "only {}% of events name an entity, so tracing is partial",
            percent(coverage.entity_ratio)
        ));
    } else {
        reasons.push(format!(
            "{}% of events name an entity and can be traced",
            percent(coverage.entity_ratio)
        ));
    }
    if coverage.timestamp_ratio < 0.9 {
        reasons.push(format!(
            "{}% of events have no parsable timestamp, so ordering is approximate",
            percent(1.0 - coverage.timestamp_ratio)
        ));
    }

    let level = if coverage.field_ratio >= 0.5
        && coverage.entity_ratio >= 0.5
        && coverage.timestamp_ratio >= 0.9
    {
        "strong"
    } else if coverage.field_ratio >= 0.5 || coverage.entity_ratio >= 0.2 {
        "partial"
    } else {
        "weak"
    };
    Verdict { level, reasons }
}

fn symptom_outcome(bundle: &EvidenceBundle) -> String {
    match &bundle.manifest.command {
        Some(command) => {
            let invocation = redact::text(
                &std::iter::once(command.program.clone())
                    .chain(command.args.iter().cloned())
                    .collect::<Vec<_>>()
                    .join(" "),
                bundle.manifest.redacted,
            );
            match command.exit_code {
                Some(code) if command.success => format!("`{invocation}` succeeded (exit {code})"),
                Some(code) => format!("`{invocation}` failed with exit code {code}"),
                None => format!("`{invocation}` ended without an exit code (killed by a signal)"),
            }
        }
        None => "historical logs: the original command and exit status are unavailable".to_owned(),
    }
}

fn failed_tests(bundle: &EvidenceBundle) -> Vec<String> {
    let mut names: Vec<String> = bundle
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
    names.sort();
    names.dedup();
    names.truncate(10);
    names
}

fn select_anchor(
    events: &[Event],
    errors: &[&Event],
    overrides: &[(String, String)],
) -> Option<Anchor> {
    if !overrides.is_empty() {
        let (key, value) = overrides.first()?;
        let matching: Vec<&Event> = events
            .iter()
            .filter(|event| event.fields.get(key).map(String::as_str) == Some(value.as_str()))
            .collect();
        if matching.is_empty() {
            return None;
        }
        return Some(Anchor {
            key: key.clone(),
            value: value.clone(),
            events: matching.len(),
            errors: matching
                .iter()
                .filter(|event| event.severity.priority() >= Severity::Error.priority())
                .count(),
            authoritative: true,
        });
    }

    // Prefer an entity named by a failing event: that is the object the failure
    // happened to. Fall back to the busiest entity in the whole bundle.
    if let Some(anchor) = busiest_entity(errors.iter().copied(), events, true) {
        return Some(anchor);
    }
    busiest_entity(events.iter(), events, false)
}

/// The entity value that appears on the most events.
fn busiest_entity<'a>(
    pool: impl Iterator<Item = &'a Event>,
    all: &[Event],
    authoritative: bool,
) -> Option<Anchor> {
    let mut counts: BTreeMap<(&str, &str), (usize, usize)> = BTreeMap::new();
    for event in pool {
        for (key, value) in &event.fields {
            if !fields::is_entity_key(key) || !fields::is_entity_value(value) {
                continue;
            }
            let entry = counts
                .entry((key.as_str(), value.as_str()))
                .or_insert((0, 0));
            entry.0 += 1;
            if event.severity.priority() >= Severity::Error.priority() {
                entry.1 += 1;
            }
        }
    }
    let best = counts
        .into_iter()
        .max_by(|left, right| left.1.0.cmp(&right.1.0).then_with(|| left.0.cmp(&right.0)))?;
    let ((key, value), (_, errors)) = best;
    let events = all
        .iter()
        .filter(|event| event.fields.get(key).map(String::as_str) == Some(value))
        .count();
    Some(Anchor {
        key: key.to_owned(),
        value: value.to_owned(),
        events,
        errors,
        authoritative,
    })
}

fn signals_before(events: &[Event], anchor: &Anchor, cause_id: &str) -> Vec<Signal> {
    let Some(cause) = events.iter().find(|event| event.event_id == cause_id) else {
        return Vec::new();
    };
    let cause_time = cause.timestamp.unwrap_or(cause.observed_at);
    let window = Duration::seconds(SIGNAL_WINDOW_SECONDS);
    let mut signals: Vec<Signal> = events
        .iter()
        .filter(|event| event.event_id != cause_id)
        .filter(|event| event.severity.priority() >= Severity::Warn.priority())
        .filter(|event| {
            event.fields.get(&anchor.key).map(String::as_str) == Some(anchor.value.as_str())
        })
        .filter(|event| {
            let time = event.timestamp.unwrap_or(event.observed_at);
            time <= cause_time && cause_time - time <= window
        })
        .map(|event| Signal {
            event_id: event.event_id.clone(),
            observed_at: event.timestamp.unwrap_or(event.observed_at),
            severity: event.severity,
            template: template(event),
            message: excerpt(&event.message),
            relation: format!("warned within {SIGNAL_WINDOW_SECONDS}s before the first failure"),
        })
        .collect();
    signals.sort_by_key(|signal| signal.observed_at);
    signals.truncate(MAX_SIGNALS);
    signals
}

fn timeline_for(events: &[Event], keep: impl Fn(&Event) -> bool) -> Vec<TimelineEntry> {
    let mut entries: Vec<TimelineEntry> = events
        .iter()
        .filter(|event| keep(event))
        .map(|event| TimelineEntry {
            event_id: event.event_id.clone(),
            observed_at: event.timestamp.unwrap_or(event.observed_at),
            severity: event.severity,
            template: template(event),
            message: excerpt(&event.message),
        })
        .collect();
    entries.truncate(MAX_TIMELINE);
    entries
}

fn impact(
    bundle: &EvidenceBundle,
    errors: &[&Event],
    anchor: Option<&Anchor>,
    events: &[Event],
) -> Impact {
    let affected_entity_values = anchor
        .map(|anchor| {
            let mut values: Vec<&str> = errors
                .iter()
                .filter_map(|event| event.fields.get(&anchor.key).map(String::as_str))
                .collect();
            values.sort_unstable();
            values.dedup();
            values.len()
        })
        .unwrap_or(0);
    // Distributions answer "which code/status", so they are scoped to the
    // timeline that matters: the anchored object. Without an anchor, every
    // warning and failure is all we have.
    let scoped: Vec<&Event> = match anchor {
        Some(anchor) => events
            .iter()
            .filter(|event| {
                event.fields.get(&anchor.key).map(String::as_str) == Some(anchor.value.as_str())
            })
            .filter(|event| event.severity.priority() >= Severity::Warn.priority())
            .collect(),
        None => errors.to_vec(),
    };
    let mut by_severity: Vec<GroupCount> = all_severities()
        .into_iter()
        .map(|severity| GroupCount {
            key: severity.label().to_owned(),
            events: bundle
                .events
                .iter()
                .filter(|event| event.severity == severity)
                .count(),
            errors: bundle
                .events
                .iter()
                .filter(|event| event.severity == severity)
                .count(),
        })
        .filter(|group| group.events > 0)
        .collect();
    by_severity.sort_by(|left, right| right.events.cmp(&left.events));

    let mut top_patterns: Vec<PatternCount> = bundle
        .patterns
        .iter()
        .filter(|pattern| pattern.severity.priority() >= Severity::Warn.priority())
        .take(MAX_PATTERNS)
        .map(|pattern| PatternCount {
            template: pattern.template.clone(),
            severity: pattern.severity,
            count: pattern.count,
            first_seen_at: pattern.first_observed_at,
            last_seen_at: pattern.last_observed_at,
            event_id: pattern
                .representative_event_ids
                .first()
                .cloned()
                .unwrap_or_default(),
        })
        .collect();
    top_patterns.sort_by(|left, right| right.count.cmp(&left.count));

    let mut entities = entity_summary(&bundle.events, MAX_ENTITY_VALUES);
    // Entity keys are ordered by distinct value count, which for `order_id` is
    // just the number of orders. Error-bearing keys are the useful ones.
    entities.sort_by(|left, right| right.events.cmp(&left.events));
    entities.truncate(MAX_ENTITY_KEYS);

    Impact {
        affected_entity_values,
        by_severity,
        top_patterns,
        field_distributions: field_distributions(&scoped),
        entities,
    }
}

/// Distributions for the fields that describe *why* something failed.
fn field_distributions(errors: &[&Event]) -> Vec<FieldDistribution> {
    let mut distributions: Vec<FieldDistribution> = Vec::new();
    let mut keys: Vec<&str> = errors
        .iter()
        .flat_map(|event| event.fields.keys().map(String::as_str))
        .filter(|key| is_categorical(key))
        .collect();
    keys.sort_unstable();
    keys.dedup();

    for key in keys {
        let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for event in errors {
            let Some(value) = event.fields.get(key) else {
                continue;
            };
            let entry = counts.entry(value.as_str()).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += 1;
        }
        // A field with one value on every failing event is the failure itself,
        // not a distribution; a field with dozens of values is an identifier.
        if counts.len() < 2 || counts.len() > 20 {
            continue;
        }
        let mut values: Vec<ValueCount> = counts
            .into_iter()
            .map(|(value, (events, errors))| ValueCount {
                value: value.to_owned(),
                events,
                errors,
            })
            .collect();
        values.sort_by(|left, right| {
            right
                .events
                .cmp(&left.events)
                .then_with(|| left.value.cmp(&right.value))
        });
        distributions.push(FieldDistribution {
            key: key.to_owned(),
            values,
        });
    }
    distributions.truncate(5);
    distributions
}

fn is_categorical(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "code", "status", "state", "reason", "kind", "error", "err", "result", "stage",
    ]
    .iter()
    .any(|needle| lower == *needle || lower.ends_with(&format!("_{needle}")))
}

fn gaps(
    bundle: &EvidenceBundle,
    coverage: &Coverage,
    errors: &[&Event],
    anchor: Option<&Anchor>,
) -> Vec<Gap> {
    let mut gaps: Vec<Gap> = base_missing_information(bundle)
        .into_iter()
        .map(gap_from_missing)
        .collect();

    if coverage.events > 0 && coverage.field_ratio < 0.5 {
        gaps.push(Gap {
            id: "unstructured_lines".to_owned(),
            description: format!(
                "{}% of events carry no key=value or JSON field",
                percent(1.0 - coverage.field_ratio)
            ),
            impact: "Grouping and filtering fall back to message text, so impact cannot be measured without reading every line".to_owned(),
        });
    }
    if coverage.entity_ratio == 0.0 && coverage.events > 0 {
        gaps.push(Gap {
            id: "no_entity_key".to_owned(),
            description: "No event carries an entity key such as order_id or request_id".to_owned(),
            impact: "A failure cannot be tied to one object, so a timeline cannot be rebuilt and logs must be grepped by hand".to_owned(),
        });
    } else if coverage.entity_ratio < 0.2 && coverage.events > 0 {
        gaps.push(Gap {
            id: "partial_entity_coverage".to_owned(),
            description: format!(
                "Only {}% of events name an entity",
                percent(coverage.entity_ratio)
            ),
            impact: "Parts of the flow are invisible, so a suspected cause may be unrepresented in the timeline".to_owned(),
        });
    }
    if coverage.timestamp_ratio < 0.9 && coverage.events > 0 {
        gaps.push(Gap {
            id: "missing_timestamps".to_owned(),
            description: format!(
                "{}% of events have no parsable timestamp",
                percent(1.0 - coverage.timestamp_ratio)
            ),
            impact:
                "Ordering relies on collection order, so causality between events is not provable"
                    .to_owned(),
        });
    }
    if let Some(anchor) = anchor
        && anchor.errors == 0
        && !errors.is_empty()
    {
        gaps.push(Gap {
            id: "object_has_no_failures".to_owned(),
            description: format!(
                "The selected object `{}={}` has no failing event",
                anchor.key, anchor.value
            ),
            impact: "The bundle's failure belongs to a different object; do not attribute it to this one"
                .to_owned(),
        });
    }
    if !errors.is_empty() && coverage.entity_ratio == 0.0 {
        gaps.push(Gap {
            id: "unattributed_failures".to_owned(),
            description: format!("{} failing events identify no entity", errors.len()),
            impact: "The card can say a failure happened but not what it happened to".to_owned(),
        });
    }
    gaps
}

fn gap_from_missing(missing: MissingInformation) -> Gap {
    Gap {
        id: missing.missing_id,
        description: missing.description,
        impact: missing.impact,
    }
}

fn has_entity(event: &Event) -> bool {
    event
        .fields
        .iter()
        .any(|(key, value)| fields::is_entity_key(key) && fields::is_entity_value(value))
}

/// The fields worth printing beside a message: everything that is not the
/// object identifier itself and not a template placeholder.
fn detail_fields(fields: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    fields
        .iter()
        .filter(|(key, _)| !fields::is_entity_key(key) && !is_redundant_detail(key))
        .filter(|(_, value)| !value.starts_with('<'))
        .take(6)
        .map(|(key, value)| (key.clone(), excerpt(value)))
        .collect()
}

/// Fields that already describe the event itself rather than its cause.
fn is_redundant_detail(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "level"
            | "severity"
            | "lvl"
            | "priority"
            | "msg"
            | "message"
            | "event"
            | "text"
            | "log"
            | "ts"
            | "timestamp"
            | "time"
            | "@timestamp"
            | "datetime"
            | "date"
            | "thread"
            | "tid"
    )
}

fn cause_reason(event: &Event, errors: &[&Event]) -> String {
    let time = event.timestamp.unwrap_or(event.observed_at);
    let before = errors
        .iter()
        .filter(|other| {
            other.timestamp.unwrap_or(other.observed_at) < time
                || (other.timestamp.unwrap_or(other.observed_at) == time && other.seq < event.seq)
        })
        .count();
    if before == 0 {
        "first failing event in the bundle; later errors are candidates for cascade".to_owned()
    } else {
        format!("{before} failing events precede it, so it is not the earliest failure")
    }
}

fn event_ref(event: &Event) -> EventRef {
    EventRef {
        event_id: event.event_id.clone(),
        observed_at: event.timestamp.unwrap_or(event.observed_at),
        severity: event.severity,
        template: template(event),
        message: excerpt(&event.message),
    }
}

fn template(event: &Event) -> String {
    pattern::normalize_with_fields(&event.message, &event.fields)
}

fn all_severities() -> Vec<Severity> {
    vec![
        Severity::Critical,
        Severity::Error,
        Severity::Warn,
        Severity::Info,
        Severity::Debug,
        Severity::Trace,
        Severity::Unknown,
    ]
}

fn ratio(part: usize, total: usize) -> f64 {
    if total == 0 {
        return 0.0;
    }
    ((part as f64 / total as f64) * 1000.0).round() / 1000.0
}

fn percent(value: f64) -> String {
    format!("{:.0}", value * 100.0)
}

fn scrub(card: &mut DiagnosisCard, enabled: bool) {
    if !enabled {
        return;
    }
    if let Some(event) = card.symptom.first_error.as_mut() {
        scrub_event(event);
    }
    if let Some(anchor) = card.anchor.as_mut() {
        anchor.value = redact::text(&anchor.value, true);
    }
    if let Some(cause) = card.first_cause.as_mut() {
        cause.message = redact::text(&cause.message, true);
        cause.template = redact::text(&cause.template, true);
        for value in cause.details.values_mut() {
            *value = redact::text(value, true);
        }
    }
    for signal in card.signals.iter_mut() {
        signal.message = redact::text(&signal.message, true);
        signal.template = redact::text(&signal.template, true);
    }
    for entry in card.timeline.iter_mut() {
        entry.message = redact::text(&entry.message, true);
        entry.template = redact::text(&entry.template, true);
    }
    for pattern in card.impact.top_patterns.iter_mut() {
        pattern.template = redact::text(&pattern.template, true);
    }
    for distribution in card.impact.field_distributions.iter_mut() {
        for value in distribution.values.iter_mut() {
            value.value = redact::text(&value.value, true);
        }
    }
    for name in card.symptom.failed_tests.iter_mut() {
        *name = redact::text(name, true);
    }
}

fn scrub_event(event: &mut EventRef) {
    event.message = redact::text(&event.message, true);
    event.template = redact::text(&event.template, true);
}

fn excerpt(message: &str) -> String {
    let first = message.lines().next().unwrap_or(message);
    if first.chars().count() <= EXCERPT_CHARS {
        return first.to_owned();
    }
    let mut text: String = first.chars().take(EXCERPT_CHARS).collect();
    text.push('…');
    text
}

fn parse_pairs(raw: &[String]) -> Result<Vec<(String, String)>> {
    raw.iter()
        .map(|item| {
            let (key, value) = item
                .split_once('=')
                .with_context(|| format!("`{item}` is not KEY=VALUE"))?;
            if key.trim().is_empty() {
                bail!("`{item}` has an empty field key");
            }
            Ok((key.trim().to_owned(), value.trim().to_owned()))
        })
        .collect()
}

pub fn render(card: &DiagnosisCard) -> String {
    let mut out = String::new();
    out.push_str("# RunSift diagnosis card\n\n");
    out.push_str(&format!(
        "- bundle: `{}` ({})\n",
        card.correlation_id,
        card.capture_mode_label()
    ));
    out.push_str(&format!("- verdict: **{}**\n", card.verdict.level));
    for reason in &card.verdict.reasons {
        out.push_str(&format!("  - {reason}\n"));
    }

    out.push_str("\n## Symptom\n\n");
    out.push_str(&format!("- {}\n", card.symptom.outcome));
    out.push_str(&format!(
        "- {} failing events ({} critical), {} sanitizer findings\n",
        card.symptom.error_events, card.symptom.critical_events, card.symptom.sanitizer_findings
    ));
    if !card.symptom.failed_tests.is_empty() {
        out.push_str(&format!(
            "- failed tests: {}\n",
            card.symptom.failed_tests.join(", ")
        ));
    }

    if let Some(anchor) = &card.anchor {
        out.push_str("\n## Anchor\n\n");
        out.push_str(&format!(
            "- `{}={}` — {} events, {} failing{}\n",
            anchor.key,
            anchor.value,
            anchor.events,
            anchor.errors,
            if anchor.authoritative {
                ""
            } else {
                " (inferred from non-failing events)"
            }
        ));
    }

    if let Some(cause) = &card.first_cause {
        out.push_str("\n## First cause candidate\n\n");
        let details = cause
            .details
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ");
        out.push_str(&format!(
            "- `{}` {} {} — {}{}\n",
            cause.event_id,
            cause.observed_at.format("%Y-%m-%dT%H:%M:%S%.3fZ"),
            cause.severity.label(),
            cause.message,
            if details.is_empty() {
                String::new()
            } else {
                format!(" ({details})")
            }
        ));
        out.push_str(&format!("- {}\n", cause.reason));
    }

    if !card.signals.is_empty() {
        out.push_str("\n## Events before the failure\n\n");
        for signal in &card.signals {
            out.push_str(&format!(
                "- `{}` {} {} — {}\n",
                signal.event_id,
                signal.observed_at.format("%H:%M:%S%.3f"),
                signal.severity.label(),
                signal.message
            ));
        }
    }

    if !card.timeline.is_empty() {
        out.push_str("\n## Timeline\n\n");
        for entry in &card.timeline {
            out.push_str(&format!(
                "- {} {} `{}` {}\n",
                entry.observed_at.format("%H:%M:%S%.3f"),
                entry.severity.label(),
                entry.event_id,
                entry.message
            ));
        }
    }

    out.push_str("\n## Impact\n\n");
    if card.impact.affected_entity_values > 0 {
        out.push_str(&format!(
            "- failing events touch {} distinct object(s)\n",
            card.impact.affected_entity_values
        ));
    }
    for group in &card.impact.by_severity {
        out.push_str(&format!("- {}: {}\n", group.key, group.events));
    }
    if !card.impact.top_patterns.is_empty() {
        out.push_str("\nTop failing patterns:\n\n");
        for pattern in &card.impact.top_patterns {
            out.push_str(&format!(
                "- {}× {} `{}` (first `{}`)\n",
                pattern.count,
                pattern.severity.label(),
                pattern.template,
                pattern.event_id
            ));
        }
    }
    for distribution in &card.impact.field_distributions {
        out.push_str(&format!(
            "\n`{}` on the incident timeline:\n\n",
            distribution.key
        ));
        for value in &distribution.values {
            out.push_str(&format!("- {}: {}\n", value.value, value.events));
        }
    }
    if !card.impact.entities.is_empty() {
        out.push('\n');
        for key in &card.impact.entities {
            let busiest = key
                .values
                .iter()
                .map(|value| format!("{} ({} events)", value.value, value.events))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "- `{}`: {} distinct values — {}\n",
                key.key, key.distinct_values, busiest
            ));
        }
    }

    out.push_str("\n## Gaps\n\n");
    if card.gaps.is_empty() {
        out.push_str("- none reported\n");
    }
    for gap in &card.gaps {
        out.push_str(&format!(
            "- `{}`: {} — {}\n",
            gap.id, gap.description, gap.impact
        ));
    }

    out.push_str("\nEvery ID above resolves with `runsift cite <bundle> <ID>`.\n");
    out
}

impl DiagnosisCard {
    fn capture_mode_label(&self) -> &'static str {
        match self.capture_mode {
            CaptureMode::Live => "live run",
            CaptureMode::Import => "historical import",
        }
    }

    /// Compact form used by MCP and by prompt assembly.
    /// The compact form that is small enough to travel inside a diagnostic
    /// context, and specific enough to replace a wall of raw events.
    pub fn summary(&self) -> serde_json::Value {
        let distributions = self
            .impact
            .field_distributions
            .iter()
            .map(|distribution| {
                let values = distribution
                    .values
                    .iter()
                    .take(MAX_SUMMARY_VALUES)
                    .map(|value| json!({ "value": value.value, "events": value.events, "errors": value.errors }))
                    .collect::<Vec<_>>();
                json!({ "field": distribution.key, "values": values })
            })
            .collect::<Vec<_>>();
        json!({
            "verdict": self.verdict.level,
            "reasons": self.verdict.reasons,
            "coverage": {
                "events": self.coverage.events,
                "with_fields": self.coverage.with_fields,
                "with_entity": self.coverage.with_entity,
                "field_ratio": self.coverage.field_ratio,
                "entity_ratio": self.coverage.entity_ratio,
                "timestamp_ratio": self.coverage.timestamp_ratio,
            },
            "outcome": self.symptom.outcome,
            "exit_code": self.symptom.exit_code,
            "failed_tests": self.symptom.failed_tests,
            "error_events": self.symptom.error_events,
            "first_cause": self.first_cause.as_ref().map(|cause| json!({
                "event_id": cause.event_id,
                "observed_at": cause.observed_at,
                "severity": cause.severity,
                "message": cause.message,
                "details": cause.details,
                "reason": cause.reason,
            })),
            "anchor": self.anchor.as_ref().map(|anchor| json!({
                "key": anchor.key,
                "value": anchor.value,
                "events": anchor.events,
                "errors": anchor.errors,
                "authoritative": anchor.authoritative,
            })),
            "before_the_failure": self.signals.iter().map(|signal| json!({
                "event_id": signal.event_id,
                "observed_at": signal.observed_at,
                "severity": signal.severity,
                "message": signal.message,
            })).collect::<Vec<_>>(),
            "affected_entity_values": self.impact.affected_entity_values,
            "top_patterns": self.impact.top_patterns.iter().map(|pattern| json!({
                "template": pattern.template,
                "count": pattern.count,
            })).collect::<Vec<_>>(),
            "field_distributions": distributions,
            "gaps": self.gaps.iter().map(|gap| json!({
                "id": gap.id,
                "description": gap.description,
            })).collect::<Vec<_>>(),
        })
    }
}
