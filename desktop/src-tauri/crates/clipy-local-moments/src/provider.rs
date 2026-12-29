//! Spoken moments from an OpenAI-compatible chat completions endpoint: the same
//! requests and retries as `planLocalMoments` and `chatJSON` in
//! `@clipy/moments`. What is asked and how an answer is read is in `index.rs`.
//!
//! Nothing here logs. Errors carry our own classification and the upstream
//! status only: a provider's error body can echo the transcript, so it is
//! never read into an error, and the API key never appears in `Debug` output.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde_json::Value;

use crate::evidence;
use crate::fusion::Cue;
use crate::index::{self, AnswerMoment, Index, Window};
use crate::input::{Input, InputError};
use crate::js::{self, Json};
use crate::plan::{self, Plan, Planner, SPOKEN_MOMENTS_MAX};

/// Attempts per request: one provider blip should not cost the spoken moments.
pub const ATTEMPTS: u32 = 3;
/// Default time allowed for one attempt, including reading the answer.
pub const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(45);
/// Default waits before the second and third attempts.
pub const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
/// Largest answer read into memory; a moment list is a few KB.
pub const MAX_COMPLETION_BYTES: usize = 2 * 1024 * 1024;
/// The model the hosted planner uses, so results match with an OpenRouter key.
pub const DEFAULT_OPENROUTER_MODEL: &str = "google/gemini-3.1-flash-lite";

/// A ready-made provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    OpenRouter,
    OpenAi,
    Gemini,
    Groq,
    Ollama,
    LmStudio,
    Custom,
}

impl Preset {
    pub const ALL: [Preset; 7] = [
        Preset::OpenRouter,
        Preset::OpenAi,
        Preset::Gemini,
        Preset::Groq,
        Preset::Ollama,
        Preset::LmStudio,
        Preset::Custom,
    ];

    /// The id the config file and `CLIPY_MODEL_PROVIDER`-style settings use.
    pub fn id(self) -> &'static str {
        match self {
            Preset::OpenRouter => "openrouter",
            Preset::OpenAi => "openai",
            Preset::Gemini => "gemini",
            Preset::Groq => "groq",
            Preset::Ollama => "ollama",
            Preset::LmStudio => "lmstudio",
            Preset::Custom => "custom",
        }
    }

    pub fn from_id(id: &str) -> Result<Preset, ConfigError> {
        Preset::ALL
            .into_iter()
            .find(|p| p.id() == id)
            .ok_or_else(|| {
                let names: Vec<&str> = Preset::ALL.iter().map(|p| p.id()).collect();
                ConfigError(format!(
                    "Unknown model provider \"{id}\". Use one of {}.",
                    names.join(", ")
                ))
            })
    }

    /// Display name, as the CLI's messages use it.
    pub fn name(self) -> &'static str {
        match self {
            Preset::OpenRouter => "OpenRouter",
            Preset::OpenAi => "OpenAI",
            Preset::Gemini => "Gemini",
            Preset::Groq => "Groq",
            Preset::Ollama => "Ollama",
            Preset::LmStudio => "LM Studio",
            Preset::Custom => "A custom provider",
        }
    }

    /// Base URL up to and including `/v1` (or the provider's equivalent). None for custom.
    pub fn base_url(self) -> Option<&'static str> {
        match self {
            Preset::OpenRouter => Some("https://openrouter.ai/api/v1"),
            Preset::OpenAi => Some("https://api.openai.com/v1"),
            Preset::Gemini => Some("https://generativelanguage.googleapis.com/v1beta/openai"),
            Preset::Groq => Some("https://api.groq.com/openai/v1"),
            Preset::Ollama => Some("http://127.0.0.1:11434/v1"),
            Preset::LmStudio => Some("http://127.0.0.1:1234/v1"),
            Preset::Custom => None,
        }
    }

    /// Default model. Ollama, LM Studio and custom have none: the user picks what they run.
    pub fn default_model(self) -> Option<&'static str> {
        match self {
            Preset::OpenRouter => Some(DEFAULT_OPENROUTER_MODEL),
            Preset::OpenAi => Some(DEFAULT_OPENAI_MODEL),
            Preset::Gemini => Some("gemini-2.5-flash"),
            Preset::Groq => Some("llama-3.3-70b-versatile"),
            _ => None,
        }
    }

    /// Runs on the user's machine and needs no key.
    pub fn is_local(self) -> bool {
        matches!(self, Preset::Ollama | Preset::LmStudio)
    }
}

/// The OpenAI preset's default model, as `DEFAULT_MODELS.openai` in `@clipy/config`.
pub const DEFAULT_OPENAI_MODEL: &str = "gpt-6-luna";

/// OpenAI models that OpenAI shuts down (14 January 2027 for the GPT-4o and
/// GPT-4.1 families, earlier for `gpt-4o-2024-05-13`), with their dated
/// snapshots. A setting saved with one of them keeps working: on OpenAI's own
/// endpoint it is sent as `DEFAULT_OPENAI_MODEL`, OpenAI's named replacement.
/// Same list as `RETIRED_OPENAI_MODELS` in `@clipy/config`.
pub const RETIRED_OPENAI_MODELS: &[&str] = &[
    "gpt-4o",
    "gpt-4o-2024-05-13",
    "gpt-4o-2024-08-06",
    "gpt-4o-2024-11-20",
    "gpt-4o-mini",
    "gpt-4o-mini-2024-07-18",
    "gpt-4.1",
    "gpt-4.1-2025-04-14",
    "gpt-4.1-mini",
    "gpt-4.1-mini-2025-04-14",
];

/// The model to send for a saved OpenAI model name: a retired one becomes
/// `DEFAULT_OPENAI_MODEL`, anything else is kept.
pub fn current_openai_model(model: &str) -> &str {
    let lower = model.to_ascii_lowercase();
    if RETIRED_OPENAI_MODELS.contains(&lower.as_str()) {
        DEFAULT_OPENAI_MODEL
    } else {
        model
    }
}

/// A provider setting that cannot work. The message is for the user and never contains the key.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ConfigError(pub String);

/// Where spoken cues come from.
#[derive(Clone)]
pub struct ProviderConfig {
    /// Base URL up to and including `/v1`; `/chat/completions` is appended.
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    /// Extra headers, e.g. OpenRouter's `HTTP-Referer` and `X-Title`. They
    /// are added last and replace a default of the same name.
    pub headers: Vec<(String, String)>,
    /// Time allowed for one attempt, including reading the answer.
    pub attempt_timeout: Duration,
    /// Waits before the second and third attempts.
    pub retry_delays: Vec<Duration>,
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("model", &self.model)
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(k, _)| k.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("attempt_timeout", &self.attempt_timeout)
            .field("retry_delays", &self.retry_delays)
            .finish()
    }
}

impl ProviderConfig {
    /// A provider with the default timeout and retries and no key.
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        ProviderConfig {
            base_url: base_url.into(),
            api_key: None,
            model: model.into(),
            headers: Vec::new(),
            attempt_timeout: ATTEMPT_TIMEOUT,
            retry_delays: RETRY_DELAYS.to_vec(),
        }
    }

    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    /// The provider for a preset, as `presetProvider` in `@clipy/config` builds
    /// it. `base_url` replaces the preset's URL and is required for custom.
    /// Fails when something the preset needs is missing: a key for the hosted
    /// presets, a model name for Ollama, LM Studio and custom.
    pub fn from_preset(
        preset: Preset,
        api_key: Option<&str>,
        model: Option<&str>,
        base_url: Option<&str>,
    ) -> Result<Self, ConfigError> {
        let name = preset.name();
        let nonempty = |v: Option<&str>| {
            v.map(js::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let url = nonempty(base_url).or_else(|| preset.base_url().map(str::to_string)).ok_or_else(|| {
            ConfigError(format!("{name} needs a base URL. Set CLIPY_MODEL_BASE_URL or \"model.baseUrl\" in the config file."))
        })?;
        if !is_http_url(&url) {
            return Err(ConfigError(
                "The model base URL must be an http:// or https:// URL.".into(),
            ));
        }
        let key = nonempty(api_key);
        if key.is_none() && preset != Preset::Custom && !preset.is_local() {
            return Err(ConfigError(format!(
                "{name} needs an API key. Set CLIPY_MODEL_API_KEY or \"model.apiKey\" in the config file."
            )));
        }
        let chosen = nonempty(model).or_else(|| preset.default_model().map(str::to_string)).ok_or_else(|| {
            ConfigError(format!(
                "{name} needs a model name, for example the name of a model you have pulled or loaded. Set CLIPY_MODEL or \"model.model\" in the config file."
            ))
        })?;
        // A retired OpenAI model saved in settings would fail once OpenAI shuts
        // it down. Only on OpenAI's own endpoint: a base URL that replaces it
        // (a proxy, Azure) may still serve that name.
        let chosen =
            if preset == Preset::OpenAi && preset.base_url() == Some(url.trim_end_matches('/')) {
                current_openai_model(&chosen).to_string()
            } else {
                chosen
            };
        let mut config = ProviderConfig::new(url, chosen);
        config.api_key = key;
        if preset == Preset::OpenRouter {
            config.headers = vec![
                ("HTTP-Referer".into(), "https://clipy.online".into()),
                ("X-Title".into(), "Clipy".into()),
            ];
        }
        Ok(config)
    }

    /// The host spoken cues are sent to, for the AREC's disclosure line.
    pub fn host(&self) -> Option<String> {
        reqwest::Url::parse(&self.base_url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
    }
}

fn is_http_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|u| u.scheme() == "http" || u.scheme() == "https")
}

/// Why spoken cues could not be planned. Safe to log: no key, no transcript,
/// no provider body.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PlannerError {
    #[error(transparent)]
    InvalidInput(#[from] InputError),
    #[error("model provider settings are unusable: {0}")]
    InvalidConfig(String),
    #[error("model provider returned HTTP {status}")]
    Http { status: u16, transient: bool },
    #[error("model provider answered with a redirect (HTTP {status}); redirects are not followed")]
    Redirect { status: u16 },
    #[error("model provider returned no completion")]
    EmptyCompletion { status: u16 },
    #[error("model provider JSON parse failed")]
    Unparseable { status: u16 },
    #[error("model provider answer was too large")]
    TooLarge { status: u16 },
    #[error("model provider returned invalid moments")]
    InvalidOutput { issues: Vec<String> },
    #[error("model provider did not answer in time")]
    Timeout,
    #[error("could not reach the model provider ({code})")]
    Network { code: &'static str },
}

impl PlannerError {
    /// Might the same request succeed shortly? (`isTransientPlannerError`)
    pub fn is_transient(&self) -> bool {
        match self {
            PlannerError::Http { status, transient } => *transient && *status != 402,
            PlannerError::EmptyCompletion { status } | PlannerError::Unparseable { status } => {
                *status != 402
            }
            PlannerError::Timeout | PlannerError::Network { .. } => true,
            _ => false,
        }
    }

    /// Worth another attempt: transient, or output that failed validation.
    fn is_retryable(&self) -> bool {
        self.is_transient() || matches!(self, PlannerError::InvalidOutput { .. })
    }

    /// What went wrong, safe to log (`describePlannerError`).
    pub fn describe(&self) -> Value {
        use serde_json::json;
        match self {
            PlannerError::Http { status, .. } | PlannerError::TooLarge { status } => {
                json!({"kind": "provider_error", "upstreamStatus": status, "transient": self.is_transient()})
            }
            PlannerError::EmptyCompletion { status } => {
                json!({"kind": "empty_completion", "upstreamStatus": status, "transient": true})
            }
            PlannerError::Unparseable { status } => {
                json!({"kind": "unparseable_json", "upstreamStatus": status, "transient": true})
            }
            PlannerError::Redirect { status } => {
                json!({"kind": "redirect", "upstreamStatus": status})
            }
            PlannerError::InvalidOutput { issues } => {
                json!({"kind": "invalid_output", "issues": issues.iter().take(5).collect::<Vec<_>>()})
            }
            PlannerError::Timeout => json!({"kind": "timeout"}),
            PlannerError::Network { code } => json!({"kind": "network", "code": code}),
            PlannerError::InvalidInput(_) => json!({"kind": "invalid_input"}),
            PlannerError::InvalidConfig(_) => json!({"kind": "config"}),
        }
    }
}

/// Plan with spoken moments from `config`, fused with the rules. Validates the
/// input first. When nothing was said the model is never asked and the plan
/// says `Planner::Rules`. A recording over seven and a half minutes is read in
/// parts, one request after another. On any error nothing is planned, so no
/// part of a recording is silently left without moments: the caller decides,
/// usually `plan_rules`.
pub async fn plan_with_provider(
    input: &Input,
    config: &ProviderConfig,
) -> Result<Plan, PlannerError> {
    input.validate()?;
    let evidence = evidence::build(input);
    let index = Index::build(&input.transcript, &evidence, input.duration_ms as f64);
    let (cues, planner) = match index {
        Some(index) => (spoken_cues(&index, config).await?, Planner::RulesAndModel),
        None => (Vec::new(), Planner::Rules),
    };
    Ok(Plan {
        moments: plan::project(input, &evidence, &cues),
        planner,
    })
}

/// How a request is sent. Both start off and are switched on, each at most
/// once, by a 400 that asks for them (see `BadRequest`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RequestForm {
    /// The form OpenAI's reasoning models accept: `max_completion_tokens`
    /// instead of `max_tokens`, and no temperature (they take only the default).
    reasoning: bool,
    /// `response_format` as a `json_schema` for any JSON object instead of
    /// `json_object`, which LM Studio refuses.
    object_schema: bool,
}

/// What one chat completions request asks for.
#[derive(Clone, Copy, Debug)]
struct Ask<'a> {
    system: &'a str,
    content: &'a str,
    /// Ask for a JSON object (`response_format`); otherwise plain text.
    json: bool,
    max_tokens: u32,
}

impl<'a> Ask<'a> {
    fn moments(system: &'a str, content: &'a str) -> Self {
        Self {
            system,
            content,
            json: true,
            max_tokens: 4096,
        }
    }
}

/// The chat completions request.
fn request_body_for(model: &str, ask: &Ask, form: RequestForm) -> String {
    let content = ask.content;
    let message = |role: &str, text: &str| {
        Json::obj()
            .with("role", Json::Str(role.into()))
            .with("content", Json::Str(text.into()))
    };
    let format = if form.object_schema {
        let schema = Json::obj()
            .with("name", Json::Str("json_object".into()))
            .with(
                "schema",
                Json::obj().with("type", Json::Str("object".into())),
            );
        Json::obj()
            .with("type", Json::Str("json_schema".into()))
            .with("json_schema", schema)
    } else {
        Json::obj().with("type", Json::Str("json_object".into()))
    };
    let body = Json::obj().with("model", Json::Str(model.into())).with(
        "messages",
        Json::Arr(vec![
            message("system", ask.system),
            message("user", content),
        ]),
    );
    let tokens = Json::Num(f64::from(ask.max_tokens));
    let body = if form.reasoning {
        body.with("max_completion_tokens", tokens)
    } else {
        body.with("temperature", Json::Num(0.0))
            .with("max_tokens", tokens)
    };
    if ask.json {
        body.with("response_format", format).to_json_string()
    } else {
        body.to_json_string()
    }
}

fn headers(config: &ProviderConfig) -> Result<HeaderMap, PlannerError> {
    let mut map = HeaderMap::new();
    map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Some(key) = config.api_key.as_deref().filter(|k| !k.is_empty()) {
        let mut value = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
            PlannerError::InvalidConfig(
                "the API key contains characters a header cannot carry".into(),
            )
        })?;
        value.set_sensitive(true);
        map.insert(AUTHORIZATION, value);
    }
    for (name, value) in &config.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| PlannerError::InvalidConfig("a header name is invalid".into()))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| PlannerError::InvalidConfig("a header value is invalid".into()))?;
        map.insert(name, value);
    }
    Ok(map)
}

/// Ask about every part of the recording and put the answers on its clock.
async fn spoken_cues(index: &Index, config: &ProviderConfig) -> Result<Vec<Cue>, PlannerError> {
    let mut asker = Asker::new(config)?;
    let mut answers: Vec<(Window, Vec<AnswerMoment>)> = Vec::new();
    for window in index.windows() {
        let content = index.content(window);
        match asker.ask(index.system(), &content).await {
            Ok(moments) => answers.push((window, moments)),
            // An answer cut off at the token limit does not parse: half the
            // part may fit.
            Err(error @ PlannerError::Unparseable { .. }) => {
                let Some(halves) = window.halves() else {
                    return Err(error);
                };
                for half in halves {
                    let content = index.content(half);
                    answers.push((half, asker.ask(index.system(), &content).await?));
                }
            }
            Err(error) => return Err(error),
        }
    }
    let moments = index.place_all(&answers);
    // A window can only name lines it was shown, so what a later one takes back
    // from an earlier one takes one more request. An answer that cannot be used
    // leaves the retraction unlinked: it is still a moment saying what now holds.
    let links = match index.retraction_content(&moments) {
        None => Vec::new(),
        Some(content) => match asker.ask(index::RETRACTION_SYSTEM_PROMPT, &content).await {
            Ok(answer) => moments.read_links(&answer),
            Err(PlannerError::Unparseable { .. } | PlannerError::InvalidOutput { .. }) => {
                Vec::new()
            }
            Err(error) => return Err(error),
        },
    };
    Ok(moments.into_cues(&links, SPOKEN_MOMENTS_MAX))
}

/// The connection every request of one plan shares.
struct Asker<'a> {
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    config: &'a ProviderConfig,
    /// Learned from the first 400 that asks for it, and kept for later requests.
    form: RequestForm,
}

impl<'a> Asker<'a> {
    fn new(config: &'a ProviderConfig) -> Result<Self, PlannerError> {
        if !is_http_url(&config.base_url) {
            return Err(PlannerError::InvalidConfig(
                "the base URL must be an http:// or https:// URL".into(),
            ));
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| PlannerError::InvalidConfig("could not start an HTTP client".into()))?;
        Ok(Self {
            client,
            url: format!("{}/chat/completions", config.base_url.trim_end_matches('/')),
            headers: headers(config)?,
            config,
            form: RequestForm::default(),
        })
    }

    /// The moments in the model's answer to one question, with the retries.
    async fn ask(
        &mut self,
        system: &str,
        content: &str,
    ) -> Result<Vec<AnswerMoment>, PlannerError> {
        let ask = Ask::moments(system, content);
        let mut attempt = 1;
        loop {
            let sent = one_attempt(
                &self.client,
                &self.url,
                &self.headers,
                self.config,
                &ask,
                &mut self.form,
            )
            .await;
            let error = match sent.and_then(|(text, status)| read_moments(&text, status)) {
                Ok(moments) => return Ok(moments),
                Err(error) => error,
            };
            if attempt >= ATTEMPTS || !error.is_retryable() {
                return Err(error);
            }
            let delay = self
                .config
                .retry_delays
                .get(attempt as usize - 1)
                .copied()
                .unwrap_or_default();
            sleep(delay).await;
            attempt += 1;
        }
    }
}

fn read_moments(text: &str, status: u16) -> Result<Vec<AnswerMoment>, PlannerError> {
    let value: Value = serde_json::from_str(strip_code_fence(text))
        .map_err(|_| PlannerError::Unparseable { status })?;
    index::read_answer(&value).map_err(|issue| PlannerError::InvalidOutput {
        issues: vec![issue.into()],
    })
}

fn network_error(e: &reqwest::Error) -> PlannerError {
    if e.is_timeout() {
        return PlannerError::Timeout;
    }
    let code = if e.is_connect() {
        "connect"
    } else if e.is_body() {
        "body"
    } else if e.is_decode() {
        "decode"
    } else if e.is_request() {
        "request"
    } else {
        "other"
    };
    PlannerError::Network { code }
}

async fn one_attempt(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    config: &ProviderConfig,
    ask: &Ask<'_>,
    form: &mut RequestForm,
) -> Result<(String, u16), PlannerError> {
    let send = |form, timeout| {
        client
            .post(url)
            .headers(headers.clone())
            .timeout(timeout)
            .body(request_body_for(&config.model, ask, form))
            .send()
    };
    let started = Instant::now();
    let mut response = send(*form, config.attempt_timeout)
        .await
        .map_err(|e| network_error(&e))?;
    // A 400 can ask for the request in another form: send it again in that
    // form at once, within this attempt's time and without using up an
    // attempt. Each change is made once, so this ends.
    while response.status() == 400 {
        let next = match classify_bad_request(&mut response).await? {
            BadRequest::SamplingParams if !form.reasoning => RequestForm {
                reasoning: true,
                ..*form
            },
            BadRequest::ObjectSchema if !form.object_schema => RequestForm {
                object_schema: true,
                ..*form
            },
            _ => break,
        };
        *form = next;
        let remaining = config
            .attempt_timeout
            .checked_sub(started.elapsed())
            .ok_or(PlannerError::Timeout)?;
        response = send(*form, remaining)
            .await
            .map_err(|e| network_error(&e))?;
    }
    let status = response.status().as_u16();
    if (300..400).contains(&status) {
        return Err(PlannerError::Redirect { status });
    }
    if !response.status().is_success() {
        // The body can echo the transcript, so it is not included in the error.
        return Err(PlannerError::Http {
            status,
            transient: status == 408 || status == 429 || status >= 500,
        });
    }
    let bytes = read_capped(&mut response, MAX_COMPLETION_BYTES).await?;
    let text = String::from_utf8_lossy(&bytes);
    let completion: Value =
        serde_json::from_str(&text).map_err(|_| PlannerError::Unparseable { status })?;
    let content = &completion["choices"][0]["message"]["content"];
    let text = match content {
        Value::String(s) if !s.is_empty() => s.as_str(),
        Value::Null | Value::Bool(false) => return Err(PlannerError::EmptyCompletion { status }),
        Value::String(_) => return Err(PlannerError::EmptyCompletion { status }),
        Value::Number(n) if n.as_f64() == Some(0.0) => {
            return Err(PlannerError::EmptyCompletion { status })
        }
        _ => return Err(PlannerError::Unparseable { status }),
    };
    Ok((text.to_string(), status))
}

/// Largest plain-text answer kept from [`complete_text`].
pub const MAX_TEXT_ANSWER_CHARS: usize = 200_000;

/// A plain-text answer to one system and user message, with the same client
/// rules as the moment planner: no redirects, the key only in a sensitive
/// header, nothing read from an error body, retries on a blip, and the
/// request re-sent in the form a 400 asks for. Reasoning a model opens its
/// answer with (`<think>`) is removed. Used for meeting notes.
pub async fn complete_text(
    config: &ProviderConfig,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<String, PlannerError> {
    if !is_http_url(&config.base_url) {
        return Err(PlannerError::InvalidConfig(
            "the base URL must be an http:// or https:// URL".into(),
        ));
    }
    let url = format!("{}/chat/completions", config.base_url.trim_end_matches('/'));
    let headers = headers(config)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| PlannerError::InvalidConfig("could not start an HTTP client".into()))?;
    let ask = Ask {
        system,
        content: user,
        json: false,
        max_tokens,
    };
    let mut attempt = 1;
    let mut form = RequestForm::default();
    loop {
        let result = one_attempt(&client, &url, &headers, config, &ask, &mut form)
            .await
            .and_then(|(text, status)| {
                let answer = after_reasoning(&text).trim();
                if answer.is_empty() {
                    Err(PlannerError::EmptyCompletion { status })
                } else {
                    Ok(answer.chars().take(MAX_TEXT_ANSWER_CHARS).collect())
                }
            });
        match result {
            Ok(text) => return Ok(text),
            Err(error) => {
                if attempt >= ATTEMPTS || !error.is_retryable() {
                    return Err(error);
                }
                let delay = config
                    .retry_delays
                    .get(attempt as usize - 1)
                    .copied()
                    .unwrap_or_default();
                sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

/// Largest 400 body read to classify it.
const MAX_ERROR_BYTES: usize = 4096;

/// What a 400 asks to change in the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BadRequest {
    /// It names `max_tokens` or `temperature`: OpenAI's reasoning models (the
    /// o-series and GPT-5) refuse both, and which models those are is only
    /// known from the answer.
    SamplingParams,
    /// It names `response_format` and offers `json_schema`, as LM Studio does.
    ObjectSchema,
    Other,
}

/// Reads a 400's error to tell what it asks for. Only the error's `param`
/// and `message` are looked at, and nothing from the body is kept.
async fn classify_bad_request(
    response: &mut reqwest::Response,
) -> Result<BadRequest, PlannerError> {
    let bytes = match read_capped(response, MAX_ERROR_BYTES).await {
        Ok(bytes) => bytes,
        Err(PlannerError::Timeout) => return Err(PlannerError::Timeout),
        Err(_) => return Ok(BadRequest::Other),
    };
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let error = &body["error"];
    let message = error
        .as_str()
        .or_else(|| error["message"].as_str())
        .unwrap_or("");
    if message.contains("response_format") && message.contains("json_schema") {
        return Ok(BadRequest::ObjectSchema);
    }
    let names_sampling_params =
        [error["param"].as_str().unwrap_or(""), message]
            .iter()
            .any(|text| {
                text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .any(|word| word == "max_tokens" || word == "temperature")
            });
    Ok(if names_sampling_params {
        BadRequest::SamplingParams
    } else {
        BadRequest::Other
    })
}

async fn read_capped(
    response: &mut reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, PlannerError> {
    let status = response.status().as_u16();
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(PlannerError::TooLarge { status });
    }
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| network_error(&e))? {
        if bytes.len() + chunk.len() > limit {
            return Err(PlannerError::TooLarge { status });
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// The answer after any `<think>` reasoning it opens with, or the text itself
/// when there is none. Reasoning that never ends leaves no answer, so a draft
/// in it is not read as one.
fn after_reasoning(text: &str) -> &str {
    let mut answer = text;
    while let Some(reasoning) = answer
        .trim_start_matches(js::is_space)
        .strip_prefix("<think>")
    {
        answer = reasoning
            .split_once("</think>")
            .map_or("", |(_, rest)| rest);
    }
    answer
}

/// The JSON inside a ```json fence, or the text itself, after any `<think>`
/// reasoning the answer opens with (`stripCodeFence`):
/// - the whole answer is one fence: its inside;
/// - the answer starts with `{` or `[`: plain JSON, unchanged (even when a
///   string in it holds backticks);
/// - prose around a fence, as local models often answer ("Here are the
///   moments:" and then a ```json block): the inside of the first fence,
///   which ends at the first run of three or more backticks that ends a line,
///   or else at the next ```.
///
/// Both implementations are tested against tests/code-fences.json.
fn strip_code_fence(answer: &str) -> &str {
    let text = after_reasoning(answer);
    if let Some(inner) = whole_fence(text) {
        return inner;
    }
    if text
        .trim_start_matches(js::is_space)
        .starts_with(['{', '['])
    {
        return text;
    }
    first_fence(text).unwrap_or(text)
}

/// What follows an opening fence: an optional `json` tag (any case), then spaces.
fn after_opening_fence(rest: &str) -> &str {
    let rest = match rest.get(..4) {
        Some(tag) if tag.eq_ignore_ascii_case("json") => &rest[4..],
        _ => rest,
    };
    rest.trim_start_matches(js::is_space)
}

/// `/^\s*```(?:json)?\s*([\s\S]*?)\s*`{3,}\s*$/i`: a fence around the whole
/// answer, closed by three or more backticks.
fn whole_fence(text: &str) -> Option<&str> {
    let rest = text.trim_start_matches(js::is_space).strip_prefix("```")?;
    let rest = after_opening_fence(rest).trim_end_matches(js::is_space);
    let inner = rest.trim_end_matches('`');
    if rest.len() - inner.len() < 3 {
        return None;
    }
    Some(inner.trim_end_matches(js::is_space))
}

/// The first fence anywhere in the answer:
/// `/```(?:json)?\s*([\s\S]*?)\s*`{3,}[^\S\n]*(?:\n|$)/i`, closed by the first
/// run of three or more backticks that ends a line, or else
/// `/```(?:json)?\s*([\s\S]*?)\s*```/i`, closed by the next ```. JSON keeps
/// newlines out of its strings, so backticks inside a string never end a line
/// and never close the fence early.
fn first_fence(text: &str) -> Option<&str> {
    let open = text.find("```")?;
    let rest = after_opening_fence(&text[open + 3..]);
    let bytes = rest.as_bytes();
    // Each whole run of three or more backticks, as (start, end).
    let mut runs = (0..bytes.len())
        .filter(|&at| bytes[at] == b'`' && (at == 0 || bytes[at - 1] != b'`'))
        .map(|start| {
            let len = bytes[start..].iter().take_while(|&&b| b == b'`').count();
            (start, start + len)
        })
        .filter(|&(start, end)| end - start >= 3);
    let ends_line = |end: usize| {
        let mut after = rest[end..]
            .chars()
            .skip_while(|&c| c != '\n' && js::is_space(c));
        matches!(after.next(), None | Some('\n'))
    };
    let close = runs
        .find(|&(_, end)| ends_line(end))
        .map(|(start, _)| start)
        .or_else(|| rest.find("```"))?;
    Some(rest[..close].trim_end_matches(js::is_space))
}

/// A timer that needs no async runtime of its own: one short-lived thread
/// sleeps and wakes the task. Used only for the two retry waits.
fn sleep(duration: Duration) -> Sleep {
    Sleep {
        duration,
        state: None,
    }
}

/// Whether the wait is over, and the task to wake when it is.
type SleepState = (bool, Option<Waker>);

struct Sleep {
    duration: Duration,
    state: Option<Arc<Mutex<SleepState>>>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.duration.is_zero() {
            return Poll::Ready(());
        }
        if let Some(state) = &self.state {
            let mut guard = state.lock().unwrap_or_else(|p| p.into_inner());
            if guard.0 {
                return Poll::Ready(());
            }
            guard.1 = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let state = Arc::new(Mutex::new((false, Some(cx.waker().clone()))));
        let shared = Arc::clone(&state);
        let duration = self.duration;
        let spawned = std::thread::Builder::new()
            .name("clipy-moments-retry".into())
            .spawn(move || {
                std::thread::sleep(duration);
                let mut guard = shared.lock().unwrap_or_else(|p| p.into_inner());
                guard.0 = true;
                if let Some(waker) = guard.1.take() {
                    waker.wake();
                }
            });
        if spawned.is_err() {
            // No thread to wait on: retry at once rather than never.
            return Poll::Ready(());
        }
        self.state = Some(state);
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases `stripCodeFence` in packages/moments is tested against too
    /// (packages/moments/test/codeFence.test.ts reads the same file).
    #[test]
    fn fences_are_stripped_like_the_typescript_regex() {
        let cases: Value = serde_json::from_str(include_str!("../tests/code-fences.json")).unwrap();
        let cases = cases.as_array().unwrap();
        assert!(
            cases.len() >= 20,
            "expected the shared cases, found {}",
            cases.len()
        );
        for case in cases {
            let name = case["case"].as_str().unwrap();
            let answer = case["answer"].as_str().unwrap();
            let json = case["json"].as_str().unwrap();
            assert_eq!(strip_code_fence(answer), json, "{name}");
        }
    }

    #[test]
    fn presets_mirror_the_config_package() {
        let or = ProviderConfig::from_preset(Preset::OpenRouter, Some(" k "), None, None).unwrap();
        assert_eq!(or.base_url, "https://openrouter.ai/api/v1");
        assert_eq!(or.model, DEFAULT_OPENROUTER_MODEL);
        assert_eq!(or.api_key.as_deref(), Some("k"));
        assert_eq!(
            or.headers,
            vec![
                (
                    "HTTP-Referer".to_string(),
                    "https://clipy.online".to_string()
                ),
                ("X-Title".to_string(), "Clipy".to_string())
            ]
        );
        assert!(
            ProviderConfig::from_preset(Preset::OpenAi, None, None, None)
                .unwrap_err()
                .0
                .contains("needs an API key")
        );
        assert!(
            ProviderConfig::from_preset(Preset::Ollama, None, None, None)
                .unwrap_err()
                .0
                .contains("needs a model name")
        );
        let ollama =
            ProviderConfig::from_preset(Preset::Ollama, None, Some("llama3"), None).unwrap();
        assert_eq!(ollama.base_url, "http://127.0.0.1:11434/v1");
        assert!(ollama.api_key.is_none() && ollama.headers.is_empty());
        assert!(
            ProviderConfig::from_preset(Preset::Custom, None, Some("m"), None)
                .unwrap_err()
                .0
                .contains("needs a base URL")
        );
        assert!(
            ProviderConfig::from_preset(Preset::Custom, None, Some("m"), Some("ftp://x"))
                .unwrap_err()
                .0
                .contains("http://")
        );
        assert_eq!(
            ProviderConfig::from_preset(Preset::Gemini, Some("k"), None, None)
                .unwrap()
                .model,
            "gemini-2.5-flash"
        );
        assert_eq!(
            ProviderConfig::from_preset(Preset::Groq, Some("k"), None, None)
                .unwrap()
                .model,
            "llama-3.3-70b-versatile"
        );
        assert_eq!(
            ProviderConfig::from_preset(Preset::OpenAi, Some("k"), None, None)
                .unwrap()
                .model,
            "gpt-6-luna"
        );
        assert_eq!(Preset::from_id("lmstudio").unwrap(), Preset::LmStudio);
        assert!(Preset::from_id("nope").is_err());
    }

    #[test]
    fn a_saved_retired_openai_model_keeps_working() {
        let model = |m: &str, url: Option<&str>| {
            ProviderConfig::from_preset(Preset::OpenAi, Some("k"), Some(m), url)
                .unwrap()
                .model
        };
        for retired in [
            "gpt-4.1-mini",
            "gpt-4.1",
            "GPT-4o-mini",
            " gpt-4o ",
            "gpt-4.1-mini-2025-04-14",
            "gpt-4o-2024-11-20",
        ] {
            assert_eq!(model(retired, None), "gpt-6-luna", "{retired}");
        }
        assert_eq!(
            model("gpt-4.1-mini", Some("https://api.openai.com/v1/")),
            "gpt-6-luna"
        );
        // Current models and look-alikes are left alone.
        assert_eq!(model("gpt-5.6-sol", None), "gpt-5.6-sol");
        assert_eq!(model("gpt-4o-transcribe", None), "gpt-4o-transcribe");
        assert_eq!(model("gpt-4.1-mini-custom", None), "gpt-4.1-mini-custom");
        // Another endpoint may still serve the old name.
        assert_eq!(
            model("gpt-4.1-mini", Some("https://proxy.example/v1")),
            "gpt-4.1-mini"
        );
        // Other presets never rewrite a name.
        assert_eq!(
            ProviderConfig::from_preset(Preset::OpenRouter, Some("k"), Some("gpt-4.1-mini"), None)
                .unwrap()
                .model,
            "gpt-4.1-mini"
        );
    }

    #[test]
    fn debug_output_never_shows_the_key() {
        let config =
            ProviderConfig::new("https://example.test/v1", "m").with_api_key("sk-secret-value");
        assert!(!format!("{config:?}").contains("sk-secret-value"));
    }
}
