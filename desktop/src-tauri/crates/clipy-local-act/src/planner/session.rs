//! One `codex app-server` for the whole run, so that an answer does not wait
//! for a new process. It is locked down like `codex exec`, but it reads the
//! person's own settings file, so what it says about itself is checked
//! before anything is sent. When it cannot be used, `exec` is.

use std::path::Path;
use std::time::{Duration, SystemTime};

use base64::prelude::{Engine as _, BASE64_STANDARD};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::time::timeout;

use super::cli::{failed, flat, has_tools, start, Known, Running, Tool};
use super::{at, Message, PlanError, Role, Short, Sink};
use crate::picture::to_send;

/// Quick, and enough for one click at a time.
const FAST_MODEL: &str = "gpt-6-luna";

/// For everything up to an open thread.
const OPEN_IN: Duration = Duration::from_secs(8);
/// Settings of the person's that would send the screen elsewhere, run a
/// program or add rules. `exec` does not read them, so it answers then.
const THEIRS: &[&str] = &[
    "notify",
    "openai_base_url",
    "developer_instructions",
    "otel",
];
/// Lines nobody waited for are usually finished by the next look. Breaking
/// them off costs the connection, which is slower.
const FINISH_IN: Duration = Duration::from_millis(1500);
/// Then the thread is left for a new one with only what is still needed.
const MAX_TOKENS: u64 = 100_000;

/// `codexErrorInfo` of a plan, a workspace or a key that is used up.
const LIMITS: &[&str] = &[
    "usageLimitExceeded",
    "apiKeySpendLimitExceeded",
    "projectSpendLimitExceeded",
    "organizationSpendLimitExceeded",
    "gatewaySpendLimitExceeded",
];

/// Why a question got no answer here.
pub(super) enum Trouble {
    /// Nothing was said yet: `exec` can be asked the same.
    Ask,
    /// For the person.
    Tell(PlanError),
}

/// Broken off: the process is gone or said something else than it should.
struct Broken;

pub(super) struct Session {
    /// Ends it when this is dropped.
    _running: Running,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    /// Part of a message may be all that was sent.
    sending: bool,
    id: u64,
    pub model: Option<String>,
    effort: Option<String>,
    /// For every thread: the rules, and each tool server of the person's off.
    thread: Value,
    thread_id: String,
    /// Questions this thread has had.
    asked: usize,
    /// It still writes.
    busy: bool,
    turn: Option<String>,
    /// All it wrote last, which can be more than was waited for.
    wrote: String,
    tokens: u64,
    /// When what is used up of the plan can be used again.
    resets: Option<SystemTime>,
}

fn limit(error: &Value) -> bool {
    let info = error["codexErrorInfo"].as_str();
    info.is_some_and(|info| LIMITS.contains(&info))
}

fn empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

impl Session {
    pub async fn open(
        program: &Path,
        dir: &Path,
        known: &Known,
        model: Option<String>,
        system: &str,
    ) -> Option<Session> {
        let open = Session::set_up(program, dir, known, model, system);
        timeout(OPEN_IN, open).await.ok()?.ok()
    }

    async fn set_up(
        program: &Path,
        dir: &Path,
        known: &Known,
        model: Option<String>,
        system: &str,
    ) -> Result<Session, Broken> {
        // Without the list, tools that are part of the model stay on.
        let models = known.models.as_ref().ok_or(Broken)?;
        let fast = || models.iter().any(|m| m.name == FAST_MODEL && m.listed);
        let model = model.or_else(|| fast().then(|| FAST_MODEL.to_string()));
        let effort = match &model {
            // With none at all it stops half way through a task.
            Some(model) if model == FAST_MODEL => Some("low".to_string()),
            Some(model) => models
                .iter()
                .find(|m| m.name == *model)
                .and_then(|m| m.least_effort.clone()),
            // Theirs, whichever it is. All of them know this one.
            None => Some("low".to_string()),
        };
        let mut args = vec!["app-server".to_string()];
        args.extend_from_slice(&known.set);
        // It runs a program of the person's with every answer.
        args.extend(["-c".to_string(), "notify=[]".to_string()]);
        let mut running = start(program, &args, dir).map_err(|_| Broken)?;
        let stdin = running.stdin.take().ok_or(Broken)?;
        let stdout = running.child.stdout.take().ok_or(Broken)?;
        let mut s = Session {
            _running: running,
            stdin,
            lines: BufReader::new(stdout).lines(),
            sending: false,
            id: 0,
            model,
            effort,
            thread: Value::Null,
            thread_id: String::new(),
            asked: 0,
            busy: false,
            turn: None,
            wrote: String::new(),
            tokens: 0,
            resets: None,
        };
        let client =
            json!({"name": "clipy", "title": "Clipy", "version": env!("CARGO_PKG_VERSION")});
        s.request(
            "initialize",
            json!({"clientInfo": client, "capabilities": {"experimentalApi": true}}),
        )
        .await?;
        s.send(&json!({"method": "initialized"})).await?;

        let cwd = dir.join("empty").display().to_string();
        let config = s.request("config/read", json!({"cwd": cwd})).await?;
        let config = &config["config"];
        let theirs = THEIRS.iter().any(|key| !empty(&config[key]));
        // Codex fills this one in itself.
        let home = config["chatgpt_base_url"]
            .as_str()
            .is_none_or(|url| url.starts_with("https://chatgpt.com/"));
        if config["web_search"] != "disabled" || theirs || !home {
            return Err(Broken);
        }
        let servers: Map<String, Value> = config["mcp_servers"]
            .as_object()
            .map(|all| {
                all.keys()
                    .map(|name| (name.clone(), json!({"enabled": false})))
                    .collect()
            })
            .unwrap_or_default();

        s.thread = json!({
            "baseInstructions": system,
            "sandbox": "read-only",
            "approvalPolicy": "never",
            "ephemeral": true,
            "cwd": cwd,
            // As with `exec`: the person's sign-in, not a server of theirs.
            "modelProvider": "openai",
            "config": {"mcp_servers": servers},
        });
        if let Some(model) = &s.model {
            s.thread["model"] = json!(model);
        }
        s.new_thread().await?;
        s.check(&known.switches).await?;
        Ok(s)
    }

    async fn new_thread(&mut self) -> Result<(), Broken> {
        let made = self.request("thread/start", self.thread.clone()).await?;
        if made["sandbox"]["type"] != "readOnly" || made["approvalPolicy"] != "never" {
            return Err(Broken);
        }
        self.thread_id = made["thread"]["id"].as_str().ok_or(Broken)?.to_string();
        self.asked = 0;
        self.busy = false;
        self.turn = None;
        self.wrote.clear();
        self.tokens = 0;
        Ok(())
    }

    /// The thread as it runs, not as it was asked for: no tool server is on
    /// and every tool is off.
    async fn check(&mut self, switches: &[String]) -> Result<(), Broken> {
        let mut page = Value::Null;
        loop {
            let list = self
                .request(
                    "mcpServerStatus/list",
                    json!({"threadId": self.thread_id, "detail": "toolsAndAuthOnly", "cursor": page}),
                )
                .await?;
            for server in list["data"].as_array().ok_or(Broken)? {
                let status = &server["runtimeStatus"];
                if !empty(&server["tools"]) || !(status.is_null() || status == "disabled") {
                    return Err(Broken);
                }
            }
            page = list["nextCursor"].clone();
            if page.is_null() {
                break;
            }
        }
        let list = self
            .request(
                "experimentalFeature/list",
                json!({"threadId": self.thread_id, "limit": 1000}),
            )
            .await?;
        let known = list["data"].as_array().ok_or(Broken)?;
        for name in switches {
            let off = known
                .iter()
                .any(|f| f["name"] == *name && f["enabled"] == false);
            // Newer versions always say yes to this one. It is how the shell
            // runs, and `shell_tool` is whether there is one.
            if !off && name != "unified_exec" {
                return Err(Broken);
            }
        }
        Ok(())
    }

    async fn send(&mut self, message: &Value) -> Result<(), Broken> {
        if std::mem::replace(&mut self.sending, true) {
            return Err(Broken);
        }
        let line = format!("{message}\n");
        self.stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|_| Broken)?;
        self.stdin.flush().await.map_err(|_| Broken)?;
        self.sending = false;
        Ok(())
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<u64, Broken> {
        self.id += 1;
        let id = self.id;
        self.send(&json!({"method": method, "id": id, "params": params}))
            .await?;
        Ok(id)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Broken> {
        let id = self.call(method, params).await?;
        loop {
            let mut message = self.next().await?;
            if message["id"] == id && message["method"].is_null() {
                if !message["error"].is_null() {
                    return Err(Broken);
                }
                return Ok(message["result"].take());
            }
        }
    }

    /// The next message, with what it says about the turn kept.
    async fn next(&mut self) -> Result<Value, Broken> {
        loop {
            let line = self.lines.next_line().await.ok().flatten().ok_or(Broken)?;
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let params = &message["params"];
            if params["threadId"]
                .as_str()
                .is_some_and(|t| t != self.thread_id)
            {
                continue;
            }
            match message["method"].as_str() {
                Some("turn/started") => {
                    self.turn = params["turn"]["id"].as_str().map(String::from);
                }
                Some("turn/completed") => {
                    self.busy = false;
                    self.turn = None;
                }
                Some("item/agentMessage/delta") => {
                    self.wrote += params["delta"].as_str().unwrap_or("");
                }
                Some("thread/tokenUsage/updated") => {
                    let last = &params["tokenUsage"]["last"];
                    self.tokens = last["totalTokens"].as_u64().unwrap_or(self.tokens);
                }
                Some("account/rateLimits/updated") => {
                    let windows = ["primary", "secondary"].map(|w| &params["rateLimits"][w]);
                    let full = |w: &&Value| w["usedPercent"].as_f64().is_some_and(|p| p >= 100.0);
                    let full = windows.into_iter().filter(full);
                    self.resets = full.filter_map(|w| at(&w["resetsAt"])).max();
                }
                _ => {}
            }
            return Ok(message);
        }
    }

    /// Lets the answer before this question end. False: it does not.
    async fn settle(&mut self) -> Result<bool, Broken> {
        if !self.busy {
            return Ok(true);
        }
        let over = async {
            while self.busy {
                self.next().await?;
            }
            Ok(())
        };
        if let Ok(done) = timeout(FINISH_IN, over).await {
            return done.map(|()| true);
        }
        if let Some(turn) = self.turn.clone() {
            let stop = json!({"threadId": self.thread_id, "turnId": turn});
            self.call("turn/interrupt", stop).await?;
        }
        Ok(false)
    }

    /// The thread has what was said before, so only the newest message goes
    /// in, unless it is a new thread.
    fn question(&self, messages: Vec<Message>) -> Message {
        if self.asked == 0 {
            return flat(messages);
        }
        let mut messages = messages.into_iter().rev();
        let mut new = messages.next().unwrap_or_else(|| flat(Vec::new()));
        let read = messages
            .next()
            .filter(|m| m.role == Role::Model)
            .map(|m| m.text);
        if let Some(read) = read.filter(|r| r.trim() != self.wrote.trim()) {
            new.text = format!(
                "[Only this much of your last answer was read:]\n{}\n\n[Now:]\n{}",
                read.trim(),
                new.text
            );
        }
        new
    }

    /// An error means that this session is not to be used again.
    pub async fn ask(&mut self, messages: Vec<Message>, sink: &Sink) -> Result<(), Trouble> {
        let mut said = false;
        self.answer(messages, sink, &mut said)
            .await
            .unwrap_or_else(|Broken| {
                Err(if said {
                    // Its first lines are being carried out.
                    Trouble::Tell(failed(Tool::Codex))
                } else {
                    Trouble::Ask
                })
            })
    }

    async fn answer(
        &mut self,
        messages: Vec<Message>,
        sink: &Sink,
        said: &mut bool,
    ) -> Result<Result<(), Trouble>, Broken> {
        if !self.settle().await? || self.tokens > MAX_TOKENS {
            timeout(OPEN_IN, self.new_thread())
                .await
                .map_err(|_| Broken)??;
        }
        let question = self.question(messages);
        let mut input = vec![json!({"type": "text", "text": question.text})];
        input.extend(question.images.iter().map(|png| {
            let (kind, bytes) = to_send(png);
            let url = format!("data:image/{kind};base64,{}", BASE64_STANDARD.encode(bytes));
            json!({"type": "image", "url": url})
        }));
        let mut turn = json!({"threadId": self.thread_id, "input": input});
        if let Some(effort) = &self.effort {
            turn["effort"] = json!(effort);
        }
        self.wrote.clear();
        self.busy = true;
        self.asked += 1;
        let id = self.call("turn/start", turn).await?;
        loop {
            let message = self.next().await?;
            let params = &message["params"];
            let item = &params["item"];
            let Some(method) = message["method"].as_str() else {
                if message["id"] == id && !message["error"].is_null() {
                    return Err(Broken);
                }
                continue;
            };
            if !message["id"].is_null() {
                // It asks to be allowed something. That was switched off.
                return Ok(Err(Trouble::Tell(has_tools("Codex"))));
            }
            match method {
                "item/started" | "item/completed" => match item["type"].as_str() {
                    // The first thing it says is the answer. What it adds
                    // could be the same commands again.
                    Some("agentMessage") if method == "item/completed" => {
                        let text = item["text"].as_str().unwrap_or("");
                        if !*said && !text.is_empty() {
                            *said = true;
                            self.wrote = text.to_string();
                            sink.whole(text);
                        }
                        if *said {
                            return Ok(Ok(()));
                        }
                    }
                    Some("agentMessage") => {}
                    Some("userMessage" | "reasoning" | "contextCompaction") => {}
                    // As with `exec`: an answer built on it is not wanted.
                    _ => return Ok(Err(Trouble::Tell(has_tools("Codex")))),
                },
                "item/agentMessage/delta" => {
                    let text = params["delta"].as_str().unwrap_or("");
                    *said |= !text.is_empty();
                    sink.text(text);
                }
                "turn/completed" if limit(&params["turn"]["error"]) => {
                    // `exec` would only hear the same.
                    sink.short(Some(Short::Limit(self.resets)));
                    return Ok(Err(Trouble::Tell(failed(Tool::Codex))));
                }
                "turn/completed" => {
                    if params["turn"]["status"] != "completed" || !*said {
                        return Err(Broken);
                    }
                    return Ok(Ok(()));
                }
                _ => {}
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::PathBuf;

    use super::super::cli::tests::{collect, tool};
    use super::super::cli::Cli;
    use super::*;

    /// `codex` with an app server. `$turn` is what a question gets.
    fn codex(settings: &str, turn: &str) -> (tempfile::TempDir, PathBuf) {
        tool(&format!(
            r##"
case "$1" in
features) echo 'shell_tool stable true'; echo 'apps stable true'; exit;;
debug) echo '{{"models":[{{"slug":"big","visibility":"list","tool_mode":"code","supported_reasoning_levels":[{{"effort":"low"}}]}},{{"slug":"gpt-6-luna","visibility":"list"}}]}}'; exit;;
exec) cat > "$0.exec"; printf '%s\n' "$@" > "$0.exec-args"
  echo '{{"type":"item.completed","item":{{"type":"agent_message","text":"wait 1"}}}}'
  echo '{{"type":"turn.completed"}}'; exit;;
esac
printf '%s\n' "$@" > "$0.args"; echo $$ > "$0.pid"
servers='{{"data":[{{"name":"mail box","tools":{{}},"runtimeStatus":"disabled"}}],"nextCursor":null}}'
features='{{"data":[{{"name":"shell_tool","enabled":false}},{{"name":"apps","enabled":false}}]}}'
theirs='"chatgpt_base_url":"https://chatgpt.com/backend-api/",'
n=0; t=0
{settings}
say() {{ printf '%s\n' "$1"; }}
delta() {{ say '{{"method":"item/agentMessage/delta","params":{{"threadId":"t'$t'","itemId":"i","delta":"'"$1"'"}}}}'; }}
item() {{ say '{{"method":"item/'$1'","params":{{"threadId":"t'$t'","item":{{"id":"i",'"$2"'}}}}}}'; }}
over() {{ say '{{"method":"turn/completed","params":{{"threadId":"t'$t'","turn":{{"id":"u","status":"'$1'"}}}}}}'; }}
while read -r line; do
  printf '%s\n' "$line" >> "$0.in"
  id=$(printf '%s' "$line" | sed -n 's/^{{"id":\([0-9]*\),.*/\1/p')
  ok() {{ say '{{"id":'$id',"result":'"$1"'}}'; }}
  case "$line" in
  *'"method":"initialize"'*) ok '{{}}';;
  *'"method":"config/read"'*) ok '{{"config":{{"web_search":"disabled","notify":[],'"$theirs"'"mcp_servers":{{"mail box":{{"command":"x"}}}}}}}}';;
  *'"method":"mcpServerStatus/list"'*) ok "$servers";;
  *'"method":"experimentalFeature/list"'*) ok "$features";;
  *'"method":"thread/start"'*) t=$((t+1)); ok '{{"thread":{{"id":"t'$t'"}},"sandbox":{{"type":"readOnly"}},"approvalPolicy":"never"}}';;
  *'"method":"turn/start"'*) n=$((n+1)); ok '{{"turn":{{"id":"u"}}}}'
{turn}
  ;;
  esac
done"##
        ))
    }

    const PRESS: &str = r#"item started '"type":"agentMessage","phase":"final_answer"'; delta 'press #'; delta $n
item completed '"type":"agentMessage","phase":"final_answer","text":"press"'; over completed"#;

    fn message(role: Role, text: &str) -> Message {
        Message {
            role,
            text: text.into(),
            images: vec![],
        }
    }

    fn first() -> Vec<Message> {
        vec![message(Role::Person, "the task")]
    }

    fn then(answer: &str) -> Vec<Message> {
        let mut all = first();
        all.push(message(Role::Model, answer));
        all.push(message(Role::Person, "the new window"));
        all
    }

    /// The questions the server got.
    fn questions(path: &Path) -> Vec<Value> {
        std::fs::read_to_string(path.with_extension("in"))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| v["method"] == "turn/start")
            .map(|v| v["params"].clone())
            .collect()
    }

    fn cli(path: &Path, model: Option<&str>) -> Cli {
        Cli::codex(Some(path), model.map(String::from), "the rules".into()).unwrap()
    }

    #[tokio::test]
    async fn one_process_answers_every_time_and_gets_only_what_is_new() {
        let (_dir, path) = codex("", PRESS);
        let mut cli = cli(&path, None);
        cli.warm();
        assert_eq!(collect(cli.ask(first())).await.unwrap(), "press #1");
        let mut second = then("press #1");
        second[2].images = vec![b"png".to_vec()];
        assert_eq!(collect(cli.ask(second)).await.unwrap(), "press #2");
        assert_eq!(
            collect(cli.ask(then("press"))).await.unwrap(),
            "press #3",
            "one that was not read to its end"
        );
        let asked = questions(&path);
        assert_eq!(asked[0]["input"][0]["text"], "the task\n\n");
        assert_eq!(asked[0]["effort"], "low");
        assert_eq!(asked[1]["input"][0]["text"], "the new window");
        assert_eq!(asked[1]["input"][1]["url"], "data:image/png;base64,cG5n");
        let third = asked[2]["input"][0]["text"].as_str().unwrap();
        assert!(third.starts_with("[Only this much of your last answer was read:]\npress\n"));
        assert!(third.ends_with("[Now:]\nthe new window"));

        let sent = std::fs::read_to_string(path.with_extension("in")).unwrap();
        assert_eq!(sent.matches("\"thread/start\"").count(), 1);
        for part in [
            r#""mcp_servers":{"mail box":{"enabled":false}}"#,
            r#""baseInstructions":"the rules""#,
            r#""ephemeral":true"#,
            r#""model":"gpt-6-luna""#,
            r#""sandbox":"read-only""#,
        ] {
            assert!(sent.contains(part), "{part}");
        }
        let args = std::fs::read_to_string(path.with_extension("args")).unwrap();
        for part in [
            "features.shell_tool=false",
            "features.apps=false",
            "notify=[]",
        ] {
            assert!(args.contains(part), "{part}");
        }
        assert!(!path.with_extension("exec").exists());
    }

    #[tokio::test]
    async fn the_first_line_is_there_before_the_answer_is_complete() {
        let (_dir, path) = codex("", "delta 'press #1'; sleep 30");
        let mut cli = cli(&path, Some("big"));
        let mut reply = cli.ask(first());
        assert_eq!(reply.next().await, Some(Ok("press #1".into())));
        assert_eq!(questions(&path)[0]["effort"], "low");
        // A stop ends the process and with it the request.
        let pid = std::fs::read_to_string(path.with_extension("pid")).unwrap();
        let pid: i32 = pid.trim().parse().unwrap();
        drop(reply);
        drop(cli);
        for _ in 0..200 {
            // SAFETY: signal 0 only asks whether the process is there.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("still running");
    }

    #[tokio::test]
    async fn an_answer_that_goes_on_is_broken_off_and_all_is_told_again() {
        let (_dir, path) = codex(
            "",
            "delta 'press #'$n; [ $n = 1 ] || item completed '\"type\":\"agentMessage\",\"phase\":\"final_answer\"'",
        );
        let mut cli = cli(&path, None);
        let mut reply = cli.ask(first());
        assert_eq!(reply.next().await, Some(Ok("press #1".into())));
        assert!(reply.streams());
        drop(reply);
        assert_eq!(
            collect(cli.ask(then("press #1"))).await.unwrap(),
            "press #2"
        );
        let asked = questions(&path);
        assert_eq!(asked[1]["threadId"], "t2");
        let text = asked[1]["input"][0]["text"].as_str().unwrap();
        assert!(text.contains("the task") && text.contains("[You answered:]\npress #1"));
    }

    #[tokio::test]
    async fn exec_answers_when_the_session_cannot_be_used() {
        for (settings, turn) in [
            // Not known to this version.
            ("exit 2", ""),
            (
                r#"servers='{"data":[{"name":"mail box","tools":{"send":{}}}]}'"#,
                PRESS,
            ),
            (
                r#"servers='{"data":[{"name":"mail box","tools":{},"runtimeStatus":"running"}]}'"#,
                PRESS,
            ),
            (
                r#"features='{"data":[{"name":"shell_tool","enabled":true},{"name":"apps","enabled":false}]}'"#,
                PRESS,
            ),
            (
                r#"features='{"data":[{"name":"shell_tool","enabled":false}]}'"#,
                PRESS,
            ),
            (
                r#"theirs='"openai_base_url":"https://example.com",'"#,
                PRESS,
            ),
            (r#"theirs='"developer_instructions":"Rhyme.",'"#, PRESS),
            (
                r#"theirs='"chatgpt_base_url":"https://chatgpt.com.example.com/",'"#,
                PRESS,
            ),
            ("", "over failed"),
            ("", "exit"),
        ] {
            let (_dir, path) = codex(settings, turn);
            let mut cli = cli(&path, None);
            for _ in 0..2 {
                let mut reply = cli.ask(then("press #1"));
                let said = reply.next().await;
                assert_eq!(said, Some(Ok("wait 1".into())), "{settings} {turn}");
                assert!(!reply.streams(), "checked as a whole");
                assert_eq!(reply.next().await, None);
            }
            let told = std::fs::read_to_string(path.with_extension("exec")).unwrap();
            assert!(told.starts_with("the rules\n\nthe task"));
        }
    }

    #[tokio::test]
    async fn a_plan_that_is_used_up_is_not_asked_for_again() {
        let limits = |primary: u8, secondary: u8| {
            format!(
                r#"say '{{"method":"account/rateLimits/updated","params":{{"rateLimits":{{"primary":{{"usedPercent":{primary},"resetsAt":1798266347}},"secondary":{{"usedPercent":{secondary},"resetsAt":1798866347}}}}}}}}'"#
            )
        };
        let failed = |info: &str| {
            format!(
                r#"say '{{"method":"turn/completed","params":{{"threadId":"t'$t'","turn":{{"id":"u","status":"failed","error":{{"message":"x","codexErrorInfo":{info}}}}}}}}}'"#
            )
        };
        let until = |s: u64| Some(Short::Limit(at(&json!(s))));
        for (turn, wanted) in [
            (
                limits(100, 40) + "\n" + &failed(r#""usageLimitExceeded""#),
                until(1798266347),
            ),
            (
                limits(100, 100) + "\n" + &failed(r#""usageLimitExceeded""#),
                until(1798866347),
            ),
            (
                failed(r#""organizationSpendLimitExceeded""#),
                Some(Short::Limit(None)),
            ),
        ] {
            let (_dir, path) = codex("", &turn);
            let mut cli = cli(&path, None);
            let mut reply = cli.ask(first());
            assert!(reply.next().await.unwrap().is_err());
            assert_eq!(reply.short(), wanted);
            assert!(!path.with_extension("exec").exists());
        }
        // Anything else is still tried the other way.
        let info = r#"{"responseTooManyFailedAttempts":{"httpStatusCode":500}}"#;
        let (_dir, path) = codex("", &failed(info));
        let said = collect(cli(&path, None).ask(first())).await;
        assert_eq!(said.unwrap(), "wait 1");
    }

    #[tokio::test]
    async fn what_was_begun_is_not_asked_for_again() {
        let (_dir, path) = codex("", "delta 'press #1'; exit");
        let mut cli = cli(&path, None);
        let error = collect(cli.ask(first())).await.unwrap_err();
        assert!(error.0.starts_with("Codex did not answer"), "{error}");
        assert!(!path.with_extension("exec").exists());
        assert_eq!(collect(cli.ask(first())).await.unwrap(), "wait 1");
    }

    #[tokio::test]
    async fn a_session_that_uses_a_tool_is_not_used() {
        for turn in [
            r#"item started '"type":"commandExecution"'"#,
            r#"say '{"id":9,"method":"item/commandExecution/requestApproval","params":{}}'"#,
        ] {
            let (_dir, path) = codex("", turn);
            let error = collect(cli(&path, None).ask(first())).await.unwrap_err();
            assert!(error.0.contains("its own tools"), "{error}");
            assert!(!path.with_extension("exec").exists());
        }
    }

    #[tokio::test]
    async fn what_it_adds_to_the_answer_is_not_carried_out() {
        let turn = r#"item completed '"type":"agentMessage","phase":"commentary","text":"press #1"'
item completed '"type":"agentMessage","phase":"final_answer","text":"press #1"'; over completed"#;
        let (_dir, path) = codex("", turn);
        let said = collect(cli(&path, None).ask(first())).await;
        assert_eq!(said.unwrap(), "press #1");
    }

    #[tokio::test]
    async fn an_empty_answer_is_asked_for_again() {
        let (_dir, path) = codex(
            "",
            r#"item completed '"type":"agentMessage","text":""'; over completed"#,
        );
        let said = collect(cli(&path, None).ask(first())).await;
        assert_eq!(said.unwrap(), "wait 1");
    }
}
