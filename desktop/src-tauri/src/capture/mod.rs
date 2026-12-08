//! Screen + audio capture facade. Platforms:
//!   * macOS — ScreenCaptureKit (`macos`) + cpal mic (`audio`)
//!   * Windows — Windows Graphics Capture API + WASAPI loopback (`windows`)
//!   * Linux — X11 (XShm) + cpal/ALSA mic + PulseAudio/PipeWire monitor
//!     (`linux`); a Wayland session goes through the ScreenCast portal and
//!     PipeWire (`linux_wayland`)

#![allow(dead_code)]

/// Reject before asking for consent, opening devices or creating a take.
pub(crate) fn ensure_supported() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::ensure_supported()
    }
    #[cfg(not(target_os = "linux"))]
    {
        if cfg!(any(target_os = "macos", target_os = "windows")) {
            Ok(())
        } else {
            Err(crate::unsupported_on_this_platform("Capture"))
        }
    }
}

/// `ensure_supported` for async commands. On Linux the answer can wait on
/// the X server or the desktop portal, so it is worked out on a blocking
/// thread, and a "cannot record" answer is checked again rather than
/// remembered; elsewhere it is `ensure_supported`.
pub(crate) async fn ensure_supported_async() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::ensure_supported_rechecked().await
    }
    #[cfg(not(target_os = "linux"))]
    {
        ensure_supported()
    }
}

pub mod display_follow;
pub mod failure;
pub mod level;
pub mod mic_reopen;
pub mod mic_silence;
pub mod output_size;
pub mod stream_health;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "macos")]
pub mod sck_stream;

#[cfg(target_os = "macos")]
pub mod camera;

#[cfg(target_os = "macos")]
pub mod audio;

#[cfg(target_os = "macos")]
pub mod input_latency;

#[cfg(target_os = "macos")]
pub mod mic_timeline;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "windows")]
pub mod windows_camera;

#[cfg(target_os = "windows")]
pub mod windows_camera_effects;

#[cfg(target_os = "linux")]
pub mod linux;

/// The backend `recording.rs` drives on Windows and Linux: both expose the
/// same `ScreenCapturer` / `MicSupervisor` / `LoopbackCapturer` surface, so
/// one recording pump serves both.
#[cfg(target_os = "linux")]
pub use self::linux as platform;
#[cfg(target_os = "windows")]
pub use self::windows as platform;

#[cfg(target_os = "linux")]
pub mod linux_camera;

#[cfg(target_os = "linux")]
pub mod linux_wayland;

#[cfg(target_os = "linux")]
pub mod linux_global_shortcuts;
