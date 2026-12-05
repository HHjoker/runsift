use std::sync::LazyLock;

use regex::{Captures, Regex};

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{8,}").unwrap());
/// `Authorization: Basic dXNlcjpwYXNz` never reaches the bearer rule.
static BASIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(basic\s+)[A-Za-z0-9+/=]{8,}").unwrap());
/// Space-separated credentials (`auth token abcdef`) have no `=` to anchor on.
static AUTH_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(auth(?:orization)?\s+(?:token|key|secret)\s+)[A-Za-z0-9._~+/=-]{8,}")
        .unwrap()
});
/// PEM blocks, including the base64 body, which carries the actual key.
static PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)",
    )
    .unwrap()
});
/// `key=value` / `"key": "value"` where the key names a credential.
///
/// The key pattern deliberately accepts prefixes and suffixes (`SECRET_KEY`,
/// `aws_secret_access_key`, `client_secret`) and both quote styles, because
/// credentials arrive in all of them and a miss is a leak.
static SECRET_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(["']?[A-Za-z0-9_.-]*(?:secret|token|password|passwd|api[_-]?key|access[_-]?key|private[_-]?key|authorization|cookie|session[_-]?key)[A-Za-z0-9_.-]*["']?)(\s*[:=]\s*)("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|[^\s,;)\]}]+)"#,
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
    let value = BASIC.replace_all(&value, "${1}<redacted>");
    let value = AUTH_WORD.replace_all(&value, "${1}<redacted>");
    let value = JWT.replace_all(&value, "<redacted-jwt>");
    let value = PRIVATE_KEY.replace_all(&value, "<redacted-private-key>");
    SECRET_FIELD
        .replace_all(&value, |captures: &Captures<'_>| {
            // An earlier rule may have already redacted the value, e.g.
            // `Authorization: Bearer <redacted>`; do not redact twice.
            if captures[3].contains("<redacted") {
                return captures[0].to_owned();
            }
            // `Authorization: Bearer <redacted>`: the scheme is not the secret.
            let scheme = captures[3].to_ascii_lowercase();
            if matches!(scheme.as_str(), "bearer" | "basic" | "digest" | "token") {
                return captures[0].to_owned();
            }
            format!(
                "{}{}{}",
                &captures[1],
                &captures[2],
                redact_value(&captures[3])
            )
        })
        .into_owned()
}

/// Keep the value's quotes so the surrounding syntax (JSON, shell) survives.
fn redact_value(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 {
        let quoted = (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'');
        if quoted {
            return format!("{}<redacted>{}", &raw[..1], &raw[raw.len() - 1..]);
        }
    }
    "<redacted>".to_owned()
}

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn redacts_json_shaped_and_underscored_keys() {
        let input =
            r#"{"password":"hunter2","api_key":"NESTED","SECRET_KEY=sk_live_1"} token=plainTok3n"#;
        let redacted = text(input, true);
        for secret in ["hunter2", "NESTED", "sk_live_1", "plainTok3n"] {
            assert!(!redacted.contains(secret), "{secret} leaked in {redacted}");
        }
        // The syntax around the value must survive redaction.
        assert!(
            redacted.contains(r#""password":"<redacted>""#),
            "{redacted}"
        );
    }

    #[test]
    fn redacts_credential_shapes_reported_by_review() {
        let text_input = "SECRET_KEY=sk_super_secret_1 DB_PASSWORD=pgpass123 AWS_SECRET_ACCESS_KEY=AKIALONGSECRET token=plainTok3n client_secret=cs_SUPERSECRET name=visible";
        let redacted = text(text_input, true);
        for secret in [
            "sk_super_secret_1",
            "pgpass123",
            "AKIALONGSECRET",
            "plainTok3n",
            "cs_SUPERSECRET",
        ] {
            assert!(!redacted.contains(secret), "{secret} leaked in {redacted}");
        }
        assert!(redacted.contains("name=visible"), "{redacted}");

        let json = r#"{"password":"hunter2","token":"jwtdummy1","auth":{"api_key":"NESTEDSECRET"},"meta":{"client_secret":"META_SECRET"},"headers":{"authorization":"Bearer sk_live_abcdefgh","cookie":"sess=TOPSECRET"}}"#;
        let redacted = text(json, true);
        for secret in [
            "hunter2",
            "jwtdummy1",
            "NESTEDSECRET",
            "META_SECRET",
            "sk_live_abcdefgh",
            "TOPSECRET",
        ] {
            assert!(!redacted.contains(secret), "{secret} leaked in {redacted}");
        }
        // Nested JSON must stay parseable so the field stays queryable.
        let parsed: serde_json::Value = serde_json::from_str(&redacted).expect(&redacted);
        assert!(
            parsed["auth"]["api_key"]
                .as_str()
                .unwrap()
                .contains("<redacted>")
        );
    }

    #[test]
    fn redacts_private_keys_and_basic_auth() {
        let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIBOgIBAAJBAK\n-----END RSA PRIVATE KEY-----";
        let redacted = text(pem, true);
        assert!(!redacted.contains("MIIBOgIBAAJBAK"), "{redacted}");
        let basic = text("Authorization: Basic dXNlcjpwYXNz", true);
        assert!(!basic.contains("dXNlcjpwYXNz"), "{basic}");
        let word = text("auth Token abcdefghijklmnop", true);
        assert!(!word.contains("abcdefghijklmnop"), "{word}");
    }
}
