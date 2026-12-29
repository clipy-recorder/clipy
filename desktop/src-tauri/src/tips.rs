//! In-app tips: small cards in the bottom-right corner that teach a feature
//! the moment it is in use ("hold Option to talk", "double-tap for
//! hands-free", "hold Control to point"), separate from first-run setup
//! (`onboarding.rs`). Each tip shows once; Settings → Advanced turns tips
//! off, shows them all again, or previews any one of them.
//!
//! Triggers (talk.rs, the recording code) call `offer`, `offer_after`,
//! `mark_seen` and `wanted`. None of them blocks or fails the caller: the
//! window work runs on the async runtime.
//!
//! Settings live in the settings store: `tips_enabled` (unset reads as on)
//! and `tips_seen` (a JSON array of ids). A tip counts as seen once it is
//! actually on screen; a preview never marks it, and `mark_seen` records a
//! lesson learned some other way. Every change sends
//! `tips-settings-changed` with the new `TipsSettingsDto`.
//!
//! When a card may show (cards used to chain one after another,
//! so "Got it" only brought up the next one):
//! - One card at a time, and nothing waits. An offer that cannot show now
//!   (a card is up, setup is open, too soon after the last card) is
//!   dropped. The tip stays unseen, so the same moment offers it again.
//! - At least `SPACING_SECS` between two cards, across launches
//!   (`tips_last_shown`). Only an urgent tip (`TipId::urgent`: how to stop
//!   a hands-free take, and that an update changed the Do key) skips the
//!   spacing.
//! - The triggers (`talk::tip_triggers`) offer at most one tip per moment,
//!   and none in the middle of a take except how to stop it.
//! - On Linux nothing keeps a window out of a screen capture, so no card
//!   shows while a recording or a Talk Show take is under way, and a card
//!   up when a take starts hides and goes back to unseen.
//!
//! The window ("tip", `src/routes/TipCard.tsx`) works like the paste pop-up
//! (`paste_fallback.rs`): bottom-right of the work area of the display under
//! the pointer, never takes focus, excluded from screen capture on macOS and
//! Windows, and hides by itself about 14 s after it appears unless the
//! pointer is over it. Its height comes from the page (`set_tip_height`).
//! When the paste pop-up or the dictionary pop-up is in that corner, the
//! card sits just above it instead of covering it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_store::StoreExt;

use crate::paste_fallback::{corner_position, hide_due, HoverWatch, MARGIN};
use crate::talk::TalkKey;
use crate::transcription_models::MoreLanguages;

/// Store key: when the last card went on screen, in Unix seconds.
pub(crate) const LAST_SHOWN_STORE: &str = "tips_last_shown";
/// Store key: whether tips are shown at all (unset reads as on).
pub(crate) const ENABLED_STORE: &str = "tips_enabled";
/// Store key: ids of tips already shown, as a JSON array of strings.
pub(crate) const SEEN_STORE: &str = "tips_seen";

/// Every tip, in the order a new user meets them. The id string is what the
/// card page keys its copy and illustration on (`desktop.tips.<id>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TipId {
    /// After setup, or on the first launch with a talk key: hold the Show
    /// key, talk, let go to paste. On Linux (talk is opt in) it points to
    /// Settings → Shortcuts to pick a key.
    TalkIntro,
    /// The first Show or Dictate take started by holding the key: double-tap
    /// it (or key + Space) to talk hands-free.
    TalkHandsFree,
    /// The first hands-free take: press the key again to paste, Esc to throw
    /// it away.
    TalkHandsFreeStop,
    /// A Show take running for a few seconds: hold Control to point (Flare).
    TalkPoint,
    /// The first Show take that pasted: the words plus the recording's path
    /// went in; an agent can open it.
    TalkPasted,
    /// After the first Show paste, when a Dictate key is set: hold it to
    /// dictate words only.
    DictateIntro,
    /// The first Dictate take that pasted: fix a word once and Clipy learns
    /// it; the dictionary is in Settings.
    DictateLearns,
    /// After a few takes: every take is in clipboard history and Transcribe.
    ClipboardHistory,
    /// Do was used on a Mac where a language is probably spoken that the
    /// speech model in use does not know: get the one that does
    /// (`transcription_models::more_languages`).
    DoLanguages,
    /// An update changed the Do key of somebody who never picked one
    /// (`talk::do_key_moved`): the new one.
    DoKey,
    /// The first screen recording started: how to stop, pause and point.
    RecordStart,
    /// The first recording finished: where it is and how to hand it to an
    /// agent.
    RecordDone,
}

impl TipId {
    pub(crate) const ALL: [TipId; 12] = [
        TipId::TalkIntro,
        TipId::TalkHandsFree,
        TipId::TalkHandsFreeStop,
        TipId::TalkPoint,
        TipId::TalkPasted,
        TipId::DictateIntro,
        TipId::DictateLearns,
        TipId::ClipboardHistory,
        TipId::DoLanguages,
        TipId::DoKey,
        TipId::RecordStart,
        TipId::RecordDone,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            TipId::TalkIntro => "talkIntro",
            TipId::TalkHandsFree => "talkHandsFree",
            TipId::TalkHandsFreeStop => "talkHandsFreeStop",
            TipId::TalkPoint => "talkPoint",
            TipId::TalkPasted => "talkPasted",
            TipId::DictateIntro => "dictateIntro",
            TipId::DictateLearns => "dictateLearns",
            TipId::ClipboardHistory => "clipboardHistory",
            TipId::DoLanguages => "doLanguages",
            TipId::DoKey => "doKey",
            TipId::RecordStart => "recordStart",
            TipId::RecordDone => "recordDone",
        }
    }

    /// Skips the spacing between cards: how to stop a hands-free take, and
    /// that the Do key changed, which someone may need to know right now.
    pub(crate) fn urgent(self) -> bool {
        matches!(self, TipId::TalkHandsFreeStop | TipId::DoKey)
    }

    pub(crate) fn parse(id: &str) -> Option<TipId> {
        TipId::ALL.into_iter().find(|tip| tip.as_str() == id)
    }
}

/// What the card shows. Keys are `TalkKey::as_str` values ("option",
/// "right_shift", "off", ...), so the card names the user's real keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TipDto {
    /// Each showing gets a new number, so a click on a replaced card does
    /// nothing.
    pub seq: u64,
    /// `TipId::as_str`.
    pub id: &'static str,
    /// "mac", "windows" or "linux".
    pub platform: &'static str,
    pub show_key: String,
    pub dictate_key: String,
    pub do_key: String,
    /// The key the card should name for a talk tip: for the hands-free tips
    /// the key of the take that brought the tip up (Show or Dictate),
    /// otherwise the show key.
    pub talk_key: String,
    /// Whether key + Space starts hands-free for `talk_key`
    /// (`talk::space_hands_free`).
    pub space_hands_free: bool,
    /// 1-based position among `TipId::ALL`, and its length, for "Tip 3 of 10".
    pub index: usize,
    pub total: usize,
    /// Shown from Settings → Advanced → Preview, not by a trigger.
    pub preview: bool,
    /// The card's extra button, if it has one: "openShortcuts",
    /// "openDictionary", "openClipboard", "getLanguages" or "openLibrary"
    /// (`tip_action`).
    pub action: Option<&'static str>,
    /// DoLanguages: the language, as a primary subtag, and the size of its
    /// model.
    pub language: Option<String>,
    pub size_mb: Option<u64>,
}

/// What Settings → Advanced reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TipsSettingsDto {
    pub enabled: bool,
    /// Ids already shown.
    pub seen: Vec<String>,
    /// Every id, in order.
    pub all: Vec<&'static str>,
}

// ---------- Constants ----------

const LABEL: &str = "tip";
const EVENT_SHOW: &str = "tip-show";
const EVENT_SETTINGS: &str = "tips-settings-changed";
/// Logical width of the card window.
const WIDTH: f64 = 360.0;
/// The page's measured height is kept inside these bounds.
const MIN_HEIGHT: f64 = 120.0;
const MAX_HEIGHT: f64 = 520.0;
/// Height used until the page reports its own.
const DEFAULT_HEIGHT: f64 = 180.0;
/// Space between the card and a pop-up it sits above.
const STACK_GAP: f64 = 10.0;
/// Least time between two cards, in seconds (urgent tips excepted).
const SPACING_SECS: u64 = 10 * 60;
/// How long a card stays up (unless the pointer is over it).
const AUTO_HIDE_MS: u64 = 14_000;
/// Clipy's small floating windows the card must not cover: the popover,
/// the paste and dictionary pop-ups, the dictation pill, the clipboard
/// picker, the recording controls and hint, the camera bubble and its
/// controls, speaker notes and the share window.
const FLOATING_WINDOWS: [&str; 15] = [
    "main",
    "paste-fallback",
    "dictionary-toast",
    "dictation-pill",
    "clipboard",
    "stop-controls",
    "recording-hint",
    "webcam",
    "webcam-controls",
    "notes",
    "share",
    "act-companion",
    "act-card",
    "act-box",
    "act-task",
];
/// The setup window. While it exists, setup is on screen.
const ONBOARDING_LABEL: &str = "onboarding";
/// The clipboard history picker.
const CLIPBOARD_LABEL: &str = "clipboard";

// ---------- Pure parts ----------

/// Whether a tip goes on screen: a preview always does, anything else only
/// with tips on and the tip not seen yet.
fn should_show(enabled: bool, seen: bool, preview: bool) -> bool {
    preview || (enabled && !seen)
}

/// The page's measured height, kept in bounds. `None` for a value that is
/// not a number.
fn clamp_height(height: f64) -> Option<f64> {
    height
        .is_finite()
        .then(|| height.clamp(MIN_HEIGHT, MAX_HEIGHT))
}

/// Whether the latest recording that finished was a Local take (in the Local
/// library) rather than an Instant take uploaded to Clipy. Before any take
/// finishes (a preview), it reads as Local only in Clipy Local.
static LAST_RECORDING_LOCAL: AtomicBool = AtomicBool::new(!crate::edition::CLOUD);

/// Called as a recording finishes, before RecordDone is offered.
pub(crate) fn note_recording_local(local: bool) {
    LAST_RECORDING_LOCAL.store(local, Ordering::SeqCst);
}

/// The card's extra button for `tip`. The talk intro sends people to pick a
/// key when the show key is off (Linux by default: talk is opt in there).
/// RecordDone opens the Local library only for a Local take: an Instant
/// take is not in it.
fn action_for(tip: TipId, show_key: TalkKey, recording_local: bool) -> Option<&'static str> {
    match tip {
        TipId::TalkIntro if show_key == TalkKey::Off => Some("openShortcuts"),
        TipId::DictateLearns => Some("openDictionary"),
        TipId::ClipboardHistory => Some("openClipboard"),
        TipId::DoLanguages => Some("getLanguages"),
        TipId::DoKey => Some("openShortcuts"),
        TipId::RecordDone if recording_local => Some("openLibrary"),
        _ => None,
    }
}

/// Whether an offered tip goes on screen now. `since_last_secs`: time since
/// the last card went up (None: never, or the clock went back). Nothing
/// waits: an offer this refuses is dropped and comes again at its next
/// moment.
fn may_show(card_up: bool, blocked: bool, urgent: bool, since_last_secs: Option<u64>) -> bool {
    if card_up || blocked {
        return false;
    }
    urgent || since_last_secs.is_none_or(|since| since >= SPACING_SECS)
}

fn since(last: Option<u64>, now: u64) -> Option<u64> {
    last.and_then(|last| now.checked_sub(last))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A rectangle as (left, top, width, height).
type Rect = (f64, f64, f64, f64);

fn overlaps(a: Rect, b: Rect) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Which bottom corner of the work area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Right,
    Left,
}

impl Side {
    fn other(self) -> Side {
        match self {
            Side::Right => Side::Left,
            Side::Left => Side::Right,
        }
    }
}

/// The bottom corner a card goes to first: the one away from the system
/// tray, where the popover opens and the system's notifications appear.
/// - macOS: bottom-right. The menu bar, Clipy's popover and notifications
///   are at the top right.
/// - Windows: bottom-left. The tray, Clipy's popover above it and Windows'
///   notifications (the "link copied" one comes as a recording finishes,
///   with the recordDone tip) are bottom-right.
/// - Linux: bottom-left when a panel runs along the bottom of the display
///   (KDE, Cinnamon, XFCE: tray and notifications bottom-right), else
///   bottom-right (GNOME: top bar, notifications at the top).
fn home_side(platform: &str, panel_at_bottom: bool) -> Side {
    match platform {
        "windows" => Side::Left,
        "linux" if panel_at_bottom => Side::Left,
        _ => Side::Right,
    }
}

/// Where the card goes in the `side` corner of `work`: in the corner, moved
/// up above every window in `others` it would cover.
fn stacked_position(
    work: Rect,
    size: (f64, f64),
    margin: f64,
    gap: f64,
    others: &[Rect],
    side: Side,
) -> (f64, f64) {
    let (right_left, mut top) = corner_position(work, size, margin);
    let left = match side {
        Side::Right => right_left,
        Side::Left => (work.0 + margin).min(right_left),
    };
    // Each pass moves the card above one window it covers; stacked windows
    // take one pass each.
    for _ in 0..=others.len() {
        let covered = others
            .iter()
            .filter(|other| overlaps((left, top, size.0, size.1), **other))
            .map(|other| other.1)
            .reduce(f64::min);
        match covered {
            Some(other_top) => top = other_top - gap - size.1,
            None => break,
        }
    }
    (left, top.max(work.1))
}

/// Where the card goes: its home corner, unless Clipy's own windows there
/// push it wholly into the top half of the display (the popover does; a
/// pop-up or two only lift it) and the other bottom corner keeps it lower. Covering a Clipy window is never the answer; failing
/// both, it sits as low as it can.
fn tip_position(
    work: Rect,
    size: (f64, f64),
    margin: f64,
    gap: f64,
    others: &[Rect],
    home: Side,
) -> (f64, f64) {
    let first = stacked_position(work, size, margin, gap, others, home);
    let middle = work.1 + work.3 / 2.0;
    if first.1 + size.1 >= middle {
        return first;
    }
    let second = stacked_position(work, size, margin, gap, others, home.other());
    if second.1 > first.1 {
        second
    } else {
        first
    }
}

// ---------- State ----------

#[derive(Clone, Copy, Debug)]
struct WorkArea {
    /// Physical pixels.
    rect: Rect,
    scale: f64,
    /// A panel (taskbar, dock) runs along the bottom of this display.
    panel_at_bottom: bool,
}

struct Card {
    dto: TipDto,
    /// Logical pixels.
    height: f64,
    /// The display it was placed on, kept so a new height or a pop-up
    /// appearing does not move it to another display.
    work: Option<WorkArea>,
}

struct State {
    current: Option<Card>,
    /// An offer passed `may_show` and its card is being built: a second
    /// offer must not pass too.
    reserved: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    current: None,
    reserved: false,
});
static SEQ: AtomicU64 = AtomicU64::new(0);
/// Serialises read-modify-write of the seen list.
static STORE_LOCK: Mutex<()> = Mutex::new(());

// ---------- Settings store ----------

fn read_enabled(app: &AppHandle) -> bool {
    app.store(crate::commands::SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(ENABLED_STORE))
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
}

fn read_seen(app: &AppHandle) -> Vec<String> {
    app.store(crate::commands::SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(SEEN_STORE))
        .and_then(|value| serde_json::from_value::<Vec<String>>(value).ok())
        .unwrap_or_default()
}

fn read_last_shown(app: &AppHandle) -> Option<u64> {
    app.store(crate::commands::SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(LAST_SHOWN_STORE))
        .and_then(|value| value.as_u64())
}

fn is_seen(app: &AppHandle, tip: TipId) -> bool {
    read_seen(app).iter().any(|id| id == tip.as_str())
}

fn settings(app: &AppHandle) -> TipsSettingsDto {
    TipsSettingsDto {
        enabled: read_enabled(app),
        seen: read_seen(app),
        all: TipId::ALL.iter().map(|t| t.as_str()).collect(),
    }
}

fn emit_settings(app: &AppHandle) {
    let _ = app.emit(EVENT_SETTINGS, settings(app));
}

/// Applies `change` to the settings store and saves it.
fn write_store(
    app: &AppHandle,
    change: impl FnOnce(&tauri_plugin_store::Store<tauri::Wry>),
) -> Result<(), String> {
    let store = app
        .store(crate::commands::SETTINGS_STORE)
        .map_err(|e| e.to_string())?;
    change(&store);
    store.save().map_err(|e| e.to_string())
}

/// Adds or removes `tip` from the seen list.
fn set_seen(app: &AppHandle, tip: TipId, seen: bool) -> Result<(), String> {
    let _guard = STORE_LOCK.lock();
    let mut ids = read_seen(app);
    let present = ids.iter().any(|id| id == tip.as_str());
    if present == seen {
        return Ok(());
    }
    if seen {
        ids.push(tip.as_str().to_string());
    } else {
        ids.retain(|id| id != tip.as_str());
    }
    write_store(app, |store| store.set(SEEN_STORE, serde_json::json!(ids)))?;
    drop(_guard);
    emit_settings(app);
    Ok(())
}

// ---------- Public entry points for triggers ----------

/// Offers `tip`: shows it if tips are on, it was not shown before and
/// `may_show` allows it now; otherwise nothing happens. Never blocks the
/// caller and never fails it.
pub(crate) fn offer(app: &AppHandle, tip: TipId) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { try_show(&app, tip).await });
}

/// Offers the first of `tips` that is still wanted, and none of the
/// others: one tip per moment. When that one cannot show now, nothing
/// shows (a later tip never jumps ahead of an earlier lesson).
pub(crate) fn offer_first(app: &AppHandle, tips: &[TipId]) {
    if let Some(tip) = tips.iter().copied().find(|tip| wanted(app, *tip)) {
        offer(app, tip);
    }
}

/// Like `offer`, after `delay_ms`, and only if `still_wanted` holds then
/// (for "a Show take still running after 3 s").
pub(crate) fn offer_after(
    app: &AppHandle,
    tip: TipId,
    delay_ms: u64,
    still_wanted: impl Fn() -> bool + Send + 'static,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        if still_wanted() {
            try_show(&app, tip).await;
        }
    });
}

/// Records `tip` as shown without showing it (its lesson was learned some
/// other way, for example a Dictate take before the Dictate intro).
pub(crate) fn mark_seen(app: &AppHandle, tip: TipId) {
    if let Err(err) = set_seen(app, tip, true) {
        tracing::warn!(tip = tip.as_str(), "tip could not be marked seen: {err}");
    }
}

/// Whether `tip` would show if offered now (on, not seen yet).
pub(crate) fn wanted(app: &AppHandle, tip: TipId) -> bool {
    should_show(read_enabled(app), is_seen(app, tip), false)
}

async fn try_show(app: &AppHandle, tip: TipId) {
    if !wanted(app, tip) {
        return;
    }
    let is_blocked = blocked(app);
    let since_last = since(read_last_shown(app), unix_now());
    {
        let mut state = STATE.lock();
        let card_up = state.current.is_some() || state.reserved;
        if !may_show(card_up, is_blocked, tip.urgent(), since_last) {
            tracing::debug!(tip = tip.as_str(), card_up, blocked = is_blocked, "tip offer dropped");
            return;
        }
        state.reserved = true;
    }
    if let Err(err) = show_card(app, tip, false).await {
        tracing::warn!(tip = tip.as_str(), "tip could not be shown: {err}");
    }
    STATE.lock().reserved = false;
}

/// Whether no card may go on screen now (setup is open, or a capture).
fn blocked(app: &AppHandle) -> bool {
    if app.get_webview_window(ONBOARDING_LABEL).is_some() {
        return true;
    }
    capture_blocks(app)
}

/// Linux cannot keep a window out of a capture: no card during a recording
/// or a Talk Show take (which records the screen).
#[cfg(target_os = "linux")]
fn capture_blocks(app: &AppHandle) -> bool {
    crate::tray::capture_in_progress(app) || crate::talk::show_take_in_progress()
}

/// macOS and Windows keep the card out of captures, so a take never blocks
/// it.
#[cfg(not(target_os = "linux"))]
fn capture_blocks(_app: &AppHandle) -> bool {
    false
}

// ---------- The card ----------

fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// Whether the latest talk take was a Dictate take, so the hands-free tips
/// name the key that take was started with.
static LAST_TAKE_DICTATE: AtomicBool = AtomicBool::new(false);

/// Called as a talk take starts (`talk::tip_triggers::take_started`).
pub(crate) fn note_take_kind(dictate: bool) {
    LAST_TAKE_DICTATE.store(dictate, Ordering::SeqCst);
}

/// The key a talk tip names: the dictate key for the hands-free tips when a
/// Dictate take brought them up (never for a preview), else the show key.
fn talk_key_for(tip: TipId, preview: bool, dictate_take: bool, show: TalkKey, dictate: TalkKey) -> TalkKey {
    let hands_free_tip = matches!(tip, TipId::TalkHandsFree | TipId::TalkHandsFreeStop);
    if hands_free_tip && !preview && dictate_take && dictate != TalkKey::Off {
        dictate
    } else {
        show
    }
}

fn build_dto(app: &AppHandle, tip: TipId, seq: u64, preview: bool) -> TipDto {
    let (show_key, dictate_key) = crate::talk::talk_keys(app);
    let talk_key = talk_key_for(
        tip,
        preview,
        LAST_TAKE_DICTATE.load(Ordering::SeqCst),
        show_key,
        dictate_key,
    );
    let more = (tip == TipId::DoLanguages).then(|| {
        // A preview shows it to anybody.
        crate::transcription_models::more_languages(app).unwrap_or(MoreLanguages {
            language: "hi".into(),
            size_mb: 664,
        })
    });
    TipDto {
        seq,
        id: tip.as_str(),
        platform: platform(),
        show_key: show_key.as_str().to_string(),
        dictate_key: dictate_key.as_str().to_string(),
        do_key: crate::talk::listening_keys(app)[2].as_str().to_string(),
        talk_key: talk_key.as_str().to_string(),
        space_hands_free: crate::talk::space_hands_free(talk_key),
        index: TipId::ALL.iter().position(|t| *t == tip).unwrap_or(0) + 1,
        total: TipId::ALL.len(),
        preview,
        action: action_for(tip, show_key, LAST_RECORDING_LOCAL.load(Ordering::SeqCst)),
        size_mb: more.as_ref().map(|more| more.size_mb),
        language: more.map(|more| more.language),
    }
}

fn window(app: &AppHandle) -> Result<tauri::WebviewWindow, String> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html#tip".into()))
        .title("Clipy")
        .inner_size(WIDTH, DEFAULT_HEIGHT)
        .decorations(false)
        .transparent(true)
        // Windows draws an undecorated window's shadow as a square 1px
        // frame around the rounded card.
        .shadow(!cfg!(target_os = "windows"))
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false);
    #[cfg(target_os = "macos")]
    let builder = builder.accept_first_mouse(true);
    let window = builder
        // Never takes focus from the app the user is working in.
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()
        .map_err(|e| format!("open tip window: {e}"))?;
    let _ = window.set_visible_on_all_workspaces(true);
    let sharing_window = window.clone();
    crate::commands::run_on_main_thread_result(app, "tip window sharing", move |_| {
        // Tips are for the user, not for the people watching a recording.
        #[cfg(target_os = "macos")]
        if let Ok(ns_window) = sharing_window.ns_window() {
            // SAFETY: the live Tauri window owns this NSWindow, and AppKit is
            // called on the main thread.
            unsafe { crate::commands::set_window_sharing_none(ns_window) };
        }
        #[cfg(target_os = "windows")]
        crate::commands::exclude_window_from_capture(&sharing_window);
        // Linux has no per-window capture exclusion: no card shows during a
        // take instead (`capture_blocks`).
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = &sharing_window;
        Ok(())
    })?;
    Ok(window)
}

/// The work area of the display under the pointer, in physical pixels.
fn work_area_under_pointer(app: &AppHandle) -> Option<WorkArea> {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let work = monitor.work_area();
    let work_bottom = i64::from(work.position.y) + i64::from(work.size.height);
    let screen_bottom = i64::from(monitor.position().y) + i64::from(monitor.size().height);
    Some(WorkArea {
        rect: (
            f64::from(work.position.x),
            f64::from(work.position.y),
            f64::from(work.size.width),
            f64::from(work.size.height),
        ),
        scale: monitor.scale_factor(),
        panel_at_bottom: screen_bottom - work_bottom > 1,
    })
}

/// Clipy's floating windows on screen, in physical pixels.
fn floating_windows(app: &AppHandle) -> Vec<Rect> {
    FLOATING_WINDOWS
        .iter()
        .filter_map(|label| app.get_webview_window(label))
        .filter(|window| window.is_visible().unwrap_or(false))
        .filter_map(|window| {
            let (Ok(origin), Ok(size)) = (window.outer_position(), window.outer_size()) else {
                return None;
            };
            Some((
                f64::from(origin.x),
                f64::from(origin.y),
                f64::from(size.width),
                f64::from(size.height),
            ))
        })
        .collect()
}

/// Moves and sizes the card on screen to where it belongs now. `force`
/// sets it even when it already looks right (the first placement).
fn place_current(app: &AppHandle, force: bool) {
    let (height, work) = {
        let state = STATE.lock();
        match state.current.as_ref() {
            Some(card) => (card.height, card.work),
            None => return,
        }
    };
    let Some(work) = work else { return };
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    let scale = work.scale;
    let size = (WIDTH * scale, height * scale);
    let (x, y) = tip_position(
        work.rect,
        size,
        MARGIN * scale,
        STACK_GAP * scale,
        &floating_windows(app),
        home_side(platform(), work.panel_at_bottom),
    );
    let position = tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32);
    let physical = tauri::PhysicalSize::new(size.0.round() as u32, size.1.round() as u32);
    if !force {
        let same_place = window.outer_position().is_ok_and(|p| p == position);
        let same_size = window.outer_size().is_ok_and(|s| s == physical);
        if same_place && same_size {
            return;
        }
    }
    // Move, size, move: see `clipboard_history::place` for why.
    let _ = window.set_position(position);
    let _ = window.set_size(physical);
    let _ = window.set_position(position);
}

/// Puts `tip` on screen now, replacing any card that is up.
async fn show_card(app: &AppHandle, tip: TipId, preview: bool) -> Result<(), String> {
    let seq = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let dto = build_dto(app, tip, seq, preview);
    let work = work_area_under_pointer(app);
    STATE.lock().current = Some(Card {
        dto: dto.clone(),
        height: DEFAULT_HEIGHT,
        work,
    });
    let shown = (|| {
        let window = window(app)?;
        place_current(app, true);
        let _ = window.emit_to(LABEL, EVENT_SHOW, &dto);
        window.show().map_err(|e| e.to_string())
    })();
    if let Err(err) = shown {
        let mut state = STATE.lock();
        if state.current.as_ref().is_some_and(|c| c.dto.seq == seq) {
            state.current = None;
        }
        return Err(err);
    }
    if !preview {
        if let Err(err) = set_seen(app, tip, true) {
            tracing::warn!(tip = tip.as_str(), "tip shown but not marked seen: {err}");
        }
        // A preview does not hold back the next real card.
        if let Err(err) = write_store(app, |store| {
            store.set(LAST_SHOWN_STORE, serde_json::json!(unix_now()))
        }) {
            tracing::warn!("tip shown time not saved: {err}");
        }
    }
    tracing::info!(tip = tip.as_str(), preview, "tip shown");
    let app = app.clone();
    tauri::async_runtime::spawn(async move { auto_hide(app, seq).await });
    Ok(())
}

fn current_seq() -> Option<u64> {
    STATE.lock().current.as_ref().map(|c| c.dto.seq)
}

async fn auto_hide(app: AppHandle, seq: u64) {
    let shown = Instant::now();
    let mut hover = HoverWatch::default();
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if current_seq() != Some(seq) {
            return;
        }
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        // A take starting while it is up (Linux): gone before capture
        // begins, and back once the take ends.
        if capture_blocks(&app) {
            interrupt(&app, seq);
            return;
        }
        // A pop-up may have come up in the corner since: stay above it.
        place_current(&app, false);
        let since_hover = hover.check(&app, &window);
        let since_shown = shown.elapsed().as_millis() as u64;
        if hide_due(AUTO_HIDE_MS, since_shown, since_hover) {
            hide_card(&app, Some(seq));
            return;
        }
    }
}

/// Hides any card now, for a Linux take about to read its first frame
/// (`recording::hide_private_windows_for_take`, on the main thread, before
/// it syncs the X connection). The 250 ms poll in `auto_hide` alone could
/// let a take with no countdown capture the card. A tip goes back to
/// unseen, so its moment offers it again. Returns whether a card was up.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn hide_for_take(app: &AppHandle) -> bool {
    match current_seq() {
        Some(seq) => {
            interrupt(app, seq);
            true
        }
        None => false,
    }
}

/// Hides the card for a take that started (Linux). A tip goes back to
/// unseen, so its moment offers it again; a preview just goes.
fn interrupt(app: &AppHandle, seq: u64) {
    let tip = {
        let state = STATE.lock();
        state
            .current
            .as_ref()
            .filter(|c| c.dto.seq == seq && !c.dto.preview)
            .and_then(|c| TipId::parse(c.dto.id))
    };
    if let Some(tip) = tip {
        if let Err(err) = set_seen(app, tip, false) {
            tracing::warn!(tip = tip.as_str(), "interrupted tip stays seen: {err}");
        }
    }
    hide_card(app, Some(seq));
}

/// Hides the card on screen (only if it is showing `seq`, when given).
/// Nothing comes up after it. Returns whether it hid one.
fn hide_card(app: &AppHandle, seq: Option<u64>) -> bool {
    {
        let mut state = STATE.lock();
        let matches = match (state.current.as_ref(), seq) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(card), Some(seq)) => card.dto.seq == seq,
        };
        if !matches {
            return false;
        }
        state.current = None;
    }
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.hide();
    }
    true
}

// ---------- Actions ----------

/// The Settings tab that holds the dictionary: Transcription in the official
/// app, Preferences in Clipy Local (which has no Transcription tab).
fn dictionary_tab() -> &'static str {
    if false {
        "transcription"
    } else {
        "preferences"
    }
}

async fn open_settings(app: &AppHandle, tab: &str) {
    if let Err(err) =
        crate::settings_window::show_settings_window(app.clone(), Some(tab.to_string())).await
    {
        tracing::warn!(tab, "tip could not open Settings: {err}");
    }
}

fn clipboard_open(app: &AppHandle) -> bool {
    app.get_webview_window(CLIPBOARD_LABEL)
        .is_some_and(|window| window.is_visible().unwrap_or(false))
}

async fn run_action(app: AppHandle, action: &'static str) {
    match action {
        "openShortcuts" => open_settings(&app, "shortcuts").await,
        "openDictionary" => open_settings(&app, dictionary_tab()).await,
        "getLanguages" => {
            // Settings shows how far the download is, and what is in use.
            open_settings(&app, "transcription").await;
            if let Err(err) = crate::transcription_models::use_more_languages(app.clone()).await {
                tracing::warn!("the model for more languages did not download: {err}");
            }
        }
        "openClipboard" => {
            // The picker toggles: leave it open if it already is.
            if clipboard_open(&app) {
                return;
            }
            if let Err(err) = crate::clipboard_history::toggle_picker(app.clone()).await {
                tracing::warn!("tip could not open clipboard history: {err}");
            }
            // Clipboard history is off (or it could not open): its switch
            // is in Settings → Clipboard.
            if !clipboard_open(&app) && !crate::tray::capture_in_progress(&app) {
                open_settings(&app, "clipboard").await;
            }
        }
        "openLibrary" => {
            if let Err(err) = crate::local::library::open_window(&app, None) {
                tracing::warn!("tip could not open the Local library: {err:#}");
            }
        }
        other => tracing::warn!(action = other, "unknown tip action"),
    }
}

// ---------- Commands ----------

/// The card on screen, read by its page when it loads.
#[tauri::command]
pub fn get_tip() -> Option<TipDto> {
    STATE.lock().current.as_ref().map(|c| c.dto.clone())
}

/// "Got it" or the close button: hides the card (`seq` guards a stale click).
#[tauri::command]
pub fn dismiss_tip(app: AppHandle, seq: u64) {
    hide_card(&app, Some(seq));
}

/// The card's action button (for example "Open Settings" on Linux's intro).
#[tauri::command]
pub fn tip_action(app: AppHandle, seq: u64) -> Result<(), String> {
    let action = {
        let state = STATE.lock();
        match state.current.as_ref() {
            Some(card) if card.dto.seq == seq => card.dto.action,
            // A card that has since been replaced or hidden.
            _ => return Ok(()),
        }
    };
    if let Some(action) = action {
        // Spawned: a sync command runs on the main thread, and building a
        // window there can deadlock on Windows.
        let handle = app.clone();
        tauri::async_runtime::spawn(async move { run_action(handle, action).await });
    }
    hide_card(&app, Some(seq));
    Ok(())
}

/// The card's measured height in logical pixels; the window keeps its
/// bottom-right anchor.
#[tauri::command]
pub fn set_tip_height(app: AppHandle, seq: u64, height: f64) {
    let Some(height) = clamp_height(height) else {
        return;
    };
    {
        let mut state = STATE.lock();
        match state.current.as_mut() {
            Some(card) if card.dto.seq == seq => card.height = height,
            _ => return,
        }
    }
    place_current(&app, false);
}

#[tauri::command]
pub fn get_tips_settings(app: AppHandle) -> TipsSettingsDto {
    settings(&app)
}

/// Settings → Advanced → Show tips.
#[tauri::command]
pub fn set_tips_enabled(app: AppHandle, enabled: bool) -> Result<TipsSettingsDto, String> {
    write_store(&app, |store| {
        store.set(ENABLED_STORE, serde_json::json!(enabled))
    })?;
    if !enabled {
        hide_card(&app, None);
    }
    emit_settings(&app);
    Ok(settings(&app))
}

/// Settings → Advanced → Show all tips again: forgets which were shown and
/// when the last one was, and turns tips on.
#[tauri::command]
pub fn reset_tips(app: AppHandle) -> Result<TipsSettingsDto, String> {
    {
        let _guard = STORE_LOCK.lock();
        write_store(&app, |store| {
            store.set(ENABLED_STORE, serde_json::json!(true));
            store.set(SEEN_STORE, serde_json::json!([]));
            store.delete(LAST_SHOWN_STORE);
        })?;
    }
    emit_settings(&app);
    Ok(settings(&app))
}

/// Settings → Advanced → Preview: shows `id` now, seen or not, tips on or
/// off.
#[tauri::command]
pub fn preview_tip(app: AppHandle, id: String) -> Result<(), String> {
    let tip = TipId::parse(&id).ok_or_else(|| format!("unknown tip {id}"))?;
    if capture_blocks(&app) {
        return Err(crate::i18n::t("tips.previewDuringRecording"));
    }
    // Spawned: building the window must not run on the main thread.
    tauri::async_runtime::spawn(async move {
        if let Err(err) = show_card(&app, tip, true).await {
            tracing::warn!(tip = tip.as_str(), "tip preview could not be shown: {err}");
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_id_round_trips() {
        for tip in TipId::ALL {
            assert_eq!(TipId::parse(tip.as_str()), Some(tip));
        }
        assert_eq!(TipId::parse("nope"), None);
    }

    #[test]
    fn shows_unseen_tips_when_on_and_previews_always() {
        assert!(should_show(true, false, false));
        assert!(!should_show(true, true, false));
        assert!(!should_show(false, false, false));
        assert!(!should_show(false, true, false));
        assert!(should_show(false, true, true));
        assert!(should_show(true, true, true));
    }

    #[test]
    fn height_is_clamped() {
        assert_eq!(clamp_height(50.0), Some(MIN_HEIGHT));
        assert_eq!(clamp_height(240.5), Some(240.5));
        assert_eq!(clamp_height(9_000.0), Some(MAX_HEIGHT));
        assert_eq!(clamp_height(f64::NAN), None);
        assert_eq!(clamp_height(f64::INFINITY), None);
    }

    #[test]
    fn actions_follow_the_tip_and_the_show_key() {
        assert_eq!(
            action_for(TipId::TalkIntro, TalkKey::Off, true),
            Some("openShortcuts")
        );
        assert_eq!(action_for(TipId::TalkIntro, TalkKey::Option, true), None);
        assert_eq!(
            action_for(TipId::DictateLearns, TalkKey::Option, true),
            Some("openDictionary")
        );
        assert_eq!(
            action_for(TipId::ClipboardHistory, TalkKey::Off, true),
            Some("openClipboard")
        );
        assert_eq!(
            action_for(TipId::DoLanguages, TalkKey::Off, true),
            Some("getLanguages")
        );
        assert_eq!(action_for(TipId::DoKey, TalkKey::Off, true), Some("openShortcuts"));
        assert_eq!(
            action_for(TipId::RecordDone, TalkKey::RightShift, true),
            Some("openLibrary")
        );
        // An Instant take is uploaded, not in the Local library.
        assert_eq!(action_for(TipId::RecordDone, TalkKey::RightShift, false), None);
        for tip in [
            TipId::TalkHandsFree,
            TipId::TalkHandsFreeStop,
            TipId::TalkPoint,
            TipId::TalkPasted,
            TipId::DictateIntro,
            TipId::RecordStart,
        ] {
            assert_eq!(action_for(tip, TalkKey::Off, true), None, "{tip:?}");
        }
    }

    #[test]
    fn one_card_at_a_time_and_ten_minutes_apart() {
        // Nothing shown before.
        assert!(may_show(false, false, false, None));
        // A card is up, or setup is open: dropped, whatever the timing.
        assert!(!may_show(true, false, false, None));
        assert!(!may_show(false, true, false, None));
        assert!(!may_show(true, false, true, Some(SPACING_SECS)));
        // Too soon after the last card.
        assert!(!may_show(false, false, false, Some(0)));
        assert!(!may_show(false, false, false, Some(SPACING_SECS - 1)));
        assert!(may_show(false, false, false, Some(SPACING_SECS)));
        // Only an urgent tip skips the spacing.
        assert!(may_show(false, false, true, Some(5)));
    }

    #[test]
    fn only_how_to_stop_hands_free_and_a_new_do_key_are_urgent() {
        for tip in TipId::ALL {
            let urgent = [TipId::TalkHandsFreeStop, TipId::DoKey].contains(&tip);
            assert_eq!(tip.urgent(), urgent, "{tip:?}");
        }
    }

    #[test]
    fn a_clock_gone_back_does_not_hold_tips_back() {
        assert_eq!(since(Some(100), 700), Some(600));
        assert_eq!(since(Some(700), 100), None);
        assert_eq!(since(None, 100), None);
    }

    const WORK: Rect = (0.0, 25.0, 1440.0, 875.0);

    #[test]
    fn sits_in_the_corner_with_nothing_there() {
        let (x, y) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[], Side::Right);
        assert_eq!((x, y), (1440.0 - 360.0 - 16.0, 900.0 - 200.0 - 16.0));
    }

    #[test]
    fn sits_above_a_pop_up_in_the_corner() {
        // The paste pop-up: 420 wide, 214 tall, in the same corner.
        let paste = (1440.0 - 420.0 - 16.0, 900.0 - 214.0 - 16.0, 420.0, 214.0);
        let (x, y) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[paste], Side::Right);
        assert_eq!(x, 1440.0 - 360.0 - 16.0);
        assert_eq!(y, paste.1 - 10.0 - 200.0);
        assert!(!overlaps((x, y, 360.0, 200.0), paste));
    }

    #[test]
    fn stacks_above_two_pop_ups() {
        let paste = (1004.0, 670.0, 420.0, 214.0);
        // The dictionary pop-up already sits above the paste pop-up.
        let dictionary = (1084.0, 510.0, 340.0, 150.0);
        let (_, y) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[paste, dictionary], Side::Right);
        assert_eq!(y, dictionary.1 - 10.0 - 200.0);
    }

    #[test]
    fn ignores_windows_elsewhere_and_stays_in_the_work_area() {
        let elsewhere = (10.0, 600.0, 300.0, 200.0);
        let (_, y) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[elsewhere], Side::Right);
        assert_eq!(y, 684.0);
        let tall = (1000.0, 60.0, 440.0, 840.0);
        let (_, y) = stacked_position(WORK, (360.0, 200.0), 16.0, 10.0, &[tall], Side::Right);
        assert_eq!(y, WORK.1, "never above the top of the work area");
    }

    #[test]
    fn starts_away_from_the_tray_on_each_platform() {
        assert_eq!(home_side("mac", false), Side::Right);
        assert_eq!(home_side("mac", true), Side::Right, "the Dock does not move it");
        assert_eq!(home_side("windows", true), Side::Left);
        assert_eq!(home_side("windows", false), Side::Left);
        // KDE, Cinnamon, XFCE: panel and tray at the bottom.
        assert_eq!(home_side("linux", true), Side::Left);
        // GNOME: top bar.
        assert_eq!(home_side("linux", false), Side::Right);
    }

    #[test]
    fn the_left_corner_sits_at_the_left_edge() {
        let (x, y) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[], Side::Left);
        assert_eq!((x, y), (16.0, 900.0 - 200.0 - 16.0));
    }

    #[test]
    fn crowded_by_clipy_it_moves_to_the_other_bottom_corner() {
        // The popover (340 x 560) above the Windows tray, bottom-right.
        let popover = (1440.0 - 340.0 - 8.0, 900.0 - 560.0 - 8.0, 340.0, 560.0);
        let (x, y) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[popover], Side::Right);
        assert_eq!((x, y), (16.0, 684.0));
        assert!(!overlaps((x, y, 360.0, 200.0), popover));
        // A small pop-up only lifts it, it stays in its corner.
        let paste = (1440.0 - 420.0 - 16.0, 900.0 - 214.0 - 16.0, 420.0, 214.0);
        let (x, _) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[paste], Side::Right);
        assert_eq!(x, 1440.0 - 360.0 - 16.0);
        // Both corners taken: the lower of the two.
        let left_tall = (0.0, 60.0, 400.0, 840.0);
        let (x, _) = tip_position(WORK, (360.0, 200.0), 16.0, 10.0, &[popover, left_tall], Side::Right);
        assert_eq!(x, 1440.0 - 360.0 - 16.0);
    }

    #[test]
    fn hands_free_tips_name_the_key_of_the_take_that_raised_them() {
        let (show, dictate) = (TalkKey::Option, TalkKey::Control);
        assert_eq!(talk_key_for(TipId::TalkHandsFree, false, true, show, dictate), dictate);
        assert_eq!(talk_key_for(TipId::TalkHandsFreeStop, false, true, show, dictate), dictate);
        assert_eq!(talk_key_for(TipId::TalkHandsFree, false, false, show, dictate), show);
        assert_eq!(talk_key_for(TipId::TalkHandsFree, true, true, show, dictate), show);
        assert_eq!(talk_key_for(TipId::TalkIntro, false, true, show, dictate), show);
        assert_eq!(talk_key_for(TipId::TalkHandsFree, false, true, show, TalkKey::Off), show);
    }

}
