use std::sync::LazyLock;

use regex::{Captures, Regex};

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{8,}").unwrap());
static SECRET_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(api[_-]?key|access[_-]?token|auth[_-]?token|password|passwd|secret)\b(\s*[:=]\s*)("[^"]*"|'[^']*'|[^\s,;]+)"#,
    )
    .unwrap()
});
static JWT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b").unwrap()
});

/// Whether a field key names a credential. Structured logs move secrets from
/// the message into fields, where the text patterns cannot see them.
pub fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase().replace(['-', ' '], "_");
    const SECRET_KEYS: &[&str] = &[
        "api_key",
        "apikey",
        "access_token",
        "auth_token",
        "password",
        "passwd",
        "secret",
        "client_secret",
        "token",
        "authorization",
        "cookie",
        "session_key",
        "private_key",
    ];
    if SECRET_KEYS.contains(&lower.as_str()) {
        return true;
    }
    lower.ends_with("_token")
        || lower.ends_with("_secret")
        || lower.ends_with("_password")
        || lower.ends_with("_key") && !lower.ends_with("_monkey")
}

pub fn text(input: &str, enabled: bool) -> String {
    if !enabled {
        return input.to_owned();
    }

    let value = BEARER.replace_all(input, "${1}<redacted>");
    let value = JWT.replace_all(&value, "<redacted-jwt>");
    SECRET_FIELD
        .replace_all(&value, |captures: &Captures<'_>| {
            format!("{}{}<redacted>", &captures[1], &captures[2])
        })
        .into_owned()
}
