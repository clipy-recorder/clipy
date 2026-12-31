//! Talks to the driver over its standard input and output (MCP, one JSON
//! message per line).
//!
//! The driver gets a private home, no telemetry and no update check, and
//! only the tools named here. It ends with this client.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};

/// Every driver tool this crate calls. Anything else is refused here, before
/// it reaches the driver: no scripts, no clipboard reads, no settings, no
/// killing apps, no browser tools.
const TOOLS: &[&str] = &[
    "list_apps",
    "list_windows",
    "get_window_state",
    "get_screen_size",
    "get_cursor_position",
    "launch_app",
    "bring_to_front",
    "click",
    "drag",
    "type_text",
    "press_key",
    "hotkey",
    "scroll",
    "start_recording",
    "stop_recording",
];

const START_TIMEOUT: Duration = Duration::from_secs(20);
/// A driver that is silent this long is not coming back. Opening an app may
/// take it eight seconds.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DriverError {
    /// The process ended or stopped answering. Nothing works after this.
    #[error("the computer-use driver stopped working")]
    Gone,
    /// It answered that it could not do it.
    #[error("{message}")]
    Refused {
        /// The driver's own code, for example "stale_element_token".
        code: String,
        message: String,
    },
}

impl DriverError {
    #[cfg(test)]
    pub fn code(&self) -> &str {
        match self {
            DriverError::Gone => "gone",
            DriverError::Refused { code, .. } => code,
        }
    }
}

/// What a tool returned.
#[derive(Debug, Default)]
pub(crate) struct Reply {
    pub data: Value,
    /// The first image, decoded from base64.
    pub image: Option<Vec<u8>>,
}

type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Value>>>>>;

/// One running driver.
pub(crate) struct Client {
    child: Mutex<Child>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    /// None once the driver is gone.
    waiting: Waiting,
    next_id: AtomicU64,
}

impl Client {
    /// Starts the driver. `home` is a private folder for its own files.
    pub async fn start(path: &Path, home: &Path) -> Result<Client, String> {
        let mut command = Command::new(path);
        command
            // In this process's own name: no background service, no windows
            // or prompts of its own.
            .args(["mcp", "--direct", "--embedded", "--legacy-mcp"])
            .current_dir(home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        environment(&mut command, home);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command
            .spawn()
            .map_err(|e| format!("the computer-use driver could not start ({e})"))?;
        let mut stdin = child.stdin.take().ok_or("no input to the driver")?;
        let stdout = child.stdout.take().ok_or("no output from the driver")?;
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        // A writer of its own, so a cancelled call never leaves half a line.
        let (out, mut lines) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if stdin.write_all(&line).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(read(stdout, Arc::clone(&waiting)));
        let client = Client {
            child: Mutex::new(child),
            out,
            waiting,
            next_id: AtomicU64::new(1),
        };
        let hello = json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "clipy", "version": env!("CARGO_PKG_VERSION")},
        });
        client
            .request("initialize", hello, START_TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        Ok(client)
    }

    fn send(&self, message: &Value) {
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        let _ = self.out.send(line);
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, DriverError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        match lock(&self.waiting).as_mut() {
            Some(waiting) => waiting.insert(id, tx),
            None => return Err(DriverError::Gone),
        };
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let answer = tokio::time::timeout(timeout, rx).await;
        let message = match answer {
            Ok(Ok(message)) => message,
            // It hangs, or it ended: it must not finish something later.
            _ => {
                self.kill();
                return Err(DriverError::Gone);
            }
        };
        if let Some(error) = message.get("error") {
            return Err(refused(error, error["message"].as_str().unwrap_or("")));
        }
        Ok(message["result"].clone())
    }

    /// Calls a tool. Only the ones in the list above.
    pub async fn call(&self, tool: &str, args: Value) -> Result<Reply, DriverError> {
        if !TOOLS.contains(&tool) {
            return Err(DriverError::Refused {
                code: "not_allowed".into(),
                message: format!("Clipy does not use the driver's {tool} tool."),
            });
        }
        let params = json!({"name": tool, "arguments": args});
        let result = self.request("tools/call", params, CALL_TIMEOUT).await?;
        let content = result["content"].as_array().cloned().unwrap_or_default();
        if result["isError"].as_bool() == Some(true) {
            let text = content.iter().find_map(|c| c["text"].as_str());
            return Err(refused(&result["structuredContent"], text.unwrap_or("")));
        }
        let image = content
            .iter()
            .filter(|c| c["type"] == "image")
            .find_map(|c| c["data"].as_str())
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok());
        Ok(Reply {
            data: result["structuredContent"].clone(),
            image,
        })
    }

    /// Ends the driver now, whatever it is doing.
    pub fn kill(&self) {
        let _ = lock(&self.child).start_kill();
        *lock(&self.waiting) = None;
    }

    #[cfg(test)]
    pub fn pid(&self) -> Option<u32> {
        lock(&self.child).id()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The driver's refusal in one short line. It may quote the screen.
fn refused(details: &Value, text: &str) -> DriverError {
    let code = [&details["refusal"]["code"], &details["code"]]
        .into_iter()
        .find_map(Value::as_str)
        .unwrap_or("failed")
        .to_string();
    let first = text.lines().next().unwrap_or("").trim();
    let message = match code.as_str() {
        "background_unavailable" => {
            "This app takes that only when it is in front. Pressing a control still works."
        }
        "foreground_unavailable" => "The window could not be brought to the front.",
        "stale_element_token" | "stale_revision" => "The window changed before it could be done.",
        _ if first.is_empty() => "The driver could not do it.",
        _ => first,
    };
    DriverError::Refused {
        code,
        message: crate::folder::one_line(message, 200),
    }
}

async fn read(stdout: ChildStdout, waiting: Waiting) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message["id"].as_u64() else {
            continue;
        };
        // An answer nobody waits for any more belongs to a stopped call.
        let sender = lock(&waiting).as_mut().and_then(|w| w.remove(&id));
        if let Some(sender) = sender {
            let _ = sender.send(message);
        }
    }
    *lock(&waiting) = None;
}

/// The driver's environment: this one without anything meant for the driver,
/// then the settings that keep it private and quiet.
fn environment(command: &mut Command, home: &Path) {
    for (name, _) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_uppercase();
        let secret = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"]
            .iter()
            .any(|end| upper.ends_with(end));
        if upper.starts_with("CUA_") || secret {
            command.env_remove(&name);
        }
    }
    command
        .env("CUA_HOME", home)
        .env("CUA_DRIVER_RS_HOME", home)
        .env("CUA_TELEMETRY", "0")
        .env("CUA_TELEMETRY_ENABLED", "0")
        .env("DO_NOT_TRACK", "1")
        .env("CUA_DRIVER_RS_UPDATE_CHECK", "false")
        .env("CUA_DRIVER_DISABLE_RUN_SCRIPT", "1");
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A stand-in driver: a shell script that answers by line.
    fn script(dir: &Path, body: &str) -> std::path::PathBuf {
        let path = dir.join("driver.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        crate::folder::make_executable(&path).unwrap();
        path
    }

    const HELLO: &str = r#"read l; echo '{"jsonrpc":"2.0","id":1,"result":{}}'; read l"#;

    #[tokio::test]
    async fn a_driver_that_ends_is_gone_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(dir.path(), &format!("{HELLO}; read l; exit 1"));
        let client = Client::start(&path, dir.path()).await.unwrap();
        let began = std::time::Instant::now();
        let error = client.call("list_windows", json!({})).await.unwrap_err();
        assert_eq!(error, DriverError::Gone);
        assert!(began.elapsed() < Duration::from_secs(2));
        // And it stays gone.
        let again = client.call("list_windows", json!({})).await.unwrap_err();
        assert_eq!(again, DriverError::Gone);
    }

    #[tokio::test]
    async fn an_answer_to_a_dropped_call_is_not_taken_for_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(
            dir.path(),
            &format!(
                r#"{HELLO}; read l; read l; echo 'noise'
echo '{{"jsonrpc":"2.0","id":2,"result":{{"structuredContent":{{"n":2}}}}}}'
echo '{{"jsonrpc":"2.0","id":3,"result":{{"structuredContent":{{"n":3}}}}}}'; read l"#
            ),
        );
        let client = Client::start(&path, dir.path()).await.unwrap();
        let first = client.call("list_windows", json!({}));
        let _ = tokio::time::timeout(Duration::from_millis(50), first).await;
        let reply = client.call("list_windows", json!({})).await.unwrap();
        assert_eq!(reply.data["n"], 3);
    }

    #[tokio::test]
    async fn other_tools_never_reach_the_driver() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        let path = script(
            dir.path(),
            &format!("{HELLO}; read l; echo \"$l\" > {}; exit", log.display()),
        );
        let client = Client::start(&path, dir.path()).await.unwrap();
        for tool in [
            "run_script",
            "kill_app",
            "install_extension",
            "set_config",
            "check_for_update",
            "parse_visual_regions",
            "clipboard_read",
            "browser_navigate",
            "page",
            "run_steps",
        ] {
            let error = client.call(tool, json!({})).await.unwrap_err();
            assert_eq!(error.code(), "not_allowed", "{tool}");
        }
        assert!(!log.exists());
    }

    #[tokio::test]
    async fn the_driver_starts_private_and_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(
            dir.path(),
            &format!("env > {}/env; {HELLO}; read l", dir.path().display()),
        );
        std::env::set_var("CUA_API_KEY_TEST", "x");
        std::env::set_var("CLIPY_ACT_TEST_TOKEN", "secret-value");
        let client = Client::start(&path, dir.path()).await.unwrap();
        assert!(client.pid().is_some());
        let env = std::fs::read_to_string(dir.path().join("env")).unwrap();
        for line in [
            "CUA_TELEMETRY=0",
            "CUA_TELEMETRY_ENABLED=0",
            "DO_NOT_TRACK=1",
            "CUA_DRIVER_RS_UPDATE_CHECK=false",
            "CUA_DRIVER_DISABLE_RUN_SCRIPT=1",
        ] {
            assert!(env.lines().any(|l| l == line), "{line} is missing");
        }
        assert!(!env.contains("CUA_API_KEY_TEST") && !env.contains("secret-value"));
    }
}
