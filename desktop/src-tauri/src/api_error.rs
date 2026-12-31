//! Structured refusals from the Clipy API.
//!
//! Every `/api/videos/raw-upload/*` route answers a rejection with a JSON body
//! shaped `{ error, code, ... }`, where `error` is a sentence written for the
//! user. Until this module existed the uploader did `bail!("initiate failed
//! ({status}): {body}")`, so the recorder's error line showed the whole JSON
//! document — an owner hit exactly that on the free-quota 403 and saw a wall of
//! `{"error":"You've made 3 recordings…","code":"pro_required","level":…}`
//! under the Start button.
//!
//! `ApiRefusal` keeps the parsed pieces so:
//!   - `Display` is the server's sentence and nothing else, which is what the
//!     tray, the agent bridge and any `{err:#}` log line end up printing;
//!   - `code`/`level`/`quota` survive the `anyhow` context chain, so
//!     `commands::start_recording` can hand the webview a real gate card
//!     instead of red text.
//!
//! Because callers wrap this in `.context(...)`, never read the formatted error
//! string to classify a failure — walk the chain with [`refusal_of`].

use serde::Serialize;

/// A non-success HTTP answer that carried (or should have carried) a
/// user-facing explanation.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiRefusal {
    pub status: u16,
    /// The sentence to show a human. Always non-empty.
    pub message: String,
    /// Machine tag, e.g. `pro_required`, `upgrade_required`.
    pub code: Option<String>,
    /// For `pro_required`: `soft` | `hard` | `quota`.
    pub level: Option<String>,
    /// Free-tier usage numbers, passed through untouched so the UI can draw a
    /// meter. Deliberately opaque here — the desktop app must not need a
    /// release every time the server adds a field.
    pub quota: Option<serde_json::Value>,
    /// Which upload request was refused (`initiate`, `chunk`, `finalize`,
    /// `complete`), from the `what` the caller names. Telemetry only, so it
    /// stays out of the webview's error object.
    #[serde(skip)]
    pub step: String,
}

impl std::fmt::Display for ApiRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiRefusal {}

/// Longest raw body we will ever quote back when the server said nothing
/// parseable. Enough to debug an HTML error page from a proxy edge, short
/// enough not to become the wall of text this module exists to prevent.
const MAX_RAW_BODY: usize = 200;

#[derive(serde::Deserialize)]
struct ErrorBody {
    #[serde(default)]
    error: Option<String>,
    /// Some routes (and most proxies) say `message` instead.
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    quota: Option<serde_json::Value>,
}

impl ApiRefusal {
    /// Parse a failed response body. `what` names the step ("initiate",
    /// "finalize") and is used only to build a fallback sentence when the body
    /// carried no message of its own.
    pub fn parse(status: u16, body: &str, what: &str) -> Self {
        let parsed: Option<ErrorBody> = serde_json::from_str(body).ok();

        let message = parsed
            .as_ref()
            .and_then(|b| b.error.as_deref().or(b.message.as_deref()))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| fallback_message(status, body, what));

        Self {
            status,
            message,
            code: parsed.as_ref().and_then(|b| b.code.clone()),
            level: parsed.as_ref().and_then(|b| b.level.clone()),
            quota: parsed.and_then(|b| b.quota),
            step: step_of(what),
        }
    }

    pub fn is_auth(&self) -> bool {
        self.status == 401
    }
}

/// The request a `what` names, without its detail: `chunk 12` is `chunk`.
/// Lowercase word characters only, so it is always a valid telemetry slug;
/// `unknown` when nothing is left.
fn step_of(what: &str) -> String {
    let step: String = what
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(40)
        .collect::<String>()
        .to_ascii_lowercase();
    if step.is_empty() {
        "unknown".to_string()
    } else {
        step
    }
}

/// Server refusal codes for an upload the server has already let go of (the
/// session expired, was sealed or aborted): not a Clipy fault anyone can act
/// on. They still reach PostHog as failed recordings; they only stay out of
/// Sentry, where each one opened an issue.
pub const EXPECTED_REFUSAL_CODES: &[&str] = &["invalid_session"];

/// Whether the error chain holds a refusal whose code is in
/// [`EXPECTED_REFUSAL_CODES`].
pub fn is_expected_refusal(err: &anyhow::Error) -> bool {
    refusal_of(err)
        .and_then(|refusal| refusal.code.as_deref())
        .is_some_and(|code| EXPECTED_REFUSAL_CODES.contains(&code))
}

/// What to say when the server refused without an explanation — a proxy 502, an
/// HTML challenge page, an empty body. Each branch names something the user can
/// act on; the raw body is appended (clipped) only when it might be a clue.
fn fallback_message(status: u16, body: &str, what: &str) -> String {
    let base = match status {
        401 => "Your Clipy session has expired. Sign in again to keep recording.".to_string(),
        403 => "Clipy turned down this recording. Check your plan at https://clipy.online/pricing.".to_string(),
        413 => "This recording is too large to upload.".to_string(),
        426 => "This version of Clipy can no longer upload. Update from the tray menu (\"Check for updates…\").".to_string(),
        429 => "Clipy is rate-limiting uploads right now. Try again in a moment.".to_string(),
        500..=599 => format!("Clipy's servers had a problem ({status}). Your recording is safe on this Mac — try again in a moment."),
        _ => format!("Upload {what} failed ({status})."),
    };

    let snippet = body.trim();
    if snippet.is_empty() {
        return base;
    }
    let clipped: String = snippet.chars().take(MAX_RAW_BODY).collect();
    let ellipsis = if snippet.chars().count() > MAX_RAW_BODY {
        "…"
    } else {
        ""
    };
    format!("{base} (server said: {clipped}{ellipsis})")
}

/// Find the refusal inside an `anyhow` chain, past any `.context(...)` layers.
pub fn refusal_of(err: &anyhow::Error) -> Option<&ApiRefusal> {
    err.chain().find_map(|cause| cause.downcast_ref::<ApiRefusal>())
}

/// Whether the error chain holds a request that never reached the server: a
/// DNS lookup that failed ("No such host is known", os error 11001 on
/// Windows), no route, a refused connection. A typed check on reqwest's own
/// error, kept through `.context()` layers, never a match on the text.
pub fn is_offline(err: &anyhow::Error) -> bool {
    refusal_of(err).is_none()
        && err
            .chain()
            .any(|cause| cause.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect()))
}

/// Whether the error chain holds a TLS failure: the connection reached
/// something, but its certificate was refused. On a work network that
/// inspects HTTPS (Zscaler, Netskope, a corporate VPN) this is a root the
/// computer does not trust, or a proxy that refuses the handshake. Since
/// 1.1.109 the app trusts the operating system's roots, so what is left is a
/// network that still blocks Clipy.
///
/// Check this before [`is_offline`]: reqwest reports a failed handshake as a
/// connect error too, so the offline check alone would tell these users to
/// connect to the internet while their browser works fine.
pub fn is_certificate_blocked(err: &anyhow::Error) -> bool {
    refusal_of(err).is_none() && err.chain().any(cause_is_tls)
}

fn cause_is_tls(cause: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(cause);
    while let Some(current) = next {
        if is_tls_error(current) {
            return true;
        }
        next = current.source();
    }
    false
}

/// Whether this one error is a rustls failure, looking inside custom
/// `io::Error`s, which hide their payload from `source()`. hyper nests two
/// of them: `Custom { kind: Other, error: Custom { kind: InvalidData, error:
/// InvalidCertificate(..) } }`, so one level is not enough.
pub(crate) fn is_tls_error(cause: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = cause;
    // Bounded: a custom io::Error can only nest so deep in practice.
    for _ in 0..8 {
        if current.downcast_ref::<rustls::Error>().is_some() {
            return true;
        }
        match current
            .downcast_ref::<std::io::Error>()
            .and_then(|io| io.get_ref())
        {
            Some(inner) => current = inner,
            None => return false,
        }
    }
    false
}

/// The sentence to put in front of a user for any error. A structured refusal
/// contributes only its own message — the `.context()` breadcrumbs above it
/// ("start streaming upload: initiate raw streaming upload: …") are debugging
/// aids, not copy.
pub fn user_message(err: &anyhow::Error) -> String {
    match refusal_of(err) {
        Some(refusal) => refusal.message.clone(),
        None => format!("{err:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_that_cannot_connect_reads_as_offline() {
        // Port 1 on loopback: nothing listens, so the connect itself fails,
        // as it does when DNS or the network is gone.
        let err = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post("http://127.0.0.1:1/api/videos/raw-upload/initiate")
            .send()
            .await
            .unwrap_err();
        let wrapped = anyhow::Error::new(err)
            .context("initiate request")
            .context("initiate raw streaming upload")
            .context("start recovery upload");
        assert!(is_offline(&wrapped));
        assert!(!is_offline(&anyhow::anyhow!("error sending request: dns error")));
        let refused: anyhow::Error = ApiRefusal::parse(403, QUOTA_BODY, "initiate").into();
        assert!(!is_offline(&refused.context("start streaming upload")));
    }

    /// An HTTPS server on loopback whose certificate is signed by a root no
    /// one installed on this computer, as a work network's HTTPS inspection
    /// looks to an app that does not trust its root. Made in memory, so no
    /// key is committed. Answers one handshake, then closes.
    async fn untrusted_https_server() -> u16 {
        use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
        use std::sync::Arc;
        let root_key = rcgen::KeyPair::generate().unwrap();
        let mut root = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        root.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        root.distinguished_name
            .push(rcgen::DnType::CommonName, "Clipy Test Inspection Root");
        let root = root.self_signed(&root_key).unwrap();
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf = rcgen::CertificateParams::new(vec!["localhost".to_string()])
            .unwrap()
            .signed_by(&leaf_key, &root, &root_key)
            .unwrap();
        let cert = leaf.der().clone();
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                // The client refuses the certificate, so this fails; that is
                // the point.
                let _ = acceptor.accept(stream).await;
            }
        });
        port
    }

    #[tokio::test]
    async fn an_untrusted_certificate_reads_as_blocked_not_offline() {
        let port = untrusted_https_server().await;
        // The app's own reqwest build: certificates checked by the operating
        // system, which has never seen this root.
        let err = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("https://localhost:{port}/api/videos/raw-upload/initiate"))
            .send()
            .await
            .unwrap_err();
        let wrapped = anyhow::Error::new(err)
            .context("initiate request")
            .context("initiate raw streaming upload");
        // What an inspecting proxy's re-signed certificate gets.
        assert!(format!("{wrapped:#}").contains("UnknownIssuer"), "{wrapped:#}");
        assert!(is_certificate_blocked(&wrapped), "{wrapped:#}");
        // reqwest calls a failed handshake a connect error, which is why the
        // certificate check has to come first everywhere.
        assert!(is_offline(&wrapped));

        let failure = crate::capture::failure::initiate_failure(wrapped);
        let failure = crate::capture::failure::of(&failure).expect("typed failure");
        assert_eq!(failure.message(), crate::capture::failure::NETWORK_BLOCKED_START);
        assert_eq!(failure.reason, "upload_initiate_failed");
        assert_eq!(failure.error_name.as_deref(), Some("certificate"));
    }

    #[tokio::test]
    async fn a_closed_port_is_offline_not_blocked() {
        let err = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post("http://127.0.0.1:1/api/videos/raw-upload/initiate")
            .send()
            .await
            .unwrap_err();
        let wrapped = anyhow::Error::new(err).context("initiate request");
        assert!(!is_certificate_blocked(&wrapped));
        let failure = crate::capture::failure::initiate_failure(wrapped);
        assert_eq!(
            crate::capture::failure::of(&failure).unwrap().message(),
            crate::capture::failure::OFFLINE_START
        );
    }

    #[test]
    fn a_rustls_error_inside_an_io_error_is_found() {
        use std::io::{Error, ErrorKind};
        let tls = anyhow::Error::new(Error::new(
            ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
        ))
        .context("chunk upload");
        assert!(is_certificate_blocked(&tls));
        assert!(!is_certificate_blocked(&anyhow::anyhow!("invalid peer certificate: UnknownIssuer")));
        let refused: anyhow::Error = ApiRefusal::parse(403, QUOTA_BODY, "initiate").into();
        assert!(!is_certificate_blocked(&refused));
    }

    #[test]
    fn the_network_blocked_sentences_have_translations() {
        use crate::capture::failure::{NETWORK_BLOCKED_RECOVER, NETWORK_BLOCKED_START};
        assert!(crate::i18n::has_error_code(NETWORK_BLOCKED_START));
        assert!(crate::i18n::has_error_code(NETWORK_BLOCKED_RECOVER));
        for sentence in [NETWORK_BLOCKED_START, NETWORK_BLOCKED_RECOVER] {
            assert!(!sentence.contains('\u{2014}'), "no em dashes in UI copy");
        }
    }

    const QUOTA_BODY: &str = r#"{"error":"You've made 3 recordings and recorded 2h 0m — both free allowances are used up. Upgrade to Clipy Pro at https://clipy.online/pricing to keep recording.","code":"pro_required","level":"quota","quota":{"pro":false,"recordings":{"used":3,"limit":3,"remaining":0,"ratio":1},"minutes":{"used":120,"limit":120,"remaining":0,"ratio":1},"exceeded":true,"breach":"both"}}"#;

    #[test]
    fn quota_refusal_shows_only_the_sentence() {
        let refusal = ApiRefusal::parse(403, QUOTA_BODY, "initiate");
        assert!(refusal.message.starts_with("You've made 3 recordings"));
        assert!(!refusal.message.contains('{'));
        assert_eq!(refusal.code.as_deref(), Some("pro_required"));
        assert_eq!(refusal.level.as_deref(), Some("quota"));
        assert_eq!(
            refusal.quota.as_ref().unwrap()["recordings"]["used"],
            serde_json::json!(3)
        );
    }

    #[test]
    fn refusal_survives_context_layers() {
        let err = anyhow::Error::new(ApiRefusal::parse(403, QUOTA_BODY, "initiate"))
            .context("initiate raw streaming upload")
            .context("start streaming upload");
        let found = refusal_of(&err).expect("refusal should survive context");
        assert_eq!(found.level.as_deref(), Some("quota"));
        // The whole point: the user sentence carries no breadcrumbs.
        assert!(!user_message(&err).contains("start streaming upload"));
    }

    #[test]
    fn unparseable_body_falls_back_to_a_readable_sentence() {
        let refusal = ApiRefusal::parse(502, "<html>bad gateway</html>", "finalize");
        assert!(refusal.message.starts_with("Clipy's servers had a problem (502)"));
        assert!(refusal.message.contains("bad gateway"));
        assert!(refusal.code.is_none());
    }

    #[test]
    fn a_long_opaque_body_is_clipped() {
        let body = "x".repeat(5_000);
        let refusal = ApiRefusal::parse(500, &body, "chunk");
        assert!(refusal.message.chars().count() < MAX_RAW_BODY + 200);
        assert!(refusal.message.ends_with("…)"));
    }

    #[test]
    fn empty_body_says_something_useful() {
        let refusal = ApiRefusal::parse(401, "", "initiate");
        assert!(refusal.is_auth());
        assert_eq!(
            refusal.message,
            "Your Clipy session has expired. Sign in again to keep recording."
        );
    }

    #[test]
    fn json_without_a_message_still_falls_back() {
        let refusal = ApiRefusal::parse(400, r#"{"code":"bad_request"}"#, "chunk");
        assert!(refusal.message.starts_with("Upload chunk failed (400)"));
        assert_eq!(refusal.code.as_deref(), Some("bad_request"));
    }

    #[test]
    fn the_refused_step_is_kept_without_its_detail() {
        assert_eq!(ApiRefusal::parse(400, "{}", "chunk 12").step, "chunk");
        assert_eq!(ApiRefusal::parse(403, QUOTA_BODY, "initiate").step, "initiate");
        assert_eq!(ApiRefusal::parse(500, "", "finalize").step, "finalize");
        assert_eq!(ApiRefusal::parse(500, "", "Complete!").step, "complete");
        assert_eq!(ApiRefusal::parse(500, "", "  ").step, "unknown");
        // Telemetry only: the webview's error object does not change.
        let json = serde_json::to_value(ApiRefusal::parse(400, "{}", "chunk 3")).unwrap();
        assert!(json.get("step").is_none());
    }

    #[test]
    fn an_invalid_session_is_an_expected_refusal() {
        let body = r#"{"error":"Invalid upload session","code":"invalid_session"}"#;
        let err = anyhow::Error::new(ApiRefusal::parse(400, body, "chunk 4"))
            .context("uploading chunk");
        assert!(is_expected_refusal(&err));
        let other: anyhow::Error =
            ApiRefusal::parse(400, r#"{"code":"missing_file"}"#, "chunk 4").into();
        assert!(!is_expected_refusal(&other));
        assert!(!is_expected_refusal(&anyhow::anyhow!("Invalid upload session")));
    }

    #[test]
    fn plain_errors_keep_their_full_context_chain() {
        let err = anyhow::anyhow!("socket closed").context("initiate request");
        assert_eq!(user_message(&err), "initiate request: socket closed");
    }
}
