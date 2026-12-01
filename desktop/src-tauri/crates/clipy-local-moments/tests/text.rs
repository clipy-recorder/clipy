//! The plain-text client used for meeting notes, against a local stand-in
//! provider: request shape, reasoning removed, retries and safe errors.

mod common;

use std::time::Duration;

use clipy_local_moments::{complete_text, PlannerError, ProviderConfig};
use common::{serve, Reply};
use serde_json::Value;

fn config(base_url: &str) -> ProviderConfig {
    let mut c = ProviderConfig::new(base_url, "test/model").with_api_key("sk-test-secret");
    c.retry_delays = vec![Duration::from_millis(10), Duration::from_millis(10)];
    c.attempt_timeout = Duration::from_secs(5);
    c
}

#[tokio::test]
async fn sends_plain_text_and_returns_the_answer_without_reasoning() {
    let server = serve(|_| Reply::completion("<think>let me see</think>\n## Summary\nDone.")).await;
    let answer = complete_text(&config(&server.base_url), "SYS", "the call", 2048)
        .await
        .unwrap();
    assert_eq!(answer, "## Summary\nDone.");
    let body: Value = serde_json::from_str(&server.requests()[0].body).unwrap();
    assert_eq!(body["messages"][0]["content"], "SYS");
    assert_eq!(body["messages"][1]["content"], "the call");
    assert_eq!(body["max_tokens"], 2048);
    assert!(body.get("response_format").is_none(), "{body}");
}

#[tokio::test]
async fn retries_a_blip_and_an_empty_answer() {
    let server = serve(|n| match n {
        0 => Reply::json(503, "{}"),
        1 => Reply::completion("<think>only thinking</think>"),
        _ => Reply::completion("Notes"),
    })
    .await;
    let answer = complete_text(&config(&server.base_url), "S", "U", 100)
        .await
        .unwrap();
    assert_eq!(answer, "Notes");
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn errors_name_the_status_only() {
    let server =
        serve(|_| Reply::json(401, r#"{"error":"the call transcript sk-test-secret"}"#)).await;
    let error = complete_text(&config(&server.base_url), "S", "the call transcript", 100)
        .await
        .unwrap_err();
    assert!(matches!(error, PlannerError::Http { status: 401, .. }));
    let shown = format!("{error} {error:?}");
    assert!(
        !shown.contains("sk-test-secret") && !shown.contains("transcript"),
        "{shown}"
    );
}

#[tokio::test]
async fn refuses_a_base_url_that_is_not_http() {
    let error = complete_text(&config("file:///etc"), "S", "U", 100)
        .await
        .unwrap_err();
    assert!(matches!(error, PlannerError::InvalidConfig(_)));
}
