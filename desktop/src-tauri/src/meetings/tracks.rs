//! The two meeting tracks, written while recording.
//!
//! The audio mixers (`LiveAudioMixer` on macOS, `WinLiveAudioMixer` on
//! Windows) hand every source block to [`MeetingTracks::push`] before mixing
//! it, at its place on the recording's timeline. The microphone goes to
//! `meeting-mic.wav` and the computer's own output (the call) to
//! `meeting-system.wav`, so after the call each side can be transcribed on
//! its own and the call side split into voices.
//!
//! A track that cannot be written is closed and logged once; the recording
//! itself never fails because of it.

use std::path::Path;

use clipy_local_meetings::track::{TrackWriter, MIC_FILE, SYSTEM_FILE};

/// Which side of the call a block is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Mic,
    Call,
}

impl Side {
    /// The mixers' own source names: `mic`, and `system_audio` (macOS) or
    /// `loopback` (Windows).
    pub(crate) fn from_label(label: &str) -> Option<Side> {
        match label {
            "mic" => Some(Side::Mic),
            "system_audio" | "loopback" => Some(Side::Call),
            _ => None,
        }
    }
}

pub(crate) struct MeetingTracks {
    mic: Option<TrackWriter>,
    call: Option<TrackWriter>,
}

impl MeetingTracks {
    /// Opens the tracks in `dir` for the sides this recording captures.
    /// `None` when neither could be created.
    pub(crate) fn create(dir: &Path, mic: bool, call: bool) -> Option<Self> {
        let open = |name: &str| match TrackWriter::create(dir.join(name)) {
            Ok(writer) => Some(writer),
            Err(error) => {
                tracing::warn!(file = name, "meeting track could not be created: {error}");
                None
            }
        };
        let tracks = Self {
            mic: if mic { open(MIC_FILE) } else { None },
            call: if call { open(SYSTEM_FILE) } else { None },
        };
        (tracks.mic.is_some() || tracks.call.is_some()).then_some(tracks)
    }

    /// One block of planar 48 kHz audio at `pts` (48 kHz samples on the
    /// recording's timeline).
    pub(crate) fn push(&mut self, side: Side, pts: i64, channels: &[&[f32]]) {
        let slot = match side {
            Side::Mic => &mut self.mic,
            Side::Call => &mut self.call,
        };
        let Some(writer) = slot.as_mut() else {
            return;
        };
        if let Err(error) = writer.push(pts, channels) {
            tracing::warn!(
                file = %writer.path().display(),
                "meeting track stopped after a write error: {error}"
            );
            if let Some(writer) = slot.take() {
                let _ = writer.finish();
            }
        }
    }

    fn finish_all(&mut self) {
        for writer in [self.mic.take(), self.call.take()].into_iter().flatten() {
            let path = writer.path().to_path_buf();
            match writer.finish() {
                Ok(seconds) => tracing::info!(
                    file = %path.display(),
                    seconds,
                    "meeting track saved"
                ),
                Err(error) => tracing::warn!(
                    file = %path.display(),
                    "meeting track could not be finished: {error}"
                ),
            }
        }
    }
}

/// The mixer is dropped when the pump ends, by Stop or by an error: the
/// tracks are closed with their final sizes then.
impl Drop for MeetingTracks {
    fn drop(&mut self) {
        self.finish_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_labels_map_to_sides() {
        assert_eq!(Side::from_label("mic"), Some(Side::Mic));
        assert_eq!(Side::from_label("system_audio"), Some(Side::Call));
        assert_eq!(Side::from_label("loopback"), Some(Side::Call));
        assert_eq!(Side::from_label("audio"), None);
    }

    #[test]
    fn writes_both_tracks_and_closes_them_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut tracks = MeetingTracks::create(dir.path(), true, true).unwrap();
            let block = vec![0.1f32; 4_800];
            tracks.push(Side::Mic, 0, &[&block, &block]);
            tracks.push(Side::Call, 4_800, &[&block, &block]);
        }
        let mic = clipy_local_meetings::track::read_track(&dir.path().join(MIC_FILE)).unwrap();
        let call = clipy_local_meetings::track::read_track(&dir.path().join(SYSTEM_FILE)).unwrap();
        assert_eq!(mic.len(), 1_600);
        assert_eq!(call.len(), 3_200);
    }

    #[test]
    fn only_the_sides_recorded_get_a_track() {
        let dir = tempfile::tempdir().unwrap();
        drop(MeetingTracks::create(dir.path(), false, true).unwrap());
        assert!(!dir.path().join(MIC_FILE).exists());
        assert!(dir.path().join(SYSTEM_FILE).exists());
        assert!(MeetingTracks::create(dir.path(), false, false).is_none());
    }
}
