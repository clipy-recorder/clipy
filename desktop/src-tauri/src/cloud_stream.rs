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
//! For an account on Clipy's second engine (`lib/stt/fastDictation.ts`) the
//! token answer is a clip id instead. That engine transcribes whole clips, so
//! the audio goes to Clipy in pieces while the key is held (`run_clip`) and
//! only the last piece is left to send at the release.
//!
//! That account's newer apps get an ElevenLabs stream instead (`run_scribe`,
//! `lib/stt/scribeStream.ts`): a single-use token and the URL to open with it.
//! It hears the words live and leaves out the fillers, so no model cleans them
//! after the release.
//!
//! Only Clipy cloud streams; a provider with the user's own key keeps the
//! batch request (`CloudDictation` in `talk.rs`). On Windows and Linux the
//! capture is `mod win` in `dictation.rs`; Clipy Local never streams (it has
//! no Clipy cloud choice, so `start` returns `None`).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
/// The same for a clip, which is transcribed and cleaned after the release:
/// a base plus half the dictation's length, as for the batch request
/// (`CLOUD_DICTATION_BASE_WAIT_MS` in `talk.rs`).
const CLIP_BASE_WAIT: Duration = Duration::from_secs(4);
const CLIP_MAX_WAIT: Duration = Duration::from_secs(30);
/// How long the paste waits for Gemma to clean the words, plus 2 ms a
/// character, and when a second copy goes the other way.
const CLEANUP_BASE_WAIT: Duration = Duration::from_millis(2_000);
const CLEANUP_MAX_WAIT: Duration = Duration::from_secs(5);
const SECOND_CLEANUP: Duration = Duration::from_millis(1_200);
/// How long after the release ElevenLabs may still be opening or finishing.
/// Under `FINAL_WAIT`, so a stalled stream still gets its audio to Clipy.
const SCRIBE_WAIT: Duration = Duration::from_millis(1_800);
/// Each copy of a whole dictation is transcribed and counted, so the second
/// is only for a request that is stuck.
const SECOND_WHOLE: Duration = Duration::from_secs(3);
/// Half a second of audio: the least worth a request of its own.
const PIECE_SAMPLES: usize = PCM_RATE as usize / 2;
/// Ten seconds: the most in one request, when a slow connection fell behind.
const MAX_PIECE_SAMPLES: usize = PCM_RATE as usize * 10;
/// Requests on their way at once. Audio waits for a free one, so the pieces
/// grow on a slow connection instead of piling up.
const PIECES_IN_FLIGHT: usize = 3;
const PIECE_TIMEOUT: Duration = Duration::from_secs(10);
/// The release goes out again, over the other route, when it has no answer by
/// then. On the owner's network one request in ten stalled for a second, and
/// a second one passed it. Clipy answers both with the same words.
const SECOND_RELEASE: Duration = Duration::from_millis(350);
/// The same for the first request, to the usual host both times: every
/// account asks it, and a second token costs Clipy a request to Deepgram.
const SECOND_TOKEN: Duration = Duration::from_millis(1_200);
/// The same for a piece, which nobody is waiting for yet.
const SECOND_PIECE: Duration = Duration::from_millis(800);

/// ElevenLabs gets the audio in tenths of a second.
const SCRIBE_BLOCK: usize = PCM_RATE as usize / 10;
/// It refuses to finish on less than 0.3 s of new audio.
const SCRIBE_MIN_COMMIT: usize = PCM_RATE as usize * 3 / 10;

/// How long to give the first copy: longer for a big one, as two at once
/// would slow each other down. About 2 Mbit/s.
fn second_after(base: Duration, bytes: usize) -> Duration {
    base + Duration::from_micros(4 * bytes as u64)
}

/// Clipy's address and its direct one, from the last clip, so the next key
/// press asks for its clip there as well.
static DIRECT: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// How long ElevenLabs is left alone after it could not keep up. It takes only
/// uncompressed audio, about 340 kbit/s, which a slow connection cannot send;
/// Clipy takes a tenth of that.
const SLOW_FOR: Duration = Duration::from_secs(600);
static SLOW: Slow = Slow(std::sync::Mutex::new(None));

/// When a stream last ran out of time, until one gets through.
struct Slow(std::sync::Mutex<Option<Instant>>);

impl Slow {
    fn is_on(&self, now: Instant) -> bool {
        self.0.lock().is_ok_and(|at| at.is_some_and(|at| now.duration_since(at) < SLOW_FOR))
    }

    fn set(&self, at: Option<Instant>) {
        if let Ok(mut slow) = self.0.lock() {
            *slow = at;
        }
    }
}

/// The capture thread's end of the stream.
pub(crate) struct Feed(mpsc::UnboundedSender<Vec<f32>>, Arc<Progress>);

impl Drop for Feed {
    fn drop(&mut self) {
        let _ = self.1.released.set(Instant::now());
    }
}

/// What the paste needs to know to wait long enough.
#[derive(Default)]
struct Progress {
    /// Clipy asked for a clip instead of a stream.
    clip: AtomicBool,
    /// Samples captured so far.
    samples: AtomicU64,
    /// When the capture ended.
    released: std::sync::OnceLock<Instant>,
}

impl Progress {
    fn clip_wait(&self) -> Duration {
        let half = self.samples.load(Ordering::Relaxed) * 500 / u64::from(PCM_RATE);
        (CLIP_BASE_WAIT + Duration::from_millis(half)).min(CLIP_MAX_WAIT)
    }
}

impl Feed {
    pub(crate) fn send(&self, samples: &[f32]) {
        if !samples.is_empty() {
            self.1.samples.fetch_add(samples.len() as u64, Ordering::Relaxed);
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
    progress: Arc<Progress>,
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
    /// Set for words that nothing has cleaned yet.
    cleanup: Option<Cleanup>,
}

/// Asks Clipy to clean finished words with Gemma (`mode: "cleanup"` of
/// `/v1/style`), as it does by itself for a clip.
struct Cleanup {
    http: reqwest::Client,
    /// Clipy directly, then the usual way. The same twice when there is only one.
    bases: [String; 2],
    bearer: String,
    words: Vec<String>,
    /// Every dictation, not only one the speaker corrected.
    all: bool,
}

impl Cleanup {
    /// The segments cleaned, or as they were: nothing to fix, a failure, or
    /// no answer in time.
    async fn apply(self, segments: Vec<Value>) -> Vec<Value> {
        let Some(text) = crate::local::segments_words(&segments) else { return segments };
        if !self.all && !corrects_itself(&text) {
            return segments;
        }
        let started = Instant::now();
        let chars = text.chars().count();
        let wait = (CLEANUP_BASE_WAIT + Duration::from_millis(2 * chars as u64)).min(CLEANUP_MAX_WAIT);
        let body = json!({ "text": text, "mode": "cleanup", "keyterms": keyterms(&self.words) });
        let ask = |base: &str| {
            let request = self
                .http
                .post(format!("{}/api/stt/v1/style", base.trim_end_matches('/')))
                .timeout(wait)
                .bearer_auth(&self.bearer)
                .json(&body);
            async move { request.send().await?.error_for_status()?.json::<Value>().await }
        };
        let answer = tokio::time::timeout(wait, twice(ask(&self.bases[0]), ask(&self.bases[1]), SECOND_CLEANUP)).await;
        let cleaned = match &answer {
            Ok(Ok(answer)) => answer["text"].as_str().map(str::trim).filter(|text| !text.is_empty()),
            _ => None,
        };
        // Counts and milliseconds only, never words.
        tracing::info!(
            chars,
            took_ms = started.elapsed().as_millis() as u64,
            answered = cleaned.is_some(),
            "streamed dictation cleanup"
        );
        match cleaned {
            Some(cleaned) => {
                let end_ms = segments.last().map_or(json!(0), |last| last["endMs"].clone());
                vec![json!({ "startMs": 0, "endMs": end_ms, "text": cleaned })]
            }
            None => segments,
        }
    }
}

/// Whether the speaker may have changed their mind part way ("6:00. No,
/// 6:30."). Too many costs a short wait; the model decides. The words are
/// English, so any other script is always asked about.
fn corrects_itself(text: &str) -> bool {
    static CUE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let cue = CUE.get_or_init(|| {
        regex::Regex::new(
            r"(?is)\b(no|wait|actually|sorry|scratch|oops|instead|correction|i mean|i meant|or rather|make that|not\b.*\bbut)\b|\.\.\.|…|--|—",
        )
        .expect("a valid pattern")
    });
    // Past the Latin letters, except the accented ones Vietnamese uses.
    let other_script = |c: char| c.is_alphabetic() && c > '\u{24F}' && !('\u{1E00}'..='\u{1EFF}').contains(&c);
    cue.is_match(text) || text.chars().any(other_script)
}

/// Opens a stream when "Transcribe with" is Clipy cloud and someone is signed
/// in; `None` otherwise. Never blocks: the token and the socket are fetched
/// on a task.
pub(crate) fn start(app: &AppHandle) -> Option<(Feed, Stream)> {
    let (bearer, base_url) = crate::local::clipy_cloud_credentials(app)?;
    let words = crate::transcription_dictionary::saved_prompt_words();
    // Settings → Transcription → Dictation languages, read per dictation.
    let choice = crate::dictation_language::stream_choice(
        &crate::dictation_language::current(),
        system_locale().as_deref(),
    );
    let (tx, rx) = mpsc::unbounded_channel();
    let (gate, allowed) = tokio::sync::oneshot::channel();
    let progress = Arc::new(Progress::default());
    let task = tauri::async_runtime::spawn(run(bearer, base_url, words, choice, allowed, rx, progress.clone()));
    Some((
        Feed(tx, progress.clone()),
        Stream {
            task: Some(task),
            gate: std::sync::Mutex::new(Some(gate)),
            progress,
        },
    ))
}

/// The locale the stream listens in: the one Apple Speech uses on the Mac,
/// the user's locale on Windows (`en-US`) and Linux (`LANG` and friends).
#[cfg(target_os = "macos")]
pub(crate) fn system_locale() -> Option<String> {
    crate::local::apple_speech_locale()
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn system_locale() -> Option<String> {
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
        let mut answer = tokio::time::timeout(FINAL_WAIT, &mut *task).await;
        // Read after the first wait: in a short dictation Clipy may ask for a
        // clip only once the key is up.
        if answer.is_err() && self.progress.clip.load(Ordering::Relaxed) {
            let left = self.progress.clip_wait().saturating_sub(started.elapsed());
            answer = tokio::time::timeout(left, task).await;
        }
        let mut heard = match answer {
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
        if let Some(cleanup) = heard.cleanup.take() {
            heard.segments = cleanup.apply(heard.segments).await;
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
    choice: crate::dictation_language::StreamChoice,
    allowed: tokio::sync::oneshot::Receiver<()>,
    mut audio: mpsc::UnboundedReceiver<Vec<f32>>,
    progress: Arc<Progress>,
) -> Result<Heard> {
    // One client for every take, so the token request reuses the connection
    // the last take opened instead of a new TLS handshake on the key press.
    let http = shared_client().context("streaming client")?;
    // Reports what reached the stream when this task ends in any way,
    // including an abort (Esc, a slow answer dropped by `heard`).
    let mut usage = UsageReport {
        http: http.clone(),
        base_url: base_url.clone(),
        bearer: bearer.clone(),
        sent_samples: Arc::new(AtomicU64::new(0)),
        token_ms: Arc::new(AtomicU64::new(UNSET)),
        open_ms: Arc::new(AtomicU64::new(UNSET)),
        release_ms: AtomicU64::new(UNSET),
        engine: "deepgram",
        press: uuid::Uuid::new_v4().to_string(),
    };
    let sent_samples = usage.sent_samples.clone();
    let token_started = Instant::now();
    // The server picks Deepgram's language from these and adds the account's
    // dictionary; an older server ignores the body.
    let mut ask = token_request(&choice, &words);
    ask["scribe"] = json!(!SLOW.is_on(Instant::now()));
    // Two copies of the request open the same clip.
    ask["clipId"] = json!(usage.press);
    let token = |base: String| {
        let request = http
            .post(format!("{}/api/stt/v1/token", base.trim_end_matches('/')))
            .timeout(CONNECT_TIMEOUT)
            .bearer_auth(&bearer)
            .json(&ask);
        async move { request.send().await?.error_for_status() }
    };
    let known_direct = DIRECT.lock().ok().and_then(|direct| direct.clone()).filter(|direct| direct.0 == base_url);
    let answer = match known_direct {
        Some((_, direct)) => twice(token(direct), token(base_url.clone()), SECOND_RELEASE).await,
        None => twice(token(base_url.clone()), token(base_url.clone()), SECOND_TOKEN).await,
    };
    let grant: Value = answer
        .map_err(|error| match error.status() {
            Some(status) => anyhow!("streaming token refused: HTTP {}", status.as_u16()),
            None => anyhow!(error).context("streaming token request"),
        })?
        .json()
        .await
        .context("streaming token answer")?;
    let direct_base = grant["clip"]["directBase"].as_str().or_else(|| grant["directBase"].as_str());
    let direct_url = crate::upload::validated_direct_origin(&base_url, direct_base);
    if let Ok(mut known) = DIRECT.lock() {
        *known = direct_url.clone().map(|direct| (base_url.clone(), direct));
    }
    if let Some(id) = grant["clip"]["id"].as_str() {
        progress.clip.store(true, Ordering::Relaxed);
        allowed.await.map_err(|_| anyhow!("dictation was not allowed"))?;
        let clip = Clip {
            http,
            direct_url,
            base_url,
            bearer,
            id: id.to_string(),
            opus: grant["clip"]["opus"] == true,
            // Clipy knows it from the token request.
            speech: None,
        };
        return run_clip(clip, &words, audio).await;
    }
    if let Some(url) = scribe_url(&grant) {
        usage.engine = "scribe";
        usage.token_ms.store(token_started.elapsed().as_millis() as u64, Ordering::Relaxed);
        allowed.await.map_err(|_| anyhow!("dictation was not allowed"))?;
        let clip = Clip {
            http: http.clone(),
            direct_url: direct_url.clone(),
            base_url: base_url.clone(),
            bearer: bearer.clone(),
            id: String::new(),
            opus: true,
            speech: choice.speech(),
        };
        let segments = match scribe_or_whole(url, audio, &usage, &progress, clip, &words).await? {
            Scribed::Live(segments) => {
                SLOW.set(None);
                segments
            }
            Scribed::Whole(heard) => return Ok(heard),
        };
        if let Some(released) = progress.released.get() {
            usage.release_ms.store(released.elapsed().as_millis() as u64, Ordering::Relaxed);
        }
        let cleanup = grant["scribe"]["cleanup"].as_str().filter(|mode| matches!(*mode, "fixes" | "all"));
        return Ok(Heard {
            segments,
            language: grant["scribe"]["language"].as_str().map(str::to_string),
            cleanup: cleanup.map(|mode| Cleanup {
                http,
                bases: [direct_url.unwrap_or_else(|| base_url.clone()), base_url],
                bearer,
                words,
                all: mode == "all",
            }),
        });
    }
    let token = grant["access_token"]
        .as_str()
        .ok_or_else(|| anyhow!("streaming token missing"))?;
    let model = grant["model"].as_str().unwrap_or("nova-3");
    usage.token_ms.store(token_started.elapsed().as_millis() as u64, Ordering::Relaxed);
    // Nothing is sent until the account check passes (`allow`); a refused
    // dictation aborts the task here.
    allowed.await.map_err(|_| anyhow!("dictation was not allowed"))?;

    let url = server_listen_url(&grant).unwrap_or_else(|| listen_url(model, &choice.fallback, &words));
    let mut request = url
        .into_client_request()
        .context("streaming request")?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&format!("bearer, {token}")).context("streaming token header")?,
    );
    let open_started = Instant::now();
    let socket = open_socket(request).await?;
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
        cleanup: None,
        language: spoken_language(&finals),
        segments: finals.into_iter().map(|(segment, _)| segment).collect(),
    })
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open_socket(request: impl IntoClientRequest + Unpin) -> Result<Socket> {
    // A second install (or one by another part of the app) is fine.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let connector = platform_tls().context("streaming TLS")?;
    let open = tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(connector));
    let (socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, open)
        .await
        .map_err(|_| anyhow!("streaming connection timed out"))?
        .context("streaming connection")?;
    Ok(socket)
}

/// The ElevenLabs stream from the token answer, with its token, only when it
/// is one of their own hosts over TLS.
fn scribe_url(grant: &Value) -> Option<String> {
    let mut url = url::Url::parse(grant["scribe"]["url"].as_str()?).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    if url.scheme() != "wss" || !(host == "elevenlabs.io" || host.ends_with(".elevenlabs.io")) {
        return None;
    }
    url.query_pairs_mut().append_pair("token", grant["scribe"]["token"].as_str()?);
    Some(url.into())
}

/// Where a long dictation is cut. ElevenLabs cuts by itself after about 36 s,
/// mid-word, so this looks for a pause well before that.
#[derive(Default)]
struct Cuts {
    /// Samples since the last cut.
    samples: usize,
    /// The levels of those blocks, added up. Their average is little moved by
    /// one bang on the desk.
    levels: f32,
    quiet_blocks: usize,
}

impl Cuts {
    /// Whether to cut after `block`.
    fn after(&mut self, block: &[f32]) -> bool {
        let level = (block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32).sqrt();
        self.samples += block.len();
        self.levels += level;
        let average = self.levels * SCRIBE_BLOCK as f32 / self.samples as f32;
        self.quiet_blocks = if level < average / 3.0 { self.quiet_blocks + 1 } else { 0 };
        let cut = match self.samples / PCM_RATE as usize {
            0..15 => false,
            15..24 => self.quiet_blocks >= 6,
            24..30 => self.quiet_blocks >= 3,
            _ => true,
        };
        if cut {
            *self = Self::default();
        }
        cut
    }
}

enum Scribed {
    Live(Vec<Value>),
    /// The stream ended badly, and Clipy transcribed all of the audio.
    Whole(Heard),
}

/// `run_scribe`, keeping the audio so that a stream that ends badly loses
/// nothing: once the capture ends, all of it goes to Clipy.
async fn scribe_or_whole(
    url: String,
    mut audio: mpsc::UnboundedReceiver<Vec<f32>>,
    usage: &UsageReport,
    progress: &Progress,
    clip: Clip,
    words: &[String],
) -> Result<Scribed> {
    let mut kept: Vec<i16> = Vec::new();
    let (feed, heard) = mpsc::unbounded_channel();
    let streamed = {
        let keep = async {
            let feed = feed;
            while let Some(samples) = audio.recv().await {
                kept.extend(samples.iter().map(|&sample| pcm_sample(sample)));
                let _ = feed.send(samples);
            }
        };
        let stream = run_scribe(url, heard, usage);
        tokio::pin!(keep, stream);
        tokio::select! {
            streamed = &mut stream => {
                keep.await;
                streamed
            }
            () = &mut keep => tokio::time::timeout(SCRIBE_WAIT, stream)
                .await
                .unwrap_or_else(|_| Err(Refused("timeout".into()).into())),
        }
    };
    let error = match streamed {
        Ok(segments) => return Ok(Scribed::Live(segments)),
        Err(error) if kept.is_empty() => return Err(error),
        Err(error) => error,
    };
    tracing::warn!("streamed dictation failed, sending all of it: {error:#}");
    let kind = error.downcast_ref::<Refused>().map_or("closed", |refused| refused.0.as_str());
    if kind == "timeout" {
        SLOW.set(Some(Instant::now()));
    }
    // Counted by the request below instead.
    usage.sent_samples.store(0, Ordering::Relaxed);
    progress.clip.store(true, Ordering::Relaxed);
    Ok(Scribed::Whole(clip.whole(&kept, words, kind, &usage.press).await?))
}

/// Streams the audio to ElevenLabs and returns the words it settled on.
async fn run_scribe(
    url: String,
    mut audio: mpsc::UnboundedReceiver<Vec<f32>>,
    usage: &UsageReport,
) -> Result<Vec<Value>> {
    let open_started = Instant::now();
    let mut socket = open_socket(url).await?;
    // It takes audio only after it says so.
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        while let Some(message) = socket.next().await {
            if scribe_event(&message?)?.is_some_and(|event| event["message_type"] == "session_started") {
                return Ok(());
            }
        }
        Err(anyhow!("streaming connection closed"))
    })
    .await
    .map_err(|_| anyhow!("streaming session timed out"))??;
    usage.open_ms.store(open_started.elapsed().as_millis() as u64, Ordering::Relaxed);
    let (mut write, mut read) = socket.split();
    // How many texts are due in all, known at the release.
    let due = AtomicU64::new(UNSET);

    let send = async {
        let mut waiting: Vec<f32> = Vec::new();
        let mut cuts = Cuts::default();
        let mut commits = 0;
        while let Some(samples) = audio.recv().await {
            waiting.extend(samples);
            while waiting.len() > SCRIBE_BLOCK {
                let rest = waiting.split_off(SCRIBE_BLOCK);
                let block = std::mem::replace(&mut waiting, rest);
                let cut = cuts.after(&block);
                commits += u64::from(cut);
                write.send(scribe_audio(&block, cut)).await?;
                usage.sent_samples.fetch_add(block.len() as u64, Ordering::Relaxed);
            }
        }
        if waiting.is_empty() {
            return Err(anyhow!("no audio was captured"));
        }
        usage.sent_samples.fetch_add(waiting.len() as u64, Ordering::Relaxed);
        let short = SCRIBE_MIN_COMMIT.saturating_sub(cuts.samples + waiting.len());
        waiting.resize(waiting.len() + short, 0.0);
        due.store(commits + 1, Ordering::Relaxed);
        write.send(scribe_audio(&waiting, true)).await?;
        Ok(())
    };
    let receive = async {
        let mut segments: Vec<Value> = Vec::new();
        let (mut texts, mut start_ms) = (0, 0);
        while let Some(message) = read.next().await {
            let Some(event) = scribe_event(&message?)? else { continue };
            if event["message_type"] != "committed_transcript" {
                continue;
            }
            texts += 1;
            let end_ms = usage.sent_samples.load(Ordering::Relaxed) * 1000 / u64::from(PCM_RATE);
            let text = event["text"].as_str().unwrap_or("").trim();
            if !text.is_empty() {
                segments.push(json!({ "startMs": start_ms, "endMs": end_ms, "text": text }));
                start_ms = end_ms;
            }
            if texts >= due.load(Ordering::Relaxed) {
                return Ok(segments);
            }
        }
        Err(anyhow!("streaming connection closed early"))
    };
    let ((), segments) = tokio::try_join!(send, receive)?;
    Ok(segments)
}

/// ElevenLabs ended the stream, and the kind it gave (`rate_limited`).
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "streaming refused: {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// A message's JSON; `None` when it has none, an error when it reports one.
fn scribe_event(message: &Message) -> Result<Option<Value>> {
    let Message::Text(text) = message else { return Ok(None) };
    let Ok(event) = serde_json::from_str::<Value>(text.as_str()) else { return Ok(None) };
    if event.get("error").is_some_and(|error| !error.is_null()) {
        // Its kind only: the text could repeat what was sent.
        return Err(Refused(event["message_type"].as_str().unwrap_or("error").to_string()).into());
    }
    Ok(Some(event))
}

fn scribe_audio(samples: &[f32], commit: bool) -> Message {
    use base64::Engine;
    let audio = base64::engine::general_purpose::STANDARD.encode(pcm_bytes(samples));
    Message::Text(
        json!({ "message_type": "input_audio_chunk", "audio_base_64": audio, "commit": commit, "sample_rate": PCM_RATE })
            .to_string()
            .into(),
    )
}

/// A dictation Clipy transcribes as one clip, sent in pieces.
#[derive(Clone)]
struct Clip {
    http: reqwest::Client,
    base_url: String,
    /// Clipy's server without Cloudflare in front of it, tried first.
    direct_url: Option<String>,
    bearer: String,
    id: String,
    /// Clipy takes the audio compressed.
    opus: bool,
    /// The language picked by hand, for a whole take.
    speech: Option<String>,
}

impl Clip {
    /// The address of `route`, directly and the usual way. The same twice when
    /// there is only one.
    fn urls(&self, route: &str, query: &[(&str, &str)]) -> Result<[url::Url; 2]> {
        let at = |base: &str| -> Result<url::Url> {
            let mut url = url::Url::parse(&format!("{}/api/stt/v1/{route}", base.trim_end_matches('/'))).context("clip URL")?;
            url.query_pairs_mut().extend_pairs(query);
            Ok(url)
        };
        Ok([at(self.direct_url.as_deref().unwrap_or(&self.base_url))?, at(&self.base_url)?])
    }

    /// The request body for `samples`, and its type.
    async fn body(&self, samples: Vec<i16>) -> (&'static str, Vec<u8>) {
        let samples = Arc::new(samples);
        if self.opus {
            let input = samples.clone();
            // Two seconds of work for ten minutes of audio.
            let encoded = tokio::task::spawn_blocking(move || crate::ogg_opus::encode(&input)).await;
            match encoded.map_err(anyhow::Error::from).and_then(|encoded| encoded) {
                Ok(file) => return ("audio/ogg", file),
                Err(error) => tracing::warn!("dictation audio not compressed: {error:#}"),
            }
        }
        ("application/octet-stream", samples.iter().flat_map(|s| s.to_le_bytes()).collect())
    }

    async fn post(&self, url: url::Url, body: (&'static str, Vec<u8>), timeout: Duration) -> reqwest::Result<reqwest::Response> {
        self.http
            .post(url)
            .timeout(timeout)
            .bearer_auth(&self.bearer)
            .header("Content-Type", body.0)
            .body(body.1)
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(|error| error.without_url())
    }

    /// Sends one piece. Its number once Clipy has it, or `None` when it did
    /// not get through: the release then carries it. An error when Clipy
    /// refused it.
    async fn send_piece(self, seq: usize, samples: Vec<i16>) -> Result<Option<usize>> {
        let [first, second] = self.urls("piece", &[("clip", &self.id), ("seq", &seq.to_string())])?;
        let body = self.body(samples).await;
        let after = second_after(SECOND_PIECE, body.1.len());
        let sent = twice(
            self.post(first, body.clone(), PIECE_TIMEOUT),
            self.post(second, body, PIECE_TIMEOUT),
            after,
        )
        .await;
        match sent {
            Ok(_) => Ok(Some(seq)),
            Err(error) if error.status().is_some_and(|status| status.is_client_error()) => {
                Err(error).context("dictation piece")
            }
            Err(_) => Ok(None),
        }
    }

    /// The release: the audio after the first `pieces`, and the words back.
    async fn finish(&self, pieces: usize, tail: &[i16], words: &[String]) -> Result<Heard> {
        let pieces = pieces.to_string();
        let query = [("clip", self.id.as_str()), ("pieces", pieces.as_str())];
        self.listen(&query, words, self.body(tail.to_vec()).await, SECOND_RELEASE).await
    }

    /// Sends a whole dictation as one request, after its stream ended with `failed`.
    async fn whole(&self, samples: &[i16], words: &[String], failed: &str, press: &str) -> Result<Heard> {
        let mut query = vec![("dictation", "1"), ("failed", failed), ("press", press)];
        query.extend(self.speech.as_deref().map(|speech| ("speech", speech)));
        let mut body = self.body(samples.to_vec()).await;
        if body.0 != "audio/ogg" {
            body = ("audio/wav", wav(samples));
        }
        self.listen(&query, words, body, SECOND_WHOLE).await
    }

    async fn listen(
        &self,
        query: &[(&str, &str)],
        words: &[String],
        body: (&'static str, Vec<u8>),
        after: Duration,
    ) -> Result<Heard> {
        let mut query = query.to_vec();
        // For Deepgram, when Clipy's second engine fails.
        query.extend([("smart_format", "true"), ("punctuate", "true"), ("utterances", "true"), ("language", "multi")]);
        query.extend(keyterms(words).into_iter().map(|term| ("keyterm", term)));
        let [first, second] = self.urls("listen", &query)?;
        let after = second_after(after, body.1.len());
        twice(self.release(first, body.clone()), self.release(second, body), after)
            .await
            .context("dictation clip")
    }

    async fn release(&self, url: url::Url, body: (&'static str, Vec<u8>)) -> reqwest::Result<Heard> {
        let answer = self.post(url, body, CLIP_MAX_WAIT).await?;
        let answer: Value = answer.json().await.map_err(|error| error.without_url())?;
        Ok(clip_words(&answer))
    }
}

/// Runs `first`, and `second` beside it once `first` failed or took longer
/// than `after`. The first answer wins, and any failure leaves it to the
/// other: a second release is refused while the first is still being answered.
async fn twice<T>(
    first: impl std::future::Future<Output = reqwest::Result<T>>,
    second: impl std::future::Future<Output = reqwest::Result<T>>,
    after: Duration,
) -> reqwest::Result<T> {
    tokio::pin!(first, second);
    tokio::select! {
        answer = &mut first => return if answer.is_err() { second.await } else { answer },
        _ = tokio::time::sleep(after) => {}
    }
    tokio::select! {
        answer = &mut first => if answer.is_err() { second.await } else { answer },
        answer = &mut second => if answer.is_err() { first.await } else { answer },
    }
}

/// Sends the audio in pieces as it is captured, then the last of it once the
/// capture ends. An error leaves the whole clip to the batch request.
async fn run_clip(clip: Clip, words: &[String], mut audio: mpsc::UnboundedReceiver<Vec<f32>>) -> Result<Heard> {
    let mut sending = tokio::task::JoinSet::<Result<Option<usize>>>::new();
    let mut samples: Vec<i16> = Vec::new();
    // Where each piece ends in `samples`, and whether it is known to have arrived.
    let mut pieces: Vec<(usize, bool)> = Vec::new();
    loop {
        tokio::select! {
            captured = audio.recv() => match captured {
                Some(captured) => samples.extend(captured.into_iter().map(pcm_sample)),
                None => break,
            },
            Some(sent) = sending.join_next() => {
                if let Some(seq) = sent.context("dictation piece task")?? {
                    pieces[seq].1 = true;
                }
            }
        }
        loop {
            let start = pieces.last().map_or(0, |(end, _)| *end);
            let waiting = samples.len() - start;
            if waiting <= PIECE_SAMPLES || sending.len() >= PIECES_IN_FLIGHT {
                break;
            }
            // One sample at least stays for the release: an empty body goes
            // out with no length, which Clipy refuses.
            let end = start + (waiting - 1).min(MAX_PIECE_SAMPLES);
            sending.spawn(clip.clone().send_piece(pieces.len(), samples[start..end].to_vec()));
            pieces.push((end, false));
        }
    }
    if samples.is_empty() {
        return Err(anyhow!("no audio was captured"));
    }
    // Everything after the last piece known to have arrived goes with the
    // release, so nothing waits for one that is stuck on its way, and those
    // stop taking up the connection.
    drop(sending);
    let there = pieces.iter().take_while(|(_, arrived)| *arrived).count();
    let start = there.checked_sub(1).map_or(0, |last| pieces[last].0);
    clip.finish(there, &samples[start..], words).await
}

/// The words in Clipy's answer, which has the shape of Deepgram's
/// pre-recorded one.
fn clip_words(answer: &Value) -> Heard {
    let channel = &answer["results"]["channels"][0];
    let text = channel["alternatives"][0]["transcript"].as_str().unwrap_or("").trim();
    let end_ms = (answer["metadata"]["duration"].as_f64().unwrap_or(0.0) * 1000.0).round() as u64;
    Heard {
        cleanup: None,
        segments: if text.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "startMs": 0, "endMs": end_ms, "text": text })]
        },
        language: channel["detected_language"]
            .as_str()
            .or_else(|| channel["alternatives"][0]["languages"][0].as_str())
            .map(|l| l.split('-').next().unwrap_or(l).to_ascii_lowercase()),
    }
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
    /// From the release to the last words, or `UNSET`.
    release_ms: AtomicU64,
    /// Whose stream it was.
    engine: &'static str,
    /// This dictation's id: Clipy counts ElevenLabs streams by it.
    press: String,
}

impl Drop for UsageReport {
    fn drop(&mut self) {
        let seconds = self.sent_samples.load(Ordering::Relaxed) as f64 / f64::from(PCM_RATE);
        let mut take = take_report(self.token_ms.load(Ordering::Relaxed), self.open_ms.load(Ordering::Relaxed));
        take["engine"] = json!(self.engine);
        let release_ms = self.release_ms.load(Ordering::Relaxed);
        if release_ms != UNSET {
            take["releaseToTextMs"] = json!(release_ms);
        }
        report_usage(
            self.http.clone(),
            std::mem::take(&mut self.base_url),
            std::mem::take(&mut self.bearer),
            seconds,
            take,
            std::mem::take(&mut self.press),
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
fn report_usage(http: reqwest::Client, base_url: String, bearer: String, seconds: f64, take: Value, press: String) {
    // A given-up ElevenLabs stream is still said to be over: its place is taken until then.
    if seconds <= 0.0 && take["engine"] != "scribe" {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let sent = http
            .post(format!("{}/api/stt/v1/usage", base_url.trim_end_matches('/')))
            .timeout(CONNECT_TIMEOUT)
            .bearer_auth(&bearer)
            .json(&json!({ "seconds": seconds, "take": take, "press": press }))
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

/// TLS for the streaming socket, checked by the operating system like every
/// other request the app makes (reqwest 0.13), so a root a company installs
/// to inspect HTTPS is trusted here too. tungstenite's own `rustls` setup
/// would trust only the roots built into the app.
fn platform_tls() -> Result<tokio_tungstenite::Connector> {
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())
        .map_err(|e| anyhow!("certificate verifier: {e}"))?;
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| anyhow!("TLS versions: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(std::sync::Arc::new(verifier))
        .with_no_client_auth();
    Ok(tokio_tungstenite::Connector::Rustls(std::sync::Arc::new(config)))
}

/// The token request: the languages and mode from Dictation language
/// (`dictation_language::stream_choice`), the dictionary words and which app
/// asks. An older server ignores `languageMode`.
fn token_request(choice: &crate::dictation_language::StreamChoice, words: &[String]) -> Value {
    json!({
        "languages": choice.languages,
        "languageMode": choice.mode,
        "keyterms": keyterms(words),
        "client": client_name(),
        "pieces": true,
        "scribe": true,
    })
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

/// The language Deepgram heard: one shared by every final result, else
/// `None` (mixed or unknown). English filler removal needs it.
fn spoken_language(finals: &[(Value, Option<String>)]) -> Option<String> {
    let mut heard = finals.iter().filter_map(|(_, language)| language.as_deref());
    let first = heard.next()?;
    heard.all(|language| language == first).then(|| first.to_string())
}

/// Little-endian 16-bit PCM, as `encoding=linear16` expects.
fn pcm_bytes(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|&s| pcm_sample(s).to_le_bytes()).collect()
}

/// `samples` as a 16 kHz mono WAV file.
fn wav(samples: &[i16]) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + samples.len() * 2);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + bytes).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    // PCM, one channel.
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&PCM_RATE.to_le_bytes());
    file.extend_from_slice(&(PCM_RATE * 2).to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes());
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&bytes.to_le_bytes());
    file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    file
}

fn pcm_sample(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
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
    /// cargo test --lib cloud_stream -- --ignored`. `CLIPY_STREAM_TEST_URL`
    /// is another server than clipy.online.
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
        let task = tokio::spawn(run(
            bearer,
            std::env::var("CLIPY_STREAM_TEST_URL").unwrap_or_else(|_| "https://clipy.online".into()),
            words,
            crate::dictation_language::stream_choice(&[], Some("en-US")),
            allowed,
            rx,
            Arc::default(),
        ));
        for chunk in samples.chunks(1600) {
            // Closed when the stream failed: its error shows below.
            if tx.send(chunk.to_vec()).is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let released = Instant::now();
        drop(tx);
        let mut heard = task.await.unwrap().unwrap();
        println!("words after {} ms", released.elapsed().as_millis());
        if let Some(cleanup) = heard.cleanup.take() {
            heard.segments = cleanup.apply(heard.segments).await;
        }
        let text: Vec<&str> = heard.segments.iter().filter_map(|s| s["text"].as_str()).collect();
        println!("after release: {} ms: {}", released.elapsed().as_millis(), text.join(" "));
        // The usage report goes out on its own.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!heard.segments.is_empty());
    }

    /// A local stand-in for Clipy: answers each request with `status` and a
    /// clip answer, and keeps the request line and the body.
    async fn fake_clipy(status: &'static str) -> (String, Seen) {
        slow_clipy(status, |_, _| false).await
    }

    type Seen = Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>;

    /// The same, never answering the requests `stuck` picks by their line and
    /// how many like it came before.
    async fn slow_clipy(status: &'static str, stuck: fn(&str, usize) -> bool) -> (String, Seen) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen: Seen = Arc::default();
        let kept = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let kept = kept.clone();
                tokio::spawn(async move {
                    let mut data = Vec::new();
                    let mut buffer = [0u8; 65_536];
                    let (head, length) = loop {
                        let read = socket.read(&mut buffer).await.unwrap();
                        data.extend_from_slice(&buffer[..read]);
                        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&data[..end]).to_string();
                            let length: usize = head
                                .lines()
                                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                                .unwrap_or(0);
                            data.drain(..end + 4);
                            break (head, length);
                        }
                    };
                    while data.len() < length {
                        let read = socket.read(&mut buffer).await.unwrap();
                        data.extend_from_slice(&buffer[..read]);
                    }
                    let line = head.lines().next().unwrap().to_string();
                    let before = {
                        let mut kept = kept.lock().unwrap();
                        let before = kept.iter().filter(|(l, _)| *l == line).count();
                        kept.push((line.clone(), data));
                        before
                    };
                    if stuck(&line, before) {
                        std::future::pending::<()>().await;
                    }
                    let answer = r#"{"metadata":{"duration":2.2},"results":{"channels":[{"detected_language":"en","alternatives":[{"transcript":"Move it right."}]}]}}"#;
                    let _ = socket
                        .write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len()).as_bytes())
                        .await;
                });
            }
        });
        (base, seen)
    }

    fn clip_at(base_url: String) -> Clip {
        Clip { http: reqwest::Client::new(), base_url, direct_url: None, bearer: "t".into(), id: "clip-1".into(), opus: false, speech: None }
    }

    #[tokio::test]
    async fn a_clip_is_sent_while_the_key_is_held_and_finished_at_the_release() {
        let (base, seen) = fake_clipy("200 OK").await;
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move { run_clip(clip_at(base), &["Clipy".to_string()], rx).await });
        // 2.2 s of audio whose samples count up, so any lost or swapped piece shows.
        let samples: Vec<f32> = (0..35_200).map(|i| (i % 1000) as f32 / 1000.0).collect();
        for chunk in samples.chunks(1600) {
            tx.send(chunk.to_vec()).unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let before_release = seen.lock().unwrap().len();
        drop(tx);
        let heard = task.await.unwrap().unwrap();
        assert_eq!(heard.segments, vec![json!({"startMs": 0, "endMs": 2200, "text": "Move it right."})]);
        assert_eq!(heard.language.as_deref(), Some("en"));

        let mut seen = seen.lock().unwrap().clone();
        assert!(before_release >= 2, "audio went only at the release");
        let (finish, tail) = seen.pop().unwrap();
        assert!(finish.contains(&format!("/api/stt/v1/listen?clip=clip-1&pieces={}&", seen.len())), "{finish}");
        assert!(finish.contains("keyterm=Clipy"));
        assert!(tail.len() < PIECE_SAMPLES * 2, "most of the audio was left for the release");
        let seq = |line: &str| line.split("seq=").nth(1).unwrap().split(' ').next().unwrap().parse::<usize>().unwrap();
        seen.sort_by_key(|(line, _)| seq(line));
        let sent: Vec<u8> = seen.into_iter().flat_map(|(_, body)| body).chain(tail).collect();
        assert_eq!(sent, pcm_bytes(&samples));
    }

    #[tokio::test]
    async fn a_stuck_piece_goes_with_the_release() {
        let (base, seen) = slow_clipy("200 OK", |line, _| line.contains("seq=1 ")).await;
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move { run_clip(clip_at(base), &[], rx).await });
        let samples: Vec<f32> = (0..35_200).map(|i| (i % 1000) as f32 / 1000.0).collect();
        for chunk in samples.chunks(1600) {
            tx.send(chunk.to_vec()).unwrap();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(tx);
        let released = std::time::Instant::now();
        task.await.unwrap().unwrap();
        assert!(released.elapsed() < Duration::from_secs(1), "the release waited for the stuck piece");
        let seen = seen.lock().unwrap().clone();
        let first = &seen.iter().find(|(line, _)| line.contains("seq=0 ")).unwrap().1;
        let (finish, tail) = seen.iter().find(|(line, _)| line.contains("/listen")).unwrap();
        assert!(finish.contains("&pieces=1&"), "{finish}");
        assert_eq!([first.as_slice(), tail].concat(), pcm_bytes(&samples));
    }

    #[tokio::test]
    async fn a_stuck_release_is_sent_again() {
        let (base, seen) = slow_clipy("200 OK", |line, before| line.contains("/listen") && before == 0).await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.1; 800]).unwrap();
        drop(tx);
        let heard = run_clip(clip_at(base), &[], rx).await.unwrap();
        assert_eq!(heard.segments[0]["text"], "Move it right.");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0], seen[1]);
    }

    #[tokio::test]
    async fn compressed_audio_goes_directly_and_comes_back_whole() {
        let (direct, seen) = fake_clipy("200 OK").await;
        let (usual, unused) = fake_clipy("200 OK").await;
        let clip = Clip { direct_url: Some(direct), opus: true, ..clip_at(usual) };
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move { run_clip(clip, &[], rx).await });
        let samples: Vec<f32> = (0..35_200).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
        for chunk in samples.chunks(1600) {
            tx.send(chunk.to_vec()).unwrap();
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        drop(tx);
        task.await.unwrap().unwrap();
        let (mut length, mut bytes) = (0, 0);
        let seen = seen.lock().unwrap().clone();
        let (finish, _) = seen.iter().find(|(line, _)| line.contains("/listen")).unwrap();
        let number = |line: &str, name: &str| line.split(name).nth(1)?.split(['&', ' ']).next()?.parse::<usize>().ok();
        let there = number(finish, "pieces=").unwrap();
        for (line, body) in &seen {
            // A piece whose answer had not come yet is in the release too.
            if number(line, "seq=").is_none_or(|seq| seq < there) {
                length += crate::ogg_opus::tests::decode(body).len();
                bytes += body.len();
            }
        }
        assert_eq!(length, samples.len());
        assert!(bytes < samples.len() / 2, "{bytes} bytes");
        assert!(unused.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_usual_route_takes_over_when_the_direct_one_is_down() {
        let (usual, seen) = fake_clipy("200 OK").await;
        // Nothing listens on port 1.
        let clip = Clip { direct_url: Some("http://127.0.0.1:1".into()), ..clip_at(usual) };
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.1; PIECE_SAMPLES + 1]).unwrap();
        let task = tokio::spawn(async move { run_clip(clip, &[], rx).await });
        // Windows takes about two seconds to say that nothing listens there, so
        // the piece goes the usual way only with its second copy.
        let arrived = async {
            while seen.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), arrived).await.expect("the piece never arrived");
        // Its answer comes back before the release.
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(tx);
        assert_eq!(task.await.unwrap().unwrap().segments[0]["text"], "Move it right.");
        let lines: Vec<String> = seen.lock().unwrap().iter().map(|(line, _)| line.clone()).collect();
        assert!(lines[0].contains("/piece?clip=clip-1&seq=0 ") && lines[1].contains("&pieces=1&"), "{lines:?}");
    }

    /// Clipy turns the second copy away when the engine failed and the first
    /// one is getting Deepgram's words.
    #[tokio::test]
    async fn a_refused_second_copy_leaves_the_first_one_running() {
        let (refusing, _) = fake_clipy("409 Conflict").await;
        let refused = || async { reqwest::get(&refusing).await?.error_for_status().map(|_| "refused") };
        let slow = || async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            Ok("words")
        };
        assert_eq!(twice(slow(), refused(), Duration::from_millis(10)).await.unwrap(), "words");
        assert_eq!(twice(refused(), slow(), Duration::from_secs(5)).await.unwrap(), "words");
        assert!(twice(refused(), refused(), Duration::from_millis(1)).await.is_err());
    }

    #[test]
    fn a_big_release_waits_longer_before_a_second_copy() {
        assert!(second_after(SECOND_RELEASE, 4_000) < Duration::from_millis(400));
        assert!(second_after(SECOND_RELEASE, 900_000) > Duration::from_secs(3));
    }

    #[tokio::test]
    async fn a_refused_piece_fails_the_clip_so_the_whole_one_is_sent() {
        let (base, _) = fake_clipy("404 Not Found").await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.1; PIECE_SAMPLES + 1]).unwrap();
        let error = run_clip(clip_at(base), &[], rx).await.err().expect("refused");
        assert!(!format!("{error:#}").contains("clip-1"), "the clip id was logged");
        drop(tx);
    }

    /// The paste waits past `FINAL_WAIT` for a clip, even one Clipy asked for
    /// after the release, and not for a stream.
    #[tokio::test(start_paused = true)]
    async fn a_clip_gets_the_longer_wait() {
        let stream = |clip: bool| {
            let progress = Arc::new(Progress::default());
            progress.samples.store(u64::from(PCM_RATE) * 20, Ordering::Relaxed);
            let late = progress.clone();
            let task = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                late.clip.store(clip, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(8)).await;
                Ok(Heard { segments: vec![json!({"startMs": 0, "endMs": 1, "text": "Done."})], language: None, cleanup: None })
            });
            Stream {
                task: Some(tauri::async_runtime::JoinHandle::Tokio(task)),
                gate: std::sync::Mutex::new(None),
                progress,
            }
        };
        assert!(matches!(stream(true).heard().await, Outcome::Heard(_)));
        assert!(matches!(stream(false).heard().await, Outcome::Slow));
        let progress = Progress::default();
        progress.samples.store(u64::from(PCM_RATE) * 600, Ordering::Relaxed);
        assert_eq!(progress.clip_wait(), CLIP_MAX_WAIT);
    }

    /// A local stand-in for ElevenLabs. Answers each commit with "part N.",
    /// or with `refusal`, and returns the audio and the commits it got.
    async fn fake_scribe(refusal: Option<&'static str>) -> (String, tokio::task::JoinHandle<(Vec<u8>, usize)>) {
        use base64::Engine;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(socket).await.unwrap();
            socket.send(Message::Text(r#"{"message_type":"session_started"}"#.into())).await.unwrap();
            if let Some(refusal) = refusal.filter(|refusal| refusal.contains("rate_limited")) {
                socket.send(Message::Text(refusal.into())).await.unwrap();
            }
            let (mut heard, mut commits) = (Vec::new(), 0);
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let chunk: Value = serde_json::from_str(text.as_str()).unwrap();
                heard.extend(base64::engine::general_purpose::STANDARD.decode(chunk["audio_base_64"].as_str().unwrap()).unwrap());
                if chunk["commit"] == true {
                    commits += 1;
                    let answer = refusal.map(str::to_string).unwrap_or_else(|| {
                        json!({ "message_type": "committed_transcript", "text": format!("part {commits}.") }).to_string()
                    });
                    let _ = socket.send(Message::Text(answer.into())).await;
                }
            }
            (heard, commits)
        });
        (url, server)
    }

    /// Reports nothing when dropped: no seconds are counted in a test server's name.
    fn test_usage() -> UsageReport {
        UsageReport {
            http: reqwest::Client::new(),
            base_url: "http://127.0.0.1:1".into(),
            bearer: "t".into(),
            sent_samples: Arc::default(),
            token_ms: Arc::new(AtomicU64::new(UNSET)),
            open_ms: Arc::new(AtomicU64::new(UNSET)),
            release_ms: AtomicU64::new(UNSET),
            engine: "scribe",
            press: "press-1".into(),
        }
    }

    #[tokio::test]
    async fn elevenlabs_gets_all_the_audio_and_every_part_comes_back() {
        let (url, server) = fake_scribe(None).await;
        let (tx, rx) = mpsc::unbounded_channel();
        // 40 s of speech with a pause at 17 s, in the odd sizes a microphone gives.
        let samples: Vec<f32> = (0..640_000)
            .map(|i| if (272_000..288_000).contains(&i) { 0.0 } else { (i as f32 * 0.1).sin() * 0.3 })
            .collect();
        for chunk in samples.chunks(777) {
            tx.send(chunk.to_vec()).unwrap();
        }
        drop(tx);
        let usage = test_usage();
        let segments = run_scribe(url, rx, &usage).await.unwrap();
        let texts: Vec<&str> = segments.iter().filter_map(|s| s["text"].as_str()).collect();
        assert_eq!(texts, ["part 1.", "part 2."]);
        assert_eq!(usage.sent_samples.swap(0, Ordering::Relaxed), 640_000);
        assert_eq!(server.await.unwrap(), (pcm_bytes(&samples), 2));
    }

    #[tokio::test]
    async fn a_tap_is_filled_up_to_what_elevenlabs_takes() {
        let (url, server) = fake_scribe(None).await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.2; 1_700]).unwrap();
        drop(tx);
        let usage = test_usage();
        assert_eq!(run_scribe(url, rx, &usage).await.unwrap().len(), 1);
        assert_eq!(usage.sent_samples.swap(0, Ordering::Relaxed), 1_700);
        assert_eq!(server.await.unwrap().0.len(), SCRIBE_MIN_COMMIT * 2);
    }

    #[tokio::test]
    async fn a_refusal_ends_the_stream_without_its_text() {
        let (url, _server) = fake_scribe(Some(r#"{"message_type":"rate_limited","error":"secret"}"#)).await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.2; 8_000]).unwrap();
        drop(tx);
        let usage = test_usage();
        let error = format!("{:#}", run_scribe(url, rx, &usage).await.unwrap_err());
        usage.sent_samples.store(0, Ordering::Relaxed);
        assert_eq!(error, "streaming refused: rate_limited");
    }

    #[tokio::test]
    async fn a_refused_stream_sends_the_whole_dictation() {
        let (url, _server) = fake_scribe(Some(r#"{"message_type":"rate_limited","error":"secret"}"#)).await;
        let (base, seen) = fake_clipy("200 OK").await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.2; 8_000]).unwrap();
        // Refused as soon as it opens, with more said after that.
        let progress = Progress::default();
        let usage = test_usage();
        let speak = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            tx.send(vec![0.4; 8_000]).unwrap();
            drop(tx);
        };
        let words = ["Clipy".to_string()];
        let (scribed, ()) = tokio::join!(scribe_or_whole(url, rx, &usage, &progress, clip_at(base), &words), speak);
        let Scribed::Whole(heard) = scribed.unwrap() else { panic!("the stream was refused") };
        assert_eq!(heard.segments[0]["text"], "Move it right.");
        assert!(heard.cleanup.is_none());
        assert_eq!(usage.sent_samples.load(Ordering::Relaxed), 0, "counted twice");
        assert!(progress.clip.load(Ordering::Relaxed), "the paste would not wait");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].0.starts_with("POST /api/stt/v1/listen?dictation=1&failed=rate_limited&press=press-1&"), "{}", seen[0].0);
        assert!(seen[0].0.contains("keyterm=Clipy"));
        assert_eq!(seen[0].1.len(), 44 + 16_000 * 2);
        assert_eq!(&seen[0].1[..4], b"RIFF");
        assert_eq!(seen[0].1[seen[0].1.len() - 2..], pcm_sample(0.4).to_le_bytes());
    }

    #[test]
    fn a_slow_connection_leaves_elevenlabs_alone_for_a_while() {
        let (slow, now) = (Slow(std::sync::Mutex::new(None)), Instant::now());
        assert!(!slow.is_on(now));
        slow.set(Some(now));
        assert!(slow.is_on(now + SLOW_FOR - Duration::from_secs(1)));
        assert!(!slow.is_on(now + SLOW_FOR));
        slow.set(None);
        assert!(!slow.is_on(now));
    }

    #[tokio::test]
    async fn a_stalled_stream_sends_the_whole_dictation_in_time() {
        // Accepts the connection and says nothing.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        let (base, seen) = fake_clipy("200 OK").await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.2; 8_000]).unwrap();
        drop(tx);
        let (usage, progress) = (test_usage(), Progress::default());
        let started = Instant::now();
        let clip = Clip { speech: Some("ar".into()), ..clip_at(base) };
        let scribed = scribe_or_whole(url, rx, &usage, &progress, clip, &[]).await;
        assert!(matches!(scribed.unwrap(), Scribed::Whole(_)));
        assert!(started.elapsed() < FINAL_WAIT);
        assert!(seen.lock().unwrap()[0].0.contains("failed=timeout"));
        assert!(seen.lock().unwrap()[0].0.contains("speech=ar"));
        assert!(SLOW.is_on(Instant::now()));
    }

    #[tokio::test]
    async fn a_stream_that_cannot_open_sends_the_whole_dictation() {
        // Hangs up on every connection. A port nobody listens on is no test of
        // this on Windows, which retries it for two seconds, past SCRIBE_WAIT.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { while listener.accept().await.is_ok() {} });
        let (base, seen) = fake_clipy("200 OK").await;
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(vec![0.2; 8_000]).unwrap();
        drop(tx);
        let (usage, progress) = (test_usage(), Progress::default());
        let clip = Clip { opus: true, ..clip_at(base) };
        let scribed = scribe_or_whole(url, rx, &usage, &progress, clip, &[]).await;
        assert!(matches!(scribed.unwrap(), Scribed::Whole(_)));
        let seen = seen.lock().unwrap();
        assert!(seen[0].0.contains("failed=closed"));
        assert_eq!(&seen[0].1[..4], b"OggS");
    }

    fn cleanup_at(base: &str, all: bool) -> Cleanup {
        Cleanup {
            http: reqwest::Client::new(),
            bases: ["http://127.0.0.1:1".into(), base.into()],
            bearer: "t".into(),
            words: vec!["Clipy".into()],
            all,
        }
    }

    /// Answers one cleanup with `status` and `body`, and returns what was asked.
    async fn fake_cleanup(status: &'static str, body: &'static str) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"}") {
                let mut chunk = [0; 4096];
                let n = socket.read(&mut chunk).await.unwrap();
                asked.extend_from_slice(&chunk[..n]);
            }
            let answer = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            socket.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8(asked).unwrap()
        });
        (base, server)
    }

    fn spoken(texts: &[&str]) -> Vec<Value> {
        texts.iter().map(|text| json!({ "startMs": 0, "endMs": 900, "text": text })).collect()
    }

    #[tokio::test]
    async fn a_correction_is_cleaned_even_when_the_direct_route_is_down() {
        let (base, server) = fake_cleanup("200 OK", r#"{"text":"Be there at 6:30."}"#).await;
        let cleaned = cleanup_at(&base, false).apply(spoken(&["Be there at 6:00.", "No, 6:30."])).await;
        assert_eq!(cleaned, vec![json!({ "startMs": 0, "endMs": 900, "text": "Be there at 6:30." })]);
        let asked = server.await.unwrap();
        assert!(asked.starts_with("POST /api/stt/v1/style "));
        for part in [r#""text":"Be there at 6:00. No, 6:30.""#, r#""mode":"cleanup""#, r#""keyterms":["Clipy"]"#] {
            assert!(asked.contains(part), "{part}");
        }
    }

    #[tokio::test]
    async fn words_stay_as_heard_when_the_cleanup_fails_or_is_not_needed() {
        let heard = spoken(&["Be there at 6:00. No, 6:30."]);
        let (base, _server) = fake_cleanup("502 Bad Gateway", "{}").await;
        assert_eq!(cleanup_at(&base, false).apply(heard.clone()).await, heard);
        let plain = spoken(&["Send the notes to Rahul."]);
        let (base, server) = fake_cleanup("200 OK", r#"{"text":"Send the notes to Rahul!"}"#).await;
        // The answer waiting there would show had it been asked.
        assert_eq!(cleanup_at(&base, false).apply(plain.clone()).await, plain);
        assert_eq!(cleanup_at(&base, true).apply(plain).await[0]["text"], "Send the notes to Rahul!");
        server.await.unwrap();
    }

    #[test]
    fn a_change_of_mind_is_spotted() {
        for text in [
            "Be there at 6:00. No, 6:30.",
            "Send it to Sam, I mean Rahul.",
            "Buy milk... eggs.",
            "It is not Tuesday but Wednesday.",
            "कल मिलते हैं",
        ] {
            assert!(corrects_itself(text), "{text}");
        }
        for text in ["Send the notes to Rahul.", "I know a waiter in Noida.", "Café à Hội An, Jürgen.", ""] {
            assert!(!corrects_itself(text), "{text}");
        }
    }

    #[test]
    fn a_long_dictation_is_cut_at_a_pause_or_before_elevenlabs_does_it() {
        let cut_at = |quiet: std::ops::Range<usize>| {
            let mut cuts = Cuts::default();
            (0..400).find(|i| cuts.after(&vec![if quiet.contains(i) { 0.001 } else { 0.2 }; SCRIBE_BLOCK]))
        };
        assert_eq!(cut_at(170..180), Some(175));
        // A short pause counts only later, and one before 15 s not at all.
        assert_eq!(cut_at(170..173), Some(299));
        assert_eq!(cut_at(250..253), Some(252));
        assert_eq!(cut_at(50..70), Some(299));
    }

    #[test]
    fn only_an_elevenlabs_stream_url_gets_the_token() {
        let grant = |url: &str| json!({ "scribe": { "url": url, "token": "a+b" } });
        assert_eq!(
            scribe_url(&grant("wss://api.elevenlabs.io/v1/speech-to-text/realtime?model_id=m")).as_deref(),
            Some("wss://api.elevenlabs.io/v1/speech-to-text/realtime?model_id=m&token=a%2Bb")
        );
        assert_eq!(scribe_url(&grant("ws://api.elevenlabs.io/v1")), None);
        assert_eq!(scribe_url(&grant("wss://elevenlabs.io.evil.example/v1")), None);
        assert_eq!(scribe_url(&json!({ "scribe": { "url": "wss://api.elevenlabs.io/v1" } })), None);
        assert_eq!(scribe_url(&json!({ "clip": { "id": "c" } })), None);
    }

    #[test]
    fn an_empty_clip_answer_has_no_words() {
        let heard = clip_words(&json!({"metadata": {"duration": 1.0}, "results": {"channels": [{"alternatives": [{"transcript": " "}]}]}}));
        assert!(heard.segments.is_empty());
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
        use crate::dictation_language::stream_choice;
        let body = token_request(&stream_choice(&[], Some("en_IN")), &["Codasera".to_string(), "codasera".into()]);
        assert_eq!(body["languages"], json!(["en-IN"]));
        assert_eq!(body["languageMode"], json!("auto"));
        assert_eq!(body["keyterms"], json!(["Codasera"]));
        assert_eq!(body["client"], json!(client_name()));
        assert_eq!(body["pieces"], json!(true));
        assert_eq!(body["scribe"], json!(true));
        assert_eq!(token_request(&stream_choice(&[], None), &[])["languages"], json!([]));
        let mixed = token_request(&stream_choice(&["en", "hi"], Some("en_IN")), &[]);
        assert_eq!(mixed["languages"], json!(["en-IN", "hi"]));
        assert_eq!(mixed["languageMode"], json!("mixed"));
        assert_eq!(token_request(&stream_choice(&["ar"], Some("en_IN")), &[])["languageMode"], json!("picked"));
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
