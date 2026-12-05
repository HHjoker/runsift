//! Ask a bundle a question instead of handing a model a slice.
//!
//! A failure investigation is a sequence of narrow questions: which error codes
//! appeared, how many distinct orders were affected, what did order 4821 do from
//! start to finish. Answering them by re-reading `events.jsonl` by eye is what
//! makes large logs useless. This module turns those questions into filters and
//! groupings over [`Event::fields`] and [`Event::message`], so an agent can pull
//! the 12 events that matter instead of receiving 8k tokens of fragments.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Value, json};

use crate::ai::EvidenceBundle;
use crate::cli::QueryArgs;
use crate::fields;
use crate::model::{Event, Severity};
use crate::pattern;

/// Exact-match filter over one bundle. Every condition must hold.
#[derive(Debug, Default, Clone)]
pub struct Filter {
    /// `key=value` on `Event.fields`. An empty value means "the key exists".
    pub fields: Vec<(String, String)>,
    /// `key=value` on entity keys, used to follow one order or request.
    pub entities: Vec<(String, String)>,
    pub min_severity: Option<Severity>,
    pub grep: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

impl Filter {
    pub fn matches(&self, event: &Event) -> bool {
        if let Some(minimum) = self.min_severity {
            if event.severity.priority() < minimum.priority() {
                return false;
            }
        }
        if let Some(grep) = &self.grep {
            if !event.message.contains(grep.as_str()) {
                return false;
            }
        }
        let time = event.timestamp.unwrap_or(event.observed_at);
        if self.since.is_some_and(|since| time < since) {
            return false;
        }
        if self.until.is_some_and(|until| time > until) {
            return false;
        }
        for (key, value) in &self.fields {
            match event.fields.get(key) {
                Some(actual) if value.is_empty() || actual == value => {}
                _ => return false,
            }
        }
        for (key, value) in &self.entities {
            if event.fields.get(key).map(String::as_str) != Some(value.as_str()) {
                return false;
            }
        }
        true
    }

    /// Human-readable description, printed above query output so a pasted
    /// result carries its own scope.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for (key, value) in &self.fields {
            parts.push(if value.is_empty() {
                format!("field {key} exists")
            } else {
                format!("field {key}={value}")
            });
        }
        for (key, value) in &self.entities {
            parts.push(format!("{key}={value}"));
        }
        if let Some(minimum) = self.min_severity {
            parts.push(format!("severity>={}", minimum.label()));
        }
        if let Some(grep) = &self.grep {
            parts.push(format!("message contains {grep:?}"));
        }
        if let Some(since) = self.since {
            parts.push(format!("since {since}"));
        }
        if let Some(until) = self.until {
            parts.push(format!("until {until}"));
        }
        if parts.is_empty() {
            "no filter".to_owned()
        } else {
            parts.join(" and ")
        }
    }
}

/// How to bucket matched events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupBy {
    Severity,
    Logger,
    Thread,
    Source,
    /// Normalized message template, so volatile values share a bucket.
    Pattern,
    /// Timestamp truncated to the minute.
    Minute,
    Field(String),
}

impl GroupBy {
    pub fn parse(spec: &str) -> Result<Self> {
        Ok(match spec {
            "severity" => Self::Severity,
            "logger" => Self::Logger,
            "thread" => Self::Thread,
            "source" => Self::Source,
            "pattern" => Self::Pattern,
            "minute" => Self::Minute,
            other => match other.strip_prefix("field:") {
                Some(key) if !key.trim().is_empty() => Self::Field(key.trim().to_owned()),
                _ => bail!(
                    "unknown --group-by `{spec}`; expected severity, logger, thread, source, pattern, minute, or field:<key>"
                ),
            },
        })
    }

    fn label(&self) -> String {
        match self {
            Self::Field(key) => format!("field:{key}"),
            Self::Severity => "severity".to_owned(),
            Self::Logger => "logger".to_owned(),
            Self::Thread => "thread".to_owned(),
            Self::Source => "source".to_owned(),
            Self::Pattern => "pattern".to_owned(),
            Self::Minute => "minute".to_owned(),
        }
    }

    fn key(&self, event: &Event) -> String {
        match self {
            Self::Severity => event.severity.label().to_owned(),
            Self::Logger => event.logger.clone().unwrap_or_else(|| "<none>".to_owned()),
            Self::Thread => event
                .thread_id
                .clone()
                .unwrap_or_else(|| "<none>".to_owned()),
            Self::Source => event.source.clone(),
            Self::Pattern => pattern::normalize_with_fields(&event.message, &event.fields),
            Self::Minute => event
                .timestamp
                .unwrap_or(event.observed_at)
                .format("%Y-%m-%dT%H:%M")
                .to_string(),
            Self::Field(key) => event
                .fields
                .get(key)
                .cloned()
                .unwrap_or_else(|| "<none>".to_owned()),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Group {
    pub key: String,
    pub count: usize,
    pub error_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_seen_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<DateTime<Utc>>,
    pub representative_event_ids: Vec<String>,
}

/// Bucket events and sort the buckets by volume.
pub fn group(events: &[&Event], by: &GroupBy) -> Vec<Group> {
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for event in events {
        let key = by.key(event);
        let time = event.timestamp.unwrap_or(event.observed_at);
        let entry = groups.entry(key.clone()).or_insert_with(|| Group {
            key,
            count: 0,
            error_count: 0,
            first_seen_at: None,
            last_seen_at: None,
            representative_event_ids: Vec::new(),
        });
        entry.count += 1;
        if event.severity.priority() >= Severity::Error.priority() {
            entry.error_count += 1;
        }
        entry.first_seen_at = Some(entry.first_seen_at.map_or(time, |seen| seen.min(time)));
        entry.last_seen_at = Some(entry.last_seen_at.map_or(time, |seen| seen.max(time)));
        if entry.representative_event_ids.len() < 3 {
            entry.representative_event_ids.push(event.event_id.clone());
        }
    }
    let mut result: Vec<Group> = groups.into_values().collect();
    result.sort_by(|left, right| {
        right
            .count
            .cmp(&left.count)
            .then_with(|| left.key.cmp(&right.key))
    });
    result
}

#[derive(Debug, Serialize)]
pub struct EntityValue {
    pub value: String,
    pub events: usize,
    pub errors: usize,
    pub first_event_id: String,
}

#[derive(Debug, Serialize)]
pub struct EntityKey {
    pub key: String,
    pub events: usize,
    pub distinct_values: usize,
    /// Values cut by the per-key cap; truncation is reported, not silent.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub values_omitted: usize,
    pub values: Vec<EntityValue>,
}

/// Summarize every entity key in the bundle.
///
/// `distinct_values` is the honest number; `values` only carries the busiest
/// ones so the answer stays readable when a key has 200k values.
pub fn entity_summary(events: &[Event], values_per_key: usize) -> Vec<EntityKey> {
    let refs: Vec<&Event> = events.iter().collect();
    entity_summary_refs(&refs, values_per_key)
}

/// Entity keys for an already-filtered view of the events.
pub fn entity_summary_refs(events: &[&Event], values_per_key: usize) -> Vec<EntityKey> {
    struct Bucket {
        events: usize,
        errors: usize,
        values: BTreeMap<String, (usize, usize, String)>,
    }
    let mut keys: BTreeMap<String, Bucket> = BTreeMap::new();
    for event in events {
        for (key, value) in &event.fields {
            if !fields::is_entity_key(key) || !fields::is_entity_value(value) {
                continue;
            }
            let entry = keys.entry(key.clone()).or_insert_with(|| Bucket {
                events: 0,
                errors: 0,
                values: BTreeMap::new(),
            });
            entry.events += 1;
            let error = event.severity.priority() >= Severity::Error.priority();
            if error {
                entry.errors += 1;
            }
            let counter = entry
                .values
                .entry(value.clone())
                .or_insert_with(|| (0, 0, event.event_id.clone()));
            counter.0 += 1;
            if error {
                counter.1 += 1;
            }
        }
    }

    let mut result: Vec<EntityKey> = keys
        .into_iter()
        .map(|(key, bucket)| {
            let distinct_values = bucket.values.len();
            let mut values: Vec<EntityValue> = bucket
                .values
                .into_iter()
                .map(|(value, (events, errors, first_event_id))| EntityValue {
                    value,
                    events,
                    errors,
                    first_event_id,
                })
                .collect();
            values.sort_by(|left, right| {
                right
                    .errors
                    .cmp(&left.errors)
                    .then_with(|| right.events.cmp(&left.events))
                    .then_with(|| left.value.cmp(&right.value))
            });
            values.truncate(values_per_key);
            EntityKey {
                key,
                events: bucket.events,
                distinct_values,
                values_omitted: distinct_values.saturating_sub(values.len()),
                values,
            }
        })
        .collect();
    result.sort_by(|left, right| {
        right
            .distinct_values
            .cmp(&left.distinct_values)
            .then_with(|| left.key.cmp(&right.key))
    });
    result
}

/// A question, expressed without any CLI or transport types so that the CLI and
/// the MCP server ask it the same way.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryRequest {
    /// `key=value` on `Event.fields`; `key=` means "the key exists".
    #[serde(default)]
    pub fields: Vec<String>,
    /// `key=value` on entity keys, used to follow one object.
    #[serde(default)]
    pub entities: Vec<String>,
    /// Minimum severity label: trace, debug, info, warn, error, critical.
    #[serde(default)]
    pub min_severity: Option<String>,
    /// Literal substring of the message.
    #[serde(default)]
    pub grep: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    /// One or more of severity, logger, thread, source, pattern, minute, field:<key>.
    #[serde(default)]
    pub group_by: Vec<String>,
    /// Return the entity-key summary instead of events.
    #[serde(default, rename = "entity_keys")]
    pub entity_keys_only: bool,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

/// Upper bound for a single answer; a page longer than this is not readable.
pub const MAX_QUERY_LIMIT: usize = 100;
/// Distinct entity values listed per key before the rest are counted only.
pub const MAX_ENTITY_VALUES: usize = 20;

fn default_limit() -> usize {
    50
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

impl QueryRequest {
    fn filter(&self) -> Result<Filter> {
        Ok(Filter {
            fields: parse_pairs(&self.fields)?,
            entities: parse_pairs(&self.entities)?,
            min_severity: match &self.min_severity {
                Some(label) => Some(parse_severity_label(label)?),
                None => None,
            },
            grep: self.grep.clone(),
            since: parse_time(self.since.as_deref(), "--since")?,
            until: parse_time(self.until.as_deref(), "--until")?,
        })
    }
}

/// The answer to one [`QueryRequest`].
pub struct Answer {
    pub bundle: PathBuf,
    pub total: usize,
    pub correlation_id: String,
    pub schema_version: u32,
    pub filter: Filter,
    pub matched: usize,
    pub shown: Vec<Event>,
    pub groups: Vec<(String, Vec<Group>)>,
    pub entity_keys: Vec<EntityKey>,
}

impl Answer {
    pub fn to_json(&self) -> Value {
        json!({
            "protocol": "runsift.event-query",
            "protocol_version": 1,
            "bundle": self.bundle.display().to_string(),
            "correlation_id": self.correlation_id,
            "total": self.total,
            "filter": self.filter.describe(),
            "matched": self.matched,
            // `returned` counts rows; an entity summary returns keys, not events.
            "returned": if self.entity_keys.is_empty() { self.shown.len() } else { self.entity_keys.len() },
            "truncated": self.matched > self.shown.len() || self.entity_keys.iter().any(|key| key.values_omitted > 0),
            "groups": self
                .groups
                .iter()
                .map(|(label, groups)| json!({
                    "group_by": label,
                    "groups": groups,
                    "group_count": groups.len(),
                }))
                .collect::<Vec<_>>(),
            "events": self.shown,
            "entity_keys": self.entity_keys,
        })
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "bundle {} ({} events, schema {})\n{}\n",
            self.bundle.display(),
            self.total,
            self.schema_version,
            self.filter.describe()
        ));
        out.push_str(&format!(
            "matched {} events, showing {}\n",
            self.matched,
            if self.entity_keys.is_empty() {
                self.shown.len().to_string()
            } else {
                format!("{} entity key(s)", self.entity_keys.len())
            }
        ));
        if self.entity_keys.is_empty() && self.matched == 0 {
            out.push_str(
                "no event matched; widen the filter instead of assuming the log is clean\n",
            );
        }
        if !self.entity_keys.is_empty() && self.entity_keys.iter().all(|key| key.values.is_empty())
        {
            out.push_str(
                "no entity key found: no matched event carries a *_id field, so nothing here can be traced\n",
            );
        }
        for key in &self.entity_keys {
            out.push_str(&format!(
                "{}: {} events, {} distinct values\n",
                key.key, key.events, key.distinct_values
            ));
            for value in &key.values {
                out.push_str(&format!(
                    "  {:<24} {:>6} events {:>6} errors  first {}\n",
                    value.value, value.events, value.errors, value.first_event_id
                ));
            }
            if key.values_omitted > 0 {
                out.push_str(&format!(
                    "  ... {} more value(s) not shown (--limit or key cap)\n",
                    key.values_omitted
                ));
            }
        }
        for (label, groups) in &self.groups {
            out.push_str(&format!("group by {label}\n"));
            for group in groups {
                out.push_str(&format!(
                    "  {:<44} {:>7} events {:>7} errors  {} .. {}\n",
                    group.key,
                    group.count,
                    group.error_count,
                    group
                        .first_seen_at
                        .map(|time| time.to_rfc3339())
                        .unwrap_or_default(),
                    group
                        .last_seen_at
                        .map(|time| time.to_rfc3339())
                        .unwrap_or_default(),
                ));
            }
        }
        if !self.groups.is_empty() {
            out.push('\n');
        }
        for event in &self.shown {
            out.push_str(&format!(
                "{} {} {} {}\n",
                event
                    .timestamp
                    .unwrap_or(event.observed_at)
                    .format("%Y-%m-%dT%H:%M:%S%.3fZ"),
                event.severity.label(),
                event.event_id,
                excerpt(&event.message, 160)
            ));
        }
        out
    }
}

/// Run one request against the bundle on disk.
pub fn execute(bundle_path: &Path, request: &QueryRequest) -> Result<Answer> {
    if request.limit == 0 || request.limit > MAX_QUERY_LIMIT {
        bail!("limit must be between 1 and {MAX_QUERY_LIMIT}");
    }
    let bundle = EvidenceBundle::load(bundle_path)?;
    let total = bundle.events.len();
    let filter = request.filter()?;
    let matched: Vec<&Event> = bundle
        .events
        .iter()
        .filter(|event| filter.matches(event))
        .collect();

    // The entity summary is a different shape, not a different query: filters
    // still apply, so `--entities --min-severity error` answers a real question.
    let entity_keys = if request.entity_keys_only {
        entity_summary_refs(&matched, MAX_ENTITY_VALUES)
    } else {
        Vec::new()
    };
    let groups = if request.entity_keys_only {
        Vec::new()
    } else {
        request
            .group_by
            .iter()
            .map(|spec| GroupBy::parse(spec))
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .map(|by| {
                let mut buckets = group(&matched, &by);
                buckets.truncate(request.limit);
                (by.label(), buckets)
            })
            .collect::<Vec<_>>()
    };
    let shown: Vec<Event> = if request.entity_keys_only {
        Vec::new()
    } else {
        matched
            .iter()
            .take(request.limit)
            .map(|event| (*event).clone())
            .collect()
    };

    Ok(Answer {
        bundle: bundle_path.to_path_buf(),
        total,
        correlation_id: bundle.manifest.run_id,
        schema_version: bundle.manifest.schema_version,
        filter,
        matched: matched.len(),
        shown,
        groups,
        entity_keys,
    })
}

pub fn run(args: QueryArgs) -> Result<i32> {
    let request = QueryRequest {
        fields: args.fields,
        entities: args.entity,
        min_severity: args.min_severity.map(|level| level.label().to_owned()),
        grep: args.grep,
        since: args.since,
        until: args.until,
        group_by: args.group_by,
        entity_keys_only: args.entities,
        limit: args.limit,
    };
    let answer = execute(&args.bundle, &request)?;
    if args.json {
        print_json(&answer.to_json())?;
    } else {
        let mut stdout = io::stdout().lock();
        stdout.write_all(answer.render().as_bytes())?;
    }
    Ok(0)
}

fn parse_severity_label(label: &str) -> Result<Severity> {
    Ok(match label.to_ascii_lowercase().as_str() {
        "trace" => Severity::Trace,
        "debug" => Severity::Debug,
        "info" => Severity::Info,
        "warn" | "warning" => Severity::Warn,
        "error" => Severity::Error,
        "critical" => Severity::Critical,
        other => bail!(
            "unknown severity `{other}`; expected trace, debug, info, warn, error, or critical"
        ),
    })
}

fn parse_pairs(raw: &[String]) -> Result<Vec<(String, String)>> {
    raw.iter()
        .map(|item| {
            let (key, value) = item
                .split_once('=')
                .with_context(|| format!("`{item}` is not KEY=VALUE"))?;
            let key = key.trim();
            if key.is_empty() {
                bail!("`{item}` has an empty field key");
            }
            Ok((key.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn parse_time(raw: Option<&str>, flag: &str) -> Result<Option<DateTime<Utc>>> {
    raw.map(|value| {
        DateTime::parse_from_rfc3339(value)
            .map(|parsed| parsed.with_timezone(&Utc))
            .with_context(|| format!("{flag} must be an RFC 3339 timestamp, got `{value}`"))
    })
    .transpose()
}

fn excerpt(message: &str, limit: usize) -> String {
    let first = message.lines().next().unwrap_or(message);
    if first.chars().count() <= limit {
        return first.to_owned();
    }
    let mut text: String = first.chars().take(limit).collect();
    text.push('…');
    text
}

pub fn print_json(result: &Value) -> Result<()> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, result)?;
    writeln!(stdout)?;
    Ok(())
}
