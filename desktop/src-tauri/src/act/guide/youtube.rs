//! A YouTube tutorial's title and captions, read with yt-dlp like
//! `clipy context import` does: the same copy in `~/.clipy/bin`, and never the
//! video itself.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use super::Trouble;

const HOSTS: [&str; 8] = [
    "youtube.com",
    "www.youtube.com",
    "m.youtube.com",
    "music.youtube.com",
    "youtube-nocookie.com",
    "www.youtube-nocookie.com",
    "youtu.be",
    "www.youtu.be",
];
/// The nightly builds, which yt-dlp's own readme recommends: YouTube breaks
/// the stable ones for weeks.
const RELEASE: &str = "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases/latest/download";
const SUMS: &str = "SHA2-256SUMS";
/// About three times what one is now.
const MAX_DOWNLOAD: usize = 120 * 1024 * 1024;
const STALE_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const READ_IN: Duration = Duration::from_secs(90);
/// A line of captions is a few words. These many characters make one of ours.
const LINE: usize = 160;

/// The video a link names. Only the id is used from it, so nothing else of the
/// link ever reaches a program.
pub(super) fn video_id(link: &Url) -> Option<String> {
    let host = link.host_str()?.to_ascii_lowercase();
    if !HOSTS.contains(&host.as_str()) {
        return None;
    }
    let named = link.query_pairs().find(|(key, _)| key == "v").map(|(_, id)| id.into_owned());
    let mut path = link.path_segments()?.filter(|part| !part.is_empty());
    let first = path.next().unwrap_or_default();
    let in_path = if host.ends_with("youtu.be") {
        Some(first)
    } else if ["shorts", "live", "embed", "v"].contains(&first) {
        path.next()
    } else {
        None
    };
    named.into_iter().chain(in_path.map(str::to_string)).find(|id| is_id(id))
}

fn is_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(super) fn link(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

// ---------- yt-dlp ----------

const PROGRAM: &str = if cfg!(windows) { "yt-dlp.exe" } else { "yt-dlp" };

/// The file of a release that runs here by itself.
fn asset() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else if cfg!(target_os = "macos") {
        "yt-dlp_macos"
    } else if cfg!(target_arch = "aarch64") {
        "yt-dlp_linux_aarch64"
    } else {
        "yt-dlp_linux"
    }
}

/// Clipy's own copy, the one the command line tool keeps too.
fn own(home: &Path) -> PathBuf {
    home.join(".clipy").join("bin").join(PROGRAM)
}

/// Clipy's copy, or one the person installed.
pub(super) fn found(home: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs = std::env::split_paths(&path)
        // An app started from the desktop has a short PATH.
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        .chain([home.join(".local/bin")]);
    std::iter::once(own(home))
        .chain(dirs.filter(|dir| dir.is_absolute()).map(|dir| dir.join(PROGRAM)))
        .find(|program| program.is_file())
}

/// Downloads Clipy's copy. The page said so before the person started.
pub(super) async fn install(home: &Path) -> Result<PathBuf, Trouble> {
    let failed = |why: String| {
        tracing::warn!("Do: yt-dlp was not downloaded: {why}");
        Trouble::Helper
    };
    let client = reqwest::Client::builder()
        .user_agent(crate::config::USER_AGENT)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(10 * 60))
        .build()
        .map_err(|e| failed(e.to_string()))?;
    let sums = fetch(&client, SUMS, 64 * 1024).await.map_err(failed)?;
    let wanted = listed_sum(&String::from_utf8_lossy(&sums), asset()).ok_or_else(|| failed("no checksum".into()))?;
    let program = fetch(&client, asset(), MAX_DOWNLOAD).await.map_err(failed)?;
    let sum: String = Sha256::digest(&program).iter().map(|b| format!("{b:02x}")).collect();
    if sum != wanted {
        return Err(failed("another checksum than the release lists".into()));
    }
    let target = own(home);
    save(&target, &program).map_err(|e| failed(e.to_string()))?;
    Ok(target)
}

async fn fetch(client: &reqwest::Client, name: &str, max: usize) -> Result<Vec<u8>, String> {
    let response = client.get(format!("{RELEASE}/{name}")).send().await;
    let mut response = response.and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > max {
            return Err(format!("{name} is larger than expected"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn listed_sum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (sum, file) = line.split_once(char::is_whitespace)?;
        let found = file.trim().trim_start_matches('*') == name && sum.len() == 64;
        found.then(|| sum.to_ascii_lowercase())
    })
}

fn save(target: &Path, program: &[u8]) -> std::io::Result<()> {
    let dir = target.parent().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(dir)?;
    let part = tempfile::Builder::new().prefix("yt-dlp").suffix(".download").tempfile_in(dir)?;
    std::fs::write(part.path(), program)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(part.path(), std::fs::Permissions::from_mode(0o755))?;
    }
    part.into_temp_path().persist(target).map_err(|e| e.error)
}

/// Clipy's own copy updates itself once a week. One the person installed is
/// theirs to update.
async fn refresh(program: &Path, home: &Path) {
    let age = std::fs::metadata(program)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok());
    if program != own(home) || age.is_none_or(|age| age < STALE_AFTER) {
        return;
    }
    if run(program, &["-U"], READ_IN).await.is_err() {
        tracing::warn!("Do: yt-dlp was not updated");
    }
    // Not at every start when that did not work.
    if let Ok(file) = std::fs::File::options().append(true).open(program) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// What it printed, or its last line about what went wrong.
async fn run(program: &Path, args: &[&str], within: Duration) -> Result<Vec<u8>, String> {
    let mut command = tokio::process::Command::new(program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(within, command.output())
        .await
        .map_err(|_| "it took too long".to_string())?
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let last = said.lines().rev().find(|line| !line.trim().is_empty());
    Err(last.unwrap_or("it ended without a word").to_string())
}

fn trouble(said: &str) -> Trouble {
    // The program's words can name the video: they are for nobody's log.
    let said = said.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| said.contains(word));
    if any(&["not a bot", "sign in to confirm", "http error 429", "too many requests"]) {
        Trouble::SignIn
    } else if any(&["unable to download", "resolve", "timed out", "too long", "connection", "network"]) {
        Trouble::Offline
    } else {
        Trouble::NotShared
    }
}

// ---------- The captions ----------

pub(super) struct Tutorial {
    pub title: String,
    pub lines: Vec<(u64, String)>,
}

pub(super) async fn read(program: &Path, home: &Path, id: &str) -> Result<Tutorial, Trouble> {
    refresh(program, home).await;
    let link = link(id);
    let common = ["--ignore-config", "--no-playlist", "--skip-download"];
    let args = [&common[..], &["-J", &link]].concat();
    let about = run(program, &args, READ_IN).await.map_err(|said| trouble(&said))?;
    let about: Value = serde_json::from_slice(&about).map_err(|_| Trouble::NotShared)?;
    let title = about["title"].as_str().unwrap_or_default().trim().to_string();
    let track = Track::choose(&about).ok_or(Trouble::NoCaptions)?;

    let dir = tempfile::tempdir().map_err(|_| Trouble::NotShared)?;
    let out = dir.path().join("track.%(ext)s");
    let out = out.to_string_lossy();
    let kind = if track.written { "--write-subs" } else { "--write-auto-subs" };
    let captions = ["--sub-langs", &track.name, "--sub-format", "json3", "-o", &out, &link];
    let args = [&common[..], &[kind], &captions].concat();
    let mut got = run(program, &args, READ_IN).await;
    if got.is_err() {
        // YouTube turns the second request in a row away now and then.
        tokio::time::sleep(Duration::from_secs(3)).await;
        got = run(program, &args, READ_IN).await;
    }
    got.map_err(|said| trouble(&said))?;
    let file = std::fs::read_dir(dir.path())
        .into_iter()
        .flatten()
        .flatten()
        .find(|file| file.path().extension().is_some_and(|ext| ext == "json3"));
    let text = file.and_then(|file| std::fs::read(file.path()).ok()).ok_or(Trouble::NoCaptions)?;
    let mut lines = spoken(&serde_json::from_slice(&text).unwrap_or(Value::Null));
    if lines.is_empty() {
        return Err(Trouble::NoCaptions);
    }
    lines.extend(chapters(&about));
    // A chapter comes before what is said at the same moment.
    lines.sort_by_key(|(at, text)| (*at, !text.starts_with("Chapter: ")));
    Ok(Tutorial { title, lines })
}

#[derive(Debug, PartialEq, Eq)]
struct Track {
    name: String,
    /// Written by the video's maker, not by YouTube.
    written: bool,
}

impl Track {
    /// The maker's own captions first. YouTube's are read only in the language
    /// that is spoken: it lists translations into 200 others as well.
    fn choose(about: &Value) -> Option<Track> {
        let names = |key: &str| -> Vec<String> {
            let all = about[key].as_object().into_iter().flatten();
            let tidy = |name: &&String| {
                *name != "live_chat" && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            };
            all.map(|(name, _)| name).filter(tidy).cloned().collect()
        };
        let (written, automatic) = (names("subtitles"), names("automatic_captions"));
        let originals: Vec<&String> = automatic.iter().filter(|name| name.ends_with("-orig")).collect();
        let spoken = match originals[..] {
            [only] => Some(only.as_str()),
            _ => about["language"].as_str(),
        };
        let spoken = spoken.map(main_language);
        let in_it = |names: &[String]| {
            let same = |name: &&String| spoken.as_deref() == Some(&*main_language(name));
            let original = |name: &&String| same(name) && name.ends_with("-orig");
            names.iter().find(original).or_else(|| names.iter().find(same)).cloned()
        };
        let own = in_it(&written).or_else(|| written.first().cloned());
        if let Some(name) = own {
            return Some(Track { name, written: true });
        }
        let name = in_it(&automatic)
            .or_else(|| originals.first().map(|name| name.to_string()))
            .or_else(|| automatic.iter().find(|name| main_language(name) == "en").cloned())?;
        Some(Track { name, written: false })
    }
}

fn main_language(tag: &str) -> String {
    tag.split('-').next().unwrap_or_default().to_lowercase()
}

/// YouTube's captions, put together to lines that can be read.
fn spoken(captions: &Value) -> Vec<(u64, String)> {
    let mut lines: Vec<(u64, String)> = Vec::new();
    let mut open = false;
    for event in captions["events"].as_array().into_iter().flatten() {
        let Some(at) = event["tStartMs"].as_u64() else { continue };
        let words: String = event["segs"].as_array().into_iter().flatten().filter_map(|seg| seg["utf8"].as_str()).collect();
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        if words.is_empty() {
            continue;
        }
        match lines.last_mut().filter(|(_, line)| open && line.len() + words.len() < LINE) {
            Some((_, line)) => {
                line.push(' ');
                line.push_str(&words);
            }
            None => lines.push((at, words)),
        }
        open = true;
    }
    lines
}

fn chapters(about: &Value) -> Vec<(u64, String)> {
    let all = about["chapters"].as_array().into_iter().flatten();
    all.filter_map(|chapter| {
        let title = chapter["title"].as_str().map(str::trim).filter(|title| !title.is_empty())?;
        Some(((chapter["start_time"].as_f64()?.max(0.0) * 1000.0) as u64, format!("Chapter: {title}")))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(link: &str) -> Option<String> {
        video_id(&Url::parse(link).unwrap())
    }

    #[test]
    fn a_link_to_one_video_gives_its_id() {
        for link in [
            "https://www.youtube.com/watch?v=77FB-LS0Bjk",
            "http://youtube.com/watch?app=desktop&v=77FB-LS0Bjk&t=42s",
            "https://m.youtube.com/watch?v=77FB-LS0Bjk&list=PL123",
            "https://music.youtube.com/watch?v=77FB-LS0Bjk",
            "https://youtu.be/77FB-LS0Bjk?si=abc",
            "https://www.youtube.com/shorts/77FB-LS0Bjk",
            "https://www.youtube.com/live/77FB-LS0Bjk?feature=share",
            "https://www.youtube-nocookie.com/embed/77FB-LS0Bjk",
            "https://WWW.YouTube.com/v/77FB-LS0Bjk/",
        ] {
            assert_eq!(id(link).as_deref(), Some("77FB-LS0Bjk"), "{link}");
        }
        for link in [
            "https://www.youtube.com/playlist?list=PL123",
            "https://www.youtube.com/@somebody",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=77FB-LS0B;k",
            "https://youtube.com.evil.example/watch?v=77FB-LS0Bjk",
            "https://example.com/watch?v=77FB-LS0Bjk",
        ] {
            assert_eq!(id(link), None, "{link}");
        }
    }

    fn choose(about: Value) -> Option<(String, bool)> {
        Track::choose(&about).map(|track| (track.name, track.written))
    }

    #[test]
    fn the_makers_captions_come_first_and_then_what_is_spoken() {
        let auto = json!({"en": [], "de-orig": [], "de": [], "ab": []});
        assert_eq!(
            choose(json!({"language": "de", "subtitles": {"en": [], "de": [], "live_chat": []}, "automatic_captions": auto})),
            Some(("de".into(), true))
        );
        assert_eq!(choose(json!({"subtitles": {"fr": []}, "automatic_captions": auto})), Some(("fr".into(), true)));
        assert_eq!(choose(json!({"subtitles": {}, "automatic_captions": auto})), Some(("de-orig".into(), false)));
        assert_eq!(choose(json!({"language": "en-US", "automatic_captions": {"ab": [], "en": []}})), Some(("en".into(), false)));
        // Dubbed: the original among many.
        let dubbed = json!({"language": "en", "automatic_captions": {"ar-orig": [], "en": [], "en-orig": []}});
        assert_eq!(choose(dubbed), Some(("en-orig".into(), false)));
        // A translation into some language is no help.
        assert_eq!(choose(json!({"automatic_captions": {"ab": [], "zu": []}})), None);
        assert_eq!(choose(json!({"subtitles": {"live_chat": []}})), None);
        assert_eq!(choose(json!({})), None);
    }

    #[test]
    fn captions_become_lines() {
        let captions = json!({"events": [
            {"tStartMs": 0, "dDurationMs": 9, "id": 1},
            {"tStartMs": 1200, "segs": [{"utf8": "click"}, {"utf8": " insert"}]},
            {"tStartMs": 1300, "aAppend": 1, "segs": [{"utf8": "\n"}]},
            {"tStartMs": 2500, "segs": [{"utf8": "and then\ntable"}]},
            {"tStartMs": 9000, "segs": [{"utf8": "x".repeat(150)}]},
        ]});
        assert_eq!(
            spoken(&captions),
            [(1200, "click insert and then table".to_string()), (9000, "x".repeat(150))]
        );
        assert!(spoken(&Value::Null).is_empty());
    }

    #[test]
    fn what_yt_dlp_says_becomes_a_reason() {
        assert_eq!(trouble("ERROR: Sign in to confirm you’re not a bot"), Trouble::SignIn);
        assert_eq!(trouble("ERROR: [youtube] x: Private video"), Trouble::NotShared);
        assert_eq!(trouble("ERROR: Unable to download API page: Failed to resolve"), Trouble::Offline);
    }

    #[test]
    fn a_download_counts_only_with_the_checksum_of_its_own_name() {
        let sum = "a".repeat(64);
        let sums = format!("{}  yt-dlp\n{}  yt-dlp_macos\nshort  yt-dlp.exe\n", "b".repeat(64), sum.to_uppercase());
        assert_eq!(listed_sum(&sums, "yt-dlp_macos"), Some(sum));
        assert_eq!(listed_sum(&sums, "yt-dlp.exe"), None);
        assert_eq!(listed_sum(&sums, "yt-dlp_linux"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reads_a_tutorial_and_never_asks_for_the_video() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let program = own(home.path());
        let log = home.path().join("log");
        // It plays yt-dlp: `-J` says what there is, the rest writes the track.
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> '{log}'
case "$*" in
  *" -J "*) cat '{home}/about.json';;
  *) while [ "$1" != -o ]; do shift; done
     cat '{home}/captions.json' > "$(dirname "$2")/track.en.json3";;
esac
"#,
            log = log.display(),
            home = home.path().display()
        );
        save(&program, script.as_bytes()).unwrap();
        assert_eq!(std::fs::metadata(&program).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(found(home.path()), Some(program.clone()));
        let about = |about: Value| std::fs::write(home.path().join("about.json"), about.to_string()).unwrap();
        about(json!({
            "title": "Tables", "language": "en", "automatic_captions": {"en": [{}]},
            "chapters": [{"start_time": 0.0, "title": "Insert"}, {"start_time": 5.0, "title": ""}],
        }));
        let captions = json!({"events": [{"tStartMs": 0, "segs": [{"utf8": "Click insert"}]}]});
        std::fs::write(home.path().join("captions.json"), captions.to_string()).unwrap();
        let tutorial = read(&program, home.path(), "77FB-LS0Bjk").await.ok().unwrap();
        assert_eq!(tutorial.title, "Tables");
        assert_eq!(tutorial.lines, [(0, "Chapter: Insert".to_string()), (0, "Click insert".to_string())]);
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().count(), 2);
        for call in calls.lines() {
            assert!(call.starts_with("--ignore-config --no-playlist --skip-download "), "{call}");
            assert!(call.ends_with("https://www.youtube.com/watch?v=77FB-LS0Bjk"), "{call}");
        }

        about(json!({"title": "Silent film", "subtitles": {}, "automatic_captions": {}}));
        assert_eq!(read(&program, home.path(), "77FB-LS0Bjk").await.err(), Some(Trouble::NoCaptions));
        save(&program, b"#!/bin/sh\necho 'ERROR: Private video' >&2\nexit 1\n").unwrap();
        assert_eq!(read(&program, home.path(), "77FB-LS0Bjk").await.err(), Some(Trouble::NotShared));
    }
}
