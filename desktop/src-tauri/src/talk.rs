//! Talk to your agent: hold a key, talk and point, let go, and Clipy pastes
//! what you said plus the path of the take's AREC where you were typing.
//! A second key dictates: only the microphone is captured and only the words
//! are pasted (`dictation.rs`); nothing is recorded.
//!
//! A show take is a short Local take with nothing new underneath. The
//! capture, live transcript, Flare (hold Control to point) and the AREC are
//! the ordinary Local pipeline; this module only adds the keys, the lifecycle
//! around one take, and the paste at the end. A dictation shares the keys,
//! the lifecycle and the paste, and swaps the recording for a microphone
//! capture with its own live transcript.
//!
//! Keys (Settings → Shortcuts), one per kind of take:
//! - Show (Right Option by default on the Mac): words and recording.
//! - Dictate (Fn by default on the Mac): words only. Flare is off during a
//!   dictation take, since Control can be the key that starts it.
//! - Do (a default in the beta only, `beta_do_key`): say a task and Clipy
//!   does it.
//! - Each is one key pressed on its own, or a combination such as Control+D
//!   (`combo`), which the system's shortcut registry keeps for Clipy.
//! - Hold a key to talk; letting go stops the take and pastes.
//! - Double-tap it to talk hands-free; press it once more to stop and paste
//!   (any clean press for a dictation, under `SHOW_STOP_TAP_MAX_MS` for a
//!   show take, where a longer press is Control held to point).
//! - Esc throws the take away and pastes nothing. While a take lives (from
//!   its start until it pastes or is thrown away) Esc is Clipy's alone: the
//!   app in front never sees it, so cancelling a take cannot also interrupt
//!   that app (in Claude, Esc stops the running turn). `esc_swallow.rs`.
//! - While showing, hold Control to point, exactly as in any recording.
//!
//! Rules this module keeps:
//! - A hold only starts after `HOLD_START_MS`, and a hold that turns into a
//!   shortcut (Fn+F1, Fn+arrow, Option+letter) never starts anything.
//! - It never starts over a recording that is already running (a person's
//!   or an agent's), and a take stopped from the recording controls still
//!   pastes, since the user asked for it.
//! - The paste never waits for moment selection, and waits for a
//!   downloaded model only briefly (`FINAL_WORDS_WAIT`): past that it pastes
//!   the words already heard live. The AREC path is usable at once (it says
//!   Preparing) and is updated in place, which is what an agent reads.
//! - A failure never loses a show take; it stays in Local recordings, and the
//!   notification says what happened. A dictation keeps nothing: its audio
//!   lives in memory until the paste.
//! - A recording that starts during a dictation wins: the dictation ends
//!   with nothing pasted and says so.
//!
//! Windows: Show and Dictate. The keys are read by
//! polling `GetAsyncKeyState` every 15 ms, the same model as the Mac's
//! `CGEventSourceKeyState` polling, into the same `TalkTracker`: the keys
//! are never read through a low-level keyboard hook, so Clipy cannot slow
//! down anyone's typing (Windows removes a hook that answers slowly, and
//! every keystroke system-wide waits on it). The one hook is the Esc filter
//! of a live take (`esc_swallow.rs`), on its own thread and only for the
//! length of the take. Dictation's words come from the model
//! downloaded in Settings → Transcription, run on the PC after the release;
//! a Show take is a Local take transcribed by that model or by Clipy. Both
//! paste with Ctrl+V (`SendInput`). Allowed Windows keys: Ctrl, Right Ctrl
//! (dictate default), Right Shift (show default) and F1 to F20
//! (`win_allowed`).
//! Alt is refused (letting it go alone opens the focused app's menu, which
//! would take the paste), and so is the Windows key (Win+H is Windows' own
//! voice typing, and Win+letter shortcuts are everywhere).
//!
//! Linux (X11): the Windows design, run by the same code (`win`). The keys
//! are polled every 15 ms with the core protocol's `QueryKeymap` (which keys
//! are down, never what was typed; no XRecord, no input device opened,
//! and no grab except Esc while a take lives, `esc_swallow.rs`), mapped to
//! the Windows key codes (`x11_keys`) so `win_read_keys` and
//! `win_captured_key` read them unchanged. It is opt in: no key is set
//! until the user picks one in Settings → Shortcuts, and until then nothing
//! reads the keyboard. The same keys as Windows are allowed (Alt opens menus
//! and Super belongs to the desktop here too). Dictation uses the model of
//! Clipy Local's transcription settings when it is downloaded, else the one
//! chosen in Settings → Transcription. Wayland gives no app the keyboard
//! state, so talk is off there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_store::StoreExt;

/// A press held this long without another key starts a hold-to-talk take.
/// Longer than a tap, so a quick Fn press (emoji picker, input source) does
/// not start recording.
pub(crate) const HOLD_START_MS: u64 = 300;
/// A press shorter than this, with no other key, counts as a tap.
pub(crate) const TAP_MAX_MS: u64 = 250;
/// The longest press that ends a hands-free show take. A longer one is the
/// user holding Control to point (Flare). Longer than `TAP_MAX_MS` because a
/// deliberate "stop now" press often runs past 250 ms, and at 250 ms stop
/// taps were missed. A dictation has no Flare, so any clean press of its key
/// ends it, however long (`TalkTracker::for_kind`).
pub(crate) const SHOW_STOP_TAP_MAX_MS: u64 = 400;
/// The second press of a double tap must come within this of the first
/// release.
pub(crate) const DOUBLE_TAP_GAP_MS: u64 = 350;
/// Shorter takes are treated as an accident and discarded.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MIN_TAKE: Duration = Duration::from_millis(800);
/// A take stops by itself after this, as if the key were let go. A
/// dictation keeps at most this much audio in memory (`dictation.rs`).
/// Ten minutes: at five, hands-free takes ended while
/// the user was still talking, with no sign of why.
pub(crate) const MAX_TAKE: Duration = Duration::from_secs(600);
/// How long before `MAX_TAKE` a take warns that it is about to stop, so a
/// take never ends without notice.
pub(crate) const TAKE_WARNING: Duration = Duration::from_secs(30);

/// What the time limit asks of a running take, `elapsed` into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LimitStep {
    /// Nothing yet.
    None,
    /// Say once that the take stops in `TAKE_WARNING`.
    Warn,
    /// Stop it now.
    Stop,
}

/// The time limit's rule: warn once `TAKE_WARNING` before `MAX_TAKE`, stop
/// at `MAX_TAKE`.
pub(crate) fn limit_step(elapsed: Duration, warned: bool) -> LimitStep {
    if elapsed >= MAX_TAKE {
        LimitStep::Stop
    } else if !warned && elapsed + TAKE_WARNING >= MAX_TAKE {
        LimitStep::Warn
    } else {
        LimitStep::None
    }
}

/// Why a take ended, for the `talk_take_ended` event and the log. The
/// first reason recorded for a take wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopReason {
    /// A hold-to-talk take: the key was let go.
    KeyReleased,
    /// A hands-free take: a tap of the key, or key + Space.
    KeyTapped,
    /// Esc threw the take away.
    Escape,
    /// Another key during a hold: it was a shortcut, thrown away.
    Shortcut,
    /// `MAX_TAKE`.
    TimeLimit,
    /// Stopped from the recording controls, or the recording ended
    /// elsewhere.
    RecordingControls,
    /// A recording started during a dictation.
    RecordingStarted,
    /// Do mode: the person paused, so the task starts.
    Paused,
    /// Do mode: nobody talked.
    Quiet,
}

impl StopReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::KeyReleased => "key_released",
            Self::KeyTapped => "key_tapped",
            Self::Escape => "escape",
            Self::Shortcut => "shortcut",
            Self::TimeLimit => "time_limit",
            Self::RecordingControls => "recording_controls",
            Self::RecordingStarted => "recording_started",
            Self::Paused => "paused",
            Self::Quiet => "quiet",
        }
    }

    /// The reason for a key action, from the take's mode before the action
    /// and whether Esc was down.
    pub(crate) fn of_key(action: TalkAction, mode: Option<TalkMode>, escape: bool) -> Option<Self> {
        match action {
            TalkAction::Start(_) => None,
            TalkAction::Stop if mode == Some(TalkMode::HandsFree) => Some(Self::KeyTapped),
            TalkAction::Stop => Some(Self::KeyReleased),
            TalkAction::Cancel if escape => Some(Self::Escape),
            TalkAction::Cancel => Some(Self::Shortcut),
        }
    }
}
/// How long a take stopped from the recording controls has to be sealed or
/// discarded before the paste gives up on it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const EXTERNAL_STOP_WAIT: Duration = Duration::from_secs(10);
/// How long a show take's paste waits for the transcript before pasting the
/// path without it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const WORDS_WAIT: Duration = Duration::from_secs(6);
/// How long a show take's paste waits for the final words before pasting
/// the words already saved. Parakeet normally finishes well inside this; a
/// cold or slow model no longer holds the paste.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const FINAL_WORDS_WAIT: Duration = Duration::from_millis(1200);
/// Windows and Linux: how long a show take's paste waits for its words. They
/// transcribe the take after it stops (Clipy cloud or a model on this PC),
/// with no live words to fall back on, so six seconds pasted the path alone
/// on most takes, and the corner pop-up's Copy then had no words
/// either. The dictation pill shows the working dots meanwhile, so the wait
/// is visible.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const WORDS_WAIT_AFTER_STOP: Duration = Duration::from_secs(60);

/// The show key (words and recording). The name predates dictation.
const KEY_STORE: &str = "talk_key";
const DICTATE_KEY_STORE: &str = "dictate_key";
/// The Do key. Nothing is stored, and nothing listens, until the person has
/// turned Do on (`act::settings`) and picked a key.
const DO_KEY_STORE: &str = "do_key";
/// The Do key's default in the Mac beta, as this install met it: "moved" when
/// Clipy was set up here while it was another key, else "new"
/// (`note_do_default`).
const DO_DEFAULT_STORE: &str = "do_default";
/// Pause playing media for the length of a take. Off unless turned on.
const PAUSE_MEDIA_STORE: &str = "talk_pause_media";
/// Play a short sound when a take starts and ends. On unless turned off.
const SOUNDS_STORE: &str = "talk_sounds";

/// The kinds of talk take, each with its own key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TalkKind {
    /// Words and the recording's AREC path: the agent sees what you showed.
    Show,
    /// Words only, like dictation. Only the microphone is captured.
    Dictate,
    /// A task for Clipy to do (`act.rs`). The take itself is a dictation,
    /// always transcribed on this computer; its words start a run instead of
    /// being pasted.
    Do,
}

impl TalkKind {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "show" => Some(Self::Show),
            "dictate" => Some(Self::Dictate),
            "do" => Some(Self::Do),
            _ => None,
        }
    }

    /// Only the microphone is captured, no screen recording.
    pub(crate) fn voice_only(self) -> bool {
        self != Self::Show
    }
}

/// Which key talks. Stored as its `as_str`; set from Settings → Shortcuts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TalkKey {
    Off,
    /// Either Option key.
    Option,
    /// The default. Either Option was, until 2026-12-24: pressed twice it also
    /// opens Claude. Control was, briefly, but clashed with Flare.
    #[default]
    RightOption,
    /// Either Control key. Holding it during a take is also Flare.
    Control,
    /// The right Ctrl key alone (Windows' default dictate key).
    RightControl,
    /// The Fn / Globe key.
    Fn,
    RightShift,
    /// The Mac's right Command key alone: only for a task. In a show take the
    /// Control that points would not work, because Flare ignores it while
    /// Command is held.
    RightCommand,
    /// F1 to F20, by number.
    Function(u8),
    /// A combination such as Control+D ("Ctrl+KeyD"), kept by the system's
    /// shortcut registry so the app in front never types it (`combo`).
    /// Always made by [`combo::parse`], so equal keys are equal strings.
    Combo(&'static str),
}

const FUNCTION_NAMES: [&str; 20] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14",
    "f15", "f16", "f17", "f18", "f19", "f20",
];
/// macOS virtual keycodes of F1 to F20.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const FUNCTION_KEYCODES: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];

impl TalkKey {
    /// Whether two keys share a physical key, so one press would start both
    /// kinds of take: the same key, or Option (either side) with Right Option.
    pub(crate) fn overlaps(self, other: Self) -> bool {
        if self == Self::Off || other == Self::Off {
            return false;
        }
        self == other
            || matches!(
                (self, other),
                (Self::Option, Self::RightOption)
                    | (Self::RightOption, Self::Option)
                    | (Self::Control, Self::RightControl)
                    | (Self::RightControl, Self::Control)
            )
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "option" => Some(Self::Option),
            "right_option" => Some(Self::RightOption),
            "control" => Some(Self::Control),
            "right_control" => Some(Self::RightControl),
            "fn" => Some(Self::Fn),
            "right_shift" => Some(Self::RightShift),
            "right_command" => Some(Self::RightCommand),
            other => FUNCTION_NAMES
                .iter()
                .position(|name| *name == other)
                .map(|i| Self::Function(i as u8 + 1))
                .or_else(|| combo::parse(other).map(Self::Combo)),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Option => "option",
            Self::RightOption => "right_option",
            Self::Control => "control",
            Self::RightControl => "right_control",
            Self::Fn => "fn",
            Self::RightShift => "right_shift",
            Self::RightCommand => "right_command",
            Self::Function(n) => FUNCTION_NAMES[(n.clamp(1, 20) - 1) as usize],
            Self::Combo(keys) => keys,
        }
    }

    /// The keycode of a function key, so it is not read as "another key".
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn keycode(self) -> Option<u16> {
        match self {
            Self::Function(n) => Some(FUNCTION_KEYCODES[(n.clamp(1, 20) - 1) as usize]),
            _ => None,
        }
    }
}

/// The paste for a finished take, or `None` when there is nothing to paste
/// (dictation, and nothing was heard). A dictation has no AREC; its `arec`
/// is ignored.
pub(crate) fn compose_paste(kind: TalkKind, words: Option<&str>, arec: &Path) -> Option<String> {
    let words = words.map(str::trim).filter(|w| !w.is_empty());
    let path = arec.to_string_lossy();
    match kind {
        TalkKind::Dictate | TalkKind::Do => words.map(str::to_string),
        TalkKind::Show => Some(match words {
            Some(words) => format!("{words}\n\nClipy recording: {path}"),
            None => format!("Clipy recording: {path}"),
        }),
    }
}

// ---------- Key tracking (pure, tested on every platform) ----------

/// One reading of the keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TalkKeys {
    /// The talk key is down.
    pub trigger: bool,
    /// A key that is not a modifier is down too (Esc not included, nor
    /// Space where it is the hands-free key, see [`space_hands_free`]).
    pub other_key: bool,
    pub escape: bool,
    /// Space is down, or was pressed since the last reading. Only read for
    /// a talk key that takes Space ([`space_hands_free`]); for the others
    /// Space counts as `other_key`.
    pub space: bool,
    /// A mouse button is down with the talk key: Option-click, Shift-click
    /// and the like are shortcuts, so the press is chorded. Unlike
    /// `other_key` it never throws away a hold that is already talking
    /// (pointing with a click while holding the key is fine), it only stops
    /// the press from starting a take or ending a hands-free one. Control
    /// reports its clicks as `other_key` instead (Control-click is the
    /// secondary click, never part of a take).
    pub click: bool,
}

/// Whether talk key + Space starts and ends hands-free, as in Wispr Flow
/// (Ctrl+Win+Space on Windows, Fn+Space on the Mac). Every talk key takes
/// it except the right Command key, whose Space is Spotlight, and Ctrl on
/// either side (`Control`): Ctrl+Space is a
/// common shortcut (code completion in VS Code, switching input languages
/// on the Mac, the IME on Windows) and must keep working. Right Ctrl is
/// fine: nobody reaches for Space with their right thumb while their right
/// pinky holds Right Ctrl for completion.
pub(crate) fn space_hands_free(key: TalkKey) -> bool {
    !matches!(key, TalkKey::Off | TalkKey::Control | TalkKey::RightCommand | TalkKey::Combo(_))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TalkMode {
    Hold,
    HandsFree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TalkAction {
    Start(TalkMode),
    Stop,
    Cancel,
}

/// A press during a hands-free take that did not end it, so a missed stop
/// shows in the log instead of passing silently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IgnoredStop {
    /// How long the key was down.
    pub held_ms: u64,
    /// Another key, a modifier or a mouse button was down with it.
    pub chorded: bool,
}

/// Turns key readings into start, stop and cancel.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TalkTracker {
    /// Any clean press ends a hands-free take, however long it is held:
    /// a dictation, where holding the key cannot mean pointing.
    stop_on_any_press: bool,
    /// One clean tap starts a hands-free take (Do mode).
    tap_starts: bool,
    /// When a tap last started one. The second tap of a double tap does not
    /// end it again.
    tapped_on: Option<u64>,
    /// The last press that did not end a hands-free take, until read.
    ignored_stop: Option<IgnoredStop>,
    down_since: Option<u64>,
    /// Another key went down during this press: it is a shortcut.
    chorded: bool,
    /// When the last clean tap ended, for a double tap.
    last_tap_up: Option<u64>,
    active: Option<TalkMode>,
    /// The current press already did its job (started hands-free or stopped
    /// it); its release does nothing.
    swallow: bool,
    /// Ignore the key until it is let go: it was held while the other kind
    /// of take ran (Control pointing during a show take).
    wait_release: bool,
    /// Space was down at the last reading, so a press is seen once.
    space_down: bool,
    /// Talk key + Space ended a hands-free take: stop when the key is let
    /// go, not at once, so the paste never lands while the talk key is
    /// still down (Right Shift held turns Ctrl+V into Ctrl+Shift+V).
    stop_at_release: bool,
}

impl TalkTracker {
    /// The tracker for one kind of take. A dictation turns Flare off, so a
    /// long press of its key cannot be pointing and still ends a hands-free
    /// dictation; a show take keeps `SHOW_STOP_TAP_MAX_MS`.
    pub(crate) fn for_kind(kind: TalkKind) -> Self {
        Self {
            stop_on_any_press: kind.voice_only(),
            tap_starts: kind == TalkKind::Do,
            ..Self::default()
        }
    }

    pub(crate) fn active(&self) -> Option<TalkMode> {
        self.active
    }

    /// The last press that did not end a hands-free take, once.
    pub(crate) fn take_ignored_stop(&mut self) -> Option<IgnoredStop> {
        self.ignored_stop.take()
    }

    /// The take ended elsewhere (stopped from the controls, failed to
    /// start): forget it without acting on the keys still held.
    pub(crate) fn clear_active(&mut self) {
        if self.active.take().is_some() && self.down_since.is_some() {
            self.swallow = true;
        }
    }

    /// Do mode began the next hands-free take without a key.
    pub(crate) fn resume(&mut self) {
        self.active = Some(TalkMode::HandsFree);
        self.tapped_on = None;
        if self.down_since.is_some() {
            self.swallow = true;
        }
    }

    /// The other kind of take is running: forget everything, and ignore
    /// this key until it has been let go, so a key still held when that take
    /// ends does not start one of its own.
    pub(crate) fn hold_off(&mut self) {
        *self = Self {
            wait_release: true,
            stop_on_any_press: self.stop_on_any_press,
            tap_starts: self.tap_starts,
            ..Self::default()
        };
    }

    /// Whether Space is Clipy's right now: the talk key is held on its own,
    /// so the next Space starts or ends hands-free and the app in front
    /// should not get it.
    pub(crate) fn space_wanted(&self) -> bool {
        self.down_since.is_some() && !self.chorded && !self.wait_release
    }

    pub(crate) fn update(&mut self, keys: TalkKeys, now_ms: u64) -> Option<TalkAction> {
        let space_pressed = keys.space && !self.space_down;
        self.space_down = keys.space;
        if self.wait_release {
            if keys.trigger {
                return None;
            }
            self.wait_release = false;
        }
        if keys.escape {
            self.last_tap_up = None;
            if self.active.take().is_some() {
                if keys.trigger || self.down_since.is_some() {
                    self.down_since.get_or_insert(now_ms);
                    self.swallow = true;
                }
                return Some(TalkAction::Cancel);
            }
        }

        match (keys.trigger, self.down_since) {
            // Pressed.
            (true, None) => {
                self.down_since = Some(now_ms);
                // Space already down when the key goes down is typing (a
                // space, then Shift), not the hands-free chord.
                self.chorded = keys.other_key || keys.escape || keys.space || keys.click;
                // Hands-free stops on a clean tap, decided at release: a
                // longer press is the user holding Control to point (Flare).
                if self.active == Some(TalkMode::HandsFree) {
                    return None;
                }
                let double = self
                    .last_tap_up
                    .take()
                    .is_some_and(|up| now_ms.saturating_sub(up) <= DOUBLE_TAP_GAP_MS);
                if self.active.is_none() && double && !self.chorded {
                    self.active = Some(TalkMode::HandsFree);
                    self.swallow = true;
                    return Some(TalkAction::Start(TalkMode::HandsFree));
                }
                None
            }
            // Held.
            (true, Some(since)) => {
                // Talk key + Space: hands-free, as in Wispr Flow. It starts
                // one, keeps a hold going after the key is let go, or ends
                // a hands-free take. The release of this press does nothing.
                if space_pressed && !self.chorded && !keys.other_key && !keys.escape && !keys.click {
                    self.swallow = true;
                    return match self.active {
                        None => {
                            self.active = Some(TalkMode::HandsFree);
                            Some(TalkAction::Start(TalkMode::HandsFree))
                        }
                        Some(TalkMode::Hold) => {
                            self.active = Some(TalkMode::HandsFree);
                            None
                        }
                        Some(TalkMode::HandsFree) => {
                            self.stop_at_release = true;
                            None
                        }
                    };
                }
                if keys.click {
                    self.chorded = true;
                }
                if keys.other_key || keys.escape {
                    self.chorded = true;
                    // A key pressed while holding to talk means the hold was
                    // a shortcut (Ctrl+C after a slow press): throw it away
                    // rather than paste on release.
                    if self.active == Some(TalkMode::Hold) {
                        self.active = None;
                        self.swallow = true;
                        return Some(TalkAction::Cancel);
                    }
                }
                if self.active.is_none()
                    && !self.chorded
                    && !self.swallow
                    && now_ms.saturating_sub(since) >= HOLD_START_MS
                {
                    self.active = Some(TalkMode::Hold);
                    return Some(TalkAction::Start(TalkMode::Hold));
                }
                None
            }
            // Released.
            (false, Some(since)) => {
                let held = now_ms.saturating_sub(since);
                let chorded = self.chorded;
                let swallow = self.swallow;
                let stop = std::mem::take(&mut self.stop_at_release);
                self.down_since = None;
                self.chorded = false;
                self.swallow = false;
                if stop && self.active == Some(TalkMode::HandsFree) {
                    self.active = None;
                    return Some(TalkAction::Stop);
                }
                if swallow {
                    return None;
                }
                if self.active == Some(TalkMode::Hold) {
                    self.active = None;
                    return Some(TalkAction::Stop);
                }
                if self.active == Some(TalkMode::HandsFree) {
                    let tapped_on = self.tapped_on.take();
                    if tapped_on.is_some_and(|on| since.saturating_sub(on) <= DOUBLE_TAP_GAP_MS) {
                        return None;
                    }
                    if !chorded && (self.stop_on_any_press || held < SHOW_STOP_TAP_MAX_MS) {
                        self.active = None;
                        return Some(TalkAction::Stop);
                    }
                    self.ignored_stop = Some(IgnoredStop { held_ms: held, chorded });
                    return None;
                }
                if self.active.is_none() && !chorded && held < TAP_MAX_MS {
                    if self.tap_starts {
                        self.active = Some(TalkMode::HandsFree);
                        self.tapped_on = Some(now_ms);
                        return Some(TalkAction::Start(TalkMode::HandsFree));
                    }
                    self.last_tap_up = Some(now_ms);
                }
                None
            }
            (false, None) => None,
        }
    }
}

// ---------- Settings ----------

fn stored_key(app: &AppHandle, store_key: &str) -> Option<TalkKey> {
    app.store(crate::commands::SETTINGS_STORE)
        .ok()
        .and_then(|s| s.get(store_key))
        .and_then(|v| v.as_str().and_then(TalkKey::parse))
}

/// The Mac's defaults: Right Option shows, Fn dictates. An install set up when
/// Option was the Show key or Control the Dictate key keeps it
/// (`keep_earlier_keys`).
pub(crate) const MAC_DEFAULT_KEYS: (TalkKey, TalkKey) = (TalkKey::RightOption, TalkKey::Fn);
/// Which defaults this install was settled for: nothing yet, "fn" (Dictate
/// moved from Control) or `SETTLED_NOW` (Show moved from Option too).
const DEFAULTS_STORE: &str = "talk_defaults";
const SETTLED_NOW: &str = "right_option";
/// Windows' defaults: Right Shift shows, Right Ctrl dictates. Both are
/// rarely pressed alone (capitals and one-handed shortcuts use the left
/// keys, and a letter pressed with either makes the press a shortcut), they
/// open no menu when let go (Alt does), and they leave the Windows key, and
/// Win+H voice typing, to Windows.
pub(crate) const WINDOWS_DEFAULT_KEYS: (TalkKey, TalkKey) = (TalkKey::RightShift, TalkKey::RightControl);

/// Linux's keys: the Windows pair, for the same reasons (Alt opens menus
/// when let go, Super opens the desktop's overview). They apply only once
/// the user has turned talk on (`linux_keys`).
pub(crate) const LINUX_DEFAULT_KEYS: (TalkKey, TalkKey) = WINDOWS_DEFAULT_KEYS;

#[cfg(target_os = "windows")]
const DEFAULT_KEYS: (TalkKey, TalkKey) = WINDOWS_DEFAULT_KEYS;
#[cfg(target_os = "linux")]
const DEFAULT_KEYS: (TalkKey, TalkKey) = LINUX_DEFAULT_KEYS;
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
const DEFAULT_KEYS: (TalkKey, TalkKey) = MAC_DEFAULT_KEYS;

/// Both keys, with this platform's defaults applied.
pub(crate) fn resolve_keys(show: Option<TalkKey>, dictate: Option<TalkKey>) -> (TalkKey, TalkKey) {
    resolve_keys_from(show, dictate, DEFAULT_KEYS)
}

/// Both keys, with `defaults` applied. The two never share a physical key;
/// if they somehow do, showing keeps it.
pub(crate) fn resolve_keys_from(
    show: Option<TalkKey>,
    dictate: Option<TalkKey>,
    defaults: (TalkKey, TalkKey),
) -> (TalkKey, TalkKey) {
    let show = show.unwrap_or(defaults.0);
    let dictate = dictate.unwrap_or(defaults.1);
    let dictate = if dictate.overlaps(show) {
        TalkKey::Off
    } else {
        dictate
    };
    (show, dictate)
}

/// Windows: a key Windows cannot use (a Mac key name in settings copied
/// over) reads as that kind's default.
pub(crate) fn windows_keys(show: Option<TalkKey>, dictate: Option<TalkKey>) -> (TalkKey, TalkKey) {
    let allowed = |key: Option<TalkKey>| key.filter(|key| pc_key(*key));
    resolve_keys_from(allowed(show), allowed(dictate), WINDOWS_DEFAULT_KEYS)
}

/// Linux: talk is opt in, so a key never set reads as Off (nothing polls
/// the keyboard until the user picks a key), and a key Linux cannot use
/// (a Mac key name in settings copied over) reads as Off too.
pub(crate) fn linux_keys(show: Option<TalkKey>, dictate: Option<TalkKey>) -> (TalkKey, TalkKey) {
    let chosen =
        |key: Option<TalkKey>| Some(key.filter(|key| pc_key(*key)).unwrap_or(TalkKey::Off));
    resolve_keys_from(chosen(show), chosen(dictate), LINUX_DEFAULT_KEYS)
}

/// The show key and the dictate key.
pub(crate) fn talk_keys(app: &AppHandle) -> (TalkKey, TalkKey) {
    let show = stored_key(app, KEY_STORE);
    let dictate = stored_key(app, DICTATE_KEY_STORE);
    if cfg!(target_os = "windows") {
        windows_keys(show, dictate)
    } else if cfg!(target_os = "linux") {
        linux_keys(show, dictate)
    } else {
        resolve_keys(show, dictate)
    }
}

/// The Do key in the beta until one is picked, and none that an app in the
/// background listens for. On a Mac it is Control+Shift+D. A key of its own
/// (Right Shift, then Right Command until 2026-12-26) turned Do on and off by
/// accident while the person typed and talked, because a tap is all it takes
/// (owner). Control+D deletes a letter and ends a shell, Control+Option+D
/// belongs to window managers (Rectangle), VoiceOver (the Dock) and JetBrains
/// (Debug), and Control+Command+D looks a word up. Windows and Linux have F9:
/// Right Shift is their Show key, Ctrl+Alt+D the pen, and browsers bookmark
/// every tab with Ctrl+Shift+D.
fn beta_do_key(mac: bool) -> TalkKey {
    if mac {
        TalkKey::Combo("Ctrl+Shift+KeyD")
    } else {
        TalkKey::Function(9)
    }
}

/// What to store about the Do key's default when nothing is stored yet.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn do_default_met(set_up: bool) -> &'static str {
    if set_up {
        "moved"
    } else {
        "new"
    }
}

/// Remembers, once, whether this install knew the Do key's earlier default, so
/// that only somebody who did is told of the new one.
#[cfg(target_os = "macos")]
fn note_do_default(app: &AppHandle) {
    // As in `keep_earlier_keys`: a dev build cannot tell that setup was finished.
    if !crate::onboarding::PERSIST_FLAGS || !crate::act::settings::ready_by_default(app) {
        return;
    }
    let Ok(store) = app.store(crate::commands::SETTINGS_STORE) else {
        return;
    };
    if store.get(DO_DEFAULT_STORE).is_some() {
        return;
    }
    let met = do_default_met(crate::onboarding::completed(app));
    store.set(DO_DEFAULT_STORE, serde_json::json!(met));
    if let Err(err) = store.save() {
        tracing::warn!("the Do key's default was not noted: {err}");
    }
}

/// Did an update change the Do key this person has? Not when they picked one,
/// turned Do off, or another key of theirs keeps the default from listening.
fn do_key_moved(app: &AppHandle) -> bool {
    let Ok(store) = app.store(crate::commands::SETTINGS_STORE) else {
        return false;
    };
    cfg!(target_os = "macos")
        && store.get(DO_DEFAULT_STORE).is_some_and(|met| met.as_str() == Some("moved"))
        && store.get(DO_KEY_STORE).is_none()
        && listening_keys(app)[2] == beta_do_key(true)
}

/// The Do key that listens: Off unless Do is on, this platform can use the
/// key and neither Show nor Dictate has it. Only the beta has a default, and
/// an older key always wins a clash.
pub(crate) fn resolve_do_key(
    on: bool,
    chosen: Option<TalkKey>,
    default: Option<TalkKey>,
    others: (TalkKey, TalkKey),
) -> TalkKey {
    chosen
        .or(default)
        .filter(|key| on && !key.overlaps(others.0) && !key.overlaps(others.1))
        .unwrap_or(TalkKey::Off)
}

/// What to store as the Show and the Dictate key when the Mac's defaults
/// changed: the earlier default for someone who finished setup with it, so an
/// update never changes the key they hold. A new install, and a key already
/// chosen, stay as they are.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn earlier_keys(
    settled: Option<&str>,
    set_up: bool,
    show_chosen: bool,
    dictate_chosen: bool,
) -> (Option<TalkKey>, Option<TalkKey>) {
    (
        (settled != Some(SETTLED_NOW) && set_up && !show_chosen).then_some(TalkKey::Option),
        (settled.is_none() && set_up && !dictate_chosen).then_some(TalkKey::Control),
    )
}

#[cfg(target_os = "macos")]
fn keep_earlier_keys(app: &AppHandle) {
    // A dev build shares the settings file with the release app but cannot tell
    // that setup was finished, so it leaves this to the release app.
    if !crate::onboarding::PERSIST_FLAGS {
        return;
    }
    let Ok(store) = app.store(crate::commands::SETTINGS_STORE) else {
        return;
    };
    let settled = store.get(DEFAULTS_STORE).and_then(|v| v.as_str().map(String::from));
    if settled.as_deref() == Some(SETTLED_NOW) {
        return;
    }
    let (show, dictate) = earlier_keys(
        settled.as_deref(),
        crate::onboarding::completed(app),
        store.get(KEY_STORE).is_some(),
        store.get(DICTATE_KEY_STORE).is_some(),
    );
    for (name, key) in [(KEY_STORE, show), (DICTATE_KEY_STORE, dictate)] {
        if let Some(key) = key {
            store.set(name, serde_json::json!(key.as_str()));
        }
    }
    store.set(DEFAULTS_STORE, serde_json::json!(SETTLED_NOW));
    if let Err(err) = store.save() {
        tracing::warn!("the default talk keys were not saved: {err}");
    }
}

/// Every key that listens: show, dictate, do.
pub(crate) fn listening_keys(app: &AppHandle) -> [TalkKey; 3] {
    let (show, dictate) = talk_keys(app);
    let chosen = stored_key(app, DO_KEY_STORE).filter(|key| key_allowed_here(*key, TalkKind::Do).is_ok());
    let default = crate::act::settings::ready_by_default(app)
        .then(|| beta_do_key(cfg!(target_os = "macos")))
        // A shortcut the person gave to the pen, say, stays the pen's.
        .filter(|key| !combo::shortcut(*key).is_some_and(|keys| crate::recorder_actions::in_use(app, keys)));
    [
        show,
        dictate,
        resolve_do_key(crate::act::settings::enabled(app), chosen, default, (show, dictate)),
    ]
}

/// Does holding the Do key hold Command, or the modifiers of a combination?
/// Then every key that a task presses could become a shortcut.
pub(crate) fn do_key_makes_shortcuts(app: &AppHandle) -> bool {
    makes_shortcuts(listening_keys(app)[2])
}

fn makes_shortcuts(key: TalkKey) -> bool {
    matches!(key, TalkKey::RightCommand | TalkKey::Combo(_))
}

/// A saved key Windows and Linux can listen for: one of `win_allowed`, or a
/// combination.
fn pc_key(key: TalkKey) -> bool {
    win_allowed(key) || matches!(key, TalkKey::Combo(_))
}

/// Whether Windows can use `key` on its own to talk: Ctrl, Right Ctrl, Right Shift and
/// F1 to F20 (Off clears it). Not Alt (letting it go alone opens the
/// focused app's menu, which would take the paste), not Fn (keyboards
/// handle it themselves; Windows never sees it), not the Windows key.
pub(crate) fn win_allowed(key: TalkKey) -> bool {
    matches!(
        key,
        TalkKey::Off
            | TalkKey::Control
            | TalkKey::RightControl
            | TalkKey::RightShift
            | TalkKey::Function(_)
    )
}

/// Whether to pause playing media during a take; an unset value reads as off.
pub(crate) fn pause_media(app: &AppHandle) -> bool {
    app.store(crate::commands::SETTINGS_STORE)
        .ok()
        .and_then(|s| s.get(PAUSE_MEDIA_STORE))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub(crate) fn sounds_on(app: &AppHandle) -> bool {
    app.store(crate::commands::SETTINGS_STORE)
        .ok()
        .and_then(|s| s.get(SOUNDS_STORE))
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Plays `sound` unless the user turned talk sounds off.
fn cue(app: &AppHandle, sound: crate::sound_cue::Cue) {
    if sounds_on(app) {
        crate::sound_cue::play(sound);
    }
}

/// The sound a take makes as it ends: Stop when it will paste, Cancel when
/// it is thrown away (Esc, or too short to keep), none when a recording took
/// over a dictation (that recording has its own feedback).
fn end_cue(stopped: bool, interrupted: bool, accidental: bool) -> Option<crate::sound_cue::Cue> {
    use crate::sound_cue::Cue;
    if interrupted {
        None
    } else if stopped && !accidental {
        Some(Cue::Stop)
    } else {
        Some(Cue::Cancel)
    }
}

/// The longest a dictation's Stop cue waits for the microphone to close.
/// The capture thread closes it within a few milliseconds of the release; the
/// cap keeps a slow device from holding the sound back noticeably.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows", target_os = "linux")), allow(dead_code))]
const STOP_CUE_WAIT: Duration = Duration::from_millis(150);

/// Whether a take's end sound is held until its microphone has closed:
/// only a dictation's Stop. The cues now play in-process, at once, and the
/// dictation microphone listens until `finish_dictation` stops it, so the
/// tap would otherwise land at the end of the audio the model hears. A
/// Cancel throws the audio away, and a show take's microphone is the
/// recording's (its Stop cue keeps playing at the release).
///
/// The Start cue is not gated: a gate on the microphone would also cut any
/// word spoken over the chime, and losing words is worse than a soft tap the
/// recognizers do not turn into text. The chime (0.34 s) also mostly plays
/// while the microphone is still opening.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows", target_os = "linux")), allow(dead_code))]
fn cue_waits_for_mic(dictation: bool, sound: Option<crate::sound_cue::Cue>) -> bool {
    dictation && sound == Some(crate::sound_cue::Cue::Stop)
}

/// Waits until `closed` is true, checking every 5 ms, for at most `cap`.
/// Returns whether it closed in time.
#[cfg_attr(not(any(target_os = "macos", target_os = "windows", target_os = "linux")), allow(dead_code))]
async fn wait_until_closed(closed: impl Fn() -> bool, cap: Duration) -> bool {
    let started = std::time::Instant::now();
    loop {
        if closed() {
            return true;
        }
        if started.elapsed() >= cap {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TalkSettingsDto {
    /// False where talk is not built yet, or cannot run (Clipy Local on
    /// Windows, Wayland).
    supported: bool,
    /// Show (words and a recording) is built here.
    show_supported: bool,
    /// Pausing media during a take is built here: macOS only for now.
    pause_media_supported: bool,
    /// `mac`, `windows` or `linux`: which keys Settings offers and how it
    /// names them. Linux offers Windows' keys.
    platform: &'static str,
    /// The show key: words and recording.
    key: &'static str,
    /// The dictate key: words only.
    dictate_key: &'static str,
    /// The Do key, or `off`: also while Do is turned off.
    do_key: &'static str,
    /// Do is turned on in Settings, so its key can be picked.
    do_on: bool,
    /// Pause Apple Music, Spotify or the TV app while a take runs.
    pause_media: bool,
    /// Play a sound when a take starts, ends or is thrown away.
    sounds: bool,
    /// What macOS does on a Fn press: `nothing`, `input_source`, `emoji`,
    /// `dictation`, or `None` when it could not be read. Anything but
    /// `nothing` opens on top of a Fn take, so Settings says how to change it.
    fn_usage: Option<&'static str>,
    /// What else answers to these keys while other apps are in front.
    clashes: Vec<KeyClash>,
    /// A Show take has been pasted at least once, so the recorder stops
    /// introducing it.
    show_used: bool,
}

#[tauri::command]
pub fn get_talk_settings(app: AppHandle) -> TalkSettingsDto {
    let [show, dictate, do_key] = listening_keys(&app);
    TalkSettingsDto {
        supported: supported_here(),
        show_supported: supported_here(),
        pause_media_supported: cfg!(target_os = "macos"),
        platform: if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "linux") {
            "linux"
        } else {
            "mac"
        },
        key: show.as_str(),
        dictate_key: dictate.as_str(),
        do_key: do_key.as_str(),
        do_on: crate::act::settings::enabled(&app),
        pause_media: pause_media(&app),
        sounds: sounds_on(&app),
        fn_usage: fn_usage(),
        clashes: key_clashes(
            [show, dictate, do_key],
            combo::not_ours(&app),
            app_running,
            filter_keys_on_hold(),
        ),
        show_used: tip_triggers::show_used(&app),
    }
}

/// Something that also answers to a talk key, for Settings → Shortcuts to
/// name. Only what listens in the background counts: an app that uses the key
/// while it is in front is the user's to see, and so are other dictation apps
/// (Wispr Flow has Fn), which Clipy Talk takes the place of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyClash {
    /// `show`, `dictate` or `do`: whose key it is.
    kind: &'static str,
    /// `app`: `app` opens with it too. `taken`: some app holds it.
    /// `filter_keys`: held for 8 seconds, it turns on Windows' Filter Keys.
    reason: &'static str,
    app: Option<&'static str>,
}

/// Mac apps that listen in the background, and the keys they come with. macOS
/// tells both apps that a shared key is theirs, and never says who else has
/// it, so they are named here. Their own help pages give the keys. Windows and
/// Linux refuse a combination another app holds (`combo::not_ours`).
const BACKGROUND_APPS: [(&std::ffi::CStr, &str, &[&str]); 3] = [
    // Quick entry: Option pressed twice.
    (c"com.anthropic.claudefordesktop", "Claude", &["option"]),
    (c"com.openai.chat", "ChatGPT", &["Alt+Space"]),
    // The second is its key from macOS 27 on.
    (c"com.1password.1password", "1Password", &["Meta+Shift+Space", "Meta+Alt+Backslash"]),
];

/// What else answers to `keys` (show, dictate, do). `held_elsewhere`: the
/// keys the system would not give Clipy. At most one per key.
fn key_clashes(
    keys: [TalkKey; 3],
    held_elsewhere: [bool; 3],
    running: impl Fn(&std::ffi::CStr) -> bool,
    filter_keys: bool,
) -> Vec<KeyClash> {
    let mut clashes = Vec::new();
    for (i, kind) in ["show", "dictate", "do"].into_iter().enumerate() {
        let app = BACKGROUND_APPS
            .iter()
            .find(|(id, _, theirs)| theirs.contains(&keys[i].as_str()) && running(id))
            .map(|(_, name, _)| *name);
        let reason = if app.is_some() {
            "app"
        } else if held_elsewhere[i] {
            "taken"
        // Do is tapped, never held that long.
        } else if filter_keys && keys[i] == TalkKey::RightShift && kind != "do" {
            "filter_keys"
        } else {
            continue;
        };
        clashes.push(KeyClash { kind, reason, app });
    }
    clashes
}

#[cfg(target_os = "macos")]
fn app_running(bundle_id: &std::ffi::CStr) -> bool {
    crate::clipboard_history::app_is_running(bundle_id)
}

#[cfg(not(target_os = "macos"))]
fn app_running(_: &std::ffi::CStr) -> bool {
    false
}

/// Whether holding Right Shift for 8 seconds turns on Filter Keys, which
/// Windows does unless the user turned that shortcut off.
#[cfg(target_os = "windows")]
fn filter_keys_on_hold() -> bool {
    use windows::Win32::UI::Accessibility::FILTERKEYS;
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETFILTERKEYS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    /// From WinUser.h; the crate has no FKF_ constants.
    const FKF_HOTKEYACTIVE: u32 = 0x4;
    let size = std::mem::size_of::<FILTERKEYS>() as u32;
    let mut state = FILTERKEYS { cbSize: size, ..Default::default() };
    // SAFETY: the system fills in the struct, whose size is given twice.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETFILTERKEYS,
            size,
            Some(std::ptr::from_mut(&mut state).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && state.dwFlags & FKF_HOTKEYACTIVE != 0
}

#[cfg(not(target_os = "windows"))]
fn filter_keys_on_hold() -> bool {
    false
}

// Off the main thread, which registering a combination waits for.
#[tauri::command(async)]
pub fn set_talk_settings(
    app: AppHandle,
    key: Option<String>,
    dictate_key: Option<String>,
    pause_media: Option<bool>,
    sounds: Option<bool>,
    do_key: Option<String>,
) -> Result<(), String> {
    let store = app
        .store(crate::commands::SETTINGS_STORE)
        .map_err(|e| e.to_string())?;
    let parse = |value: &str, kind: TalkKind| -> Result<TalkKey, String> {
        let parsed = TalkKey::parse(value).ok_or_else(|| format!("unknown talk key: {value}"))?;
        key_allowed_here(parsed, kind)?;
        Ok(parsed)
    };
    let [show, dictate, doing] = listening_keys(&app);
    let show_next = key.as_deref().map(|v| parse(v, TalkKind::Show)).transpose()?;
    let dictate_next = dictate_key
        .as_deref()
        .map(|v| parse(v, TalkKind::Dictate))
        .transpose()?;
    let (show_final, dictate_final) = (show_next.unwrap_or(show), dictate_next.unwrap_or(dictate));
    if show_final.overlaps(dictate_final) {
        return Err(crate::i18n::t("errors.talkKeyInUse"));
    }
    let do_next = do_key.as_deref().map(|v| parse(v, TalkKind::Do)).transpose()?;
    let do_final = do_next.unwrap_or(doing);
    if do_final.overlaps(show_final) || do_final.overlaps(dictate_final) {
        return Err(crate::i18n::t("errors.doKeyInUse"));
    }
    for next in [show_next, dictate_next, do_next].into_iter().flatten() {
        if combo::shortcut(next).is_some_and(|keys| crate::recorder_actions::in_use(&app, keys)) {
            return Err(crate::i18n::t("errors.talkComboInUse"));
        }
    }
    let before = [KEY_STORE, DICTATE_KEY_STORE, DO_KEY_STORE].map(|key| (key, store.get(key)));
    if let Some(next) = do_next {
        store.set(DO_KEY_STORE, serde_json::json!(next.as_str()));
    }
    if let Some(next) = show_next {
        store.set(KEY_STORE, serde_json::json!(next.as_str()));
    }
    if let Some(next) = dictate_next {
        store.set(DICTATE_KEY_STORE, serde_json::json!(next.as_str()));
    }
    if let Some(on) = pause_media {
        if on && !cfg!(target_os = "macos") {
            return Err("Pausing media while talking is available on Mac only for now".into());
        }
        store.set(PAUSE_MEDIA_STORE, serde_json::json!(on));
    }
    if let Some(on) = sounds {
        store.set(SOUNDS_STORE, serde_json::json!(on));
    }
    store.save().map_err(|e| e.to_string())?;
    if let Err(err) = combo::sync(&app) {
        // Another app has the combination: keep the key that worked.
        for (key, value) in before {
            match value {
                Some(value) => store.set(key, value),
                None => {
                    store.delete(key);
                }
            }
        }
        store.save().map_err(|e| e.to_string())?;
        let _ = combo::sync(&app);
        return Err(err);
    }
    if pause_media == Some(true) {
        // Ask for Automation access now, not during the first take.
        crate::media_pause::request_permission();
    }
    Ok(())
}

/// Forgets the chosen talk keys, so the defaults apply. The caller saves.
pub(crate) fn forget_keys<R: tauri::Runtime>(store: &tauri_plugin_store::Store<R>) {
    for key in [KEY_STORE, DICTATE_KEY_STORE, DO_KEY_STORE] {
        store.delete(key);
    }
    // Asked for, so `keep_earlier_keys` must not bring the old ones back.
    store.set(DEFAULTS_STORE, serde_json::json!(SETTLED_NOW));
}

/// Whether talk is built here: macOS, and the official Windows app. Clipy
/// Local on Windows keeps its own transcription settings, which Dictate does
/// not read yet, so it has no Dictate key. Linux reads them
/// (`dictate_model`), and runs on X11 only: Wayland shows no app which
/// keys are down.
fn supported_here() -> bool {
    cfg!(target_os = "macos") || false || linux_supported()
}

#[cfg(target_os = "linux")]
fn linux_supported() -> bool {
    crate::linux_x11::session_type() != "wayland"
}

#[cfg(not(target_os = "linux"))]
fn linux_supported() -> bool {
    false
}

/// Settings' answer to a key this platform cannot talk with.
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
fn unsupported_key_message() -> String {
    if cfg!(target_os = "linux") {
        // Windows' names the Windows key and Win+H.
        crate::i18n::t("errors.talkKeyUnsupportedLinux")
    } else {
        crate::i18n::t("errors.talkKeyUnsupportedWindows")
    }
}

/// Whether this platform can use `key` for `kind`. Off is always allowed.
fn key_allowed_here(key: TalkKey, kind: TalkKind) -> Result<(), String> {
    if key == TalkKey::Off {
        return Ok(());
    }
    if let TalkKey::Combo(_) = key {
        return match combo::refusal(key, kind) {
            _ if !supported_here() => Err(unsupported_key_message()),
            Some(why) => Err(crate::i18n::t(why)),
            None => Ok(()),
        };
    }
    if cfg!(target_os = "macos") {
        // The Mac never captures Right Ctrl (`captured_key`), and Command
        // leaves no way to point during a show take.
        let only_for_a_task = key == TalkKey::RightCommand && kind != TalkKind::Do;
        return if key == TalkKey::RightControl || only_for_a_task {
            Err(crate::i18n::t("errors.talkKeyUnsupported"))
        } else {
            Ok(())
        };
    }
    if cfg!(target_os = "windows") && supported_here() {
        let _ = kind;
        return if win_allowed(key) {
            Ok(())
        } else {
            Err(crate::i18n::t("errors.talkKeyUnsupportedWindows"))
        };
    }
    if cfg!(target_os = "linux") && supported_here() {
        return if win_allowed(key) {
            Ok(())
        } else {
            Err(unsupported_key_message())
        };
    }
    Err("Clipy Talk and Clipy Show are not available on this platform".into())
}

/// Settings → Shortcuts: waits for the next key pressed on its own and saves
/// it as the show key (`kind` "show" or absent), the dictate key ("dictate")
/// or the Do key ("do"). `None` when the capture was cancelled (Esc, a click, 15
/// seconds); `Err` names a key that cannot talk or is the other kind's key.
#[tauri::command]
pub async fn capture_talk_key(
    app: AppHandle,
    kind: Option<String>,
) -> Result<Option<&'static str>, String> {
    let kind = match kind.as_deref() {
        None => TalkKind::Show,
        Some(value) => TalkKind::parse(value).ok_or_else(|| format!("unknown talk kind: {value}"))?,
    };
    combo::CLIPYS_OWN.store(false, std::sync::atomic::Ordering::SeqCst);
    // A combination Clipy already owns never reaches Settings; say so.
    let in_use = |err: String| {
        if combo::CLIPYS_OWN.load(std::sync::atomic::Ordering::SeqCst) {
            crate::i18n::t("errors.talkComboInUse")
        } else {
            err
        }
    };
    #[cfg(target_os = "macos")]
    {
        let captured = tauri::async_runtime::spawn_blocking(mac::capture_key)
            .await
            .map_err(|e| e.to_string())?
            .map_err(in_use)?;
        let Some(key) = captured else {
            return Ok(None);
        };
        let value = Some(key.as_str().to_string());
        match kind {
            TalkKind::Show => set_talk_settings(app, value, None, None, None, None)?,
            TalkKind::Dictate => set_talk_settings(app, None, value, None, None, None)?,
            TalkKind::Do => set_talk_settings(app, None, None, None, None, value)?,
        }
        Ok(Some(key.as_str()))
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let captured = tauri::async_runtime::spawn_blocking(win::capture_key)
            .await
            .map_err(|e| e.to_string())?
            .map_err(in_use)?;
        let Some(key) = captured else {
            return Ok(None);
        };
        let value = Some(key.as_str().to_string());
        match kind {
            TalkKind::Show => set_talk_settings(app, value, None, None, None, None)?,
            TalkKind::Dictate => set_talk_settings(app, None, value, None, None, None)?,
            TalkKind::Do => set_talk_settings(app, None, None, None, None, value)?,
        }
        Ok(Some(key.as_str()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (app, kind, in_use);
        Err("Clipy Talk and Clipy Show are not available on this platform".into())
    }
}

/// Whether Settings is waiting for a talk key.
pub(crate) fn capturing_key() -> bool {
    #[cfg(target_os = "macos")]
    {
        mac::CAPTURING.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        win::CAPTURING.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

#[tauri::command]
pub fn cancel_talk_key_capture() {
    #[cfg(target_os = "macos")]
    mac::cancel_capture();
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    win::cancel_capture();
}

/// `AppleFnUsageType` from `com.apple.HIToolbox`: 0 do nothing, 1 change
/// input source, 2 emoji and symbols, 3 start dictation.
#[cfg(target_os = "macos")]
fn fn_usage() -> Option<&'static str> {
    let output = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "com.apple.HIToolbox", "AppleFnUsageType"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&output.stdout).trim() {
        "0" => Some("nothing"),
        "1" => Some("input_source"),
        "2" => Some("emoji"),
        "3" => Some("dictation"),
        _ => None,
    }
}

#[cfg(not(target_os = "macos"))]
fn fn_usage() -> Option<&'static str> {
    None
}

/// Whether a talk take is running, from the key press until its paste. Such
/// a take stays out of view: the popover is not brought back after it.
pub(crate) fn take_in_progress() -> bool {
    #[cfg(target_os = "macos")]
    {
        mac::session_active()
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        win::session_active()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

/// Transcribes a spoken task at each short pause while the key is held, so
/// that what is clear by then can start. `held` says whether the key still is.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn hear_task_ahead(
    ahead: crate::dictation::ahead::Ahead,
    app: &AppHandle,
    held: impl Fn() -> bool + Send + 'static,
) -> crate::dictation::ahead::Ahead {
    let app = app.clone();
    ahead.for_a_task(move |heard, settled| {
        if let Some(words) = crate::dictation::task_words(heard).filter(|_| held()) {
            crate::act::heard_so_far(&app, &words, settled);
        }
    })
}

/// The words of a task that were ready before the key was let go, and what is
/// needed to transcribe it when there are none.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
async fn task_ready(
    pcm: &[f32],
    ahead: Option<crate::dictation::ahead::Ahead>,
) -> (Option<String>, Option<crate::dictation::ahead::Ahead>) {
    let pcm = pcm.to_vec();
    tauri::async_runtime::spawn_blocking(move || {
        let mut ahead = ahead;
        let heard = ahead.as_mut().and_then(|ahead| ahead.task_words(&pcm));
        (heard.as_ref().and_then(crate::dictation::task_words), ahead)
    })
    .await
    .unwrap_or_default()
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
type ModelRun = tauri::async_runtime::JoinHandle<(Result<clipy_local_stt::Transcript, String>, Duration)>;

/// The words of a task, when the model has all of them. Its result comes back
/// too, for the way a dictation is put together.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
async fn whole_task(run: ModelRun) -> (Option<String>, ModelRun) {
    let done = match run.await {
        Ok(done) => done,
        Err(error) => (Err(error.to_string()), Duration::ZERO),
    };
    let whole = done.0.as_ref().ok().filter(|heard| heard.gaps.is_empty());
    let words = whole.and_then(crate::dictation::task_words);
    (words, tauri::async_runtime::spawn(async move { done }))
}

/// Whether the running talk take is a Show take (it records the screen),
/// not a dictation. `local::start` marks the take with it before its
/// processing starts, so the take's transcription follows the Show choice.
pub(crate) fn show_take_in_progress() -> bool {
    #[cfg(target_os = "macos")]
    {
        mac::session_kind() == Some(TalkKind::Show)
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        win::session_kind() == Some(TalkKind::Show)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

/// Starts the key watcher. Safe to call once at launch; does nothing off
/// macOS, Windows and Linux.
pub fn init(app: &AppHandle) {
    // Before the platform check: recordings offer tips on every build.
    tip_triggers::init(app);
    #[cfg(target_os = "macos")]
    {
        // So the first take's chime plays as fast as every later one.
        if sounds_on(app) {
            crate::sound_cue::preload();
        }
        keep_earlier_keys(app);
        note_do_default(app);
        mac::init(app);
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    if supported_here() {
        win::init(app);
    }
    if let Err(err) = combo::sync(app) {
        tracing::warn!("a talk key combination is not available: {err}");
    }
}

/// Whether a talk take runs and nothing has asked it to end yet: not let
/// go, not Esc, not stopped. For the tips' "still held" checks.
fn take_live() -> bool {
    #[cfg(target_os = "macos")]
    {
        mac::session_live()
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        win::session_live()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

// ---------- In-app tips: when to offer them (`tips.rs`) ----------

/// The moments that offer an in-app tip: setup finished, a talk take, a
/// paste, a screen recording started or done. Each call is cheap and never
/// blocks, fails or waits on what called it; the tips engine decides
/// whether a tip shows and queues it. The decisions with more than one
/// input are the pure functions at the bottom, unit-tested.
///
/// Recordings: only takes started from the recorder (`start_recording`)
/// count. A Show take and an agent's take start the controller directly,
/// so they never offer RecordStart or RecordDone.
pub(crate) mod tip_triggers {
    use super::{talk_keys, TalkAction, TalkKey, TalkKind, TalkMode};
    use crate::tips::{self, TipId};
    use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};
    use std::sync::OnceLock;
    use tauri::{AppHandle, Manager};
    use tauri_plugin_store::StoreExt;

    /// For callers that hold no `AppHandle` of their own (the Flare thread,
    /// local processing, the uploader). Set at launch by `talk::init`.
    static APP: OnceLock<AppHandle> = OnceLock::new();

    /// Store key: Show takes whose paste was sent, ever (DictateIntro).
    pub(crate) const SHOW_PASTES_STORE: &str = "tips_show_pastes";
    /// Store key: pastes of either kind that were sent, ever
    /// (ClipboardHistory).
    pub(crate) const PASTES_STORE: &str = "tips_pastes";

    /// TalkIntro after setup's last button.
    const SETUP_DONE_MS: u64 = 2_000;
    /// TalkIntro on the first launch of an install that finished setup on
    /// an earlier version.
    const LAUNCH_MS: u64 = 20_000;
    /// DoKey: soon after a launch, before the old key is tried in vain.
    const DO_KEY_MS: u64 = 5_000;
    /// TalkHandsFree: after a hold at least this long, double-tap would
    /// have saved holding the key.
    const LONG_HOLD_MS: u64 = 8_000;
    /// TalkHandsFreeStop: almost at once, after a double tap that Esc
    /// throws away straight after has had its chance.
    const HANDS_FREE_TIP_MS: u64 = 250;
    /// The tip after a paste waits this long, so the paste has landed.
    const AFTER_PASTE_MS: u64 = 1_500;
    /// And after a task of Do, so that its result is read first.
    const DO_OVER_MS: u64 = 3_000;

    /// The talk take the tips know about. Set when a take starts; it never
    /// outlives the take's session (`take_ended`).
    #[derive(Clone, Copy, Debug)]
    struct Take {
        seq: u64,
        kind: TalkKind,
        mode: TalkMode,
        started: std::time::Instant,
        /// Flare was used during this take.
        pointed: bool,
        /// Set when the key ended a hold: how long it was held.
        held_ms: Option<u64>,
        /// Flare could draw during this take (read as it stopped).
        could_point: bool,
    }

    static TAKE: parking_lot::Mutex<Option<Take>> = parking_lot::Mutex::new(None);
    /// The take that ended last, for its paste (which can come after the
    /// session is gone).
    static LAST: parking_lot::Mutex<Option<Take>> = parking_lot::Mutex::new(None);
    static SEQ: AtomicU64 = AtomicU64::new(0);
    /// Tips already marked seen in this run, one bit each, so a lesson
    /// learned again does not write the store again.
    static MARKED: AtomicU16 = AtomicU16::new(0);
    /// Recordings started from the recorder, the only ones RecordDone is
    /// for. A few at most.
    static USER_TAKES: parking_lot::Mutex<Vec<String>> = parking_lot::Mutex::new(Vec::new());
    const USER_TAKES_MAX: usize = 8;

    pub(crate) fn init(app: &AppHandle) {
        let _ = APP.set(app.clone());
    }

    /// Whether any Show take was ever pasted.
    pub(crate) fn show_used(app: &AppHandle) -> bool {
        app.store(crate::commands::SETTINGS_STORE)
            .ok()
            .and_then(|store| store.get(SHOW_PASTES_STORE))
            .and_then(|count| count.as_u64())
            .is_some_and(|count| count > 0)
    }

    /// Records `tip` as learned, off the caller's thread, once per run.
    fn seen(app: &AppHandle, tip: TipId) {
        let Some(index) = TipId::ALL.iter().position(|t| *t == tip) else {
            return;
        };
        let bit = 1u16 << index;
        if MARKED.fetch_or(bit, Ordering::SeqCst) & bit != 0 {
            return;
        }
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || tips::mark_seen(&app, tip));
    }

    /// Nothing is recording and no talk take runs.
    fn idle(app: &AppHandle) -> bool {
        !super::take_in_progress()
            && app
                .try_state::<crate::recording::RecordingController>()
                .is_none_or(|rec| rec.dto().phase == crate::types::RecordingPhase::Idle)
    }

    /// The take numbered `seq` is still the one running, still live, and
    /// `test` holds for it.
    fn still(seq: u64, test: impl Fn(&Take) -> bool) -> bool {
        TAKE.lock().as_ref().is_some_and(|t| t.seq == seq && test(t)) && super::take_live()
    }

    // ----- Setup -----

    /// Setup's last button: the talk intro, about 2 s later.
    pub(crate) fn setup_finished(app: &AppHandle) {
        intro_after(app, SETUP_DONE_MS);
    }

    /// A launch of an install whose setup is done: the talk intro for an
    /// install that finished setup before tips existed, about 20 s in. Once:
    /// after it shows it is seen. Skipped (and tried on the next launch)
    /// when a take or recording runs then. Somebody whose Do key an update
    /// changed hears of that instead.
    pub(crate) fn launched_after_setup(app: &AppHandle) {
        if tips::wanted(app, TipId::DoKey) && super::do_key_moved(app) {
            let check = app.clone();
            tips::offer_after(app, TipId::DoKey, DO_KEY_MS, move || {
                idle(&check) && super::do_key_moved(&check)
            });
            return;
        }
        intro_after(app, LAUNCH_MS);
    }

    fn intro_after(app: &AppHandle, delay_ms: u64) {
        // No talk in this build (Clipy Local on Windows, Linux on Wayland).
        if !super::supported_here() || !tips::wanted(app, TipId::TalkIntro) {
            return;
        }
        let check = app.clone();
        tips::offer_after(app, TipId::TalkIntro, delay_ms, move || idle(&check));
    }

    // ----- Talk takes -----

    /// The key watcher began a take (`try_begin` returned true).
    pub(crate) fn take_started(app: &AppHandle, kind: TalkKind, mode: TalkMode, show_key: TalkKey) {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        tips::note_take_kind(kind.voice_only());
        *TAKE.lock() = Some(Take {
            seq,
            kind,
            mode,
            started: std::time::Instant::now(),
            pointed: false,
            held_ms: None,
            could_point: kind == TalkKind::Show && point_tip_applies(show_key),
        });
        // They found the key on their own.
        match kind {
            TalkKind::Show => seen(app, TipId::TalkIntro),
            TalkKind::Dictate => seen(app, TipId::DictateIntro),
            TalkKind::Do => seen(app, TipId::DoKey),
        }
        // No card while they talk: the tips for this take come after its
        // paste (`pasted`). The one exception is how to stop hands-free.
        if mode == TalkMode::HandsFree {
            hands_free(app, seq);
        }
    }

    /// The key ended the take (release, or the stop press of hands-free),
    /// before the paste. Records how long a hold was held, and whether
    /// Flare could draw (not on X11 without a compositor).
    pub(crate) fn take_stopping() {
        let could_draw = crate::commands::recording_owns_cursor_trail();
        if let Some(take) = TAKE.lock().as_mut() {
            if take.mode == TalkMode::Hold && take.held_ms.is_none() {
                take.held_ms = Some(take.started.elapsed().as_millis() as u64);
            }
            take.could_point &= could_draw;
        }
    }

    /// A hold turned hands-free with key + Space.
    pub(crate) fn went_hands_free(app: &AppHandle) {
        let seq = {
            let mut take = TAKE.lock();
            let Some(take) = take.as_mut() else {
                return;
            };
            take.mode = TalkMode::HandsFree;
            take.seq
        };
        hands_free(app, seq);
    }

    fn hands_free(app: &AppHandle, seq: u64) {
        seen(app, TipId::TalkHandsFree);
        if tips::wanted(app, TipId::TalkHandsFreeStop) {
            tips::offer_after(app, TipId::TalkHandsFreeStop, HANDS_FREE_TIP_MS, move || {
                still(seq, |t| t.mode == TalkMode::HandsFree)
            });
        }
    }

    /// Flare began (Control went down) during a recording. Called from the
    /// Flare thread on the press only.
    pub(crate) fn flare_started() {
        let first = {
            let mut take = TAKE.lock();
            match take.as_mut() {
                Some(take) if take.kind == TalkKind::Show && !take.pointed => {
                    take.pointed = true;
                    true
                }
                _ => false,
            }
        };
        if first && super::show_take_in_progress() {
            if let Some(app) = APP.get() {
                seen(app, TipId::TalkPoint);
            }
        }
    }

    /// The take's session is gone.
    pub(crate) fn take_ended() {
        let take = TAKE.lock().take();
        if take.is_some() {
            *LAST.lock() = take;
        }
    }

    /// Whether the running take has pointed at something with Flare.
    pub(crate) fn pointed() -> bool {
        TAKE.lock().is_some_and(|take| take.pointed)
    }

    /// The take a paste belongs to: the running one, or the one that just
    /// ended.
    fn take_for_paste(kind: TalkKind) -> Option<Take> {
        let take = TAKE.lock().or(*LAST.lock());
        take.filter(|t| t.kind == kind)
    }

    /// Do is over for now: nothing runs and it does not listen. Now somebody who
    /// probably speaks another language too hears of the model that knows it.
    pub(crate) fn do_over(app: &AppHandle) {
        if !tips::wanted(app, TipId::DoLanguages) {
            return;
        }
        let asks = app.clone();
        tips::offer_after(app, TipId::DoLanguages, DO_OVER_MS, move || {
            idle(&asks)
                && !crate::do_mode::on()
                && !crate::act::running()
                && crate::transcription_models::more_languages(&asks).is_some()
        });
    }

    /// A take's paste. `pasted`: the keystroke was sent
    /// (`paste_fallback::deliver`).
    pub(crate) fn pasted(app: &AppHandle, kind: TalkKind, pasted: bool) {
        if !pasted {
            return;
        }
        if !TipId::ALL.iter().any(|tip| tips::wanted(app, *tip)) {
            return;
        }
        let take = take_for_paste(kind);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let counter = app.clone();
            let Ok((counts, dictate_on, clipboard_on)) = tauri::async_runtime::spawn_blocking(move || {
                (
                    count_paste(&counter, kind),
                    talk_keys(&counter).1 != TalkKey::Off,
                    crate::clipboard_history::is_enabled(&counter),
                )
            })
            .await
            else {
                return;
            };
            let after = TakeSummary {
                held_ms: take.and_then(|t| t.held_ms),
                pointed: take.is_some_and(|t| t.pointed),
                could_point: take.is_some_and(|t| t.could_point),
            };
            let candidates = tips_after_paste(kind, counts, after, dictate_on, clipboard_on);
            tokio::time::sleep(std::time::Duration::from_millis(AFTER_PASTE_MS)).await;
            tips::offer_first(&app, &candidates);
        });
    }

    /// Adds this paste to the stored counts and returns them.
    fn count_paste(app: &AppHandle, kind: TalkKind) -> PasteCounts {
        let Ok(store) = app.store(crate::commands::SETTINGS_STORE) else {
            return PasteCounts::default();
        };
        let read = |key: &str| {
            store
                .get(key)
                .and_then(|v| v.as_u64())
                .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
        };
        let counts = next_counts(
            PasteCounts {
                show: read(SHOW_PASTES_STORE),
                all: read(PASTES_STORE),
            },
            kind,
        );
        store.set(SHOW_PASTES_STORE, serde_json::json!(counts.show));
        store.set(PASTES_STORE, serde_json::json!(counts.all));
        if let Err(err) = store.save() {
            tracing::debug!("tips paste count not saved: {err}");
        }
        counts
    }

    // ----- Screen recordings -----

    /// A recording the user started from the recorder is recording (the
    /// countdown is over). `camera_only`: a camera take, not the screen.
    pub(crate) fn recording_started(app: &AppHandle, recording_id: &str, camera_only: bool) {
        if camera_only {
            return;
        }
        if tips::wanted(app, TipId::RecordStart) {
            tips::offer(app, TipId::RecordStart);
        }
        if tips::wanted(app, TipId::RecordDone) {
            let mut takes = USER_TAKES.lock();
            if takes.len() >= USER_TAKES_MAX {
                takes.remove(0);
            }
            takes.push(recording_id.to_string());
        }
    }

    /// A recording is done: a Local take finished processing (`local`), or an
    /// Instant take finished uploading. Only a take `recording_started` saw
    /// offers RecordDone.
    pub(crate) fn recording_finished(recording_id: &str, local: bool) {
        let ours = {
            let mut takes = USER_TAKES.lock();
            match takes.iter().position(|id| id == recording_id) {
                Some(at) => {
                    takes.remove(at);
                    true
                }
                None => false,
            }
        };
        if ours {
            if let Some(app) = APP.get() {
                tips::note_recording_local(local);
                tips::offer(app, TipId::RecordDone);
            }
        }
    }

    // ----- Pure decisions -----

    /// Pastes sent so far, ever.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct PasteCounts {
        pub show: u32,
        pub all: u32,
    }

    pub(crate) fn next_counts(counts: PasteCounts, kind: TalkKind) -> PasteCounts {
        PasteCounts {
            show: counts.show.saturating_add(u32::from(kind == TalkKind::Show)),
            all: counts.all.saturating_add(1),
        }
    }

    /// What the take behind a paste did.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct TakeSummary {
        /// A hold, and how long the key was held.
        pub held_ms: Option<u64>,
        /// Flare was used.
        pub pointed: bool,
        /// A Show take where Flare could draw and the key is not Control.
        pub could_point: bool,
    }

    /// The tips a sent paste may offer, in order: the first one not seen
    /// yet is the only one offered (`tips::offer_first`), so the lessons
    /// come one at a time, each when it fits what the user just did.
    /// `counts` includes this paste.
    /// - Show: what was pasted (first paste); hands-free after a long
    ///   hold; pointing from the second Show take that did not point; the
    ///   Dictate key from the third Show paste.
    /// - Dictate: that it learns from edits (first dictation); hands-free
    ///   after a long hold.
    /// - Either: clipboard history from the fourth paste.
    pub(crate) fn tips_after_paste(
        kind: TalkKind,
        counts: PasteCounts,
        take: TakeSummary,
        dictate_on: bool,
        clipboard_on: bool,
    ) -> Vec<TipId> {
        let long_hold = take.held_ms.is_some_and(|ms| ms >= LONG_HOLD_MS);
        let mut tips = Vec::new();
        match kind {
            TalkKind::Show => {
                tips.push(TipId::TalkPasted);
                if long_hold {
                    tips.push(TipId::TalkHandsFree);
                }
                if counts.show >= 2 && take.could_point && !take.pointed {
                    tips.push(TipId::TalkPoint);
                }
                if counts.show >= 3 && dictate_on {
                    tips.push(TipId::DictateIntro);
                }
            }
            TalkKind::Dictate => {
                tips.push(TipId::DictateLearns);
                if long_hold {
                    tips.push(TipId::TalkHandsFree);
                }
            }
            // Nothing is pasted.
            TalkKind::Do => {}
        }
        if counts.all >= 4 && clipboard_on {
            tips.push(TipId::ClipboardHistory);
        }
        tips
    }

    /// Whether "hold Control to point" fits: not when the show key is a
    /// Control key itself (holding it to talk already is Control).
    pub(crate) fn point_tip_applies(show_key: TalkKey) -> bool {
        !matches!(show_key, TalkKey::Control | TalkKey::RightControl)
    }

    /// Whether this reading turned a running hold into hands-free (key +
    /// Space during a hold): the tracker reports no action for it.
    pub(crate) fn became_hands_free(
        before: Option<TalkMode>,
        after: Option<TalkMode>,
        action: Option<TalkAction>,
    ) -> bool {
        action.is_none() && before == Some(TalkMode::Hold) && after == Some(TalkMode::HandsFree)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::talk::{TalkKeys, TalkTracker};

        #[test]
        fn counts_add_a_show_paste_to_both_and_a_dictation_to_all_only() {
            let start = PasteCounts { show: 1, all: 4 };
            assert_eq!(next_counts(start, TalkKind::Show), PasteCounts { show: 2, all: 5 });
            assert_eq!(next_counts(start, TalkKind::Dictate), PasteCounts { show: 1, all: 5 });
            let full = PasteCounts {
                show: u32::MAX,
                all: u32::MAX,
            };
            assert_eq!(next_counts(full, TalkKind::Show), full);
        }

        fn show(counts: PasteCounts, take: TakeSummary) -> Vec<TipId> {
            tips_after_paste(TalkKind::Show, counts, take, true, true)
        }

        const SHORT: TakeSummary = TakeSummary {
            held_ms: Some(2_000),
            pointed: false,
            could_point: true,
        };

        #[test]
        fn a_show_paste_explains_the_paste_first() {
            let first = PasteCounts { show: 1, all: 1 };
            assert_eq!(show(first, SHORT), vec![TipId::TalkPasted]);
        }

        #[test]
        fn hands_free_comes_only_after_a_long_hold() {
            let counts = PasteCounts { show: 1, all: 1 };
            let long = TakeSummary {
                held_ms: Some(LONG_HOLD_MS),
                ..SHORT
            };
            assert!(show(counts, long).contains(&TipId::TalkHandsFree));
            assert!(!show(counts, SHORT).contains(&TipId::TalkHandsFree));
            // A hands-free take has no hold time.
            let free = TakeSummary { held_ms: None, ..SHORT };
            assert!(!show(counts, free).contains(&TipId::TalkHandsFree));
            let dictation = tips_after_paste(TalkKind::Dictate, counts, long, true, true);
            assert_eq!(dictation, vec![TipId::DictateLearns, TipId::TalkHandsFree]);
        }

        #[test]
        fn pointing_from_the_second_show_take_that_did_not_point() {
            let first = PasteCounts { show: 1, all: 1 };
            let second = PasteCounts { show: 2, all: 2 };
            assert!(!show(first, SHORT).contains(&TipId::TalkPoint));
            assert!(show(second, SHORT).contains(&TipId::TalkPoint));
            let pointed = TakeSummary { pointed: true, ..SHORT };
            assert!(!show(second, pointed).contains(&TipId::TalkPoint));
            let cannot = TakeSummary { could_point: false, ..SHORT };
            assert!(!show(second, cannot).contains(&TipId::TalkPoint));
        }

        #[test]
        fn the_dictate_key_from_the_third_show_paste_when_it_is_on() {
            let third = PasteCounts { show: 3, all: 3 };
            assert!(show(third, SHORT).contains(&TipId::DictateIntro));
            assert!(!show(PasteCounts { show: 2, all: 2 }, SHORT).contains(&TipId::DictateIntro));
            let off = tips_after_paste(TalkKind::Show, third, SHORT, false, true);
            assert!(!off.contains(&TipId::DictateIntro));
            let dictation = tips_after_paste(TalkKind::Dictate, PasteCounts { show: 5, all: 6 }, SHORT, true, true);
            assert!(!dictation.contains(&TipId::DictateIntro));
        }

        #[test]
        fn clipboard_history_from_the_fourth_paste_when_it_is_on() {
            let fourth = PasteCounts { show: 0, all: 4 };
            assert_eq!(
                tips_after_paste(TalkKind::Dictate, fourth, SHORT, true, true),
                vec![TipId::DictateLearns, TipId::ClipboardHistory]
            );
            assert_eq!(
                tips_after_paste(TalkKind::Dictate, fourth, SHORT, true, false),
                vec![TipId::DictateLearns]
            );
            let third = PasteCounts { show: 0, all: 3 };
            assert!(!tips_after_paste(TalkKind::Dictate, third, SHORT, true, true).contains(&TipId::ClipboardHistory));
        }

        #[test]
        fn the_list_keeps_the_order_lessons_are_learned_in() {
            // Everything applies: the earlier lessons come first, and only
            // the first unseen one is offered.
            let counts = PasteCounts { show: 9, all: 9 };
            let long = TakeSummary {
                held_ms: Some(LONG_HOLD_MS + 1),
                ..SHORT
            };
            assert_eq!(
                show(counts, long),
                vec![
                    TipId::TalkPasted,
                    TipId::TalkHandsFree,
                    TipId::TalkPoint,
                    TipId::DictateIntro,
                    TipId::ClipboardHistory,
                ]
            );
        }

        #[test]
        fn pointing_is_not_suggested_when_the_show_key_is_control() {
            assert!(point_tip_applies(TalkKey::Option));
            assert!(point_tip_applies(TalkKey::RightShift));
            assert!(!point_tip_applies(TalkKey::Control));
            assert!(!point_tip_applies(TalkKey::RightControl));
        }

        fn reading(trigger: bool, space: bool) -> TalkKeys {
            TalkKeys {
                trigger,
                space,
                ..TalkKeys::default()
            }
        }

        #[test]
        fn key_and_space_during_a_hold_is_seen_as_turning_hands_free() {
            let mut tracker = TalkTracker::for_kind(TalkKind::Show);
            assert_eq!(tracker.update(reading(true, false), 0), None);
            let before = tracker.active();
            let action = tracker.update(reading(true, false), super::super::HOLD_START_MS);
            assert_eq!(action, Some(TalkAction::Start(TalkMode::Hold)));
            assert!(!became_hands_free(before, tracker.active(), action), "a hold starting");
            let before = tracker.active();
            let action = tracker.update(reading(true, true), 600);
            assert!(became_hands_free(before, tracker.active(), action));
            // The next reading changes nothing.
            let before = tracker.active();
            let action = tracker.update(reading(true, true), 615);
            assert!(!became_hands_free(before, tracker.active(), action));
        }

        #[test]
        fn a_take_started_hands_free_is_not_a_hold_turning_hands_free() {
            let start = Some(TalkAction::Start(TalkMode::HandsFree));
            assert!(!became_hands_free(None, Some(TalkMode::HandsFree), start));
            assert!(!became_hands_free(Some(TalkMode::Hold), None, Some(TalkAction::Stop)));
            assert!(!became_hands_free(Some(TalkMode::Hold), Some(TalkMode::Hold), None));
        }
    }
}

// CGEventFlags: the generic modifier masks, and the device-dependent bits
// (NX_DEVICE*KEYMASK) that tell left from right. CGEventSourceKeyState
// reports both Option keys as 58, so sides come only from these flags.
const SHIFT_FLAG: u64 = 0x0002_0000;
const CONTROL_FLAG: u64 = 0x0004_0000;
const OPTION_FLAG: u64 = 0x0008_0000;
const COMMAND_FLAG: u64 = 0x0010_0000;
const LEFT_SHIFT_BIT: u64 = 0x2;
const RIGHT_SHIFT_BIT: u64 = 0x4;
const LEFT_COMMAND_BIT: u64 = 0x8;
const RIGHT_COMMAND_BIT: u64 = 0x10;
const LEFT_OPTION_BIT: u64 = 0x20;
const RIGHT_OPTION_BIT: u64 = 0x40;

/// For a modifier talk key: whether it is down, and whether another modifier
/// is down with it, which makes the press a shortcut (Option+Shift, the
/// Control+Shift pointer). Control stays free with the keys that show and
/// dictate but Control itself, so Flare can point during a take. The right
/// Command key is for tasks only: Flare ignores Control while Command is held.
/// `None` for keys that are not modifiers.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn modifier_keys(key: TalkKey, flags: u64) -> Option<(bool, bool)> {
    let has = |mask: u64| flags & mask != 0;
    Some(match key {
        TalkKey::Option => (has(OPTION_FLAG), has(SHIFT_FLAG | COMMAND_FLAG)),
        TalkKey::RightOption => (
            has(OPTION_FLAG) && has(RIGHT_OPTION_BIT),
            has(SHIFT_FLAG | COMMAND_FLAG),
        ),
        TalkKey::Control => (has(CONTROL_FLAG), has(SHIFT_FLAG | OPTION_FLAG | COMMAND_FLAG)),
        TalkKey::RightShift => (
            has(SHIFT_FLAG) && has(RIGHT_SHIFT_BIT),
            has(COMMAND_FLAG | OPTION_FLAG),
        ),
        TalkKey::RightCommand => (
            has(COMMAND_FLAG) && has(RIGHT_COMMAND_BIT),
            has(LEFT_COMMAND_BIT | SHIFT_FLAG | OPTION_FLAG | CONTROL_FLAG),
        ),
        // Right Ctrl is a Windows key; the Mac never captures it.
        TalkKey::Off
        | TalkKey::Fn
        | TalkKey::RightControl
        | TalkKey::Function(_)
        | TalkKey::Combo(_) => return None,
    })
}

/// The talk key a single press stands for, from the flags and the keycodes
/// held, for Settings → Shortcuts. `Err` names a key that cannot talk.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn captured_key(flags: u64, fn_down: bool, keys_down: &[u16]) -> Option<Result<TalkKey, ()>> {
    const FN_FLAG: u64 = 0x0080_0000;
    let has = |mask: u64| flags & mask != 0;
    // A Mac laptop reaches F1 to F12 only with Fn held, so that press is the
    // function key, not two keys.
    let function = keys_down.iter().any(|code| FUNCTION_KEYCODES.contains(code));
    let modifiers = [
        (has(OPTION_FLAG) && has(RIGHT_OPTION_BIT), Ok(TalkKey::RightOption)),
        (has(OPTION_FLAG) && has(LEFT_OPTION_BIT), Ok(TalkKey::Option)),
        (has(CONTROL_FLAG), Ok(TalkKey::Control)),
        // For a task (`key_allowed_here`). The left one is in every shortcut.
        (has(COMMAND_FLAG) && has(RIGHT_COMMAND_BIT), Ok(TalkKey::RightCommand)),
        (has(COMMAND_FLAG) && (has(LEFT_COMMAND_BIT) || !has(RIGHT_COMMAND_BIT)), Err(())),
        (has(SHIFT_FLAG) && has(RIGHT_SHIFT_BIT), Ok(TalkKey::RightShift)),
        (has(SHIFT_FLAG) && has(LEFT_SHIFT_BIT), Err(())),
        ((fn_down || has(FN_FLAG)) && !function, Ok(TalkKey::Fn)),
    ];
    let mut held: Vec<Result<TalkKey, ()>> = modifiers
        .into_iter()
        .filter(|(down, _)| *down)
        .map(|(_, key)| key)
        .collect();
    for code in keys_down {
        held.push(
            FUNCTION_KEYCODES
                .iter()
                .position(|c| c == code)
                .map(|i| TalkKey::Function(i as u8 + 1))
                .ok_or(()),
        );
    }
    match held.len() {
        0 => None,
        1 => held.pop(),
        _ => Some(Err(())),
    }
}

/// What a press being captured stands for so far, given the next reading:
/// one key, or `Err` once two were down together. Fn goes down before a
/// function key and up after it, and the function key is the one meant.
fn pressed_so_far(seen: Option<Result<TalkKey, ()>>, now: Result<TalkKey, ()>) -> Result<TalkKey, ()> {
    match (seen, now) {
        (None, now) => now,
        (Some(Ok(a)), Ok(b)) if a == b => Ok(a),
        (Some(Ok(TalkKey::Fn)), Ok(key @ TalkKey::Function(_)))
        | (Some(Ok(key @ TalkKey::Function(_))), Ok(TalkKey::Fn)) => Ok(key),
        // Two keys together: a combination, not one key.
        _ => Err(()),
    }
}

// ---------- Key combinations (`TalkKey::Combo`) ----------

/// Talk keys that are combinations. The system's shortcut registry keeps the
/// keys from the app in front and says when they go down and up; the trackers
/// read that instead of the keyboard.
pub(crate) mod combo {
    use super::{TalkKey, TalkKeys, TalkKind};
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use tauri::AppHandle;
    use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};

    /// The keys held while a combination is chosen can repeat, and must not
    /// start a take at once.
    const SETTLE: Duration = Duration::from_secs(1);

    /// Do's place in `listening_keys`' order.
    const DO: usize = 2;

    /// The registered combination of each kind, in `listening_keys`' order.
    static HELD: Mutex<[Option<(Shortcut, Instant)>; 3]> = Mutex::new([None; 3]);
    static DOWN: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
    /// A shortcut of Clipy's own was pressed while Settings waited for a key.
    pub(crate) static CLIPYS_OWN: AtomicBool = AtomicBool::new(false);
    /// One registration at a time.
    static SYNCING: Mutex<()> = Mutex::new(());

    /// The combination in one spelling, or `None` when it is not one. The
    /// strings live as long as the app; there are as many as keys tried.
    pub(super) fn parse(value: &str) -> Option<&'static str> {
        static KNOWN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
        let keys = crate::commands::parse_hotkey(value)?;
        let mut parts: Vec<&str> = [
            // The registry stores Command and the Windows key as SUPER.
            (Modifiers::META | Modifiers::SUPER, "Meta"),
            (Modifiers::CONTROL, "Ctrl"),
            (Modifiers::ALT, "Alt"),
            (Modifiers::SHIFT, "Shift"),
        ]
        .into_iter()
        .filter(|(modifier, _)| keys.mods.intersects(*modifier))
        .map(|(_, name)| name)
        .collect();
        parts.push(value.rsplit('+').next()?);
        let spelled = parts.join("+");
        let mut known = KNOWN.lock();
        if let Some(same) = known.iter().find(|one| **one == spelled) {
            return Some(*same);
        }
        let kept: &'static str = Box::leak(spelled.into_boxed_str());
        known.push(kept);
        Some(kept)
    }

    pub(crate) fn shortcut(key: TalkKey) -> Option<Shortcut> {
        match key {
            TalkKey::Combo(keys) => crate::commands::parse_hotkey(keys),
            _ => None,
        }
    }

    /// What the registry keeps for kind `i`: its combination, or, off the Mac,
    /// Do's F-key. An F-key is still read from the keyboard like any single
    /// key, but the app in front must not get it too: Do is about to work in
    /// that app, where F9 can set a breakpoint or recalculate a sheet.
    pub(super) fn kept(i: usize, key: TalkKey, mac: bool) -> Option<Shortcut> {
        match key {
            TalkKey::Function(n) if i == DO && !mac => {
                format!("F{n}").parse().ok().map(|code| Shortcut::new(None, code))
            }
            key => shortcut(key),
        }
    }

    fn kept_here(keys: [TalkKey; 3]) -> [Option<Shortcut>; 3] {
        std::array::from_fn(|i| kept(i, keys[i], cfg!(target_os = "macos")))
    }

    /// The kinds whose key the system would not give Clipy: another app has it.
    pub(super) fn not_ours(app: &AppHandle) -> [bool; 3] {
        let wanted = kept_here(super::listening_keys(app));
        let held = HELD.lock();
        std::array::from_fn(|i| wanted[i].is_some() && held[i].is_none())
    }

    fn is_function_key(code: Code) -> bool {
        use Code::*;
        matches!(
            code,
            F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12 | F13 | F14 | F15 | F16
                | F17 | F18 | F19 | F20
        )
    }

    /// Why a combination cannot be `kind`'s key, as a message key.
    pub(super) fn refusal(key: TalkKey, kind: TalkKind) -> Option<&'static str> {
        let keys = shortcut(key)?;
        if keys.mods == Modifiers::SHIFT && !is_function_key(keys.key) {
            // Shift+D is how a capital D is typed.
            return Some("errors.talkComboTypes");
        }
        // Holding Control during a Show take points; a combination with it
        // would point the whole time. Flare ignores Control beside Command.
        if kind == TalkKind::Show
            && keys.mods.contains(Modifiers::CONTROL)
            && !keys.mods.intersects(Modifiers::META | Modifiers::SUPER)
        {
            return Some("errors.talkComboPoints");
        }
        None
    }

    /// Registers exactly the combinations that listen now, and Do's F-key
    /// (`kept`). A changed key, or Do turned off, gives the old one back to
    /// other apps. After launch, never
    /// call it on the main thread: registering waits for that thread, and so
    /// would a second caller waiting for `SYNCING` there.
    pub(crate) fn sync(app: &AppHandle) -> Result<(), String> {
        let _one = SYNCING.lock();
        let listening = super::listening_keys(app);
        let wanted = kept_here(listening);
        let mut result = Ok(());
        // Give back first: one kind may take what another let go.
        for (i, want) in wanted.iter().enumerate() {
            let old = HELD.lock()[i].map(|(keys, _)| keys);
            if old.is_some() && old != *want {
                HELD.lock()[i] = None;
                DOWN[i].store(false, Ordering::SeqCst);
                if let Some(old) = old {
                    let _ = app.global_shortcut().unregister(old);
                }
            }
        }
        for (i, want) in wanted.iter().enumerate() {
            let Some(keys) = *want else { continue };
            if HELD.lock()[i].is_some() {
                continue;
            }
            match app.global_shortcut().register(keys) {
                Ok(()) => HELD.lock()[i] = Some((keys, Instant::now())),
                Err(err) => {
                    tracing::warn!("talk key combination unavailable: {err}");
                    // An F-key works without it; Settings says another app has it.
                    if matches!(listening[i], TalkKey::Combo(_)) {
                        result = Err(crate::i18n::t("errors.talkComboTaken"));
                    }
                }
            }
        }
        result
    }

    /// Another shortcut of Clipy's moved: Do's default may have waited for the
    /// one that it left (`listening_keys`). Not on the main thread (`sync`).
    pub(crate) fn a_shortcut_changed(app: &AppHandle) {
        if let Err(err) = sync(app) {
            tracing::warn!("a talk key combination is not available: {err}");
        }
    }

    /// Whether a talk key uses `keys`, so no other shortcut takes them.
    pub(crate) fn uses(app: &AppHandle, keys: Shortcut) -> bool {
        super::listening_keys(app).into_iter().any(|key| shortcut(key) == Some(keys))
    }

    /// A press or release from the shortcut registry; true when it was a talk
    /// key's, or came while Settings waits for one.
    pub(crate) fn on_shortcut(keys: &Shortcut, pressed: bool) -> bool {
        if pressed && super::capturing_key() {
            CLIPYS_OWN.store(true, Ordering::SeqCst);
            return true;
        }
        let held = *HELD.lock();
        let Some((i, since)) = held
            .iter()
            .enumerate()
            .find_map(|(i, one)| one.filter(|(own, _)| own == keys).map(|(_, since)| (i, since)))
        else {
            return false;
        };
        DOWN[i].store(pressed && since.elapsed() >= SETTLE, Ordering::SeqCst);
        true
    }

    /// One reading of kind `i`'s combination.
    pub(super) fn read(i: usize, escape: bool) -> TalkKeys {
        TalkKeys {
            trigger: DOWN[i].load(Ordering::SeqCst),
            escape,
            ..TalkKeys::default()
        }
    }

    /// Another kind's combination is down: a talk key that is part of it is
    /// not being pressed on its own.
    pub(super) fn others_down(i: usize) -> bool {
        DOWN.iter().enumerate().any(|(j, down)| j != i && down.load(Ordering::SeqCst))
    }
}

/// Where a take's transcript stands when the paste reads it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Words {
    /// Transcription finished; `None` when nothing was heard.
    Done(Option<String>),
    /// Processing failed, or the wait ran out while it was still going.
    NotReady,
}

/// What a take's status stage means for its words: `None` while they are
/// still coming.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn words_settled(stage: &str) -> Option<bool> {
    match stage {
        "recording" | "transcribing" => None,
        "failed" => Some(false),
        _ => Some(true),
    }
}

/// The words for a show take's paste. The final words win when they settle
/// within `FINAL_WORDS_WAIT`; after that, the take's complete live words
/// (the Mac's live Apple Speech pass, saved cleaned and spelled before a
/// downloaded model re-transcribes, `local::talk_live_words`) are pasted
/// rather than holding the paste for the model. Partial words are never
/// pasted. With no live words it keeps waiting until `wait`. The AREC fills
/// in with the final words either way, and says Preparing until then.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
async fn wait_for_words(dir: &Path, wait: Duration) -> Words {
    let started = std::time::Instant::now();
    loop {
        match crate::local::read_status(dir).and_then(|s| words_settled(&s.stage)) {
            Some(true) => return Words::Done(crate::local::transcript_words(dir)),
            Some(false) => {
                return crate::local::talk_live_words(dir)
                    .map_or(Words::NotReady, |words| Words::Done(Some(words)))
            }
            None => {}
        }
        if started.elapsed() >= FINAL_WORDS_WAIT {
            if let Some(words) = crate::local::talk_live_words(dir) {
                return Words::Done(Some(words));
            }
        }
        if started.elapsed() >= wait {
            return Words::NotReady;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Starts loading the chosen model while the user is still talking, so the
/// words come back without the model's load time after the key is let go.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn prewarm_model(app: &AppHandle) {
    if let Some(model) = crate::transcription_models::chosen_model(app) {
        tauri::async_runtime::spawn_blocking(move || {
            let words = crate::transcription_dictionary::saved_prompt_words();
            crate::transcription_models::prewarm(model, &words);
        });
    }
}

/// Linux: the same, with the model dictation will use.
#[cfg(target_os = "linux")]
pub(crate) fn prewarm_model(app: &AppHandle) {
    if let Some(model) = dictate_model(app) {
        tauri::async_runtime::spawn_blocking(move || {
            let words = crate::transcription_dictionary::saved_prompt_words();
            crate::transcription_models::prewarm(model, &words);
        });
    }
}

/// The downloaded model a dictation is transcribed with, or `None` when
/// there is none to use. Windows: the one chosen in Settings →
/// Transcription. Linux: the model Clipy Local's own transcription settings
/// use, when they are set to a model on this computer and it is installed,
/// else the Settings → Transcription choice. A provider in those settings is
/// never used: dictated words stay on the computer.
#[cfg(target_os = "windows")]
fn dictate_model(app: &AppHandle) -> Option<crate::transcription_models::ChosenModel> {
    crate::transcription_models::chosen_model(app)
}

#[cfg(target_os = "linux")]
fn dictate_model(app: &AppHandle) -> Option<crate::transcription_models::ChosenModel> {
    if let Some(model) = crate::local::settings::local_dictation_model(app) {
        return Some(crate::transcription_models::ChosenModel::Sherpa(model));
    }
    crate::transcription_models::chosen_model(app)
}

/// Windows: what Dictate says when there is no model.
#[cfg(target_os = "windows")]
fn needs_model_message() -> String {
    crate::i18n::t("notifications.dictateNeedsModelWindows")
}

/// Linux: Windows' says "this PC".
#[cfg(target_os = "linux")]
fn needs_model_message() -> String {
    crate::i18n::t("notifications.dictateNeedsModelLinux")
}

/// Records the take, pastes it and offers Copy when the paste may not have
/// landed: `paste_fallback::deliver` on Windows and Linux (on Linux the
/// paste is an XTest Ctrl+V into the window that was in front).
#[cfg(any(target_os = "windows", target_os = "linux"))]
async fn deliver(
    app: &AppHandle,
    kind: TalkKind,
    text: &str,
    target: Option<crate::clipboard_history::PasteTarget>,
    released_in: Option<crate::clipboard_history::PasteTarget>,
) -> bool {
    let pasted = crate::paste_fallback::deliver(app, kind, text, target, released_in)
        .await
        .0;
    tip_triggers::pasted(app, kind, pasted);
    pasted
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn notify(app: &AppHandle, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app
        .notification()
        .builder()
        .title(crate::i18n::t("notifications.talkTitle"))
        .body(body)
        .show();
}

/// Says the take stops by itself in `TAKE_WARNING`, so it never ends
/// without notice.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn warn_ending(app: &AppHandle, kind: TalkKind) {
    tracing::info!(?kind, "talk take stops in 30 seconds");
    let key = match kind {
        TalkKind::Show => "notifications.talkEndingSoon",
        TalkKind::Dictate => "notifications.dictateEndingSoon",
        TalkKind::Do => "notifications.doEndingSoon",
    };
    notify(app, &crate::i18n::t(key));
}

/// The `talk_take_ended` event: which kind of take, why it ended, how long
/// it ran, and how many presses of the talk key did not end it (a stop tap
/// held too long or pressed with another key). Counts and slugs only, never
/// words.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn take_ended(
    kind: TalkKind,
    reason: Option<StopReason>,
    elapsed: Duration,
    ignored_stops: u32,
) -> crate::telemetry::Event {
    let stage = match kind {
        TalkKind::Show => "show",
        TalkKind::Dictate => "dictate",
        TalkKind::Do => "do",
    };
    let reason = reason.map_or("other", StopReason::as_str);
    let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    tracing::info!(stage, reason, elapsed_ms, ignored_stops, "talk take ended");
    crate::telemetry::Event::new(crate::telemetry::TALK_TAKE_ENDED)
        .stage(stage)
        .reason(reason)
        .elapsed_ms(elapsed_ms)
        .measure("ignored_stop_presses", Some(ignored_stops))
}

/// Setup's lesson, when the words are not in yet: transcription is still
/// warming up on a first run. Says so rather than that nothing was heard.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn practice_too_early(app: &AppHandle) -> bool {
    crate::talk_practice::failed(app, crate::i18n::t("notifications.practiceNotReady"))
}

/// A Show take made in setup's lesson (`talk_practice.rs`) goes to the Trash:
/// the library starts with the user's own recordings.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
async fn discard_practice(app: &AppHandle, dir: &Path) {
    if let Err(err) = crate::local::discard(app, dir.to_path_buf()).await {
        tracing::warn!("practice take could not be discarded: {err:#}");
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn arec_of(dir: &Path) -> PathBuf {
    dir.join("recording.arec")
}

/// How a take ended when it was stopped outside the talk key: `Some(true)`
/// once it was sealed (`metadata.json`), `Some(false)` once it was discarded
/// (the `cancelled` marker `local::cancel` writes, or the folder already
/// trashed), `None` while it is still undecided. Discard empties the active
/// recording before it marks the take, so "no active recording" alone does
/// not mean the take was kept.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn external_outcome(dir: &Path) -> Option<bool> {
    if !dir.exists() || dir.join("cancelled").exists() {
        Some(false)
    } else if dir.join("metadata.json").exists() {
        Some(true)
    } else {
        None
    }
}

/// Waits for `external_outcome` to decide. Undecided after the wait counts
/// as not kept: pasting the path of a take that may be gone is worse than
/// pasting nothing, and the take stays in Local recordings either way.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
async fn kept_after_external_stop(dir: &Path) -> bool {
    let deadline = std::time::Instant::now() + EXTERNAL_STOP_WAIT;
    loop {
        if let Some(kept) = external_outcome(dir) {
            return kept;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// ---------- Windows key reading (pure, tested on every platform) ----------

/// Windows virtual-key codes this module reads.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) mod vk {
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const F1: u16 = 0x70;
    pub const F20: u16 = 0x83;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    /// Mouse buttons: left, right, middle, X1, X2 (3 is Cancel).
    pub const MOUSE: [u16; 5] = [0x01, 0x02, 0x04, 0x05, 0x06];
    /// Every keyboard key code: from Backspace to the last OEM code. Mouse
    /// buttons (below 8) are not in it.
    pub const KEYS: std::ops::RangeInclusive<u16> = 0x08..=0xFE;
}

/// The display a point is on, from `(id, x, y, width, height)` rects in the
/// same pixel space as the point. `None` when it is on none of them: the
/// caller refuses to start rather than record another display.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn display_at(displays: &[(u32, f64, f64, u32, u32)], x: i32, y: i32) -> Option<u32> {
    let (x, y) = (f64::from(x), f64::from(y));
    displays
        .iter()
        .find(|(_, left, top, w, h)| {
            x >= *left && y >= *top && x < left + f64::from(*w) && y < top + f64::from(*h)
        })
        .map(|(id, ..)| *id)
}

/// The codes that are the talk key itself on Windows (the generic code
/// Windows also reports, and the sided one), so they are not read as
/// "another key".
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn win_own_keys(key: TalkKey) -> Vec<u16> {
    match key {
        TalkKey::Control => vec![vk::CONTROL, vk::LCONTROL, vk::RCONTROL],
        TalkKey::RightControl => vec![vk::CONTROL, vk::RCONTROL],
        TalkKey::RightShift => vec![vk::SHIFT, vk::RSHIFT],
        TalkKey::Function(n) if (1..=20).contains(&n) => vec![vk::F1 + u16::from(n) - 1],
        _ => Vec::new(),
    }
}

/// One reading of the keys on Windows, given which codes are down
/// (`GetAsyncKeyState`). Any key that is not the talk key (another
/// modifier included, so AltGr's fake left Ctrl or Ctrl+Shift is a
/// shortcut) makes the press a shortcut; for Ctrl, so does a mouse button
/// (Ctrl-click selects, opens links). Once a take with another key is
/// running, Ctrl is free: holding it points (Flare), as on the Mac, and
/// must not cancel the take. Esc is reported on its own.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn win_read_keys(key: TalkKey, in_take: bool, down: impl Fn(u16) -> bool) -> TalkKeys {
    let trigger = match key {
        TalkKey::Control => down(vk::LCONTROL) || down(vk::RCONTROL),
        TalkKey::RightControl => down(vk::RCONTROL),
        TalkKey::RightShift => down(vk::RSHIFT),
        TalkKey::Function(n) if (1..=20).contains(&n) => down(vk::F1 + u16::from(n) - 1),
        _ => false,
    };
    if !trigger && !in_take {
        return TalkKeys::default();
    }
    let mut own = win_own_keys(key);
    if in_take && !matches!(key, TalkKey::Control | TalkKey::RightControl) {
        own.extend([vk::CONTROL, vk::LCONTROL, vk::RCONTROL]);
    }
    let mouse = trigger && vk::MOUSE.iter().any(|code| down(*code));
    let ctrl = matches!(key, TalkKey::Control | TalkKey::RightControl);
    let click = ctrl && mouse;
    let takes_space = space_hands_free(key);
    let other_key = click
        || vk::KEYS
            .filter(|code| *code != vk::ESCAPE && !own.contains(code))
            .filter(|code| !(takes_space && *code == vk::SPACE))
            .any(&down);
    TalkKeys {
        trigger,
        other_key,
        escape: down(vk::ESCAPE),
        space: takes_space && down(vk::SPACE),
        // Right Shift-click extends a selection: a shortcut, as on the Mac.
        click: mouse && !ctrl,
    }
}

/// The talk key a single press stands for on Windows, from the codes held,
/// for Settings → Shortcuts. `Err` names a key that cannot talk there (Alt,
/// the Windows key, left Shift, letters) or a combination.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn win_captured_key(held: &[u16]) -> Option<Result<TalkKey, ()>> {
    let keys: Vec<Result<TalkKey, ()>> = held
        .iter()
        // Windows reports the generic code beside the sided one.
        .filter(|code| ![vk::SHIFT, vk::CONTROL, vk::MENU].contains(code))
        .map(|code| match *code {
            vk::LCONTROL => Ok(TalkKey::Control),
            vk::RCONTROL => Ok(TalkKey::RightControl),
            vk::RSHIFT => Ok(TalkKey::RightShift),
            code @ vk::F1..=vk::F20 => Ok(TalkKey::Function((code - vk::F1 + 1) as u8)),
            _ => Err(()),
        })
        .collect();
    match keys.len() {
        0 => None,
        1 => keys.into_iter().next(),
        _ => Some(Err(())),
    }
}

/// Linux: which keys are down, read from the X server and named by their
/// Windows key codes (`vk`), so the Windows readers work unchanged. Only
/// the core protocol's `QueryKeymap` (a bitmap of the keys held now) and
/// the pointer's button mask are read: no grab, no event stream, nothing
/// typed is ever seen. Keys are named by the keymap's first keysym, read
/// once per connection.
#[cfg(target_os = "linux")]
mod x11_keys {
    use super::vk;
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, Window};
    use x11rb::rust_connection::RustConnection;

    /// Readings closer together than this share one round trip: a poll
    /// reads dozens of codes at once (`vk::KEYS.any(down)`).
    const FRESH: Duration = Duration::from_millis(4);
    /// After the X server could not be reached, wait this long to try again.
    const RETRY: Duration = Duration::from_secs(2);
    /// Any key that is not one of those below: the readers only ask whether
    /// some other key is down, never which.
    const OTHER: u16 = 0x41;
    const LMENU: u16 = 0xA4;
    const RMENU: u16 = 0xA5;
    const LWIN: u16 = 0x5B;
    const RWIN: u16 = 0x5C;
    /// The pointer's button bits (`KeyButMask`): left, middle, right, and
    /// the Windows codes for them.
    const BUTTONS: [(u16, u16); 3] = [(1 << 8, 0x01), (1 << 9, 0x04), (1 << 10, 0x02)];

    pub(super) type Snapshot = [bool; 256];

    struct Reader {
        conn: RustConnection,
        root: Window,
        /// The Windows code of each X keycode; 0 for none.
        codes: [u16; 256],
    }

    #[derive(Default)]
    struct State {
        reader: Option<Reader>,
        failed_at: Option<Instant>,
        read_at: Option<Instant>,
        down: Option<Snapshot>,
    }

    thread_local! {
        /// Per thread: the talk watcher and a Settings capture each keep
        /// their own connection.
        static STATE: RefCell<State> = RefCell::new(State::default());
    }

    /// Whether the key with Windows code `code` is down now. Nothing is down
    /// while the X server cannot be reached.
    pub(super) fn down(code: u16) -> bool {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if state.read_at.is_none_or(|at| at.elapsed() >= FRESH) {
                state.down = state.read();
                state.read_at = Some(Instant::now());
            }
            state
                .down
                .is_some_and(|down| down.get(usize::from(code)).copied().unwrap_or(false))
        })
    }

    impl State {
        fn read(&mut self) -> Option<Snapshot> {
            if self.reader.is_none() {
                if self.failed_at.is_some_and(|at| at.elapsed() < RETRY) {
                    return None;
                }
                match Reader::connect() {
                    Ok(reader) => {
                        self.reader = Some(reader);
                        self.failed_at = None;
                    }
                    Err(error) => {
                        if self.failed_at.is_none() {
                            tracing::warn!("talk keys: X server not reachable: {error:#}");
                        }
                        self.failed_at = Some(Instant::now());
                        return None;
                    }
                }
            }
            match self.reader.as_ref()?.read() {
                Ok(down) => Some(down),
                Err(error) => {
                    tracing::warn!("talk keys: X server read failed: {error:#}");
                    self.reader = None;
                    self.failed_at = Some(Instant::now());
                    None
                }
            }
        }
    }

    impl Reader {
        fn connect() -> anyhow::Result<Self> {
            let (conn, screen) = crate::linux_x11::connect()?;
            let setup = conn.setup();
            let root = setup.roots[screen].root;
            let (min, max) = (setup.min_keycode, setup.max_keycode);
            let mapping = conn
                .get_keyboard_mapping(min, max.saturating_sub(min).saturating_add(1))?
                .reply()?;
            let codes = code_table(min, mapping.keysyms_per_keycode, &mapping.keysyms);
            Ok(Self { conn, root, codes })
        }

        fn read(&self) -> anyhow::Result<Snapshot> {
            let keymap = self.conn.query_keymap()?.reply()?.keys;
            let pointer = self.conn.query_pointer(self.root)?.reply()?;
            Ok(snapshot(&keymap, u16::from(pointer.mask), &self.codes))
        }
    }

    /// The Windows code of each keycode, from `GetKeyboardMapping`'s
    /// keysyms (`per` for each keycode from `min`).
    pub(super) fn code_table(min: u8, per: u8, keysyms: &[u32]) -> [u16; 256] {
        let mut codes = [0u16; 256];
        if per == 0 {
            return codes;
        }
        for (i, syms) in keysyms.chunks(usize::from(per)).enumerate() {
            let keycode = usize::from(min) + i;
            let first = syms.iter().copied().find(|sym| *sym != 0).unwrap_or(0);
            if let (Some(slot), Some(code)) = (codes.get_mut(keycode), vk_for_keysym(first)) {
                *slot = code;
            }
        }
        codes
    }

    /// The keys held, by Windows code, from a `QueryKeymap` bitmap and the
    /// pointer's button mask.
    pub(super) fn snapshot(keymap: &[u8; 32], buttons: u16, codes: &[u16; 256]) -> Snapshot {
        let mut down = [false; 256];
        for (keycode, code) in codes.iter().enumerate() {
            if *code != 0 && keymap[keycode / 8] & (1 << (keycode % 8)) != 0 {
                down[usize::from(*code)] = true;
            }
        }
        for (mask, code) in BUTTONS {
            if buttons & mask != 0 {
                down[usize::from(code)] = true;
            }
        }
        down
    }

    /// The Windows code a keysym stands for here. AltGr
    /// (`ISO_Level3_Shift`) is Right Alt, as on Windows; Meta is Alt.
    pub(super) fn vk_for_keysym(keysym: u32) -> Option<u16> {
        Some(match keysym {
            0 => return None,
            0xffe1 => vk::LSHIFT,
            0xffe2 => vk::RSHIFT,
            0xffe3 => vk::LCONTROL,
            0xffe4 => vk::RCONTROL,
            0xffe7 | 0xffe9 => LMENU,
            0xffe8 | 0xffea | 0xfe03 => RMENU,
            0xffeb => LWIN,
            0xffec => RWIN,
            0xff1b => vk::ESCAPE,
            0x0020 => vk::SPACE,
            // F1 to F20 (XK_F1 is 0xffbe).
            sym @ 0xffbe..=0xffd1 => vk::F1 + (sym - 0xffbe) as u16,
            _ => OTHER,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::super::{win_captured_key, win_read_keys, TalkKey};
        use super::*;

        /// A US keymap's keycodes for the keys used below (evdev numbering).
        const SHIFT_L: u8 = 50;
        const SHIFT_R: u8 = 62;
        const CONTROL_R: u8 = 105;
        const ALT_L: u8 = 64;
        const SUPER_L: u8 = 133;
        const LETTER_A: u8 = 38;
        const F5: u8 = 71;

        fn table() -> [u16; 256] {
            let mut keysyms = vec![0u32; 2 * 248];
            let mut set = |keycode: u8, sym: u32| keysyms[2 * (usize::from(keycode) - 8)] = sym;
            set(SHIFT_L, 0xffe1);
            set(SHIFT_R, 0xffe2);
            set(CONTROL_R, 0xffe4);
            set(ALT_L, 0xffe9);
            set(SUPER_L, 0xffeb);
            set(LETTER_A, 0x61);
            set(F5, 0xffc2);
            code_table(8, 2, &keysyms)
        }

        fn held(keycodes: &[u8], buttons: u16) -> Snapshot {
            let mut keymap = [0u8; 32];
            for keycode in keycodes {
                keymap[usize::from(*keycode) / 8] |= 1 << (keycode % 8);
            }
            snapshot(&keymap, buttons, &table())
        }

        #[test]
        fn keysyms_become_the_windows_codes_the_readers_know() {
            assert_eq!(vk_for_keysym(0xffe2), Some(vk::RSHIFT));
            assert_eq!(vk_for_keysym(0xffe4), Some(vk::RCONTROL));
            assert_eq!(vk_for_keysym(0xffe3), Some(vk::LCONTROL));
            assert_eq!(vk_for_keysym(0xffbe), Some(vk::F1));
            assert_eq!(vk_for_keysym(0xffd1), Some(vk::F20));
            assert_eq!(vk_for_keysym(0xff1b), Some(vk::ESCAPE));
            assert_eq!(vk_for_keysym(0xfe03), Some(RMENU));
            assert_eq!(vk_for_keysym(0x61), Some(OTHER));
            assert_eq!(vk_for_keysym(0), None);
            assert!(vk::KEYS.contains(&OTHER));
        }

        #[test]
        fn right_shift_alone_talks_and_with_a_letter_is_a_shortcut() {
            let alone = held(&[SHIFT_R], 0);
            let keys = win_read_keys(TalkKey::RightShift, false, |c| alone[usize::from(c)]);
            assert!(keys.trigger && !keys.other_key && !keys.escape);
            let typing = held(&[SHIFT_R, LETTER_A], 0);
            let keys = win_read_keys(TalkKey::RightShift, false, |c| typing[usize::from(c)]);
            assert!(keys.trigger && keys.other_key);
            let left = held(&[SHIFT_L], 0);
            let keys = win_read_keys(TalkKey::RightShift, false, |c| left[usize::from(c)]);
            assert!(!keys.trigger);
        }

        #[test]
        fn a_click_with_right_ctrl_is_a_shortcut() {
            let clicking = held(&[CONTROL_R], 1 << 8);
            let keys = win_read_keys(TalkKey::RightControl, false, |c| clicking[usize::from(c)]);
            assert!(keys.trigger && keys.other_key);
        }

        #[test]
        fn settings_captures_linux_keys_and_refuses_alt_and_super() {
            let codes = |keycodes: &[u8]| -> Vec<u16> {
                let down = held(keycodes, 0);
                (0u16..256).filter(|c| down[usize::from(*c)]).collect()
            };
            assert_eq!(
                win_captured_key(&codes(&[CONTROL_R])),
                Some(Ok(TalkKey::RightControl))
            );
            assert_eq!(
                win_captured_key(&codes(&[SHIFT_R])),
                Some(Ok(TalkKey::RightShift))
            );
            assert_eq!(
                win_captured_key(&codes(&[F5])),
                Some(Ok(TalkKey::Function(5)))
            );
            assert_eq!(win_captured_key(&codes(&[ALT_L])), Some(Err(())));
            assert_eq!(win_captured_key(&codes(&[SUPER_L])), Some(Err(())));
            assert_eq!(win_captured_key(&codes(&[LETTER_A])), Some(Err(())));
            assert_eq!(win_captured_key(&codes(&[])), None);
        }
    }
}

/// A dictation sent to "Transcribe with" Clipy cloud or the user's own key,
/// while the model on this computer transcribes the same audio as the
/// fallback. The cloud's words win when they arrive in time; offline, signed
/// out, an error, silence or a slow answer all leave the local words.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
struct CloudDictation {
    task: tauri::async_runtime::JoinHandle<
        Option<(anyhow::Result<clipy_local_stt::Transcript>, Duration)>,
    >,
    cancel: clipy_local_stt::CancelToken,
    /// When the paste stops waiting, counted from the key's release so the
    /// local model's own time is not added to it.
    deadline: tokio::time::Instant,
    wait: Duration,
}

/// How long a dictation waits for the cloud before pasting the local words:
/// a base for the round trip, plus half the dictation's length for the
/// upload and the transcription.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const CLOUD_DICTATION_BASE_WAIT_MS: u64 = 4_000;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const CLOUD_DICTATION_MAX_WAIT_MS: u64 = 30_000;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl CloudDictation {
    /// Starts sending `pcm`, or `None` when the cloud is not chosen.
    fn start(app: &AppHandle, pcm: &[f32]) -> Option<Self> {
        if pcm.is_empty() || !crate::local::recordings_transcribed_elsewhere(app) {
            return None;
        }
        let audio_ms = pcm.len() as u64 * 1000 / u64::from(crate::dictation::PCM_RATE);
        let wait = Duration::from_millis(
            (CLOUD_DICTATION_BASE_WAIT_MS + audio_ms / 2).min(CLOUD_DICTATION_MAX_WAIT_MS),
        );
        let cancel = clipy_local_stt::CancelToken::new();
        let (app, pcm, token) = (app.clone(), pcm.to_vec(), cancel.clone());
        let task = tauri::async_runtime::spawn_blocking(move || {
            let started = std::time::Instant::now();
            crate::local::transcribe_dictation_in_cloud(&app, &pcm, &token)
                .map(|result| (result, started.elapsed()))
        });
        Some(CloudDictation {
            task,
            cancel,
            deadline: tokio::time::Instant::now() + wait,
            wait,
        })
    }

    /// The cloud's words, or `None` to keep the local ones.
    async fn heard(self) -> Option<crate::dictation::ModelHeard> {
        let CloudDictation { task, cancel, deadline, wait } = self;
        let (transcript, took) = match tokio::time::timeout_at(deadline, task).await {
            Err(_) => {
                cancel.cancel();
                tracing::warn!(wait_ms = wait.as_millis() as u64, "cloud dictation too slow, using this computer's words");
                return None;
            }
            Ok(Err(error)) => {
                tracing::warn!("cloud dictation task failed: {error}");
                return None;
            }
            Ok(Ok(None)) => return None,
            Ok(Ok(Some((Err(error), _)))) => {
                tracing::warn!("cloud dictation failed, using this computer's words: {error:#}");
                return None;
            }
            Ok(Ok(Some((Ok(transcript), took)))) => (transcript, took),
        };
        let (segments, _gaps) = crate::local::merge_model_transcript(&[], &transcript);
        // Counts and milliseconds only, never words.
        tracing::info!(
            engine = transcript.engine.as_str(),
            took_ms = took.as_millis() as u64,
            segments = segments.len(),
            "cloud dictation transcript"
        );
        (!segments.is_empty()).then(|| crate::dictation::ModelHeard::Heard {
            segments,
            language: transcript.language.clone(),
        })
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::clipboard_history::PasteTarget;
    use crate::recording::RecordingController;
    use crate::types::{CaptureSourceDto, RecordingMode, RecordingPhase};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    use tauri::Manager;

    const POLL: Duration = Duration::from_millis(15);
    const POLL_OFF: Duration = Duration::from_millis(500);

    static STARTED: AtomicBool = AtomicBool::new(false);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Phase {
        Starting,
        Recording,
        Finishing,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum End {
        Stop,
        Cancel,
        /// A recording started during a dictation.
        Interrupted,
    }

    struct Session {
        kind: TalkKind,
        phase: Phase,
        /// A show take's recording.
        recording_id: Option<String>,
        dir: Option<PathBuf>,
        /// A dictation's microphone capture, and Apple Speech's language.
        capture: Option<crate::dictation::Capture>,
        language: Option<String>,
        target: Option<PasteTarget>,
        /// The app in front when the key was let go (or Esc pressed), for
        /// the paste pop-up's "you switched apps" check. Read at the release
        /// itself, so a dictation that waited for its checks still compares
        /// against where the user was when they let go.
        released_in: Option<Option<PasteTarget>>,
        started: Instant,
        /// Stop or Esc arrived while the capture was still starting.
        pending: Option<End>,
        /// Esc is Clipy's while the take lives: the app in front never sees
        /// it (`esc_swallow.rs`). Removed with the session, after the paste
        /// or the discard, whichever way the take ends.
        esc: crate::esc_swallow::EscSwallow,
        /// The "stops in 30 seconds" notice was shown.
        warned: bool,
        /// Why the take ended, first reason wins (`talk_take_ended`).
        stop_reason: Option<super::StopReason>,
        /// Presses of the talk key that did not end this hands-free take
        /// (`talk_take_ended`).
        ignored_stops: u32,
    }

    static SESSION: parking_lot::Mutex<Option<Session>> = parking_lot::Mutex::new(None);

    pub(super) fn session_active() -> bool {
        SESSION.lock().is_some()
    }

    pub(super) fn session_kind() -> Option<TalkKind> {
        SESSION.lock().as_ref().map(|s| s.kind)
    }

    /// The take runs and nothing has asked it to end yet (`talk::take_live`).
    pub(super) fn session_live() -> bool {
        SESSION
            .lock()
            .as_ref()
            .is_some_and(|s| s.phase != Phase::Finishing && s.pending.is_none())
    }

    /// A press that did not end the running hands-free take: logged and
    /// counted for `talk_take_ended`, so a missed stop leaves a trace.
    fn note_ignored_stop(kind: TalkKind, ignored: IgnoredStop) {
        tracing::info!(?kind, held_ms = ignored.held_ms, chorded = ignored.chorded, "talk stop press ignored");
        if let Some(session) = SESSION.lock().as_mut() {
            session.ignored_stops = session.ignored_stops.saturating_add(1);
        }
    }

    /// Records why the running take is ending; the first reason wins.
    fn note_reason(reason: StopReason) {
        if let Some(session) = SESSION.lock().as_mut() {
            session.stop_reason.get_or_insert(reason);
        }
    }

    /// Esc as the take's filter saw it: a press it swallowed may not show in
    /// the polled key state.
    fn swallowed_escape() -> bool {
        SESSION.lock().as_ref().is_some_and(|s| s.esc.escape())
    }

    /// Ends the session. Flare comes back with it, and the dictation pill
    /// goes, in case it was a dictation.
    fn clear_session(app: &AppHandle) {
        *SESSION.lock() = None;
        crate::talk_practice::over(app);
        super::tip_triggers::take_ended();
        crate::dictation::pill::hide(app);
        // The companion stays when the words started a run.
        crate::act::overlay::take_ended(app);
        crate::commands::FLARE_SUPPRESSED.store(false, Ordering::SeqCst);
        // Normally already resumed in `finish` once the take stopped; this
        // covers a take that failed to start or returned before that.
        crate::media_pause::resume_after_take();
    }

    pub(super) fn init(app: &AppHandle) {
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("clipy-talk".to_string())
            .spawn(move || run(app))
        {
            tracing::warn!("talk key watcher did not start: {err}");
        }
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceKeyState(state_id: u32, key: u16) -> bool;
        fn CGEventSourceFlagsState(state_id: u32) -> u64;
        fn CGEventSourceButtonState(state_id: u32, button: u32) -> bool;
    }

    const FN_FLAG: u64 = 0x0080_0000;
    const KVK_FUNCTION: u16 = 0x3F;
    const KVK_ESCAPE: u16 = 0x35;
    const KVK_SPACE: u16 = 0x31;

    // kCGEventSourceStateCombinedSessionState = 0.
    fn down(code: u16) -> bool {
        unsafe { CGEventSourceKeyState(0, code) }
    }

    fn flags() -> u64 {
        unsafe { CGEventSourceFlagsState(0) }
    }

    fn read_keys(key: TalkKey, in_take: bool) -> TalkKeys {
        let flags = flags();
        let (trigger, chord) = match key {
            TalkKey::Off | TalkKey::Combo(_) => (false, false),
            TalkKey::Fn => (down(KVK_FUNCTION) || flags & FN_FLAG != 0, false),
            TalkKey::Function(_) => (key.keycode().is_some_and(down), false),
            modifier => modifier_keys(modifier, flags).unwrap_or((false, false)),
        };
        if !trigger && !in_take {
            return TalkKeys::default();
        }
        // A mouse button down with the talk key is a modifier-click
        // (Control-click is the Mac's secondary click, Option-click places
        // the cursor or downloads a link), never the talk key on its own.
        // For Control it makes the press a shortcut outright; for the other
        // keys it only marks the press (`TalkKeys::click`), so an
        // Option-click during a hands-free take does not end it.
        // kCGMouseButtonLeft = 0, Right = 1, Center = 2.
        let mouse = trigger && (0..3u32).any(|button| unsafe { CGEventSourceButtonState(0, button) });
        let chord = chord || (key == TalkKey::Control && mouse);
        // Virtual keycodes 54-63 are the modifiers (Command, Shift, Caps Lock,
        // Option, Control, Fn); which modifiers make a shortcut is the
        // talk key's own rule (`modifier_keys`).
        let own = key.keycode();
        let takes_space = space_hands_free(key);
        let other_key = chord
            || (0..128u16)
                .filter(|code| !(54..=63).contains(code) && *code != KVK_ESCAPE && Some(*code) != own)
                .filter(|code| !(takes_space && *code == KVK_SPACE))
                .any(down);
        TalkKeys {
            trigger,
            other_key,
            escape: down(KVK_ESCAPE),
            space: takes_space && down(KVK_SPACE),
            click: mouse && key != TalkKey::Control,
        }
    }

    /// True while Settings records a new talk key, so pressing it there does
    /// not start a take.
    pub(super) static CAPTURING: AtomicBool = AtomicBool::new(false);
    static CAPTURE_CANCEL: AtomicBool = AtomicBool::new(false);

    /// Waits for one key to be pressed and released on its own, and returns
    /// it. `Ok(None)`: Esc, a cancel, or nothing within 15 seconds.
    pub(super) fn capture_key() -> Result<Option<TalkKey>, String> {
        CAPTURE_CANCEL.store(false, Ordering::SeqCst);
        CAPTURING.store(true, Ordering::SeqCst);
        let result = (|| {
            let deadline = Instant::now() + Duration::from_secs(15);
            // Wait for anything still held from the click to be let go.
            let all_up = || flags() & (SHIFT_FLAG | CONTROL_FLAG | OPTION_FLAG | COMMAND_FLAG | FN_FLAG) == 0
                && !(0..128u16).any(down);
            while !all_up() {
                if Instant::now() > deadline {
                    return Ok(None);
                }
                std::thread::sleep(POLL);
            }
            let mut seen: Option<Result<TalkKey, ()>> = None;
            loop {
                if CAPTURE_CANCEL.load(Ordering::SeqCst) || Instant::now() > deadline {
                    return Ok(None);
                }
                if down(KVK_ESCAPE) {
                    return Ok(None);
                }
                let keys: Vec<u16> = (0..128u16)
                    .filter(|code| !(54..=63).contains(code))
                    .filter(|code| down(*code))
                    .collect();
                match captured_key(flags(), down(KVK_FUNCTION), &keys) {
                    Some(now) => {
                        seen = Some(pressed_so_far(seen, now));
                    }
                    None => {
                        if let Some(pressed) = seen {
                            return pressed
                                .map(Some)
                                .map_err(|()| crate::i18n::t("errors.talkKeyUnsupported"));
                        }
                    }
                }
                std::thread::sleep(POLL);
            }
        })();
        CAPTURING.store(false, Ordering::SeqCst);
        result
    }

    pub(super) fn cancel_capture() {
        CAPTURE_CANCEL.store(true, Ordering::SeqCst);
    }

    fn run(app: AppHandle) {
        let clock = Instant::now();
        // One tracker per kind of take, in `listening_keys`' order.
        let kinds = [TalkKind::Show, TalkKind::Dictate, TalkKind::Do];
        let mut trackers = kinds.map(TalkTracker::for_kind);
        let mut keys = [TalkKey::Off; 3];
        let mut key_read_at: Option<Instant> = None;
        let mut spaces: [Option<crate::esc_swallow::EscSwallow>; 3] = [None, None, None];
        loop {
            // The settings change rarely; read them once a second.
            if key_read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                keys = listening_keys(&app);
                key_read_at = Some(Instant::now());
            }
            let all_off = keys.iter().all(|k| *k == TalkKey::Off);
            if (all_off || CAPTURING.load(Ordering::SeqCst)) && SESSION.lock().is_none() {
                crate::do_mode::off();
                trackers = kinds.map(TalkTracker::for_kind);
                spaces = [None, None, None];
                std::thread::sleep(POLL_OFF);
                continue;
            }
            std::thread::sleep(POLL);

            drop_words_on_escape();
            let running = session_kind();
            for i in 0..kinds.len() {
                let kind = kinds[i];
                // While a take runs, only its own key acts; the other is
                // ignored until let go (Control points during a show take).
                if running.is_some_and(|k| k != kind) {
                    // A combination is meant whenever it is pressed: Control+D
                    // with Control as another talk key may start that take
                    // first, and begins its own once that one is thrown away.
                    if !matches!(keys[i], TalkKey::Combo(_)) {
                        trackers[i].hold_off();
                    }
                    spaces[i] = None;
                    continue;
                }
                reconcile(&app, &mut trackers[i]);
                if kind == TalkKind::Do && keys[i] == TalkKey::Off {
                    crate::do_mode::off();
                }
                if kind == TalkKind::Do && do_mode_step(&app, &mut trackers[i]) {
                    break;
                }
                let in_take = session_kind() == Some(kind);
                let now_ms = clock.elapsed().as_millis() as u64;
                let mut read = match keys[i] {
                    TalkKey::Combo(_) => combo::read(i, in_take && down(KVK_ESCAPE)),
                    key => read_keys(key, in_take),
                };
                read.other_key |= combo::others_down(i);
                // Fetch ScreenCaptureKit's content list while the Show key
                // is down, so the take that may follow starts warm.
                if kind == TalkKind::Show && read.trigger && !in_take {
                    crate::capture::macos::warm_shareable_content();
                }
                read.escape |= in_take && swallowed_escape();
                // A Space the filter took may not show in the key state.
                read.space |= space_hands_free(keys[i]) && spaces[i].as_ref().is_some_and(|f| f.pressed());
                let mode = trackers[i].active();
                let action = trackers[i].update(read, now_ms);
                if in_take && super::tip_triggers::became_hands_free(mode, trackers[i].active(), action) {
                    super::tip_triggers::went_hands_free(&app);
                    if kind == TalkKind::Do {
                        crate::do_mode::turn_on();
                        crate::act::overlay::went_hands_free(&app);
                    }
                }
                if let Some(ignored) = trackers[i].take_ignored_stop() {
                    note_ignored_stop(kind, ignored);
                }
                if let Some(reason) = action.and_then(|a| super::StopReason::of_key(a, mode, read.escape)) {
                    note_reason(reason);
                }
                keep_space_filter(
                    &mut spaces[i],
                    space_hands_free(keys[i]) && read.trigger && trackers[i].space_wanted(),
                );
                match action {
                    // During a task: the tap ends Do mode, not the task.
                    // Held, it listens to what the person has to say to it.
                    Some(TalkAction::Start(how))
                        if kind == TalkKind::Do
                            && crate::do_mode::on()
                            && !(how == TalkMode::Hold && crate::act::can_be_told(&app)) =>
                    {
                        crate::do_mode::off();
                        trackers[i].clear_active();
                    }
                    Some(TalkAction::Start(mode)) => {
                        if kind == TalkKind::Do && mode == TalkMode::HandsFree {
                            crate::do_mode::turn_on();
                        } else if kind == TalkKind::Do {
                            // Only a hold during a task comes here in Do mode.
                            crate::do_mode::lend();
                        } else {
                            crate::do_mode::off();
                        }
                        if !try_begin(&app, kind) {
                            crate::do_mode::off();
                            trackers[i].clear_active();
                        } else {
                            tracing::info!(?mode, ?kind, "talk take starting");
                            super::tip_triggers::take_started(&app, kind, mode, keys[0]);
                            for (other, tracker) in trackers.iter_mut().enumerate() {
                                if other != i && !matches!(keys[other], TalkKey::Combo(_)) {
                                    tracker.hold_off();
                                }
                            }
                            break;
                        }
                    }
                    Some(TalkAction::Stop) => {
                        super::tip_triggers::take_stopping();
                        // Tapped to turn Do mode off before anything was said.
                        let unused = kind == TalkKind::Do
                            && mode == Some(TalkMode::HandsFree)
                            && crate::do_mode::nothing_said();
                        // The end of a hold does not end what it was lent by.
                        if kind != TalkKind::Do || mode != Some(TalkMode::Hold) {
                            crate::do_mode::off();
                        }
                        request_end(&app, if unused { End::Cancel } else { End::Stop });
                    }
                    Some(TalkAction::Cancel) => {
                        crate::do_mode::off();
                        request_end(&app, End::Cancel);
                    }
                    None => {}
                }
            }
        }
    }

    /// Esc between the end of a spoken task's take and its start.
    fn drop_words_on_escape() {
        let finishing = SESSION
            .lock()
            .as_ref()
            .is_some_and(|s| s.kind == TalkKind::Do && s.phase == Phase::Finishing);
        if finishing && (down(KVK_ESCAPE) || swallowed_escape()) {
            crate::do_mode::drop_words();
        }
    }

    /// Do mode: ends the take when the person paused, and begins the next
    /// one when the task is done. True when it did something.
    fn do_mode_step(app: &AppHandle, tracker: &mut TalkTracker) -> bool {
        use crate::do_mode::{self, Step};
        if tracker.active() == Some(TalkMode::HandsFree) {
            let elapsed = SESSION
                .lock()
                .as_ref()
                .filter(|s| s.kind == TalkKind::Do && s.phase == Phase::Recording)
                .map(|s| s.started.elapsed());
            let Some(step) = elapsed.and_then(do_mode::step) else {
                return false;
            };
            tracker.clear_active();
            let (reason, how) = match step {
                Step::Run => (StopReason::Paused, End::Stop),
                Step::Quiet => {
                    do_mode::off();
                    super::tip_triggers::do_over(app);
                    (StopReason::Quiet, End::Cancel)
                }
            };
            note_reason(reason);
            request_end(app, how);
            return true;
        }
        if !do_mode::may_listen() || session_kind().is_some() {
            return false;
        }
        if !try_begin(app, TalkKind::Do) {
            do_mode::off();
            return false;
        }
        tracker.resume();
        true
    }

    /// Keeps Space Clipy's while this talk key is held on its own
    /// (`esc_swallow.rs`), so talk key + Space reaches only Clipy; any other
    /// time the filter is gone and Space is the app's.
    fn keep_space_filter(filter: &mut Option<crate::esc_swallow::EscSwallow>, wanted: bool) {
        match (wanted, filter.is_some()) {
            (true, false) => {
                *filter = Some(crate::esc_swallow::EscSwallow::start_key(
                    "talk space",
                    crate::esc_swallow::SwallowKey::Space,
                ));
            }
            (false, true) => *filter = None,
            _ => {}
        }
    }

    /// Keeps the tracker and the session in step with what happened outside
    /// the keys: a take stopped from the controls, a failed start, the time
    /// limit, a recording that started during a dictation.
    fn reconcile(app: &AppHandle, tracker: &mut TalkTracker) {
        let mut stop_now = false;
        let mut external_stop = false;
        let mut interrupted = false;
        let mut warn = None;
        {
            let mut guard = SESSION.lock();
            match guard.as_mut() {
                None => tracker.clear_active(),
                Some(session) if session.phase == Phase::Recording => match session.kind {
                    TalkKind::Show => {
                        let ours = session.recording_id.as_deref();
                        let still = app
                            .state::<RecordingController>()
                            .active_recording_id()
                            .is_some_and(|id| Some(id.as_str()) == ours);
                        if !still {
                            external_stop = true;
                        } else {
                            match limit_step(session.started.elapsed(), session.warned) {
                                LimitStep::Stop => stop_now = true,
                                LimitStep::Warn => {
                                    session.warned = true;
                                    warn = Some(session.kind);
                                }
                                LimitStep::None => {}
                            }
                        }
                    }
                    TalkKind::Dictate | TalkKind::Do => {
                        // A recording (a person's or an agent's) takes the
                        // microphone's words over; the dictation ends with
                        // nothing pasted rather than fight it.
                        if app.state::<RecordingController>().dto().phase != RecordingPhase::Idle {
                            interrupted = true;
                        } else {
                            match limit_step(session.started.elapsed(), session.warned) {
                                LimitStep::Stop => stop_now = true,
                                LimitStep::Warn => {
                                    session.warned = true;
                                    warn = Some(session.kind);
                                }
                                LimitStep::None => {}
                            }
                        }
                    }
                },
                Some(_) => {}
            }
        }
        if let Some(kind) = warn {
            warn_ending(app, kind);
        }
        if interrupted || external_stop || stop_now {
            crate::do_mode::off();
        }
        if interrupted {
            note_reason(StopReason::RecordingStarted);
            tracker.clear_active();
            end(app, End::Interrupted, false);
        } else if external_stop {
            note_reason(StopReason::RecordingControls);
            tracker.clear_active();
            end(app, End::Stop, true);
        } else if stop_now {
            note_reason(StopReason::TimeLimit);
            tracker.clear_active();
            end(app, End::Stop, false);
        }
    }

    fn try_begin(app: &AppHandle, kind: TalkKind) -> bool {
        // Do: a run in progress, or the driver missing. Said now, before the
        // person talks to nothing.
        if kind == TalkKind::Do {
            if let Err(message) = crate::act::ready_to_listen(app) {
                notify(app, &message);
                return false;
            }
        }
        {
            let mut guard = SESSION.lock();
            if guard.is_some() {
                return false;
            }
            let recording = app.state::<RecordingController>();
            if recording.dto().phase != RecordingPhase::Idle {
                return false;
            }
            // An update install holds this gate from its busy check through
            // the relaunch. Holding it while the session is claimed means
            // either the install sees this take, or this take sees the
            // install and does not begin. Never wait: this runs on the key
            // watcher.
            let Ok(_restart_gate) = recording.start_restart_gate().try_lock() else {
                return false;
            };
            // Dictation is started by holding Control, which would otherwise
            // paint Flare over the screen for the whole take.
            crate::commands::FLARE_SUPPRESSED.store(kind.voice_only(), Ordering::SeqCst);
            let target = crate::clipboard_history::frontmost_target();
            // The window it started in, so the paste returns there even
            // after the user clicked elsewhere to show something.
            crate::clipboard_history::remember_talk_window(target);
            *guard = Some(Session {
                kind,
                phase: Phase::Starting,
                recording_id: None,
                dir: None,
                capture: None,
                language: None,
                // Read before anything can take focus.
                target,
                released_in: None,
                started: Instant::now(),
                pending: None,
                esc: crate::esc_swallow::EscSwallow::start("talk take"),
                warned: false,
                stop_reason: None,
                ignored_stops: 0,
            });
        }
        crate::talk_practice::starting(app, kind);
        // First, before the microphone opens, so the key press is answered
        // at once and the chime is not in the take.
        // Not again for each task of Do mode: the companion shows it listens.
        if crate::do_mode::take_begins(kind == TalkKind::Do) {
            cue(app, crate::sound_cue::Cue::Start);
        }
        if pause_media(app) {
            crate::media_pause::pause_for_take();
        }
        if kind == TalkKind::Dictate {
            // At once, before the microphone opens: the key press is the
            // moment the user expects to see it listening.
            crate::dictation::pill::show(app);
        }
        if kind == TalkKind::Do {
            crate::act::overlay::listening(app);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let started = match kind {
                TalkKind::Show => begin(&app).await.map(|(id, dir)| Started::Show(id, dir)),
                TalkKind::Dictate | TalkKind::Do => begin_dictation(&app, kind).await.map(Started::Dictate),
            };
            match started {
                Ok(started) => {
                    let installed = {
                        let mut guard = SESSION.lock();
                        match guard.as_mut() {
                            None => Err(started),
                            Some(session) => Ok(install(session, started)),
                        }
                    };
                    match installed {
                        Ok(Some(how)) => end(&app, how, false),
                        Ok(None) => {}
                        // Cleared meanwhile. A dictation's capture went
                        // with its session (`begin_dictation` aborts one it
                        // could not hand over).
                        Err(_) => {}
                    }
                }
                Err(err) => {
                    tracing::warn!(?kind, "talk take did not start: {err:#}");
                    crate::do_mode::off();
                    let reason = crate::api_error::user_message(&err);
                    let told = crate::talk_practice::failed(&app, reason.clone());
                    clear_session(&app);
                    if told {
                        return;
                    }
                    let key = match kind {
                        TalkKind::Show => "notifications.talkStartFailed",
                        TalkKind::Dictate => "notifications.dictateStartFailed",
                        TalkKind::Do => "notifications.doStartFailed",
                    };
                    notify(
                        &app,
                        &crate::i18n::t_with(key, &[("reason", reason)]),
                    );
                }
            }
        });
        true
    }

    enum Started {
        Show(String, PathBuf),
        /// The capture is already in the session; this is Apple Speech's
        /// language.
        Dictate(Option<String>),
    }

    /// Moves a started take into its session and returns a Stop or Esc that
    /// arrived while it was starting.
    fn install(session: &mut Session, started: Started) -> Option<End> {
        match started {
            Started::Show(recording_id, dir) => {
                session.recording_id = Some(recording_id);
                session.dir = Some(dir);
                session.started = Instant::now();
            }
            // A dictation is timed from the key press: the microphone was
            // already listening while the checks ran. Recognition starts
            // now, fed what was held back, unless Esc already threw it away.
            Started::Dictate(language) => {
                session.language = language;
                if session.pending != Some(End::Cancel) {
                    if let Some(capture) = session.capture.as_ref() {
                        capture.recognize();
                        capture.allow_stream();
                    }
                }
            }
        }
        session.phase = Phase::Recording;
        session.pending.take()
    }

    async fn begin(app: &AppHandle) -> anyhow::Result<(String, PathBuf)> {
        if !crate::local::recordings_transcribed_elsewhere(app) {
            prewarm_model(app);
        }
        crate::local::preflight_new_recording(app).await?;
        let settings = crate::commands::get_recording_settings(app.clone()).unwrap_or_default();
        let mut audio = settings.audio;
        // Your voice is the point; the computer's own audio would only
        // muddy the words.
        audio.include_mic = true;
        audio.include_system_audio = false;
        // It starts on the display under the pointer and moves to the one
        // the user points at (`capture::display_follow`): the pointer is
        // often still on the app the paste goes to when the key goes down.
        let source = Some(CaptureSourceDto::Display {
            id: display_under_pointer(),
        });
        // The resolution picked in the recorder applies here too: a Show
        // take used to ignore it and record the display at full size.
        let video = crate::types::VideoOptionsDto {
            follow_pointer: true,
            max_height: settings.video.max_height,
            ..Default::default()
        };
        let recording_id = app
            .state::<RecordingController>()
            .start(
                app,
                String::new(),
                source,
                Some(audio),
                Some(video),
                None,
                None,
                RecordingMode::Local,
                0,
            )
            .await?;
        let recording_id = recording_id.to_string();
        let dir = crate::local::directory(app, &recording_id)?;
        if let Err(err) = crate::local::mark_talk_take(&dir) {
            tracing::warn!("talk take marker could not be written: {err:#}");
        }
        Ok((recording_id, dir))
    }

    /// Opens the saved microphone and starts listening while the same
    /// account and Speech checks a Local take runs happen alongside (on the
    /// first dictation that check is the Speech Recognition prompt), so no
    /// words are lost to them. The capture goes into the session as soon as
    /// it opens, so a release or Esc during the checks stops the microphone
    /// at once (`request_end`); live recognition waits for the checks
    /// (`install` calls `recognize`). Returns the language Apple Speech
    /// transcribes in (for the English-only filler pass).
    async fn begin_dictation(app: &AppHandle, kind: TalkKind) -> anyhow::Result<Option<String>> {
        prewarm_model(app);
        let check_app = app.clone();
        let checks = tauri::async_runtime::spawn(async move {
            crate::local::preflight_new_recording(&check_app).await
        });
        let settings = crate::commands::get_recording_settings(app.clone()).unwrap_or_default();
        let device = settings.audio.mic_device_id;
        // Clipy cloud streams while the key is held (`cloud_stream`).
        // Never for a task: it is transcribed on this computer only.
        let stream = if kind == TalkKind::Do { None } else { crate::cloud_stream::start(app) };
        // The sound-alike word list loads while the user talks, not at the paste.
        std::thread::spawn(crate::transcription_dictionary::rules::warm_sound_alike);
        // A downloaded model transcribes at each pause while the key is held,
        // so the release only waits for the words after the last pause. Not
        // while Clipy cloud streams: its words come first, and the model
        // runs only as the fallback, after the release.
        let model = crate::transcription_models::chosen_model(app).filter(|_| stream.is_none());
        let capture_app = app.clone();
        let opened = tauri::async_runtime::spawn_blocking(move || {
            let ahead = model.and_then(|model| {
                let words = crate::transcription_dictionary::saved_prompt_words();
                crate::dictation::ahead::Ahead::start(model, words)
                    .map(|ahead| match kind {
                        TalkKind::Do => super::hear_task_ahead(ahead, &capture_app, || {
                            SESSION.lock().as_ref().is_some_and(|s| {
                                s.kind == TalkKind::Do && s.phase == Phase::Recording && s.pending.is_none()
                            })
                        }),
                        _ => ahead,
                    })
                    .map_err(|error| tracing::warn!("dictation transcriber did not start: {error}"))
                    .ok()
            });
            crate::dictation::start(&capture_app, device, ahead, stream)
        })
        .await
        .map_err(|e| anyhow::anyhow!("dictation capture task: {e}"))
        .and_then(|opened| opened);
        let capture = match opened {
            Ok(capture) => capture,
            Err(err) => {
                // The checks may still be showing a prompt; let them finish
                // on their own, there is nothing to start.
                return Err(err);
            }
        };
        let orphan = {
            let mut guard = SESSION.lock();
            match guard.as_mut() {
                Some(session) => {
                    // Let go (or Esc) while the microphone was opening.
                    if session.pending.is_some() {
                        capture.release();
                    }
                    session.capture = Some(capture);
                    None
                }
                None => Some(capture),
            }
        };
        if let Some(capture) = orphan {
            let _ = tauri::async_runtime::spawn_blocking(move || capture.abort()).await;
            return Ok(None);
        }
        let checked = checks
            .await
            .map_err(|e| anyhow::anyhow!("dictation checks task: {e}"))
            .and_then(|checked| checked);
        if let Err(err) = checked {
            let capture = SESSION.lock().as_mut().and_then(|s| s.capture.take());
            if let Some(capture) = capture {
                let _ = tauri::async_runtime::spawn_blocking(move || capture.abort()).await;
            }
            return Err(err);
        }
        // After the checks: Speech is authorized by now.
        Ok(tauri::async_runtime::spawn_blocking(crate::local::apple_speech_locale)
            .await
            .ok()
            .flatten())
    }

    /// The display under the pointer, else the one with the menu bar.
    fn display_under_pointer() -> u32 {
        use crate::capture::macos::{display_at_point, main_display_id};
        crate::cursor_track::current_cursor_position()
            .and_then(|(x, y)| display_at_point(f64::from(x), f64::from(y)))
            .unwrap_or_else(main_display_id)
    }

    fn request_end(app: &AppHandle, how: End) {
        // Read outside the lock: the app the user is in as they let go.
        let frontmost = crate::clipboard_history::frontmost_target();
        {
            let mut guard = SESSION.lock();
            let Some(session) = guard.as_mut() else {
                return;
            };
            if session.phase != Phase::Finishing {
                session.released_in.get_or_insert(frontmost);
            }
            match session.phase {
                Phase::Starting => {
                    session.pending = Some(how);
                    // A dictation's microphone may already be open while the
                    // checks run: stop it now, so nothing said after the
                    // release is pasted and Esc does not leave it listening.
                    if let Some(capture) = session.capture.as_ref() {
                        capture.release();
                    }
                    return;
                }
                Phase::Finishing => return,
                Phase::Recording => {}
            }
        }
        end(app, how, false);
    }

    /// Stops (unless it already stopped elsewhere), then pastes or discards.
    fn end(app: &AppHandle, how: End, already_stopped: bool) {
        // For an end that is not a key release (the time limit, the
        // recording controls), the app in front now stands for it.
        let frontmost = crate::clipboard_history::frontmost_target();
        enum Ending {
            Show(String, PathBuf),
            Dictate(crate::dictation::Capture, Option<String>),
        }
        let ended;
        let (kind, ending, target, released_in, started, end_sound) = {
            let mut guard = SESSION.lock();
            let Some(session) = guard.as_mut() else {
                return;
            };
            if session.phase == Phase::Finishing {
                return;
            }
            session.phase = Phase::Finishing;
            ended = Some(take_ended(
                session.kind,
                session.stop_reason,
                session.started.elapsed(),
                session.ignored_stops,
            ));
            let end_sound = end_cue(
                how == End::Stop,
                how == End::Interrupted,
                !already_stopped && session.started.elapsed() < MIN_TAKE,
            );
            let ending = match session.kind {
                TalkKind::Show => session
                    .recording_id
                    .clone()
                    .zip(session.dir.clone())
                    .map(|(id, dir)| Ending::Show(id, dir)),
                TalkKind::Dictate | TalkKind::Do => session
                    .capture
                    .take()
                    .map(|capture| Ending::Dictate(capture, session.language.clone())),
            };
            match ending {
                Some(ending) => (
                    session.kind,
                    ending,
                    session.target,
                    session.released_in.unwrap_or(frontmost),
                    session.started,
                    end_sound,
                ),
                None => {
                    drop(guard);
                    if let Some(event) = ended {
                        crate::telemetry::send(app, event);
                    }
                    clear_session(app);
                    return;
                }
            }
        };
        if let Some(event) = ended {
            crate::telemetry::send(app, event);
        }
        if how == End::Stop && (already_stopped || started.elapsed() >= MIN_TAKE) {
            crate::talk_practice::working(app);
        }
        // A dictation's Stop plays once its microphone has closed
        // (`cue_waits_for_mic`).
        let stop_cue = end_sound.filter(|_| cue_waits_for_mic(matches!(ending, Ending::Dictate(..)), end_sound));
        if let Some(sound) = end_sound.filter(|_| stop_cue.is_none()) {
            cue(app, sound);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            match ending {
                Ending::Show(recording_id, dir) => {
                    finish(
                        &app,
                        how,
                        already_stopped,
                        &recording_id,
                        &dir,
                        target,
                        released_in,
                        started,
                    )
                    .await
                }
                Ending::Dictate(capture, language) => {
                    finish_dictation(&app, kind, how, capture, language, target, released_in, started, stop_cue)
                        .await
                }
            }
            clear_session(&app);
        });
    }

    async fn finish(
        app: &AppHandle,
        how: End,
        already_stopped: bool,
        recording_id: &str,
        dir: &Path,
        target: Option<PasteTarget>,
        released_in: Option<PasteTarget>,
        started: Instant,
    ) {
        let rec = app.state::<RecordingController>();
        let ours = || {
            rec.active_recording_id()
                .is_some_and(|id| id.as_str() == recording_id)
        };
        let accidental = !already_stopped && started.elapsed() < MIN_TAKE;
        if how != End::Stop || accidental {
            if ours() {
                if let Err(err) = rec.stop(app).await {
                    tracing::warn!("talk take could not be stopped for discard: {err:#}");
                }
            }
            crate::media_pause::resume_after_take();
            if let Err(err) = crate::local::discard(app, dir.to_path_buf()).await {
                tracing::warn!("talk take could not be discarded: {err:#}");
            }
            return;
        }
        if already_stopped {
            // The microphone is already off; give the music back now.
            crate::media_pause::resume_after_take();
            // Stopped from the recording controls: Stop keeps the take,
            // Discard throws it away and must paste nothing.
            if !kept_after_external_stop(dir).await {
                return;
            }
        } else if ours() {
            let stopped = rec.stop(app).await;
            // Resume as soon as the microphone is off, not after the paste,
            // which can wait seconds for words.
            crate::media_pause::resume_after_take();
            if let Err(err) = stopped {
                tracing::warn!("talk take did not stop cleanly: {err:#}");
                let reason = crate::i18n::t("notifications.talkStopFailed");
                if !crate::talk_practice::failed(app, reason.clone()) {
                    notify(app, &reason);
                }
                return;
            }
        }
        crate::media_pause::resume_after_take();
        let words = match wait_for_words(dir, WORDS_WAIT).await {
            Words::Done(words) => words,
            Words::NotReady if super::practice_too_early(app) => {
                return super::discard_practice(app, dir).await;
            }
            // Show pastes the path without the words; the AREC fills in.
            Words::NotReady => None,
        };
        if crate::talk_practice::take(app, words.as_deref()) {
            return super::discard_practice(app, dir).await;
        }
        deliver(app, TalkKind::Show, words.as_deref(), &arec_of(dir), target, released_in).await;
    }

    /// A dictation from the key's release to the paste: stop the
    /// microphone, finish Apple's live words and, when a downloaded model is
    /// chosen, transcribe the audio in memory with it at the same time, then
    /// clean the words and paste them. Nothing touches disk.
    #[allow(clippy::too_many_arguments)]
    async fn finish_dictation(
        app: &AppHandle,
        kind: TalkKind,
        how: End,
        mut capture: crate::dictation::Capture,
        apple_language: Option<String>,
        target: Option<PasteTarget>,
        released_in: Option<PasteTarget>,
        started: Instant,
        stop_cue: Option<crate::sound_cue::Cue>,
    ) {
        use crate::dictation::{ModelHeard, LiveHeard, Outcome};
        let accidental = started.elapsed() < MIN_TAKE;
        if how != End::Stop || accidental {
            crate::dictation::pill::hide(app);
            let _ = tauri::async_runtime::spawn_blocking(move || capture.abort()).await;
            crate::media_pause::resume_after_take();
            if how == End::Interrupted {
                notify(
                    app,
                    &crate::i18n::t(if kind == TalkKind::Do {
                        "notifications.doInterrupted"
                    } else {
                        "notifications.dictateInterrupted"
                    }),
                );
            }
            return;
        }
        let released = Instant::now();
        if kind == TalkKind::Do {
            crate::act::overlay::heard(app);
        } else {
            crate::dictation::pill::working(app);
        }
        if let Some(sound) = stop_cue {
            capture.release();
            wait_until_closed(|| capture.mic_stopped(), STOP_CUE_WAIT).await;
            cue(app, sound);
        }
        // Stopping the capture finalizes its stream.
        let stream = capture.take_stream();
        let (pcm, ahead) = tauri::async_runtime::spawn_blocking(move || capture.stop())
            .await
            .unwrap_or_default();
        crate::media_pause::resume_after_take();
        let audio_ms = pcm.len() as u64 * 1000 / u64::from(crate::dictation::PCM_RATE);

        // A provider with the user's key, which does not stream, sends the
        // whole dictation now.
        // Never for a task: it is transcribed on this computer only.
        let cloud = if stream.is_none() && kind != TalkKind::Do {
            CloudDictation::start(app, &pcm)
        } else {
            None
        };
        // Kept for the batch request if the stream fails.
        let batch_pcm = stream.is_some().then(|| pcm.clone());
        let live = tauri::async_runtime::spawn_blocking(crate::local::live_stt::finish_dictation);
        let mut ahead = ahead;
        // A task said before the key was let go has its words already.
        if kind == TalkKind::Do {
            let (words, unused) = super::task_ready(&pcm, ahead.take()).await;
            ahead = unused;
            if let Some(words) = words {
                tracing::info!(
                    source = "ahead",
                    audio_ms,
                    release_to_words_ms = released.elapsed().as_millis() as u64,
                    "task heard"
                );
                crate::dictation::pill::hide(app);
                crate::act::run_spoken(app, words);
                // The next take opens the live recognizer again.
                let _ = live.await;
                return;
            }
        }
        let model = crate::transcription_models::chosen_model(app).filter(|_| !pcm.is_empty());
        let mut model_run = model.map(|model| {
            // Pieces the model already transcribed during the hold, when it
            // ran with this same model.
            let ahead = ahead.filter(|ahead| ahead.model() == model);
            tauri::async_runtime::spawn_blocking(move || {
                let words = crate::transcription_dictionary::saved_prompt_words();
                let never = std::sync::atomic::AtomicBool::new(false);
                let started = Instant::now();
                let whole = |pcm: &[f32]| crate::transcription_models::transcribe(model, pcm, &never, &words);
                // The pieces count only when every one came back whole; any
                // gap, and the audio is transcribed again in one pass, as it
                // was before pieces existed.
                let result = match ahead {
                    Some(ahead) => ahead.finish(&pcm).or_else(|error| {
                        tracing::warn!("dictation pieces failed, transcribing it whole: {error}");
                        whole(&pcm)
                    }),
                    None => whole(&pcm),
                };
                (result, started.elapsed())
            })
        });
        // A task runs on the model's words as soon as it has all of them.
        // Apple's only fill gaps, and come later.
        if kind == TalkKind::Do {
            if let Some(run) = model_run {
                let (words, done) = super::whole_task(run).await;
                if let Some(words) = words {
                    tracing::info!(
                        source = "model",
                        audio_ms,
                        release_to_words_ms = released.elapsed().as_millis() as u64,
                        "task heard"
                    );
                    crate::dictation::pill::hide(app);
                    crate::act::run_spoken(app, words);
                    let _ = live.await;
                    return;
                }
                model_run = Some(done);
            }
        }
        let live = live.await.ok().flatten().map(|result| LiveHeard {
            segments: result.segments,
            usable: result.usable,
        });
        // A cloud answer pastes at once; the local model keeps running as the
        // fallback and its words are used only when the cloud has none.
        let cloud_heard = match (stream, cloud) {
            (Some(stream), _) => match stream.heard().await {
                crate::cloud_stream::Outcome::Heard(heard) => Some(heard),
                // A slow stream gives way to this Mac's words, when there
                // are any: a downloaded model, or Apple's live words.
                crate::cloud_stream::Outcome::Slow
                    if model.is_some() || live.as_ref().is_some_and(|l| !l.segments.is_empty()) =>
                {
                    None
                }
                // A failed stream (token refused, no socket), or a slow one
                // with nothing local to paste, goes to the batch request
                // with the audio in hand.
                crate::cloud_stream::Outcome::Slow | crate::cloud_stream::Outcome::Failed => match batch_pcm.as_deref() {
                    Some(pcm) => match CloudDictation::start(app, pcm) {
                        Some(cloud) => cloud.heard().await,
                        None => None,
                    },
                    None => None,
                },
            },
            (None, Some(cloud)) => cloud.heard().await,
            (None, None) => None,
        };
        let model_heard = match (cloud_heard, model, model_run) {
            (Some(heard), _, _) => heard,
            (None, Some(model), Some(run)) => match run.await {
                Ok((Ok(transcript), took)) => {
                    tracing::info!(
                        model = model.as_str(),
                        took_ms = took.as_millis() as u64,
                        segments = transcript.segments.len(),
                        "dictation model transcript"
                    );
                    if transcript.segments.is_empty() {
                        ModelHeard::Empty
                    } else {
                        let apple = live.as_ref().map(|l| l.segments.as_slice()).unwrap_or(&[]);
                        let (segments, _gaps) = crate::local::merge_model_transcript(apple, &transcript);
                        ModelHeard::Heard {
                            segments,
                            language: transcript.language.clone(),
                        }
                    }
                }
                Ok((Err(error), _)) => {
                    tracing::warn!(model = model.as_str(), "dictation model failed, using Apple Speech: {error}");
                    ModelHeard::Failed
                }
                Err(error) => {
                    tracing::warn!(model = model.as_str(), "dictation model task failed: {error}");
                    ModelHeard::Failed
                }
            },
            _ => ModelHeard::NotChosen,
        };
        let picked = crate::dictation::pick(model_heard, live, apple_language);
        let mut segments = picked.segments;
        // The same passes every local transcript gets: model noise always,
        // fillers when turned on and the language is English, then the
        // dictionary's saved spellings.
        crate::transcript_cleanup::clean_segments(&mut segments, picked.language.as_deref(), |_| false);
        crate::transcription_dictionary::correct_saved_segments(&mut segments);
        let words = crate::local::segments_words(&segments);
        let outcome = crate::dictation::outcome(words, picked.failed);
        // The chosen dictation style (Formal, Casual...) rewrites the words
        // through Clipy; Default and any failure keep them as heard.
        let outcome = match outcome {
            Outcome::Paste(words) if kind != TalkKind::Do => {
                Outcome::Paste(crate::dictation_style::apply(app, words, picked.language.as_deref()).await)
            }
            other => other,
        };
        // Counts and milliseconds only, never words.
        tracing::info!(
            source = picked.source,
            audio_ms,
            segments = segments.len(),
            release_to_words_ms = released.elapsed().as_millis() as u64,
            pasted = matches!(outcome, Outcome::Paste(_)),
            "dictation finished"
        );
        crate::dictation::pill::hide(app);
        if kind == TalkKind::Do {
            match outcome {
                Outcome::Paste(words) => {
                    crate::act::pointing::heard(&segments);
                    crate::act::run_spoken(app, words);
                }
                _ if crate::do_mode::words_dropped() => {}
                // A cough: Do mode listens once more.
                Outcome::NothingHeard if crate::do_mode::on() => crate::do_mode::heard_no_words(),
                Outcome::NothingHeard => notify(app, &crate::i18n::t("notifications.doNoWords")),
                Outcome::Failed => {
                    crate::do_mode::off();
                    notify(app, &crate::i18n::t("notifications.doFailed"));
                }
            }
            return;
        }
        match outcome {
            Outcome::Paste(words) if crate::talk_practice::take(app, Some(words.as_str())) => {}
            Outcome::NothingHeard if crate::talk_practice::take(app, None) => {}
            Outcome::Failed
                if crate::talk_practice::failed(app, crate::i18n::t("notifications.dictateFailed")) => {}
            Outcome::Paste(words) => {
                deliver(
                    app,
                    TalkKind::Dictate,
                    Some(words.as_str()),
                    Path::new(""),
                    target,
                    released_in,
                )
                .await;
                tracing::info!(
                    release_to_paste_ms = released.elapsed().as_millis() as u64,
                    "dictation pasted"
                );
            }
            Outcome::NothingHeard => notify(app, &crate::i18n::t("notifications.dictateNoWords")),
            Outcome::Failed => notify(app, &crate::i18n::t("notifications.dictateFailed")),
        }
    }

    /// The paste for either kind of take, in one place: compose the text,
    /// keep it in the dictation history, paste it into the app that was
    /// frontmost when the take started (with the Copy pop-up when the paste
    /// may not have landed, `paste_fallback`), and watch that field for
    /// corrections when "Learn from my edits" is on. `released_in` is the
    /// app in front when the key was let go.
    async fn deliver(
        app: &AppHandle,
        kind: TalkKind,
        words: Option<&str>,
        arec: &Path,
        target: Option<PasteTarget>,
        released_in: Option<PasteTarget>,
    ) {
        let Some(text) = compose_paste(kind, words, arec) else {
            notify(
                app,
                &crate::i18n::t(match kind {
                    TalkKind::Show => "notifications.talkNoWords",
                    TalkKind::Dictate | TalkKind::Do => "notifications.dictateNoWords",
                }),
            );
            return;
        };
        // The app the paste went to, which can be the one the key was let
        // go in rather than the one the take started in.
        let (pasted, target) =
            crate::paste_fallback::deliver(app, kind, &text, target, released_in).await;
        super::tip_triggers::pasted(app, kind, pasted);
        if let Some(words) = words.map(str::trim).filter(|w| pasted && !w.is_empty()) {
            // "Learn from my edits": watch the field for corrections to the
            // words (never the path line). Does nothing unless the user
            // turned it on in Settings → Transcription → Dictionary.
            if let Some(PasteTarget::Pid(pid)) =
                target.or_else(crate::clipboard_history::frontmost_target)
            {
                crate::transcription_dictionary::watch_paste(app, pid, &text, words);
            }
        }
    }
}

/// Windows: Show and Dictate, the same session shape and lifecycle as the
/// Mac's, with the keys polled through `GetAsyncKeyState`. A Show take is
/// an ordinary Local take of the display under the pointer (the saved mic
/// forced on, system audio off), transcribed on the PC by the downloaded
/// model or by Clipy, and pasted as words plus the AREC path. A dictation
/// is the microphone only, transcribed by the downloaded model after the
/// release; there is no live recognizer, so the account check simply runs
/// while the microphone listens and must pass before the paste.
/// Windows' talk, also Linux's: only the key reading (`down`) and the
/// display list differ.
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod win {
    #[cfg(target_os = "linux")]
    use super::x11_keys::down;
    use super::*;
    use crate::clipboard_history::PasteTarget;
    use crate::recording::RecordingController;
    use crate::types::{CaptureSourceDto, RecordingMode, RecordingPhase};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    use tauri::Manager;
    #[cfg(target_os = "windows")]
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    const POLL: Duration = Duration::from_millis(15);
    const POLL_OFF: Duration = Duration::from_millis(500);

    static STARTED: AtomicBool = AtomicBool::new(false);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Phase {
        Starting,
        Recording,
        Finishing,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum End {
        Stop,
        Cancel,
        /// A recording started during a dictation.
        Interrupted,
    }

    struct Session {
        kind: TalkKind,
        phase: Phase,
        /// A show take's recording.
        recording_id: Option<String>,
        dir: Option<PathBuf>,
        /// A dictation's microphone capture and the model chosen at the key
        /// press.
        capture: Option<crate::dictation::Capture>,
        model: Option<crate::transcription_models::ChosenModel>,
        target: Option<PasteTarget>,
        released_in: Option<Option<PasteTarget>>,
        started: Instant,
        pending: Option<End>,
        /// Esc is Clipy's while the take lives: the app in front never sees
        /// it (`esc_swallow.rs`). Removed with the session, after the paste
        /// or the discard, whichever way the take ends.
        esc: crate::esc_swallow::EscSwallow,
        /// The "stops in 30 seconds" notice was shown.
        warned: bool,
        /// Why the take ended, first reason wins (`talk_take_ended`).
        stop_reason: Option<super::StopReason>,
        /// Presses of the talk key that did not end this hands-free take
        /// (`talk_take_ended`).
        ignored_stops: u32,
    }

    static SESSION: parking_lot::Mutex<Option<Session>> = parking_lot::Mutex::new(None);

    pub(super) fn session_active() -> bool {
        SESSION.lock().is_some()
    }

    pub(super) fn session_kind() -> Option<TalkKind> {
        SESSION.lock().as_ref().map(|s| s.kind)
    }

    /// The take runs and nothing has asked it to end yet (`talk::take_live`).
    pub(super) fn session_live() -> bool {
        SESSION
            .lock()
            .as_ref()
            .is_some_and(|s| s.phase != Phase::Finishing && s.pending.is_none())
    }

    /// A press that did not end the running hands-free take: logged and
    /// counted for `talk_take_ended`, so a missed stop leaves a trace.
    fn note_ignored_stop(kind: TalkKind, ignored: IgnoredStop) {
        tracing::info!(?kind, held_ms = ignored.held_ms, chorded = ignored.chorded, "talk stop press ignored");
        if let Some(session) = SESSION.lock().as_mut() {
            session.ignored_stops = session.ignored_stops.saturating_add(1);
        }
    }

    /// Records why the running take is ending; the first reason wins.
    fn note_reason(reason: StopReason) {
        if let Some(session) = SESSION.lock().as_mut() {
            session.stop_reason.get_or_insert(reason);
        }
    }

    /// Esc as the take's filter saw it: a press it swallowed may not show in
    /// the polled key state.
    fn swallowed_escape() -> bool {
        SESSION.lock().as_ref().is_some_and(|s| s.esc.escape())
    }

    fn session_phase() -> Option<Phase> {
        SESSION.lock().as_ref().map(|s| s.phase)
    }

    fn clear_session(app: &AppHandle) {
        *SESSION.lock() = None;
        crate::talk_practice::over(app);
        super::tip_triggers::take_ended();
        crate::dictation::pill::hide(app);
        // The companion stays when the words started a run.
        crate::act::overlay::take_ended(app);
        crate::commands::FLARE_SUPPRESSED.store(false, Ordering::SeqCst);
    }

    pub(super) fn init(app: &AppHandle) {
        if STARTED.swap(true, Ordering::SeqCst) {
            return;
        }
        let app = app.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("clipy-talk".to_string())
            .spawn(move || run(app))
        {
            tracing::warn!("talk key watcher did not start: {err}");
        }
    }

    /// Whether a key is down now. The high bit of `GetAsyncKeyState` is the
    /// key's physical state, whichever app has focus.
    #[cfg(target_os = "windows")]
    fn down(code: u16) -> bool {
        // SAFETY: reads the asynchronous key state only.
        unsafe { (GetAsyncKeyState(i32::from(code)) as u16) & 0x8000 != 0 }
    }

    pub(super) static CAPTURING: AtomicBool = AtomicBool::new(false);
    static CAPTURE_CANCEL: AtomicBool = AtomicBool::new(false);

    /// Waits for one key to be pressed and released on its own, and returns
    /// it. `Ok(None)`: Esc, a cancel, or nothing within 15 seconds.
    // `vk::KEYS.any` walks a fresh copy of the range each time, as meant.
    #[allow(const_item_mutation)]
    pub(super) fn capture_key() -> Result<Option<TalkKey>, String> {
        CAPTURE_CANCEL.store(false, Ordering::SeqCst);
        CAPTURING.store(true, Ordering::SeqCst);
        let result = (|| {
            let deadline = Instant::now() + Duration::from_secs(15);
            // Wait for anything still held from the click to be let go.
            while vk::KEYS.any(down) {
                if Instant::now() > deadline {
                    return Ok(None);
                }
                std::thread::sleep(POLL);
            }
            let mut seen: Option<Result<TalkKey, ()>> = None;
            loop {
                if CAPTURE_CANCEL.load(Ordering::SeqCst) || Instant::now() > deadline {
                    return Ok(None);
                }
                if down(vk::ESCAPE) {
                    return Ok(None);
                }
                let held: Vec<u16> = vk::KEYS.filter(|code| down(*code)).collect();
                match win_captured_key(&held) {
                    Some(now) => {
                        seen = Some(pressed_so_far(seen, now));
                    }
                    None => {
                        if let Some(pressed) = seen {
                            return pressed.map(Some).map_err(|()| unsupported_key_message());
                        }
                    }
                }
                std::thread::sleep(POLL);
            }
        })();
        CAPTURING.store(false, Ordering::SeqCst);
        result
    }

    pub(super) fn cancel_capture() {
        CAPTURE_CANCEL.store(true, Ordering::SeqCst);
    }

    fn run(app: AppHandle) {
        let clock = Instant::now();
        // One tracker per kind of take, in `listening_keys`' order.
        let kinds = [TalkKind::Show, TalkKind::Dictate, TalkKind::Do];
        let mut trackers = kinds.map(TalkTracker::for_kind);
        let mut keys = [TalkKey::Off; 3];
        let mut key_read_at: Option<Instant> = None;
        let mut spaces: [Option<crate::esc_swallow::EscSwallow>; 3] = [None, None, None];
        loop {
            if key_read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                keys = listening_keys(&app);
                key_read_at = Some(Instant::now());
            }
            let all_off = keys.iter().all(|k| *k == TalkKey::Off);
            if (all_off || CAPTURING.load(Ordering::SeqCst)) && !session_active() {
                crate::do_mode::off();
                trackers = kinds.map(TalkTracker::for_kind);
                spaces = [None, None, None];
                std::thread::sleep(POLL_OFF);
                continue;
            }
            std::thread::sleep(POLL);
            // While the words are pasted, the keys are not read: the paste
            // itself presses Ctrl, which must not look like a tap of a Ctrl
            // talk key. A key still held then is ignored until let go.
            if session_phase() == Some(Phase::Finishing) {
                drop_words_on_escape();
                for tracker in &mut trackers {
                    tracker.hold_off();
                }
                spaces = [None, None, None];
                continue;
            }
            let running = session_kind();
            for i in 0..kinds.len() {
                let kind = kinds[i];
                // While a take runs, only its own key acts; the other is
                // ignored until let go (Ctrl pointing during a show take).
                if running.is_some_and(|k| k != kind) {
                    // A combination is meant whenever it is pressed: Control+D
                    // with Control as another talk key may start that take
                    // first, and begins its own once that one is thrown away.
                    if !matches!(keys[i], TalkKey::Combo(_)) {
                        trackers[i].hold_off();
                    }
                    spaces[i] = None;
                    continue;
                }
                reconcile(&app, &mut trackers[i]);
                if kind == TalkKind::Do && keys[i] == TalkKey::Off {
                    crate::do_mode::off();
                }
                if kind == TalkKind::Do && do_mode_step(&app, &mut trackers[i]) {
                    break;
                }
                let in_take = session_kind() == Some(kind);
                let now_ms = clock.elapsed().as_millis() as u64;
                let mut read = match keys[i] {
                    TalkKey::Combo(_) => combo::read(i, in_take && down(vk::ESCAPE)),
                    key => win_read_keys(key, in_take, down),
                };
                read.other_key |= combo::others_down(i);
                // A swallowed Esc or Space never reaches `GetAsyncKeyState`.
                read.escape |= in_take && swallowed_escape();
                read.space |= space_hands_free(keys[i]) && spaces[i].as_ref().is_some_and(|f| f.pressed());
                let mode = trackers[i].active();
                let action = trackers[i].update(read, now_ms);
                if in_take && super::tip_triggers::became_hands_free(mode, trackers[i].active(), action) {
                    super::tip_triggers::went_hands_free(&app);
                    if kind == TalkKind::Do {
                        crate::do_mode::turn_on();
                        crate::act::overlay::went_hands_free(&app);
                    }
                }
                if let Some(ignored) = trackers[i].take_ignored_stop() {
                    note_ignored_stop(kind, ignored);
                }
                if let Some(reason) = action.and_then(|a| super::StopReason::of_key(a, mode, read.escape)) {
                    note_reason(reason);
                }
                keep_space_filter(
                    &mut spaces[i],
                    space_hands_free(keys[i]) && read.trigger && trackers[i].space_wanted(),
                );
                match action {
                    // During a task: the tap ends Do mode, not the task.
                    // Held, it listens to what the person has to say to it.
                    Some(TalkAction::Start(how))
                        if kind == TalkKind::Do
                            && crate::do_mode::on()
                            && !(how == TalkMode::Hold && crate::act::can_be_told(&app)) =>
                    {
                        crate::do_mode::off();
                        trackers[i].clear_active();
                    }
                    Some(TalkAction::Start(mode)) => {
                        if kind == TalkKind::Do && mode == TalkMode::HandsFree {
                            crate::do_mode::turn_on();
                        } else if kind == TalkKind::Do {
                            // Only a hold during a task comes here in Do mode.
                            crate::do_mode::lend();
                        } else {
                            crate::do_mode::off();
                        }
                        if try_begin(&app, kind) {
                            tracing::info!(?mode, ?kind, "talk take starting");
                            super::tip_triggers::take_started(&app, kind, mode, keys[0]);
                            for (other, tracker) in trackers.iter_mut().enumerate() {
                                if other != i && !matches!(keys[other], TalkKey::Combo(_)) {
                                    tracker.hold_off();
                                }
                            }
                            break;
                        }
                        crate::do_mode::off();
                        trackers[i].clear_active();
                    }
                    Some(TalkAction::Stop) => {
                        super::tip_triggers::take_stopping();
                        // Tapped to turn Do mode off before anything was said.
                        let unused = kind == TalkKind::Do
                            && mode == Some(TalkMode::HandsFree)
                            && crate::do_mode::nothing_said();
                        // The end of a hold does not end what it was lent by.
                        if kind != TalkKind::Do || mode != Some(TalkMode::Hold) {
                            crate::do_mode::off();
                        }
                        request_end(&app, if unused { End::Cancel } else { End::Stop });
                    }
                    Some(TalkAction::Cancel) => {
                        crate::do_mode::off();
                        request_end(&app, End::Cancel);
                    }
                    None => {}
                }
            }
        }
    }

    /// Esc between the end of a spoken task's take and its start.
    fn drop_words_on_escape() {
        let finishing = SESSION
            .lock()
            .as_ref()
            .is_some_and(|s| s.kind == TalkKind::Do && s.phase == Phase::Finishing);
        if finishing && (down(vk::ESCAPE) || swallowed_escape()) {
            crate::do_mode::drop_words();
        }
    }

    /// Do mode: ends the take when the person paused, and begins the next
    /// one when the task is done. True when it did something.
    fn do_mode_step(app: &AppHandle, tracker: &mut TalkTracker) -> bool {
        use crate::do_mode::{self, Step};
        if tracker.active() == Some(TalkMode::HandsFree) {
            let elapsed = SESSION
                .lock()
                .as_ref()
                .filter(|s| s.kind == TalkKind::Do && s.phase == Phase::Recording)
                .map(|s| s.started.elapsed());
            let Some(step) = elapsed.and_then(do_mode::step) else {
                return false;
            };
            tracker.clear_active();
            let (reason, how) = match step {
                Step::Run => (StopReason::Paused, End::Stop),
                Step::Quiet => {
                    do_mode::off();
                    super::tip_triggers::do_over(app);
                    (StopReason::Quiet, End::Cancel)
                }
            };
            note_reason(reason);
            request_end(app, how);
            return true;
        }
        if !do_mode::may_listen() || session_kind().is_some() {
            return false;
        }
        if !try_begin(app, TalkKind::Do) {
            do_mode::off();
            return false;
        }
        tracker.resume();
        true
    }

    /// Keeps Space Clipy's while this talk key is held on its own
    /// (`esc_swallow.rs`), so talk key + Space reaches only Clipy; any other
    /// time the filter is gone and Space is the app's.
    ///
    /// Not on Linux: an X11 key grab, once Space triggers it, takes the
    /// whole keyboard until Space is let go, so letting go of the talk key
    /// (or typing) before Space would never reach the app in front and
    /// could leave its Ctrl stuck. There Space is only read, and it types.
    fn keep_space_filter(filter: &mut Option<crate::esc_swallow::EscSwallow>, wanted: bool) {
        let wanted = wanted && !cfg!(target_os = "linux");
        match (wanted, filter.is_some()) {
            (true, false) => {
                *filter = Some(crate::esc_swallow::EscSwallow::start_key(
                    "talk space",
                    crate::esc_swallow::SwallowKey::Space,
                ));
            }
            (false, true) => *filter = None,
            _ => {}
        }
    }

    /// Keeps the tracker and the session in step with what happened outside
    /// the keys: a show take stopped from the recording controls, the time
    /// limit, a recording that started during a dictation.
    fn reconcile(app: &AppHandle, tracker: &mut TalkTracker) {
        let mut stop_now = false;
        let mut external_stop = false;
        let mut interrupted = false;
        let mut warn = None;
        {
            let mut guard = SESSION.lock();
            match guard.as_mut() {
                None => tracker.clear_active(),
                Some(session) if session.phase == Phase::Recording => match session.kind {
                    TalkKind::Show => {
                        let ours = session.recording_id.as_deref();
                        let still = app
                            .state::<RecordingController>()
                            .active_recording_id()
                            .is_some_and(|id| Some(id.as_str()) == ours);
                        if !still {
                            external_stop = true;
                        } else {
                            match limit_step(session.started.elapsed(), session.warned) {
                                LimitStep::Stop => stop_now = true,
                                LimitStep::Warn => {
                                    session.warned = true;
                                    warn = Some(session.kind);
                                }
                                LimitStep::None => {}
                            }
                        }
                    }
                    TalkKind::Dictate | TalkKind::Do => {
                        if app.state::<RecordingController>().dto().phase != RecordingPhase::Idle {
                            interrupted = true;
                        } else {
                            match limit_step(session.started.elapsed(), session.warned) {
                                LimitStep::Stop => stop_now = true,
                                LimitStep::Warn => {
                                    session.warned = true;
                                    warn = Some(session.kind);
                                }
                                LimitStep::None => {}
                            }
                        }
                    }
                },
                Some(_) => {}
            }
        }
        if let Some(kind) = warn {
            warn_ending(app, kind);
        }
        if interrupted || external_stop || stop_now {
            crate::do_mode::off();
        }
        if interrupted {
            note_reason(StopReason::RecordingStarted);
            tracker.clear_active();
            end(app, End::Interrupted, false);
        } else if external_stop {
            note_reason(StopReason::RecordingControls);
            tracker.clear_active();
            end(app, End::Stop, true);
        } else if stop_now {
            note_reason(StopReason::TimeLimit);
            tracker.clear_active();
            end(app, End::Stop, false);
        }
    }

    fn try_begin(app: &AppHandle, kind: TalkKind) -> bool {
        // Do: a run in progress, or the driver missing. Said now, before the
        // person talks to nothing.
        if kind == TalkKind::Do {
            if let Err(message) = crate::act::ready_to_listen(app) {
                notify(app, &message);
                return false;
            }
        }
        // Windows and Linux have no built-in engine for dictation: without a
        // downloaded model only a ready cloud choice (Clipy signed in, or a
        // key; a key only on Linux) can turn the audio into words. Show does not need one (Clipy transcribes the
        // take when no model is chosen).
        let model = dictate_model(app);
        if kind == TalkKind::Dictate && model.is_none() && !crate::local::cloud_dictation_ready(app) {
            notify(app, &needs_model_message());
            return false;
        }
        // A task is only ever transcribed on this computer.
        if kind == TalkKind::Do && model.is_none() {
            notify(app, &crate::i18n::t("notifications.doNeedsModel"));
            return false;
        }
        {
            let mut guard = SESSION.lock();
            if guard.is_some() {
                return false;
            }
            let recording = app.state::<RecordingController>();
            if recording.dto().phase != RecordingPhase::Idle {
                return false;
            }
            // An update install holds this gate from its busy check through
            // the relaunch. Holding it while the session is claimed means
            // either the install sees this take, or this take sees the
            // install and does not begin. Never wait: this runs on the key
            // watcher.
            let Ok(_restart_gate) = recording.start_restart_gate().try_lock() else {
                return false;
            };
            // A Ctrl dictate key would otherwise paint Flare.
            crate::commands::FLARE_SUPPRESSED.store(kind.voice_only(), Ordering::SeqCst);
            let target = crate::clipboard_history::frontmost_target();
            // The window it started in, so the paste returns there even
            // after the user clicked elsewhere to show something.
            crate::clipboard_history::remember_talk_window(target);
            *guard = Some(Session {
                kind,
                phase: Phase::Starting,
                recording_id: None,
                dir: None,
                capture: None,
                model,
                // Read before anything can take focus.
                target,
                released_in: None,
                started: Instant::now(),
                pending: None,
                esc: crate::esc_swallow::EscSwallow::start("talk take"),
                warned: false,
                stop_reason: None,
                ignored_stops: 0,
            });
        }
        crate::talk_practice::starting(app, kind);
        // Before the microphone opens: answers the key press at once and
        // keeps the chime out of the take. Not again for each task of Do
        // mode: the companion shows it listens.
        if crate::do_mode::take_begins(kind == TalkKind::Do) {
            cue(app, crate::sound_cue::Cue::Start);
        }
        if kind == TalkKind::Dictate {
            crate::dictation::pill::show(app);
        }
        if kind == TalkKind::Do {
            crate::act::overlay::listening(app);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let started = match kind {
                TalkKind::Show => begin_show(&app).await.map(Some),
                TalkKind::Dictate | TalkKind::Do => begin_dictation(&app, kind).await.map(|()| None),
            };
            match started {
                Ok(show) => {
                    let pending = {
                        let mut guard = SESSION.lock();
                        guard.as_mut().map(|session| {
                            if let Some((id, dir)) = show {
                                session.recording_id = Some(id);
                                session.dir = Some(dir);
                                session.started = Instant::now();
                            }
                            // The account check passed: the Clipy cloud
                            // stream may send what it holds, unless Esc
                            // already threw the dictation away.
                            if session.pending != Some(End::Cancel) {
                                if let Some(capture) = session.capture.as_ref() {
                                    capture.allow_stream();
                                }
                            }
                            session.phase = Phase::Recording;
                            session.pending.take()
                        })
                    };
                    if let Some(Some(how)) = pending {
                        end(&app, how, false);
                    }
                }
                Err(err) => {
                    tracing::warn!(?kind, "talk take did not start: {err:#}");
                    crate::do_mode::off();
                    let reason = crate::api_error::user_message(&err);
                    let told = crate::talk_practice::failed(&app, reason.clone());
                    clear_session(&app);
                    if told {
                        return;
                    }
                    let key = match kind {
                        TalkKind::Show => "notifications.talkStartFailed",
                        TalkKind::Dictate => "notifications.dictateStartFailed",
                        TalkKind::Do => "notifications.doStartFailed",
                    };
                    notify(
                        &app,
                        &crate::i18n::t_with(key, &[("reason", reason)]),
                    );
                }
            }
        });
        true
    }

    /// A Local take of the display under the pointer, the saved mic forced
    /// on and system audio off (it would muddy the words), no countdown.
    async fn begin_show(app: &AppHandle) -> anyhow::Result<(String, PathBuf)> {
        if !crate::local::recordings_transcribed_elsewhere(app) {
            prewarm_model(app);
        }
        crate::local::preflight_new_recording(app).await?;
        let settings = crate::commands::get_recording_settings(app.clone()).unwrap_or_default();
        let mut audio = settings.audio;
        audio.include_mic = true;
        audio.include_system_audio = false;
        let source = Some(CaptureSourceDto::Display {
            id: display_under_pointer().await?,
        });
        let recording_id = app
            .state::<RecordingController>()
            .start(
                app,
                String::new(),
                source,
                Some(audio),
                None,
                None,
                None,
                RecordingMode::Local,
                0,
            )
            .await?;
        let recording_id = recording_id.to_string();
        let dir = crate::local::directory(app, &recording_id)?;
        if let Err(err) = crate::local::mark_talk_take(&dir) {
            tracing::warn!("talk take marker could not be written: {err:#}");
        }
        Ok((recording_id, dir))
    }

    /// The id of the display the pointer is on. The recorder's display list
    /// is refreshed first (`list_sources` updates the ids the recorder
    /// resolves), so a display connected since the picker last opened is
    /// found. Positions and the pointer are both physical pixels. A pointer
    /// on no listed display is an error: recording another display instead
    /// would be a silent wrong capture.
    async fn display_under_pointer() -> anyhow::Result<u32> {
        #[cfg(target_os = "windows")]
        let sources = crate::capture::windows::ScreenCapturer::list_sources().await?;
        // RandR monitor ids, the ones the X11 recorder resolves; root-window
        // pixels, as is the pointer.
        #[cfg(target_os = "linux")]
        let sources = tauri::async_runtime::spawn_blocking(crate::linux_x11::list_sources)
            .await
            .map_err(|e| anyhow::anyhow!("display list task: {e}"))??;
        let displays: Vec<(u32, f64, f64, u32, u32)> = sources
            .displays
            .iter()
            .map(|d| (d.id, d.x, d.y, d.width, d.height))
            .collect();
        let (x, y) = crate::cursor_track::current_cursor_position()
            .ok_or_else(|| anyhow::anyhow!("Clipy could not tell which screen the pointer is on."))?;
        display_at(&displays, x, y)
            .ok_or_else(|| anyhow::anyhow!("Clipy could not tell which screen the pointer is on."))
    }

    /// Opens the saved microphone while the account check runs alongside,
    /// so no words are lost to it. The capture goes into the session as
    /// soon as it opens, so a release or Esc during the check stops the
    /// microphone at once.
    ///
    /// With "Transcribe with" set to Clipy cloud the audio also streams to
    /// it while the key is held (`cloud_stream`), once the check passes.
    /// The model on this PC is then only the fallback: nothing transcribes
    /// during the hold, and a low-end PC (`transcription_models::pc`) does
    /// not even load it unless the stream fails.
    async fn begin_dictation(app: &AppHandle, kind: TalkKind) -> anyhow::Result<()> {
        // Never for a task: it is transcribed on this computer only.
        let stream = if kind == TalkKind::Do { None } else { crate::cloud_stream::start(app) };
        let streaming = stream.is_some();
        if !streaming || !crate::transcription_models::pc::low_end() {
            prewarm_model(app);
        }
        let check_app = app.clone();
        let checks = tauri::async_runtime::spawn(async move {
            crate::local::preflight_new_recording(&check_app).await
        });
        let settings = crate::commands::get_recording_settings(app.clone()).unwrap_or_default();
        let device = settings.audio.mic_device_id;
        let model = SESSION.lock().as_ref().and_then(|session| session.model);
        let capture_app = app.clone();
        let capture = tauri::async_runtime::spawn_blocking(move || {
            let words = crate::transcription_dictionary::saved_prompt_words();
            let ahead = model.filter(|_| !streaming).and_then(|model| {
                crate::dictation::ahead::Ahead::start(model, words)
                    .map(|ahead| match kind {
                        TalkKind::Do => super::hear_task_ahead(ahead, &capture_app, || {
                            SESSION.lock().as_ref().is_some_and(|s| {
                                s.kind == TalkKind::Do && s.phase == Phase::Recording && s.pending.is_none()
                            })
                        }),
                        _ => ahead,
                    })
                    .map_err(|error| tracing::warn!("dictation transcriber did not start: {error}"))
                    .ok()
            });
            crate::dictation::start(&capture_app, device, ahead, stream)
        })
        .await
        .map_err(|e| anyhow::anyhow!("dictation capture task: {e}"))??;
        let orphan = {
            let mut guard = SESSION.lock();
            match guard.as_mut() {
                Some(session) => {
                    if session.pending.is_some() {
                        capture.release();
                    }
                    session.capture = Some(capture);
                    None
                }
                None => Some(capture),
            }
        };
        if let Some(capture) = orphan {
            let _ = tauri::async_runtime::spawn_blocking(move || capture.abort()).await;
            return Ok(());
        }
        let checked = checks
            .await
            .map_err(|e| anyhow::anyhow!("dictation checks task: {e}"))
            .and_then(|checked| checked);
        if let Err(err) = checked {
            let capture = SESSION.lock().as_mut().and_then(|s| s.capture.take());
            if let Some(capture) = capture {
                let _ = tauri::async_runtime::spawn_blocking(move || capture.abort()).await;
            }
            return Err(err);
        }
        Ok(())
    }

    fn request_end(app: &AppHandle, how: End) {
        let frontmost = crate::clipboard_history::frontmost_target();
        {
            let mut guard = SESSION.lock();
            let Some(session) = guard.as_mut() else {
                return;
            };
            if session.phase != Phase::Finishing {
                session.released_in.get_or_insert(frontmost);
            }
            match session.phase {
                Phase::Starting => {
                    session.pending = Some(how);
                    if let Some(capture) = session.capture.as_ref() {
                        capture.release();
                    }
                    return;
                }
                Phase::Finishing => return,
                Phase::Recording => {}
            }
        }
        end(app, how, false);
    }

    /// Stops (unless it already stopped elsewhere), then pastes or discards.
    fn end(app: &AppHandle, how: End, already_stopped: bool) {
        let frontmost = crate::clipboard_history::frontmost_target();
        enum Ending {
            Show(String, PathBuf),
            Dictate(crate::dictation::Capture),
        }
        let ended;
        let (kind, ending, model, target, released_in, started, end_sound) = {
            let mut guard = SESSION.lock();
            let Some(session) = guard.as_mut() else {
                return;
            };
            if session.phase == Phase::Finishing {
                return;
            }
            session.phase = Phase::Finishing;
            ended = Some(take_ended(
                session.kind,
                session.stop_reason,
                session.started.elapsed(),
                session.ignored_stops,
            ));
            let end_sound = end_cue(
                how == End::Stop,
                how == End::Interrupted,
                !already_stopped && session.started.elapsed() < MIN_TAKE,
            );
            let ending = match session.kind {
                TalkKind::Show => session
                    .recording_id
                    .clone()
                    .zip(session.dir.clone())
                    .map(|(id, dir)| Ending::Show(id, dir)),
                TalkKind::Dictate | TalkKind::Do => session.capture.take().map(Ending::Dictate),
            };
            match ending {
                Some(ending) => (
                    session.kind,
                    ending,
                    session.model,
                    session.target,
                    session.released_in.unwrap_or(frontmost),
                    session.started,
                    end_sound,
                ),
                None => {
                    drop(guard);
                    if let Some(event) = ended {
                        crate::telemetry::send(app, event);
                    }
                    clear_session(app);
                    return;
                }
            }
        };
        if let Some(event) = ended {
            crate::telemetry::send(app, event);
        }
        if how == End::Stop && (already_stopped || started.elapsed() >= MIN_TAKE) {
            crate::talk_practice::working(app);
        }
        // A dictation's Stop plays once its microphone has closed
        // (`cue_waits_for_mic`).
        let stop_cue = end_sound.filter(|_| cue_waits_for_mic(matches!(ending, Ending::Dictate(..)), end_sound));
        if let Some(sound) = end_sound.filter(|_| stop_cue.is_none()) {
            cue(app, sound);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            match ending {
                Ending::Show(recording_id, dir) => {
                    finish_show(&app, how, already_stopped, &recording_id, &dir, target, released_in, started)
                        .await
                }
                Ending::Dictate(capture) => {
                    finish_dictation(&app, kind, how, capture, model, target, released_in, started, stop_cue).await
                }
            }
            clear_session(&app);
        });
    }

    #[allow(clippy::too_many_arguments)]
    async fn finish_show(
        app: &AppHandle,
        how: End,
        already_stopped: bool,
        recording_id: &str,
        dir: &Path,
        target: Option<PasteTarget>,
        released_in: Option<PasteTarget>,
        started: Instant,
    ) {
        let rec = app.state::<RecordingController>();
        let ours = || {
            rec.active_recording_id()
                .is_some_and(|id| id.as_str() == recording_id)
        };
        let accidental = !already_stopped && started.elapsed() < MIN_TAKE;
        if how != End::Stop || accidental {
            if ours() {
                if let Err(err) = rec.stop(app).await {
                    tracing::warn!("talk take could not be stopped for discard: {err:#}");
                }
            }
            if let Err(err) = crate::local::discard(app, dir.to_path_buf()).await {
                tracing::warn!("talk take could not be discarded: {err:#}");
            }
            return;
        }
        if already_stopped {
            // Stopped from the recording controls: Stop keeps the take,
            // Discard throws it away and must paste nothing.
            if !kept_after_external_stop(dir).await {
                return;
            }
        } else if ours() {
            if let Err(err) = rec.stop(app).await {
                tracing::warn!("talk take did not stop cleanly: {err:#}");
                let reason = crate::i18n::t("notifications.talkStopFailed");
                if !crate::talk_practice::failed(app, reason.clone()) {
                    notify(app, &reason);
                }
                return;
            }
        }
        // Words come only once the stopped take is transcribed; show that
        // something is happening while the paste waits for them.
        crate::dictation::pill::show(app);
        crate::dictation::pill::working(app);
        let words = match wait_for_words(dir, WORDS_WAIT_AFTER_STOP).await {
            Words::Done(words) => words,
            Words::NotReady if super::practice_too_early(app) => {
                return super::discard_practice(app, dir).await;
            }
            // The path is pasted without the words; the AREC fills in.
            Words::NotReady => None,
        };
        crate::dictation::pill::hide(app);
        if crate::talk_practice::take(app, words.as_deref()) {
            return super::discard_practice(app, dir).await;
        }
        if let Some(text) = compose_paste(TalkKind::Show, words.as_deref(), &arec_of(dir)) {
            deliver(app, TalkKind::Show, &text, target, released_in).await;
        }
    }

    /// Transcribes a dictation's audio with the model on this PC, using the
    /// pieces `ahead` already transcribed during the hold when it ran.
    fn spawn_local(
        model: crate::transcription_models::ChosenModel,
        pcm: Vec<f32>,
        ahead: Option<crate::dictation::ahead::Ahead>,
    ) -> tauri::async_runtime::JoinHandle<(Result<clipy_local_stt::Transcript, String>, Duration)> {
        tauri::async_runtime::spawn_blocking(move || {
            let started = Instant::now();
            let whole = |pcm: &[f32]| {
                let words = crate::transcription_dictionary::saved_prompt_words();
                crate::transcription_models::transcribe(model, pcm, &AtomicBool::new(false), &words)
            };
            let result = crate::dictation::ahead::finish_or_transcribe(
                ahead.filter(|ahead| ahead.model() == model),
                &pcm,
                whole,
            );
            (result, started.elapsed())
        })
    }

    /// From the release to the paste: stop the microphone, take the Clipy
    /// cloud stream's words, or transcribe the audio in memory with the
    /// downloaded model, clean the words and paste them. Nothing touches
    /// disk.
    #[allow(clippy::too_many_arguments)]
    async fn finish_dictation(
        app: &AppHandle,
        kind: TalkKind,
        how: End,
        capture: crate::dictation::Capture,
        model: Option<crate::transcription_models::ChosenModel>,
        target: Option<PasteTarget>,
        released_in: Option<PasteTarget>,
        started: Instant,
        stop_cue: Option<crate::sound_cue::Cue>,
    ) {
        use crate::dictation::{ModelHeard, Outcome};
        let accidental = started.elapsed() < MIN_TAKE;
        if how != End::Stop || accidental {
            crate::dictation::pill::hide(app);
            let _ = tauri::async_runtime::spawn_blocking(move || capture.abort()).await;
            if how == End::Interrupted {
                notify(
                    app,
                    &crate::i18n::t(if kind == TalkKind::Do {
                        "notifications.doInterrupted"
                    } else {
                        "notifications.dictateInterrupted"
                    }),
                );
            }
            return;
        }
        let released = Instant::now();
        if kind == TalkKind::Do {
            crate::act::overlay::heard(app);
        } else {
            crate::dictation::pill::working(app);
        }
        if let Some(sound) = stop_cue {
            capture.release();
            wait_until_closed(|| capture.mic_stopped(), STOP_CUE_WAIT).await;
            cue(app, sound);
        }
        // Stopping the capture finalizes its stream.
        let mut capture = capture;
        let stream = capture.take_stream();
        let crate::dictation::Heard { pcm, ahead } =
            tauri::async_runtime::spawn_blocking(move || capture.stop())
                .await
                .unwrap_or_default();
        let audio_ms = pcm.len() as u64 * 1000 / u64::from(crate::dictation::PCM_RATE);
        // A provider with the user's key, which does not stream, sends the
        // whole dictation now.
        // Never for a task: it is transcribed on this computer only.
        let cloud = if stream.is_none() && kind != TalkKind::Do {
            CloudDictation::start(app, &pcm)
        } else {
            None
        };
        let mut ahead = ahead;
        // A task said before the key was let go has its words already.
        if kind == TalkKind::Do {
            let (words, unused) = super::task_ready(&pcm, ahead.take()).await;
            ahead = unused;
            if let Some(words) = words {
                tracing::info!(
                    source = "ahead",
                    audio_ms,
                    release_to_words_ms = released.elapsed().as_millis() as u64,
                    "task heard"
                );
                crate::dictation::pill::hide(app);
                crate::act::run_spoken(app, words);
                return;
            }
        }
        // The model chosen when the key went down, if it is still installed.
        let model = model
            .filter(|_| !pcm.is_empty())
            .filter(|chosen| dictate_model(app) == Some(*chosen));
        // Without a stream the local model starts now, alongside a batch
        // request, so either can be used without waiting for the other.
        // With one it runs only if the stream has no words: it would cost
        // seconds of the user's CPU for words the stream already has.
        let mut local_run = if stream.is_none() {
            model.map(|model| (model, spawn_local(model, pcm.clone(), ahead)))
        } else {
            None
        };
        // A cloud answer pastes at once; the local words are the fallback.
        let cloud_heard = match (stream, cloud) {
            (Some(stream), _) => match stream.heard().await {
                crate::cloud_stream::Outcome::Heard(heard) => Some(heard),
                // A slow stream gives way to this PC's model.
                crate::cloud_stream::Outcome::Slow if model.is_some() => None,
                // A failed stream (token refused, no socket), or a slow one
                // with no model on this PC, goes to the batch request with
                // the audio in hand. After a failure the model starts now,
                // beside it, as it does without a stream.
                outcome @ (crate::cloud_stream::Outcome::Slow | crate::cloud_stream::Outcome::Failed) => {
                    if matches!(outcome, crate::cloud_stream::Outcome::Failed) {
                        local_run = model.map(|model| (model, spawn_local(model, pcm.clone(), None)));
                    }
                    match CloudDictation::start(app, &pcm) {
                        Some(cloud) => cloud.heard().await,
                        None => None,
                    }
                }
            },
            (None, Some(cloud)) => cloud.heard().await,
            (None, None) => None,
        };
        if cloud_heard.is_none() && local_run.is_none() {
            local_run = model.map(|model| (model, spawn_local(model, pcm.clone(), None)));
        }
        let heard = match (cloud_heard, local_run) {
            (Some(heard), _) => heard,
            (None, None) => ModelHeard::NotChosen,
            (None, Some((model, run))) => {
                match run.await {
                    Ok((Ok(transcript), took)) => {
                        tracing::info!(
                            model = model.as_str(),
                            took_ms = took.as_millis() as u64,
                            segments = transcript.segments.len(),
                            "dictation model transcript"
                        );
                        let (segments, _gaps) = crate::local::merge_model_transcript(&[], &transcript);
                        if segments.is_empty() {
                            ModelHeard::Empty
                        } else {
                            ModelHeard::Heard {
                                segments,
                                language: transcript.language.clone(),
                            }
                        }
                    }
                    Ok((Err(error), _)) => {
                        tracing::warn!(model = model.as_str(), "dictation model failed: {error}");
                        ModelHeard::Failed
                    }
                    Err(error) => {
                        tracing::warn!(model = model.as_str(), "dictation model task failed: {error}");
                        ModelHeard::Failed
                    }
                }
            }
        };
        let picked = crate::dictation::pick(heard, None, None);
        let mut segments = picked.segments;
        crate::transcript_cleanup::clean_segments(&mut segments, picked.language.as_deref(), |_| false);
        crate::transcription_dictionary::correct_saved_segments(&mut segments);
        let words = crate::local::segments_words(&segments);
        let outcome = crate::dictation::outcome(words, picked.failed);
        // The chosen dictation style (Formal, Casual...) rewrites the words
        // through Clipy; Default and any failure keep them as heard.
        let outcome = match outcome {
            Outcome::Paste(words) if kind != TalkKind::Do => {
                Outcome::Paste(crate::dictation_style::apply(app, words, picked.language.as_deref()).await)
            }
            other => other,
        };
        // Counts and milliseconds only, never words.
        tracing::info!(
            source = picked.source,
            audio_ms,
            segments = segments.len(),
            release_to_words_ms = released.elapsed().as_millis() as u64,
            pasted = matches!(outcome, Outcome::Paste(_)),
            "dictation finished"
        );
        crate::dictation::pill::hide(app);
        if kind == TalkKind::Do {
            match outcome {
                Outcome::Paste(words) => {
                    crate::act::pointing::heard(&segments);
                    crate::act::run_spoken(app, words);
                }
                _ if crate::do_mode::words_dropped() => {}
                // A cough: Do mode listens once more.
                Outcome::NothingHeard if crate::do_mode::on() => crate::do_mode::heard_no_words(),
                Outcome::NothingHeard => notify(app, &crate::i18n::t("notifications.doNoWords")),
                Outcome::Failed => {
                    crate::do_mode::off();
                    notify(app, &crate::i18n::t("notifications.doFailed"));
                }
            }
            return;
        }
        match outcome {
            Outcome::Paste(words) if crate::talk_practice::take(app, Some(words.as_str())) => {}
            Outcome::NothingHeard if crate::talk_practice::take(app, None) => {}
            Outcome::Failed
                if crate::talk_practice::failed(app, crate::i18n::t("notifications.dictateFailed")) => {}
            Outcome::Paste(words) => {
                if let Some(text) = compose_paste(TalkKind::Dictate, Some(words.as_str()), Path::new("")) {
                    deliver(app, TalkKind::Dictate, &text, target, released_in).await;
                    tracing::info!(
                        release_to_paste_ms = released.elapsed().as_millis() as u64,
                        "dictation pasted"
                    );
                }
            }
            Outcome::NothingHeard => notify(app, &crate::i18n::t("notifications.dictateNoWords")),
            Outcome::Failed => notify(app, &crate::i18n::t("notifications.dictateFailed")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(trigger: bool) -> TalkKeys {
        TalkKeys {
            trigger,
            ..TalkKeys::default()
        }
    }

    /// Feeds (trigger, at_ms) readings and collects the actions.
    fn run(steps: &[(bool, u64)]) -> Vec<TalkAction> {
        let mut tracker = TalkTracker::default();
        steps
            .iter()
            .filter_map(|&(down, at)| tracker.update(keys(down), at))
            .collect()
    }

    #[test]
    fn the_do_key_is_off_until_picked_and_yields_to_show_and_dictate() {
        let others = (TalkKey::Option, TalkKey::Fn);
        assert_eq!(resolve_do_key(true, None, None, others), TalkKey::Off, "no default key");
        assert_eq!(resolve_do_key(false, Some(TalkKey::Control), None, others), TalkKey::Off, "Do is off");
        assert_eq!(resolve_do_key(true, Some(TalkKey::Control), None, others), TalkKey::Control);
        assert_eq!(resolve_do_key(true, Some(TalkKey::Fn), None, others), TalkKey::Off);
        // Option holds Right Option too.
        assert_eq!(resolve_do_key(true, Some(TalkKey::RightOption), None, others), TalkKey::Off);
        // The beta has one, which gives way like any other.
        let mac = Some(beta_do_key(true));
        assert_eq!(resolve_do_key(true, None, mac, MAC_DEFAULT_KEYS).as_str(), "Ctrl+Shift+KeyD");
        // In the one spelling a combination is stored in, and allowed for Do.
        assert_eq!(TalkKey::parse("Shift+Control+KeyD"), mac);
        assert_eq!(combo::refusal(beta_do_key(true), TalkKind::Do), None);
        // A key that was picked stays.
        assert_eq!(resolve_do_key(true, Some(TalkKey::RightShift), mac, MAC_DEFAULT_KEYS), TalkKey::RightShift);
        assert_eq!(resolve_do_key(false, None, mac, MAC_DEFAULT_KEYS), TalkKey::Off);
        assert_eq!(resolve_do_key(true, Some(TalkKey::Off), mac, MAC_DEFAULT_KEYS), TalkKey::Off, "cleared");
        assert_eq!(resolve_do_key(true, Some(TalkKey::RightCommand), mac, MAC_DEFAULT_KEYS), TalkKey::RightCommand);
        assert_eq!(resolve_do_key(true, None, mac, (beta_do_key(true), TalkKey::Fn)), TalkKey::Off);
        let pc = beta_do_key(false);
        assert_eq!(resolve_do_key(true, None, Some(pc), WINDOWS_DEFAULT_KEYS), TalkKey::Function(9));
        assert!(win_allowed(pc));
    }

    #[test]
    fn only_an_install_that_was_set_up_before_met_the_earlier_do_key() {
        assert_eq!(do_default_met(true), "moved");
        assert_eq!(do_default_met(false), "new");
    }

    #[test]
    fn a_task_waits_while_the_do_key_would_make_its_keys_shortcuts() {
        for key in [beta_do_key(true), TalkKey::RightCommand, TalkKey::parse("Meta+KeyE").unwrap()] {
            assert!(makes_shortcuts(key), "{key:?}");
        }
        for key in [TalkKey::Fn, TalkKey::RightShift, TalkKey::Function(9), TalkKey::Off] {
            assert!(!makes_shortcuts(key), "{key:?}");
        }
    }

    #[test]
    fn the_do_combination_is_tapped_like_a_key() {
        let mut tracker = TalkTracker::for_kind(TalkKind::Do);
        let mut read = |down, at| tracker.update(keys(down), at);
        assert_eq!(read(true, 0), None);
        assert_eq!(read(false, 90), Some(TalkAction::Start(TalkMode::HandsFree)));
        assert_eq!(read(true, 4_000), None);
        assert_eq!(read(false, 4_090), Some(TalkAction::Stop));
    }

    #[test]
    fn the_app_in_front_does_not_get_the_do_f_key() {
        use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
        let f9 = TalkKey::Function(9);
        assert_eq!(combo::kept(2, f9, false), Some(Shortcut::new(None, Code::F9)));
        assert_eq!(combo::kept(2, TalkKey::Function(20), false), Some(Shortcut::new(None, Code::F20)));
        // The Mac, the other kinds and the other single keys as before.
        assert_eq!(combo::kept(2, f9, true), None);
        assert_eq!(combo::kept(0, f9, false), None);
        assert_eq!(combo::kept(2, TalkKey::RightShift, false), None);
        let control_d = TalkKey::parse("Ctrl+KeyD").unwrap();
        for i in 0..3 {
            assert_eq!(
                combo::kept(i, control_d, true),
                Some(Shortcut::new(Some(Modifiers::CONTROL), Code::KeyD))
            );
        }
    }

    #[test]
    fn a_key_another_app_listens_for_is_named() {
        let of = |keys, held, running: &[&std::ffi::CStr], filter| {
            key_clashes(keys, held, |id| running.contains(&id), filter)
                .into_iter()
                .map(|c| (c.kind, c.reason, c.app))
                .collect::<Vec<_>>()
        };
        let free = [false; 3];
        let claude = c"com.anthropic.claudefordesktop";
        let old_mac = [TalkKey::Option, TalkKey::Fn, TalkKey::RightShift];
        assert_eq!(of(old_mac, free, &[claude], false), [("show", "app", Some("Claude"))]);
        assert_eq!(of(old_mac, free, &[], false), [], "Claude is not running");
        let mac = [MAC_DEFAULT_KEYS.0, MAC_DEFAULT_KEYS.1, beta_do_key(true)];
        assert_eq!(of(mac, free, &[claude], false), []);
        // A combination, in the one spelling it is stored in.
        let space = |keys| [TalkKey::Off, TalkKey::Off, TalkKey::parse(keys).unwrap()];
        assert_eq!(of(space("Alt+Space"), free, &[c"com.openai.chat"], false), [("do", "app", Some("ChatGPT"))]);
        for (_, _, theirs) in BACKGROUND_APPS {
            for key in theirs {
                assert_eq!(TalkKey::parse(key).map(TalkKey::as_str), Some(*key));
            }
        }
        // Windows: Right Shift is held to show, and F9 may be another app's.
        let pc = [WINDOWS_DEFAULT_KEYS.0, WINDOWS_DEFAULT_KEYS.1, beta_do_key(false)];
        assert_eq!(of(pc, free, &[], true), [("show", "filter_keys", None)]);
        assert_eq!(of(pc, free, &[], false), [], "its shortcut is turned off");
        assert_eq!(of(pc, [false, false, true], &[], false), [("do", "taken", None)]);
        let tapped = [TalkKey::Off, TalkKey::RightControl, TalkKey::RightShift];
        assert_eq!(of(tapped, free, &[], true), []);
    }

    #[test]
    fn a_hold_starts_after_the_grace_and_release_stops() {
        assert_eq!(
            run(&[
                (true, 0),
                (true, 100),
                (true, HOLD_START_MS),
                (true, 2_000),
                (false, 2_100)
            ]),
            vec![TalkAction::Start(TalkMode::Hold), TalkAction::Stop]
        );
    }

    #[test]
    fn a_short_tap_does_nothing() {
        assert!(run(&[(true, 0), (true, 100), (false, 150)]).is_empty());
    }

    #[test]
    fn a_double_tap_starts_hands_free_and_the_next_tap_stops() {
        assert_eq!(
            run(&[
                (true, 0),
                (false, 120),
                (true, 300),
                // Held past the hold grace: still hands-free, no second start.
                (true, 900),
                (false, 950),
                (false, 5_000),
                (true, 5_100),
                (false, 5_200),
                (false, 6_000),
            ]),
            vec![TalkAction::Start(TalkMode::HandsFree), TalkAction::Stop]
        );
    }

    /// Double-taps into a hands-free take, then feeds one more press held
    /// for `held` ms, and returns that press's action.
    fn stop_press(tracker: &mut TalkTracker, press: TalkKeys, held: u64) -> Option<TalkAction> {
        assert_eq!(tracker.update(keys(true), 0), None);
        assert_eq!(tracker.update(keys(false), 100), None);
        assert_eq!(
            tracker.update(keys(true), 300),
            Some(TalkAction::Start(TalkMode::HandsFree))
        );
        assert_eq!(tracker.update(keys(false), 400), None);
        let mut actions: Vec<TalkAction> = Vec::new();
        actions.extend(tracker.update(press, 5_000));
        actions.extend(tracker.update(press, 5_000 + held / 2));
        actions.extend(tracker.update(keys(false), 5_000 + held));
        assert!(actions.len() <= 1, "{actions:?}");
        actions.pop()
    }

    #[test]
    fn a_dictation_stops_on_a_clean_press_of_any_length() {
        // Flare is off during a dictation, so a long press cannot be pointing.
        for held in [80, 249, 400, 900, 3_000] {
            let mut tracker = TalkTracker::for_kind(TalkKind::Dictate);
            assert_eq!(stop_press(&mut tracker, keys(true), held), Some(TalkAction::Stop), "{held} ms");
            assert_eq!(tracker.active(), None);
            assert_eq!(tracker.take_ignored_stop(), None);
        }
    }

    #[test]
    fn a_show_take_stops_on_a_press_under_400_ms_and_reports_a_longer_one() {
        let mut tracker = TalkTracker::for_kind(TalkKind::Show);
        assert_eq!(stop_press(&mut tracker, keys(true), 350), Some(TalkAction::Stop));
        // Held longer: Control held to point (Flare), so the take goes on,
        // and the ignored press is reported once.
        let mut tracker = TalkTracker::for_kind(TalkKind::Show);
        assert_eq!(stop_press(&mut tracker, keys(true), SHOW_STOP_TAP_MAX_MS), None);
        assert_eq!(tracker.active(), Some(TalkMode::HandsFree));
        assert_eq!(
            tracker.take_ignored_stop(),
            Some(IgnoredStop { held_ms: SHOW_STOP_TAP_MAX_MS, chorded: false })
        );
        assert_eq!(tracker.take_ignored_stop(), None);
    }

    #[test]
    fn a_press_with_another_key_never_stops_and_is_reported() {
        let chord = TalkKeys {
            trigger: true,
            other_key: true,
            ..TalkKeys::default()
        };
        let mut tracker = TalkTracker::for_kind(TalkKind::Dictate);
        assert_eq!(stop_press(&mut tracker, chord, 100), None);
        assert_eq!(tracker.active(), Some(TalkMode::HandsFree));
        assert_eq!(tracker.take_ignored_stop(), Some(IgnoredStop { held_ms: 100, chorded: true }));
    }

    #[test]
    fn holding_off_keeps_the_kind_of_take() {
        let mut tracker = TalkTracker::for_kind(TalkKind::Dictate);
        tracker.hold_off();
        // The key is let go once, then a long stop press still ends the take.
        assert_eq!(tracker.update(keys(false), 0), None);
        let actions: Vec<_> = [(true, 10), (false, 110), (true, 300), (false, 400), (true, 5_000), (false, 6_000)]
            .into_iter()
            .filter_map(|(down, at)| tracker.update(keys(down), at))
            .collect();
        assert_eq!(actions, vec![TalkAction::Start(TalkMode::HandsFree), TalkAction::Stop]);
    }

    #[test]
    fn the_time_limit_warns_once_then_stops_at_ten_minutes() {
        assert_eq!(MAX_TAKE, Duration::from_secs(600));
        let secs = Duration::from_secs;
        assert_eq!(limit_step(secs(300), false), LimitStep::None);
        assert_eq!(limit_step(secs(569), false), LimitStep::None);
        assert_eq!(limit_step(secs(570), false), LimitStep::Warn);
        assert_eq!(limit_step(secs(575), true), LimitStep::None);
        assert_eq!(limit_step(secs(600), true), LimitStep::Stop);
        // A take that never got the warning (the loop was busy) still stops.
        assert_eq!(limit_step(secs(601), false), LimitStep::Stop);
    }

    #[test]
    fn each_key_action_names_why_the_take_ended() {
        let hands_free = Some(TalkMode::HandsFree);
        let hold = Some(TalkMode::Hold);
        assert_eq!(StopReason::of_key(TalkAction::Stop, hands_free, false), Some(StopReason::KeyTapped));
        assert_eq!(StopReason::of_key(TalkAction::Stop, hold, false), Some(StopReason::KeyReleased));
        assert_eq!(StopReason::of_key(TalkAction::Cancel, hands_free, true), Some(StopReason::Escape));
        assert_eq!(StopReason::of_key(TalkAction::Cancel, hold, false), Some(StopReason::Shortcut));
        assert_eq!(StopReason::of_key(TalkAction::Start(TalkMode::Hold), None, false), None);
        assert_eq!(StopReason::TimeLimit.as_str(), "time_limit");
    }

    #[test]
    fn a_modifier_click_does_not_end_hands_free() {
        let click = TalkKeys {
            trigger: true,
            click: true,
            ..TalkKeys::default()
        };
        let mut tracker = TalkTracker::default();
        let mut actions = Vec::new();
        for (reading, at) in [
            (keys(true), 0),
            (keys(false), 100),
            (keys(true), 300),
            (keys(false), 400),
            // Option-click during the hands-free take: a quick press with a
            // mouse button down.
            (keys(true), 5_000),
            (click, 5_050),
            (keys(false), 5_120),
            // A clean tap still ends it.
            (keys(true), 8_000),
            (keys(false), 8_100),
        ] {
            actions.extend(tracker.update(reading, at));
        }
        assert_eq!(actions, vec![TalkAction::Start(TalkMode::HandsFree), TalkAction::Stop]);
        assert_eq!(tracker.active(), None);
    }

    #[test]
    fn a_click_while_holding_keeps_the_hold_and_never_starts_one() {
        let click = TalkKeys {
            trigger: true,
            click: true,
            ..TalkKeys::default()
        };
        // Clicking while a hold already talks does not throw it away.
        let mut tracker = TalkTracker::default();
        assert_eq!(tracker.update(keys(true), 0), None);
        assert_eq!(tracker.update(keys(true), 400), Some(TalkAction::Start(TalkMode::Hold)));
        assert_eq!(tracker.update(click, 900), None);
        assert_eq!(tracker.update(keys(false), 1_500), Some(TalkAction::Stop));
        // An Option-click held past the hold grace is a shortcut, not a take.
        let mut tracker = TalkTracker::default();
        assert_eq!(tracker.update(click, 0), None);
        assert_eq!(tracker.update(keys(true), 600), None);
        assert_eq!(tracker.update(keys(false), 700), None);
    }

    #[test]
    fn a_slow_second_tap_is_not_a_double_tap() {
        assert!(run(&[
            (true, 0),
            (false, 100),
            (true, 100 + DOUBLE_TAP_GAP_MS + 50),
            (false, 600)
        ])
        .is_empty());
    }

    #[test]
    fn a_shortcut_never_starts() {
        let mut tracker = TalkTracker::default();
        assert_eq!(tracker.update(keys(true), 0), None);
        let chord = TalkKeys {
            trigger: true,
            other_key: true,
            escape: false,
            space: false,
            click: false,
        };
        assert_eq!(tracker.update(chord, 50), None);
        assert_eq!(tracker.update(keys(true), 1_000), None);
        assert_eq!(tracker.update(keys(false), 1_100), None);
        // And it does not count as the first half of a double tap.
        assert_eq!(tracker.update(keys(true), 1_200), None);
        assert_eq!(tracker.update(keys(false), 1_250), None);
    }

    #[test]
    fn escape_cancels_and_the_release_does_nothing() {
        let mut tracker = TalkTracker::default();
        tracker.update(keys(true), 0);
        assert_eq!(
            tracker.update(keys(true), HOLD_START_MS),
            Some(TalkAction::Start(TalkMode::Hold))
        );
        let esc = TalkKeys {
            trigger: true,
            other_key: false,
            escape: true,
            space: false,
            click: false,
        };
        assert_eq!(tracker.update(esc, 1_000), Some(TalkAction::Cancel));
        assert_eq!(tracker.update(keys(false), 1_100), None);
        assert_eq!(tracker.active(), None);
    }

    #[test]
    fn escape_while_idle_blocks_hold_and_clears_double_tap() {
        let mut tracker = TalkTracker::default();
        let trigger_with_esc = TalkKeys {
            trigger: true,
            other_key: false,
            escape: true,
            space: false,
            click: false,
        };
        assert_eq!(tracker.update(trigger_with_esc, 0), None);
        assert_eq!(tracker.update(keys(true), HOLD_START_MS + 50), None);
        assert_eq!(tracker.active(), None);
        assert_eq!(tracker.update(keys(false), HOLD_START_MS + 100), None);

        // Quick trigger+Esc tap must not arm a double-tap either.
        assert_eq!(tracker.update(trigger_with_esc, 1_000), None);
        assert_eq!(tracker.update(keys(false), 1_050), None);
        assert_eq!(tracker.update(keys(true), 1_200), None);
        assert_eq!(tracker.active(), None);
    }

    #[test]
    fn escape_between_taps_clears_pending_double_tap() {
        let mut tracker = TalkTracker::default();
        assert_eq!(tracker.update(keys(true), 0), None);
        assert_eq!(tracker.update(keys(false), 100), None);
        assert_eq!(
            tracker.update(
                TalkKeys {
                    trigger: false,
                    other_key: false,
                    escape: true,
                    space: false,
                    click: false,
                },
                150
            ),
            None
        );
        assert_eq!(tracker.update(keys(true), 250), None);
        assert_eq!(tracker.active(), None);
    }

    #[test]
    fn trigger_and_escape_same_poll_cancels_hands_free_without_restarting() {
        let mut tracker = TalkTracker::default();
        assert_eq!(tracker.update(keys(true), 0), None);
        assert_eq!(tracker.update(keys(false), 100), None);
        assert_eq!(
            tracker.update(keys(true), 200),
            Some(TalkAction::Start(TalkMode::HandsFree))
        );
        assert_eq!(tracker.update(keys(false), 250), None);

        // Esc and trigger land on the same poll; Esc lifts while trigger is still held.
        let both = TalkKeys {
            trigger: true,
            other_key: false,
            escape: true,
            space: false,
            click: false,
        };
        assert_eq!(tracker.update(both, 1_000), Some(TalkAction::Cancel));
        assert_eq!(tracker.update(keys(true), 1_000 + HOLD_START_MS + 50), None);
        assert_eq!(tracker.active(), None);
        assert_eq!(tracker.update(keys(false), 1_400), None);
        // Clean next tap does not read as a double-tap.
        assert_eq!(tracker.update(keys(true), 1_500), None);
        assert_eq!(tracker.active(), None);
    }

    #[test]
    fn a_take_ended_elsewhere_ignores_the_held_key() {
        let mut tracker = TalkTracker::default();
        tracker.update(keys(true), 0);
        tracker.update(keys(true), HOLD_START_MS);
        tracker.clear_active();
        assert_eq!(tracker.update(keys(true), 2_000), None);
        assert_eq!(tracker.update(keys(false), 2_100), None);
    }

    #[test]
    fn show_pastes_the_words_then_the_path_and_dictate_only_the_words() {
        let arec = Path::new("/r/recording.arec");
        assert_eq!(
            compose_paste(TalkKind::Show, Some("  make this blue "), arec).unwrap(),
            "make this blue\n\nClipy recording: /r/recording.arec"
        );
        assert_eq!(
            compose_paste(TalkKind::Show, None, arec).unwrap(),
            "Clipy recording: /r/recording.arec"
        );
        assert_eq!(compose_paste(TalkKind::Dictate, Some(" hi "), arec).unwrap(), "hi");
        assert_eq!(compose_paste(TalkKind::Dictate, Some("  "), arec), None);
        assert_eq!(compose_paste(TalkKind::Dictate, None, arec), None);
    }

    #[test]
    fn windows_shows_with_right_shift_and_dictates_with_right_ctrl() {
        let defaults = (TalkKey::RightShift, TalkKey::RightControl);
        assert_eq!(windows_keys(None, None), defaults);
        assert_eq!(
            windows_keys(None, Some(TalkKey::Function(9))),
            (TalkKey::RightShift, TalkKey::Function(9))
        );
        // Mac keys in the settings read as the Windows defaults.
        assert_eq!(windows_keys(Some(TalkKey::Option), Some(TalkKey::Control)), (TalkKey::RightShift, TalkKey::Control));
        assert_eq!(windows_keys(Some(TalkKey::Fn), Some(TalkKey::Fn)), defaults);
        assert_eq!(
            windows_keys(Some(TalkKey::Off), Some(TalkKey::Off)),
            (TalkKey::Off, TalkKey::Off)
        );
        // Ctrl to show takes the dictate key's Right Ctrl: dictation steps aside.
        assert_eq!(
            windows_keys(Some(TalkKey::Control), None),
            (TalkKey::Control, TalkKey::Off)
        );
    }

    #[test]
    fn windows_allows_ctrl_right_ctrl_right_shift_and_function_keys_only() {
        for key in [
            TalkKey::Off,
            TalkKey::Control,
            TalkKey::RightControl,
            TalkKey::RightShift,
            TalkKey::Function(1),
            TalkKey::Function(20),
        ] {
            assert!(win_allowed(key), "{key:?}");
        }
        for key in [TalkKey::Option, TalkKey::RightOption, TalkKey::Fn] {
            assert!(!win_allowed(key), "{key:?}");
        }
        assert_eq!(TalkKey::parse("right_control"), Some(TalkKey::RightControl));
        assert_eq!(TalkKey::RightControl.as_str(), "right_control");
        assert!(TalkKey::Control.overlaps(TalkKey::RightControl));
        assert!(TalkKey::RightControl.overlaps(TalkKey::Control));
        assert!(!TalkKey::RightControl.overlaps(TalkKey::RightShift));
    }

    fn held(codes: &'static [u16]) -> impl Fn(u16) -> bool {
        move |code| codes.contains(&code)
    }

    fn reading(trigger: bool, space: bool) -> TalkKeys {
        TalkKeys {
            trigger,
            space,
            ..TalkKeys::default()
        }
    }

    #[test]
    fn key_and_space_start_hands_free_and_again_stop_it() {
        let mut tracker = TalkTracker::default();
        assert_eq!(tracker.update(reading(true, false), 0), None);
        assert!(tracker.space_wanted(), "Space is Clipy's while the key is held alone");
        assert_eq!(
            tracker.update(reading(true, true), 60),
            Some(TalkAction::Start(TalkMode::HandsFree))
        );
        // Space held across polls counts once.
        assert_eq!(tracker.update(reading(true, true), 80), None);
        assert_eq!(tracker.update(reading(true, false), 100), None);
        // Letting the key go keeps it running.
        assert_eq!(tracker.update(reading(false, false), 150), None);
        assert_eq!(tracker.active(), Some(TalkMode::HandsFree));
        assert!(!tracker.space_wanted(), "Space is the app's again");
        // Key + Space again ends it, once the key is let go: a paste while
        // the talk key is down would carry it (Ctrl+Shift+V).
        assert_eq!(tracker.update(reading(true, false), 5_000), None);
        assert_eq!(tracker.update(reading(true, true), 5_080), None);
        assert_eq!(tracker.update(reading(true, false), 5_150), None, "held: not yet");
        assert_eq!(tracker.update(reading(false, false), 6_500), Some(TalkAction::Stop));
        assert_eq!(tracker.active(), None);
        assert_eq!(tracker.update(reading(false, false), 6_600), None);
    }

    #[test]
    fn escape_after_key_and_space_still_throws_the_take_away() {
        let mut tracker = TalkTracker::default();
        tracker.update(reading(true, false), 0);
        tracker.update(reading(true, true), 50);
        tracker.update(reading(false, false), 100);
        tracker.update(reading(true, false), 3_000);
        assert_eq!(tracker.update(reading(true, true), 3_050), None);
        let escape = TalkKeys {
            trigger: true,
            escape: true,
            ..TalkKeys::default()
        };
        assert_eq!(tracker.update(escape, 3_100), Some(TalkAction::Cancel));
        assert_eq!(tracker.update(reading(false, false), 3_200), None, "no stop after the cancel");
        assert_eq!(tracker.active(), None);
    }

    #[test]
    fn space_during_a_hold_keeps_it_going_hands_free() {
        let mut tracker = TalkTracker::default();
        tracker.update(reading(true, false), 0);
        assert_eq!(
            tracker.update(reading(true, false), HOLD_START_MS),
            Some(TalkAction::Start(TalkMode::Hold))
        );
        // Space is not "another key": the hold is not thrown away.
        assert_eq!(tracker.update(reading(true, true), 1_000), None);
        assert_eq!(tracker.update(reading(false, false), 1_200), None, "release does not stop it");
        assert_eq!(tracker.active(), Some(TalkMode::HandsFree));
        // A clean tap still ends hands-free.
        tracker.update(reading(true, false), 4_000);
        assert_eq!(tracker.update(reading(false, false), 4_100), Some(TalkAction::Stop));
    }

    #[test]
    fn key_and_space_stop_a_double_tap_hands_free_take() {
        let mut tracker = TalkTracker::default();
        tracker.update(reading(true, false), 0);
        tracker.update(reading(false, false), 100);
        assert_eq!(
            tracker.update(reading(true, false), 300),
            Some(TalkAction::Start(TalkMode::HandsFree))
        );
        tracker.update(reading(false, false), 350);
        tracker.update(reading(true, false), 3_000);
        assert_eq!(tracker.update(reading(true, true), 3_050), None);
        assert_eq!(tracker.update(reading(false, false), 3_400), Some(TalkAction::Stop));
    }

    #[test]
    fn space_already_down_or_after_another_key_is_typing() {
        // A space, then the key (Shift after a space): never hands-free.
        let mut tracker = TalkTracker::default();
        tracker.update(reading(false, true), 0);
        assert_eq!(tracker.update(reading(true, true), 20), None);
        assert!(!tracker.space_wanted());
        assert_eq!(tracker.update(reading(true, false), 40), None);
        assert_eq!(tracker.update(reading(true, true), 60), None);
        assert_eq!(tracker.update(reading(true, true), 2_000), None, "no hold either");
        // Key + a letter, then Space: a shortcut, not hands-free.
        let mut tracker = TalkTracker::default();
        tracker.update(reading(true, false), 0);
        let letter = TalkKeys {
            trigger: true,
            other_key: true,
            ..TalkKeys::default()
        };
        tracker.update(letter, 30);
        assert!(!tracker.space_wanted());
        assert_eq!(tracker.update(reading(true, true), 60), None);
        assert_eq!(tracker.active(), None);
    }

    #[test]
    fn ctrl_keeps_ctrl_space_and_the_other_keys_take_space() {
        assert!(!space_hands_free(TalkKey::Control));
        assert!(!space_hands_free(TalkKey::RightCommand), "Spotlight");
        assert!(!space_hands_free(TalkKey::Off));
        for key in [
            TalkKey::RightControl,
            TalkKey::RightShift,
            TalkKey::Option,
            TalkKey::RightOption,
            TalkKey::Fn,
            TalkKey::Function(9),
        ] {
            assert!(space_hands_free(key), "{key:?}");
        }
        // Ctrl + Space stays a shortcut on Windows.
        let ctrl_space = win_read_keys(TalkKey::Control, false, held(&[vk::CONTROL, vk::LCONTROL, vk::SPACE]));
        assert!(ctrl_space.other_key && !ctrl_space.space);
        // Right Ctrl + Space and Right Shift + Space are hands-free.
        let right_ctrl_space =
            win_read_keys(TalkKey::RightControl, false, held(&[vk::CONTROL, vk::RCONTROL, vk::SPACE]));
        assert!(right_ctrl_space.space && !right_ctrl_space.other_key);
        let right_shift_space =
            win_read_keys(TalkKey::RightShift, false, held(&[vk::SHIFT, vk::RSHIFT, vk::SPACE]));
        assert!(right_shift_space.space && !right_shift_space.other_key);
    }

    #[test]
    fn windows_right_ctrl_alone_is_the_trigger() {
        let reading = win_read_keys(TalkKey::RightControl, false, held(&[vk::CONTROL, vk::RCONTROL]));
        assert_eq!(
            reading,
            TalkKeys {
                trigger: true,
                other_key: false,
                escape: false,
                space: false,
                click: false,
            }
        );
        // Left Ctrl is not Right Ctrl.
        assert_eq!(
            win_read_keys(TalkKey::RightControl, false, held(&[vk::CONTROL, vk::LCONTROL])),
            TalkKeys::default()
        );
    }

    #[test]
    fn windows_any_other_key_or_ctrl_click_makes_a_shortcut() {
        // Ctrl+C.
        let copy = win_read_keys(TalkKey::Control, false, held(&[vk::CONTROL, vk::LCONTROL, 0x43]));
        assert!(copy.trigger && copy.other_key);
        // AltGr: a fake left Ctrl plus right Alt.
        let altgr = win_read_keys(
            TalkKey::Control,
            false,
            held(&[vk::CONTROL, vk::LCONTROL, vk::MENU, 0xA5]),
        );
        assert!(altgr.trigger && altgr.other_key);
        // Both Ctrl keys with a Right Ctrl talk key: the left one is another key.
        let both = win_read_keys(
            TalkKey::RightControl,
            false,
            held(&[vk::CONTROL, vk::LCONTROL, vk::RCONTROL]),
        );
        assert!(both.trigger && both.other_key);
        // Ctrl-click.
        let click = win_read_keys(TalkKey::Control, false, held(&[vk::CONTROL, vk::RCONTROL, 0x01]));
        assert!(click.trigger && click.other_key);
        // A click without Ctrl held means nothing to a Right Shift key.
        let shift_click = win_read_keys(TalkKey::RightShift, true, held(&[vk::SHIFT, vk::RSHIFT, 0x01]));
        assert!(shift_click.trigger && !shift_click.other_key);
    }

    #[test]
    fn windows_ctrl_points_during_a_show_take_but_is_a_shortcut_before_it() {
        // Right Shift held to show, then Ctrl held to point with Flare.
        let pointing = win_read_keys(
            TalkKey::RightShift,
            true,
            held(&[vk::SHIFT, vk::RSHIFT, vk::CONTROL, vk::LCONTROL]),
        );
        assert!(pointing.trigger && !pointing.other_key);
        // A letter during the take still cancels it.
        let typed = win_read_keys(
            TalkKey::RightShift,
            true,
            held(&[vk::SHIFT, vk::RSHIFT, vk::CONTROL, vk::LCONTROL, 0x43]),
        );
        assert!(typed.other_key);
        // Before a take starts, Right Shift with Ctrl is a shortcut.
        let shortcut = win_read_keys(
            TalkKey::RightShift,
            false,
            held(&[vk::SHIFT, vk::RSHIFT, vk::CONTROL, vk::RCONTROL]),
        );
        assert!(shortcut.trigger && shortcut.other_key);
    }

    #[test]
    fn the_show_display_is_the_one_under_the_pointer_or_none() {
        // A primary display and one to its left, at a negative origin.
        let displays = [(0, 0.0, 0.0, 1920, 1080), (3, -2560.0, 0.0, 2560, 1440)];
        assert_eq!(display_at(&displays, 100, 100), Some(0));
        assert_eq!(display_at(&displays, -10, 1200), Some(3));
        // Right and bottom edges belong to the next pixel, not this display.
        assert_eq!(display_at(&displays, 1920, 10), None);
        assert_eq!(display_at(&displays, 10, 1080), None);
        assert_eq!(display_at(&[], 0, 0), None);
    }

    #[test]
    fn windows_escape_is_reported_during_a_take() {
        let esc = win_read_keys(TalkKey::RightControl, true, held(&[vk::ESCAPE]));
        assert!(!esc.trigger && esc.escape && !esc.other_key);
        // Outside a take nothing is read until the key goes down.
        assert_eq!(
            win_read_keys(TalkKey::RightControl, false, held(&[vk::ESCAPE])),
            TalkKeys::default()
        );
        let f9 = win_read_keys(TalkKey::Function(9), false, held(&[0x78]));
        assert!(f9.trigger && !f9.other_key);
    }

    #[test]
    fn windows_settings_capture_names_one_key_and_refuses_the_rest() {
        assert_eq!(win_captured_key(&[]), None);
        assert_eq!(win_captured_key(&[vk::CONTROL, vk::RCONTROL]), Some(Ok(TalkKey::RightControl)));
        assert_eq!(win_captured_key(&[vk::CONTROL, vk::LCONTROL]), Some(Ok(TalkKey::Control)));
        assert_eq!(win_captured_key(&[vk::SHIFT, vk::RSHIFT]), Some(Ok(TalkKey::RightShift)));
        assert_eq!(win_captured_key(&[0x70]), Some(Ok(TalkKey::Function(1))));
        assert_eq!(win_captured_key(&[vk::F20]), Some(Ok(TalkKey::Function(20))));
        // F21 and up, left Shift, Alt, the Windows key, a letter, a combination.
        for held in [
            &[0x84u16][..],
            &[vk::SHIFT, vk::LSHIFT],
            &[vk::MENU, 0xA4],
            &[0x5B],
            &[0x41],
            &[vk::CONTROL, vk::RCONTROL, vk::RSHIFT, vk::SHIFT],
        ] {
            assert_eq!(win_captured_key(held), Some(Err(())), "{held:?}");
        }
    }

    #[test]
    fn right_option_shows_and_fn_dictates_by_default() {
        assert_eq!(
            resolve_keys_from(None, None, MAC_DEFAULT_KEYS),
            (TalkKey::RightOption, TalkKey::Fn)
        );
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        assert_eq!(resolve_keys(None, None), (TalkKey::RightOption, TalkKey::Fn));
        #[cfg(target_os = "linux")]
        assert_eq!(resolve_keys(None, None), LINUX_DEFAULT_KEYS);
        // Someone who made Fn their show key keeps it; dictation steps aside.
        assert_eq!(
            resolve_keys_from(Some(TalkKey::Fn), None, MAC_DEFAULT_KEYS),
            (TalkKey::Fn, TalkKey::Off)
        );
        assert_eq!(
            resolve_keys(Some(TalkKey::Fn), Some(TalkKey::Fn)),
            (TalkKey::Fn, TalkKey::Off)
        );
        assert_eq!(
            resolve_keys(Some(TalkKey::Off), Some(TalkKey::Off)),
            (TalkKey::Off, TalkKey::Off)
        );
        assert_eq!(
            resolve_keys(Some(TalkKey::RightOption), Some(TalkKey::Fn)),
            (TalkKey::RightOption, TalkKey::Fn)
        );
    }

    #[test]
    fn linux_reads_no_keys_until_the_user_picks_one() {
        assert_eq!(linux_keys(None, None), (TalkKey::Off, TalkKey::Off));
        assert_eq!(
            linux_keys(Some(TalkKey::RightShift), None),
            (TalkKey::RightShift, TalkKey::Off)
        );
        assert_eq!(
            linux_keys(Some(TalkKey::RightShift), Some(TalkKey::RightControl)),
            LINUX_DEFAULT_KEYS
        );
        // Mac keys copied over from another computer read as Off, not as
        // a key nobody chose here.
        assert_eq!(
            linux_keys(Some(TalkKey::Option), Some(TalkKey::Fn)),
            (TalkKey::Off, TalkKey::Off)
        );
        assert_eq!(
            linux_keys(Some(TalkKey::Function(8)), Some(TalkKey::Function(8))),
            (TalkKey::Function(8), TalkKey::Off)
        );
        assert_eq!(LINUX_DEFAULT_KEYS, (TalkKey::RightShift, TalkKey::RightControl));
    }

    #[test]
    fn option_and_right_option_cannot_split_between_show_and_dictate() {
        assert!(TalkKey::Option.overlaps(TalkKey::RightOption));
        assert!(TalkKey::RightOption.overlaps(TalkKey::Option));
        assert!(TalkKey::Control.overlaps(TalkKey::Control));
        assert!(!TalkKey::Off.overlaps(TalkKey::Off));
        assert!(!TalkKey::Option.overlaps(TalkKey::Control));
        assert!(!TalkKey::RightShift.overlaps(TalkKey::Fn));
        // Option and Right Option are Mac keys, so this uses the Mac's
        // defaults whatever platform the tests run on.
        assert_eq!(
            resolve_keys_from(None, Some(TalkKey::Option), MAC_DEFAULT_KEYS),
            (TalkKey::RightOption, TalkKey::Off)
        );
        assert_eq!(
            resolve_keys_from(Some(TalkKey::RightOption), Some(TalkKey::Option), MAC_DEFAULT_KEYS),
            (TalkKey::RightOption, TalkKey::Off)
        );
    }

    #[test]
    fn show_words_are_settled_only_after_transcription() {
        assert_eq!(words_settled("recording"), None);
        assert_eq!(words_settled("transcribing"), None);
        assert_eq!(words_settled("failed"), Some(false));
        for stage in ["selecting", "extracting", "ready"] {
            assert_eq!(words_settled(stage), Some(true));
        }
    }

    fn write_take(dir: &Path, stage: &str, words: Option<&str>) {
        let status = serde_json::json!({
            "id": "take", "stage": stage, "message": "", "directory": dir, "arec_path": null
        });
        std::fs::write(dir.join("status.json"), status.to_string()).unwrap();
        if let Some(words) = words {
            let transcript = serde_json::json!({
                "segments": [{"start_ms": 0, "end_ms": 900, "text": words}],
                "gaps": [], "through_ms": 900
            });
            std::fs::write(dir.join("transcript.json"), transcript.to_string()).unwrap();
        }
    }

    fn write_live_words(dir: &Path, words: &str) {
        let segments = serde_json::json!([{"start_ms": 0, "end_ms": 900, "text": words}]);
        std::fs::write(dir.join("talk-live-words.json"), segments.to_string()).unwrap();
    }

    #[tokio::test]
    async fn show_paste_takes_settled_words_at_once() {
        let dir = tempfile::tempdir().unwrap();
        write_take(dir.path(), "selecting", Some("final words"));
        let started = std::time::Instant::now();
        let words = wait_for_words(dir.path(), WORDS_WAIT).await;
        assert_eq!(words, Words::Done(Some("final words".into())));
        assert!(started.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test]
    async fn show_paste_does_not_wait_for_a_slow_model_when_live_words_exist() {
        let dir = tempfile::tempdir().unwrap();
        // Live words saved, a downloaded model still re-transcribing; a
        // partial transcript.json from the file path is never pasted.
        write_take(dir.path(), "transcribing", Some("partial words"));
        write_live_words(dir.path(), "live words");
        let started = std::time::Instant::now();
        let words = wait_for_words(dir.path(), WORDS_WAIT).await;
        assert_eq!(words, Words::Done(Some("live words".into())));
        let took = started.elapsed();
        assert!(took >= FINAL_WORDS_WAIT && took < FINAL_WORDS_WAIT + Duration::from_secs(3));
    }

    #[tokio::test]
    async fn show_paste_never_pastes_a_partial_transcript() {
        let dir = tempfile::tempdir().unwrap();
        write_take(dir.path(), "transcribing", Some("partial words"));
        let wait = FINAL_WORDS_WAIT + Duration::from_millis(300);
        assert_eq!(wait_for_words(dir.path(), wait).await, Words::NotReady);
    }

    #[tokio::test]
    async fn show_paste_keeps_saved_words_when_processing_fails() {
        let dir = tempfile::tempdir().unwrap();
        write_take(dir.path(), "failed", Some("partial words"));
        write_live_words(dir.path(), "live words");
        assert_eq!(
            wait_for_words(dir.path(), WORDS_WAIT).await,
            Words::Done(Some("live words".into()))
        );
        let empty = tempfile::tempdir().unwrap();
        write_take(empty.path(), "failed", Some("partial words"));
        assert_eq!(wait_for_words(empty.path(), WORDS_WAIT).await, Words::NotReady);
    }

    #[test]
    fn a_key_held_through_the_other_take_waits_to_be_let_go() {
        let mut tracker = TalkTracker::default();
        // Control held to point while a show take ran.
        tracker.hold_off();
        assert_eq!(tracker.update(keys(true), 0), None);
        assert_eq!(tracker.update(keys(true), 2_000), None);
        assert_eq!(tracker.update(keys(false), 2_100), None);
        // A fresh hold afterwards starts as usual.
        assert_eq!(tracker.update(keys(true), 3_000), None);
        assert_eq!(
            tracker.update(keys(true), 3_000 + HOLD_START_MS),
            Some(TalkAction::Start(TalkMode::Hold))
        );
    }

    #[test]
    fn a_take_stopped_elsewhere_pastes_only_once_it_was_kept() {
        let dir = std::env::temp_dir().join(format!("clipy-talk-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Discard has emptied the active recording but not marked the take yet.
        assert_eq!(external_outcome(&dir), None);
        std::fs::write(dir.join("metadata.json"), b"{}").unwrap();
        assert_eq!(external_outcome(&dir), Some(true));
        // A cancel marker wins even when the take was sealed first.
        std::fs::write(dir.join("cancelled"), b"cancelled").unwrap();
        assert_eq!(external_outcome(&dir), Some(false));
        std::fs::remove_dir_all(&dir).unwrap();
        // Trashed.
        assert_eq!(external_outcome(&dir), Some(false));
    }

    #[test]
    fn option_sides_come_from_the_device_flags() {
        // Flags read on a MacBook Pro keyboard, 2026-11-28: Right Option
        // 0x80140, left Option 0x80120.
        assert_eq!(modifier_keys(TalkKey::RightOption, 0x80140), Some((true, false)));
        assert_eq!(modifier_keys(TalkKey::RightOption, 0x80120), Some((false, false)));
        assert_eq!(modifier_keys(TalkKey::Option, 0x80120), Some((true, false)));
        assert_eq!(modifier_keys(TalkKey::Option, 0x80140), Some((true, false)));
        assert_eq!(modifier_keys(TalkKey::Option, 0x100), Some((false, false)));
    }

    #[test]
    fn another_modifier_makes_the_press_a_shortcut() {
        // Option with Shift or Command is a shortcut; with Control it is
        // Flare pointing during the take.
        assert_eq!(modifier_keys(TalkKey::Option, 0xA0120), Some((true, true)));
        assert_eq!(modifier_keys(TalkKey::Option, 0x180128), Some((true, true)));
        assert_eq!(modifier_keys(TalkKey::Option, 0xC0121), Some((true, false)));
        // Control+Shift is the pointer outside a recording.
        assert_eq!(modifier_keys(TalkKey::Control, 0x60103), Some((true, true)));
        assert_eq!(modifier_keys(TalkKey::Control, 0x40101), Some((true, false)));
        // Control points during a Right Shift take.
        assert_eq!(modifier_keys(TalkKey::RightShift, 0x60105), Some((true, false)));
        assert_eq!(modifier_keys(TalkKey::RightShift, 0x120104), Some((true, true)));
        assert_eq!(modifier_keys(TalkKey::Fn, 0x800100), None);
        // The right Command key alone is for a task. With anything else, or on
        // the left, it is a shortcut.
        assert_eq!(modifier_keys(TalkKey::RightCommand, 0x100110), Some((true, false)));
        assert_eq!(modifier_keys(TalkKey::RightCommand, 0x100108), Some((false, true)));
        assert_eq!(modifier_keys(TalkKey::RightCommand, 0x120112), Some((true, true)));
        assert_eq!(modifier_keys(TalkKey::RightCommand, 0x180130), Some((true, true)));
    }

    #[test]
    fn a_single_key_press_is_captured_by_name() {
        assert_eq!(captured_key(0x80120, false, &[]), Some(Ok(TalkKey::Option)));
        assert_eq!(captured_key(0x80140, false, &[]), Some(Ok(TalkKey::RightOption)));
        assert_eq!(captured_key(0x40101, false, &[]), Some(Ok(TalkKey::Control)));
        assert_eq!(captured_key(0x100110, false, &[]), Some(Ok(TalkKey::RightCommand)));
        assert_eq!(captured_key(0x100108, false, &[]), Some(Err(())), "the left one");
        assert_eq!(captured_key(0x100118, false, &[]), Some(Err(())), "both");
        assert_eq!(captured_key(0x20104, false, &[]), Some(Ok(TalkKey::RightShift)));
        assert_eq!(captured_key(0x800100, false, &[]), Some(Ok(TalkKey::Fn)));
        assert_eq!(captured_key(0x100, false, &[96]), Some(Ok(TalkKey::Function(5))));
        assert_eq!(captured_key(0x100, false, &[]), None);
    }

    #[test]
    fn a_function_key_pressed_with_fn_is_the_function_key() {
        // F2 on a Mac laptop: Fn down, then F2, then both up in either order.
        let fn_down = || captured_key(0x800100, true, &[]).unwrap();
        let both = || captured_key(0x800100, true, &[120]).unwrap();
        let f2 = || captured_key(0x100, false, &[120]).unwrap();
        assert_eq!(both(), Ok(TalkKey::Function(2)));
        for steps in [vec![fn_down(), both(), fn_down()], vec![fn_down(), both(), f2()], vec![f2()]] {
            let seen = steps.into_iter().fold(None, |seen, now| Some(pressed_so_far(seen, now)));
            assert_eq!(seen, Some(Ok(TalkKey::Function(2))));
        }
        // Fn alone is still Fn, and Fn with anything else is refused.
        assert_eq!(pressed_so_far(Some(fn_down()), fn_down()), Ok(TalkKey::Fn));
        assert_eq!(pressed_so_far(Some(Ok(TalkKey::Fn)), Ok(TalkKey::Control)), Err(()));
        assert_eq!(pressed_so_far(Some(Err(())), f2()), Err(()));
        assert_eq!(captured_key(0x800100, true, &[120, 0]), Some(Err(())));
    }

    #[test]
    fn a_combination_is_one_key_in_one_spelling() {
        let control_d = TalkKey::parse("Ctrl+KeyD").unwrap();
        assert_eq!(control_d, TalkKey::Combo("Ctrl+KeyD"));
        assert_eq!(TalkKey::parse("Control+KeyD"), Some(control_d));
        assert_eq!(TalkKey::parse("Shift+Alt+F2"), TalkKey::parse("Alt+Shift+F2"));
        assert_eq!(TalkKey::parse("Ctrl+Meta+KeyD"), Some(TalkKey::Combo("Meta+Ctrl+KeyD")));
        assert_eq!(TalkKey::parse(control_d.as_str()), Some(control_d), "survives a restart");
        for no in ["KeyD", "Ctrl", "Ctrl+", "Ctrl+Nope", "Hyper+KeyD", ""] {
            assert_eq!(TalkKey::parse(no), None, "{no}");
        }
        // It shares no single key with the others: Control alone still dictates.
        assert!(control_d.overlaps(control_d) && !control_d.overlaps(TalkKey::Control));
        assert!(!space_hands_free(control_d));
        // A saved combination is read back on Windows and Linux too.
        assert_eq!(windows_keys(None, Some(control_d)).1, control_d);
        assert_eq!(linux_keys(None, Some(control_d)).1, control_d);
    }

    #[test]
    fn combinations_that_type_or_point_are_refused() {
        let why = |keys: &str, kind| combo::refusal(TalkKey::parse(keys).unwrap(), kind);
        for kind in [TalkKind::Show, TalkKind::Dictate, TalkKind::Do] {
            assert_eq!(why("Shift+KeyD", kind), Some("errors.talkComboTypes"));
            assert_eq!(why("Shift+F2", kind), None);
            assert_eq!(why("Alt+Shift+KeyD", kind), None);
            assert_eq!(why("Meta+Ctrl+KeyD", kind), None);
        }
        assert_eq!(why("Ctrl+KeyD", TalkKind::Do), None);
        assert_eq!(why("Ctrl+KeyD", TalkKind::Dictate), None);
        assert_eq!(why("Ctrl+KeyD", TalkKind::Show), Some("errors.talkComboPoints"));
    }

    #[test]
    fn a_held_combination_starts_and_stops_a_take() {
        let mut tracker = TalkTracker::for_kind(TalkKind::Do);
        let held = TalkKeys { trigger: true, ..TalkKeys::default() };
        assert_eq!(tracker.update(held, 0), None);
        assert_eq!(tracker.update(held, HOLD_START_MS), Some(TalkAction::Start(TalkMode::Hold)));
        assert_eq!(tracker.update(TalkKeys::default(), 2_000), Some(TalkAction::Stop));
    }

    #[test]
    fn one_tap_of_the_do_key_starts_do_mode_and_another_ends_it() {
        let tap = |tracker: &mut TalkTracker, at: u64| {
            let held = TalkKeys { trigger: true, ..TalkKeys::default() };
            assert_eq!(tracker.update(held, at), None);
            tracker.update(TalkKeys::default(), at + 80)
        };
        let start = Some(TalkAction::Start(TalkMode::HandsFree));
        let mut tracker = TalkTracker::for_kind(TalkKind::Do);
        assert_eq!(tap(&mut tracker, 0), start);
        // The second tap of a double tap, out of habit.
        assert_eq!(tap(&mut tracker, 200), None);
        assert_eq!(tracker.active(), Some(TalkMode::HandsFree));
        assert_eq!(tap(&mut tracker, 5_000), Some(TalkAction::Stop));
        // A pause ended the take, and the next one began by itself.
        tracker.resume();
        assert_eq!(tap(&mut tracker, 9_000), Some(TalkAction::Stop));
        // Still so after another kind of take.
        tracker.hold_off();
        assert_eq!(tracker.update(TalkKeys::default(), 10_000), None);
        assert_eq!(tap(&mut tracker, 11_000), start);
        // The other keys still take two.
        let mut tracker = TalkTracker::for_kind(TalkKind::Dictate);
        assert_eq!(tap(&mut tracker, 0), None);
    }

    #[test]
    fn an_update_never_changes_the_key_someone_holds() {
        let (option, control) = (Some(TalkKey::Option), Some(TalkKey::Control));
        assert_eq!(earlier_keys(None, true, false, false), (option, control));
        assert_eq!(earlier_keys(Some("fn"), true, false, false), (option, None), "Fn is settled");
        assert_eq!(earlier_keys(None, false, false, false), (None, None), "a new install gets the new ones");
        assert_eq!(earlier_keys(None, true, true, true), (None, None), "a chosen key stays");
        assert_eq!(earlier_keys(Some("fn"), true, true, false), (None, None), "so does a cleared one");
        assert_eq!(earlier_keys(Some(SETTLED_NOW), true, false, false), (None, None), "a reset gives the new ones");
    }

    #[test]
    fn letters_combinations_and_left_command_are_refused() {
        // A letter.
        assert_eq!(captured_key(0x100, false, &[0]), Some(Err(())));
        // Option+A.
        assert_eq!(captured_key(0x80120, false, &[0]), Some(Err(())));
        // Left Command and left Shift alone.
        assert_eq!(captured_key(0x100108, false, &[]), Some(Err(())));
        assert_eq!(captured_key(0x20102, false, &[]), Some(Err(())));
    }

    fn run_with_chords(steps: &[(bool, bool, u64)]) -> Vec<TalkAction> {
        let mut tracker = TalkTracker::default();
        steps
            .iter()
            .filter_map(|&(trigger, other_key, at)| {
                tracker.update(
                    TalkKeys {
                        trigger,
                        other_key,
                        ..TalkKeys::default()
                    },
                    at,
                )
            })
            .collect()
    }

    #[test]
    fn holding_the_key_during_hands_free_points_and_only_a_tap_stops() {
        assert_eq!(
            run(&[
                (true, 0),
                (false, 120),
                (true, 300),
                (false, 400),
                // Held for two seconds to point (Flare): the take goes on.
                (true, 2_000),
                (true, 4_000),
                (false, 4_100),
                // A quick tap ends it.
                (true, 6_000),
                (false, 6_100),
            ]),
            vec![TalkAction::Start(TalkMode::HandsFree), TalkAction::Stop]
        );
    }

    #[test]
    fn a_key_pressed_while_holding_to_talk_cancels_the_take() {
        assert_eq!(
            run_with_chords(&[
                (true, false, 0),
                (true, false, 400),
                // Ctrl+C after a slow press.
                (true, true, 900),
                (true, false, 1_000),
                (false, false, 1_100),
            ]),
            vec![TalkAction::Start(TalkMode::Hold), TalkAction::Cancel]
        );
    }

    #[test]
    fn right_option_is_the_default_talk_key() {
        assert_eq!(TalkKey::default(), TalkKey::RightOption);
    }

    #[test]
    fn a_kept_take_pops_a_thrown_away_one_cancels_and_an_interrupted_one_is_silent() {
        use crate::sound_cue::Cue;
        assert_eq!(end_cue(true, false, false), Some(Cue::Stop));
        assert_eq!(end_cue(true, false, true), Some(Cue::Cancel), "too short to keep");
        assert_eq!(end_cue(false, false, false), Some(Cue::Cancel), "Esc");
        assert_eq!(end_cue(false, true, false), None, "a recording took over");
    }

    #[test]
    fn only_a_dictations_stop_cue_waits_for_the_microphone() {
        use crate::sound_cue::Cue;
        assert!(cue_waits_for_mic(true, Some(Cue::Stop)));
        assert!(!cue_waits_for_mic(true, Some(Cue::Cancel)), "the audio is thrown away");
        assert!(!cue_waits_for_mic(true, None));
        assert!(!cue_waits_for_mic(false, Some(Cue::Stop)), "a show take's mic is the recording's");
    }

    #[test]
    fn the_stop_cue_plays_as_soon_as_the_microphone_closes_or_at_the_cap() {
        tauri::async_runtime::block_on(async {
            let started = std::time::Instant::now();
            assert!(wait_until_closed(|| true, STOP_CUE_WAIT).await);
            assert!(started.elapsed() < Duration::from_millis(50), "no wait when already closed");

            let opened = std::time::Instant::now();
            let closes_at = Duration::from_millis(30);
            assert!(wait_until_closed(|| opened.elapsed() >= closes_at, STOP_CUE_WAIT).await);
            assert!(opened.elapsed() < STOP_CUE_WAIT);

            let stuck = std::time::Instant::now();
            assert!(!wait_until_closed(|| false, Duration::from_millis(40)).await);
            let waited = stuck.elapsed();
            assert!(waited >= Duration::from_millis(40) && waited < Duration::from_millis(500), "{waited:?}");
        });
    }

    #[test]
    fn settings_round_trip() {
        for key in [
            TalkKey::Off,
            TalkKey::Option,
            TalkKey::RightOption,
            TalkKey::Control,
            TalkKey::Fn,
            TalkKey::RightShift,
            TalkKey::RightCommand,
            TalkKey::Function(1),
            TalkKey::Function(20),
        ] {
            assert_eq!(TalkKey::parse(key.as_str()), Some(key));
        }
        assert_eq!(TalkKey::parse("f21"), None);
        assert_eq!(TalkKind::parse("show"), Some(TalkKind::Show));
        assert_eq!(TalkKind::parse("dictate"), Some(TalkKind::Dictate));
        assert_eq!(TalkKind::parse("words"), None);
    }

    #[tokio::test]
    async fn a_task_runs_only_on_all_of_the_models_words() {
        use clipy_local_stt::{Gap, Segment, Transcript};
        let run = |heard: Result<(&str, bool), &str>| {
            let heard = heard
                .map(|(text, gap)| Transcript {
                    segments: vec![Segment {
                        start_ms: 0,
                        end_ms: 900,
                        text: text.into(),
                    }],
                    engine: "local:english-words".into(),
                    language: Some("en".into()),
                    gaps: gap
                        .then(|| Gap {
                            start_ms: 900,
                            end_ms: 1800,
                            reason: "decoder failed".into(),
                        })
                        .into_iter()
                        .collect(),
                })
                .map_err(str::to_string);
            tauri::async_runtime::spawn(async move { (heard, Duration::ZERO) })
        };
        let (words, _) = whole_task(run(Ok(("Open Calculator.", false)))).await;
        assert_eq!(words.as_deref(), Some("Open Calculator."));
        // Apple's words fill the gap, from the same result.
        let (words, done) = whole_task(run(Ok(("Open Calculator.", true)))).await;
        assert_eq!(words, None);
        assert_eq!(done.await.unwrap().0.unwrap().gaps.len(), 1);
        let (words, done) = whole_task(run(Err("no model"))).await;
        assert_eq!(words, None);
        assert!(done.await.unwrap().0.is_err());
        assert_eq!(task_ready(&[0.0; 16_000], None).await.0, None);
    }

}
