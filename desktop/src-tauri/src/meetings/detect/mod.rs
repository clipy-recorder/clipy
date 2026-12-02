//! Noticing a call and offering to record it.
//!
//! Every two seconds, while meeting notes and "Offer to record calls" are
//! on, the processes using a microphone are read from the system
//! ([`macos`], [`windows`]) and given to the call detector
//! (`clipy_local_meetings::detect`). When a call starts and Clipy is not
//! recording, a notification says so and the popover opens with an offer
//! (`get_meeting_offer`, the `meeting-offer` event). "Record" turns system
//! audio on for the next recording; if that recording is still running when
//! a call app's call ends, Clipy stops it, and the meeting notes follow. A
//! call in a browser only gets a reminder: browsers let go of the microphone
//! for other reasons too.
//!
//! Nothing here reads audio, window titles or web addresses: only which
//! apps hold the microphone.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clipy_local_meetings::detect::{Accepted, App, Detector, Event, SNOOZE_MS};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;

use crate::recording::RecordingController;
use crate::types::RecordingPhase;

/// Sent to the popover when a call starts (payload: [`OfferDto`]) and when
/// the offer is gone (payload: null).
pub(crate) const EVENT_MEETING_OFFER: &str = "meeting-offer";
const POLL: Duration = Duration::from_secs(2);
const IDLE_POLL: Duration = Duration::from_secs(5);
/// An unanswered offer goes away after this long.
const OFFER_FOR: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferDto {
    pub app_key: &'static str,
    pub app_name: &'static str,
    /// A browser holds the microphone: probably a web call.
    pub browser: bool,
}

struct State {
    detector: Detector,
    /// The call app in a call now, for `meeting-call.json`.
    current: Option<&'static App>,
    offer: Option<(OfferDto, Instant)>,
    /// The user chose Record for a call: stop that call's recording when the
    /// call ends.
    accepted: Accepted,
}

fn state() -> &'static Mutex<State> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            detector: Detector::new(),
            current: None,
            offer: None,
            accepted: Accepted::default(),
        })
    })
}

/// The app in a call right now, as named to the user.
pub(crate) fn current_call_app() -> Option<&'static str> {
    state().lock().current.map(|a| a.name)
}

fn mic_clients() -> Vec<String> {
    #[cfg(target_os = "macos")]
    return macos::mic_clients();
    #[cfg(target_os = "windows")]
    return windows::mic_clients();
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn recording_phase(app: &AppHandle) -> Option<RecordingPhase> {
    app.try_state::<RecordingController>()
        .map(|rec| rec.dto().phase)
}

fn is_recording(app: &AppHandle) -> bool {
    matches!(
        recording_phase(app),
        Some(RecordingPhase::Countdown | RecordingPhase::Recording | RecordingPhase::Paused)
    )
}

/// The id of the recording in flight, once it has one.
fn recording_in_flight(app: &AppHandle) -> Option<String> {
    let dto = app.try_state::<RecordingController>()?.dto();
    match dto.phase {
        RecordingPhase::Countdown | RecordingPhase::Recording | RecordingPhase::Paused => {
            dto.recording_id
        }
        _ => None,
    }
}

pub(crate) fn spawn(app: AppHandle) {
    let result = std::thread::Builder::new()
        .name("clipy-call-detect".into())
        .spawn(move || loop {
            if !super::offer_on_call(&app) {
                let mut s = state().lock();
                s.detector = Detector::new();
                s.current = None;
                s.accepted.clear();
                let had_offer = s.offer.take().is_some();
                drop(s);
                if had_offer {
                    let _ = app.emit(EVENT_MEETING_OFFER, None::<OfferDto>);
                }
                std::thread::sleep(IDLE_POLL);
                continue;
            }
            let clients = mic_clients();
            let refs: Vec<&str> = clients.iter().map(String::as_str).collect();
            let recording = is_recording(&app);
            let in_flight = recording_in_flight(&app);
            let (event, cleared_offer) = {
                let mut s = state().lock();
                let event = s.detector.observe(now_ms(), &refs, recording);
                s.current = s.detector.current();
                s.accepted.observe(in_flight.as_deref());
                let mut cleared = false;
                if s.offer
                    .as_ref()
                    .is_some_and(|(_, at)| at.elapsed() >= OFFER_FOR || recording)
                {
                    s.offer = None;
                    cleared = true;
                }
                (event, cleared)
            };
            if cleared_offer {
                let _ = app.emit(EVENT_MEETING_OFFER, None::<OfferDto>);
            }
            match event {
                Some(Event::Started(call)) => offer(&app, call),
                Some(Event::Ended(call)) => ended(&app, call, in_flight.as_deref()),
                None => {}
            }
            std::thread::sleep(POLL);
        });
    if let Err(error) = result {
        tracing::warn!("call detection could not start: {error}");
    }
}

fn offer(app: &AppHandle, call: &'static App) {
    let dto = OfferDto {
        app_key: call.key,
        app_name: call.name,
        browser: call.kind == clipy_local_meetings::detect::Kind::Browser,
    };
    tracing::info!(app = call.key, "call detected; offering to record");
    state().lock().offer = Some((dto.clone(), Instant::now()));
    let body = if dto.browser {
        format!(
            "{} is using your microphone. Record the call for meeting notes?",
            call.name
        )
    } else {
        format!("A {} call started. Record it for meeting notes?", call.name)
    };
    let _ = app
        .notification()
        .builder()
        .title("Clipy")
        .body(body)
        .show();
    let _ = app.emit(EVENT_MEETING_OFFER, Some(dto));
    crate::tray::show_main_raw(app);
}

fn ended(app: &AppHandle, call: &'static App, recording: Option<&str>) {
    let stop = {
        let mut s = state().lock();
        let had_offer = s.offer.take().is_some();
        let stop = s.accepted.call_ended(call.key, recording);
        if had_offer {
            let _ = app.emit(EVENT_MEETING_OFFER, None::<OfferDto>);
        }
        stop
    };
    if !stop {
        return;
    }
    // A browser lets go of the microphone for more than calls (a tab
    // muted, a site that releases it while you are muted), so it never
    // stops the recording by itself: it only says so.
    if call.kind == clipy_local_meetings::detect::Kind::Browser {
        let _ = app
            .notification()
            .builder()
            .title("Clipy")
            .body(format!(
                "{} stopped using your microphone. Stop the recording when the call is over.",
                call.name
            ))
            .show();
        return;
    }
    tracing::info!(app = call.key, "call ended; stopping the meeting recording");
    let _ = app
        .notification()
        .builder()
        .title("Clipy")
        .body(format!(
            "The {} call ended. Clipy stopped the recording and is writing your meeting notes.",
            call.name
        ))
        .show();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let rec = app.state::<RecordingController>();
        if let Err(error) = rec.stop(&app).await {
            if !crate::recording::is_benign_stop_error(&error) {
                tracing::warn!("stopping the meeting recording failed: {error:#}");
            }
        }
    });
}

/// The offer standing now, for a popover that opens after the event.
pub(crate) fn current_offer() -> Option<OfferDto> {
    let s = state().lock();
    s.offer
        .as_ref()
        .filter(|(_, at)| at.elapsed() < OFFER_FOR)
        .map(|(dto, _)| dto.clone())
}

/// Record: remember to stop when this call ends. Not now: no offers for this
/// app for half an hour.
pub(crate) fn answer(app: &AppHandle, record: bool) -> Result<(), String> {
    let mut s = state().lock();
    let Some((offer, _)) = s.offer.take() else {
        return Ok(());
    };
    if record {
        s.accepted.accept(offer.app_key);
    } else {
        s.detector.snooze(offer.app_key, now_ms() + SNOOZE_MS);
    }
    drop(s);
    let _ = app.emit(EVENT_MEETING_OFFER, None::<OfferDto>);
    Ok(())
}
