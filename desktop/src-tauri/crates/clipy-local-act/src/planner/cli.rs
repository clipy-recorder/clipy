//! The user's own `claude` or `codex`, run without a window and without any
//! tool of its own. It gets text and pictures and writes text.
//!
//! Both read words from the screen, and both can run commands when left at
//! their defaults. So the tools are switched off, the process sits in an
//! empty folder, and if one shows up anyway the run ends.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, OnceCell};
use tokio::task::JoinHandle;

use super::http::anthropic_message;
use super::session::{Session, Trouble};
use super::{at, Message, PlanError, Reply, Role, Short, Sink};
use crate::config::find_program;
use crate::picture::to_send;

/// Everything in `codex` that is or brings a tool. Which of them a version
/// knows is asked, because it refuses names that it does not know.
const CODEX_TOOLS: &[&str] = &[
    "apps",
    "browser_use",
    "browser_use_external",
    "code_mode_host",
    "computer_use",
    "goals",
    "hooks",
    "image_generation",
    "in_app_browser",
    "memories",
    "multi_agent",
    "plugins",
    "remote_plugin",
    "shell_tool",
    "sleep_tool",
    "tool_suggest",
    "unified_exec",
    "view_image",
];

/// Not tools, but the bulk of every question. Versions that do not know one
/// go on without it.
const CODEX_LEAN: &[&str] = &[
    "agents.enabled=false",
    "cloud.skills.enabled=false",
    "include_apps_instructions=false",
    "include_collaboration_mode_instructions=false",
    "include_environment_context=false",
    "include_permissions_instructions=false",
    "project_doc_max_bytes=0",
    "skills.bundled.enabled=false",
    "skills.include_instructions=false",
    "tools.experimental_request_user_input.enabled=false",
    "tools.update_plan.enabled=false",
];

/// What is asked of `codex` once.
pub(super) struct Known {
    /// Every tool this version knows.
    pub switches: Vec<String>,
    /// The settings that turn them off, for the command line.
    pub set: Vec<String>,
    /// None: this version does not tell.
    pub models: Option<Vec<Model>>,
}

pub(super) struct Model {
    pub name: String,
    pub listed: bool,
    pub least_effort: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Claude,
    Codex,
}

pub(crate) struct Cli {
    tool: Tool,
    program: PathBuf,
    model: Option<String>,
    system: String,
    /// Empty, for the process to sit in, and gone after the run.
    dir: Arc<tempfile::TempDir>,
    /// A process that is up and waits for its message.
    ready: Option<Running>,
    known: Arc<OnceCell<Known>>,
    session: Arc<Mutex<Open>>,
    /// Opens it.
    opening: Option<JoinHandle<()>>,
}

/// `codex` with its one process for the whole run.
enum Open {
    NotYet,
    Up(Box<Session>),
    /// It could not be used, or broke. Every answer gets a process of its own.
    Never,
}

impl Drop for Cli {
    fn drop(&mut self) {
        if let Some(opening) = &self.opening {
            opening.abort();
        }
    }
}

/// A process and what it started, ended together when this is dropped.
pub(super) struct Running {
    pub child: Child,
    pub stdin: Option<ChildStdin>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Both tools are wrappers that start the real program.
        if let Some(pid) = self.child.id() {
            #[cfg(unix)]
            // SAFETY: the process was started as the leader of its own group
            // and has not been waited for, so the number is still its own.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            #[cfg(windows)]
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
        let _ = self.child.start_kill();
    }
}

pub(super) fn failed(tool: Tool) -> PlanError {
    let (name, command) = match tool {
        Tool::Claude => ("Claude Code", "claude"),
        Tool::Codex => ("Codex", "codex"),
    };
    PlanError(format!(
        "{name} did not answer. Run `{command}` in a terminal once to check that it is up to date and signed in."
    ))
}

pub(super) fn has_tools(name: &str) -> PlanError {
    PlanError(format!(
        "This version of {name} cannot be run without its own tools, so it was not used. Update it, or pick another model."
    ))
}

impl Cli {
    pub fn claude(
        path: Option<&Path>,
        model: Option<String>,
        system: String,
    ) -> Result<Cli, PlanError> {
        Cli::new(Tool::Claude, path, model, system)
    }

    pub fn codex(
        path: Option<&Path>,
        model: Option<String>,
        system: String,
    ) -> Result<Cli, PlanError> {
        Cli::new(Tool::Codex, path, model, system)
    }

    fn new(
        tool: Tool,
        path: Option<&Path>,
        model: Option<String>,
        system: String,
    ) -> Result<Cli, PlanError> {
        let (name, title) = match tool {
            Tool::Claude => ("claude", "Claude Code"),
            Tool::Codex => ("codex", "Codex"),
        };
        let program = match path {
            Some(path) => path.is_file().then(|| path.to_path_buf()),
            None => find_program(name),
        }
        .ok_or_else(|| PlanError(format!("{title} was not found on this computer.")))?;
        let dir = tempfile::Builder::new()
            .prefix("clipy-act-")
            .tempdir()
            .map_err(|_| PlanError("No temporary folder could be made.".into()))?;
        let _ = std::fs::create_dir(dir.path().join("empty"));
        std::fs::write(dir.path().join("system.txt"), &system)
            .map_err(|_| PlanError("The temporary folder cannot be written.".into()))?;
        Ok(Cli {
            tool,
            program,
            model,
            system,
            dir: Arc::new(dir),
            ready: None,
            known: Arc::default(),
            session: Arc::new(Mutex::new(Open::NotYet)),
            opening: None,
        })
    }

    pub fn warm(&mut self) {
        match self.tool {
            Tool::Claude if self.ready.is_none() => self.ready = self.start_claude().ok(),
            Tool::Codex if self.opening.is_none() => {
                let codex = self.codex_turn();
                self.opening = Some(tokio::spawn(async move {
                    codex.open(&mut *codex.session.lock().await).await;
                }));
            }
            _ => {}
        }
    }

    fn codex_turn(&self) -> Codex {
        Codex {
            program: self.program.clone(),
            model: self.model.clone(),
            system: self.system.clone(),
            dir: Arc::clone(&self.dir),
            known: Arc::clone(&self.known),
            session: Arc::clone(&self.session),
        }
    }

    fn start_claude(&self) -> std::io::Result<Running> {
        let mut args: Vec<String> = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--verbose",
            "--tools",
            "",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--safe-mode",
            "--disable-slash-commands",
            "--no-session-persistence",
            "--system-prompt-file",
        ]
        .map(String::from)
        .to_vec();
        args.push(self.dir.path().join("system.txt").display().to_string());
        if let Some(model) = &self.model {
            args.extend(["--model".into(), model.clone()]);
        }
        start(&self.program, &args, self.dir.path())
    }

    pub fn ask(&mut self, messages: Vec<Message>) -> Reply {
        match self.tool {
            Tool::Claude => {
                let running = match self.ready.take() {
                    Some(running) => Ok(running),
                    None => self.start_claude(),
                };
                let line = json!({"type": "user", "message": anthropic_message(&flat(messages))});
                let dir = Arc::clone(&self.dir);
                Reply::spawn(true, move |sink| async move {
                    let _dir = dir;
                    let running = running.map_err(|_| failed(Tool::Claude))?;
                    claude(running, line.to_string(), sink).await
                })
            }
            Tool::Codex => {
                let codex = self.codex_turn();
                Reply::spawn(true, move |sink| async move {
                    codex.answer(messages, sink).await
                })
            }
        }
    }
}

/// Neither tool takes a finished conversation, so it goes in as one message.
pub(super) fn flat(messages: Vec<Message>) -> Message {
    let last = messages.len().saturating_sub(1);
    let mut all = Message {
        role: Role::Person,
        text: String::new(),
        images: Vec::new(),
    };
    for (i, m) in messages.into_iter().enumerate() {
        if m.role == Role::Model {
            all.text += &format!("[You answered:]\n{}\n\n", m.text.trim());
        } else {
            if i > 0 && i == last {
                all.text += "[Now:]\n";
            }
            all.text += &format!("{}\n\n", m.text.trim());
        }
        all.images.extend(m.images);
    }
    all
}

pub(super) fn start(program: &Path, args: &[String], dir: &Path) -> std::io::Result<Running> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir.join("empty"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Kept out of errors: it can hold what was sent.
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // One click or one line at a time needs no long thought. Older versions
    // do not know the variable and go on as before.
    command.env("CLAUDE_CODE_EFFORT_LEVEL", "low");
    // The script needs the `node` that is installed beside it.
    if let Some(beside) = program.parent() {
        let rest = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(beside.to_path_buf()).chain(std::env::split_paths(&rest));
        if let Ok(path) = std::env::join_paths(dirs) {
            command.env("PATH", path);
        }
    }
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // no console window
    let mut child = command.spawn()?;
    let stdin = child.stdin.take();
    Ok(Running { child, stdin })
}

/// What versions without `api_error` begin their message with.
const CLAUDE_LIMITS: &[&str] = &[
    "You've hit your ",
    "You're out of extra usage",
    "You're out of usage credits",
    "Claude AI usage limit reached",
    "5-hour limit reached",
    "Weekly limit reached",
    "Credit balance is too low",
];

/// `result` is an error of its own. A model's words are never in one.
fn claude_short(
    result: &Value,
    error: &str,
    limit: Option<Option<std::time::SystemTime>>,
) -> Option<Short> {
    let words = result["result"].as_str().unwrap_or("");
    let refused = error == "rate_limit" || result["api_error_status"] == 429;
    let used_up = result["api_error"] == "usage_limit_reached"
        || error == "billing_error"
        || CLAUDE_LIMITS.iter().any(|l| words.starts_with(l));
    match limit {
        Some(until) if refused || used_up => Some(Short::Limit(until)),
        _ if used_up => Some(Short::Limit(None)),
        _ => refused.then_some(Short::Busy),
    }
}

/// `exec` only has a sentence. These are the ones of a plan, a workspace or a
/// key that is used up.
const CODEX_LIMITS: &[&str] = &[
    "You've hit your usage limit",
    "You've reached your spend limit",
    "You hit your spend cap",
    "Your workspace is out of credits",
    "Your API key has reached its spend limit",
    "Your API project has reached its spend limit",
    "Your API organization has reached its spend limit",
    "Quota exceeded.",
    "To use Codex with your ChatGPT plan, upgrade",
];

fn codex_short(event: &Value) -> Option<Short> {
    let words = event["error"]["message"].as_str();
    let words = words
        .or(event["message"].as_str())?
        .replace('\u{2019}', "'");
    if CODEX_LIMITS.iter().any(|l| words.starts_with(l)) {
        return Some(Short::Limit(None));
    }
    let busy = words.starts_with("exceeded retry limit, last status: 429");
    busy.then_some(Short::Busy)
}

async fn claude(mut running: Running, line: String, sink: Sink) -> Result<(), PlanError> {
    let gone = || failed(Tool::Claude);
    let mut stdin = running.stdin.take().ok_or_else(gone)?;
    let out = running.child.stdout.take().ok_or_else(gone)?;
    stdin.write_all(line.as_bytes()).await.map_err(|_| gone())?;
    stdin.write_all(b"\n").await.map_err(|_| gone())?;
    drop(stdin);
    let mut lines = BufReader::new(out).lines();
    let mut said = false;
    // The plan's limit when it was refused, and the kind of the error.
    let (mut limit, mut error) = (None, String::new());
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match event["type"].as_str() {
            Some("system") if event["usage_limit"].is_object() => {
                // It would wait for hours until the limit is over.
                sink.short(Some(Short::Limit(at(&event["usage_limit"]["resets_at"]))));
                return Err(gone());
            }
            // No error yet: it can go on with usage that is paid for extra.
            Some("rate_limit_event") => {
                let info = &event["rate_limit_info"];
                limit = (info["status"] == "rejected").then(|| at(&info["resetsAt"]));
            }
            Some("assistant") => error = event["error"].as_str().unwrap_or("").to_string(),
            Some("system") if event["subtype"] == "init" => {
                let none = |list: &Value| list.as_array().is_some_and(Vec::is_empty);
                if !none(&event["tools"]) || !none(&event["mcp_servers"]) {
                    return Err(has_tools("Claude Code"));
                }
            }
            Some("stream_event") => {
                let event = &event["event"];
                if event["content_block"]["type"] == "tool_use" {
                    return Err(has_tools("Claude Code"));
                }
                if let Some(text) = event["delta"]["text"].as_str() {
                    said = true;
                    sink.text(text);
                }
                match event["delta"]["stop_reason"].as_str() {
                    // It goes on to tidy up for seconds; nobody waits for that.
                    Some("end_turn" | "stop_sequence") => return Ok(()),
                    Some("max_tokens") => {
                        return Err(PlanError("The model's answer was cut off.".into()))
                    }
                    Some("refusal") => {
                        return Err(PlanError(
                            "The model did not want to help with this.".into(),
                        ))
                    }
                    _ => {}
                }
            }
            Some("result") => {
                if event["is_error"].as_bool() != Some(false) {
                    sink.short(claude_short(&event, &error, limit));
                    return Err(gone());
                }
                if !said {
                    sink.text(event["result"].as_str().unwrap_or(""));
                }
                return Ok(());
            }
            _ => {}
        }
    }
    Err(gone())
}

struct Codex {
    program: PathBuf,
    model: Option<String>,
    system: String,
    dir: Arc<tempfile::TempDir>,
    known: Arc<OnceCell<Known>>,
    session: Arc<Mutex<Open>>,
}

impl Codex {
    async fn open(&self, session: &mut Open) {
        if !matches!(session, Open::NotYet) {
            return;
        }
        let up = match self.known().await {
            Ok(known) => {
                let model = self.model.clone();
                Session::open(&self.program, self.dir.path(), known, model, &self.system).await
            }
            Err(_) => None,
        };
        *session = up.map_or(Open::Never, |up| Open::Up(Box::new(up)));
    }

    async fn answer(mut self, messages: Vec<Message>, sink: Sink) -> Result<(), PlanError> {
        let session = Arc::clone(&self.session);
        let mut session = session.lock().await;
        self.open(&mut session).await;
        if let Open::Up(up) = &mut *session {
            let trouble = match up.ask(messages.clone(), &sink).await {
                Ok(()) => return Ok(()),
                Err(trouble) => trouble,
            };
            self.model = up.model.clone();
            *session = Open::Never;
            if let Trouble::Tell(why) = trouble {
                return Err(why);
            }
        }
        let mut message = flat(messages);
        message.text = format!("{}\n\n{}", self.system, message.text);
        self.exec(message, sink).await
    }

    /// An answer that does not even list the shell means that nothing is
    /// known about it.
    async fn known(&self) -> Result<&Known, PlanError> {
        let ask = || async {
            let (features, models) =
                tokio::join!(self.output(&["features", "list"]), self.models());
            let names: Vec<&str> = features
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .collect();
            if !names.contains(&"shell_tool") {
                return Err(has_tools("Codex"));
            }
            let switches: Vec<String> = CODEX_TOOLS
                .iter()
                .filter(|t| names.contains(t))
                .map(|t| t.to_string())
                .collect();
            let mut set: Vec<String> = [
                "approval_policy=\"never\"".to_string(),
                "web_search=\"disabled\"".to_string(),
            ]
            .into_iter()
            .chain(switches.iter().map(|t| format!("features.{t}=false")))
            .chain(CODEX_LEAN.iter().map(|s| s.to_string()))
            .collect();
            let models = models.map(|(file, models)| {
                set.push(format!("model_catalog_json={}", json!(file)));
                models
            });
            Ok(Known {
                switches,
                set: set.into_iter().flat_map(|s| ["-c".into(), s]).collect(),
                models,
            })
        };
        self.known.get_or_try_init(ask).await
    }

    async fn output(&self, args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let mut text = String::new();
        if let Ok(mut running) = start(&self.program, &args, self.dir.path()) {
            drop(running.stdin.take());
            if let Some(mut out) = running.child.stdout.take() {
                let _ = out.read_to_string(&mut text).await;
            }
        }
        text
    }

    /// The models of the person's plan, and a file with the same list in
    /// which none brings tools. A model can have some that no switch turns
    /// off, and one that has them tries to use them.
    async fn models(&self) -> Option<(String, Vec<Model>)> {
        let text = self.output(&["debug", "models"]).await;
        let mut list: Value = serde_json::from_str(&text).ok()?;
        let mut models = Vec::new();
        for model in list["models"].as_array_mut()? {
            models.push(Model {
                name: model["slug"].as_str()?.to_string(),
                listed: model["visibility"] == "list",
                // From the least to the most.
                least_effort: model["supported_reasoning_levels"][0]["effort"]
                    .as_str()
                    .map(String::from),
            });
            let model = model.as_object_mut()?;
            model.remove("tool_mode");
            for (key, none) in [
                ("apply_patch_tool_type", Value::Null),
                ("experimental_supported_tools", json!([])),
                ("multi_agent_version", Value::Null),
                ("shell_type", json!("disabled")),
                ("supports_search_tool", json!(false)),
            ] {
                model.insert(key.into(), none);
            }
        }
        let file = self.dir.path().join("models.json");
        std::fs::write(&file, list.to_string()).ok()?;
        Some((file.to_str()?.to_string(), models))
    }

    /// A process for this one answer.
    async fn exec(self, message: Message, sink: Sink) -> Result<(), PlanError> {
        let gone = || failed(Tool::Codex);
        let mut args: Vec<String> = [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "--ephemeral",
            // The user's file can add tool servers. The sign-in is elsewhere.
            "--ignore-user-config",
            "--ignore-rules",
            "--sandbox",
            "read-only",
        ]
        .map(String::from)
        .to_vec();
        args.extend_from_slice(&self.known().await?.set);
        if let Some(model) = &self.model {
            args.extend(["--model".into(), model.clone()]);
        }
        let mut files = Vec::new();
        for png in &message.images {
            let (kind, bytes) = to_send(png);
            let file = tempfile::Builder::new()
                .suffix(&format!(".{kind}"))
                .tempfile_in(self.dir.path())
                .map_err(|_| gone())?;
            std::fs::write(file.path(), bytes).map_err(|_| gone())?;
            args.extend(["-i".into(), file.path().display().to_string()]);
            files.push(file);
        }
        args.extend(["--".into(), "-".into()]);
        let mut running = start(&self.program, &args, self.dir.path()).map_err(|_| gone())?;
        let mut stdin = running.stdin.take().ok_or_else(gone)?;
        let out = running.child.stdout.take().ok_or_else(gone)?;
        let text = message.text;
        // Beside the reading, so that neither side waits on a full pipe.
        let write = tokio::spawn(async move { stdin.write_all(text.as_bytes()).await });
        let mut lines = BufReader::new(out).lines();
        let mut answer: Option<String> = None;
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(event) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match event["type"].as_str() {
                Some("turn.completed") => {
                    write.abort();
                    sink.whole(&answer.ok_or_else(gone)?);
                    return Ok(());
                }
                Some("turn.failed" | "error") => {
                    sink.short(codex_short(&event));
                    return Err(gone());
                }
                Some(kind) if kind.starts_with("item.") => {
                    let item = &event["item"];
                    match item["type"].as_str() {
                        Some("agent_message") => {
                            answer = item["text"].as_str().map(String::from);
                        }
                        Some("reasoning" | "error") => {}
                        // It tried something of its own. That was switched
                        // off, and an answer built on it is not wanted.
                        _ => return Err(has_tools("Codex")),
                    }
                }
                _ => {}
            }
        }
        Err(gone())
    }
}

#[cfg(all(test, unix))]
pub(super) mod tests {
    use super::*;
    use std::time::Duration;

    pub fn tool(script: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tool");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        crate::folder::make_executable(&path).unwrap();
        (dir, path)
    }

    fn ask() -> Vec<Message> {
        let m = |role, text: &str| Message {
            role,
            text: text.into(),
            images: vec![],
        };
        vec![
            m(Role::Person, "the task"),
            m(Role::Model, "press #1"),
            m(Role::Person, "the window"),
        ]
    }

    pub async fn collect(mut reply: Reply) -> Result<String, PlanError> {
        let mut out = String::new();
        while let Some(piece) = reply.next().await {
            out += &piece?;
        }
        Ok(out)
    }

    const INIT: &str = r#"echo '{"type":"system","subtype":"init","tools":[],"mcp_servers":[]}'"#;

    #[tokio::test]
    async fn claude_streams_and_is_not_waited_for() {
        let (_dir, path) = tool(&format!(
            r##"read -r line; printf '%s' "$line" > "$0.in"; printf '%s\n' "$@" > "$0.args"
{INIT}
printf '%s\n' '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"press #1\n"}}}}}}'
printf '%s\n' '{{"type":"stream_event","event":{{"type":"message_delta","delta":{{"stop_reason":"end_turn"}}}}}}'
sleep 30"##
        ));
        let mut cli = Cli::claude(Some(&path), None, "the rules".into()).unwrap();
        cli.warm();
        let start = std::time::Instant::now();
        assert_eq!(collect(cli.ask(ask())).await.unwrap(), "press #1\n");
        assert!(start.elapsed() < Duration::from_secs(10));
        let sent = std::fs::read_to_string(path.with_extension("in")).unwrap();
        assert!(sent.contains("[You answered:]\\npress #1\\n\\n[Now:]\\nthe window"));
        let args = std::fs::read_to_string(path.with_extension("args")).unwrap();
        assert!(args.contains("--tools\n\n--strict-mcp-config\n--setting-sources\n\n"));
    }

    #[tokio::test]
    async fn claude_with_a_tool_is_not_used() {
        let (_dir, path) = tool(
            r#"read -r line; echo '{"type":"system","subtype":"init","tools":["Bash"],"mcp_servers":[]}'
echo '{"type":"result","is_error":false,"result":"press #1"}'"#,
        );
        let mut cli = Cli::claude(Some(&path), None, String::new()).unwrap();
        let error = collect(cli.ask(ask())).await.unwrap_err();
        assert!(error.0.contains("its own tools"));
    }

    async fn short(reply: &mut Reply) -> Option<Short> {
        while let Some(piece) = reply.next().await {
            if let Err(why) = piece {
                assert!(why.0.contains("did not answer"), "{why}");
                return reply.short();
            }
        }
        panic!("it answered");
    }

    #[tokio::test]
    async fn claude_at_its_limit_says_until_when() {
        let until = |s: u64| Some(Short::Limit(at(&json!(s))));
        let rejected = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1798266347}}"#;
        let warning = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1798266347}}"#;
        let result = |more: &str| format!(r#"{{"type":"result","is_error":true,{more}}}"#);
        let assistant = |error: &str| format!(r#"{{"type":"assistant","error":"{error}"}}"#);
        for (lines, wanted) in [
            // As 2.1.358 says it.
            (
                vec![
                    rejected.to_string(),
                    assistant("rate_limit"),
                    result(
                        r#""api_error_status":429,"api_error":"usage_limit_reached","result":"You'"'"'ve hit your 5-hour limit""#,
                    ),
                ],
                until(1798266347),
            ),
            (
                vec![
                    r#"{"type":"system","subtype":"api_retry","usage_limit":{"resets_at":5}}"#
                        .into(),
                ],
                until(5),
            ),
            (
                vec![
                    assistant("billing_error"),
                    result(r#""result":"Credit balance is too low""#),
                ],
                Some(Short::Limit(None)),
            ),
            // Older versions only have words.
            (
                vec![result(
                    r#""result":"Claude AI usage limit reached|1798266347""#,
                )],
                Some(Short::Limit(None)),
            ),
            // Too many at once, with the plan far from used up.
            (
                vec![
                    warning.into(),
                    assistant("rate_limit"),
                    result(r#""api_error_status":429,"result":"API Error""#),
                ],
                Some(Short::Busy),
            ),
            // Paid extra usage went on, and something else went wrong.
            (
                vec![
                    rejected.into(),
                    assistant("server_error"),
                    result(r#""api_error_status":500,"result":"API Error""#),
                ],
                None,
            ),
            (
                vec![
                    assistant("authentication_failed"),
                    result(r#""api_error_status":401,"result":"Please run /login""#),
                ],
                None,
            ),
        ] {
            let lines: String = lines.iter().map(|l| format!("echo '{l}'\n")).collect();
            let (_dir, path) = tool(&format!("read -r line\n{INIT}\n{lines}"));
            let mut cli = Cli::claude(Some(&path), None, String::new()).unwrap();
            assert_eq!(short(&mut cli.ask(ask())).await, wanted, "{lines}");
        }
    }

    #[tokio::test]
    async fn codex_exec_at_its_limit() {
        let limit = Some(Short::Limit(None));
        for (words, wanted) in [
            (
                "You\u{2019}ve hit your usage limit. Try again later.",
                limit,
            ),
            (
                "Quota exceeded. Check your plan and billing details.",
                limit,
            ),
            (
                "Your workspace is out of credits. Add credits to continue.",
                limit,
            ),
            (
                "exceeded retry limit, last status: 429 Too Many Requests",
                Some(Short::Busy),
            ),
            ("unexpected status 401 Unauthorized", None),
            ("The task says: You've hit your usage limit", None),
        ] {
            for event in [
                json!({"type": "error", "message": words}),
                json!({"type": "turn.failed", "error": {"message": words}}),
            ] {
                let event = event.to_string().replace('\'', "'\"'\"'");
                let (_dir, path) = tool(&format!("{CODEX}\necho '{event}'"));
                let mut cli = Cli::codex(Some(&path), None, String::new()).unwrap();
                assert_eq!(short(&mut cli.ask(ask())).await, wanted, "{words}");
            }
        }
    }

    const CODEX: &str = r##"if [ "$1" = features ]; then
echo 'shell_tool stable true'; echo 'apps stable true'; echo 'other stable true'; exit; fi
[ "$1" = exec ] || exit 2
cat > "$0.in"; printf '%s\n' "$@" > "$0.args"
"##;

    #[tokio::test]
    async fn codex_runs_with_every_tool_it_knows_switched_off() {
        let (_dir, path) = tool(&format!(
            r##"{CODEX}
echo '{{"type":"item.completed","item":{{"type":"agent_message","text":"wait 200"}}}}'
echo '{{"type":"turn.completed"}}'"##
        ));
        let mut cli = Cli::codex(Some(&path), Some("m".into()), "the rules".into()).unwrap();
        assert_eq!(collect(cli.ask(ask())).await.unwrap(), "wait 200");
        let args = std::fs::read_to_string(path.with_extension("args")).unwrap();
        assert!(args.contains("features.shell_tool=false") && args.contains("features.apps=false"));
        assert!(!args.contains("features.hooks") && args.contains("read-only"));
        assert!(std::fs::read_to_string(path.with_extension("in"))
            .unwrap()
            .starts_with("the rules"));
    }

    #[tokio::test]
    async fn codex_that_uses_a_tool_or_cannot_say_is_not_used() {
        for script in [
            format!(
                r##"{CODEX}
echo '{{"type":"item.started","item":{{"type":"command_execution"}}}}'
echo '{{"type":"turn.completed"}}'"##
            ),
            "echo unknown command; exit 2".to_string(),
        ] {
            let (_dir, path) = tool(&script);
            let mut cli = Cli::codex(Some(&path), None, String::new()).unwrap();
            let error = collect(cli.ask(ask())).await.unwrap_err();
            assert!(error.0.contains("its own tools"), "{error}");
        }
    }

    #[tokio::test]
    async fn dropping_the_answer_ends_the_whole_process_tree() {
        let (_dir, path) = tool(r#"sleep 60 & echo $! > "$0.pid"; wait"#);
        let mut cli = Cli::claude(Some(&path), None, String::new()).unwrap();
        let reply = cli.ask(ask());
        let pid_file = path.with_extension("pid");
        for _ in 0..200 {
            if std::fs::read_to_string(&pid_file).is_ok_and(|p| !p.trim().is_empty()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        drop(reply);
        for _ in 0..100 {
            // Gone, or dead and not collected yet.
            let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if state.is_empty() || state.contains(") Z ") {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if cfg!(target_os = "linux") {
            panic!("still running");
        }
    }
}
