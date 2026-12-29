//! Shared HTTP plumbing for the hosted providers. Errors name the provider
//! and the HTTP status only: response bodies can echo transcript text, and
//! request details carry the user's key, so neither is ever put in a message.

use std::io::{self, Read};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::blocking::{Client, RequestBuilder, Response};

use crate::error::{ProviderError, Result, SttError};
use crate::CancelToken;

/// Largest provider answer read into memory. A transcript of hours of speech is a few MB.
pub const MAX_RESPONSE_BYTES: u64 = 20 * 1024 * 1024;

/// One client for every provider call. Redirects are refused: requests carry
/// the user's key in headers, and a redirect must not take it to another host.
pub(crate) fn client() -> Result<Client> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(30))
        // Long enough to upload an hour of WAV on a slow link and wait for the answer.
        .timeout(Duration::from_secs(60 * 60))
        .user_agent(concat!("clipy-local-stt/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| {
            SttError::Provider(ProviderError::new(
                "transcription",
                None,
                Some("the HTTP client could not start"),
            ))
        })
}

/// Send on a helper thread so a cancel returns at once even while the
/// provider is still working; the abandoned request finishes in the
/// background and its answer is dropped.
fn send_cancellable(provider: &str, req: RequestBuilder, cancel: &CancelToken) -> Result<Response> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("clipy-stt-http".into())
        .spawn(move || {
            let _ = tx.send(req.send());
        })
        .map_err(SttError::Io)?;
    loop {
        cancel.check()?;
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(res)) => return Ok(res),
            Ok(Err(e)) => {
                cancel.check()?;
                let redirect = e.is_redirect() || e.status().is_some_and(|s| s.is_redirection());
                let detail = if e.is_timeout() {
                    "the provider did not answer in time"
                } else if redirect {
                    "the provider answered with a redirect"
                } else {
                    "the provider could not be reached"
                };
                return Err(ProviderError::new(provider, None, Some(detail))
                    .transient_if(!redirect)
                    .into());
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(ProviderError::new(
                    provider,
                    None,
                    Some("the provider could not be reached"),
                )
                .transient_if(true)
                .into())
            }
        }
    }
}

/// Send, turn a non-2xx answer into a ProviderError (the body is never
/// read), and read the body as JSON, failing past `MAX_RESPONSE_BYTES`.
pub(crate) fn request_json(
    provider: &str,
    req: RequestBuilder,
    cancel: &CancelToken,
) -> Result<serde_json::Value> {
    request_json_capped(provider, req, cancel, MAX_RESPONSE_BYTES)
}

/// Longest wait a `Retry-After` can ask for (`MAX_RETRY_WAIT_MS` in http.ts).
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

/// `request_json` for a request `build` makes, sent once more when the
/// provider answers 429 or 503: after its `Retry-After` (seconds or an HTTP
/// date, capped at 30 s; 1 s when absent or unreadable). A second 429 or 503,
/// and every other status, is the error as before. `build` makes the whole
/// request again, body included, because an upload streamed from a reader
/// cannot be sent twice. A cancel ends the wait.
pub(crate) fn request_json_retrying(
    provider: &str,
    cancel: &CancelToken,
    build: impl FnMut() -> Result<RequestBuilder>,
) -> Result<serde_json::Value> {
    let res = send_retrying(provider, cancel, build)?;
    read_json(provider, res, cancel, MAX_RESPONSE_BYTES)
}

/// `request_json_retrying` for Clipy's hosted transcription. Clipy's error
/// answers are `{err_code, err_msg}` written by Clipy for the user (sign in,
/// rate limits, monthly minutes), never transcript text, so the message is
/// read and shown. Anything else about the answer stays unread.
pub(crate) fn request_json_retrying_clipy(
    cancel: &CancelToken,
    build: impl FnMut() -> Result<RequestBuilder>,
) -> Result<serde_json::Value> {
    const PROVIDER: &str = "Clipy";
    let res = send_retrying(PROVIDER, cancel, build)?;
    let status = res.status().as_u16();
    if res.status().is_success() {
        return read_json(PROVIDER, res, cancel, MAX_RESPONSE_BYTES);
    }
    let message = clipy_error_message(res);
    cancel.check()?;
    Err(ProviderError::new(
        PROVIDER,
        None,
        Some(&clipy_error_detail(status, message.as_deref())),
    )
    .transient_if(crate::error::transient_status(status))
    .into())
}

/// Clipy's `err_msg` from an error answer: at most 4 KB read, one line, at
/// most 300 characters.
fn clipy_error_message(res: Response) -> Option<String> {
    let mut body = Vec::new();
    res.take(4 * 1024).read_to_end(&mut body).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&body).ok()?;
    let message = value["err_msg"].as_str()?;
    let message = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let message: String = message.chars().take(300).collect();
    (!message.is_empty()).then_some(message)
}

/// What a Clipy error answer tells the user.
pub(crate) fn clipy_error_detail(status: u16, message: Option<&str>) -> String {
    match (status, message) {
        // Clipy's own 401 text is written for API callers.
        (401, _) => "your Clipy sign-in has expired. Sign in to Clipy again".to_string(),
        (_, Some(message)) => message.trim_end_matches('.').to_string(),
        (429, None) => "too many requests, try again in a few minutes".to_string(),
        (status, None) => format!("Clipy answered HTTP {status}"),
    }
}

/// Send `build`'s request, once more after a 429 or 503 (see `request_json_retrying`).
fn send_retrying(
    provider: &str,
    cancel: &CancelToken,
    mut build: impl FnMut() -> Result<RequestBuilder>,
) -> Result<Response> {
    let mut res = send_cancellable(provider, build()?, cancel)?;
    if matches!(res.status().as_u16(), 429 | 503) {
        let wait = retry_after(
            res.headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()),
            SystemTime::now(),
        );
        drop(res);
        sleep(wait, cancel)?;
        res = send_cancellable(provider, build()?, cancel)?;
    }
    Ok(res)
}

/// How long a `Retry-After` header asks to wait (`retryAfterMs` in http.ts).
pub(crate) fn retry_after(header: Option<&str>, now: SystemTime) -> Duration {
    let value = header.unwrap_or("").trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        return value
            .parse::<u64>()
            .map_or(MAX_RETRY_WAIT, Duration::from_secs)
            .min(MAX_RETRY_WAIT);
    }
    if let Some(at) = http_date(value) {
        return at
            .duration_since(now)
            .unwrap_or(Duration::ZERO)
            .min(MAX_RETRY_WAIT);
    }
    Duration::from_secs(1)
}

/// An IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`), the form HTTP servers send.
fn http_date(value: &str) -> Option<SystemTime> {
    const WEEKDAYS: [&str; 7] = ["Sun,", "Mon,", "Tue,", "Wed,", "Thu,", "Fri,", "Sat,"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = value.split_ascii_whitespace().collect();
    let [weekday, day, month, year_str, time, "GMT"] = parts[..] else {
        return None;
    };
    if !WEEKDAYS.contains(&weekday)
        || year_str.len() != 4
        || !year_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let day: u64 = day.parse().ok()?;
    let month = MONTHS.iter().position(|m| *m == month)? as u64 + 1;
    let year: u64 = year_str.parse().ok()?;
    let max_day = match month {
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let mut hms = time.split(':').map(|p| p.parse::<u64>().ok());
    let (h, m, s) = (hms.next()??, hms.next()??, hms.next()??);
    if hms.next().is_some()
        || !(1..=max_day).contains(&day)
        || !(1970..=9999).contains(&year)
        || h > 23
        || m > 59
        || s > 60
    {
        return None;
    }
    // Days since 1970-01-01 (days_from_civil, H. Hinnant).
    let (y, mp) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let yoe = y % 400;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + day - 1;
    let days = (y / 400) * 146_097 + doe - 719_468;
    let secs = days
        .checked_mul(86_400)?
        .checked_add(h * 3_600 + m * 60 + s)?;
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

pub(crate) fn request_json_capped(
    provider: &str,
    req: RequestBuilder,
    cancel: &CancelToken,
    max_bytes: u64,
) -> Result<serde_json::Value> {
    let res = send_cancellable(provider, req, cancel)?;
    read_json(provider, res, cancel, max_bytes)
}

/// Turn a non-2xx answer into a ProviderError and read the body as JSON.
fn read_json(
    provider: &str,
    mut res: Response,
    cancel: &CancelToken,
    max_bytes: u64,
) -> Result<serde_json::Value> {
    let status = res.status();
    if !status.is_success() {
        return Err(ProviderError::new(provider, Some(status.as_u16()), None).into());
    }
    let too_large = || {
        SttError::from(ProviderError::new(
            provider,
            None,
            Some(&format!(
                "the answer was larger than {} MB",
                max_bytes / (1024 * 1024)
            )),
        ))
    };
    if res.content_length().is_some_and(|n| n > max_bytes) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        cancel.check()?;
        let n = match res.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                cancel.check()?;
                return Err(
                    ProviderError::new(provider, None, Some("the answer was cut off"))
                        .transient_if(true)
                        .into(),
                );
            }
        };
        if body.len() as u64 + n as u64 > max_bytes {
            return Err(too_large());
        }
        body.extend_from_slice(&buf[..n]);
    }
    serde_json::from_slice(&body).map_err(|_| {
        ProviderError::new(
            provider,
            Some(status.as_u16()),
            Some("the answer was not valid JSON"),
        )
        .into()
    })
}

/// A reader over an in-memory upload that stops once the token is cancelled,
/// so a long upload ends promptly.
pub(crate) struct CancelReader {
    data: io::Cursor<Vec<u8>>,
    cancel: CancelToken,
}

impl CancelReader {
    pub fn new(data: Vec<u8>, cancel: &CancelToken) -> Self {
        CancelReader {
            data: io::Cursor::new(data),
            cancel: cancel.clone(),
        }
    }
}

impl Read for CancelReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let n = buf.len().min(256 * 1024);
        self.data.read(&mut buf[..n])
    }
}

/// An upload body of known length that honours cancellation.
pub(crate) fn upload_body(data: Vec<u8>, cancel: &CancelToken) -> reqwest::blocking::Body {
    let len = data.len() as u64;
    reqwest::blocking::Body::sized(CancelReader::new(data, cancel), len)
}

/// A multipart file part of known length that honours cancellation.
pub(crate) fn file_part(
    data: Vec<u8>,
    file_name: &str,
    mime: &str,
    cancel: &CancelToken,
) -> Result<reqwest::blocking::multipart::Part> {
    let len = data.len() as u64;
    reqwest::blocking::multipart::Part::reader_with_length(CancelReader::new(data, cancel), len)
        .file_name(file_name.to_string())
        .mime_str(mime)
        .map_err(|_| SttError::InvalidInput("bad MIME type".into()))
}

/// Sleep in small steps so a cancel is noticed.
pub(crate) fn sleep(d: Duration, cancel: &CancelToken) -> Result<()> {
    let step = Duration::from_millis(50);
    let mut left = d;
    while !left.is_zero() {
        cancel.check()?;
        let s = left.min(step);
        thread::sleep(s);
        left -= s;
    }
    cancel.check()
}
