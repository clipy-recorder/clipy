//! "Report a problem" (Settings, and the tray menu): what the app can say
//! about itself, and the upload.
//!
//! The app keeps no log on disk. While it runs, [`Recent`] keeps the last few
//! hundred log lines in memory, and [`problem_report_facts`] hands the page a
//! cleaned copy to show. The page builds the report, shows it, and passes the
//! very same bytes to `send_problem_report`: nothing is added here.
//!
//! Cleaning is an allowlist, in three steps, because a pattern cannot know a
//! window title or a file name when it sees one:
//!
//! 1. Only lines from [`SOURCES`]: the modules that record, encode, upload
//!    and update. The ones that handle what a person typed, said, copied,
//!    clicked or asked for (dictation, Talk, Do, meetings, notes, clipboard)
//!    are left out whole.
//! 2. Fields that hold a name or an id ([`SKIPPED_FIELDS`]) are dropped.
//! 3. In what is left, anything in quotes and any file path goes first. Then
//!    a word stays only if it is in `problem_report_words.txt`, the words
//!    Clipy's own messages and the system's errors are written in, and a
//!    number only if it is short. Everything else reads `[hidden]`.
//!
//! A new log message with a word that is not in the list shows `[hidden]`
//! there. Add the word if it is a plain one; never a name.

use std::collections::{HashSet, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::{Context, Layer};

/// Modules whose lines may be shown. A name covers its submodules.
const SOURCES: &[&str] = &[
    "app_menu",
    "auth",
    "camera_effects",
    "camera_preview_ws",
    "capture",
    "capture_exclusion",
    "capture_health",
    "capture_visibility",
    "commands",
    "denoise",
    "edition",
    "encoder",
    "encoder_guard",
    "encoder_health",
    "entitlement",
    "local",
    "login_item",
    "mic_monitor",
    "model_auto_download",
    "model_catalog",
    "model_keep_warm",
    "mp4_avcc_repair",
    "native_webcam",
    "onboarding",
    "parakeet_ane",
    "recorder_actions",
    "recording",
    "recording_controls",
    "recording_files",
    "recording_health",
    "recordings_location",
    "screenshot",
    "settings_migrations",
    "settings_window",
    "shutdown",
    "startup_folder",
    "transcription_models",
    "tray",
    "updater",
    "upload",
    "webcam_controls",
    "webview_ended",
    "webview_scale",
    "webview_visibility",
    "whats_new",
    "window_refused",
];

/// Parts of `local` that work with what was said or written.
const SKIPPED_SOURCES: &[&str] = &["local::act_run", "local::auto_title", "local::documents", "local::edition"];

/// Fields that hold a name, an address or an id. `from` and `to` are device
/// names in the microphone code.
const SKIPPED_FIELDS: &[&str] = &[
    "device", "email", "from", "id", "key", "label", "name", "path", "public_id", "recording_id",
    "title", "to", "url", "user_id",
];

/// A number after one of these is a secret.
const SECRET_WORDS: &[&str] = &["bearer", "otp", "passcode", "password", "pin", "secret", "token", "verification"];

const HIDDEN: &str = "[hidden]";
/// Marks a hidden part while a line is cleaned. Control characters are taken
/// out of the text first, so it cannot come from a message.
const MARK: &str = "\u{1}";

const MAX_LINES: usize = 300;
const MAX_LINE_CHARS: usize = 400;
/// The newest part of the log that is shown and sent.
const MAX_LOG_CHARS: usize = 24_000;

static WORDS: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| include_str!("problem_report_words.txt").lines().collect());

struct Line {
    unix_secs: u64,
    level: Level,
    module: &'static str,
    /// The message, then each field with its name. Not cleaned yet.
    parts: Vec<(&'static str, String)>,
}

static RECENT: Mutex<VecDeque<Line>> = Mutex::new(VecDeque::new());

/// The tracing layer that keeps the last lines, in memory only.
pub struct Recent;

impl<S: Subscriber> Layer<S> for Recent {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let level = *event.metadata().level();
        // `Level` orders ERROR lowest.
        if level > Level::INFO {
            return;
        }
        let Some(module) = shown_module(event.metadata().target()) else {
            return;
        };
        let mut parts = Parts(Vec::new());
        event.record(&mut parts);
        let line = Line {
            unix_secs: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
            level,
            module,
            parts: parts.0,
        };
        let mut recent = RECENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if recent.len() >= MAX_LINES {
            recent.pop_front();
        }
        recent.push_back(line);
    }
}

/// The module name to show for an event's target, or `None` when its lines
/// are left out.
fn shown_module(target: &str) -> Option<&'static str> {
    let krate = module_path!().split("::").next().unwrap_or_default();
    let path = target.strip_prefix(krate)?;
    if path.is_empty() {
        return Some("app");
    }
    let path = path.strip_prefix("::")?;
    let within = |name: &str| path.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with("::"));
    if SKIPPED_SOURCES.iter().any(|name| within(name)) {
        return None;
    }
    SOURCES.iter().copied().find(|name| within(name))
}

struct Parts(Vec<(&'static str, String)>);

impl Parts {
    fn add(&mut self, field: &Field, value: String) {
        if !SKIPPED_FIELDS.contains(&field.name()) {
            self.0.push((field.name(), value.chars().take(MAX_LINE_CHARS).collect()));
        }
    }
}

impl Visit for Parts {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.add(field, format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.add(field, value.to_owned());
    }
}

/// The lines as text, cleaned, oldest first. A line that repeats is written
/// once with a count.
fn render<'a>(lines: impl DoubleEndedIterator<Item = &'a Line>) -> String {
    let mut out: VecDeque<String> = VecDeque::new();
    let mut chars = 0;
    // Newest first, so the cap drops the oldest.
    let mut lines = lines.rev().map(|line| (line.unix_secs, line_text(line))).peekable();
    while let Some((secs, text)) = lines.next() {
        let mut count = 1;
        while lines.next_if(|(_, earlier)| *earlier == text).is_some() {
            count += 1;
        }
        let times = if count > 1 { format!(" (x{count})") } else { String::new() };
        let line = format!("{} {text}{times}", clock(secs));
        chars += line.chars().count() + 1;
        if chars > MAX_LOG_CHARS {
            break;
        }
        out.push_front(line);
    }
    Vec::from(out).join("\n")
}

fn clock(unix_secs: u64) -> String {
    let day = unix_secs % 86_400;
    format!("{:02}:{:02}:{:02}", day / 3_600, day % 3_600 / 60, day % 60)
}

fn line_text(line: &Line) -> String {
    let mut text = format!("{} {}:", line.level, line.module);
    for (_, value) in line.parts.iter().filter(|(name, _)| *name == "message") {
        text.push(' ');
        text.push_str(&clean(value));
    }
    for (name, value) in line.parts.iter().filter(|(name, _)| *name != "message") {
        text.push_str(&format!(" {name}={}", clean(value)));
    }
    text
}

/// One message or field value with everything that is not plainly Clipy's own
/// wording replaced by `[hidden]`.
fn clean(text: &str) -> String {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let text = hide_quoted(&text);
    let text = hide_paths(&text);

    let mut out: Vec<&str> = Vec::new();
    let mut last_words: [String; 2] = Default::default();
    // Numbers in a row, for a phone number written in groups.
    let (mut run_start, mut run_digits) = (0, 0);
    for token in text.split_whitespace() {
        let shown = if token == MARK { None } else { shown_token(token, &mut last_words) };
        let digits = token.bytes().filter(u8::is_ascii_digit).count();
        // A negative code is an error, however long.
        let in_run = digits > 0 && !token.starts_with('-') && !token.bytes().any(|b| b.is_ascii_alphabetic());
        run_digits = if in_run { run_digits + digits } else { 0 };
        if run_digits > 9 {
            out.truncate(run_start);
        }
        match shown {
            Some(token) if run_digits <= 9 => out.push(token),
            _ if out.last() == Some(&HIDDEN) => {}
            _ => out.push(HIDDEN),
        }
        if !in_run {
            run_start = out.len();
        }
    }
    out.join(" ")
}

/// Hides from the first quote to the last one of the same kind: a title can
/// hold quotes of its own. A quote that never closes hides the rest.
fn hide_quoted(text: &str) -> String {
    let mut text = text.to_owned();
    for (open, close) in [('"', '"'), ('`', '`'), ('\u{201c}', '\u{201d}'), ('\u{ab}', '\u{bb}')] {
        if let Some(start) = text.find(open) {
            let end = text.rfind(close).filter(|end| *end > start).map_or(text.len(), |end| end + close.len_utf8());
            text = format!("{} {MARK} {}", &text[..start], &text[end..]);
        }
    }
    // An apostrophe inside a word is not a quote.
    let opens = |i: usize| text[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
    let closes = |i: usize| text[i + 1..].chars().next().is_none_or(|c| !c.is_alphanumeric());
    let Some(start) = text.match_indices('\'').map(|(i, _)| i).find(|i| opens(*i)) else {
        return text;
    };
    let end = text.match_indices('\'').map(|(i, _)| i).filter(|i| *i > start && closes(*i)).last();
    format!("{} {MARK} {}", &text[..start], &text[end.map_or(text.len(), |end| end + 1)..])
}

/// Hides file paths. A folder name can hold spaces, so a path ends only at
/// ": " (what came of it) or at the end.
fn hide_paths(text: &str) -> String {
    static START: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?:^|[\s=(\[<{,])(~?/|\\\\|[A-Za-z]:[\\/]|file:/)").expect("path regex must compile")
    });
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = START.captures(rest).and_then(|found| found.get(1)).map(|path| path.start()) {
        let end = rest[start..].find(": ").map_or(rest.len(), |end| start + end);
        out.push_str(&rest[..start]);
        out.push_str(&format!(" {MARK} "));
        rest = &rest[end..];
    }
    out + rest
}

/// The token if every part of it is known, else `None`.
fn shown_token<'a>(token: &'a str, last_words: &mut [String; 2]) -> Option<&'a str> {
    let core = token.trim_matches(|c: char| c.is_ascii_punctuation() && c != '-' && c != '\'');
    if core.is_empty() {
        return token.is_ascii().then_some(token);
    }
    if core.bytes().all(|b| b.is_ascii_alphabetic() || b == b'\'') {
        remember(last_words, core);
        return is_word(core).then_some(token);
    }
    if is_word(core) {
        return Some(token);
    }
    if is_number(core) {
        return (!is_secret(core, last_words)).then_some(token);
    }
    // Names in code: `a_b`, `A::B`, `key=value`, `on-device`, `1920x1080`.
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.:=,-()'".contains(c);
    if !core.chars().all(plain) || core.chars().filter(char::is_ascii_digit).count() > 9 {
        return None;
    }
    let is_address = core.matches('.').count() >= 3 && !core.bytes().any(|b| b.is_ascii_alphabetic());
    if is_address {
        return None;
    }
    let parts: Vec<&str> =
        core.split(|c: char| !c.is_ascii_alphanumeric() && c != '\'').filter(|part| !part.is_empty()).collect();
    for part in parts {
        if is_number(part) {
            if is_secret(part, last_words) {
                return None;
            }
        } else if is_word(part) {
            remember(last_words, part);
        } else {
            return None;
        }
    }
    Some(token)
}

/// A PIN, or a code long enough to be one that was sent to someone.
fn is_secret(number: &str, last_words: &[String; 2]) -> bool {
    let long = number.len() >= 6 && number.bytes().all(|b| b.is_ascii_digit());
    last_words.iter().any(|word| SECRET_WORDS.contains(&word.as_str()) || (long && word == "code"))
}

fn remember(last_words: &mut [String; 2], word: &str) {
    last_words.swap(0, 1);
    last_words[1] = word.to_ascii_lowercase();
}

/// A word of the list, a plural or possessive of one, or an identifier made
/// of them (`PermissionDenied`).
fn is_word(text: &str) -> bool {
    let known = |word: &str| {
        let word = word.to_ascii_lowercase();
        WORDS.contains(word.as_str())
            || word.strip_suffix("'s").or(word.strip_suffix('s')).is_some_and(|word| WORDS.contains(word))
    };
    if known(text) {
        return true;
    }
    if !text.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    let bytes = text.as_bytes();
    let mut start = 0;
    for i in 1..=bytes.len() {
        let ends = i == bytes.len()
            || (bytes[i].is_ascii_uppercase()
                && (bytes[i - 1].is_ascii_lowercase() || bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase)));
        if ends {
            if !known(&text[start..i]) {
                return false;
            }
            start = i;
        }
    }
    true
}

/// A measurement or an error code: up to nine digits with an optional
/// fraction and unit, a size like `1920x1080`, a negative 32-bit code or
/// `0x80070005`. Longer numbers can be an id or a phone number.
fn is_number(text: &str) -> bool {
    static NUMBER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"(?ix)^(?:
                -?\d{1,9}(?:\.\d+)?(?:%|ns|us|\xb5s|ms|s|m|h|hz|khz|mhz|fps|p|x|b|kb|mb|gb|kib|mib|gib|bit)? |
                -\d{10} | \d{1,5}x\d{1,5} | 0x[0-9a-f]{1,8}
            )$",
        )
        .expect("number regex must compile")
    });
    NUMBER.is_match(text)
}

/// What the page shows and, item by item, may send. Each string is a full
/// line, so what is shown is what goes.
#[derive(Serialize)]
pub struct ReportFacts {
    app: String,
    system: String,
    log: String,
}

#[tauri::command]
pub async fn problem_report_facts() -> Result<ReportFacts, String> {
    // Reading the OS version runs a small system program the first time.
    tauri::async_runtime::spawn_blocking(|| ReportFacts {
        app: format!("{} {}", crate::edition::APP_NAME, env!("CARGO_PKG_VERSION")),
        system: system_text(),
        log: render(RECENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).iter()),
    })
    .await
    .map_err(|err| err.to_string())
}

fn system_text() -> String {
    let version = crate::capture_health::reported_os_version()
        .and_then(|raw| crate::capture_health::ping_os_version(&raw))
        .unwrap_or_else(|| "(version unknown)".into());
    let arch = std::env::consts::ARCH;
    #[cfg(target_os = "macos")]
    let system = format!("macOS {version}");
    #[cfg(target_os = "windows")]
    let system = format!("Windows {version}");
    #[cfg(target_os = "linux")]
    let system = {
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        format!("{}, kernel {version}, {} session", distro_name(&release), crate::get_desktop_session())
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let system = format!("{} {version}", std::env::consts::OS);
    format!("{system} ({arch})")
}

/// `ID` and `VERSION_ID` ("ubuntu 24.04"), not `PRETTY_NAME`, which some
/// companies set to a name of their own.
#[cfg(any(target_os = "linux", test))]
fn distro_name(os_release: &str) -> String {
    let value = |key: &str| {
        os_release
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(|value| value.trim_matches('"'))
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 32
                    && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            })
    };
    match (value("ID"), value("VERSION_ID")) {
        (Some(id), Some(version)) => format!("{id} {version}"),
        (Some(id), None) => id.to_owned(),
        _ => "Linux".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::layer::SubscriberExt;

    fn line(secs: u64, message: &str) -> Line {
        Line { unix_secs: secs, level: Level::WARN, module: "upload", parts: vec![("message", message.into())] }
    }

    #[test]
    fn useful_lines_stay_readable() {
        for text in [
            "upload chain failed: 503 Service Unavailable",
            "failed to register global hotkey (may be in use): os error 1409",
            "video encoder chosen",
            "WGC start_free_threaded (window): 0x80070005",
            "cpal mic stream error: the requested device is no longer available",
            "screen capture probe: TCC declined (stale grant): -3801",
            "MIT-SHM capture failed; using plain GetImage: PermissionDenied",
            "raw streaming upload finalized: 48210233 bytes",
            "h264_nvenc 1920x1080 at 59.94 fps, 10.666666666666666 ms",
            "couldn't start: Clipy's overlays aren't ready",
            "error sending request: dns error: failed to lookup address information",
            "Access is denied. (0x80070005)",
            "Error { code: HRESULT(0x80040154) }",
            "NotReadableError: Could not start video source",
            "failed to remove file: The system cannot find the path specified. (os error 3)",
        ] {
            let cleaned = clean(text);
            assert!(cleaned.matches(HIDDEN).count() <= 1 && cleaned.len() * 2 > text.len(), "{text} -> {cleaned}");
        }
        assert_eq!(clean("upload chunk retrying: 503"), "upload chunk retrying: 503");
        assert_eq!(clean("could not open /Users/ana/x: permission denied"), "could not open [hidden] : permission denied");
    }

    /// Nothing personal gets through, whatever it is wrapped in.
    #[test]
    fn nothing_personal_is_left() {
        let nasty = [
            "open /Users/ana Appleseed/Movies/Board meeting March.mov: No such file or directory (os error 2)",
            r"open C:\Users\ana\Appleseed Videos\Board meeting.mp4 failed",
            r"open \\appleseed-nas\share\Board.mp4 failed",
            "path=/home/ana/appleseed/board.mov",
            "wrote ~/Desktop/board.png",
            "file:///Users/ana/appleseed/board.html",
            "signed in as jane.appleseed@example.com",
            "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJhcHBsZXNlZWQifQ.c2lnbmF0dXJl",
            "token=sk_live_51Happleseed9aB",
            "api key AIzaSyAppleseed00000",
            "refused https://clipy.online/video/Ab3xYz9kQpLm?token=appleseed&t=4",
            "GET clipy.online/embed/Ab3xYz9kQpLm",
            "recording Ab3xYz9kQpLm failed",
            "take 8f14e45f-ceea-467f-a0e6-1b2c3d4e5f60 failed",
            "window \"Payroll 2026 \"final\" for Appleseed\" is gone",
            "window 'Appleseed's payroll' is gone",
            "window \u{201c}Appleseed payroll\u{201d} is gone",
            "window \"Appleseed payroll never closes",
            "WindowInfo { title: \"Appleseed payroll\", id: 4 }",
            "window Appleseed payroll is gone",
            "file 2026-12-26 Appleseed standup.arec skipped",
            "microphone Appleseed's AirPods Pro disconnected",
            "typed: dear Appleseed, the merger is on",
            "call +1 (415) 555-0134 or 4155550134 now",
            "host 192.168.1.44 refused",
            "Fehler: Zugriff verweigert für Appleseed",
            "\u{65e5}\u{672c}\u{8a9e} appleseed",
            "a\nb appleseed\r\n",
            "\u{1} appleseed",
        ];
        let secrets = [
            "appleseed", "jane", "board", "payroll", "merger", "standup", "airpods", "dear", "march", "live_51", "eyj",
            "aiza", "ab3xyz", "8f14", "415", "0134", "192.168", "zugriff", "\u{672c}", "\u{1}", "\n",
        ];
        for text in nasty {
            let cleaned = clean(text).to_lowercase();
            for secret in secrets {
                assert!(!cleaned.contains(secret), "{secret:?} left in {cleaned:?}");
            }
            assert!(cleaned.contains(HIDDEN), "{cleaned}");
        }
    }

    #[test]
    fn codes_and_pins_are_hidden() {
        for text in ["pin 4821", "pin is 4821", "passcode: 482913", "verification code 482913", "code=482913", "token=482913"] {
            assert!(!clean(text).contains("482"), "{}", clean(text));
        }
        assert_eq!(clean("frames 98765 43210 12 dropped"), "frames [hidden] dropped");
        assert_eq!(clean("exit code 137"), "exit code 137");
        assert_eq!(clean("error code -2147019873"), "error code -2147019873");
    }

    #[test]
    fn only_listed_modules_are_kept() {
        let of = |path: &str| shown_module(&format!("clipy_desktop_lib{path}"));
        assert_eq!(of(""), Some("app"));
        assert_eq!(of("::recording"), Some("recording"));
        assert_eq!(of("::capture::macos"), Some("capture"));
        assert_eq!(of("::recording_files"), Some("recording_files"));
        for path in [
            "::act", "::act::run", "::do_mode", "::talk", "::dictation", "::dictation_history", "::clipboard_history",
            "::paste_fallback", "::meetings::store", "::notes_window", "::cloud_stream", "::transcript_cleanup",
            "::learned_toast", "::cursor_track", "::window_picker", "::agent_bridge", "::local::auto_title",
            "::local::documents", "::recordingx", "x",
        ] {
            assert_eq!(of(path), None, "{path}");
        }
        assert_eq!(shown_module("reqwest::connect"), None);
    }

    #[test]
    fn an_event_becomes_one_cleaned_line() {
        tracing::subscriber::with_default(tracing_subscriber::registry().with(Recent), || {
            tracing::warn!(
                target: "clipy_desktop_lib::upload",
                attempt = 7171,
                device = "Appleseed mic",
                email = %"jane@example.com",
                source = ?"Appleseed",
                "upload chunk retrying: {}",
                "/Users/ana/a.mp4"
            );
            tracing::warn!(target: "clipy_desktop_lib::dictation", "dear 7171 Appleseed");
            tracing::debug!(target: "clipy_desktop_lib::upload", "7171 debug");
        });
        let recent = RECENT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let ours: Vec<String> = recent.iter().map(line_text).filter(|text| text.contains("7171")).collect();
        assert_eq!(ours, ["WARN upload: upload chunk retrying: [hidden] attempt=7171 source=[hidden]"]);
    }

    #[test]
    fn repeats_are_counted_and_the_oldest_go_first() {
        let lines = [line(3_661, "upload failed"), line(3_662, "upload failed"), line(86_399, "upload finished")];
        assert_eq!(render(lines.iter()), "01:01:02 WARN upload: upload failed (x2)\n23:59:59 WARN upload: upload finished");
        let many: Vec<Line> = (0..MAX_LINES as u64).map(|i| line(i, &format!("upload {i} {}", "failed ".repeat(50)))).collect();
        let text = render(many.iter());
        assert!(text.chars().count() <= MAX_LOG_CHARS);
        assert!(text.contains(&format!("upload {}", MAX_LINES - 1)) && !text.contains("upload 0 "));
        assert_eq!(render([].iter()), "");
    }

    #[test]
    fn the_word_list_is_clean() {
        let words = include_str!("problem_report_words.txt");
        assert!(words.lines().all(|w| !w.is_empty() && w.is_ascii() && w == w.to_ascii_lowercase()));
        assert!(words.lines().zip(words.lines().skip(1)).all(|(a, b)| a < b), "sorted, no repeats");
    }

    #[test]
    fn linux_is_named_by_its_id() {
        assert_eq!(distro_name("PRETTY_NAME=\"Appleseed Corp\"\nID=ubuntu\nVERSION_ID=\"24.04\"\n"), "ubuntu 24.04");
        assert_eq!(distro_name("ID=arch\n"), "arch");
        assert_eq!(distro_name("ID=\"a b\"\n"), "Linux");
        assert_eq!(distro_name(""), "Linux");
    }
}
