//! The built-in secret shapes, one test each (see `tests/shapes.rs`).
//!
//! Each shape is a fixed pattern plus, where the pattern alone would catch
//! ordinary text, a check on the matched value. The rule throughout: a false
//! positive blacks out a few characters, a miss sends a live key to a third
//! party, so a value that is shaped like a secret and is not obviously code or
//! a placeholder counts.

use std::sync::OnceLock;

use base64::Engine;
use regex::Regex;
use serde::{Deserialize, Serialize};

/// What a match is, as the AREC names it: `[redacted: API key]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    /// A provider key with a known prefix (`sk-`, `ghp_`, `AKIA`, …).
    ApiKey,
    /// A JWT or a bearer token.
    Token,
    /// A PEM private key block.
    PrivateKey,
    /// The password in `scheme://user:pass@host`, or a `password=` value.
    Password,
    /// A long, random value assigned to a name with key, token or secret in it.
    Secret,
}

impl SecretKind {
    pub fn label(self) -> &'static str {
        match self {
            SecretKind::ApiKey => "API key",
            SecretKind::Token => "token",
            SecretKind::PrivateKey => "private key",
            SecretKind::Password => "password",
            SecretKind::Secret => "secret",
        }
    }
}

/// One secret in a piece of text: byte offsets into it, end exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub kind: SecretKind,
}

/// How a pattern's match is checked before it counts.
#[derive(Clone, Copy)]
enum Check {
    /// The pattern is specific enough on its own.
    None,
    /// The part after a short prefix must look random (`sk-` would otherwise
    /// catch `sk-loading-spinner-container`).
    RandomAfter(usize),
    /// The first dot-separated part must decode to a JSON object.
    JwtHeader,
    /// Not a placeholder such as `${DB_PASSWORD}` or `****`.
    NotPlaceholder,
    /// `name = value`: the bar depends on the name (see [`named_value_counts`]).
    Named,
}

struct Shape {
    regex: Regex,
    /// The capture group that is the secret (0 = the whole match), or the
    /// first of several alternatives from it on.
    group: usize,
    kind: SecretKind,
    check: Check,
}

fn shapes() -> &'static [Shape] {
    static SHAPES: OnceLock<Vec<Shape>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        let shape = |pattern: &str, group, kind, check| Shape {
            regex: Regex::new(pattern).expect("built-in secret pattern"),
            group,
            kind,
            check,
        };
        use Check::*;
        use SecretKind::*;
        vec![
            // PEM private keys: the whole block, or to the end of the text
            // when the END line is not in it (scrolled off, or cut by OCR).
            shape(
                r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
                0, PrivateKey, None,
            ),
            // Anthropic, then OpenAI (`sk-`, `sk-proj-`, `sk-svcacct-`, `sk-admin-`).
            shape(r"\bsk-ant-[A-Za-z0-9_\-]{20,}", 0, ApiKey, RandomAfter(7)),
            shape(r"\bsk-[A-Za-z0-9_\-]{20,}", 0, ApiKey, RandomAfter(3)),
            // GitHub: classic and OAuth/app tokens, fine-grained PATs.
            shape(r"\bgh[pousr]_[A-Za-z0-9]{30,}", 0, ApiKey, None),
            shape(r"\bgithub_pat_[A-Za-z0-9_]{40,}", 0, ApiKey, None),
            // Slack bot, user, app and refresh tokens.
            shape(r"\bxox[abposr]-[A-Za-z0-9\-]{10,}", 0, ApiKey, RandomAfter(5)),
            // AWS access key ids (long-term and temporary).
            shape(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", 0, ApiKey, None),
            // Google API keys.
            shape(r"\bAIza[0-9A-Za-z_\-]{35}", 0, ApiKey, None),
            // Stripe live secret and restricted keys.
            shape(r"\b[sr]k_live_[0-9A-Za-z]{16,}", 0, ApiKey, None),
            // JWTs: three base64url parts, the first a JSON header.
            shape(
                r"\beyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}",
                0, Token, JwtHeader,
            ),
            // `Authorization: Bearer …` in a network tab or a curl command.
            shape(r"(?i)\bbearer\s+([A-Za-z0-9._~+/\-]{20,}=*)", 1, Token, RandomAfter(0)),
            // A URL with a password: `postgres://app:hunter2@db:5432/app`.
            shape(
                r"\b[A-Za-z][A-Za-z0-9+.\-]*://[^\s:/@]+:([^\s/@]+)@[^\s/@]",
                1, Password, NotPlaceholder,
            ),
            // `NAME=value`, `NAME: value`, `"name": "value"`, `name := value`
            // where the name says key, token, secret or password.
            shape(
                r#"(?i)([A-Za-z0-9_.\-]*(?:key|token|secret|passw(?:or)?d|pwd)[A-Za-z0-9_.\-]*)["']?\s*(?::=|=|:)\s*(?:"([^"\s]+)"|'([^'\s]+)'|`([^`\s]+)`|([^\s"'`,;&]+))"#,
                2, Secret, Named,
            ),
        ]
    })
}

/// Every secret in `text`, in order, overlapping matches merged.
pub fn find_secrets(text: &str) -> Vec<Found> {
    let mut found = Vec::new();
    for (priority, shape) in shapes().iter().enumerate() {
        for captures in shape.regex.captures_iter(text) {
            // A shape may offer its secret in alternative groups (a quoted
            // value, or a bare one): the first that took part is it.
            let Some(secret) = (shape.group..captures.len()).find_map(|g| captures.get(g)) else {
                continue;
            };
            let mut kind = shape.kind;
            let counts = match shape.check {
                Check::None => true,
                Check::RandomAfter(prefix) => {
                    looks_random(secret.as_str().get(prefix..).unwrap_or(""), 16)
                }
                Check::JwtHeader => jwt_header_is_json(secret.as_str()),
                Check::NotPlaceholder => !is_placeholder(secret.as_str()),
                Check::Named => {
                    let name = captures.get(1).map_or("", |m| m.as_str());
                    match named_value_counts(name, secret.as_str()) {
                        Some(named) => {
                            kind = named;
                            true
                        }
                        None => false,
                    }
                }
            };
            if counts {
                found.push((
                    priority,
                    Found {
                        start: secret.start(),
                        end: secret.end(),
                        kind,
                    },
                ));
            }
        }
    }
    merge(found)
}

/// Sorts by position and merges overlaps. Where two shapes start at the same
/// place, the earlier one in [`shapes`] (the more specific) names the match.
fn merge(mut found: Vec<(usize, Found)>) -> Vec<Found> {
    found.sort_by_key(|(priority, f)| (f.start, *priority));
    let mut merged: Vec<Found> = Vec::with_capacity(found.len());
    for (_, next) in found {
        match merged.last_mut() {
            Some(last) if next.start < last.end => last.end = last.end.max(next.end),
            _ => merged.push(next),
        }
    }
    merged
}

/// `text` with every secret replaced by `[redacted: <kind>]`, and how many
/// were replaced.
pub fn redact_text(text: &str) -> (String, usize) {
    let found = find_secrets(text);
    if found.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for secret in &found {
        out.push_str(&text[at..secret.start]);
        out.push_str("[redacted: ");
        out.push_str(secret.kind.label());
        out.push(']');
        at = secret.end;
    }
    out.push_str(&text[at..]);
    (out, found.len())
}

/// Lowercase, uppercase, digit, anything else.
fn classes(value: &str) -> usize {
    let mut seen = [false; 4];
    for c in value.chars() {
        let class = if c.is_ascii_lowercase() {
            0
        } else if c.is_ascii_uppercase() {
            1
        } else if c.is_ascii_digit() {
            2
        } else {
            3
        };
        seen[class] = true;
    }
    seen.iter().filter(|s| **s).count()
}

/// Shannon entropy of the characters, in bits per character.
fn entropy(value: &str) -> f64 {
    let mut counts = std::collections::HashMap::new();
    let mut total = 0usize;
    for c in value.chars() {
        *counts.entry(c).or_insert(0usize) += 1;
        total += 1;
    }
    if total == 0 {
        return 0.0;
    }
    counts
        .values()
        .map(|&n| {
            let p = n as f64 / total as f64;
            -p * p.log2()
        })
        .sum()
}

/// A machine-made value rather than a word or an identifier: long enough,
/// letters mixed with digits (or both cases), and varied.
fn looks_random(value: &str, min_len: usize) -> bool {
    let core = value.trim_end_matches('=');
    let alnum = |c: char| c.is_ascii_alphanumeric();
    let has_digit = core.chars().any(|c| c.is_ascii_digit());
    let has_lower = core.chars().any(|c| c.is_ascii_lowercase());
    let has_upper = core.chars().any(|c| c.is_ascii_uppercase());
    core.chars().count() >= min_len
        && core.chars().filter(|&c| alnum(c)).count() * 4 >= core.chars().count() * 3
        && (has_digit as u8 + has_lower as u8 + has_upper as u8) >= 2
        && entropy(core) >= 3.0
        // `some-long-hyphenated-name-2` has digits and letters but is words.
        && !is_word_run(core)
}

/// `loading-spinner-container-2`, `my_secret_value_here`, `settings-v2`:
/// lowercase words joined by `-` or `_`, each maybe ending in a short
/// number. Not random.
fn is_word_run(value: &str) -> bool {
    let parts: Vec<&str> = value.split(['-', '_']).filter(|p| !p.is_empty()).collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            let letters = p.trim_end_matches(|c: char| c.is_ascii_digit());
            p.len() - letters.len() <= 3 && letters.chars().all(|c| c.is_ascii_lowercase())
        })
}

fn jwt_header_is_json(token: &str) -> bool {
    let header = token.split('.').next().unwrap_or("");
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    engine
        .decode(header.trim_end_matches('='))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|value| value.is_object())
}

/// `${DB_PASSWORD}`, `<password>`, `{{ token }}`, `%TOKEN%`, `****`, `xxxx`,
/// `$TOKEN`: a stand-in, not the secret.
fn is_placeholder(value: &str) -> bool {
    let first = value.chars().next().unwrap_or(' ');
    if matches!(first, '$' | '<' | '{' | '%' | '[' | '(') {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    let distinct: std::collections::HashSet<char> = lower.chars().collect();
    distinct.len() <= 2
        && distinct
            .iter()
            .all(|c| matches!(c, '*' | 'x' | '.' | '•' | '…' | '-'))
        || matches!(
            lower.as_str(),
            "password" | "passwd" | "pass" | "secret" | "token" | "changeme" | "redacted"
        )
}

/// Code, not a value: `process.env.API_KEY`, `os.environ`, `getToken()`,
/// `GITHUB_TOKEN`, `undefined`.
fn is_code(value: &str) -> bool {
    let dotted = value.contains('.')
        && value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    let env_name = value.contains('_')
        && value
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    dotted
        || env_name
        || value.contains('(')
        || value.contains(')')
        || matches!(
            value.to_ascii_lowercase().as_str(),
            "true"
                | "false"
                | "null"
                | "none"
                | "nil"
                | "undefined"
                | "string"
                | "required"
                | "optional"
        )
}

/// `/Users/me/project`, `~/.ssh/id_ed25519`, `./certs/key.pem`, `C:\keys`.
fn is_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    value.starts_with('/')
        || value.starts_with('~')
        || value.starts_with("./")
        || value.starts_with("../")
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
}

/// Whether `value`, assigned to `name`, is a secret, and which kind. A
/// password may be short and wordy (`hunter2!`), so it needs only length and
/// two kinds of character; a key, token or secret must look random.
fn named_value_counts(name: &str, value: &str) -> Option<SecretKind> {
    let name = name.to_ascii_lowercase();
    if is_placeholder(value) || is_code(value) || is_path(value) {
        return None;
    }
    // `KEY_PATH`, `tokenUrl`, `secret_name`: the name mentions a secret but
    // holds something else. `keyboard`, `monkey`: "key" inside another word.
    // `PWD`/`OLDPWD`: the shell's working directory.
    const HOLDS_OTHER: [&str; 9] = [
        "path", "file", "url", "uri", "name", "id", "type", "len", "count",
    ];
    const NOT_KEY: [&str; 4] = ["keyboard", "monkey", "turkey", "donkey"];
    let words: Vec<&str> = name.split(['_', '-', '.']).collect();
    if words.iter().any(|w| HOLDS_OTHER.contains(w))
        || HOLDS_OTHER.iter().any(|w| name.ends_with(w))
        || NOT_KEY.iter().any(|w| name.contains(w))
        || matches!(name.as_str(), "pwd" | "oldpwd")
    {
        return None;
    }
    let password = ["password", "passwd", "pwd"]
        .iter()
        .any(|w| name.contains(w));
    if password {
        (value.chars().count() >= 8 && classes(value) >= 2).then_some(SecretKind::Password)
    } else {
        looks_random(value, 16).then_some(SecretKind::Secret)
    }
}
