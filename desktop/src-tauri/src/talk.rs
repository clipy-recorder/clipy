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
//! - Show (Option by default): words and recording.
//! - Dictate (Control by default): words only. Flare is off during a
//!   dictation take, since holding Control is how it is started.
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

/// The show key (words and recording). The name predates dictation.
const KEY_STORE: &str = "talk_key";
const DICTATE_KEY_STORE: &str = "dictate_key";
/// Pause playing media for the length of a take. Off unless turned on.
const PAUSE_MEDIA_STORE: &str = "talk_pause_media";
/// Play a short sound when a take starts and ends. On unless turned off.
const SOUNDS_STORE: &str = "talk_sounds";

/// The two kinds of talk take, each with its own key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TalkKind {
    /// Words and the recording's AREC path: the agent sees what you showed.
    Show,
    /// Words only, like dictation. Only the microphone is captured.
    Dictate,
}

impl TalkKind {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "show" => Some(Self::Show),
            "dictate" => Some(Self::Dictate),
            _ => None,
        }
    }
}

/// Which key talks. Stored as its `as_str`; set from Settings → Shortcuts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TalkKey {
    Off,
    /// Either Option key, the default. Control was the default briefly but
    /// clashed with Flare.
    #[default]
    Option,
    RightOption,
    /// Either Control key. Holding it during a take is also Flare.
    Control,
    /// The right Ctrl key alone (Windows' default dictate key).
    RightControl,
    /// The Fn / Globe key.
    Fn,
    RightShift,
    /// F1 to F20, by number.
    Function(u8),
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
            other => FUNCTION_NAMES
                .iter()
                .position(|name| *name == other)
                .map(|i| Self::Function(i as u8 + 1)),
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
            Self::Function(n) => FUNCTION_NAMES[(n.clamp(1, 20) - 1) as usize],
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
        TalkKind::Dictate => words.map(str::to_string),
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
/// it except Ctrl on either side (`Control`): Ctrl+Space is a
/// common shortcut (code completion in VS Code, switching input languages
/// on the Mac, the IME on Windows) and must keep working. Right Ctrl is
/// fine: nobody reaches for Space with their right thumb while their right
/// pinky holds Right Ctrl for completion.
pub(crate) fn space_hands_free(key: TalkKey) -> bool {
    !matches!(key, TalkKey::Off | TalkKey::Control)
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
            stop_on_any_press: kind == TalkKind::Dictate,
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

    /// The other kind of take is running: forget everything, and ignore
    /// this key until it has been let go, so a key still held when that take
    /// ends does not start one of its own.
    pub(crate) fn hold_off(&mut self) {
        *self = Self {
            wait_release: true,
            stop_on_any_press: self.stop_on_any_press,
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
                    if !chorded && (self.stop_on_any_press || held < SHOW_STOP_TAP_MAX_MS) {
                        self.active = None;
                        return Some(TalkAction::Stop);
                    }
                    self.ignored_stop = Some(IgnoredStop { held_ms: held, chorded });
                    return None;
                }
                if self.active.is_none() && !chorded && held < TAP_MAX_MS {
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

/// The Mac's defaults: Option shows, Control dictates.
pub(crate) const MAC_DEFAULT_KEYS: (TalkKey, TalkKey) = (TalkKey::Option, TalkKey::Control);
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
    let allowed = |key: Option<TalkKey>| key.filter(|key| win_allowed(*key));
    resolve_keys_from(allowed(show), allowed(dictate), WINDOWS_DEFAULT_KEYS)
}

/// Linux: talk is opt in, so a key never set reads as Off (nothing polls
/// the keyboard until the user picks a key), and a key Linux cannot use
/// (a Mac key name in settings copied over) reads as Off too.
pub(crate) fn linux_keys(show: Option<TalkKey>, dictate: Option<TalkKey>) -> (TalkKey, TalkKey) {
    let chosen =
        |key: Option<TalkKey>| Some(key.filter(|key| win_allowed(*key)).unwrap_or(TalkKey::Off));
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

/// Whether Windows can use `key` to talk: Ctrl, Right Ctrl, Right Shift and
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
    /// Pause Apple Music, Spotify or the TV app while a take runs.
    pause_media: bool,
    /// Play a sound when a take starts, ends or is thrown away.
    sounds: bool,
    /// What macOS does on a Fn press: `nothing`, `input_source`, `emoji`,
    /// `dictation`, or `None` when it could not be read. Anything but
    /// `nothing` opens on top of a Fn take, so Settings says how to change it.
    fn_usage: Option<&'static str>,
}

#[tauri::command]
pub fn get_talk_settings(app: AppHandle) -> TalkSettingsDto {
    let (show, dictate) = talk_keys(&app);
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
        pause_media: pause_media(&app),
        sounds: sounds_on(&app),
        fn_usage: fn_usage(),
    }
}

#[tauri::command]
pub fn set_talk_settings(
    app: AppHandle,
    key: Option<String>,
    dictate_key: Option<String>,
    pause_media: Option<bool>,
    sounds: Option<bool>,
) -> Result<(), String> {
    let store = app
        .store(crate::commands::SETTINGS_STORE)
        .map_err(|e| e.to_string())?;
    let parse = |value: &str, kind: TalkKind| -> Result<TalkKey, String> {
        let parsed = TalkKey::parse(value).ok_or_else(|| format!("unknown talk key: {value}"))?;
        key_allowed_here(parsed, kind)?;
        Ok(parsed)
    };
    let (show, dictate) = talk_keys(&app);
    let show_next = key.as_deref().map(|v| parse(v, TalkKind::Show)).transpose()?;
    let dictate_next = dictate_key
        .as_deref()
        .map(|v| parse(v, TalkKind::Dictate))
        .transpose()?;
    let (show_final, dictate_final) = (show_next.unwrap_or(show), dictate_next.unwrap_or(dictate));
    if show_final.overlaps(dictate_final) {
        return Err(crate::i18n::t("errors.talkKeyInUse"));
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
    if pause_media == Some(true) {
        // Ask for Automation access now, not during the first take.
        crate::media_pause::request_permission();
    }
    Ok(())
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
    if cfg!(target_os = "macos") {
        // The Mac never captures Right Ctrl (`captured_key`).
        return if key == TalkKey::RightControl {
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
    Err("Talk to your agent is not available on this platform".into())
}

/// Settings → Shortcuts: waits for the next key pressed on its own and saves
/// it as the show key (`kind` "show" or absent) or the dictate key
/// ("dictate"). `None` when the capture was cancelled (Esc, a click, 15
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
    #[cfg(target_os = "macos")]
    {
        let captured = tauri::async_runtime::spawn_blocking(mac::capture_key)
            .await
            .map_err(|e| e.to_string())??;
        let Some(key) = captured else {
            return Ok(None);
        };
        let value = Some(key.as_str().to_string());
        match kind {
            TalkKind::Show => set_talk_settings(app, value, None, None, None)?,
            TalkKind::Dictate => set_talk_settings(app, None, value, None, None)?,
        }
        Ok(Some(key.as_str()))
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let captured = tauri::async_runtime::spawn_blocking(win::capture_key)
            .await
            .map_err(|e| e.to_string())??;
        let Some(key) = captured else {
            return Ok(None);
        };
        let value = Some(key.as_str().to_string());
        match kind {
            TalkKind::Show => set_talk_settings(app, value, None, None, None)?,
            TalkKind::Dictate => set_talk_settings(app, None, value, None, None)?,
        }
        Ok(Some(key.as_str()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (app, kind);
        Err("Talk to your agent is not available on this platform".into())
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

/// Starts the key watcher. Safe to call once at launch; does nothing off
/// macOS, Windows and Linux.
pub fn init(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        // So the first take's chime plays as fast as every later one.
        if sounds_on(app) {
            crate::sound_cue::preload();
        }
        mac::init(app);
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    if supported_here() {
        win::init(app);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let _ = app;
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
const LEFT_OPTION_BIT: u64 = 0x20;
const RIGHT_OPTION_BIT: u64 = 0x40;

/// For a modifier talk key: whether it is down, and whether another modifier
/// is down with it, which makes the press a shortcut (Option+Shift, the
/// Control+Shift pointer). Control stays free with every key but Control
/// itself, so Flare can point during a take. Command is never a talk key:
/// Flare ignores Control while Command is held. `None` for keys that are not
/// modifiers.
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
        // Right Ctrl is a Windows key; the Mac never captures it.
        TalkKey::Off | TalkKey::Fn | TalkKey::RightControl | TalkKey::Function(_) => return None,
    })
}

/// The talk key a single press stands for, from the flags and the keycodes
/// held, for Settings → Shortcuts. `Err` names a key that cannot talk.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn captured_key(flags: u64, fn_down: bool, keys_down: &[u16]) -> Option<Result<TalkKey, ()>> {
    const FN_FLAG: u64 = 0x0080_0000;
    let has = |mask: u64| flags & mask != 0;
    let modifiers = [
        (has(OPTION_FLAG) && has(RIGHT_OPTION_BIT), Ok(TalkKey::RightOption)),
        (has(OPTION_FLAG) && has(LEFT_OPTION_BIT), Ok(TalkKey::Option)),
        (has(CONTROL_FLAG), Ok(TalkKey::Control)),
        // Command never talks: Flare ignores Control while it is held.
        (has(COMMAND_FLAG), Err(())),
        (has(SHIFT_FLAG) && has(RIGHT_SHIFT_BIT), Ok(TalkKey::RightShift)),
        (has(SHIFT_FLAG) && has(LEFT_SHIFT_BIT), Err(())),
        (fn_down || has(FN_FLAG), Ok(TalkKey::Fn)),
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
    crate::paste_fallback::deliver(app, kind, text, target, released_in).await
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

    fn session_kind() -> Option<TalkKind> {
        SESSION.lock().as_ref().map(|s| s.kind)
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
        crate::dictation::pill::hide(app);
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
            TalkKey::Off => (false, false),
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
                        seen = match (seen, now) {
                            (None, now) => Some(now),
                            (Some(Ok(a)), Ok(b)) if a == b => Some(Ok(a)),
                            // Two keys together: a combination, not one key.
                            _ => Some(Err(())),
                        };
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
        // One tracker per kind of take: [show, dictate].
        let kinds = [TalkKind::Show, TalkKind::Dictate];
        let mut trackers = kinds.map(TalkTracker::for_kind);
        let mut keys = [TalkKey::Off, TalkKey::Off];
        let mut key_read_at: Option<Instant> = None;
        let mut spaces: [Option<crate::esc_swallow::EscSwallow>; 2] = [None, None];
        loop {
            // The settings change rarely; read them once a second.
            if key_read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                let (show, dictate) = talk_keys(&app);
                keys = [show, dictate];
                key_read_at = Some(Instant::now());
            }
            let all_off = keys.iter().all(|k| *k == TalkKey::Off);
            if (all_off || CAPTURING.load(Ordering::SeqCst)) && SESSION.lock().is_none() {
                trackers = kinds.map(TalkTracker::for_kind);
                spaces = [None, None];
                std::thread::sleep(POLL_OFF);
                continue;
            }
            std::thread::sleep(POLL);

            let running = session_kind();
            for i in 0..2 {
                let kind = kinds[i];
                // While a take runs, only its own key acts; the other is
                // ignored until let go (Control points during a show take).
                if running.is_some_and(|k| k != kind) {
                    trackers[i].hold_off();
                    spaces[i] = None;
                    continue;
                }
                reconcile(&app, &mut trackers[i]);
                let in_take = session_kind() == Some(kind);
                let now_ms = clock.elapsed().as_millis() as u64;
                let mut read = read_keys(keys[i], in_take);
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
                    Some(TalkAction::Start(mode)) => {
                        if !try_begin(&app, kind) {
                            trackers[i].clear_active();
                        } else {
                            tracing::info!(?mode, ?kind, "talk take starting");
                            trackers[1 - i].hold_off();
                            break;
                        }
                    }
                    Some(TalkAction::Stop) => request_end(&app, End::Stop),
                    Some(TalkAction::Cancel) => request_end(&app, End::Cancel),
                    None => {}
                }
            }
        }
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
                    TalkKind::Dictate => {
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
            crate::commands::FLARE_SUPPRESSED.store(kind == TalkKind::Dictate, Ordering::SeqCst);
            *guard = Some(Session {
                kind,
                phase: Phase::Starting,
                recording_id: None,
                dir: None,
                capture: None,
                language: None,
                // Read before anything can take focus.
                target: crate::clipboard_history::frontmost_target(),
                released_in: None,
                started: Instant::now(),
                pending: None,
                esc: crate::esc_swallow::EscSwallow::start("talk take"),
                warned: false,
                stop_reason: None,
                ignored_stops: 0,
            });
        }
        // First, before the microphone opens, so the key press is answered
        // at once and the chime is not in the take.
        cue(app, crate::sound_cue::Cue::Start);
        if pause_media(app) {
            crate::media_pause::pause_for_take();
        }
        if kind == TalkKind::Dictate {
            // At once, before the microphone opens: the key press is the
            // moment the user expects to see it listening.
            crate::dictation::pill::show(app);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let started = match kind {
                TalkKind::Show => begin(&app).await.map(|(id, dir)| Started::Show(id, dir)),
                TalkKind::Dictate => begin_dictation(&app).await.map(Started::Dictate),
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
                    clear_session(&app);
                    let key = match kind {
                        TalkKind::Show => "notifications.talkStartFailed",
                        TalkKind::Dictate => "notifications.dictateStartFailed",
                    };
                    notify(
                        &app,
                        &crate::i18n::t_with(key, &[("reason", crate::api_error::user_message(&err))]),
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
        let video = crate::types::VideoOptionsDto {
            follow_pointer: true,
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
    async fn begin_dictation(app: &AppHandle) -> anyhow::Result<Option<String>> {
        prewarm_model(app);
        let check_app = app.clone();
        let checks = tauri::async_runtime::spawn(async move {
            crate::local::preflight_new_recording(&check_app).await
        });
        let settings = crate::commands::get_recording_settings(app.clone()).unwrap_or_default();
        let device = settings.audio.mic_device_id;
        // Clipy cloud streams while the key is held (`cloud_stream`).
        let stream = crate::cloud_stream::start(app);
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
        let (ending, target, released_in, started, end_sound) = {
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
                TalkKind::Dictate => session
                    .capture
                    .take()
                    .map(|capture| Ending::Dictate(capture, session.language.clone())),
            };
            match ending {
                Some(ending) => (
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
                    finish_dictation(&app, how, capture, language, target, released_in, started, stop_cue)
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
                notify(app, &crate::i18n::t("notifications.talkStopFailed"));
                return;
            }
        }
        crate::media_pause::resume_after_take();
        let words = match wait_for_words(dir, WORDS_WAIT).await {
            Words::Done(words) => words,
            // Show pastes the path without the words; the AREC fills in.
            Words::NotReady => None,
        };
        deliver(app, TalkKind::Show, words.as_deref(), &arec_of(dir), target, released_in).await;
    }

    /// A dictation from the key's release to the paste: stop the
    /// microphone, finish Apple's live words and, when a downloaded model is
    /// chosen, transcribe the audio in memory with it at the same time, then
    /// clean the words and paste them. Nothing touches disk.
    async fn finish_dictation(
        app: &AppHandle,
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
                notify(app, &crate::i18n::t("notifications.dictateInterrupted"));
            }
            return;
        }
        let released = Instant::now();
        crate::dictation::pill::working(app);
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
        let cloud = if stream.is_none() { CloudDictation::start(app, &pcm) } else { None };
        // Kept for the batch request if the stream fails.
        let batch_pcm = stream.is_some().then(|| pcm.clone());
        let live = tauri::async_runtime::spawn_blocking(crate::local::live_stt::finish_dictation);
        let model = crate::transcription_models::chosen_model(app).filter(|_| !pcm.is_empty());
        let model_run = model.map(|model| {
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
            Outcome::Paste(words) => {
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
        match outcome {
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
                    TalkKind::Dictate => "notifications.dictateNoWords",
                }),
            );
            return;
        };
        let pasted = crate::paste_fallback::deliver(app, kind, &text, target, released_in).await;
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

    fn session_kind() -> Option<TalkKind> {
        SESSION.lock().as_ref().map(|s| s.kind)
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
        crate::dictation::pill::hide(app);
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
                        seen = match (seen, now) {
                            (None, now) => Some(now),
                            (Some(Ok(a)), Ok(b)) if a == b => Some(Ok(a)),
                            _ => Some(Err(())),
                        };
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
        // One tracker per kind of take: [show, dictate].
        let kinds = [TalkKind::Show, TalkKind::Dictate];
        let mut trackers = kinds.map(TalkTracker::for_kind);
        let mut keys = [TalkKey::Off, TalkKey::Off];
        let mut key_read_at: Option<Instant> = None;
        let mut spaces: [Option<crate::esc_swallow::EscSwallow>; 2] = [None, None];
        loop {
            if key_read_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                let (show, dictate) = talk_keys(&app);
                keys = [show, dictate];
                key_read_at = Some(Instant::now());
            }
            let all_off = keys.iter().all(|k| *k == TalkKey::Off);
            if (all_off || CAPTURING.load(Ordering::SeqCst)) && !session_active() {
                trackers = kinds.map(TalkTracker::for_kind);
                spaces = [None, None];
                std::thread::sleep(POLL_OFF);
                continue;
            }
            std::thread::sleep(POLL);
            // While the words are pasted, the keys are not read: the paste
            // itself presses Ctrl, which must not look like a tap of a Ctrl
            // talk key. A key still held then is ignored until let go.
            if session_phase() == Some(Phase::Finishing) {
                for tracker in &mut trackers {
                    tracker.hold_off();
                }
                spaces = [None, None];
                continue;
            }
            let running = session_kind();
            for i in 0..2 {
                let kind = kinds[i];
                // While a take runs, only its own key acts; the other is
                // ignored until let go (Ctrl pointing during a show take).
                if running.is_some_and(|k| k != kind) {
                    trackers[i].hold_off();
                    spaces[i] = None;
                    continue;
                }
                reconcile(&app, &mut trackers[i]);
                let in_take = session_kind() == Some(kind);
                let now_ms = clock.elapsed().as_millis() as u64;
                let mut read = win_read_keys(keys[i], in_take, down);
                // A swallowed Esc or Space never reaches `GetAsyncKeyState`.
                read.escape |= in_take && swallowed_escape();
                read.space |= space_hands_free(keys[i]) && spaces[i].as_ref().is_some_and(|f| f.pressed());
                let mode = trackers[i].active();
                let action = trackers[i].update(read, now_ms);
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
                    Some(TalkAction::Start(mode)) => {
                        if try_begin(&app, kind) {
                            tracing::info!(?mode, ?kind, "talk take starting");
                            trackers[1 - i].hold_off();
                            break;
                        }
                        trackers[i].clear_active();
                    }
                    Some(TalkAction::Stop) => request_end(&app, End::Stop),
                    Some(TalkAction::Cancel) => request_end(&app, End::Cancel),
                    None => {}
                }
            }
        }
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
                    TalkKind::Dictate => {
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
        // Windows and Linux have no built-in engine for dictation: without a
        // downloaded model only a ready cloud choice (Clipy signed in, or a
        // key; a key only on Linux) can turn the audio into words. Show does not need one (Clipy transcribes the
        // take when no model is chosen).
        let model = dictate_model(app);
        if kind == TalkKind::Dictate && model.is_none() && !crate::local::cloud_dictation_ready(app) {
            notify(app, &needs_model_message());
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
            crate::commands::FLARE_SUPPRESSED.store(kind == TalkKind::Dictate, Ordering::SeqCst);
            *guard = Some(Session {
                kind,
                phase: Phase::Starting,
                recording_id: None,
                dir: None,
                capture: None,
                model,
                // Read before anything can take focus.
                target: crate::clipboard_history::frontmost_target(),
                released_in: None,
                started: Instant::now(),
                pending: None,
                esc: crate::esc_swallow::EscSwallow::start("talk take"),
                warned: false,
                stop_reason: None,
                ignored_stops: 0,
            });
        }
        // Before the microphone opens: answers the key press at once and
        // keeps the chime out of the take.
        cue(app, crate::sound_cue::Cue::Start);
        if kind == TalkKind::Dictate {
            crate::dictation::pill::show(app);
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let started = match kind {
                TalkKind::Show => begin_show(&app).await.map(Some),
                TalkKind::Dictate => begin_dictation(&app).await.map(|()| None),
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
                    clear_session(&app);
                    let key = match kind {
                        TalkKind::Show => "notifications.talkStartFailed",
                        TalkKind::Dictate => "notifications.dictateStartFailed",
                    };
                    notify(
                        &app,
                        &crate::i18n::t_with(key, &[("reason", crate::api_error::user_message(&err))]),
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
    async fn begin_dictation(app: &AppHandle) -> anyhow::Result<()> {
        let stream = crate::cloud_stream::start(app);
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
        let (ending, model, target, released_in, started, end_sound) = {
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
                TalkKind::Dictate => session.capture.take().map(Ending::Dictate),
            };
            match ending {
                Some(ending) => (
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
                    finish_dictation(&app, how, capture, model, target, released_in, started, stop_cue).await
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
                notify(app, &crate::i18n::t("notifications.talkStopFailed"));
                return;
            }
        }
        let words = match wait_for_words(dir, WORDS_WAIT).await {
            Words::Done(words) => words,
            // The path is pasted without the words; the AREC fills in.
            Words::NotReady => None,
        };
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
    async fn finish_dictation(
        app: &AppHandle,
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
                notify(app, &crate::i18n::t("notifications.dictateInterrupted"));
            }
            return;
        }
        let released = Instant::now();
        crate::dictation::pill::working(app);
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
        let cloud = if stream.is_none() { CloudDictation::start(app, &pcm) } else { None };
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
            Outcome::Paste(words) => {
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
        match outcome {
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
    fn option_shows_and_control_dictates_by_default() {
        assert_eq!(
            resolve_keys_from(None, None, MAC_DEFAULT_KEYS),
            (TalkKey::Option, TalkKey::Control)
        );
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        assert_eq!(resolve_keys(None, None), (TalkKey::Option, TalkKey::Control));
        #[cfg(target_os = "linux")]
        assert_eq!(resolve_keys(None, None), LINUX_DEFAULT_KEYS);
        // Someone who made Control their show key keeps it; dictation steps aside.
        assert_eq!(
            resolve_keys(Some(TalkKey::Control), None),
            (TalkKey::Control, TalkKey::Off)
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
            resolve_keys_from(None, Some(TalkKey::RightOption), MAC_DEFAULT_KEYS),
            (TalkKey::Option, TalkKey::Off)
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
    }

    #[test]
    fn a_single_key_press_is_captured_by_name() {
        assert_eq!(captured_key(0x80120, false, &[]), Some(Ok(TalkKey::Option)));
        assert_eq!(captured_key(0x80140, false, &[]), Some(Ok(TalkKey::RightOption)));
        assert_eq!(captured_key(0x40101, false, &[]), Some(Ok(TalkKey::Control)));
        assert_eq!(captured_key(0x100110, false, &[]), Some(Err(())));
        assert_eq!(captured_key(0x20104, false, &[]), Some(Ok(TalkKey::RightShift)));
        assert_eq!(captured_key(0x800100, false, &[]), Some(Ok(TalkKey::Fn)));
        assert_eq!(captured_key(0x100, false, &[96]), Some(Ok(TalkKey::Function(5))));
        assert_eq!(captured_key(0x100, false, &[]), None);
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
    fn option_is_the_default_talk_key() {
        assert_eq!(TalkKey::default(), TalkKey::Option);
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
}
