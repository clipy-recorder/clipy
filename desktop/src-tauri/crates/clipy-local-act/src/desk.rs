//! The windows on the screen, through the driver: which one is worked in,
//! reading it, sending one action to it, and knowing when it has settled.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::command::{Button, Command};
use crate::config::{Mode, WindowRef};
use crate::driver::{Client, DriverError, Reply};
use crate::folder::one_line;
use crate::instant::NOTCH;
use crate::look::{bounds, Look, Marks, Window};
use crate::picture::Pixels;
use crate::sites::{plain, site};

/// What an app is called on the disk. A Mac translates the names it shows
/// ("ターミナル"), but not the file names of its apps, so the safety gate reads
/// both. The driver only has the shown one.
#[cfg(target_os = "macos")]
fn program(pid: i64) -> Option<String> {
    let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let size = u32::try_from(path.len()).ok()?;
    let pid = i32::try_from(pid).ok()?;
    // SAFETY: the buffer is as long as it says.
    let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), size) };
    let path = path.get(..usize::try_from(len).ok()?)?;
    program_name(std::str::from_utf8(path).ok()?)
}
#[cfg(not(target_os = "macos"))]
fn program(_: i64) -> Option<String> {
    None
}

/// "Terminal" for /…/Terminal.app/Contents/MacOS/Terminal. None for a program
/// that is in no bundle: those have no windows.
#[cfg(any(test, target_os = "macos"))]
fn program_name(path: &str) -> Option<String> {
    let name = |part: &str| {
        let (name, kind) = part.rsplit_once('.')?;
        let bundle = matches!(kind, "app" | "bundle" | "xpc") && !name.is_empty();
        bundle.then(|| name.to_string())
    };
    path.split('/').rev().find_map(name)
}

/// How long the driver may take to list a window's controls. After its own
/// second a busy computer gets a list with the end missing.
const READ_BUDGET: Duration = Duration::from_secs(5);
/// The driver stops at 250 by itself, which is less than many web pages have.
const MAX_CONTROLS: u32 = 2000;
/// The driver's own pointer picture is a window too.
const OVERLAY: &str = "Cua.AgentCursorOverlay";
/// Width of the pictures that are only compared.
const THUMB: u32 = 200;
/// Between two of them.
pub(crate) const TICK: Duration = Duration::from_millis(40);
/// Equal ones in a row before a window is at rest.
const QUIET: u32 = 3;
/// Nothing visible after this long: it did nothing, or nothing to see.
const FIRST_CHANGE: Duration = Duration::from_millis(300);
/// Something is still moving: a video, a spinner. Go on anyway.
const SETTLE_CAP: Duration = Duration::from_millis(1500);
/// How long an app may take to show its window.
const LAUNCH: Duration = Duration::from_secs(10);
/// A page comes up in a browser window that is open, or in a new one. The new
/// one is there before this.
const NEW_WINDOW: Duration = Duration::from_millis(200);
/// How long an app may take to quit.
const QUITS: Duration = Duration::from_millis(900);
/// An app started in the background can come up without a window. Asked again,
/// it shows one, like a click on its Dock icon does.
const ASK_AGAIN: [Duration; 2] = [Duration::from_millis(2500), Duration::from_secs(6)];

/// An installed app, as the system lists it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct App {
    pub name: String,
    pub launch_path: Option<String>,
    pub bundle_id: Option<String>,
}

/// Short names that are said for longer ones.
const SHORT_NAMES: &[(&str, &str)] = &[
    ("chrome", "google chrome"),
    ("edge", "microsoft edge"),
    ("brave", "brave browser"),
    ("word", "microsoft word"),
    ("excel", "microsoft excel"),
    ("powerpoint", "microsoft powerpoint"),
    ("teams", "microsoft teams"),
    ("code", "visual studio code"),
    ("vscode", "visual studio code"),
    ("outlook", "microsoft outlook"),
];

/// Parts of the names of the apps that show web pages.
const BROWSERS: &[&str] = &[
    "safari",
    "chrome",
    "chromium",
    "firefox",
    "edge",
    "brave",
    "arc",
    "opera",
    "vivaldi",
    "orion",
    "duckduckgo",
    "zen",
    "dia",
    "comet",
    "atlas",
    "helium",
    "librewolf",
    "waterfox",
];

fn is_browser(w: &Window) -> bool {
    is_browser_name(&w.app)
}

pub(crate) fn is_browser_name(app: &str) -> bool {
    let app = app.to_lowercase();
    app.split(|c: char| !c.is_alphanumeric())
        .any(|word| BROWSERS.contains(&word))
        || app == "tor browser"
}

/// The apps that show the computer's files.
pub(crate) fn is_file_manager_name(app: &str) -> bool {
    let app = app.trim().to_lowercase();
    let app = app.strip_suffix(".exe").unwrap_or(&app);
    matches!(
        app,
        "finder"
            | "explorer"
            | "file explorer"
            | "windows explorer"
            | "files"
            | "nautilus"
            | "org.gnome.nautilus"
            | "dolphin"
            | "thunar"
            | "nemo"
            | "caja"
            | "pcmanfm"
            | "pcmanfm-qt"
    )
}

/// An installed browser that was named, by its path.
pub(crate) fn pick_browser(apps: &[App], name: &str) -> Result<App, String> {
    let found = pick_app(apps, name).ok().into_iter().flatten();
    found
        .into_iter()
        .find(|a| is_browser_name(&a.name) && a.launch_path.is_some())
        .ok_or_else(|| format!("{name} is not installed. Do not use another browser instead. Ask."))
}

pub(crate) struct Desk {
    pub client: Arc<Client>,
    foreground: bool,
    /// Open through the system, not the driver.
    system: bool,
    marks: Marks,
    /// The window worked in, and below it the ones it opened over.
    stack: Vec<Window>,
    /// Every window seen so far. A new one of the same app is a dialog.
    known: Vec<u64>,
}

/// Who starts an app or a page.
enum Start<'a> {
    /// The driver, and when to ask it again.
    Driver(Value, &'a [Duration]),
    /// The system: this app's path.
    App(&'a App, &'a str),
    /// The system: a web address, in this browser or the usual one.
    Page(&'a str, Option<&'a App>),
}

fn is_gone(e: &DriverError) -> bool {
    matches!(e, DriverError::Gone)
}

impl Desk {
    pub fn new(client: Client, mode: Mode, system: bool) -> Desk {
        Desk {
            client: Arc::new(client),
            foreground: mode == Mode::Drive,
            system,
            marks: Marks::default(),
            stack: Vec::new(),
            known: Vec::new(),
        }
    }

    /// Windows of other apps, the front one first.
    pub async fn windows(&self) -> Result<Vec<Window>, DriverError> {
        let reply = self.client.call("list_windows", json!({})).await?;
        let own = i64::from(std::process::id());
        let mut windows: Vec<Window> = reply.data["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w["is_on_screen"].as_bool() != Some(false))
            .filter_map(|w| {
                let app = one_line(w["app_name"].as_str().unwrap_or(""), 120);
                let title = one_line(w["title"].as_str().unwrap_or(""), 160);
                let pid = w["pid"].as_i64()?;
                let skip = pid == own || title.starts_with(OVERLAY) || app.is_empty();
                (!skip).then_some(Window {
                    pid,
                    id: w["window_id"].as_u64()?,
                    app,
                    // Asked for the window that is worked in, in `look`.
                    program: None,
                    title,
                    bounds: bounds(&w["bounds"]).unwrap_or_default(),
                    z: w["z_index"].as_i64().unwrap_or(0),
                })
            })
            .collect();
        windows.sort_by_key(|w| -w.z);
        Ok(windows)
    }

    pub fn window(&self) -> Option<&Window> {
        self.stack.last()
    }

    /// Did the window worked in come up over another one of its app?
    pub fn is_over(&self) -> bool {
        self.stack.len() > 1
    }

    /// Goes to a window, or to one that came up over the one worked in.
    pub fn work_in(&mut self, window: Window, over: bool) {
        if !over {
            self.stack.clear();
        }
        self.stack.push(window);
    }

    /// Chooses the window to begin in.
    pub async fn choose(&mut self, focus: Option<&WindowRef>) -> Result<(), DriverError> {
        let windows = self.windows().await?;
        self.known = windows.iter().map(|w| w.id).collect();
        let named = focus.and_then(|f| {
            let mut own = windows.iter().filter(|w| w.pid == f.pid);
            let exact = own.clone().find(|w| Some(w.id) == f.window_id);
            exact.or_else(|| own.next())
        });
        self.stack = named.or(windows.first()).cloned().into_iter().collect();
        Ok(())
    }

    /// Follows a dialog the app opened, and goes back when it closed. True
    /// when the window to work in is another one now.
    pub async fn follow(&mut self) -> Result<bool, DriverError> {
        let windows = self.windows().await?;
        let before = self.window().map(|w| w.id);
        let find = |id: u64| windows.iter().find(|w| w.id == id);
        self.stack.retain(|w| find(w.id).is_some());
        for w in &mut self.stack {
            if let Some(now) = find(w.id) {
                *w = now.clone();
            }
        }
        if let Some(top) = self.window().cloned() {
            let new = windows.iter().find(|w| {
                w.pid == top.pid
                    && w.z > top.z
                    && !self.known.contains(&w.id)
                    && w.bounds.w >= 40.0
                    && w.bounds.h >= 40.0
            });
            if let Some(new) = new {
                // A menu can be a window too, with nothing to read in it: its
                // rows are in the window it belongs to.
                if self.rows(new).await? >= 2 {
                    self.stack.push(new.clone());
                }
            }
        }
        self.known = windows.iter().map(|w| w.id).collect();
        Ok(self.window().map(|w| w.id) != before)
    }

    /// Works on where the person went. True when that is another window. A Mac
    /// says only the app: its front window then, when that is no small one that
    /// floats over the others. `never`: a window that is not to be worked in.
    pub async fn turn_to(
        &mut self,
        front: &WindowRef,
        never: impl Fn(&Window) -> bool,
    ) -> Result<bool, DriverError> {
        let windows = self.windows().await?;
        let mut own = windows.iter().filter(|w| w.pid == front.pid);
        let next = match front.window_id {
            Some(id) => own.find(|w| w.id == id),
            None => {
                let area = |w: &Window| w.bounds.w * w.bounds.h;
                let largest = own.clone().map(area).fold(0.0, f64::max);
                own.find(|w| area(w) * 4.0 >= largest)
            }
        };
        let new = |n: &&Window| !never(n) && self.stack.iter().all(|w| w.id != n.id);
        let Some(next) = next.filter(new) else {
            return Ok(false);
        };
        self.stack = vec![next.clone()];
        self.known = windows.iter().map(|w| w.id).collect();
        Ok(true)
    }

    async fn rows(&self, w: &Window) -> Result<usize, DriverError> {
        let args = json!({"pid": w.pid, "window_id": w.id, "include_screenshot": false,
                          "tree_format": "elements"});
        match self.client.call("get_window_state", args).await {
            Ok(reply) => Ok(reply.data["elements"].as_array().map_or(0, Vec::len)),
            Err(e) if is_gone(&e) => Err(e),
            Err(_) => Ok(0),
        }
    }

    /// Reads the window, with its picture or without.
    pub async fn look(&mut self, picture: bool) -> Result<Look, DriverError> {
        let Some(mut window) = self.window().cloned() else {
            return Ok(Look::nothing());
        };
        window.program = program(window.pid);
        let args = json!({"pid": window.pid, "window_id": window.id,
                          "include_screenshot": picture, "tree_format": "elements",
                          "max_elements": MAX_CONTROLS,
                          "timeout_ms": READ_BUDGET.as_millis() as u64});
        let Reply { data, image } = self.client.call("get_window_state", args).await?;
        let over = self.stack.len() > 1;
        Ok(Look::read(window, over, &data, image, &mut self.marks))
    }

    /// A small picture, only to compare. It does not touch what was read.
    pub async fn thumb(&self) -> Result<Option<Pixels>, DriverError> {
        let Some(w) = self.window() else {
            return Ok(None);
        };
        let args = json!({"pid": w.pid, "window_id": w.id, "display_only": true,
                          "include_accessibility_tree": false, "max_image_dimension": THUMB});
        match self.client.call("get_window_state", args).await {
            Ok(reply) => Ok(reply.image.and_then(|png| Pixels::decode(&png))),
            Err(e) if is_gone(&e) => Err(e),
            // The window closed, or it cannot be captured.
            Err(_) => Ok(None),
        }
    }

    /// After an action: waits until the window reacted. True when it changed
    /// at all since `before`.
    pub async fn settle(&self, before: Option<&Pixels>) -> Result<bool, DriverError> {
        let start = Instant::now();
        let Some(before) = before else {
            tokio::time::sleep(FIRST_CHANGE / 2).await;
            return Ok(true);
        };
        let mut last = before.clone();
        let mut changed = false;
        loop {
            tokio::time::sleep(TICK).await;
            let Some(now) = self.thumb().await? else {
                return Ok(true);
            };
            let moved = now.changed(&last);
            changed |= moved;
            let spent = start.elapsed();
            let still = changed && !moved;
            if still || (!changed && spent >= FIRST_CHANGE) || spent >= SETTLE_CAP {
                return Ok(changed);
            }
            last = now;
        }
    }

    /// Before a look to plan from: waits until nothing moves any more. One
    /// quiet moment is not enough for that. A button lets go first, and what
    /// it did shows up after.
    pub async fn rest(&self) -> Result<(), DriverError> {
        let start = Instant::now();
        let mut last = self.thumb().await?;
        let mut quiet = 0;
        while quiet < QUIET && start.elapsed() < SETTLE_CAP {
            tokio::time::sleep(TICK).await;
            let now = self.thumb().await?;
            let same = match (&now, &last) {
                (Some(a), Some(b)) => !a.changed(b),
                _ => false,
            };
            quiet = if same { quiet + 1 } else { 0 };
            last = now;
        }
        Ok(())
    }

    pub async fn cursor(&self) -> Option<(f64, f64)> {
        let reply = self.client.call("get_cursor_position", json!({})).await;
        let data = reply.ok()?.data;
        Some((data["x"].as_f64()?, data["y"].as_f64()?))
    }

    /// Size of the main display.
    pub async fn screen(&self) -> Option<(f64, f64)> {
        let reply = self.client.call("get_screen_size", json!({})).await;
        let data = reply.ok()?.data;
        Some((data["width"].as_f64()?, data["height"].as_f64()?))
    }

    /// Finds an installed app by the name the person or the model used. The
    /// driver would run a name it does not know as a command, so it only ever
    /// gets what the system's own list says.
    /// Two copies of one app can be installed: all of them, best first.
    pub async fn app(&self, name: &str) -> Result<Result<Vec<App>, String>, DriverError> {
        Ok(pick_app(&self.apps().await?, name))
    }

    pub async fn browser(&self, name: &str) -> Result<Result<App, String>, DriverError> {
        Ok(pick_browser(&self.apps().await?, name))
    }

    async fn apps(&self) -> Result<Vec<App>, DriverError> {
        let reply = self.client.call("list_apps", json!({})).await?;
        let text = |v: &Value| v.as_str().map(str::to_string).filter(|s| !s.is_empty());
        let apps: Vec<App> = reply.data["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                let app = App {
                    name: text(&a["name"])?,
                    launch_path: text(&a["launch_path"]),
                    bundle_id: text(&a["bundle_id"]),
                };
                (app.launch_path.is_some() || app.bundle_id.is_some()).then_some(app)
            })
            .collect();
        Ok(apps)
    }

    /// Goes to the app's window, starting the app when it has none.
    pub async fn open_app(&mut self, apps: &[App]) -> Result<bool, DriverError> {
        let windows = self.windows().await?;
        if let Some(w) = windows.iter().find(|w| apps.iter().any(|a| a.owns(w))) {
            self.stack = vec![w.clone()];
            return Ok(true);
        }
        let mut problem = None;
        for app in apps {
            if let Some(path) = app.launch_path.as_deref().filter(|_| self.system) {
                match self.launch(Start::App(app, path), windows.clone()).await {
                    Ok(true) => return Ok(true),
                    Ok(false) => {}
                    Err(e) if is_gone(&e) => return Err(e),
                    Err(e) => problem = Some(e),
                }
                continue;
            }
            let by_id = cfg!(target_os = "macos") || app.launch_path.is_none();
            let args = match (&app.bundle_id, &app.launch_path) {
                (Some(id), _) if by_id => json!({"bundle_id": id}),
                (_, Some(path)) => json!({"launch_path": path}),
                _ => continue,
            };
            match self
                .launch(Start::Driver(args, &ASK_AGAIN), windows.clone())
                .await
            {
                Err(e) if !is_gone(&e) => problem = Some(e),
                result => return result,
            }
        }
        problem.map_or(Ok(false), Err)
    }

    /// Puts the window worked in before all others and leaves it there.
    pub async fn raise(&self) -> Result<(), DriverError> {
        let Some(w) = self.window() else {
            return Ok(());
        };
        let args = json!({"pid": w.pid, "window_id": w.id});
        self.client.call("bring_to_front", args).await.map(drop)
    }

    /// Is the window wholly behind another one? A web page there sleeps.
    pub async fn covered(&self) -> Result<bool, DriverError> {
        let windows = self.windows().await?;
        let Some(w) = self.window() else {
            return Ok(false);
        };
        let Some(own) = windows.iter().find(|o| o.id == w.id) else {
            return Ok(false);
        };
        let (b, z) = (own.bounds, own.z);
        Ok(windows.iter().any(|o| {
            let over = o.bounds;
            o.z > z
                && over.x <= b.x
                && over.y <= b.y
                && over.x + over.w >= b.x + b.w
                && over.y + over.h >= b.y + b.h
        }))
    }

    /// `browser`: only in this one. On a Mac, where the system can do that.
    pub async fn open_url(
        &mut self,
        url: &str,
        browser: Option<&App>,
    ) -> Result<bool, DriverError> {
        let windows = self.windows().await?;
        // Asked again it would open the page twice.
        let start = if self.system || browser.is_some() {
            Start::Page(url, browser)
        } else {
            Start::Driver(json!({"urls": [url]}), &[])
        };
        self.launch(start, windows).await
    }

    /// True when a window came up for it.
    async fn launch(&mut self, how: Start<'_>, before: Vec<Window>) -> Result<bool, DriverError> {
        let start = Instant::now();
        let client = Arc::clone(&self.client);
        let system = match how {
            Start::Driver(..) => None,
            Start::App(_, what) | Start::Page(what, _) => Some(what),
        };
        if let Some(what) = system {
            let browser = match how {
                Start::Page(_, Some(browser)) => browser.launch_path.as_deref(),
                _ => None,
            };
            if !crate::direct::open(what, browser, false).await {
                return Err(DriverError::Refused {
                    code: "open_failed".into(),
                    message: String::new(),
                });
            }
        }
        let (args, again) = match &how {
            Start::Driver(args, again) => (args.clone(), *again),
            _ => (Value::Null, &[][..]),
        };
        // The system does not say which window it was.
        let fits = |w: &&Window| match &how {
            Start::Driver(..) => true,
            Start::App(app, _) => app.owns(w),
            Start::Page(_, Some(browser)) => browser.owns(w),
            Start::Page(..) => is_browser(w),
        };
        let cap = match &how {
            Start::Page(..) => LAUNCH / 2,
            _ => LAUNCH,
        };
        let moved_after = match &how {
            Start::Page(..) => NEW_WINDOW,
            _ => LAUNCH / 5,
        };
        let mut pid = None;
        if !args.is_null() {
            let reply = client.call("launch_app", args.clone()).await?;
            pid = reply.data["pid"].as_i64();
        }
        let mut again = again.iter();
        let mut next = again.next();
        loop {
            let windows = self.windows().await?;
            let new = |w: &&Window| !before.iter().any(|b| b.id == w.id);
            let own = windows.iter().filter(new).find(|w| Some(w.pid) == pid);
            // A browser that was open already shows the page in its window.
            let moved = windows.iter().find(|w| {
                let old = before.iter().find(|b| b.id == w.id);
                fits(w) && old.is_some_and(|b| b.title != w.title)
            });
            let found = own.or(windows.iter().filter(new).find(fits));
            if let Some(w) = found.or(moved.filter(|_| start.elapsed() > moved_after)) {
                self.stack = vec![w.clone()];
                self.known = windows.iter().map(|w| w.id).collect();
                return Ok(true);
            }
            if start.elapsed() > cap {
                return Ok(false);
            }
            if next.is_some_and(|at| start.elapsed() > *at) {
                next = again.next();
                match client.call("launch_app", args.clone()).await {
                    // It can have ended and started anew.
                    Ok(reply) => pid = reply.data["pid"].as_i64().or(pid),
                    Err(e) if is_gone(&e) => return Err(e),
                    Err(_) => {}
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Did the window close, or with `all` every window of its app? An app
    /// takes a moment to quit.
    pub async fn gone(&self, w: &Window, all: bool) -> Result<bool, DriverError> {
        let start = Instant::now();
        loop {
            let windows = self.windows().await?;
            let mut left = windows.iter();
            if !left.any(|o| o.id == w.id || (all && o.pid == w.pid)) {
                return Ok(true);
            }
            if start.elapsed() > QUITS {
                return Ok(false);
            }
            tokio::time::sleep(2 * TICK).await;
        }
    }

    /// Did the tab in this window close? Then the window shows another page,
    /// or it is gone. The page can ask whether to leave it instead, and two
    /// pages can have one title: then the answer is no.
    pub async fn tab_gone(&self, w: &Window) -> Result<bool, DriverError> {
        let start = Instant::now();
        loop {
            let windows = self.windows().await?;
            let now = windows.iter().find(|o| o.id == w.id);
            if now.is_none_or(|now| now.title != w.title) {
                return Ok(true);
            }
            if start.elapsed() > QUITS {
                return Ok(false);
            }
            tokio::time::sleep(2 * TICK).await;
        }
    }

    /// The driver calls for one command. `token` is the control it lands on.
    /// Points are pixels of `look`'s picture, which has to be the last one
    /// taken.
    pub fn calls(
        &self,
        command: &Command,
        token: Option<&str>,
        look: &Look,
    ) -> Vec<(&'static str, Value)> {
        let base = |more: Value| {
            let mode = if self.foreground {
                "foreground"
            } else {
                "background"
            };
            let mut args = json!({"pid": look.window.pid, "window_id": look.window.id,
                                  "delivery_mode": mode});
            // `settle` and `follow` see to that. The other systems' drivers
            // do not wait, and refuse an action that says so.
            if cfg!(target_os = "macos") {
                args["post_action_wait"] = json!("none");
            }
            if let (Some(args), Value::Object(more)) = (args.as_object_mut(), more) {
                args.extend(more);
            }
            args
        };
        match command {
            Command::Press { .. } => vec![("click", base(json!({"element_token": token})))],
            Command::Click {
                x,
                y,
                button,
                count,
            } => {
                let args = match token {
                    Some(token) => json!({"element_token": token}),
                    None => json!({"x": x, "y": y, "button": button.id(), "count": count}),
                };
                vec![("click", base(args))]
            }
            Command::Type { text, .. } => {
                let mut args = json!({"text": text, "literal": true});
                if let Some(token) = token {
                    args["element_token"] = json!(token);
                }
                vec![("type_text", base(args))]
            }
            Command::Key { keys } => {
                let keys: Vec<&str> = keys.iter().map(|k| driver_key(k)).collect();
                let (tool, mut args) = match keys.as_slice() {
                    [key] => ("press_key", json!({"key": key})),
                    keys => ("hotkey", json!({"keys": keys})),
                };
                // In front, the key goes to what has the focus.
                if let Some(token) = token.filter(|_| !self.foreground) {
                    args["element_token"] = json!(token);
                }
                vec![(tool, base(args))]
            }
            Command::Scroll { at, dx, dy } => {
                let (w, h) = look.size();
                let (x, y) = at.unwrap_or((w as i32 / 2, h as i32 / 2));
                let one = |d: i32, less: &str, more: &str| {
                    let steps = (d.abs() + NOTCH / 2) / NOTCH;
                    let args = json!({"direction": if d < 0 { less } else { more }, "by": "line",
                                      "amount": steps.clamp(1, 50), "x": x, "y": y});
                    (d != 0).then(|| ("scroll", base(args)))
                };
                let calls = [one(*dy, "up", "down"), one(*dx, "left", "right")];
                calls.into_iter().flatten().collect()
            }
            Command::Drag { x1, y1, x2, y2 } => {
                let args = json!({"from_x": x1, "from_y": y1, "to_x": x2, "to_y": y2});
                vec![("drag", base(args))]
            }
            _ => Vec::new(),
        }
    }
}

/// Shortcuts that macOS itself answers, whichever app is in front. Sent to
/// one app in the background they do nothing.
pub(crate) fn belongs_to_the_system(keys: &[String]) -> bool {
    let mut keys: Vec<&str> = keys.iter().map(|k| driver_key(k)).collect();
    keys.sort_unstable();
    cfg!(target_os = "macos")
        && matches!(
            keys.as_slice(),
            ["cmd", "space"]
                | ["alt", "cmd", "space"]
                | ["cmd", "tab"]
                | ["cmd", "shift", "tab"]
                | ["3" | "4" | "5", "cmd", "shift"]
        )
}

/// Does pressing the control do what a click at this point would?
pub(crate) fn whole_control(command: &Command, role: &str) -> bool {
    let plain = matches!(
        command,
        Command::Click {
            button: Button::Left,
            count: 1,
            ..
        }
    );
    let role = role.to_lowercase();
    let inside = [
        "text", "entry", "edit", "document", "canvas", "drawing", "image", "group", "pane",
        "panel", "generic", "slider", "scroll", "table", "list", "tree", "web",
    ];
    plain && !inside.iter().any(|r| role.contains(r))
}

/// `cmd` is what the grammar's `super` is on a Mac, and the other way round.
fn driver_key(key: &str) -> &str {
    match key {
        "super" if cfg!(target_os = "macos") => "cmd",
        "cmd" if !cfg!(target_os = "macos") => "super",
        "enter" => "return",
        key => key,
    }
}

impl App {
    fn owns(&self, w: &Window) -> bool {
        let app = w.app.to_lowercase();
        let program = self.launch_path.as_deref().and_then(|p| {
            let first = p.split_whitespace().next()?;
            first.rsplit(['/', '\\']).next()
        });
        app == self.name.to_lowercase() || program.is_some_and(|p| p.to_lowercase() == app)
    }
}

/// How many letters differ between two names (Levenshtein).
fn letters_apart(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let swap = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = swap.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// "editor" is in "Text Editor". Part of a word only counts at its start and
/// when it is long enough: "open one" is not OneDrive.
fn has_words(name: &str, want: &str) -> bool {
    let words = |s: &str| {
        let lower = s.to_lowercase();
        let words = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty());
        format!(" {} ", words.collect::<Vec<_>>().join(" "))
    };
    let (name, want) = (words(name), words(want));
    let long = want.trim().chars().count() >= 4;
    want.trim() != "" && name.contains(if long { want.trim_end() } else { &want })
}

/// The app that is meant, with its other copies. A name can be misheard by a
/// letter or two, but only when just one app comes that close.
pub(crate) fn pick_app(apps: &[App], name: &str) -> Result<Vec<App>, String> {
    let want = name.trim().to_lowercase();
    let letters = plain(&want);
    if want.is_empty() {
        return Err("No app was named.".into());
    }
    let exact = |a: &App| {
        let id = a.bundle_id.as_deref().unwrap_or("").to_lowercase();
        a.name.to_lowercase() == want || id == want
    };
    let slack = match letters.chars().count() {
        0..=4 => 0,
        5..=8 => 1,
        _ => 2,
    };
    let close = |a: &App| slack > 0 && letters_apart(&plain(&a.name), &letters) <= slack;
    let spelled = |a: &App| !letters.is_empty() && plain(&a.name) == letters;
    let long = SHORT_NAMES.iter().find(|(short, _)| *short == letters);
    let short = |a: &App| long.is_some_and(|(_, long)| a.name.to_lowercase() == *long);
    let inside = |a: &App| has_words(&a.name, &want);
    let ways: [&dyn Fn(&App) -> bool; 5] = [&exact, &spelled, &short, &inside, &close];
    // "X" is the site, not the one app with an x in its name.
    let sure = if site(name).is_some() { 3 } else { 5 };
    for fits in &ways[..sure] {
        let found: Vec<App> = apps.iter().filter(|a| fits(a)).cloned().collect();
        let Some(first) = found.first() else {
            continue;
        };
        if found.iter().all(|a| a.name == first.name) {
            return Ok(found);
        }
        let names: Vec<&str> = found.iter().take(6).map(|a| a.name.as_str()).collect();
        return Err(format!("Several apps match: {}.", names.join(", ")));
    }
    Err(format!(
        "No installed app is called {}.",
        crate::command::quote(&one_line(name, 60))
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, path: &str) -> App {
        App {
            name: name.into(),
            launch_path: Some(path.into()),
            bundle_id: None,
        }
    }

    #[test]
    fn an_app_is_known_by_its_file_name_too() {
        for (path, name) in [
            (
                "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal",
                Some("Terminal"),
            ),
            (
                "/Applications/Xcode.app/Contents/Developer/Applications/Simulator.app/Contents/MacOS/Simulator",
                Some("Simulator"),
            ),
            (
                "/System/Library/Frameworks/Security.framework/Versions/A/MachServices/SecurityAgent.bundle/Contents/MacOS/SecurityAgent",
                Some("SecurityAgent"),
            ),
            ("/usr/libexec/logd", None),
            ("", None),
        ] {
            assert_eq!(program_name(path).as_deref(), name, "{path}");
        }
    }

    /// On a Mac this asks the system; elsewhere there is nothing to ask.
    #[test]
    fn a_program_that_is_gone_has_no_name() {
        for pid in [-1, 0, i64::MAX] {
            assert_eq!(program(pid), None);
        }
    }

    #[test]
    fn only_an_installed_app_can_be_opened() {
        let apps = [
            app("Text Editor", "/usr/bin/gnome-text-editor"),
            app("Files", "nautilus --new-window"),
            app("Text Compare", "meld"),
        ];
        assert_eq!(pick_app(&apps, "files").unwrap()[0].name, "Files");
        assert_eq!(pick_app(&apps, "editor").unwrap()[0].name, "Text Editor");
        assert!(pick_app(&apps, "text").unwrap_err().contains("Several"));
        assert!(pick_app(&[app("OneDrive", "/a")], "one").is_err());
        assert!(pick_app(&[app("WhatsApp", "/a")], "sapp").is_err());
        let outlook = [app("Microsoft Outlook", "/a")];
        assert_eq!(pick_app(&outlook, "outlook").unwrap(), outlook);
        for command in ["rm -rf ~", "nautilus", "sh", " "] {
            assert!(pick_app(&apps, command).is_err(), "{command}");
        }
        let w = Window {
            app: "nautilus".into(),
            ..Window::default()
        };
        assert!(apps[1].owns(&w) && !apps[0].owns(&w));
    }

    #[test]
    fn a_name_that_was_misheard_a_little_still_finds_its_app() {
        let apps = [
            app("ChatGPT", "/Applications/ChatGPT.app"),
            app("ChatGPT", "/Applications/ChatGPT Classic.app"),
            app("ChatGPT Atlas", "/Applications/ChatGPT Atlas.app"),
            app("Calculator", "/System/Applications/Calculator.app"),
            app("Mail", "/System/Applications/Mail.app"),
            app("Notes", "x"),
            app("Votes", "x"),
        ];
        let names = |name: &str| pick_app(&apps, name).map(|a| (a[0].name.clone(), a.len()));
        for said in ["chat GPT", "chat GBT", "Chat-GPT", "ChatGPT"] {
            assert_eq!(names(said), Ok(("ChatGPT".into(), 2)), "{said}");
        }
        assert_eq!(names("calculater"), Ok(("Calculator".into(), 1)));
        // Short names, two that are as close, and other words are not guessed.
        for said in ["nail", "rotes", "gallery del", "!!"] {
            assert!(names(said).is_err(), "{said}");
        }
    }

    #[test]
    fn a_shortcut_of_the_system_is_told_from_one_of_an_app() {
        let keys = |s: &str| s.split('+').map(str::to_string).collect::<Vec<_>>();
        let mac = cfg!(target_os = "macos");
        assert_eq!(belongs_to_the_system(&keys("cmd+space")), mac);
        assert_eq!(belongs_to_the_system(&keys("super+tab")), mac);
        assert_eq!(belongs_to_the_system(&keys("shift+cmd+4")), mac);
        for app in ["cmd+k", "cmd+shift+t", "space", "tab", "ctrl+tab"] {
            assert!(!belongs_to_the_system(&keys(app)), "{app}");
        }
    }

    #[test]
    fn a_click_on_a_button_presses_it_and_one_in_a_text_does_not() {
        let click = |count| Command::Click {
            x: 1,
            y: 1,
            button: Button::Left,
            count,
        };
        assert!(whole_control(&click(1), "push button"));
        assert!(!whole_control(&click(2), "push button"));
        assert!(!whole_control(&click(1), "AXTextArea"));
    }
}
