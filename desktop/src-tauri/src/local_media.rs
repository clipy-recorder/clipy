//! Plays recordings in the Linux library and viewer.
//!
//! WebKitGTK's media player reads only `http`, `https` and `blob` URLs
//! through WebKit (plus `file`, which a page served from Tauri's own scheme
//! may not load), never Tauri's `asset://`: the player stops with
//! FormatError and stays black. So on Linux the recordings the library and
//! the viewer play are served over loopback HTTP instead, by a server that
//! starts the first time a player asks for one:
//!
//! - it listens on 127.0.0.1 only, on a port the system picks;
//! - every path starts with a random 256-bit token made at start, so another
//!   local user who finds the port cannot guess a URL;
//! - it answers GET and HEAD for media files (MP4, M4A, JPEG) inside
//!   `local-recordings` (the asset scope), resolved with symlinks followed,
//!   and nothing else: no transcripts, no metadata;
//! - it only answers requests whose `Host` is its own loopback address, so a
//!   web page that rebinds a domain name to 127.0.0.1 gets nothing;
//! - it holds at most [`MAX_CONNECTIONS`] connections and drops one that has
//!   not sent its headers within [`HEADER_TIMEOUT`];
//! - it honours `Range`, which the player needs to seek and to read an MP4
//!   whose index is at the end.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use tauri::{AppHandle, Manager, Runtime};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The player opens a few connections per take (one per range); this leaves
/// plenty of room while keeping a misbehaving local client from using up
/// the app's file descriptors.
const MAX_CONNECTIONS: usize = 32;
/// How long a connection may take to send its request headers.
const HEADER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// How long one write of the body may wait on a player that does not read.
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

struct Server {
    port: u16,
    token: String,
    root: PathBuf,
}

static SERVER: tokio::sync::OnceCell<Server> = tokio::sync::OnceCell::const_new();

/// The loopback URL a `<video>` plays `path` from. `path` must be a file in
/// `local-recordings`.
#[tauri::command]
pub async fn local_media_url(app: AppHandle, path: String) -> Result<String, String> {
    let server = SERVER
        .get_or_try_init(|| start(&app))
        .await
        .map_err(|err| format!("{err:#}"))?;
    let file = std::fs::canonicalize(&path).map_err(|err| format!("{path}: {err}"))?;
    let relative = file
        .strip_prefix(&server.root)
        .map_err(|_| "Only recordings in the local library can be played.".to_string())?;
    Ok(format!(
        "http://127.0.0.1:{}/{}/{}",
        server.port,
        server.token,
        encode_path(relative)
    ))
}

async fn start<R: Runtime>(app: &AppHandle<R>) -> Result<Server> {
    let root = app
        .path()
        .app_data_dir()
        .context("resolve the app data folder")?
        .join("local-recordings");
    std::fs::create_dir_all(&root).context("create local-recordings")?;
    let root = std::fs::canonicalize(&root).context("resolve local-recordings")?;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("listen on loopback for the media player")?;
    let port = listener.local_addr()?.port();
    let token = random_token();
    let accept_root = root.clone();
    let accept_token = token.clone();
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    tauri::async_runtime::spawn(async move {
        let mut backoff = std::time::Duration::from_millis(50);
        loop {
            let Ok(permit) = std::sync::Arc::clone(&slots).acquire_owned().await else {
                return;
            };
            let stream = match listener.accept().await {
                Ok((stream, _)) => {
                    backoff = std::time::Duration::from_millis(50);
                    stream
                }
                Err(err) => {
                    // EMFILE and friends leave the socket readable, so
                    // retrying at once would spin; wait, longer each time.
                    tracing::warn!("media server accept failed: {err}");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(std::time::Duration::from_secs(2));
                    continue;
                }
            };
            let root = accept_root.clone();
            let token = accept_token.clone();
            tauri::async_runtime::spawn(async move {
                let _permit = permit;
                if let Err(err) = serve(stream, &root, &token, port).await {
                    tracing::debug!("media request: {err:#}");
                }
            });
        }
    });
    tracing::info!(port, "serving recordings to the media player on loopback");
    Ok(Server { port, token, root })
}

fn random_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One request per connection: the player opens a new one for every range.
async fn serve(stream: TcpStream, root: &Path, token: &str, port: u16) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read).take(16 * 1024);
    let head = tokio::time::timeout(HEADER_TIMEOUT, async {
        let mut request_line = String::new();
        reader.read_line(&mut request_line).await?;
        let (mut range, mut host) = (None, None);
        let mut duplicate = false;
        let mut complete = request_line.ends_with('\n');
        while complete {
            let mut line = String::new();
            if reader.read_line(&mut line).await? == 0 {
                complete = false;
                break;
            }
            if !line.ends_with('\n') {
                // Cut off by the size limit (or the peer) mid-line.
                complete = false;
                break;
            }
            if line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim();
                let slot = if name.eq_ignore_ascii_case("range") {
                    &mut range
                } else if name.eq_ignore_ascii_case("host") {
                    &mut host
                } else {
                    continue;
                };
                duplicate |= slot.replace(value.trim().to_string()).is_some();
            }
        }
        anyhow::Ok((request_line, range, host, duplicate, complete))
    })
    .await;
    let Ok(head) = head else {
        return respond_status(&mut write, "408 Request Timeout").await;
    };
    let (request_line, range, host, duplicate, complete) = head?;
    if !complete {
        respond_status(&mut write, "431 Request Header Fields Too Large").await?;
        // Closing with the rest of the head unread would reset the
        // connection, and the client could lose the answer: read it away
        // first, briefly.
        write.shutdown().await.ok();
        let mut rest = reader.into_inner().take(1024 * 1024);
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            tokio::io::copy(&mut rest, &mut tokio::io::sink()),
        )
        .await;
        return Ok(());
    }
    if duplicate {
        // Two Hosts or two Ranges: refuse rather than guess which one counts.
        return respond_status(&mut write, "400 Bad Request").await;
    }

    let mut parts = request_line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if !host_is_loopback(host.as_deref(), port) {
        return respond_status(&mut write, "421 Misdirected Request").await;
    }
    if method != "GET" && method != "HEAD" {
        return respond_status(&mut write, "405 Method Not Allowed").await;
    }
    let Some(file) = resolve(root, token, target) else {
        return respond_status(&mut write, "404 Not Found").await;
    };
    let mut handle = tokio::fs::File::open(&file).await?;
    let size = handle.metadata().await?.len();
    let (status, start, end) = match range.as_deref().map(|r| parse_range(r, size)) {
        None => ("200 OK", 0, size.saturating_sub(1)),
        Some(Some((start, end))) => ("206 Partial Content", start, end),
        Some(None) => {
            let header = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            return Ok(write.write_all(header.as_bytes()).await?);
        }
    };
    let length = if size == 0 { 0 } else { end - start + 1 };
    let mut header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n",
        content_type(&file)
    );
    if status.starts_with("206") {
        header.push_str(&format!("Content-Range: bytes {start}-{end}/{size}\r\n"));
    }
    header.push_str("\r\n");
    write.write_all(header.as_bytes()).await?;
    if method == "GET" && length > 0 {
        handle.seek(std::io::SeekFrom::Start(start)).await?;
        // A player that stops reading must not hold the file and the
        // connection slot forever: give up once a write stalls.
        let mut remaining = length;
        let mut chunk = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let want = chunk
                .len()
                .min(usize::try_from(remaining).unwrap_or(usize::MAX));
            let read = handle.read(&mut chunk[..want]).await?;
            if read == 0 {
                break;
            }
            tokio::time::timeout(WRITE_TIMEOUT, write.write_all(&chunk[..read]))
                .await
                .context("the player stopped reading")??;
            remaining -= read as u64;
        }
    }
    write.shutdown().await.ok();
    Ok(())
}

async fn respond_status(write: &mut tokio::net::tcp::OwnedWriteHalf, status: &str) -> Result<()> {
    let response = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    Ok(write.write_all(response.as_bytes()).await?)
}

/// Whether `Host` names this server: `127.0.0.1:<port>` (or `localhost`),
/// as the URLs [`local_media_url`] hands out do.
fn host_is_loopback(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    let port = port.to_string();
    ["127.0.0.1", "localhost"].iter().any(|name| {
        host.strip_prefix(name).and_then(|r| r.strip_prefix(':')) == Some(port.as_str())
    })
}

/// Compares in time that does not depend on where the inputs differ.
fn same_token(given: &str, token: &str) -> bool {
    given.len() == token.len()
        && given
            .bytes()
            .zip(token.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// The file `target` names, when it carries the token and resolves, symlinks
/// followed, to a media file inside `root`.
fn resolve(root: &Path, token: &str, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next()?;
    let (given, rest) = path.strip_prefix('/')?.split_once('/')?;
    if !same_token(given, token) {
        return None;
    }
    let mut relative = PathBuf::new();
    for segment in rest.split('/') {
        let segment = decode_segment(segment)?;
        // One normal component per segment: no "..", no "/" smuggled in.
        let mut components = Path::new(&segment).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) if !segment.chars().any(char::is_control) => {
                relative.push(name)
            }
            _ => return None,
        }
    }
    let file = std::fs::canonicalize(root.join(relative)).ok()?;
    let media = content_type(&file) != "application/octet-stream";
    (media && file.starts_with(root) && file.is_file()).then_some(file)
}

/// `bytes=start-end`, `bytes=start-` or `bytes=-suffix`, clamped to the file;
/// `None` when it cannot be satisfied. One range only.
fn parse_range(value: &str, size: u64) -> Option<(u64, u64)> {
    let spec = value.strip_prefix("bytes=")?.trim();
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    let (start, end) = match (start.trim(), end.trim()) {
        ("", suffix) => {
            let suffix = digits(suffix)?;
            if suffix == 0 {
                return None;
            }
            (size.saturating_sub(suffix), size - 1)
        }
        (start, "") => (digits(start)?, size - 1),
        (start, end) => (digits(start)?, digits(end)?.min(size - 1)),
    };
    (start <= end && start < size).then_some((start, end))
}

/// A decimal number of digits only (`u64::from_str` also takes a `+`).
fn digits(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("mp4") => "video/mp4",
        Some(ext) if ext.eq_ignore_ascii_case("m4a") => "audio/mp4",
        Some(ext) if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") => {
            "image/jpeg"
        }
        _ => "application/octet-stream",
    }
}

fn encode_path(relative: &Path) -> String {
    relative
        .components()
        .map(|c| encode_segment(&c.as_os_str().to_string_lossy()))
        .collect::<Vec<_>>()
        .join("/")
}

fn encode_segment(segment: &str) -> String {
    let mut out = String::new();
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn decode_segment(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            out.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_clamped_to_the_file() {
        assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(parse_range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_range("bytes=-500", 100), Some((0, 99)));
        assert_eq!(parse_range("bytes=100-", 100), None);
        assert_eq!(parse_range("bytes=20-10", 100), None);
        assert_eq!(parse_range("bytes=0-1,5-6", 100), None);
        assert_eq!(parse_range("items=0-1", 100), None);
        assert_eq!(parse_range("bytes=0-", 0), None);
        assert_eq!(parse_range("bytes=+1-5", 100), None);
        assert_eq!(parse_range("bytes=1-+5", 100), None);
        assert_eq!(parse_range("bytes=-+5", 100), None);
    }

    async fn request(port: u16, raw: String) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        // The server may stop reading (and reset) before a huge head is sent.
        let _ = stream.write_all(raw.as_bytes()).await;
        // A refused request can end in a reset once the server closes with
        // bytes unread: keep what arrived before it.
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stream.read(&mut buf).await {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[tokio::test]
    async fn serves_ranges_over_http_only_to_its_own_host() {
        let base = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(base.path()).unwrap();
        std::fs::create_dir_all(root.join("take")).unwrap();
        std::fs::write(root.join("take/recording.mp4"), b"0123456789").unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let serve_root = root.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let root = serve_root.clone();
                tokio::spawn(async move { serve(stream, &root, "tok", port).await.ok() });
            }
        });

        let ok = request(
            port,
            format!("GET /tok/take/recording.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nRange: bytes=2-4\r\n\r\n"),
        )
        .await;
        assert!(ok.starts_with("HTTP/1.1 206"), "{ok}");
        assert!(ok.contains("Content-Range: bytes 2-4/10"), "{ok}");
        assert!(ok.ends_with("\r\n\r\n234"), "{ok}");

        let rebound = request(
            port,
            "GET /tok/take/recording.mp4 HTTP/1.1\r\nHost: evil.example\r\n\r\n".to_string(),
        )
        .await;
        assert!(rebound.starts_with("HTTP/1.1 421"), "{rebound}");

        let wrong_token = request(
            port,
            format!("GET /nope/take/recording.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
        )
        .await;
        assert!(wrong_token.starts_with("HTTP/1.1 404"), "{wrong_token}");

        let two_hosts = request(
            port,
            format!("GET /tok/take/recording.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nHost: evil.example\r\n\r\n"),
        )
        .await;
        assert!(two_hosts.starts_with("HTTP/1.1 400"), "{two_hosts}");

        let huge = request(
            port,
            format!(
                "GET /tok/take/recording.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Pad: {}\r\n\r\n",
                "a".repeat(20_000)
            ),
        )
        .await;
        assert!(huge.starts_with("HTTP/1.1 431"), "{huge}");
    }

    #[test]
    fn only_its_own_loopback_host_is_answered() {
        assert!(host_is_loopback(Some("127.0.0.1:4242"), 4242));
        assert!(host_is_loopback(Some("localhost:4242"), 4242));
        assert!(!host_is_loopback(Some("127.0.0.1:4243"), 4242));
        assert!(!host_is_loopback(Some("127.0.0.1"), 4242));
        assert!(!host_is_loopback(Some("evil.example:4242"), 4242));
        assert!(!host_is_loopback(Some("127.0.0.1.evil.example:4242"), 4242));
        assert!(!host_is_loopback(None, 4242));
    }

    #[test]
    fn only_files_inside_the_root_with_the_token_resolve() {
        let base = std::env::temp_dir().join(format!("clipy-media-{}", random_token()));
        let root = base.join("local-recordings");
        let take = root.join("take one");
        std::fs::create_dir_all(&take).unwrap();
        std::fs::write(take.join("recording.mp4"), b"mp4").unwrap();
        std::fs::write(base.join("secret.txt"), b"no").unwrap();
        let root = std::fs::canonicalize(&root).unwrap();

        let url_path = format!("/tok/{}", encode_path(Path::new("take one/recording.mp4")));
        assert_eq!(url_path, "/tok/take%20one/recording.mp4");
        assert_eq!(
            resolve(&root, "tok", &url_path),
            Some(root.join("take one/recording.mp4"))
        );
        assert_eq!(resolve(&root, "bad", &url_path), None);
        assert_eq!(resolve(&root, "tok", "/tok/../secret.txt"), None);
        assert_eq!(resolve(&root, "tok", "/tok/%2E%2E/secret.txt"), None);
        assert_eq!(
            resolve(&root, "tok", "/tok/take%20one%2F..%2F..%2Fsecret.txt"),
            None
        );
        assert_eq!(resolve(&root, "tok", "/tok/take%20one"), None);
        std::fs::write(take.join("transcript.json"), b"{}").unwrap();
        assert_eq!(
            resolve(&root, "tok", "/tok/take%20one/transcript.json"),
            None
        );
        assert_eq!(resolve(&root, "to", &url_path), None);
        assert_eq!(decode_segment("%+1"), None);
        assert_eq!(decode_segment("a%2"), None);
        assert_eq!(
            resolve(&root, "tok", "/tok/take%20one/rec%00ording.mp4"),
            None
        );
        assert_eq!(resolve(&root, "tok", "/tok/take%0Aone/recording.mp4"), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("secret.txt"), take.join("link.mp4")).unwrap();
            assert_eq!(resolve(&root, "tok", "/tok/take%20one/link.mp4"), None);
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
