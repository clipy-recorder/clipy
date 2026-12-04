//! One test per built-in secret shape, and the ordinary text that must not
//! match. Every key here is made up; the prefixes are joined at run time so
//! the file itself does not look like it holds a live credential.

use clipy_local_redact::{find_secrets, redact_text, SecretKind};

/// The matched text, and its kind.
fn found(text: &str) -> Vec<(&str, SecretKind)> {
    find_secrets(text)
        .into_iter()
        .map(|f| (&text[f.start..f.end], f.kind))
        .collect()
}

fn key(prefix: &str, body: &str) -> String {
    format!("{prefix}{body}")
}

const RANDOM40: &str = "Q7vK2mXp9LrT4wZb8NcY1hFd6JsG3aUe0VoRkPq5";

#[test]
fn openai_keys() {
    let legacy = key("sk-", "Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4zAb7cDe0f");
    let project = key("sk-proj-", RANDOM40);
    let line = format!("export OPENAI_API_KEY={legacy}");
    assert_eq!(found(&line), vec![(legacy.as_str(), SecretKind::ApiKey)]);
    assert_eq!(
        found(&project),
        vec![(project.as_str(), SecretKind::ApiKey)]
    );
}

#[test]
fn anthropic_keys() {
    let k = key("sk-ant-api03-", RANDOM40);
    let line = format!("ANTHROPIC_API_KEY=\"{k}\"");
    assert_eq!(found(&line), vec![(k.as_str(), SecretKind::ApiKey)]);
}

#[test]
fn github_tokens() {
    for prefix in ["ghp_", "gho_", "ghs_"] {
        let k = key(prefix, "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6");
        assert_eq!(
            found(&format!("token {k}")),
            vec![(k.as_str(), SecretKind::ApiKey)],
            "{prefix}"
        );
    }
    let pat = key(
        "github_pat_",
        "11ABCDEFG0aBcDeFgHiJkL_mNoPqRsTuVwXyZ0123456789aBcDeFgHiJkLmNoP",
    );
    assert_eq!(found(&pat), vec![(pat.as_str(), SecretKind::ApiKey)]);
}

#[test]
fn slack_tokens() {
    for prefix in ["xoxb-", "xoxp-", "xoxa-"] {
        let k = key(prefix, "1234567890-0987654321-aBcDeFgHiJkLmNoPqRsT");
        assert_eq!(
            found(&k),
            vec![(k.as_str(), SecretKind::ApiKey)],
            "{prefix}"
        );
    }
}

#[test]
fn aws_access_key_ids() {
    let k = key("AKIA", "Z7Q4M2X9P1L6T3W8");
    let line = format!("aws_access_key_id = {k}");
    assert_eq!(found(&line), vec![(k.as_str(), SecretKind::ApiKey)]);
}

#[test]
fn google_api_keys() {
    let k = key("AIza", "SyD3fG6hJ9kL2mN5pQ8rS1tU4vW7xY0zA3b");
    assert_eq!(
        found(&format!("?key={k}&q=1")),
        vec![(k.as_str(), SecretKind::ApiKey)]
    );
}

#[test]
fn stripe_live_keys() {
    let secret = key("sk_live_", "51HqLyjWDarjtT1zdp7dcXYZabc123");
    let restricted = key("rk_live_", "51HqLyjWDarjtT1zdp7dcXYZabc123");
    assert_eq!(found(&secret), vec![(secret.as_str(), SecretKind::ApiKey)]);
    assert_eq!(
        found(&restricted),
        vec![(restricted.as_str(), SecretKind::ApiKey)]
    );
}

#[test]
fn jwts() {
    // {"alg":"HS256","typ":"JWT"} . {"sub":"1234567890"} . signature
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    assert_eq!(found(jwt), vec![(jwt, SecretKind::Token)]);
}

#[test]
fn a_jwt_whose_header_is_not_json_is_not_a_jwt() {
    let not_jwt = "eyJnotbase64json.abcdefghijk.lmnopqrstuv";
    assert!(found(not_jwt).is_empty());
}

#[test]
fn bearer_tokens() {
    let token = "Zx8Kq2Lm9Vb4Nc7Hd1Jf6Tg3Ws0Rp5Ya";
    let line = format!("authorization: Bearer {token}");
    assert_eq!(found(&line), vec![(token, SecretKind::Token)]);
}

#[test]
fn private_key_blocks() {
    let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\n-----END OPENSSH PRIVATE KEY-----";
    let text = format!("cat id_ed25519\n{pem}\n$ ");
    assert_eq!(found(&text), vec![(pem, SecretKind::PrivateKey)]);
    // Cut off before its END line: to the end of the text.
    let cut = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA";
    assert_eq!(found(cut), vec![(cut, SecretKind::PrivateKey)]);
}

#[test]
fn a_public_key_is_not_a_secret() {
    assert!(found(
        "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A\n-----END PUBLIC KEY-----"
    )
    .is_empty());
}

#[test]
fn urls_with_a_password() {
    let url = "DATABASE_URL=postgres://app:s3cr3t-Pa55@db.internal:5432/app";
    assert_eq!(found(url), vec![("s3cr3t-Pa55", SecretKind::Password)]);
    assert_eq!(
        found("redis://default:Xy7pQ2rL9@cache:6379"),
        vec![("Xy7pQ2rL9", SecretKind::Password)]
    );
}

#[test]
fn a_url_with_a_placeholder_password_is_left_alone() {
    assert!(found("postgres://app:${DB_PASSWORD}@db:5432/app").is_empty());
    assert!(found("https://user:****@example.com").is_empty());
    assert!(found("https://example.com/path?q=1").is_empty());
}

#[test]
fn named_secrets_in_env_files_yaml_and_json() {
    let value = "f3A9kQ2xL7mP4vR8tZ1cW6bN0yH5jD";
    for line in [
        format!("SESSION_SECRET={value}"),
        format!("webhook_token: {value}"),
        format!("\"apiKey\": \"{value}\""),
        format!("client_secret := '{value}'"),
    ] {
        assert_eq!(found(&line), vec![(value, SecretKind::Secret)], "{line}");
    }
}

#[test]
fn named_passwords() {
    assert_eq!(
        found("DB_PASSWORD=hunter2!x"),
        vec![("hunter2!x", SecretKind::Password)]
    );
    assert_eq!(
        found("\"password\": \"Tr0ub4dor&3\""),
        vec![("Tr0ub4dor&3", SecretKind::Password)]
    );
}

#[test]
fn named_values_that_are_code_or_placeholders_are_left_alone() {
    for line in [
        "const apiKey = process.env.OPENAI_API_KEY;",
        "token = getToken()",
        "SECRET_KEY=${SECRET_KEY}",
        "API_KEY=<your-api-key>",
        "password: string,",
        "token: GITHUB_TOKEN",
        "password = undefined",
        "SECRET=changeme",
        "KEY_PATH=/etc/ssl/private/server.key",
        "token_url: https://oauth2.googleapis.com/token",
        "PWD=/Users/me/projects/clipy",
        "keyboard_layout = en-US-international",
        "api_key: \"{{ api_key }}\"",
    ] {
        assert!(found(line).is_empty(), "{line} matched {:?}", found(line));
    }
}

#[test]
fn short_or_wordy_named_values_are_left_alone() {
    for line in [
        "SECRET=abc123",
        "token: my_secret_value_here",
        "cache_key = user-profile-settings-v2",
    ] {
        assert!(found(line).is_empty(), "{line} matched {:?}", found(line));
    }
}

#[test]
fn ordinary_code_and_git_output_do_not_match() {
    for line in [
        "commit 9cca4a9f3b2d0e1c7a6b5d4e3f2a1b0c9d8e7f6a",
        "Merge: 1a2b3c4 5d6e7f8",
        "sha256:3a7bd3e2360a3d29eea436fcfb7e44c735d117c42d1c1835420b6b9942dd4f1b",
        "<div className=\"sk-loading-spinner-container\">",
        "const task-runner-configuration = require('./x')",
        "uuid: 3f2504e0-4f89-11d3-9a0c-0305e82c3301",
        "fn find_secrets(text: &str) -> Vec<Found> {",
        "https://github.com/clipy-recorder/clipy/pull/955",
        "Authorization header is missing",
        "background: #1a2b3c; color: #ffffff;",
    ] {
        assert!(found(line).is_empty(), "{line} matched {:?}", found(line));
    }
}

#[test]
fn redact_text_names_what_it_replaced() {
    let k = key("sk-", "Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4zAb7cDe0f");
    let (text, count) = redact_text(&format!(
        "my key is {k} and the db is postgres://a:Xy7pQ2rL9@h"
    ));
    assert_eq!(count, 2);
    assert_eq!(
        text,
        "my key is [redacted: API key] and the db is postgres://a:[redacted: password]@h"
    );
    assert_eq!(
        redact_text("nothing to see"),
        ("nothing to see".to_string(), 0)
    );
}

#[test]
fn overlapping_shapes_merge_into_one_match_named_by_the_more_specific() {
    // Both the provider prefix and the NAME=value shape cover this value.
    let k = key("sk-proj-", RANDOM40);
    let line = format!("OPENAI_API_KEY={k}");
    assert_eq!(found(&line), vec![(k.as_str(), SecretKind::ApiKey)]);
}

#[test]
fn matching_stays_fast_on_long_adversarial_lines() {
    let long = "a".repeat(200_000) + "=" + &"b".repeat(200_000);
    let started = std::time::Instant::now();
    let _ = find_secrets(&long);
    let _ = find_secrets(&"-----BEGIN PRIVATE KEY-----".repeat(5_000));
    assert!(started.elapsed().as_secs() < 5);
}
