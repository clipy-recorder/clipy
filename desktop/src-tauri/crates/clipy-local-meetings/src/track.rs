//! The meeting tracks on disk: 16 kHz mono 16-bit WAV, one per source.
//!
//! The recorder hands over each source's audio exactly as it reaches the
//! mixer: 48 kHz planar float, stamped with its position on the recording's
//! timeline. [`TrackWriter`] places every block at that position (silence
//! fills a gap, an overlap is cut), so the two tracks and the video share one
//! clock and a transcript line's time is a time in the video.
//!
//! Muted microphone audio arrives as silence (the pump zeroes it before the
//! mixer), and paused stretches never arrive, so neither is written.

use std::fs::File;
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// The rate the tracks are written at: what the speech models read.
pub const TRACK_RATE: u32 = 16_000;
/// The rate blocks arrive at.
pub const SOURCE_RATE: u32 = 48_000;
/// 48 kHz to 16 kHz.
const DECIMATION: usize = (SOURCE_RATE / TRACK_RATE) as usize;
/// The microphone track's file name in the recording folder.
pub const MIC_FILE: &str = "meeting-mic.wav";
/// The call (system audio) track's file name in the recording folder.
pub const SYSTEM_FILE: &str = "meeting-system.wav";
/// The longest silence written for one gap. A block stamped further ahead
/// than this is a clock fault, not a pause, and is placed right after the
/// audio already written instead.
const MAX_GAP_SECONDS: i64 = 6 * 60 * 60;
/// How often the header's sizes are brought up to date while recording, in
/// output samples, so a file cut off by a crash still opens at about the
/// right length.
const HEADER_EVERY: u64 = TRACK_RATE as u64 * 10;
const HEADER_BYTES: u64 = 44;

/// Low-pass filter taps for the 3:1 decimation: a 31-tap windowed sinc with
/// its cutoff at 7 kHz, under the new 8 kHz Nyquist rate.
fn taps() -> [f32; 31] {
    let mut taps = [0.0f32; 31];
    let n = taps.len();
    let mid = (n - 1) as f64 / 2.0;
    let cutoff = 7_000.0 / SOURCE_RATE as f64;
    let mut sum = 0.0;
    for (i, tap) in taps.iter_mut().enumerate() {
        let x = i as f64 - mid;
        let sinc = if x == 0.0 {
            2.0 * cutoff
        } else {
            (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
        };
        let window = 0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos();
        *tap = (sinc * window) as f32;
        sum += sinc * window;
    }
    for tap in &mut taps {
        *tap = (*tap as f64 / sum) as f32;
    }
    taps
}

/// Mono 48 kHz in, mono 16 kHz out.
struct Decimator {
    taps: [f32; 31],
    history: [f32; 31],
    at: usize,
    phase: usize,
}

impl Decimator {
    fn new() -> Self {
        Self {
            taps: taps(),
            history: [0.0; 31],
            at: 0,
            phase: 0,
        }
    }

    fn push(&mut self, sample: f32, out: &mut Vec<f32>) {
        self.history[self.at] = sample;
        self.at = (self.at + 1) % self.history.len();
        self.phase += 1;
        if self.phase < DECIMATION {
            return;
        }
        self.phase = 0;
        let n = self.history.len();
        let mut acc = 0.0f32;
        for (k, tap) in self.taps.iter().enumerate() {
            acc += tap * self.history[(self.at + k) % n];
        }
        out.push(acc);
    }
}

/// Writes one source's track while recording.
pub struct TrackWriter {
    path: PathBuf,
    out: BufWriter<File>,
    decimator: Decimator,
    /// The next 48 kHz position on the timeline this track expects.
    cursor: Option<i64>,
    /// Output samples written so far.
    written: u64,
    since_header: u64,
    scratch: Vec<f32>,
    bytes: Vec<u8>,
}

impl TrackWriter {
    /// Creates (or replaces) the file and writes a header for an empty track.
    pub fn create(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let mut out = BufWriter::new(File::create(&path)?);
        out.write_all(&header(0))?;
        Ok(Self {
            path,
            out,
            decimator: Decimator::new(),
            cursor: None,
            written: 0,
            since_header: 0,
            scratch: Vec::new(),
            bytes: Vec::new(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Seconds written so far.
    pub fn seconds(&self) -> f64 {
        self.written as f64 / TRACK_RATE as f64
    }

    /// Adds one block at `pts` (48 kHz samples since the recording's start).
    /// `channels` are planar; they are averaged to mono. Non-finite samples
    /// are written as silence.
    pub fn push(&mut self, pts: i64, channels: &[&[f32]]) -> io::Result<()> {
        let frames = channels.iter().map(|c| c.len()).min().unwrap_or(0);
        if frames == 0 {
            return Ok(());
        }
        let pts = pts.max(0);
        let cursor = *self.cursor.get_or_insert(pts.min(0));
        let mut skip = 0usize;
        if pts > cursor {
            let gap = pts - cursor;
            let gap = if gap > MAX_GAP_SECONDS * SOURCE_RATE as i64 {
                0
            } else {
                gap
            };
            self.write_silence(gap)?;
            self.cursor = Some(cursor + gap);
        } else if pts < cursor {
            skip = usize::try_from(cursor - pts).unwrap_or(usize::MAX);
        }
        if skip >= frames {
            return Ok(());
        }
        let scale = 1.0 / channels.len() as f32;
        self.scratch.clear();
        for i in skip..frames {
            let mut sum = 0.0f32;
            for channel in channels {
                let s = channel[i];
                if s.is_finite() {
                    sum += s;
                }
            }
            self.decimator.push(sum * scale, &mut self.scratch);
        }
        self.cursor = Some(self.cursor.unwrap_or(0) + (frames - skip) as i64);
        self.flush_scratch()
    }

    /// `frames` input samples of silence. Once the filter's history is all
    /// zeros its output is too, so the rest is written directly, in blocks.
    fn write_silence(&mut self, frames: i64) -> io::Result<()> {
        let through_filter = frames.min(self.decimator.history.len() as i64 * 2);
        self.scratch.clear();
        for _ in 0..through_filter {
            self.decimator.push(0.0, &mut self.scratch);
        }
        self.flush_scratch()?;
        let rest = (frames - through_filter) as u64;
        let phase = self.decimator.phase as u64 + rest;
        self.decimator.phase = (phase % DECIMATION as u64) as usize;
        let mut zeros = phase / DECIMATION as u64;
        while zeros > 0 {
            let n = zeros.min(TRACK_RATE as u64);
            self.scratch.clear();
            self.scratch.resize(n as usize, 0.0);
            self.flush_scratch()?;
            zeros -= n;
        }
        Ok(())
    }

    fn flush_scratch(&mut self) -> io::Result<()> {
        if self.scratch.is_empty() {
            return Ok(());
        }
        self.bytes.clear();
        for s in &self.scratch {
            let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
            self.bytes.extend_from_slice(&v.to_le_bytes());
        }
        self.out.write_all(&self.bytes)?;
        let n = self.scratch.len() as u64;
        self.written += n;
        self.since_header += n;
        if self.since_header >= HEADER_EVERY {
            self.since_header = 0;
            self.patch_header()?;
        }
        Ok(())
    }

    fn patch_header(&mut self) -> io::Result<()> {
        self.out.flush()?;
        let file = self.out.get_mut();
        let end = file.stream_position()?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&header(self.written))?;
        file.seek(SeekFrom::Start(end))?;
        Ok(())
    }

    /// Writes the final sizes and closes the file. Returns the seconds written.
    pub fn finish(mut self) -> io::Result<f64> {
        self.patch_header()?;
        self.out.flush()?;
        self.out.get_ref().sync_all()?;
        Ok(self.seconds())
    }
}

fn header(samples: u64) -> [u8; HEADER_BYTES as usize] {
    let data = u32::try_from(samples * 2).unwrap_or(u32::MAX - 36);
    let mut h = [0u8; HEADER_BYTES as usize];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36u32.saturating_add(data)).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    h[24..28].copy_from_slice(&TRACK_RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(TRACK_RATE * 2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// Reads a track written by [`TrackWriter`] (or any 16 kHz mono 16-bit PCM
/// WAV) as samples in -1..1. A header whose data size is missing or wrong
/// (a recording cut off by a crash) reads to the end of the file.
pub fn read_track(path: &Path) -> io::Result<Vec<f32>> {
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    parse_wav(&bytes)
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

fn parse_wav(bytes: &[u8]) -> io::Result<Vec<f32>> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(invalid("not a WAV file"));
    }
    // Where the header says the file ends.
    let riff_end =
        (u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize).saturating_add(8);
    let mut at = 12usize;
    let mut format: Option<(u16, u16, u32, u16)> = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
            as usize;
        let body = at + 8;
        if id == b"fmt " {
            if body + 16 > bytes.len() {
                return Err(invalid("WAV format chunk is cut off"));
            }
            let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
            let rate = u32::from_le_bytes([
                bytes[body + 4],
                bytes[body + 5],
                bytes[body + 6],
                bytes[body + 7],
            ]);
            format = Some((u16_at(body), u16_at(body + 2), rate, u16_at(body + 14)));
        } else if id == b"data" {
            let (kind, channels, rate, bits) =
                format.ok_or_else(|| invalid("WAV data before its format"))?;
            if kind != 1 || channels != 1 || rate != TRACK_RATE || bits != 16 {
                return Err(invalid("not a 16 kHz mono 16-bit WAV"));
            }
            let available = bytes.len() - body;
            // The header is behind the file when it says this chunk ends the
            // file but more bytes follow: TrackWriter only brings it up to
            // date every HEADER_EVERY samples, so a crash leaves it short.
            // The bytes after it are then audio. A WAV with chunks after its
            // data (a LIST chunk, say) counts them in its RIFF size, so they
            // are not read as audio.
            let stale = size < available && body.saturating_add(size + size % 2) >= riff_end;
            let len = if size == 0 || size > available || stale {
                available
            } else {
                size
            };
            return Ok(bytes[body..body + len - len % 2]
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / i16::MAX as f32)
                .collect());
        }
        at = body.saturating_add(size + size % 2);
    }
    Err(invalid("WAV file has no data"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, frames: usize, start: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                (2.0 * std::f32::consts::PI * freq * (start + i) as f32 / SOURCE_RATE as f32).sin()
                    * 0.5
            })
            .collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
    }

    #[test]
    fn writes_a_readable_16k_mono_track_at_a_third_of_the_samples() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MIC_FILE);
        let mut w = TrackWriter::create(&path).unwrap();
        let left = tone(440.0, 48_000, 0);
        w.push(0, &[&left, &left]).unwrap();
        let seconds = w.finish().unwrap();
        assert!((seconds - 1.0).abs() < 1e-6);
        let pcm = read_track(&path).unwrap();
        assert_eq!(pcm.len(), 16_000);
        // A 440 Hz tone passes the filter at about its level.
        assert!((rms(&pcm[1000..]) - 0.5 / 2f32.sqrt()).abs() < 0.02);
    }

    #[test]
    fn a_tone_above_the_new_nyquist_rate_is_filtered_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut w = TrackWriter::create(&path).unwrap();
        let high = tone(12_000.0, 48_000, 0);
        w.push(0, &[&high]).unwrap();
        w.finish().unwrap();
        let pcm = read_track(&path).unwrap();
        assert!(rms(&pcm[100..]) < 0.05, "aliasing: {}", rms(&pcm[100..]));
    }

    #[test]
    fn gaps_become_silence_and_overlaps_are_cut_so_time_matches_the_video() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut w = TrackWriter::create(&path).unwrap();
        let block = vec![0.5f32; 4_800];
        // 0..100 ms, then a block at 200 ms (gap), then one overlapping the end.
        w.push(0, &[&block]).unwrap();
        w.push(9_600, &[&block]).unwrap();
        w.push(12_000, &[&block]).unwrap();
        w.finish().unwrap();
        let pcm = read_track(&path).unwrap();
        // Ends at 200 ms + 100 ms + 50 ms (the overlapping half is cut).
        assert_eq!(pcm.len(), (9_600 + 4_800 + 2_400) / 3);
        // The gap 100..200 ms is silent (after the filter settles).
        let gap = &pcm[(4_800 / 3) + 20..(9_600 / 3) - 20];
        assert!(gap.iter().all(|s| s.abs() < 1e-3));
    }

    #[test]
    fn a_track_that_starts_late_is_padded_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut w = TrackWriter::create(&path).unwrap();
        w.push(48_000, &[&vec![0.25f32; 4_800]]).unwrap();
        w.finish().unwrap();
        assert_eq!(read_track(&path).unwrap().len(), (48_000 + 4_800) / 3);
    }

    #[test]
    fn a_wild_timestamp_does_not_write_hours_of_silence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut w = TrackWriter::create(&path).unwrap();
        w.push(0, &[&vec![0.1f32; 4_800]]).unwrap();
        w.push(i64::MAX / 2, &[&vec![0.1f32; 4_800]]).unwrap();
        w.finish().unwrap();
        assert_eq!(read_track(&path).unwrap().len(), 9_600 / 3);
    }

    #[test]
    fn non_finite_samples_are_silence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut w = TrackWriter::create(&path).unwrap();
        w.push(0, &[&vec![f32::NAN; 3_000]]).unwrap();
        w.finish().unwrap();
        assert!(read_track(&path).unwrap().iter().all(|s| *s == 0.0));
    }

    #[test]
    fn a_track_cut_off_before_its_header_was_updated_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut bytes = header(0).to_vec();
        for _ in 0..1_000 {
            bytes.extend_from_slice(&1000i16.to_le_bytes());
        }
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read_track(&path).unwrap().len(), 1_000);
    }

    #[test]
    fn a_track_cut_off_after_its_header_was_updated_reads_to_the_end() {
        // The header says 10 s, the file holds 15 s (#912).
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut bytes = header(160_000).to_vec();
        for _ in 0..240_000 {
            bytes.extend_from_slice(&1000i16.to_le_bytes());
        }
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read_track(&path).unwrap().len(), 240_000);
    }

    #[test]
    fn a_writer_dropped_without_finish_loses_no_audio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut w = TrackWriter::create(&path).unwrap();
        // 15 s, so the header is updated once, at 10 s, and then falls behind.
        let block = vec![0.25f32; 4_800];
        for i in 0..150 {
            w.push(i * 4_800, &[&block]).unwrap();
        }
        drop(w);
        // The header is still the one written at 10 s.
        let bytes = std::fs::read(&path).unwrap();
        let data_size = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
        assert_eq!(data_size, 160_000 * 2);
        assert_eq!(read_track(&path).unwrap().len(), 240_000);
    }

    #[test]
    fn a_torn_last_sample_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let mut bytes = header(100).to_vec();
        for _ in 0..300 {
            bytes.extend_from_slice(&1000i16.to_le_bytes());
        }
        bytes.push(0x7f);
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read_track(&path).unwrap().len(), 300);
    }

    #[test]
    fn chunks_after_the_data_are_not_read_as_audio() {
        // A finished WAV from another tool, with a LIST chunk after its data
        // that its RIFF size counts.
        let mut bytes = header(100).to_vec();
        for _ in 0..100 {
            bytes.extend_from_slice(&1000i16.to_le_bytes());
        }
        let list = b"LIST\x04\x00\x00\x00INFO";
        bytes.extend_from_slice(list);
        let riff = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff.to_le_bytes());
        assert_eq!(parse_wav(&bytes).unwrap().len(), 100);
    }

    #[test]
    fn other_formats_are_refused() {
        let mut h = header(0);
        h[24..28].copy_from_slice(&44_100u32.to_le_bytes());
        assert!(parse_wav(&h).is_err());
        assert!(parse_wav(b"nonsense").is_err());
    }
}
