//! Structured-field extraction for log lines that are not JSON.
//!
//! Most production logs are text with `key=value` pairs glued onto a sentence.
//! Treating the whole line as a message throws away the only part that can be
//! grouped and filtered. This module pulls those pairs out so that `query` and
//! the diagnosis card can reason about "which order" and "which error code"
//! without a format-specific parser.
//!
//! Extraction is deliberately shallow: one regex, first occurrence wins, no
//! inference. A pair the log did not write is a pair we do not invent.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

/// A single event carrying more fields than this is not a diagnostic event.
pub const MAX_FIELDS: usize = 24;
/// Field values longer than this are almost always embedded payloads.
pub const MAX_VALUE_BYTES: usize = 256;

/// `key=value` where the key starts a token and the value is a token or a quoted string.
static PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:^|[\s,;(\[{])([A-Za-z][A-Za-z0-9_.-]{0,63})=("(?:[^"\\]|\\.)*"|[^\s,;)\]}>]+)"#,
    )
    .expect("field pattern is valid")
});

/// Keys that name an object even without an `_id` suffix.
const ENTITY_LABELS: &[&str] = &[
    "batch",
    "run",
    "job",
    "trace",
    "span",
    "request",
    "session",
    "order",
    "user",
    "task",
    "txn",
    "case",
    "ticket",
    "account",
    "customer",
    "client",
    "device",
    "incident",
    "correlation",
];

/// Words that merely end in `id`, which is not an identifier.
const ID_WORDS: &[&str] = &[
    "paid", "valid", "invalid", "void", "avoid", "solid", "liquid", "rapid", "acid", "grid", "mid",
    "kid", "did", "hidden",
];

/// Keys that look like identifiers but identify a process or signal, not an object.
const ID_DENY: &[&str] = &["pid", "ppid", "tid", "sig", "android"];

/// Pull `key=value` pairs out of one log line.
pub fn extract(message: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let line = message.lines().next().unwrap_or(message);
    for captures in PAIR.captures_iter(line) {
        if fields.len() >= MAX_FIELDS {
            break;
        }
        let key = captures[1].to_owned();
        let raw = captures[2].trim();
        // `a==b` is a comparison, not a pair.
        if raw.starts_with('=') {
            continue;
        }
        let quoted = raw.starts_with('"');
        let value = unquote(raw);
        // Punctuation only separates bare tokens; inside quotes it is content,
        // so `msg="deploy finished."` keeps its period.
        let value = if quoted {
            value.trim()
        } else {
            value.trim_end_matches([',', '.', ';']).trim()
        };
        if value.is_empty() || value.len() > MAX_VALUE_BYTES {
            continue;
        }
        fields.entry(key).or_insert_with(|| value.to_owned());
    }
    fields
}

/// Strip surrounding quotes and unescape the escapes JSON logs actually emit.
fn unquote(raw: &str) -> String {
    if raw.len() < 2 {
        return raw.to_owned();
    }
    if !(raw.starts_with('"') && raw.ends_with('"')) {
        return raw.to_owned();
    }
    let inner = &raw[1..raw.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(current) = chars.next() {
        if current != '\\' {
            out.push(current);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// Whether a field key names a log object (`order_id`, `request-id`, `batch`).
pub fn is_entity_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if ID_DENY.contains(&lower.as_str()) {
        return false;
    }
    if ENTITY_LABELS.contains(&lower.as_str()) {
        return true;
    }
    let stem = if let Some(stem) = lower.strip_suffix("_id") {
        stem
    } else if let Some(stem) = lower.strip_suffix("-id") {
        stem
    } else if let Some(stem) = lower.strip_suffix("id") {
        if ID_WORDS.contains(&lower.as_str()) {
            return false;
        }
        stem
    } else {
        return lower == "id";
    };
    !stem.is_empty() && !ID_WORDS.contains(&lower.as_str())
}

/// Whether a field value can serve as an object identifier.
pub fn is_entity_value(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() || value.len() > 128 {
        return false;
    }
    // Redaction and template normalisation replace real identifiers with these.
    if value.starts_with('<') && value.ends_with('>') {
        return false;
    }
    !matches!(
        value.to_ascii_lowercase().as_str(),
        "none" | "null" | "nil" | "unknown" | "-1" | "-" | "n/a" | "na" | "true" | "false"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_bare_and_quoted_pairs() {
        let fields = extract(r#"order 4821 charged 1999 cents for user u154 note="a b" ok=1"#);
        assert_eq!(fields.get("note").map(String::as_str), Some("a b"));
        assert_eq!(fields.get("ok").map(String::as_str), Some("1"));
        assert_eq!(fields.len(), 2);
    }

    #[test]
    fn ignores_equals_that_are_not_pairs() {
        let fields = extract("==42==ERROR: AddressSanitizer: a==b at offset=8192");
        assert_eq!(fields.get("offset").map(String::as_str), Some("8192"));
        assert!(!fields.contains_key("a"));
    }

    #[test]
    fn entity_keys_need_an_id_or_a_label() {
        assert!(is_entity_key("order_id"));
        assert!(is_entity_key("request-id"));
        assert!(is_entity_key("batch"));
        assert!(!is_entity_key("paid"));
        assert!(!is_entity_key("valid"));
        assert!(!is_entity_key("exit_code"));
        assert!(!is_entity_key("pid"));
    }

    #[test]
    fn normalised_values_are_not_entities() {
        assert!(is_entity_value("4821"));
        assert!(!is_entity_value("<num>"));
        assert!(!is_entity_value("none"));
    }
}
