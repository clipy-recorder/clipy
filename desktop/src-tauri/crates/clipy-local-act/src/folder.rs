//! The run folder: `run.json`, `steps.jsonl` on the video's clock, `frames/`
//! and the video. The Clipy command line tool writes and reads the same shape.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::config::{Mode, PlannerConfig};
use crate::event::Timings;
use crate::safety::{RiskKind, Target};

/// Not a secret: only a name nobody else has.
pub(crate) fn random_u32() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    hasher.finish() as u32
}

/// One line without control or invisible characters, cut short.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let invisible = |c: char| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{ad}')
    };
    let flat = text
        .split(invisible)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    format!("{}\u{2026}", cut.trim_end())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Windows keeps a profile's files to its user already.
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

pub(crate) fn make_executable(path: &Path) -> std::io::Result<()> {
    set_mode(path, 0o755)
}

/// A folder only the user can open.
pub(crate) fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    set_mode(path, 0o700)
}

/// A file only the user can read.
pub(crate) fn private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)?;
    set_mode(path, 0o600)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub(crate) fn stamp() -> String {
    time::OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Verdict {
    Confirmed,
    Partial,
    Unverifiable,
    SuspectedNoop,
    Refused,
    Preview,
    Failed,
    Note,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Confirmed {
    #[default]
    NotNeeded,
    Yes,
    No,
}

/// Where the time went, in milliseconds. The first three belong to a turn and
/// stand on a line of their own after its steps, the others to a step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StepTiming {
    /// Reading the window before asking the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_ms: Option<u64>,
    /// How many controls it found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controls: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
    /// The model's whole answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub think_ms: Option<u64>,
    /// Reading the target again right before acting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_ms: Option<u64>,
    /// The safety gate's own work.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_ms: Option<u64>,
    /// Waiting for the person's yes or no.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub act_ms: Option<u64>,
    /// Until the window stopped changing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settle_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Step {
    pub schema: u8,
    pub n: u32,
    pub t_ms: i64,
    pub action: String,
    pub target: Option<String>,
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_length: Option<usize>,
    pub ok: bool,
    pub verdict: Verdict,
    pub confirmed: Confirmed,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk: Option<RiskKind>,
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<StepTiming>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunFile {
    schema: u8,
    id: String,
    kind: &'static str,
    title: String,
    task: String,
    mode: Mode,
    started_at: String,
    ended_at: Option<String>,
    status: &'static str,
    agent: Option<String>,
    targets: Vec<String>,
    video: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    /// Medians over the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    timings: Option<Timings>,
}

pub(crate) struct Folder {
    pub dir: PathBuf,
    file: RunFile,
    clock: i64,
    frames: u32,
}

/// Pictures kept of one run.
const MAX_FRAMES: u32 = 60;

fn agent(planner: &PlannerConfig) -> Option<String> {
    match planner {
        PlannerConfig::ClaudeCli { .. } => Some("claude".into()),
        PlannerConfig::CodexCli { .. } => Some("codex".into()),
        PlannerConfig::OpenAi { provider, .. } => Some(provider.model.clone()),
        PlannerConfig::Anthropic(config) => Some(config.model.clone()),
        _ => None,
    }
}

impl Folder {
    pub fn create(
        runs: &Path,
        task: &str,
        mode: Mode,
        planner: &PlannerConfig,
    ) -> std::io::Result<Folder> {
        let started_at = stamp();
        let id = format!(
            "{}-{:08x}",
            started_at.replace(['-', ':'], ""),
            random_u32()
        );
        std::fs::create_dir_all(runs)?;
        let dir = runs.join(&id);
        private_dir(&dir)?;
        private_dir(&dir.join("frames"))?;
        let folder = Folder {
            dir,
            file: RunFile {
                schema: 1,
                id,
                kind: if mode == Mode::Guide { "guide" } else { "do" },
                title: one_line(task, 120),
                task: task.trim().to_string(),
                mode,
                started_at,
                ended_at: None,
                status: "running",
                agent: agent(planner),
                targets: Vec::new(),
                video: None,
                summary: None,
                timings: None,
            },
            clock: now_ms(),
            frames: 0,
        };
        folder.write("steps.jsonl", b"")?;
        folder.save();
        Ok(folder)
    }

    pub fn id(&self) -> &str {
        &self.file.id
    }

    fn write(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        private_file(&self.dir.join(name), bytes)
    }

    /// Written beside and renamed, so a reader never sees half a file.
    fn save(&self) {
        let Ok(json) = serde_json::to_vec_pretty(&self.file) else {
            return;
        };
        if self.write("run.json.tmp", &json).is_ok() {
            let _ = std::fs::rename(self.dir.join("run.json.tmp"), self.dir.join("run.json"));
        }
    }

    /// The person said more.
    pub fn set_task(&mut self, task: &str) {
        self.file.title = one_line(task, 120);
        self.file.task = task.trim().to_string();
        self.save();
    }

    /// Another model works on it now, alone or after the one before.
    pub fn goes_on_with(&mut self, planner: &PlannerConfig, alone: bool) {
        let before = self.file.agent.take().filter(|_| !alone);
        let agents: Vec<String> = before.into_iter().chain(agent(planner)).collect();
        self.file.agent = Some(agents.join(", ")).filter(|a| !a.is_empty());
        self.save();
    }

    /// The video began then (Unix milliseconds): steps are timed from there.
    pub fn set_clock(&mut self, unix_ms: i64) {
        self.clock = unix_ms;
    }

    pub fn elapsed_ms(&self) -> i64 {
        (now_ms() - self.clock).max(0)
    }

    pub fn step(&mut self, step: &Step, app: Option<&str>) {
        if let Ok(mut line) = serde_json::to_vec(step) {
            line.push(b'\n');
            let path = self.dir.join("steps.jsonl");
            let _ = std::fs::OpenOptions::new()
                .append(true)
                .open(path)
                .and_then(|mut f| f.write_all(&line));
        }
        let app = one_line(app.unwrap_or(""), 120);
        if !app.is_empty() && !self.file.targets.contains(&app) {
            self.file.targets.push(app);
            self.save();
        }
    }

    pub fn frame(&mut self, png: &[u8]) {
        if self.frames < MAX_FRAMES {
            self.frames += 1;
            let _ = self.write(&format!("frames/{:04}.png", self.frames), png);
        }
    }

    pub fn finish(
        &mut self,
        status: &'static str,
        summary: &str,
        video: Option<&Path>,
        timings: Option<Timings>,
    ) {
        self.file.status = status;
        self.file.ended_at = Some(stamp());
        self.file.summary = Some(one_line(summary, 1000)).filter(|s| !s.is_empty());
        self.file.video = video
            .and_then(|v| v.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        self.file.timings = timings;
        self.save();
    }
}

/// `button "Save" in Text Editor`.
pub(crate) fn describe(target: &Target) -> Option<String> {
    let mut role = String::new();
    let raw = target.role.as_deref().unwrap_or("");
    for c in raw.trim_start_matches("AX").chars() {
        if c.is_uppercase() && role.chars().last().is_some_and(char::is_lowercase) {
            role.push(' ');
        }
        role.extend(c.to_lowercase());
    }
    if role == "push button" {
        role = "button".into();
    }
    let alt = target.alt_names.iter().flatten().map(String::as_str);
    let name = std::iter::once(target.name.as_deref().unwrap_or(""))
        .chain(alt)
        .find(|n| !n.trim().is_empty())
        .map(|n| format!("\"{}\"", one_line(n, 80)));
    let place = [&target.app, &target.title, &target.url]
        .into_iter()
        .flatten()
        .map(|p| one_line(p, 60))
        .find(|p| !p.is_empty());
    let what = if target.password == Some(true) {
        "password field".to_string()
    } else {
        match name {
            Some(name) if role.is_empty() => name,
            Some(name) => format!("{role} {name}"),
            None => role,
        }
    };
    match (what.is_empty(), place) {
        (true, place) => place,
        (false, Some(place)) => Some(format!("{what} in {place}")),
        (false, None) => Some(what),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_target_in_words() {
        let mut t = Target {
            app: Some("Text Editor".into()),
            role: Some("push button".into()),
            name: Some("Save".into()),
            ..Target::default()
        };
        assert_eq!(describe(&t).unwrap(), "button \"Save\" in Text Editor");
        t.role = Some("AXTextField".into());
        t.name = None;
        assert_eq!(describe(&t).unwrap(), "text field in Text Editor");
        t.password = Some(true);
        assert_eq!(describe(&t).unwrap(), "password field in Text Editor");
        assert_eq!(describe(&Target::default()), None);
    }

    #[test]
    fn a_line_is_one_line() {
        assert_eq!(one_line(" a\n\u{202e}b\t c ", 10), "a b c");
        assert_eq!(one_line("abcdef", 4), "abc\u{2026}");
    }

    #[test]
    #[cfg(unix)]
    fn only_the_user_can_open_a_run() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let folder = Folder::create(
            root.path(),
            " Do it ",
            Mode::Guide,
            &PlannerConfig::Scripted(Vec::new()),
        )
        .unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&folder.dir), 0o700);
        assert_eq!(mode(&folder.dir.join("run.json")), 0o600);
        assert_eq!(mode(&folder.dir.join("steps.jsonl")), 0o600);
        let run: serde_json::Value =
            serde_json::from_slice(&std::fs::read(folder.dir.join("run.json")).unwrap()).unwrap();
        assert_eq!(run["schema"], 1);
        assert_eq!(run["kind"], "guide");
        assert_eq!(run["mode"], "guide");
        assert_eq!(run["task"], "Do it");
        assert_eq!(run["status"], "running");
        assert!(run["video"].is_null());
        // 20261222T200100Z-1a2b3c4d
        assert_eq!(folder.id().len(), 25);
        assert!(folder.id().as_bytes()[15] == b'Z');
    }
}
