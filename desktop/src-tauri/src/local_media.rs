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
//! - it answers GET and HEAD for regular files inside `local-recordings`
//!   (the asset scope), resolved with symlinks followed, and nothing else;
//! - it honours `Range`, which the player needs to seek and to read an MP4
//!   whose index is at the end.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use tauri::{AppHandle, Manager, Runtime};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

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
    tauri::async_runtime::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                continue;
            };
            let root = accept_root.clone();
            let token = accept_token.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = serve(stream, &root, &token).await {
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
async fn serve(stream: TcpStream, root: &Path, token: &str) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read).take(16 * 1024);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).await?;
    let mut range = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("range") {
                range = Some(value.trim().to_string());
            }
        }
    }

    let mut parts = request_line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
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
        "HTTP/1.1 {status}\r\nContent-Type: {}\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n",
        content_type(&file)
    );
    if status.starts_with("206") {
        header.push_str(&format!("Content-Range: bytes {start}-{end}/{size}\r\n"));
    }
    header.push_str("\r\n");
    write.write_all(header.as_bytes()).await?;
    if method == "GET" && length > 0 {
        handle.seek(std::io::SeekFrom::Start(start)).await?;
        tokio::io::copy(&mut handle.take(length), &mut write).await?;
    }
    write.shutdown().await.ok();
    Ok(())
}

async fn respond_status(write: &mut tokio::net::tcp::OwnedWriteHalf, status: &str) -> Result<()> {
    let response = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    Ok(write.write_all(response.as_bytes()).await?)
}

/// The file `target` names, when it carries the token and resolves, symlinks
/// followed, to a regular file inside `root`.
fn resolve(root: &Path, token: &str, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next()?;
    let rest = path
        .strip_prefix('/')?
        .strip_prefix(token)?
        .strip_prefix('/')?;
    let mut relative = PathBuf::new();
    for segment in rest.split('/') {
        let segment = decode_segment(segment)?;
        // One normal component per segment: no "..", no "/" smuggled in.
        let mut components = Path::new(&segment).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) => relative.push(name),
            _ => return None,
        }
    }
    let file = std::fs::canonicalize(root.join(relative)).ok()?;
    (file.starts_with(root) && file.is_file()).then_some(file)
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
            let suffix: u64 = suffix.parse().ok()?;
            if suffix == 0 {
                return None;
            }
            (size.saturating_sub(suffix), size - 1)
        }
        (start, "") => (start.parse().ok()?, size - 1),
        (start, end) => (start.parse().ok()?, end.parse::<u64>().ok()?.min(size - 1)),
    };
    (start <= end && start < size).then_some((start, end))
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
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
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
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("secret.txt"), take.join("link.mp4")).unwrap();
            assert_eq!(resolve(&root, "tok", "/tok/take%20one/link.mp4"), None);
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
