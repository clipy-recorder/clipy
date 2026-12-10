//! Short sounds that confirm a take started, ended or was thrown away, the
//! way dictation apps chime when they start and stop listening.
//!
//! Every call returns at once: the sound plays on its own thread, so a cue
//! can never hold up a key watcher, a capture start or a paste. A sound that
//! cannot be played is skipped silently.
//!
//! The cues are Clipy's own soft wooden taps (`sounds/*.wav`, made with
//! ElevenLabs, see `sounds/README.md`), built into the binary so every platform
//! plays the same sound. They replace the macOS alert sounds (Tink, Pop,
//! Bottle), which read like an error, and Windows' voice typing cues.
//! macOS plays them in-process with AVAudioPlayer (`sound_cue_mac.m`), each
//! loaded once, and falls back to `afplay`; Windows plays from memory with
//! `PlaySoundW`, Linux with the first of `paplay`, `pw-play` or `aplay` it
//! finds.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cue {
    /// A talk or dictation take is listening.
    Start,
    /// A take ended and its words are on their way.
    Stop,
    /// A take was thrown away (Esc, or too short to keep).
    Cancel,
}

impl Cue {
    /// The file name the cue is written to on platforms whose player needs
    /// a path. Bump the version when a sound changes, so an old copy left in
    /// the temp folder is never played.
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    fn file_name(self) -> &'static str {
        match self {
            Cue::Start => "clipy-cue-v2-start.wav",
            Cue::Stop => "clipy-cue-v2-stop.wav",
            Cue::Cancel => "clipy-cue-v2-cancel.wav",
        }
    }

    /// The number `sound_cue_mac.m` keys its players by.
    #[cfg(target_os = "macos")]
    fn code(self) -> i32 {
        match self {
            Cue::Start => 0,
            Cue::Stop => 1,
            Cue::Cancel => 2,
        }
    }

    fn wav(self) -> &'static [u8] {
        match self {
            Cue::Start => include_bytes!("../sounds/start.wav"),
            Cue::Stop => include_bytes!("../sounds/stop.wav"),
            Cue::Cancel => include_bytes!("../sounds/cancel.wav"),
        }
    }
}

/// Plays `cue` quietly, so it confirms without startling.
pub(crate) fn play(cue: Cue) {
    play_at(cue, 0.5);
}

/// The sound a full recording makes when it stops: macOS only, at full
/// volume, as it always has been.
pub(crate) fn play_recording_stop() {
    #[cfg(target_os = "macos")]
    play_at(Cue::Stop, 1.0);
}

/// `volume` is 0 to 1. Windows' player has no volume, so there the level
/// baked into the file applies.
fn play_at(cue: Cue, volume: f32) {
    std::thread::spawn(move || {
        #[cfg(target_os = "windows")]
        {
            let _ = volume;
            play_windows(cue.wav());
        }
        #[cfg(target_os = "macos")]
        if mac::play(cue, volume) {
            return;
        }
        #[cfg(not(target_os = "windows"))]
        if let Some(path) = cue_file(cue) {
            play_file(&path, volume);
        }
    });
}

/// Loads the cues the Talk keys use, so the first take's chime plays with no
/// setup either. Returns at once; macOS only (elsewhere there is nothing to
/// load).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn preload() {
    #[cfg(target_os = "macos")]
    std::thread::spawn(|| {
        for cue in [Cue::Start, Cue::Stop, Cue::Cancel] {
            mac::load(cue);
        }
    });
}

#[cfg(target_os = "macos")]
mod mac {
    use super::Cue;

    extern "C" {
        fn clipy_cue_load(cue: i32, bytes: *const u8, len: usize) -> i32;
        fn clipy_cue_play(cue: i32, bytes: *const u8, len: usize, volume: f32) -> i32;
    }

    pub(super) fn load(cue: Cue) -> bool {
        let wav = cue.wav();
        // SAFETY: Category 8 — FFI contract. `wav` is built into the binary
        // and outlives the process's players, which keep a no-copy view of it.
        unsafe { clipy_cue_load(cue.code(), wav.as_ptr(), wav.len()) == 1 }
    }

    /// True when the cue started playing in-process.
    pub(super) fn play(cue: Cue, volume: f32) -> bool {
        let wav = cue.wav();
        // SAFETY: Category 8 — FFI contract, as in `load`.
        unsafe { clipy_cue_play(cue.code(), wav.as_ptr(), wav.len(), volume.clamp(0.0, 1.0)) == 1 }
    }
}

/// Writes the cue to the temp folder once and returns its path. Written to
/// a scratch name and renamed, so two cues fired at once never play a file
/// that is half written.
#[cfg(not(target_os = "windows"))]
fn cue_file(cue: Cue) -> Option<std::path::PathBuf> {
    let bytes = cue.wav();
    let path = std::env::temp_dir().join(cue.file_name());
    if std::fs::metadata(&path)
        .map(|m| m.len() == bytes.len() as u64)
        .unwrap_or(false)
    {
        return Some(path);
    }
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let scratch = path.with_extension(format!("{}-{n}.tmp", std::process::id()));
    std::fs::write(&scratch, bytes).ok()?;
    if std::fs::rename(&scratch, &path).is_err() {
        let _ = std::fs::remove_file(&scratch);
        return None;
    }
    Some(path)
}

#[cfg(target_os = "macos")]
fn play_file(path: &std::path::Path, volume: f32) {
    let _ = quiet(
        std::process::Command::new("/usr/bin/afplay")
            .arg("-v")
            .arg(volume.to_string())
            .arg(path),
    )
    .status();
}

#[cfg(all(unix, not(target_os = "macos")))]
fn play_file(path: &std::path::Path, volume: f32) {
    // paplay and pw-play take a volume; aplay does not.
    let pa = ((volume.clamp(0.0, 1.0) * 65536.0) as u32).to_string();
    let players: [(&str, Vec<std::ffi::OsString>); 3] = [
        ("paplay", vec![format!("--volume={pa}").into(), path.into()]),
        (
            "pw-play",
            vec!["--volume".into(), volume.to_string().into(), path.into()],
        ),
        ("aplay", vec!["-q".into(), path.into()]),
    ];
    for (player, args) in players {
        // A player that is missing fails to spawn; try the next one.
        if let Ok(status) = quiet(std::process::Command::new(player).args(args)).status() {
            if status.success() {
                return;
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn quiet(command: &mut std::process::Command) -> &mut std::process::Command {
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
}

#[cfg(target_os = "windows")]
fn play_windows(wav: &'static [u8]) {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT};

    // SND_MEMORY: the pointer is the WAV image itself, which is 'static, and
    // the call is synchronous on this thread. SND_NODEFAULT: a sound that
    // cannot play is silent, not the default beep.
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wav.as_ptr().cast()),
            HMODULE::default(),
            SND_MEMORY | SND_NODEFAULT,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cue_is_a_short_pcm_wav() {
        for cue in [Cue::Start, Cue::Stop, Cue::Cancel] {
            let wav = cue.wav();
            assert_eq!(&wav[0..4], b"RIFF", "{cue:?}");
            assert_eq!(&wav[8..12], b"WAVE", "{cue:?}");
            // PCM, so every player (PlaySound included) can decode it.
            assert_eq!(u16::from_le_bytes([wav[20], wav[21]]), 1, "{cue:?}");
            // Under a second of 16-bit mono 44.1 kHz audio.
            assert!(wav.len() < 44_100 * 2, "{cue:?} is too long");
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn cue_file_is_written_once_with_the_full_sound() {
        let path = cue_file(Cue::Cancel).expect("written");
        assert_eq!(std::fs::read(&path).unwrap(), Cue::Cancel.wav());
        assert_eq!(cue_file(Cue::Cancel), Some(path));
    }
}
