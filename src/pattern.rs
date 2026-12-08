use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use regex::Regex;

use crate::fields::is_entity_key;
use crate::logs::stable_id;
use crate::model::{Event, Pattern};

static TIMESTAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b")
        .unwrap()
});
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    // Version and variant nibbles are not restricted: UUIDv7 is common now and
    // a stricter pattern leaves one template per request.
    Regex::new(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b").unwrap()
});
static IPV4: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").unwrap());
static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b0x[0-9a-f]+\b").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    // A unit suffix belongs to the measurement (`5s`, `12ms`), otherwise every
    // duration becomes a template of its own.
    //
    // No word boundary: a digit run inside an identifier is still a value
    // (`blk_38865049064139660`, `R02-M1-N0`). With `\b` those identifiers kept
    // their digits and a 2k-line HDFS log reported 1131 templates instead of 14.
    Regex::new(r"(?:-?\d+\.\d+|-?\d+)(?:ns|us|µs|ms|s|m|h|kb|mb|gb|kib|mib|gib|b)?").unwrap()
});
/// `Sun Dec 04 04:47:44 2005` and `Jun 14 15:16:01`: syslog and Apache print
/// the zone-free wall clock this way. Without folding the date the same message
/// becomes one template per minute and per weekday.
static WALL_CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:(?:mon|tue|wed|thu|fri|sat|sun)\s+)?(?:jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\s+\d{1,2}\s+\d{2}:\d{2}:\d{2}(?:\s+\d{4})?\b",
    )
    .unwrap()
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]+").unwrap());

#[derive(Debug)]
struct Accumulator {
    pattern: Pattern,
}

pub fn aggregate(events: &[Event]) -> Vec<Pattern> {
    let mut patterns = HashMap::<String, Accumulator>::new();

    for event in events {
        // A parsed timestamp is the real observation time; `observed_at` is the
        // collection time, which is identical for every event of a run.
        let template = normalize_with_fields(&event.message, &event.fields);
        let key = format!("{:?}:{template}", event.severity);
        let pattern_id = stable_id("pat", &key);
        let event_time = event.timestamp.unwrap_or(event.observed_at);
        let entry = patterns.entry(key).or_insert_with(|| Accumulator {
            pattern: Pattern {
                pattern_id,
                severity: event.severity,
                template,
                count: 0,
                first_observed_at: event_time,
                last_observed_at: event_time,
                representative_event_ids: Vec::new(),
            },
        });

        entry.pattern.count += 1;
        entry.pattern.first_observed_at = entry.pattern.first_observed_at.min(event_time);
        entry.pattern.last_observed_at = entry.pattern.last_observed_at.max(event_time);
        if entry.pattern.representative_event_ids.len() < 3 {
            entry
                .pattern
                .representative_event_ids
                .push(event.event_id.clone());
        }
    }

    let mut result: Vec<_> = patterns.into_values().map(|entry| entry.pattern).collect();
    result.sort_by(|left, right| {
        right
            .severity
            .priority()
            .cmp(&left.severity.priority())
            .then_with(|| right.count.cmp(&left.count))
            .then_with(|| left.pattern_id.cmp(&right.pattern_id))
    });
    result
}

pub fn normalize(message: &str) -> String {
    normalize_with_fields(message, &BTreeMap::new())
}

/// Normalize a message into a template, collapsing the values of structured
/// fields first.
///
/// Without this, `order 4821 charged` and `order 9355 charged` are two patterns,
/// so a log with 500 orders reports 500 distinct behaviours and no distribution.
/// Replacing a field value with `<key>` keeps the shape of the line while
/// grouping the volatile part, and the field itself stays queryable for the
/// distribution.
pub fn normalize_with_fields(message: &str, fields: &BTreeMap<String, String>) -> String {
    let message = message.lines().next().unwrap_or(message);
    let mut collapsed = message.to_owned();
    let mut pairs: Vec<(&String, &String)> = fields
        .iter()
        .filter(|(key, field_value)| is_volatile(key, field_value))
        .collect();
    // Longest value first so `4821` is replaced before `821`.
    pairs.sort_by_key(|(_, field_value)| std::cmp::Reverse(field_value.len()));
    for (key, field_value) in pairs {
        collapsed = replace_token(&collapsed, field_value, &format!("<{key}>"));
    }
    let value = TIMESTAMP.replace_all(&collapsed, "<timestamp>");
    let value = WALL_CLOCK.replace_all(&value, "<timestamp>");
    let value = UUID.replace_all(&value, "<uuid>");
    let value = IPV4.replace_all(&value, "<ip>");
    let value = HEX.replace_all(&value, "<hex>");
    let value = NUMBER.replace_all(&value, "<num>");
    SPACES.replace_all(value.trim(), " ").into_owned()
}

/// Values worth replacing in a template: identifiers and values that carry
/// digits. Ordinary words (`state=error`) are left alone, because replacing
/// every occurrence of "error" loses more than it groups.
fn is_volatile(key: &str, value: &str) -> bool {
    value.len() >= 3
        && value.len() <= 64
        && !value.starts_with('<')
        && !value.chars().any(char::is_whitespace)
        && (is_entity_key(key) || value.chars().any(|character| character.is_ascii_digit()))
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn replace_token(text: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || !text.contains(needle) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + replacement.len());
    let mut rest = text;
    while let Some(index) = rest.find(needle) {
        let (before, from_match) = rest.split_at(index);
        let after = &from_match[needle.len()..];
        let left_ok = before
            .chars()
            .next_back()
            .is_none_or(|value| !is_word(value));
        let right_ok = after.chars().next().is_none_or(|value| !is_word(value));
        if left_ok && right_ok {
            out.push_str(before);
            out.push_str(replacement);
            rest = after;
        } else {
            // Not a whole token: keep one character and keep searching.
            let boundary = from_match
                .char_indices()
                .nth(1)
                .map(|(index, _)| index)
                .unwrap_or(from_match.len());
            let (keep, tail) = from_match.split_at(boundary);
            out.push_str(keep);
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}
