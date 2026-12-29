//! Which hardware video encoders a take may use.
//!
//! A hardware H.264 encoder runs the GPU vendor's driver code inside Clipy.
//! When that code faults, the whole app dies with nothing to fall back from,
//! and every later take picks the same encoder and dies again. Every Windows
//! crash with heap corruption freed in `av_free` had Intel's Quick Sync
//! runtime loaded. Three things keep a take off an encoder
//! that should not run:
//!
//! - **Crash retirement.** While a hardware encoder is open (its test frame
//!   included), a marker file in the app data folder names it. A clean
//!   exit and every encoder's teardown clear it, so a marker found at launch
//!   means the previous run ended with that encoder live: a crash, or the
//!   process being killed mid-take. That encoder is skipped until the next
//!   app version, and takes fall through to the next one in the order, at
//!   worst libx264. Cap does the same (`apps/desktop-gpui/src/encoder_recovery.rs`)
//!   but blames only a crash inside the encoder's own module; ours was
//!   reported in `ntdll`, where that rule would blame nothing, so any unclean
//!   end with the encoder live counts.
//! - **Bad output retirement** (`retire_bad_output`). An encoder whose
//!   output turned undecodable during a take, or whose finished take did not
//!   decode back (`encoder_health`), is skipped the same way until the next
//!   app version. A Windows Insider PC on 1.1.104 made three takes in a row
//!   the server could not decode before a relaunch put it on libx264.
//! - **A remote list** (`set_remote_disabled`), from the server, so an
//!   encoder can be turned off for everyone without a release.
//! - **`CLIPY_DISABLED_VIDEO_ENCODERS`**, a comma list, for QA.
//!
//! Software encoders (libx264) and VideoToolbox, which ships with every Mac,
//! are never skipped: something must always be able to record.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// settings.json key holding the encoders retired after a crash, with the
/// app version they were retired in.
#[cfg_attr(test, allow(dead_code))]
const RETIRED_KEY: &str = "video_encoders_retired";
const MARKER_FILE: &str = "video-encoder-live.json";
const ENV_DISABLED: &str = "CLIPY_DISABLED_VIDEO_ENCODERS";

/// Whether `name` may be turned off: an H.264 hardware encoder that needs a
/// test frame. libx264 and VideoToolbox always stay.
pub(crate) fn can_disable(name: &str) -> bool {
    name.starts_with("h264_") && crate::encoder::needs_probe(name)
}

#[derive(Default)]
struct Policy {
    retired: BTreeSet<String>,
    /// Retired because their output did not decode (`retire_bad_output`).
    bad_output: BTreeSet<String>,
    remote: BTreeSet<String>,
    env: BTreeSet<String>,
}

fn policy() -> &'static Mutex<Policy> {
    static POLICY: OnceLock<Mutex<Policy>> = OnceLock::new();
    POLICY.get_or_init(|| {
        Mutex::new(Policy {
            env: std::env::var(ENV_DISABLED)
                .map(|value| parse_list(&value))
                .unwrap_or_default(),
            ..Policy::default()
        })
    })
}

fn parse_list(value: &str) -> BTreeSet<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty() && can_disable(name))
        .map(str::to_owned)
        .collect()
}

/// Why `name` is off, if it is: `crash`, `bad_output`, `remote` or `env`.
pub(crate) fn disabled_reason(name: &str) -> Option<&'static str> {
    if !can_disable(name) {
        return None;
    }
    let policy = policy().lock().unwrap_or_else(|p| p.into_inner());
    if policy.env.contains(name) {
        Some("env")
    } else if policy.remote.contains(name) {
        Some("remote")
    } else if policy.bad_output.contains(name) {
        Some("bad_output")
    } else if policy.retired.contains(name) {
        Some("crash")
    } else {
        None
    }
}

/// Encoders the server says to skip. Names this build does not know, and
/// encoders that may never be skipped, are ignored.
#[allow(dead_code)]
pub(crate) fn set_remote_disabled(names: &[String]) {
    let next: BTreeSet<String> = names
        .iter()
        .map(|name| name.trim())
        .filter(|name| can_disable(name))
        .map(str::to_owned)
        .collect();
    let mut policy = policy().lock().unwrap_or_else(|p| p.into_inner());
    if policy.remote != next {
        tracing::info!(encoders = ?next, "video encoders turned off by Clipy");
        policy.remote = next;
    }
}

/// What settings.json keeps about retired encoders.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
struct Retired {
    version: String,
    /// Retired after a crash.
    encoders: Vec<String>,
    /// Retired because their output did not decode. Missing in what older
    /// versions wrote.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bad_output: Vec<String>,
}

/// What the marker file says was live.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
struct Marker {
    version: String,
    encoders: Vec<String>,
}

/// The retired list for `current`: a list from another version is dropped
/// (an update gets every encoder another try), and encoders found live in
/// the marker are added.
fn next_retired(stored: Option<&Retired>, crashed: &[String], current: &str) -> Option<Retired> {
    let same_version = stored.filter(|stored| stored.version == current);
    let mut encoders: BTreeSet<String> = same_version
        .map(|stored| stored.encoders.iter().cloned().collect())
        .unwrap_or_default();
    encoders.extend(crashed.iter().filter(|name| can_disable(name)).cloned());
    let bad_output: BTreeSet<String> = same_version
        .map(|stored| {
            stored
                .bad_output
                .iter()
                .filter(|name| can_disable(name))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    retired_record(current, encoders, bad_output)
}

fn retired_record(
    version: &str,
    encoders: BTreeSet<String>,
    bad_output: BTreeSet<String>,
) -> Option<Retired> {
    (!encoders.is_empty() || !bad_output.is_empty()).then(|| Retired {
        version: version.to_owned(),
        encoders: encoders.into_iter().collect(),
        bad_output: bad_output.into_iter().collect(),
    })
}

/// Encoders a marker left by the previous run blames. A marker written by
/// another version still counts: the crash happened, and the retirement is
/// stamped with this version.
fn crashed_encoders(marker: Option<&Marker>) -> Vec<String> {
    marker
        .map(|marker| {
            marker
                .encoders
                .iter()
                .filter(|name| can_disable(name))
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default()
}

fn marker_path() -> &'static OnceLock<PathBuf> {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    &PATH
}

fn live() -> &'static Mutex<Vec<&'static str>> {
    static LIVE: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    &LIVE
}

fn read_marker(path: &Path) -> Option<Marker> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Writes the live encoders to the marker, or removes it when none are.
/// Called with the `live` lock held so writes cannot reorder.
fn write_marker(live: &[&'static str]) {
    let Some(path) = marker_path().get() else {
        return;
    };
    let result = if live.is_empty() {
        match std::fs::remove_file(path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    } else {
        let marker = Marker {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            encoders: live.iter().map(|name| (*name).to_owned()).collect(),
        };
        serde_json::to_vec(&marker)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(path, bytes))
    };
    if let Err(err) = result {
        tracing::warn!("could not update the live video encoder marker: {err}");
    }
}

/// Keeps a hardware encoder marked live. Hold it until the encoder has been
/// freed: declare it after the encoder it covers, so it drops later.
pub(crate) struct LiveEncoder {
    name: &'static str,
}

impl LiveEncoder {
    /// Marks `name` live. `None` for encoders that are never retired.
    pub(crate) fn begin(name: &'static str) -> Option<Self> {
        if !can_disable(name) {
            return None;
        }
        let mut live = live().lock().unwrap_or_else(|p| p.into_inner());
        live.push(name);
        write_marker(&live);
        Some(Self { name })
    }
}

impl Drop for LiveEncoder {
    fn drop(&mut self) {
        let mut live = live().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(index) = live.iter().position(|name| *name == self.name) {
            live.remove(index);
        }
        write_marker(&live);
    }
}

/// A clean exit: nothing that was live crashed, so clear the marker.
pub(crate) fn clean_exit() {
    let live = live().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(path) = marker_path().get() {
        let _ = std::fs::remove_file(path);
    }
    drop(live);
}

/// Call once at launch, before any take can open an encoder: reads the
/// previous run's marker, retires what it names and applies the stored list.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn init<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use tauri::Manager;
    use tauri_plugin_store::StoreExt;

    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(MARKER_FILE);
    let marker = read_marker(&path);
    let _ = std::fs::remove_file(&path);
    let _ = marker_path().set(path);

    let crashed = crashed_encoders(marker.as_ref());
    let current = env!("CARGO_PKG_VERSION");
    let store = app.store(crate::commands::SETTINGS_STORE).ok();
    let raw = store.as_ref().and_then(|store| store.get(RETIRED_KEY));
    let stored = raw
        .clone()
        .and_then(|value| serde_json::from_value::<Retired>(value).ok());
    let next = next_retired(stored.as_ref(), &crashed, current);

    if !crashed.is_empty() {
        tracing::error!(
            encoders = ?crashed,
            "the previous Clipy run ended with a hardware video encoder open; recording skips it until the next update"
        );
    } else if let (None, Some(stored)) = (&next, &stored) {
        tracing::info!(
            previous_version = %stored.version,
            encoders = ?stored.encoders,
            "app version changed; hardware video encoders retired after a crash or undecodable output get another try"
        );
    }

    let next_value = next
        .as_ref()
        .and_then(|next| serde_json::to_value(next).ok());
    if next_value != raw.filter(|value| !value.is_null()) {
        if let Some(store) = store.as_ref() {
            match &next_value {
                Some(value) => store.set(RETIRED_KEY, value.clone()),
                None => {
                    store.delete(RETIRED_KEY);
                }
            }
            if let Err(err) = store.save() {
                tracing::warn!("could not save the retired video encoders: {err}");
            }
        }
    }

    {
        let mut policy = policy().lock().unwrap_or_else(|p| p.into_inner());
        policy.retired = next
            .as_ref()
            .map(|next| next.encoders.iter().cloned().collect())
            .unwrap_or_default();
        policy.bad_output = next
            .map(|next| next.bad_output.into_iter().collect())
            .unwrap_or_default();
    }

    let app = app.clone();
    let _ = persister().set(Box::new(move |retired: Option<Retired>| {
        let Ok(store) = app.store(crate::commands::SETTINGS_STORE) else {
            return;
        };
        match retired.and_then(|retired| serde_json::to_value(retired).ok()) {
            Some(value) => store.set(RETIRED_KEY, value),
            None => {
                store.delete(RETIRED_KEY);
            }
        }
        if let Err(err) = store.save() {
            tracing::warn!("could not save the retired video encoders: {err}");
        }
    }));
}

type Persist = Box<dyn Fn(Option<Retired>) + Send + Sync>;

/// Saves the retired list to settings.json; set by `init`.
fn persister() -> &'static OnceLock<Persist> {
    static PERSIST: OnceLock<Persist> = OnceLock::new();
    &PERSIST
}

/// Skips `name` until the next app version because its output did not
/// decode: it turned bad during a take (`encoder_health::OutputHealth`) or a
/// finished take did not decode back. The take itself is never stopped for
/// this. `true` when it was not already retired for this reason. libx264
/// and VideoToolbox are never retired.
pub(crate) fn retire_bad_output(name: &str) -> bool {
    if !can_disable(name) {
        return false;
    }
    if !policy()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .bad_output
        .insert(name.to_owned())
    {
        return false;
    }
    if let Some(persist) = persister().get() {
        // Off the capture pump: settings.json is written to disk. The record
        // is read when it is written, so two retirements close together
        // both end up saved whichever thread runs last.
        let spawned = std::thread::Builder::new()
            .name("clipy-encoder-retire".into())
            .spawn(move || {
                let record = {
                    let policy = policy().lock().unwrap_or_else(|p| p.into_inner());
                    retired_record(
                        env!("CARGO_PKG_VERSION"),
                        policy.retired.clone(),
                        policy.bad_output.clone(),
                    )
                };
                persist(record);
            });
        if let Err(err) = spawned {
            tracing::warn!("could not save the retired video encoders: {err}");
        }
    }
    true
}

#[cfg(test)]
fn forget_bad_output(name: &str) {
    policy()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .bad_output
        .remove(name);
}

/// settings.json key holding the last recording config from Clipy.
#[allow(dead_code)]
const REMOTE_KEY: &str = "recording_config";

/// Encoders named off in a recording config
/// (`GET /api/desktop/recording-config`): `{ "version": 1,
/// "disabledVideoEncoders": ["h264_mf"] }`. `None` for anything this build
/// cannot read.
#[allow(dead_code)]
fn remote_disabled(value: &serde_json::Value) -> Option<Vec<String>> {
    if value.get("version")?.as_u64()? < 1 {
        return None;
    }
    let list = value.get("disabledVideoEncoders")?.as_array()?;
    Some(
        list.iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_owned)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn only_hardware_encoders_can_be_turned_off() {
        for name in ["h264_nvenc", "h264_qsv", "h264_amf", "h264_mf"] {
            assert!(can_disable(name), "{name}");
        }
        for name in ["libx264", "h264_videotoolbox"] {
            assert!(!can_disable(name), "{name}");
        }
        assert_eq!(
            parse_list(" h264_qsv, libx264,,h264_mf "),
            ["h264_mf", "h264_qsv"].iter().map(|s| s.to_string()).collect()
        );
    }

    #[test]
    fn a_crash_retires_its_encoder_until_the_next_version() {
        let marker = Marker {
            version: "1.1.103".into(),
            encoders: names(&["h264_qsv", "libx264", "h264_qsv"]),
        };
        let crashed = crashed_encoders(Some(&marker));
        assert_eq!(crashed, names(&["h264_qsv"]));

        let retired = next_retired(None, &crashed, "1.1.103").unwrap();
        assert_eq!(retired.encoders, names(&["h264_qsv"]));

        // A later launch of the same version keeps it, and adds a new crash.
        let again = next_retired(Some(&retired), &names(&["h264_mf"]), "1.1.103").unwrap();
        assert_eq!(again.encoders, names(&["h264_mf", "h264_qsv"]));

        // A clean launch of the same version keeps the list.
        assert_eq!(next_retired(Some(&again), &[], "1.1.103"), Some(again.clone()));

        // An update gives every encoder another try.
        assert_eq!(next_retired(Some(&again), &[], "1.1.104"), None);

        // A crash found by the updated version is stamped with it.
        let updated = next_retired(Some(&again), &names(&["h264_nvenc"]), "1.1.104").unwrap();
        assert_eq!(updated.version, "1.1.104");
        assert_eq!(updated.encoders, names(&["h264_nvenc"]));
    }

    #[test]
    fn bad_output_retirement_lasts_until_the_next_version() {
        let stored = Retired {
            version: "1.1.105".into(),
            encoders: Vec::new(),
            bad_output: names(&["h264_mf", "libx264"]),
        };
        // Same version: kept (libx264 can never be retired), and a crash
        // found at launch joins it.
        let next = next_retired(Some(&stored), &names(&["h264_nvenc"]), "1.1.105").unwrap();
        assert_eq!(next.bad_output, names(&["h264_mf"]));
        assert_eq!(next.encoders, names(&["h264_nvenc"]));
        // An update gives it another try.
        assert_eq!(next_retired(Some(&stored), &[], "1.1.106"), None);
    }

    #[test]
    fn records_from_older_versions_read_without_bad_output() {
        let old: Retired = serde_json::from_value(
            serde_json::json!({ "version": "1.1.104", "encoders": ["h264_mf"] }),
        )
        .unwrap();
        assert!(old.bad_output.is_empty());
        // And a record with nothing retired for bad output writes no key.
        let value = serde_json::to_value(&old).unwrap();
        assert!(value.get("bad_output").is_none());
    }

    #[test]
    fn retiring_for_bad_output_skips_the_encoder_once() {
        // h264_qsv: no other test in this module changes its state.
        assert!(!retire_bad_output("libx264"));
        assert!(!retire_bad_output("h264_videotoolbox"));
        assert!(retire_bad_output("h264_qsv"));
        assert!(!retire_bad_output("h264_qsv"), "already retired");
        assert_eq!(disabled_reason("h264_qsv"), Some("bad_output"));
        assert_eq!(
            crate::encoder::usable_video_encoders(&["h264_qsv", "libx264"]),
            ["libx264"]
        );
        forget_bad_output("h264_qsv");
        assert_eq!(disabled_reason("h264_qsv"), None);
    }

    #[test]
    fn no_marker_blames_nothing() {
        assert!(crashed_encoders(None).is_empty());
        assert_eq!(next_retired(None, &[], "1.1.103"), None);
    }

    #[test]
    fn the_marker_follows_the_live_encoders() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MARKER_FILE);
        let _ = marker_path().set(path.clone());
        let path = marker_path().get().unwrap().clone();

        assert!(LiveEncoder::begin("libx264").is_none());
        let first = LiveEncoder::begin("h264_nvenc").unwrap();
        let second = LiveEncoder::begin("h264_nvenc").unwrap();
        assert_eq!(
            read_marker(&path).unwrap().encoders,
            names(&["h264_nvenc", "h264_nvenc"])
        );
        drop(first);
        assert_eq!(read_marker(&path).unwrap().encoders, names(&["h264_nvenc"]));
        drop(second);
        assert!(!path.exists(), "no live encoder leaves no marker");

        let live = LiveEncoder::begin("h264_mf").unwrap();
        clean_exit();
        assert!(!path.exists(), "a clean exit clears the marker");
        drop(live);
    }

    #[test]
    fn reads_the_recording_config() {
        let value = serde_json::json!({
            "version": 1,
            "disabledVideoEncoders": ["h264_mf", 3, "h264_amf"],
            "somethingNew": true
        });
        assert_eq!(remote_disabled(&value), Some(names(&["h264_mf", "h264_amf"])));
        assert_eq!(
            remote_disabled(&serde_json::json!({ "version": 1, "disabledVideoEncoders": [] })),
            Some(Vec::new())
        );
        assert!(remote_disabled(&serde_json::json!({ "disabledVideoEncoders": [] })).is_none());
        assert!(remote_disabled(&serde_json::json!({ "version": 1 })).is_none());
        assert!(remote_disabled(&serde_json::json!("nope")).is_none());
    }

    #[test]
    fn remote_names_are_filtered() {
        set_remote_disabled(&names(&["h264_amf", "libx264", "h264_videotoolbox", "nonsense"]));
        assert_eq!(disabled_reason("h264_amf"), Some("remote"));
        assert_eq!(disabled_reason("libx264"), None);
        assert_eq!(disabled_reason("h264_videotoolbox"), None);
        set_remote_disabled(&[]);
        assert_eq!(disabled_reason("h264_amf"), None);
    }
}
