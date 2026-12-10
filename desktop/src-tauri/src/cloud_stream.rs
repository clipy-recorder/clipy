//! Dictation streamed to Clipy cloud while the Dictate key is held (Mac,
//! Windows and the official Linux app).
//!
//! With "Transcribe with" set to Clipy cloud, a batch request only starts
//! once the key is let go, and Deepgram's pre-recorded API takes about 2 s for
//! an 8 s dictation (measured 2026-12-07, through Clipy and direct alike). A
//! live stream hears the words while they are spoken, so at the release only
//! the last ones are left: 0.3 to 0.45 s in the same test.
//!
//! At key-down `start` asks Clipy for a short-lived Deepgram token
//! (`/api/stt/v1/token`, the server key never reaches the app) and opens
//! Deepgram's live endpoint with it. The token answer carries the stream URL
//! (`listen.url`: model, language, dictionary words and privacy options,
//! chosen on the server in `lib/stt/streamConfig.ts`), so those change
//! without an app release; an older server's answer has none and the app
//! builds the URL itself (`listen_url`). The capture thread (`dictation.rs`)
//! sends the same 16 kHz audio it keeps for the local model through a `Feed`;
//! audio that arrives before the socket is open waits in the channel. When
//! the capture ends its `Feed` is dropped, which sends Finalize, and `heard`
//! returns the words once Deepgram answers for it. Any failure leaves the
//! local words (`talk.rs`). The seconds sent are reported to Clipy afterwards
//! (`/api/stt/v1/usage`) so they count against the monthly allowance.
//!
//! Only Clipy cloud streams; a provider with the user's own key keeps the
//! batch request (`CloudDictation` in `talk.rs`). On Windows and Linux the
//! capture is `mod win` in `dictation.rs`; Clipy Local never streams (it has
//! no Clipy cloud choice, so `start` returns `None`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tauri::AppHandle;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, http::HeaderValue, Message};

use crate::dictation::PCM_RATE;

const DEEPGRAM_LISTEN: &str = "wss://api.deepgram.com/v1/listen";
/// Clipy's proxy caps keyterms at 50 of at most 100 characters; the stream
/// keeps the same limits.
const MAX_KEYTERMS: usize = 50;
const MAX_KEYTERM_CHARS: usize = 100;
/// Deepgram refuses a whole stream whose keyterms pass 500 tokens; an
/// estimate with room to spare, the same rule as the server's.
const KEYTERM_TOKEN_BUDGET: usize = 450;
/// "Not measured" in the usage report's timing counters.
const UNSET: u64 = u64::MAX;
/// Token request and socket opening, each.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the paste waits after the release for the stream's last words.
/// A stream answers in well under a second; past this the local words paste.
const FINAL_WAIT: Duration = Duration::from_millis(2_500);

/// The capture thread's end of the stream.
pub(crate) struct Feed(mpsc::UnboundedSender<Vec<f32>>);

impl Feed {
    pub(crate) fn send(&self, samples: &[f32]) {
        if !samples.is_empty() {
            let _ = self.0.send(samples.to_vec());
        }
    }
}

/// The paste's end of the stream. Dropping it stops the stream.
pub(crate) struct Stream {
    task: Option<tauri::async_runtime::JoinHandle<Result<Heard>>>,
    /// Opened by `allow` once the account check passed: no audio leaves the
    /// computer before that (it waits in the feed's channel).
    gate: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// How a stream ended, for the paste's fallback.
pub(crate) enum Outcome {
    /// The stream's words.
    Heard(crate::dictation::ModelHeard),
    /// It failed or heard nothing: the batch request may still work.
    Failed,
    /// No answer within `FINAL_WAIT`: the local words paste rather than wait
    /// for a batch request on top.
    Slow,
}

/// What the stream heard, in the segment shape the paste takes.
pub(crate) struct Heard {
    pub(crate) segments: Vec<Value>,
    pub(crate) language: Option<String>,
}

/// Opens a stream when "Transcribe with" is Clipy cloud and someone is signed
/// in; `None` otherwise. Never blocks: the token and the socket are fetched
/// on a task.
pub(crate) fn start(app: &AppHandle) -> Option<(Feed, Stream)> {
    let (bearer, base_url) = crate::local::clipy_cloud_credentials(app)?;
    let words = crate::transcription_dictionary::saved_prompt_words();
    let locale = system_locale();
    let language = stream_language(locale.as_deref());
    let (tx, rx) = mpsc::unbounded_channel();
    let (gate, allowed) = tokio::sync::oneshot::channel();
    let task = tauri::async_runtime::spawn(run(bearer, base_url, words, locale, language, allowed, rx));
    Some((
        Feed(tx),
        Stream {
            task: Some(task),
            gate: std::sync::Mutex::new(Some(gate)),
        },
    ))
}

/// The locale the stream listens in: the one Apple Speech uses on the Mac,
/// the user's locale on Windows (`en-US`) and Linux (`LANG` and friends).
#[cfg(target_os = "macos")]
fn system_locale() -> Option<String> {
    crate::local::apple_speech_locale()
}

#[cfg(not(target_os = "macos"))]
fn system_locale() -> Option<String> {
    crate::local::system_language()
}

impl Stream {
    /// The account check passed: the stream may connect and send the audio
    /// held so far. Never blocks.
    pub(crate) fn allow(&self) {
        if let Some(gate) = self.gate.lock().ok().and_then(|mut gate| gate.take()) {
            let _ = gate.send(());
        }
    }

    /// The stream's words, once the capture has ended (its `Feed` dropped).
    pub(crate) async fn heard(mut self) -> Outcome {
        let started = Instant::now();
        let Some(task) = self.task.as_mut() else {
            return Outcome::Failed;
        };
        let heard = match tokio::time::timeout(FINAL_WAIT, task).await {
            Err(_) => {
                // Dropping `self` stops the stream.
                tracing::warn!("streamed dictation too slow, using this computer's words");
                return Outcome::Slow;
            }
            Ok(Err(error)) => {
                tracing::warn!("streamed dictation task failed: {error}");
                return Outcome::Failed;
            }
            Ok(Ok(Err(error))) => {
                tracing::warn!("streamed dictation failed: {error:#}");
                return Outcome::Failed;
            }
            Ok(Ok(Ok(heard))) => heard,
        };
        self.task = None;
        // Counts and milliseconds only, never words.
        tracing::info!(
            segments = heard.segments.len(),
            release_to_words_ms = started.elapsed().as_millis() as u64,
            "streamed dictation transcript"
        );
        if heard.segments.is_empty() {
            return Outcome::Failed;
        }
        Outcome::Heard(crate::dictation::ModelHeard::Heard {
            segments: heard.segments,
            language: heard.language,
        })
    }

    /// Stops the stream (Esc, an accidental tap): nothing is transcribed.
    pub(crate) fn abort(self) {
        drop(self);
    }
}

/// The HTTP client every streamed take shares. Each request sets its own
/// timeout. A client that failed to build is tried again next time.
fn shared_client() -> Result<reqwest::Client> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let client = reqwest::Client::builder().build()?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

async fn run(
    bearer: String,
    base_url: String,
    words: Vec<String>,
    locale: Option<String>,
    language: &'static str,
    allowed: tokio::sync::oneshot::Receiver<()>,
    mut audio: mpsc::UnboundedReceiver<Vec<f32>>,
) -> Result<Heard> {
    // One client for every take, so the token request reuses the connection
    // the last take opened instead of a new TLS handshake on the key press.
    let http = shared_client().context("streaming client")?;
    // Reports what reached Deepgram when this task ends in any way,
    // including an abort (Esc, a slow answer dropped by `heard`).
    let usage = UsageReport {
        http: http.clone(),
        base_url: base_url.clone(),
        bearer: bearer.clone(),
        sent_samples: Arc::new(AtomicU64::new(0)),
        token_ms: Arc::new(AtomicU64::new(UNSET)),
        open_ms: Arc::new(AtomicU64::new(UNSET)),
    };
    let sent_samples = usage.sent_samples.clone();
    let token_started = Instant::now();
    let grant: Value = http
        .post(format!("{}/api/stt/v1/token", base_url.trim_end_matches('/')))
        .timeout(CONNECT_TIMEOUT)
        .bearer_auth(&bearer)
        // The server picks Deepgram's language from these and adds the
        // account's dictionary; an older server ignores the body.
        .json(&token_request(locale.as_deref(), &words))
        .send()
        .await
        .context("streaming token request")?
        .error_for_status()
        .map_err(|error| anyhow!("streaming token refused: HTTP {}", error.status().map_or(0, |s| s.as_u16())))?
        .json()
        .await
        .context("streaming token answer")?;
    let token = grant["access_token"]
        .as_str()
        .ok_or_else(|| anyhow!("streaming token missing"))?;
    let model = grant["model"].as_str().unwrap_or("nova-3");
    usage.token_ms.store(token_started.elapsed().as_millis() as u64, Ordering::Relaxed);
    // Nothing is sent until the account check passes (`allow`); a refused
    // dictation aborts the task here.
    allowed.await.map_err(|_| anyhow!("dictation was not allowed"))?;

    // A second install (or one by another part of the app) is fine.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let url = server_listen_url(&grant).unwrap_or_else(|| listen_url(model, language, &words));
    let mut request = url
        .into_client_request()
        .context("streaming request")?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&format!("bearer, {token}")).context("streaming token header")?,
    );
    let open_started = Instant::now();
    let (socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(request))
        .await
        .map_err(|_| anyhow!("streaming connection timed out"))?
        .context("streaming connection")?;
    usage.open_ms.store(open_started.elapsed().as_millis() as u64, Ordering::Relaxed);
    let (mut write, mut read) = socket.split();

    let send = async {
        while let Some(samples) = audio.recv().await {
            write.send(Message::Binary(pcm_bytes(&samples).into())).await?;
            sent_samples.fetch_add(samples.len() as u64, Ordering::Relaxed);
        }
        // Finalize asks for the last words at once, but Deepgram does not
        // always acknowledge it when little audio is left; CloseStream then
        // flushes the rest and ends with Metadata, so `receive` always ends.
        if sent_samples.load(Ordering::Relaxed) > 0 {
            write.send(Message::Text(r#"{"type":"Finalize"}"#.into())).await?;
        }
        write.send(Message::Text(r#"{"type":"CloseStream"}"#.into())).await?;
        Ok::<_, anyhow::Error>(())
    };
    let receive = async {
        let mut finals = Vec::new();
        while let Some(message) = read.next().await {
            let Message::Text(text) = message? else { continue };
            let Ok(result) = serde_json::from_str::<Value>(text.as_str()) else { continue };
            if take_result(&result, &mut finals) {
                return Ok::<_, anyhow::Error>(finals);
            }
        }
        // CloseStream makes Deepgram flush every result before it closes the
        // socket, so a close is the end even without a Finalize answer. Its
        // Metadata can come before the last results, so it is not the end.
        Ok(finals)
    };
    let (sent, finals) = tokio::join!(send, receive);
    drop(usage);
    sent?;
    let finals = finals?;
    Ok(Heard {
        language: spoken_language(&finals),
        segments: finals.into_iter().map(|(segment, _)| segment).collect(),
    })
}

/// Reports the streamed seconds when dropped: at the end of `run`, or when
/// the task is aborted part way.
struct UsageReport {
    http: reqwest::Client,
    base_url: String,
    bearer: String,
    sent_samples: Arc<AtomicU64>,
    /// Milliseconds the token request and the socket opening took, or `UNSET`.
    token_ms: Arc<AtomicU64>,
    open_ms: Arc<AtomicU64>,
}

impl Drop for UsageReport {
    fn drop(&mut self) {
        let seconds = self.sent_samples.load(Ordering::Relaxed) as f64 / f64::from(PCM_RATE);
        let take = take_report(self.token_ms.load(Ordering::Relaxed), self.open_ms.load(Ordering::Relaxed));
        report_usage(
            self.http.clone(),
            std::mem::take(&mut self.base_url),
            std::mem::take(&mut self.bearer),
            seconds,
            take,
        );
    }
}

/// How the stream went, for Clipy's dictation timings
/// (`lib/stt/dictationTelemetry.ts`): milliseconds and kinds, never words.
fn take_report(token_ms: u64, open_ms: u64) -> Value {
    let mut take = json!({ "client": client_name(), "surface": "desktop", "prefetched": false });
    if token_ms != UNSET {
        take["tokenMs"] = json!(token_ms);
    }
    if open_ms != UNSET {
        take["openMs"] = json!(open_ms);
    }
    take
}

/// Tells Clipy how many seconds were streamed. Fire and forget: a failed
/// report must never hold or fail the paste.
fn report_usage(http: reqwest::Client, base_url: String, bearer: String, seconds: f64, take: Value) {
    if seconds <= 0.0 {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let sent = http
            .post(format!("{}/api/stt/v1/usage", base_url.trim_end_matches('/')))
            .timeout(CONNECT_TIMEOUT)
            .bearer_auth(&bearer)
            .json(&json!({ "seconds": seconds, "take": take }))
            .send()
            .await;
        if let Err(error) = sent.and_then(|response| response.error_for_status()) {
            tracing::warn!("streamed dictation usage not reported: {error}");
        }
    });
}

/// Which app is asking, for the token request and the stream's tag.
fn client_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

/// The token request: the computer's language as a BCP-47 tag (`en_US`
/// becomes `en-US`), the dictionary words and which app asks.
fn token_request(locale: Option<&str>, words: &[String]) -> Value {
    let languages: Vec<String> = locale
        .map(|l| l.trim().replace('_', "-"))
        .filter(|l| !l.is_empty())
        .into_iter()
        .collect();
    json!({ "languages": languages, "keyterms": keyterms(words), "client": client_name() })
}

/// The stream URL from the token answer, only when it is one of Deepgram's
/// own hosts over TLS: no other server is sent the audio.
fn server_listen_url(grant: &Value) -> Option<String> {
    let url = url::Url::parse(grant["listen"]["url"].as_str()?).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    (url.scheme() == "wss" && (host == "deepgram.com" || host.ends_with(".deepgram.com"))).then(|| url.into())
}

/// Deepgram's live endpoint for 16 kHz mono 16-bit audio, with the
/// dictionary words as keyterms. Only for an older server whose token answer
/// has no stream URL.
fn listen_url(model: &str, language: &str, words: &[String]) -> String {
    let mut url = url::Url::parse(DEEPGRAM_LISTEN).expect("constant URL");
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("model", model)
            .append_pair("encoding", "linear16")
            .append_pair("sample_rate", &PCM_RATE.to_string())
            .append_pair("channels", "1")
            .append_pair("language", language)
            .append_pair("smart_format", "true")
            .append_pair("punctuate", "true");
        // Spoken punctuation and "new line" as text; English only.
        if language.starts_with("en") {
            query.append_pair("dictation", "true");
        }
        // Deepgram keeps no audio for training and no usage copy of the words.
        query
            .append_pair("mip_opt_out", "true")
            .append_pair("redact_usage", "true")
            .append_pair("tag", &format!("clipy-dictation-{}", client_name()));
        for term in keyterms(words) {
            query.append_pair("keyterm", term);
        }
    }
    url.into()
}

/// The dictionary words Deepgram listens for: trimmed, no blanks or
/// duplicates, at most `MAX_KEYTERMS` of at most `MAX_KEYTERM_CHARS`, and
/// within `KEYTERM_TOKEN_BUDGET` estimated tokens. Earlier words win.
fn keyterms(words: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    let mut used = 0;
    for word in words {
        let term = word.trim();
        if term.is_empty()
            || term.chars().count() > MAX_KEYTERM_CHARS
            || out.iter().any(|seen| seen.to_lowercase() == term.to_lowercase())
        {
            continue;
        }
        let cost = keyterm_tokens(term);
        if used + cost > KEYTERM_TOKEN_BUDGET {
            continue;
        }
        used += cost;
        out.push(term);
        if out.len() == MAX_KEYTERMS {
            break;
        }
    }
    out
}

/// A cautious token estimate: about three Latin characters a token, one for
/// anything else, plus one.
fn keyterm_tokens(term: &str) -> usize {
    let (mut latin, mut other) = (0usize, 0usize);
    for c in term.chars() {
        let latin_like = c.is_ascii_alphanumeric()
            || matches!(c, '\u{AA}' | '\u{BA}' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2AF}')
            || matches!(c, '\u{1E00}'..='\u{1EFF}' | '\u{2C60}'..='\u{2C7F}' | '\u{A720}'..='\u{A7FF}')
            || c.is_whitespace()
            || "'.-&".contains(c);
        if latin_like {
            latin += 1;
        } else {
            other += 1;
        }
    }
    latin.div_ceil(3) + other + 1
}

/// English when the computer speaks English, else Deepgram's multilingual
/// mode (a live stream cannot detect the language). Not multilingual everywhere: in
/// that mode Deepgram dropped the dictionary names from a list of them
/// ("words like Codasera, bitcs, Vaibhav" came back "words like.") in three
/// runs of three on 2026-12-07, where English kept every one.
fn stream_language(locale: Option<&str>) -> &'static str {
    match locale.map(|l| l.to_ascii_lowercase()) {
        Some(l) if l == "en" || l.starts_with("en_") || l.starts_with("en-") => "en",
        _ => "multi",
    }
}

/// The language Deepgram heard: one shared by every final result, else
/// `None` (mixed or unknown). English filler removal needs it.
fn spoken_language(finals: &[(Value, Option<String>)]) -> Option<String> {
    let mut heard = finals.iter().filter_map(|(_, language)| language.as_deref());
    let first = heard.next()?;
    heard.all(|language| language == first).then(|| first.to_string())
}

/// Little-endian 16-bit PCM, as `encoding=linear16` expects.
fn pcm_bytes(samples: &[f32]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|&s| ((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes())
        .collect()
}

/// Adds a final result's words, and the language Deepgram reports for them,
/// to `finals`; true once Deepgram has answered for the Finalize sent at the
/// release.
fn take_result(result: &Value, finals: &mut Vec<(Value, Option<String>)>) -> bool {
    if result["type"] != "Results" || result["is_final"] != true {
        return false;
    }
    let text = result["channel"]["alternatives"][0]["transcript"]
        .as_str()
        .unwrap_or("")
        .trim();
    if !text.is_empty() {
        let start = result["start"].as_f64().unwrap_or(0.0);
        let duration = result["duration"].as_f64().unwrap_or(0.0);
        let alternative = &result["channel"]["alternatives"][0];
        let language = alternative["languages"][0]
            .as_str()
            .or_else(|| result["channel"]["detected_language"].as_str())
            .map(|l| l.split('-').next().unwrap_or(l).to_ascii_lowercase());
        finals.push((
            json!({
                "startMs": (start * 1000.0).round() as u64,
                "endMs": ((start + duration) * 1000.0).round() as u64,
                "text": text,
            }),
            language,
        ));
    }
    result["from_finalize"] == true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Streams a 16 kHz mono WAV through Clipy in real time. Needs a Clipy
    /// session token: `CLIPY_STREAM_TEST_BEARER=... CLIPY_STREAM_TEST_WAV=...
    /// cargo test --lib cloud_stream -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn streams_a_wav_through_clipy() {
        let bearer = std::env::var("CLIPY_STREAM_TEST_BEARER").expect("bearer");
        let wav = std::fs::read(std::env::var("CLIPY_STREAM_TEST_WAV").expect("wav")).unwrap();
        let samples: Vec<f32> = wav[44..]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / i16::MAX as f32)
            .collect();
        let (tx, rx) = mpsc::unbounded_channel();
        let words = vec!["Codasera".to_string(), "bitcs".into(), "vaibhav".into(), "nagmani".into()];
        let (gate, allowed) = tokio::sync::oneshot::channel();
        gate.send(()).unwrap();
        let task = tokio::spawn(run(bearer, "https://clipy.online".into(), words, Some("en-US".into()), "en", allowed, rx));
        for chunk in samples.chunks(1600) {
            tx.send(chunk.to_vec()).unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let released = Instant::now();
        drop(tx);
        let heard = task.await.unwrap().unwrap();
        let text: Vec<&str> = heard.segments.iter().filter_map(|s| s["text"].as_str()).collect();
        println!("after release: {} ms: {}", released.elapsed().as_millis(), text.join(" "));
        assert!(!heard.segments.is_empty());
    }

    #[test]
    fn url_carries_audio_format_language_and_keyterms() {
        let words = vec![" Codasera ".into(), "codasera".into(), "".into(), "bitcs".into()];
        let url = listen_url("nova-3", "en", &words);
        assert!(url.starts_with("wss://api.deepgram.com/v1/listen?model=nova-3&encoding=linear16&sample_rate=16000&channels=1&language=en"));
        assert!(url.ends_with("&keyterm=Codasera&keyterm=bitcs"), "{url}");
        // Deepgram keeps no audio for training and no usage copy of the words.
        assert!(url.contains("&dictation=true&mip_opt_out=true&redact_usage=true&tag=clipy-dictation-"), "{url}");
        assert!(!listen_url("nova-3", "multi", &[]).contains("dictation="));
    }

    #[test]
    fn keyterms_stay_within_deepgrams_token_limit() {
        let words: Vec<String> = (1..=50).map(|i| format!("Supercalifragilisticexpialidocious-{i}")).collect();
        let terms = keyterms(&words);
        assert!(terms.len() < 50);
        assert!(terms.iter().map(|t| keyterm_tokens(t)).sum::<usize>() <= KEYTERM_TOKEN_BUDGET);
        assert_eq!(terms[0], "Supercalifragilisticexpialidocious-1");
        assert_eq!(keyterm_tokens("東京都"), 4);
        assert_eq!(keyterm_tokens("Clipy"), 3);
    }

    #[test]
    fn only_a_deepgram_stream_url_from_the_server_is_used() {
        let grant = |url: &str| json!({ "listen": { "url": url } });
        assert_eq!(
            server_listen_url(&grant("wss://api.eu.deepgram.com/v1/listen?model=nova-3")).as_deref(),
            Some("wss://api.eu.deepgram.com/v1/listen?model=nova-3")
        );
        assert_eq!(server_listen_url(&grant("wss://evil.example.com/v1/listen")), None);
        assert_eq!(server_listen_url(&grant("wss://deepgram.com.evil.example/v1/listen")), None);
        assert_eq!(server_listen_url(&grant("ws://api.deepgram.com/v1/listen")), None);
        assert_eq!(server_listen_url(&json!({ "access_token": "t" })), None);
    }

    #[test]
    fn token_request_carries_the_language_tag_and_words() {
        let body = token_request(Some("en_IN"), &["Codasera".to_string(), "codasera".into()]);
        assert_eq!(body["languages"], json!(["en-IN"]));
        assert_eq!(body["keyterms"], json!(["Codasera"]));
        assert_eq!(body["client"], json!(client_name()));
        assert_eq!(token_request(None, &[])["languages"], json!([]));
    }

    #[test]
    fn take_report_has_timings_only() {
        let take = take_report(120, UNSET);
        assert_eq!(take["tokenMs"], json!(120));
        assert!(take.get("openMs").is_none());
        assert_eq!(take["surface"], json!("desktop"));
    }

    #[test]
    fn keyterms_stop_at_fifty() {
        let words: Vec<String> = (0..80).map(|i| format!("w{i}")).collect();
        assert_eq!(keyterms(&words).len(), MAX_KEYTERMS);
        assert!(keyterms(&["x".repeat(101)]).is_empty());
    }

    #[test]
    fn language_is_english_only_for_english_computers() {
        assert_eq!(stream_language(Some("en_US")), "en");
        assert_eq!(stream_language(Some("en-GB")), "en");
        // Windows' locale name and Linux's tag (`system_language`).
        assert_eq!(stream_language(Some("en-IN")), "en");
        assert_eq!(stream_language(Some("de-DE")), "multi");
        assert_eq!(stream_language(Some("hi_IN")), "multi");
        assert_eq!(stream_language(None), "multi");
    }

    #[test]
    fn language_is_known_only_when_every_result_agrees() {
        let seg = json!({});
        assert_eq!(spoken_language(&[(seg.clone(), Some("en".into())), (seg.clone(), Some("en".into()))]), Some("en".into()));
        assert_eq!(spoken_language(&[(seg.clone(), Some("en".into())), (seg.clone(), Some("hi".into()))]), None);
        assert_eq!(spoken_language(&[(seg, None)]), None);
    }

    #[test]
    fn pcm_is_little_endian_and_clamped() {
        assert_eq!(pcm_bytes(&[0.0, 1.0, -2.0]), vec![0, 0, 0xff, 0x7f, 0x01, 0x80]);
    }

    #[test]
    fn finals_collect_until_the_finalize_answer() {
        let mut finals = Vec::new();
        let interim = json!({"type": "Results", "is_final": false, "channel": {"alternatives": [{"transcript": "send"}]}});
        assert!(!take_result(&interim, &mut finals));
        let first = json!({"type": "Results", "is_final": true, "start": 0.0, "duration": 2.5,
            "channel": {"alternatives": [{"transcript": "Send it to Sawyer.", "languages": ["en-US"]}]}});
        assert!(!take_result(&first, &mut finals));
        let last = json!({"type": "Results", "is_final": true, "from_finalize": true, "start": 2.5, "duration": 1.0,
            "channel": {"alternatives": [{"transcript": ""}]}});
        assert!(take_result(&last, &mut finals));
        assert_eq!(finals, vec![(json!({"startMs": 0, "endMs": 2500, "text": "Send it to Sawyer."}), Some("en".to_string()))]);
    }
}
