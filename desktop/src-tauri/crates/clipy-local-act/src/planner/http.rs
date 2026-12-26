//! OpenAI-compatible endpoints (Ollama and LM Studio included) and
//! Anthropic's Messages API, streamed.
//!
//! Nothing here logs. A provider's error body can echo the request, so only
//! what kind of error it is gets read, and keys never appear in one.

use std::time::{Duration, Instant};

use base64::Engine;
use clipy_local_moments::ProviderConfig;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Url};
use serde_json::{json, Value};

use super::{Message, PlanError, Reply, Role, Short, Sink};
use crate::config::AnthropicConfig;
use crate::picture::to_send;

const ANTHROPIC_URL: &str = "https://api.anthropic.com";
/// `code` or `type` of an error when the account is used up. The same status,
/// 429, can also only mean that it was asked too often.
const USED_UP: &[&str] = &[
    "billing_error",
    "billing_hard_limit_reached",
    "credit_balance_exhausted",
    "insufficient_quota",
    "organization_usage_limit_exceeded",
    "spend_limit_reached",
    "usage_limit_reached",
];
/// Twelve command lines are far shorter. Reasoning models spend most of it.
const MAX_TOKENS: u32 = 4096;
/// One answer, or one line of a stream.
const MAX_ANSWER: usize = 1024 * 1024;
const MAX_ERROR: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Api {
    OpenAi,
    Anthropic,
}

pub(crate) struct Http {
    client: Client,
    api: Api,
    url: Url,
    headers: HeaderMap,
    model: String,
    system: String,
    pub vision: bool,
    /// Learned from a refusal, so that it costs one request per run at most.
    form: std::sync::Arc<std::sync::Mutex<Form>>,
    /// The last time a connection was used.
    used: Option<Instant>,
}

/// How the request is written. Both start off.
#[derive(Clone, Copy, Debug, Default)]
struct Form {
    /// `max_completion_tokens` and no temperature, for reasoning models.
    reasoning: bool,
}

fn unusable(what: &str) -> PlanError {
    PlanError(format!("The model settings do not work: {what}."))
}

fn client() -> Result<Client, PlanError> {
    Client::builder()
        // A redirect could carry the key to another host.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15))
        .pool_idle_timeout(Duration::from_secs(300))
        .tcp_keepalive(Duration::from_secs(30))
        .build()
        .map_err(|_| unusable("no secure connection can be made"))
}

fn header(headers: &mut HeaderMap, name: &str, value: &str) -> Result<(), PlanError> {
    let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| unusable("a header name"))?;
    let mut value = HeaderValue::from_str(value.trim())
        .map_err(|_| unusable("the key has characters a key cannot have"))?;
    value.set_sensitive(true);
    headers.insert(name, value);
    Ok(())
}

fn endpoint(base: &str, path: &str) -> Result<Url, PlanError> {
    let url = Url::parse(&format!("{}/{path}", base.trim().trim_end_matches('/')))
        .map_err(|_| unusable("the address is not a web address"))?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match url.scheme() {
        "https" => Ok(url),
        // A model on this computer or on the user's own network.
        "http" if local || url.host_str().is_some() => Ok(url),
        _ => Err(unusable("the address has to start with https://")),
    }
}

impl Http {
    pub fn openai(
        config: &ProviderConfig,
        vision: bool,
        system: String,
    ) -> Result<Http, PlanError> {
        let mut headers = HeaderMap::new();
        if let Some(key) = &config.api_key {
            header(
                &mut headers,
                AUTHORIZATION.as_str(),
                &format!("Bearer {}", key.trim()),
            )?;
        }
        for (name, value) in &config.headers {
            header(&mut headers, name, value)?;
        }
        Ok(Http {
            client: client()?,
            api: Api::OpenAi,
            url: endpoint(&config.base_url, "chat/completions")?,
            headers,
            model: config.model.clone(),
            system,
            vision,
            form: Default::default(),
            used: None,
        })
    }

    pub fn anthropic(config: &AnthropicConfig, system: String) -> Result<Http, PlanError> {
        let mut headers = HeaderMap::new();
        header(&mut headers, "x-api-key", &config.api_key)?;
        header(&mut headers, "anthropic-version", "2023-06-01")?;
        let base = config.base_url.as_deref().unwrap_or(ANTHROPIC_URL);
        let base = base.trim().trim_end_matches('/').trim_end_matches("/v1");
        Ok(Http {
            client: client()?,
            api: Api::Anthropic,
            url: endpoint(base, "v1/messages")?,
            headers,
            model: config.model.clone(),
            system,
            vision: true,
            form: Default::default(),
            used: None,
        })
    }

    /// Opens a connection to keep: name lookup and TLS take longer than
    /// reading a window. No key and nothing about the task goes with it.
    pub fn warm(&mut self) {
        // An endpoint keeps an idle connection for a while.
        if self
            .used
            .is_some_and(|t| t.elapsed() < Duration::from_secs(45))
        {
            return;
        }
        self.used = Some(Instant::now());
        let (client, mut origin) = (self.client.clone(), self.url.clone());
        origin.set_path("/");
        tokio::spawn(async move {
            let head = client.head(origin).timeout(Duration::from_secs(10));
            let _ = head.send().await;
        });
    }

    fn body(&self, messages: &[Message], form: Form) -> Value {
        match self.api {
            Api::OpenAi => {
                let mut all = vec![json!({"role": "system", "content": self.system})];
                all.extend(messages.iter().map(|m| self.openai_message(m)));
                let mut body = json!({"model": self.model, "messages": all, "stream": true});
                if form.reasoning {
                    body["max_completion_tokens"] = json!(MAX_TOKENS * 2);
                } else {
                    body["max_tokens"] = json!(MAX_TOKENS);
                    body["temperature"] = json!(0);
                }
                body
            }
            Api::Anthropic => json!({
                "model": self.model,
                "max_tokens": MAX_TOKENS,
                "stream": true,
                "system": self.system,
                "messages": messages.iter().map(anthropic_message).collect::<Vec<_>>(),
            }),
        }
    }

    fn openai_message(&self, m: &Message) -> Value {
        let role = if m.role == Role::Person {
            "user"
        } else {
            "assistant"
        };
        if m.images.is_empty() || !self.vision {
            return json!({"role": role, "content": m.text});
        }
        let mut content = vec![json!({"type": "text", "text": m.text})];
        content.extend(m.images.iter().map(|png| {
            let (kind, bytes) = to_send(png);
            let url = format!("data:image/{kind};base64,{}", base64(&bytes));
            json!({"type": "image_url", "image_url": {"url": url}})
        }));
        json!({"role": role, "content": content})
    }

    pub fn ask(&mut self, messages: &[Message]) -> Reply {
        self.used = Some(Instant::now());
        let form = *self.form.lock().unwrap_or_else(|p| p.into_inner());
        let request = |form| {
            self.client
                .post(self.url.clone())
                .headers(self.headers.clone())
                .header(CONTENT_TYPE, "application/json")
                .json(&self.body(messages, form))
        };
        let first = request(form);
        let second =
            (self.api == Api::OpenAi && !form.reasoning).then(|| request(Form { reasoning: true }));
        let (api, learned) = (self.api, self.form.clone());
        Reply::spawn(true, move |sink| async move {
            let mut response = send(first).await?;
            if let (400, Some(second)) = (response.status().as_u16(), second) {
                response = send(second).await?;
                if response.status().is_success() {
                    learned.lock().unwrap_or_else(|p| p.into_inner()).reasoning = true;
                }
            }
            read(response, api, sink).await
        })
    }
}

pub(super) fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Text and picture blocks in Anthropic's form, which the `claude` command line
/// tool reads too.
pub(super) fn anthropic_message(m: &Message) -> Value {
    let mut content = vec![json!({"type": "text", "text": m.text})];
    content.extend(m.images.iter().map(|png| {
        let (kind, bytes) = to_send(png);
        json!({"type": "image", "source": {
            "type": "base64", "media_type": format!("image/{kind}"), "data": base64(&bytes)}})
    }));
    let role = if m.role == Role::Person {
        "user"
    } else {
        "assistant"
    };
    json!({"role": role, "content": content})
}

fn broken(e: &reqwest::Error) -> PlanError {
    PlanError(
        if e.is_timeout() {
            "The model did not answer in time."
        } else if e.is_connect() {
            "The model could not be reached."
        } else {
            "The connection to the model broke off."
        }
        .into(),
    )
}

async fn send(request: reqwest::RequestBuilder) -> Result<reqwest::Response, PlanError> {
    request.send().await.map_err(|e| broken(&e))
}

fn short(status: u64, error: &Value) -> Option<Short> {
    let is = |key: &str| error[key].as_str().is_some_and(|c| USED_UP.contains(&c));
    // Anthropic has no code for it.
    let empty = error["message"]
        .as_str()
        .is_some_and(|m| m.starts_with("Your credit balance is too low"));
    if status == 402 || is("code") || is("type") || empty {
        return Some(Short::Limit(None));
    }
    (status == 429).then_some(Short::Busy)
}

/// The error in a refusal. Null when it has none that can be read.
async fn refusal(response: &mut reqwest::Response) -> Value {
    let mut body = Vec::new();
    let read = async {
        while let Ok(Some(chunk)) = response.chunk().await {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_ERROR {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), read).await;
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    // Google puts it in a list.
    let error = body.get("error").or_else(|| body.get(0)?.get("error"));
    error.cloned().unwrap_or_default()
}

async fn read(mut response: reqwest::Response, api: Api, sink: Sink) -> Result<(), PlanError> {
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let error = refusal(&mut response).await;
        sink.short(short(status.into(), &error));
        return Err(PlanError(match status {
            401 | 403 => "The model provider did not accept the key.".into(),
            402 => "The model provider says the account has no credit.".into(),
            404 => "The model provider does not know this model or address.".into(),
            429 => "The model provider is busy or the account reached its limit.".into(),
            _ => format!("The model provider answered with an error (HTTP {status})."),
        }));
    }
    let streamed = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|t| !t.starts_with("application/json"));
    let mut events = Events::new(api);
    let mut whole = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| broken(&e))? {
        if streamed {
            events.push(&chunk, &sink)?;
        } else {
            whole.extend_from_slice(&chunk);
        }
        if whole.len() > MAX_ANSWER {
            return Err(PlanError("The model's answer was too large.".into()));
        }
    }
    if !streamed {
        let answer: Value = serde_json::from_slice(&whole)
            .map_err(|_| PlanError("The model's answer could not be read.".into()))?;
        events.whole(&answer, &sink);
    }
    events.end()
}

/// Reads server-sent events. An answer counts only with its proper end: the
/// last line of one that was cut off must not run.
struct Events {
    api: Api,
    rest: Vec<u8>,
    reason: Option<String>,
}

impl Events {
    fn new(api: Api) -> Events {
        Events {
            api,
            rest: Vec::new(),
            reason: None,
        }
    }

    fn push(&mut self, chunk: &[u8], sink: &Sink) -> Result<(), PlanError> {
        self.rest.extend_from_slice(chunk);
        while let Some(end) = self.rest.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.rest.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim_end().strip_prefix("data:") else {
                continue;
            };
            if let Ok(event) = serde_json::from_str::<Value>(data.trim()) {
                self.event(&event, sink)?;
            }
        }
        if self.rest.len() > MAX_ANSWER {
            return Err(PlanError("The model's answer was too large.".into()));
        }
        Ok(())
    }

    fn event(&mut self, event: &Value, sink: &Sink) -> Result<(), PlanError> {
        if !event["error"].is_null() {
            let error = &event["error"];
            sink.short(short(error["code"].as_u64().unwrap_or(0), error));
            return Err(PlanError("The model provider reported an error.".into()));
        }
        let (text, reason) = match self.api {
            Api::OpenAi => {
                let choice = &event["choices"][0];
                (&choice["delta"]["content"], &choice["finish_reason"])
            }
            Api::Anthropic => (&event["delta"]["text"], &event["delta"]["stop_reason"]),
        };
        sink.text(text.as_str().unwrap_or(""));
        if let Some(reason) = reason.as_str() {
            self.reason = Some(reason.to_string());
        }
        Ok(())
    }

    /// Some servers ignore `stream`.
    fn whole(&mut self, answer: &Value, sink: &Sink) {
        let choice = &answer["choices"][0];
        if let Some(text) = choice["message"]["content"].as_str() {
            sink.text(text);
        }
        for block in answer["content"].as_array().into_iter().flatten() {
            sink.text(block["text"].as_str().unwrap_or(""));
        }
        let reason = choice["finish_reason"].as_str();
        self.reason = reason.or(answer["stop_reason"].as_str()).map(String::from);
    }

    fn end(self) -> Result<(), PlanError> {
        match self.reason.as_deref() {
            Some("stop" | "end_turn" | "stop_sequence" | "eos") => Ok(()),
            Some("length" | "max_tokens" | "model_length") => {
                Err(PlanError("The model's answer was cut off.".into()))
            }
            Some("refusal" | "content_filter") => Err(PlanError(
                "The model did not want to help with this.".into(),
            )),
            Some(_) => Ok(()),
            None => Err(PlanError("The connection to the model broke off.".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn ask() -> Vec<Message> {
        vec![Message {
            role: Role::Person,
            text: "task".into(),
            images: vec![vec![1, 2, 3]],
        }]
    }

    /// Answers each POST with the next response, and keeps the requests.
    async fn serve(answers: Vec<String>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            for answer in answers {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    request.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&request).to_string();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length: ")
                                .map(str::to_string)
                        })
                        .map_or(0, |l| l.parse().unwrap());
                    if n == 0 || body.len() >= length {
                        break;
                    }
                }
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&request).into());
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        (url, seen)
    }

    fn sse(lines: &[&str]) -> String {
        let body: String = lines.iter().map(|l| format!("data: {l}\n\n")).collect();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
        )
    }

    async fn collect(mut reply: Reply) -> (String, Option<PlanError>) {
        let mut out = String::new();
        while let Some(piece) = reply.next().await {
            match piece {
                Ok(text) => out += &text,
                Err(e) => return (out, Some(e)),
            }
        }
        (out, None)
    }

    #[tokio::test]
    async fn streams_from_an_openai_compatible_endpoint() {
        let (url, seen) = serve(vec![sse(&[
            r#"{"choices":[{"delta":{"role":"assistant"}}]}"#,
            r#"{"choices":[{"delta":{"content":"press "}}]}"#,
            r##"{"choices":[{"delta":{"content":"#1\n"},"finish_reason":null}]}"##,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            "[DONE]",
        ])])
        .await;
        let config = ProviderConfig::new(url, "m").with_api_key("sk-test-key");
        let mut http = Http::openai(&config, true, "rules".into()).unwrap();
        assert_eq!(collect(http.ask(&ask())).await, ("press #1\n".into(), None));
        let seen = seen.lock().unwrap();
        assert!(seen[0]
            .to_lowercase()
            .contains("authorization: bearer sk-test-key"));
        assert!(seen[0].contains("data:image/png;base64,AQID"));
    }

    #[tokio::test]
    async fn streams_from_anthropic() {
        let (url, seen) = serve(vec![sse(&[
            r#"{"type":"message_start","message":{}}"#,
            r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hm"}}"#,
            r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"done \"ok\""}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        ])])
        .await;
        let mut http = Http::anthropic(
            &AnthropicConfig {
                api_key: "sk-ant-test".into(),
                model: "m".into(),
                base_url: Some(url),
            },
            "rules".into(),
        )
        .unwrap();
        assert_eq!(
            collect(http.ask(&ask())).await,
            ("done \"ok\"".into(), None)
        );
        assert!(seen.lock().unwrap()[0].starts_with("POST /v1/messages"));
    }

    #[tokio::test]
    async fn a_cut_off_answer_is_an_error() {
        for (lines, why) in [
            (
                vec![r#"{"choices":[{"delta":{"content":"type \"rm"}}]}"#],
                "broke off",
            ),
            (
                vec![r#"{"choices":[{"delta":{"content":"press"},"finish_reason":"length"}]}"#],
                "cut off",
            ),
        ] {
            let (url, _) = serve(vec![sse(&lines)]).await;
            let mut http =
                Http::openai(&ProviderConfig::new(url, "m"), false, "rules".into()).unwrap();
            let (_, error) = collect(http.ask(&ask())).await;
            assert!(error.unwrap().0.contains(why));
        }
    }

    #[tokio::test]
    async fn asks_again_the_way_reasoning_models_want_it() {
        let bad = "HTTP/1.1 400 Bad Request\r\nContent-Length: 11\r\nConnection: close\r\n\r\nsecret body";
        let ok = sse(&[r#"{"choices":[{"delta":{"content":"clear"},"finish_reason":"stop"}]}"#]);
        let (url, seen) = serve(vec![bad.into(), ok]).await;
        let mut http = Http::openai(&ProviderConfig::new(url, "m"), false, "rules".into()).unwrap();
        assert_eq!(collect(http.ask(&ask())).await.0, "clear");
        let seen = seen.lock().unwrap();
        assert!(seen[0].contains("\"max_tokens\"") && seen[1].contains("max_completion_tokens"));
        assert!(!seen[1].contains("image"));
    }

    #[tokio::test]
    async fn a_used_up_account_is_told_from_a_busy_one() {
        let limit = Some(Short::Limit(None));
        let refusal = |status: &str, body: &str| {
            format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        for (answer, wanted) in [
            (refusal("402 Payment Required", ""), limit),
            (
                refusal("429 No", r#"{"error":{"code":"insufficient_quota"}}"#),
                limit,
            ),
            (
                refusal("429 No", r#"{"error":{"type":"usage_limit_reached"}}"#),
                limit,
            ),
            (
                refusal(
                    "400 No",
                    r#"{"error":{"message":"Your credit balance is too low to access the API."}}"#,
                ),
                limit,
            ),
            (
                refusal("429 No", r#"{"error":{"code":"rate_limit_exceeded"}}"#),
                Some(Short::Busy),
            ),
            (
                refusal(
                    "429 No",
                    r#"[{"error":{"code":429,"status":"RESOURCE_EXHAUSTED"}}]"#,
                ),
                Some(Short::Busy),
            ),
            (refusal("429 No", "not json"), Some(Short::Busy)),
            (refusal("401 No", r#"{"error":"no"}"#), None),
            (sse(&[r#"{"error":{"code":402,"message":"x"}}"#]), limit),
            (sse(&[r#"{"error":{"code":"server_error"}}"#]), None),
        ] {
            // The second question is the one for reasoning models.
            let (url, _) = serve(vec![answer.clone(), answer.clone()]).await;
            let mut http =
                Http::openai(&ProviderConfig::new(url, "m"), false, "rules".into()).unwrap();
            let mut reply = http.ask(&ask());
            assert!(reply.next().await.unwrap().is_err());
            assert_eq!(reply.short(), wanted, "{answer}");
        }
    }

    #[tokio::test]
    async fn errors_hold_neither_the_key_nor_the_answer() {
        let bad = "HTTP/1.1 401 No\r\nContent-Length: 11\r\nConnection: close\r\n\r\nsecret body";
        let (url, _) = serve(vec![bad.into()]).await;
        let config = ProviderConfig::new(url, "m").with_api_key("sk-test-key");
        let (_, error) = collect(
            Http::openai(&config, false, "rules".into())
                .unwrap()
                .ask(&ask()),
        )
        .await;
        let error = error.unwrap().0;
        assert!(error.contains("key") && !error.contains("sk-") && !error.contains("secret"));
        assert!(Http::openai(&ProviderConfig::new("ftp://x", "m"), false, "rules".into()).is_err());
    }
}
