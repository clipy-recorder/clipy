//! Fragmented MP4 encoder built on ffmpeg-next.
//!
//! Replaces the previous `AvWriter` (cidre/AVAssetWriter) pipeline. SCK
//! still delivers `cm::SampleBuf`s; conversion into `ffmpeg::frame::*`
//! happens at the boundary in `recording.rs`. This module owns the
//! libavcodec encoders + libavformat muxer and writes a streamable
//! fragmented MP4 the existing tail-and-upload pipeline can ship.
//!
//! Why ffmpeg, not AVAssetWriter:
//!   - AVAssetWriter rejected our system-audio sample buffers with
//!     OSStatus -16341 in subtle ways every iteration of the rebuild
//!     hit a different sharp edge (timescale mixing, planar layout,
//!     channel layout descriptors).
//!   - libavcodec's `h264_videotoolbox` is the same VideoToolbox encoder
//!     AVAssetWriter wraps internally, but we drive it ourselves with
//!     explicit PTS so AVAssetWriter's session/timebase rules don't
//!     apply.
//!   - libavcodec's `aac` encoder accepts planar f32 PCM once live
//!     capture chunks are batched into its required frame size.
//!
//! Streamability comes from the muxer flags:
//!   `movflags = +frag_keyframe+empty_moov+default_base_moof`
//!   `frag_duration = 1_000_000` (1 second in microseconds)
//!
//! That writes [ftyp][empty moov][moof+mdat]... with one fragment per
//! second — exactly the shape the streaming uploader has been tailing.

#![allow(dead_code)]

use std::collections::{HashSet, VecDeque};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{anyhow, bail, Result};
#[cfg(target_os = "macos")]
use cidre::{cat, cm, cv};
use ffmpeg::{
    codec::{self, codec::Codec, encoder},
    format::{self, Pixel, Sample},
    frame, software, ChannelLayout, Dictionary, Rational,
};

/// Video-track time base (microseconds). All `frame::Video` PTS values
/// are integers in this base.
pub const VIDEO_TIME_BASE: i32 = 1_000_000;

/// Audio sample rate (Hz). Encoder + muxer work in `(1, SAMPLE_RATE)`
/// time base so audio PTS == cumulative-samples-since-start.
pub const SAMPLE_RATE: i32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
const FRAGMENTED_MP4_TRAILER_ERRNOS: &[i32] = &[110, 300];
/// How far the silent audio prefill trails the newest video frame. Real audio
/// that reaches the encoder later than this behind video would lose its
/// overlapping start, so it is kept well above the pumps' audio latency
/// (tens of milliseconds) while still keeping the audio track interleaved.
const SILENCE_PREFILL_LAG_US: i64 = 2_000_000;
/// Largest run of silence the prefill appends before encoding it: one second.
const SILENCE_PAD_CHUNK_SAMPLES: i64 = SAMPLE_RATE as i64;

#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate_bps: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 30,
            video_bitrate_bps: 3_500_000,
        }
    }
}

pub struct Mp4Encoder {
    output: format::context::Output,
    video: VideoLane,
    audio: AudioLane,
    finished: bool,
    /// See `enable_silence_prefill`. Off by default.
    silence_prefill: bool,
    /// Newest video PTS queued, in `VIDEO_TIME_BASE`.
    last_video_pts_us: Option<i64>,
    /// One video frame at the configured rate, in `VIDEO_TIME_BASE`.
    frame_interval_us: i64,
    /// The file, for `write_movie_duration`.
    #[cfg(target_os = "linux")]
    path: std::path::PathBuf,
}

// SAFETY: ffmpeg's context types wrap raw pointers, so the compiler
// won't auto-derive `Send`. The encoders, format context, and packets
// are designed to be moved between threads (just not concurrently
// accessed) — same pattern Cap.so's `MP4Encoder` and Rust ffmpeg-next
// projects rely on. We only ever own one `Mp4Encoder` per recording
// and call its methods from a single tokio task.
unsafe impl Send for Mp4Encoder {}

struct VideoLane {
    encoder: encoder::Video,
    /// The H.264 encoder in use, e.g. `h264_nvenc` or `libx264`.
    codec_name: &'static str,
    stream_index: usize,
    /// Encoder time base = `(1, VIDEO_TIME_BASE)`.
    time_base: Rational,
    /// Pixel-format converter. SCK gives us BGRA; the videotoolbox
    /// encoder accepts NV12 cleanly on Apple Silicon.
    converter: Option<software::scaling::Context>,
    /// Only for frames whose size differs from the configured one: scales
    /// them to fit and letterboxes them (see `queue`). Built on first need.
    resizer: Option<FrameResizer>,
    /// Frames that went through `resizer`.
    rescaled_frames: u64,
    packet: ffmpeg::Packet,
    width: u32,
    height: u32,
    /// Newest frame PTS sent to the encoder, after `normalize_input_pts`.
    last_input_pts: Option<i64>,
    /// DTS of the newest packet the muxer accepted, in the stream time base.
    last_written_dts: Option<i64>,
    /// Frame PTS values moved forward because they tied or went backwards.
    input_pts_corrections: u64,
    /// Packets whose pts or dts `sanitize_video_ts` had to change.
    packet_ts_corrections: u64,
    /// Packets the muxer still refused as invalid, skipped instead of
    /// failing the take.
    dropped_packets: u64,
    /// Watches a hardware encoder's output during the take
    /// (`encoder_health`). `None` for libx264 and VideoToolbox, which keep
    /// their old behaviour.
    output_check: Option<OutputCheck>,
    /// Whether the encoder passed the round-trip self-test before the take.
    self_tested: bool,
    /// Encoders passed over for this take, as `name:reason` slugs.
    skipped: Vec<String>,
    /// Marks a hardware encoder live for crash retirement
    /// (`encoder_guard`). Declared after `encoder` so it drops after the
    /// encoder has been freed.
    _live: Option<crate::encoder_guard::LiveEncoder>,
}

/// What a hardware encoder's output has looked like so far in a take.
struct OutputCheck {
    health: crate::encoder_health::OutputHealth,
    packets: crate::h264_bitstream::PacketChecker,
    /// The header written into the file's `avcC`.
    header: Vec<u8>,
}

/// How the take's video encoder was chosen and how its output went, for the
/// recording diagnostics and funnel events.
#[derive(Debug, Clone, Default)]
pub struct VideoEncoderReport {
    pub name: &'static str,
    /// It passed the round-trip self-test before the take (hardware only).
    pub self_tested: bool,
    /// Encoders passed over, as `name:reason` slugs (`h264_nvenc:not_built`,
    /// `h264_amf:self_test_failed`, `h264_mf:off_crash`, ...).
    pub skipped: Vec<String>,
    /// Bad results from its output during the take (`encoder_health`).
    pub bad_output: u64,
    /// The first kind of bad result, as a slug.
    pub first_bad_output: Option<&'static str>,
    /// Its output turned bad, so later takes skip it until the next update.
    pub retired: bool,
}

/// Scales a frame of one size into the encoder's size, keeping its aspect
/// ratio, with black bars filling the rest (as Cap does for a display whose
/// size changed mid-take).
struct FrameResizer {
    source: (Pixel, u32, u32),
    fit: FitRect,
    scaler: software::scaling::Context,
}

/// Where a scaled frame sits inside the encoder's frame. Every value is
/// even, so the NV12 chroma plane lines up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FitRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// The largest rectangle with the source's aspect ratio that fits in the
/// destination, centred.
fn fit_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> FitRect {
    let even = |v: u64| ((v.min(u64::from(u32::MAX)) as u32) & !1).max(2);
    let (src_w, src_h) = (u64::from(src_w.max(1)), u64::from(src_h.max(1)));
    let (dw, dh) = (u64::from(dst_w), u64::from(dst_h));
    let (width, height) = if src_w * dh >= src_h * dw {
        (dw, (src_h * dw + src_w / 2) / src_w)
    } else {
        ((src_w * dh + src_h / 2) / src_h, dh)
    };
    let width = even(width).min((dst_w & !1).max(2));
    let height = even(height).min((dst_h & !1).max(2));
    FitRect {
        x: (dst_w.saturating_sub(width) / 2) & !1,
        y: (dst_h.saturating_sub(height) / 2) & !1,
        width,
        height,
    }
}

/// Copy an NV12 frame into a black NV12 frame of `dst_w` x `dst_h` at `fit`.
fn letterbox_nv12(src: &frame::Video, dst_w: u32, dst_h: u32, fit: FitRect) -> frame::Video {
    let mut out = frame::Video::new(Pixel::NV12, dst_w, dst_h);
    // Video-range black: Y 16, Cb/Cr 128.
    out.data_mut(0).fill(16);
    out.data_mut(1).fill(128);
    let (x, y, w, h) = (
        fit.x as usize,
        fit.y as usize,
        fit.width as usize,
        fit.height as usize,
    );
    for plane in 0..2 {
        let rows = if plane == 0 { h } else { h / 2 };
        let top = if plane == 0 { y } else { y / 2 };
        let src_stride = src.stride(plane);
        let dst_stride = out.stride(plane);
        let src_data = src.data(plane);
        let dst_data = out.data_mut(plane);
        for row in 0..rows {
            let s = row * src_stride;
            let d = (top + row) * dst_stride + x;
            dst_data[d..d + w].copy_from_slice(&src_data[s..s + w]);
        }
    }
    out
}

struct AudioLane {
    encoder: encoder::Audio,
    stream_index: usize,
    /// Encoder time base = `(1, SAMPLE_RATE)`.
    time_base: Rational,
    packet: ffmpeg::Packet,
    buffer: AudioFrameBuffer,
}

impl Mp4Encoder {
    /// One-time global init; ffmpeg-next is safe to call this repeatedly.
    pub fn init_global() {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| {
            let _ = ffmpeg::init();
        });
    }

    pub fn open(path: &Path, cfg: Config) -> Result<Self> {
        let all = video_encoder_candidates(std::env::consts::OS);
        let candidates = usable_video_encoders(all);
        let mut encoder = Self::open_with_encoders(path, cfg, &candidates)?;
        let off = all
            .iter()
            .filter(|name| !candidates.contains(name))
            .map(|name| {
                let reason = crate::encoder_guard::disabled_reason(name).unwrap_or("unknown");
                format!("{name}:off_{reason}")
            });
        encoder.video.skipped.splice(0..0, off);
        Ok(encoder)
    }

    /// `open`, trying only `candidates` for the video track, in order.
    pub(crate) fn open_with_encoders(
        path: &Path,
        cfg: Config,
        candidates: &[&'static str],
    ) -> Result<Self> {
        Self::init_global();

        let path_str = path
            .to_str()
            .ok_or_else(|| anyhow!("encoder output path is not valid UTF-8"))?;

        // `format::output_as` lets us force the muxer to "mp4" regardless
        // of the file extension (we end up writing MP4 bytes under a
        // `.mp4` name; the streaming server treats it as opaque bytes).
        let mut output =
            format::output_as(path_str, "mp4").map_err(|e| anyhow!("format::output_as: {e:?}"))?;

        // mp4 muxer demands SPS/PPS in `extradata` (avcC box), not inline
        // in packets. Encoders must opt into this via the GLOBAL_HEADER
        // flag, gated on the muxer reporting that it expects it.
        let global_header = output
            .format()
            .flags()
            .contains(format::Flags::GLOBAL_HEADER);

        let video = VideoLane::open(&mut output, &cfg, global_header, candidates)?;
        let audio = AudioLane::open(&mut output, global_header)?;

        // Fragmented-MP4 muxer flags. These must be set on `write_header`
        // via the options dict — the muxer reads them once and bakes
        // the file shape decision in for the rest of the run.
        // Stock streaming-MP4 combo: empty moov at the start, fragments
        // emitted at every keyframe. We skip the optional mfra/tfra/mfro
        // trailer because the file is tailed while recording and those
        // footer indexes are not needed for playback from moof/mdat
        // fragments. On macOS/ffmpeg 7 the trailer write can otherwise
        // return a bogus OS error after all media packets are already
        // flushed.
        let mut opts = Dictionary::new();
        opts.set(
            "movflags",
            "+frag_keyframe+empty_moov+default_base_moof+skip_trailer",
        );
        // The streaming uploader tails this file — fragment cadence IS the
        // upload latency. frag_keyframe alone cuts only at GOP boundaries
        // (2 s), and movenc buffers the open fragment in memory, so bytes
        // reached disk in 2 s bursts. frag_duration cuts at ~1 s even
        // mid-GOP, and flush_packets pushes each finished fragment through
        // the avio buffer immediately instead of at the next 32 KiB fill.
        opts.set("frag_duration", "1000000");
        opts.set("flush_packets", "1");

        output
            .write_header_with(opts)
            .map_err(|e| anyhow!("write_header_with: {e:?}"))?;

        tracing::debug!(
            path = %path_str,
            width = cfg.width,
            height = cfg.height,
            fps = cfg.fps,
            video_bitrate_bps = cfg.video_bitrate_bps,
            sample_rate = SAMPLE_RATE,
            audio_channels = AUDIO_CHANNELS,
            "MP4 encoder initialised (fragmented)"
        );

        Ok(Self {
            output,
            video,
            audio,
            finished: false,
            silence_prefill: false,
            last_video_pts_us: None,
            frame_interval_us: VIDEO_TIME_BASE as i64 / i64::from(cfg.fps.max(1)),
            #[cfg(target_os = "linux")]
            path: path.to_path_buf(),
        })
    }

    /// Never leave the audio track without packets.
    ///
    /// The AAC track is always declared, but silence used to be written only
    /// into gaps BETWEEN real audio frames. A take where no audio frame ever
    /// arrived (mic off or failed, and WASAPI loopback idle because nothing
    /// played) ended with a zero-packet track, and one where audio stopped
    /// (loopback with nothing playing) ended its track early. With this on,
    /// whenever audio falls more than `SILENCE_PREFILL_LAG_US` behind the
    /// newest video frame the gap is filled with silence, and `finish` fills
    /// the track to the end of the video. Real audio that arrives inside the
    /// lag window lands exactly as before.
    pub fn enable_silence_prefill(&mut self) {
        self.silence_prefill = true;
    }

    fn prefill_audio_silence_to_us(&mut self, target_us: i64) {
        if !self.silence_prefill || target_us <= 0 {
            return;
        }
        let target_samples =
            target_us.saturating_mul(SAMPLE_RATE as i64) / VIDEO_TIME_BASE as i64;
        if let Err(err) = self.audio.pad_silence_to(&mut self.output, target_samples) {
            // Never let the prefill cost a video frame: give up on it and
            // leave the audio track to real audio, as before.
            tracing::warn!("silent audio prefill failed; turning it off: {err:#}");
            self.silence_prefill = false;
        }
    }

    /// Compute a video PTS in the encoder's time base from a duration
    /// since recording start. Callers anchor `since_start` to whatever
    /// origin they like (typically the first SCK video frame).
    pub fn video_pts(since_start: std::time::Duration) -> i64 {
        (since_start.as_secs_f64() * VIDEO_TIME_BASE as f64) as i64
    }

    /// Compute an audio PTS in the encoder's time base (sample-rate).
    pub fn audio_pts(since_start: std::time::Duration) -> i64 {
        (since_start.as_secs_f64() * SAMPLE_RATE as f64) as i64
    }

    /// Frames whose size differed from the encoder's and were scaled to fit.
    /// The H.264 encoder this take uses, e.g. `h264_nvenc` or `libx264`.
    pub fn video_encoder_name(&self) -> &'static str {
        self.video.codec_name
    }

    pub fn rescaled_video_frames(&self) -> u64 {
        self.video.rescaled_frames
    }

    /// Video timestamps corrected so far: frame PTS moved forward before
    /// encoding, plus packets whose pts or dts were fixed before muxing.
    pub fn video_ts_corrections(&self) -> u64 {
        self.video.input_pts_corrections + self.video.packet_ts_corrections
    }

    /// Video packets the muxer refused as invalid and that were skipped.
    pub fn video_packets_dropped(&self) -> u64 {
        self.video.dropped_packets
    }

    /// How the video encoder was chosen and how its output went so far.
    pub fn video_report(&self) -> VideoEncoderReport {
        let check = self.video.output_check.as_ref();
        VideoEncoderReport {
            name: self.video.codec_name,
            self_tested: self.video.self_tested,
            skipped: self.video.skipped.clone(),
            bad_output: check.map_or(0, |c| c.health.bad_total()),
            first_bad_output: check.and_then(|c| c.health.first_bad()).map(|b| b.as_str()),
            retired: check.is_some_and(|c| c.health.tripped()),
        }
    }

    pub fn queue_video(&mut self, frame: frame::Video) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        let pts = frame.pts();
        self.video.queue(&mut self.output, frame)?;
        if let Some(pts) = pts {
            self.last_video_pts_us = Some(self.last_video_pts_us.map_or(pts, |last| last.max(pts)));
            self.prefill_audio_silence_to_us(pts.saturating_sub(SILENCE_PREFILL_LAG_US));
        }
        Ok(())
    }

    pub fn queue_audio(&mut self, frame: frame::Audio) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        self.audio.queue(&mut self.output, frame)
    }

    /// Flush both encoders, write the trailer, close the file. Idempotent.
    pub fn finish(&mut self) -> Result<()> {
        if self.finished {
            return Ok(());
        }
        self.finished = true;

        if let Some(last_video_pts_us) = self.last_video_pts_us {
            // Fill the track to the end of the video so it is as long as the
            // take, whether audio never arrived or stopped early.
            self.prefill_audio_silence_to_us(
                last_video_pts_us.saturating_add(self.frame_interval_us),
            );
        }
        // A failed flush loses at most the tail of its track: every fragment
        // before it is already on disk. So it never stops the other track's
        // flush or the trailer, which would cost the last second of both.
        if let Err(err) = self.video.flush(&mut self.output) {
            tracing::error!(
                encoder = self.video.codec_name,
                "video flush failed; finishing the audio track and the file anyway: {err:#}"
            );
        }
        if let Err(err) = self.audio.flush(&mut self.output) {
            tracing::error!("audio flush failed; finishing the file anyway: {err:#}");
        }
        if self.video_ts_corrections() > 0 || self.video.dropped_packets > 0 {
            tracing::info!(
                encoder = self.video.codec_name,
                input_pts_corrections = self.video.input_pts_corrections,
                packet_ts_corrections = self.video.packet_ts_corrections,
                dropped_packets = self.video.dropped_packets,
                "video timestamps corrected during the take"
            );
        }
        if let Err(err) = self.output.write_trailer() {
            if is_fragmented_mp4_trailer_error(err) {
                tracing::warn!(
                    "fragmented MP4 trailer write failed after media data was flushed; \
                     treating as non-fatal: {err:?}"
                );
            } else {
                return Err(anyhow!("write_trailer: {err:?}"));
            }
        }
        #[cfg(target_os = "linux")]
        self.write_movie_duration();
        Ok(())
    }

    /// Give the finished file its real length in `mvhd`, which `empty_moov`
    /// left at 0 (see `mp4_boxes::set_movie_duration`). GStreamer, the
    /// library and viewer player on Linux, reads only that. Best effort: the
    /// take plays either way.
    #[cfg(target_os = "linux")]
    fn write_movie_duration(&self) {
        let video_end_us = self
            .last_video_pts_us
            .map_or(0, |pts| pts.saturating_add(self.frame_interval_us));
        let audio_end_us = self.audio.buffer.next_sample_pts.unwrap_or(0)
            * i64::from(VIDEO_TIME_BASE)
            / i64::from(SAMPLE_RATE);
        let duration_ms = u64::try_from(video_end_us.max(audio_end_us) / 1000).unwrap_or(0);
        if duration_ms == 0 {
            return;
        }
        let result = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.path)
            .and_then(|mut file| {
                let len = file.metadata()?.len();
                crate::mp4_boxes::set_movie_duration(&mut file, len, duration_ms)
            });
        match result {
            Ok(true) => {}
            Ok(false) => tracing::warn!("MP4 has no movie header to give its duration"),
            Err(err) => tracing::warn!("could not write the MP4 duration: {err}"),
        }
    }
}

fn is_fragmented_mp4_trailer_error(err: ffmpeg::Error) -> bool {
    matches!(
        err,
        ffmpeg::Error::Other { errno }
            if FRAGMENTED_MP4_TRAILER_ERRNOS.contains(&errno)
                || FRAGMENTED_MP4_TRAILER_ERRNOS.contains(&-errno)
    )
}

impl Drop for Mp4Encoder {
    fn drop(&mut self) {
        if !self.finished {
            if let Err(err) = self.finish() {
                tracing::warn!(
                    "Mp4Encoder dropped without explicit finish; trailer write failed: {err:#}"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Video lane
// ---------------------------------------------------------------------------

impl VideoLane {
    fn open(
        output: &mut format::context::Output,
        cfg: &Config,
        global_header: bool,
        candidates: &[&'static str],
    ) -> Result<Self> {
        // Hardware first (VideoToolbox on macOS; NVENC, QSV, AMF or Media
        // Foundation on Windows), libx264 last: see `open_best_video_encoder`.
        // Every candidate takes NV12; SCK and WGC deliver BGRA, so the
        // converter below runs on every path. (It is cheap and runs on the
        // CPU, where the captured frames already are.)
        let encoder_format = Pixel::NV12;
        let OpenedVideoEncoder {
            codec,
            name: codec_name,
            encoder: video_encoder,
            live,
            skipped,
            parameter_sets,
        } = open_best_video_encoder(cfg, global_header, candidates)?;
        let self_tested = needs_self_test(codec_name);
        let output_check = self_tested.then(|| {
            // The header the file gets: the encoder's own, or the one its
            // test frames carried when it has none (below).
            let header = parameter_sets
                .clone()
                .unwrap_or_else(|| encoder_extradata(&video_encoder).to_vec());
            OutputCheck {
                health: crate::encoder_health::OutputHealth::default(),
                packets: crate::h264_bitstream::PacketChecker::new(&header),
                header,
            }
        });

        let mut stream = output.add_stream(codec)?;
        let stream_index = stream.index();
        stream.set_time_base(Rational::new(1, VIDEO_TIME_BASE));
        stream.set_parameters(&video_encoder);
        if let Some(extradata) = parameter_sets {
            // The encoder gave no SPS/PPS as extradata (Intel's Media
            // Foundation encoder): hand the muxer the ones its test frame
            // carried, or the moov's avcC is written empty and nothing can
            // open the take. See `avcc`.
            set_stream_extradata(&mut stream, &extradata)?;
            tracing::info!(
                encoder = codec_name,
                bytes = extradata.len(),
                "video encoder gave no extradata; using the parameter sets from its test frame"
            );
        }

        let converter = software::converter((cfg.width, cfg.height), Pixel::BGRA, encoder_format)
            .map_err(|e| anyhow!("BGRA → NV12 converter init: {e:?}"))?;

        Ok(Self {
            encoder: video_encoder,
            codec_name,
            stream_index,
            time_base: Rational::new(1, VIDEO_TIME_BASE),
            converter: Some(converter),
            resizer: None,
            rescaled_frames: 0,
            packet: ffmpeg::Packet::empty(),
            width: cfg.width,
            height: cfg.height,
            last_input_pts: None,
            last_written_dts: None,
            input_pts_corrections: 0,
            packet_ts_corrections: 0,
            dropped_packets: 0,
            output_check,
            self_tested,
            skipped,
            _live: live,
        })
    }

    /// One healthy packet from a hardware encoder.
    fn note_good_output(&mut self) {
        if let Some(check) = self.output_check.as_mut() {
            check.health.good();
        }
    }

    /// One bad result from a hardware encoder. Past the threshold the
    /// encoder is retired for later takes; this take carries on as before.
    fn note_bad_output(&mut self, what: crate::encoder_health::BadOutput) {
        let Some(check) = self.output_check.as_mut() else {
            return;
        };
        if !check.health.bad(what) {
            return;
        }
        let newly_retired = crate::encoder_guard::retire_bad_output(self.codec_name);
        tracing::error!(
            encoder = self.codec_name,
            first_bad = check.health.first_bad().map(|b| b.as_str()),
            latest_bad = what.as_str(),
            bad_in_window = check.health.bad_in_window(),
            newly_retired,
            "hardware video encoder output turned bad; this take keeps recording and later takes skip it until the next update"
        );
    }

    fn queue(&mut self, output: &mut format::context::Output, frame: frame::Video) -> Result<()> {
        let size_matches = frame.width() == self.width && frame.height() == self.height;
        let mut frame_to_send = if !size_matches && self.converter.is_some() {
            // The converter and the encoder are fixed at the configured
            // size, so a frame of another size used to fail here, and every
            // frame after it too. Scale it to fit instead.
            self.resize(frame)?
        } else if let Some(conv) = self.converter.as_mut() {
            // Only convert if the inbound frame isn't already in the
            // encoder's format. The recording.rs side will normally feed
            // BGRA; smoke tests construct frames in the encoder format
            // directly to skip this step.
            if frame.format() != self.encoder.format() {
                let mut converted = frame::Video::empty();
                conv.run(&frame, &mut converted)
                    .map_err(|e| anyhow!("video sws_scale: {e:?}"))?;
                converted.set_pts(frame.pts());
                converted
            } else {
                frame
            }
        } else {
            // No converter configured: the caller is responsible for
            // handing us frames already in the encoder's format.
            frame
        };

        // A frame whose PTS ties or goes behind the previous one (irregular
        // WGC timing, or the hold-to-stop frame) moves one tick forward, so
        // the encoder only ever sees strictly increasing timestamps.
        if let Some(pts) = frame_to_send.pts() {
            let fixed = normalize_input_pts(pts, self.last_input_pts);
            if fixed != pts {
                self.input_pts_corrections += 1;
                if worth_logging(self.input_pts_corrections) {
                    tracing::warn!(
                        encoder = self.codec_name,
                        pts,
                        last_pts = ?self.last_input_pts,
                        corrections = self.input_pts_corrections,
                        "video frame PTS was not increasing; moved forward"
                    );
                }
                frame_to_send.set_pts(Some(fixed));
            }
            self.last_input_pts = Some(fixed);
        }

        if let Err(e) = self.encoder.send_frame(&frame_to_send) {
            self.note_bad_output(crate::encoder_health::BadOutput::EncodeFailed);
            return Err(anyhow!("video send_frame: {e:?}"));
        }
        self.drain(output)
    }

    /// A frame of another size than the encoder's, scaled to fit and
    /// letterboxed, in the encoder's format.
    fn resize(&mut self, frame: frame::Video) -> Result<frame::Video> {
        let source = (frame.format(), frame.width(), frame.height());
        if frame.width() < 2 || frame.height() < 2 {
            bail!("video frame too small to scale: {}x{}", source.1, source.2);
        }
        let encoder_format = self.encoder.format();
        let letterbox = encoder_format == Pixel::NV12;
        if self.resizer.as_ref().map(|r| r.source) != Some(source) {
            let fit = if letterbox {
                fit_rect(source.1, source.2, self.width, self.height)
            } else {
                FitRect {
                    x: 0,
                    y: 0,
                    width: self.width,
                    height: self.height,
                }
            };
            let scaler = software::scaling::Context::get(
                source.0,
                source.1,
                source.2,
                encoder_format,
                fit.width,
                fit.height,
                // FAST_BILINEAR visibly aliases text when downscaling.
                software::scaling::flag::Flags::BILINEAR,
            )
            .map_err(|e| anyhow!("video resize init {}x{}: {e:?}", source.1, source.2))?;
            tracing::warn!(
                frame_width = source.1,
                frame_height = source.2,
                encoder_width = self.width,
                encoder_height = self.height,
                "video frame size differs from the encoder's; scaling to fit"
            );
            self.resizer = Some(FrameResizer {
                source,
                fit,
                scaler,
            });
        }
        let resizer = self.resizer.as_mut().expect("resizer built above");
        let mut scaled = frame::Video::empty();
        resizer
            .scaler
            .run(&frame, &mut scaled)
            .map_err(|e| anyhow!("video resize sws_scale: {e:?}"))?;
        let mut out = if letterbox {
            letterbox_nv12(&scaled, self.width, self.height, resizer.fit)
        } else {
            scaled
        };
        out.set_pts(frame.pts());
        self.rescaled_frames += 1;
        Ok(out)
    }

    /// Write every packet the encoder has ready.
    ///
    /// Hardware encoders (NVENC, QSV, AMF, Media Foundation) can hand back
    /// packets whose dts does not increase, or whose pts is behind their dts,
    /// most of all with irregular capture timing; the MP4 muxer refuses those
    /// with EINVAL. So every packet's timestamps go through
    /// `sanitize_video_ts` first, and a packet the muxer still refuses as
    /// invalid is skipped (the picture recovers at the next keyframe) rather
    /// than failing the take. Follows Cap's `process_packets` in
    /// `crates/enc-ffmpeg/src/base.rs`.
    fn drain(&mut self, output: &mut format::context::Output) -> Result<()> {
        // Encoder emits packets in the encoder's time base; the muxer wants
        // them in the stream's time base.
        let stream_time_base = output
            .stream(self.stream_index)
            .ok_or_else(|| anyhow!("video stream missing"))?
            .time_base();
        loop {
            match self.encoder.receive_packet(&mut self.packet) {
                Ok(()) => {}
                Err(ffmpeg::Error::Eof) => break,
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => break,
                Err(err) => {
                    // Used to end the drain silently. Still not fatal: the
                    // next frame tries again.
                    self.note_bad_output(crate::encoder_health::BadOutput::ReceiveFailed);
                    tracing::debug!(encoder = self.codec_name, "video receive_packet: {err:?}");
                    break;
                }
            }
            let output_problem = self.inspect_packet();
            self.packet.set_stream(self.stream_index);
            self.packet.rescale_ts(self.time_base, stream_time_base);

            let (in_pts, in_dts) = (self.packet.pts(), self.packet.dts());
            let (pts, dts) = sanitize_video_ts(in_pts, in_dts, self.last_written_dts);
            if in_pts != Some(pts) || in_dts != Some(dts) {
                self.packet_ts_corrections += 1;
                if worth_logging(self.packet_ts_corrections) {
                    tracing::warn!(
                        encoder = self.codec_name,
                        pts = ?in_pts,
                        dts = ?in_dts,
                        last_dts = ?self.last_written_dts,
                        fixed_pts = pts,
                        fixed_dts = dts,
                        corrections = self.packet_ts_corrections,
                        "video packet timestamps out of order; corrected"
                    );
                }
                self.packet.set_pts(Some(pts));
                self.packet.set_dts(Some(dts));
            }

            match self.packet.write_interleaved(output) {
                Ok(()) => {
                    self.last_written_dts = Some(dts);
                    match output_problem {
                        Some(problem) => self.note_bad_output(problem),
                        None => self.note_good_output(),
                    }
                }
                Err(err) if is_invalid_argument(err) => {
                    self.note_bad_output(crate::encoder_health::BadOutput::MuxerRefused);
                    self.dropped_packets += 1;
                    if worth_logging(self.dropped_packets) {
                        tracing::warn!(
                            encoder = self.codec_name,
                            pts,
                            dts,
                            last_dts = ?self.last_written_dts,
                            dropped = self.dropped_packets,
                            "muxer refused a video packet; skipped it: {err:?}"
                        );
                    }
                }
                Err(err) => return Err(anyhow!("video write_interleaved: {err:?}")),
            }
        }
        Ok(())
    }

    fn flush(&mut self, output: &mut format::context::Output) -> Result<()> {
        self.encoder
            .send_eof()
            .map_err(|e| anyhow!("video send_eof: {e:?}"))?;
        self.drain(output)
    }

    /// What is wrong with the packet just received, for a hardware encoder:
    /// framing or a PPS the file's `avcC` lacks, or a new header the file
    /// can no longer take (its `avcC` was written when it opened).
    fn inspect_packet(&mut self) -> Option<crate::encoder_health::BadOutput> {
        use crate::encoder_health::BadOutput;
        let check = self.output_check.as_mut()?;
        let new_header = self.packet.side_data().any(|side| {
            side.kind() == ffmpeg::codec::packet::side_data::Type::NewExtraData
                && !side.data().is_empty()
                && side.data() != check.header.as_slice()
        });
        if new_header {
            return Some(BadOutput::NewHeader);
        }
        let data = self.packet.data()?;
        check.packets.check(data).err().map(BadOutput::from_packet)
    }
}

/// Timestamps for one video packet, in the stream time base, that the MP4
/// muxer will accept after a packet whose dts was `last_dts`: a missing pts
/// or dts is taken from the other, dts strictly increases (a tie or a step
/// back becomes `last_dts + 1`), and pts is never behind dts. Returns
/// `(pts, dts)`. Same rules as Cap's `process_packets` in
/// `crates/enc-ffmpeg/src/base.rs`.
pub(crate) fn sanitize_video_ts(
    pts: Option<i64>,
    dts: Option<i64>,
    last_dts: Option<i64>,
) -> (i64, i64) {
    let next_after_last = last_dts.map_or(0, |last| last.saturating_add(1));
    let (mut pts, mut dts) = match (pts, dts) {
        (Some(pts), Some(dts)) => (pts, dts),
        (Some(pts), None) => (pts, pts),
        (None, Some(dts)) => (dts, dts),
        (None, None) => (next_after_last, next_after_last),
    };
    if last_dts.is_some_and(|last| dts <= last) {
        dts = next_after_last;
    }
    if pts < dts {
        pts = dts;
    }
    (pts, dts)
}

/// A frame PTS for the encoder after one at `last_pts`: unchanged when it is
/// ahead, one tick past `last_pts` when it ties or goes back. One tick, not a
/// frame interval: a larger step would push every following frame into
/// correction too. Same rule as Cap's `normalize_input_pts` in
/// `crates/enc-ffmpeg/src/base.rs`.
pub(crate) fn normalize_input_pts(pts: i64, last_pts: Option<i64>) -> i64 {
    match last_pts {
        Some(last) if pts <= last => last.saturating_add(1),
        _ => pts,
    }
}

/// Log the first few of a repeating encoder warning, then only at powers of
/// two, so a take that corrects every packet does not flood the log.
fn worth_logging(count: u64) -> bool {
    count <= 3 || count.is_power_of_two()
}

/// EINVAL from the muxer: what it returns for a packet with timestamps it
/// will not accept.
fn is_invalid_argument(err: ffmpeg::Error) -> bool {
    matches!(
        err,
        ffmpeg::Error::Other { errno }
            if errno == ffmpeg::error::EINVAL || errno == -ffmpeg::error::EINVAL
    )
}

/// H.264 encoders to try for `os` (`std::env::consts::OS`), best first.
///
/// Windows tries NVIDIA NVENC and AMD AMF, then Media Foundation's hardware
/// encoder (Intel's, on an Intel-only PC), then libx264. The shared FFmpeg
/// build ships all of them whether or not the GPU is there, so each hardware
/// one encodes a test frame before a take uses it (`probe_video_encoder`) and
/// the first that works wins. On a laptop with two GPUs that is the discrete
/// one when it is NVIDIA.
///
/// Intel Quick Sync (`h264_qsv`) is left out: every Windows crash with heap
/// corruption freed in `av_free` had Intel's Quick Sync runtime
/// (`libmfxhw64.dll`) loaded and no other vendor's encoder, on PCs where
/// NVENC fails its test frame and Quick Sync was next.
/// Cap also tries Media Foundation before Quick Sync on Intel GPUs
/// (`crates/enc-ffmpeg/src/video/h264.rs`, `ENCODER_PRIORITY_INTEL`).
pub(crate) fn video_encoder_candidates(os: &str) -> &'static [&'static str] {
    match os {
        "macos" => &["h264_videotoolbox", "libx264"],
        "windows" => &["h264_nvenc", "h264_amf", "h264_mf", "libx264"],
        _ => &["libx264"],
    }
}

/// `candidates` without the encoders `encoder_guard` has turned off (after
/// a crash, by Clipy's server or by `CLIPY_DISABLED_VIDEO_ENCODERS`).
/// libx264 is never turned off, so a take always has an encoder.
pub(crate) fn usable_video_encoders(candidates: &[&'static str]) -> Vec<&'static str> {
    candidates
        .iter()
        .copied()
        .filter(|name| match crate::encoder_guard::disabled_reason(name) {
            Some(reason) => {
                tracing::info!(encoder = name, reason, "video encoder turned off; skipping it");
                false
            }
            None => true,
        })
        .collect()
}

/// Whether `name` must encode a test frame before a take may use it. A
/// hardware encoder can be in the build with no device behind it, or open
/// and then refuse the first frame (a driver too old, a session limit).
/// libx264 always works, and VideoToolbox is part of every Mac.
pub(crate) fn needs_probe(name: &str) -> bool {
    !matches!(name, "libx264" | "h264_videotoolbox")
}

/// `needs_probe`, plus the tests that make libx264 stand in for a hardware
/// encoder without extradata.
fn needs_self_test(name: &str) -> bool {
    needs_probe(name) || emulating_missing_extradata()
}

/// Encoder options for `name`: low latency, and a keyframe every two
/// seconds (set on the context with `set_gop`; libx264 also takes it here).
pub(crate) fn video_encoder_options(name: &str, cfg: &Config) -> Vec<(&'static str, String)> {
    let keyint = (cfg.fps * 2).to_string();
    match name {
        // Real-time mode: lower latency over the last bit of quality, the
        // right trade for live screen recording.
        "h264_videotoolbox" => vec![
            ("realtime", "true".into()),
            ("constant_bit_rate", "false".into()),
        ],
        "h264_nvenc" => vec![
            ("preset", "p4".into()),
            ("tune", "ll".into()),
            ("rc", "vbr".into()),
            ("zerolatency", "1".into()),
        ],
        "h264_qsv" => vec![("preset", "veryfast".into()), ("look_ahead", "0".into())],
        "h264_amf" => vec![
            ("usage", "lowlatency".into()),
            ("quality", "speed".into()),
            ("rc", "vbr_peak".into()),
        ],
        // Hardware only: libx264 is the software fallback.
        "h264_mf" => vec![
            ("hw_encoding", "1".into()),
            ("scenario", "display_remoting".into()),
            ("rate_control", "u_vbr".into()),
        ],
        _ => vec![
            ("preset", "ultrafast".into()),
            ("tune", "zerolatency".into()),
            ("g", keyint.clone()),
            ("keyint_min", keyint),
        ],
    }
}

/// Hardware encoders that failed at a size in this session, so later takes
/// skip them instead of probing them again.
/// An encoder name and the width and height it failed at.
type FailedEncoder = (&'static str, u32, u32);

static FAILED_VIDEO_ENCODERS: Mutex<Option<HashSet<FailedEncoder>>> = Mutex::new(None);

fn known_failed(name: &'static str, cfg: &Config) -> bool {
    FAILED_VIDEO_ENCODERS
        .lock()
        .map(|set| {
            set.as_ref()
                .is_some_and(|s| s.contains(&(name, cfg.width, cfg.height)))
        })
        .unwrap_or(false)
}

fn remember_failed(name: &'static str, cfg: &Config) {
    if let Ok(mut set) = FAILED_VIDEO_ENCODERS.lock() {
        set.get_or_insert_with(HashSet::new)
            .insert((name, cfg.width, cfg.height));
    }
}

/// The first of `candidates` that `open` accepts, with why each earlier one
/// was skipped. `available` says whether the FFmpeg build has it at all.
pub(crate) fn choose_video_encoder<T>(
    candidates: &[&'static str],
    mut available: impl FnMut(&str) -> bool,
    mut open: impl FnMut(&'static str) -> Result<T>,
) -> Result<(&'static str, T, Vec<String>)> {
    let mut skipped = Vec::new();
    for &name in candidates {
        if !available(name) {
            skipped.push(format!("{name}: not in this FFmpeg build"));
            continue;
        }
        match open(name) {
            Ok(opened) => return Ok((name, opened, skipped)),
            Err(err) => skipped.push(format!("{name}: {err:#}")),
        }
    }
    bail!("no H.264 encoder could be opened ({})", skipped.join("; "))
}

/// The chosen encoder: its codec and name, the open encoder, for a hardware
/// encoder its live marker (`encoder_guard`), which must outlive the
/// encoder, the encoders passed over on the way (`name:reason`), and the
/// SPS/PPS (Annex B) the stream needs when the encoder gave no extradata.
struct OpenedVideoEncoder {
    codec: Codec,
    name: &'static str,
    encoder: encoder::Video,
    live: Option<crate::encoder_guard::LiveEncoder>,
    skipped: Vec<String>,
    parameter_sets: Option<Vec<u8>>,
}

fn open_best_video_encoder(
    cfg: &Config,
    global_header: bool,
    candidates: &[&'static str],
) -> Result<OpenedVideoEncoder> {
    // Why each candidate was passed over, as slugs for the diagnostics.
    let passed_over = std::cell::RefCell::new(Vec::<String>::new());
    let note = |name: &str, reason: &str| passed_over.borrow_mut().push(format!("{name}:{reason}"));
    let (name, (codec, video_encoder, live, parameter_sets), skipped) = choose_video_encoder(
        candidates,
        |name| {
            let found = encoder::find_by_name(name).is_some();
            if !found {
                note(name, "not_built");
            }
            found
        },
        |name| {
            let codec = encoder::find_by_name(name).ok_or_else(|| anyhow!("not found"))?;
            let self_test = needs_self_test(name);
            if self_test && known_failed(name, cfg) {
                note(name, "failed_before");
                bail!("failed earlier in this session");
            }
            // Live from before the test frames: a driver that faults while
            // opening is blamed too. Dropped after the encoder on failure.
            let live = crate::encoder_guard::LiveEncoder::begin(name);
            let tested_header = if self_test {
                match probe_video_encoder(codec, name, cfg, global_header) {
                    Ok(header) => Some(header),
                    Err(err) => {
                        remember_failed(name, cfg);
                        note(name, "self_test_failed");
                        return Err(err);
                    }
                }
            } else {
                None
            };
            let video_encoder = match open_video_encoder(codec, name, cfg, global_header) {
                Ok(video_encoder) => video_encoder,
                Err(err) => {
                    note(name, "open_failed");
                    return Err(err);
                }
            };
            // The file's `avcC` is written from this encoder's header as soon
            // as it opens (`empty_moov`). The self-test checked a throwaway
            // session; check the take's own one too.
            let mut parameter_sets = None;
            if global_header {
                let own = encoder_extradata(&video_encoder);
                if own.is_empty() {
                    // Intel's Media Foundation encoder: use the header its
                    // test frames decoded with. With nothing to fill the
                    // avcC, nothing could open the take, so the encoder is
                    // not used at all.
                    parameter_sets = tested_header.filter(|header| !header.is_empty());
                }
                let header = parameter_sets.as_deref().unwrap_or(own);
                let problem = crate::h264_bitstream::header_problem(header)
                    .filter(|_| self_test || header.is_empty());
                if let Some(problem) = problem {
                    remember_failed(name, cfg);
                    note(name, problem.as_str());
                    bail!("its header cannot go into the file ({})", problem.as_str());
                }
            }
            Ok((codec, video_encoder, live, parameter_sets))
        },
    )?;
    tracing::info!(
        encoder = name,
        skipped = ?skipped,
        width = cfg.width,
        height = cfg.height,
        "video encoder chosen"
    );
    Ok(OpenedVideoEncoder {
        codec,
        name,
        encoder: video_encoder,
        live,
        skipped: passed_over.into_inner(),
        parameter_sets,
    })
}

/// The encoder's header (`extradata`): the SPS and PPS the MP4 muxer writes
/// into the `avcC`. Empty when it has none.
fn encoder_extradata(encoder: &encoder::Video) -> &[u8] {
    // SAFETY: reads the opened context's own buffer, which lives as long as
    // the encoder borrowed here and is not written while it is borrowed.
    unsafe {
        let ctx = encoder.as_ptr();
        let data = (*ctx).extradata;
        let size = (*ctx).extradata_size;
        if data.is_null() || size <= 0 {
            &[]
        } else {
            std::slice::from_raw_parts(data, size as usize)
        }
    }
}

/// Replace a stream's extradata, before the header is written.
fn set_stream_extradata(stream: &mut format::stream::StreamMut, data: &[u8]) -> Result<()> {
    use ffmpeg::ffi;
    let size = i32::try_from(data.len()).map_err(|_| anyhow!("extradata too large"))?;
    // SAFETY: codecpar belongs to this stream; FFmpeg frees extradata with
    // av_free, so it is allocated with av_mallocz plus the padding FFmpeg
    // requires after it.
    unsafe {
        let par = (*stream.as_mut_ptr()).codecpar;
        if par.is_null() {
            bail!("stream has no codec parameters");
        }
        let buf = ffi::av_mallocz(data.len() + ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize) as *mut u8;
        if buf.is_null() {
            bail!("out of memory for extradata");
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), buf, data.len());
        ffi::av_freep(std::ptr::addr_of_mut!((*par).extradata) as *mut std::ffi::c_void);
        (*par).extradata = buf;
        (*par).extradata_size = size;
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Tests only: open libx264 the way Intel's Media Foundation encoder
    /// behaves, with no extradata and SPS/PPS only inside keyframes.
    static EMULATE_MISSING_EXTRADATA: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn emulating_missing_extradata() -> bool {
    #[cfg(test)]
    {
        EMULATE_MISSING_EXTRADATA.with(|flag| flag.get())
    }
    #[cfg(not(test))]
    {
        false
    }
}

fn open_video_encoder(
    codec: Codec,
    name: &str,
    cfg: &Config,
    global_header: bool,
) -> Result<encoder::Video> {
    if let Ok(video) = codec.video() {
        if let Some(mut formats) = video.formats() {
            if !formats.any(|f| f == Pixel::NV12) {
                bail!("does not take NV12 frames");
            }
        }
    }
    let mut encoder_ctx = codec::context::Context::new_with_codec(codec);
    encoder_ctx.set_threading(codec::threading::Config::count(2));

    let mut video_encoder = encoder_ctx.encoder().video()?;
    if global_header && !emulating_missing_extradata() {
        video_encoder.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    video_encoder.set_width(cfg.width);
    video_encoder.set_height(cfg.height);
    video_encoder.set_format(Pixel::NV12);
    video_encoder.set_time_base(Rational::new(1, VIDEO_TIME_BASE));
    video_encoder.set_frame_rate(Some(Rational::new(cfg.fps as i32, 1)));
    video_encoder.set_bit_rate(cfg.video_bitrate_bps);
    video_encoder.set_max_bit_rate(constrained_vbr_max_bitrate(cfg.video_bitrate_bps));
    video_encoder.set_gop(cfg.fps * 2);
    // No B-frames on any encoder: a live take gains little from them, and
    // reordered packets from hardware encoders reach the muxer with dts and
    // pts the MP4 muxer refuses.
    video_encoder.set_max_b_frames(0);

    let mut options = Dictionary::new();
    for (key, value) in video_encoder_options(name, cfg) {
        options.set(key, &value);
    }
    video_encoder
        .open_with(options)
        .map_err(|e| anyhow!("open failed: {e}"))
}

/// Frames the round-trip self-test encodes.
const SELF_TEST_FRAMES: i64 = 8;
/// Packets the self-test keeps at most (8 frames give 8 to 10).
const SELF_TEST_MAX_PACKETS: usize = 64;
/// How far a decoded plane's mean may drift from the gray encoded.
const SELF_TEST_TOLERANCE: f64 = 32.0;
/// Mid gray: Y, U and V all 128.
const SELF_TEST_GRAY: u8 = 128;

/// The round-trip self-test of a hardware encoder, with a throwaway encoder
/// of the take's settings: encode a few mid-gray frames, then decode them
/// back with FFmpeg's software H.264 decoder given the encoder's header, as
/// a player reading the take's `avcC` would.
///
/// It used to encode one black frame and only check a packet came out. A
/// Windows Insider PC passed that and recorded three takes the server could
/// not decode ("non-existing PPS 2 referenced", "No start code is found").
///
/// Returns the header the frames decoded with. That is the encoder's own,
/// or, when it opens without one (Intel's Media Foundation encoder), the
/// SPS/PPS it filled in after the frames or put in its first keyframe
/// (`avcc`), which the take then writes into its `avcC`.
///
/// Fails when: no packets; there is no header from either place, or it lacks
/// an SPS or a PPS (with GLOBAL_HEADER); a header it opened with changes; a
/// packet is not framed as its header says or names a PPS it lacks; the
/// decoder errors (strict); no frame decodes; or a frame is not the gray
/// encoded (some drivers return zeroed, green output with no error).
/// Follows Cap's `hardware_encoder_self_test` and `verify_neutral_gray` in
/// `crates/enc-ffmpeg/src/video/h264.rs`; our own code.
fn probe_video_encoder(
    codec: Codec,
    name: &str,
    cfg: &Config,
    global_header: bool,
) -> Result<Vec<u8>> {
    let started = std::time::Instant::now();
    let mut probe = open_video_encoder(codec, name, cfg, global_header)?;
    let mut header = encoder_extradata(&probe).to_vec();
    let packets = encode_test_frames(&mut probe, cfg, SELF_TEST_GRAY)?;
    if global_header {
        let header_now = encoder_extradata(&probe);
        if header.is_empty() {
            header = late_header(header_now, &packets);
        } else if !header_now.is_empty() && header_now != header.as_slice() {
            // The take's encoder writes the header it opens with, so a
            // later one can no longer reach the file.
            bail!("test header changed after the first frames");
        }
        if let Some(problem) = crate::h264_bitstream::header_problem(&header) {
            bail!("test header unusable ({})", problem.as_str());
        }
    }
    drop(probe);
    let frames = round_trip_decode(&header, &packets, Some(SELF_TEST_GRAY))?;
    tracing::debug!(
        encoder = name,
        width = cfg.width,
        height = cfg.height,
        packets = packets.len(),
        frames,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "video encoder self-test passed"
    );
    Ok(header)
}

/// The header of an encoder that opened without one: what it filled in once
/// frames went through, else the SPS/PPS inside its own packets. Empty when
/// neither has both.
fn late_header(extradata: &[u8], packets: &[ffmpeg::Packet]) -> Vec<u8> {
    if crate::h264_bitstream::header_problem(extradata).is_none() {
        return extradata.to_vec();
    }
    packets
        .iter()
        .filter_map(|packet| packet.data().and_then(crate::avcc::from_annex_b))
        .find(crate::avcc::ParameterSets::is_complete)
        .map(|sets| sets.to_annex_b())
        .unwrap_or_default()
}

/// Encodes `SELF_TEST_FRAMES` flat frames (every plane `value`) and returns
/// the packets, bounded by `SELF_TEST_MAX_PACKETS`.
fn encode_test_frames(
    encoder: &mut encoder::Video,
    cfg: &Config,
    value: u8,
) -> Result<Vec<ffmpeg::Packet>> {
    fn drain(encoder: &mut encoder::Video, packets: &mut Vec<ffmpeg::Packet>) -> Result<()> {
        loop {
            let mut packet = ffmpeg::Packet::empty();
            match encoder.receive_packet(&mut packet) {
                Ok(()) => {
                    if packets.len() >= SELF_TEST_MAX_PACKETS {
                        bail!("test frames produced too many packets");
                    }
                    packets.push(packet);
                }
                Err(ffmpeg::Error::Eof) => return Ok(()),
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {
                    return Ok(())
                }
                Err(e) => bail!("test frame failed: {e}"),
            }
        }
    }

    let mut frame = frame::Video::new(Pixel::NV12, cfg.width, cfg.height);
    frame.data_mut(0).fill(value);
    frame.data_mut(1).fill(value);
    let step = (VIDEO_TIME_BASE as i64 / i64::from(cfg.fps.max(1))).max(1);
    let mut packets = Vec::new();
    for index in 0..SELF_TEST_FRAMES {
        frame.set_pts(Some(index * step));
        encoder
            .send_frame(&frame)
            .map_err(|e| anyhow!("test frame refused: {e}"))?;
        drain(encoder, &mut packets)?;
    }
    encoder
        .send_eof()
        .map_err(|e| anyhow!("test flush refused: {e}"))?;
    drain(encoder, &mut packets)?;
    if packets.is_empty() {
        bail!("test frames produced no output");
    }
    Ok(packets)
}

/// Decodes `packets` with FFmpeg's software H.264 decoder, `header` as its
/// extradata, refusing any decoder error (`AV_EF_EXPLODE`). With
/// `expect_gray`, every frame must still be that flat value. Returns the
/// frames decoded; none is an error.
fn round_trip_decode(
    header: &[u8],
    packets: &[ffmpeg::Packet],
    expect_gray: Option<u8>,
) -> Result<u32> {
    let mut checker = crate::h264_bitstream::PacketChecker::new(header);
    for (index, packet) in packets.iter().enumerate() {
        let new_header = packet.side_data().any(|side| {
            side.kind() == ffmpeg::codec::packet::side_data::Type::NewExtraData
                && !side.data().is_empty()
                && side.data() != header
        });
        if new_header {
            bail!("test packet {index} carries a new header");
        }
        if let Some(data) = packet.data() {
            if let Err(problem) = checker.check(data) {
                bail!(
                    "test packet {index} would not decode ({})",
                    problem.as_str()
                );
            }
        }
    }

    let mut decoder = open_h264_decoder(header)?;
    let mut decoded = frame::Video::empty();
    let mut frames = 0u32;
    let mut take_frames = |decoder: &mut codec::decoder::Video, frames: &mut u32| -> Result<()> {
        loop {
            match decoder.receive_frame(&mut decoded) {
                Ok(()) => {
                    *frames += 1;
                    if let Some(value) = expect_gray {
                        check_flat_frame(&decoded, value)?;
                    }
                }
                Err(ffmpeg::Error::Eof) => return Ok(()),
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {
                    return Ok(())
                }
                Err(e) => bail!("test decode failed: {e}"),
            }
        }
    };
    for packet in packets {
        decoder
            .send_packet(packet)
            .map_err(|e| anyhow!("test packet did not decode: {e}"))?;
        take_frames(&mut decoder, &mut frames)?;
    }
    decoder
        .send_eof()
        .map_err(|e| anyhow!("test decoder flush failed: {e}"))?;
    take_frames(&mut decoder, &mut frames)?;
    if frames == 0 {
        bail!("none of {} test packets decoded to a frame", packets.len());
    }
    Ok(frames)
}

/// FFmpeg's software H.264 decoder with `header` as its extradata, strict
/// about errors and single-threaded (frames come out as packets go in).
fn open_h264_decoder(header: &[u8]) -> Result<codec::decoder::Video> {
    let codec = codec::decoder::find_by_name("h264")
        .or_else(|| codec::decoder::find(codec::Id::H264))
        .ok_or_else(|| anyhow!("no software H.264 decoder in this FFmpeg build"))?;
    let mut ctx = codec::context::Context::new_with_codec(codec);
    ctx.set_threading(codec::threading::Config::count(1));
    if !header.is_empty() {
        // SAFETY: the context owns a fresh, padded av_malloc buffer from here
        // on and frees it with itself.
        unsafe {
            let padding = ffmpeg::ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
            let buf = ffmpeg::ffi::av_mallocz(header.len() + padding).cast::<u8>();
            if buf.is_null() {
                bail!("out of memory for the decoder header");
            }
            std::ptr::copy_nonoverlapping(header.as_ptr(), buf, header.len());
            let raw = ctx.as_mut_ptr();
            (*raw).extradata = buf;
            (*raw).extradata_size = header.len() as i32;
        }
    }
    let mut decoder = ctx.decoder();
    decoder.check(codec::decoder::Check::EXPLODE);
    decoder
        .video()
        .map_err(|e| anyhow!("H.264 decoder did not open: {e}"))
}

/// Fails unless every plane of `frame` averages within
/// `SELF_TEST_TOLERANCE` of `value`. Zeroed output (green) or a black frame
/// misses mid gray by far more; any working encoder keeps a flat frame.
fn check_flat_frame(frame: &frame::Video, value: u8) -> Result<()> {
    fn mean(frame: &frame::Video, plane: usize, row_bytes: usize, rows: usize) -> f64 {
        let stride = frame.stride(plane);
        let data = frame.data(plane);
        let (mut sum, mut count) = (0u64, 0u64);
        for row in 0..rows {
            let Some(line) = data.get(row * stride..row * stride + row_bytes) else {
                break;
            };
            sum += line.iter().map(|b| u64::from(*b)).sum::<u64>();
            count += row_bytes as u64;
        }
        if count == 0 {
            f64::NAN
        } else {
            sum as f64 / count as f64
        }
    }

    let (w, h) = (frame.width() as usize, frame.height() as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let means = match frame.format() {
        Pixel::YUV420P | Pixel::YUVJ420P => vec![
            mean(frame, 0, w, h),
            mean(frame, 1, cw, ch),
            mean(frame, 2, cw, ch),
        ],
        Pixel::NV12 => vec![mean(frame, 0, w, h), mean(frame, 1, w, ch)],
        // Every encoder here is asked for 8-bit 4:2:0; anything else coming
        // back is not what was asked for.
        other => bail!("test frame decoded as {other:?}"),
    };
    for (plane, m) in means.into_iter().enumerate() {
        if !m.is_finite() || (m - f64::from(value)).abs() > SELF_TEST_TOLERANCE {
            bail!("test frame plane {plane} mean {m:.1}, encoded {value}");
        }
    }
    Ok(())
}

/// Whether a finished take from `encoder` gets the post-stop decode check:
/// the hardware encoders that can be retired (Windows NVENC, AMF, Media
/// Foundation). libx264 and VideoToolbox are never checked.
pub(crate) fn self_check_wanted(encoder: &str) -> bool {
    crate::encoder_guard::can_disable(encoder)
}

/// Bytes of the take read back after Stop: whole fragments up to this.
const SELF_CHECK_BYTES: u64 = 4 * 1024 * 1024;
/// Up to this when the first fragment alone is larger.
const SELF_CHECK_HARD_BYTES: u64 = 32 * 1024 * 1024;
/// Video packets decoded at most (3 seconds at 30 fps).
const SELF_CHECK_PACKETS: u32 = 90;

/// Decodes the start of a finished take as a player would, from the file's
/// own `avcC`, with errors fatal (`AV_EF_EXPLODE`). Bounded: whole fragments
/// up to `SELF_CHECK_BYTES` and at most `SELF_CHECK_PACKETS` video packets.
///
/// The start is copied to a temporary file first and FFmpeg reads that: on
/// Windows FFmpeg opens files without delete sharing, and the uploader
/// deletes the take once `/complete` succeeds, which this must never block.
/// A file already gone is `Skipped`. Run it on a blocking thread. Follows
/// the idea of Cap's output validation (`crates/recording/src/
/// output_validation.rs`, `probe_video_can_decode`); our own code.
pub(crate) fn check_recorded_video(path: &Path) -> crate::encoder_health::SelfCheck {
    use crate::encoder_health::{self_check_verdict, SelfCheck};
    use std::io::{Read, Seek, SeekFrom, Write};

    Mp4Encoder::init_global();
    let copy = (|| -> std::io::Result<Option<(tempfile::TempDir, std::path::PathBuf)>> {
        let mut file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        let Some(keep) = crate::mp4_boxes::complete_prefix_len(
            &mut file,
            len,
            SELF_CHECK_BYTES,
            SELF_CHECK_HARD_BYTES,
        )?
        else {
            return Ok(None);
        };
        file.seek(SeekFrom::Start(0))?;
        let mut bytes = Vec::with_capacity(keep as usize);
        // Closes the take before anything else happens.
        file.take(keep).read_to_end(&mut bytes)?;
        let dir = tempfile::Builder::new()
            .prefix("clipy-encoder-check")
            .tempdir()?;
        let copy = dir.path().join("start.mp4");
        std::fs::File::create(&copy)?.write_all(&bytes)?;
        Ok(Some((dir, copy)))
    })();
    let (_dir, copy) = match copy {
        Ok(Some(found)) => found,
        Ok(None) => {
            return SelfCheck::Skipped {
                reason: "no_whole_fragment",
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return SelfCheck::Skipped {
                reason: "file_gone",
            }
        }
        Err(_) => {
            return SelfCheck::Skipped {
                reason: "file_unreadable",
            }
        }
    };

    let Ok(mut input) = format::input(&copy) else {
        // The muxer wrote this file; one FFmpeg cannot open is broken output.
        return SelfCheck::Failed {
            reason: "demux_open".into(),
        };
    };
    let Some((stream_index, parameters)) = input
        .streams()
        .best(ffmpeg::media::Type::Video)
        .map(|stream| (stream.index(), stream.parameters()))
    else {
        return SelfCheck::Skipped {
            reason: "no_video_stream",
        };
    };
    let decoder = codec::context::Context::from_parameters(parameters).and_then(|mut ctx| {
        ctx.set_threading(codec::threading::Config::count(1));
        let mut decoder = ctx.decoder();
        decoder.check(codec::decoder::Check::EXPLODE);
        decoder.video()
    });
    let Ok(mut decoder) = decoder else {
        return SelfCheck::Failed {
            reason: "decoder_open".into(),
        };
    };

    let mut packets = 0u32;
    let mut frames = 0u32;
    let mut first_error: Option<String> = None;
    let mut decoded = frame::Video::empty();
    let mut drain = |decoder: &mut codec::decoder::Video, frames: &mut u32| -> Option<String> {
        loop {
            match decoder.receive_frame(&mut decoded) {
                Ok(()) => *frames += 1,
                Err(ffmpeg::Error::Eof) => return None,
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {
                    return None
                }
                Err(err) => return Some(ffmpeg_error_slug(&err)),
            }
        }
    };
    for (stream, packet) in input.packets() {
        if stream.index() != stream_index {
            continue;
        }
        packets += 1;
        if let Err(err) = decoder.send_packet(&packet) {
            first_error = Some(ffmpeg_error_slug(&err));
            break;
        }
        if let Some(err) = drain(&mut decoder, &mut frames) {
            first_error = Some(err);
            break;
        }
        if packets >= SELF_CHECK_PACKETS {
            break;
        }
    }
    if first_error.is_none() && decoder.send_eof().is_ok() {
        first_error = drain(&mut decoder, &mut frames);
    }
    self_check_verdict(packets, frames, first_error.as_deref())
}

/// A short slug for an FFmpeg error, never its message.
fn ffmpeg_error_slug(err: &ffmpeg::Error) -> String {
    match err {
        ffmpeg::Error::InvalidData => "invalid_data".into(),
        ffmpeg::Error::Eof => "eof".into(),
        ffmpeg::Error::PatchWelcome => "unsupported".into(),
        ffmpeg::Error::Bug | ffmpeg::Error::Bug2 => "bug".into(),
        ffmpeg::Error::Other { errno } => format!("errno_{}", errno.abs()),
        _ => "other".into(),
    }
}

fn constrained_vbr_max_bitrate(average_bps: usize) -> usize {
    average_bps.saturating_mul(3) / 2
}

// ---------------------------------------------------------------------------
// Audio lane
// ---------------------------------------------------------------------------

impl AudioLane {
    fn open(output: &mut format::context::Output, global_header: bool) -> Result<Self> {
        let codec = encoder::find_by_name("aac")
            .ok_or_else(|| anyhow!("aac encoder not available in this ffmpeg build"))?;
        let mut encoder_ctx = codec::context::Context::new_with_codec(codec);
        encoder_ctx.set_threading(codec::threading::Config::count(2));

        let mut audio_encoder = encoder_ctx.encoder().audio()?;
        if global_header {
            audio_encoder.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        audio_encoder.set_rate(SAMPLE_RATE);
        audio_encoder.set_format(Sample::F32(format::sample::Type::Planar));
        audio_encoder.set_channel_layout(ffmpeg::ChannelLayout::STEREO);
        audio_encoder.set_bit_rate(320_000);
        audio_encoder.set_time_base(Rational::new(1, SAMPLE_RATE));

        let audio_encoder = audio_encoder
            .open()
            .map_err(|e| anyhow!("audio encoder open: {e:?}"))?;
        let frame_size = audio_encoder.frame_size() as usize;
        if frame_size == 0 {
            bail!("AAC encoder reported a zero frame_size");
        }

        let mut stream = output.add_stream(codec)?;
        let stream_index = stream.index();
        stream.set_time_base(Rational::new(1, SAMPLE_RATE));
        stream.set_parameters(&audio_encoder);

        Ok(Self {
            encoder: audio_encoder,
            stream_index,
            time_base: Rational::new(1, SAMPLE_RATE),
            packet: ffmpeg::Packet::empty(),
            buffer: AudioFrameBuffer::new(frame_size),
        })
    }

    fn queue(&mut self, output: &mut format::context::Output, frame: frame::Audio) -> Result<()> {
        self.buffer.push(frame)?;
        self.drain_buffered(output)
    }

    /// Append silence up to `target_pts` (samples since the start) and encode
    /// every full frame it completes. A no-op when audio already reaches it.
    fn pad_silence_to(
        &mut self,
        output: &mut format::context::Output,
        target_pts: i64,
    ) -> Result<()> {
        // A long gap (a Windows take resumed after a long pause, whose video
        // PTS includes the paused time) is appended and encoded one second at
        // a time, so it never holds more than a second of PCM in memory.
        loop {
            let next = self.buffer.next_sample_pts.unwrap_or(0);
            if target_pts <= next {
                return Ok(());
            }
            let chunk = usize::try_from((target_pts - next).min(SILENCE_PAD_CHUNK_SAMPLES))
                .map_err(|_| anyhow!("silence gap is out of range: target={target_pts} next={next}"))?;
            self.buffer.append_silence(chunk);
            self.drain_buffered(output)?;
        }
    }

    fn drain_buffered(&mut self, output: &mut format::context::Output) -> Result<()> {
        while let Some(frame) = self.buffer.pop_full_frame() {
            self.send_frame(output, &frame)?;
        }
        Ok(())
    }

    fn send_frame(
        &mut self,
        output: &mut format::context::Output,
        frame: &frame::Audio,
    ) -> Result<()> {
        self.encoder
            .send_frame(frame)
            .map_err(|e| anyhow!("audio send_frame: {e:?}"))?;
        self.drain(output)
    }

    fn drain(&mut self, output: &mut format::context::Output) -> Result<()> {
        while self.encoder.receive_packet(&mut self.packet).is_ok() {
            self.packet.set_stream(self.stream_index);
            self.packet.rescale_ts(
                self.time_base,
                output
                    .stream(self.stream_index)
                    .ok_or_else(|| anyhow!("audio stream missing"))?
                    .time_base(),
            );
            self.packet
                .write_interleaved(output)
                .map_err(|e| anyhow!("audio write_interleaved: {e:?}"))?;
        }
        Ok(())
    }

    fn flush(&mut self, output: &mut format::context::Output) -> Result<()> {
        self.drain_buffered(output)?;
        if let Some(frame) = self.buffer.pop_partial_frame() {
            self.send_frame(output, &frame)?;
        }
        self.encoder
            .send_eof()
            .map_err(|e| anyhow!("audio send_eof: {e:?}"))?;
        self.drain(output)
    }
}

struct AudioFrameBuffer {
    channels: Vec<VecDeque<f32>>,
    frame_size: usize,
    buffer_start_pts: Option<i64>,
    next_sample_pts: Option<i64>,
}

impl AudioFrameBuffer {
    fn new(frame_size: usize) -> Self {
        Self {
            channels: vec![VecDeque::new(); AUDIO_CHANNELS as usize],
            frame_size,
            buffer_start_pts: None,
            next_sample_pts: None,
        }
    }

    fn push(&mut self, frame: frame::Audio) -> Result<()> {
        if frame.samples() == 0 {
            return Ok(());
        }
        self.validate_frame(&frame)?;

        let pts = frame
            .pts()
            .ok_or_else(|| anyhow!("audio frame missing pts"))?;
        let expected = *self.next_sample_pts.get_or_insert(pts);
        let mut skip = 0usize;

        if pts > expected {
            let gap = usize::try_from(pts - expected).map_err(|_| {
                anyhow!("audio pts gap is too large: pts={pts} expected={expected}")
            })?;
            self.append_silence(gap);
        } else if pts < expected {
            skip = usize::try_from(expected - pts).map_err(|_| {
                anyhow!("audio pts overlap is too large: pts={pts} expected={expected}")
            })?;
            if skip >= frame.samples() {
                return Ok(());
            }
        }

        self.append_frame_samples(&frame, skip);
        Ok(())
    }

    fn validate_frame(&self, frame: &frame::Audio) -> Result<()> {
        let expected_format = Sample::F32(format::sample::Type::Planar);
        if frame.format() != expected_format {
            bail!(
                "audio frame format mismatch: got {:?}, expected {:?}",
                frame.format(),
                expected_format
            );
        }
        if frame.rate() != SAMPLE_RATE as u32 {
            bail!(
                "audio frame sample rate mismatch: got {}, expected {}",
                frame.rate(),
                SAMPLE_RATE
            );
        }
        if frame.channel_layout() != ChannelLayout::STEREO
            || frame.channels() != AUDIO_CHANNELS
            || frame.planes() != AUDIO_CHANNELS as usize
        {
            bail!(
                "audio frame channel layout mismatch: layout={:?} channels={} planes={}",
                frame.channel_layout(),
                frame.channels(),
                frame.planes()
            );
        }
        Ok(())
    }

    fn append_silence(&mut self, samples: usize) {
        if samples == 0 {
            return;
        }

        let start = self.next_sample_pts.unwrap_or(0);
        self.ensure_buffer_start(start);
        for plane in &mut self.channels {
            plane.extend(std::iter::repeat(0.0).take(samples));
        }
        self.next_sample_pts = Some(start + samples as i64);
    }

    fn append_frame_samples(&mut self, frame: &frame::Audio, skip: usize) {
        let samples_to_append = frame.samples() - skip;
        let start = self
            .next_sample_pts
            .unwrap_or_else(|| frame.pts().unwrap_or(0));
        self.ensure_buffer_start(start);

        for channel in 0..self.channels.len() {
            let plane = frame.plane::<f32>(channel);
            self.channels[channel].extend(plane[skip..].iter().copied());
        }

        self.next_sample_pts = Some(start + samples_to_append as i64);
    }

    fn ensure_buffer_start(&mut self, pts: i64) {
        if self.buffer_start_pts.is_none() {
            self.buffer_start_pts = Some(pts);
        }
    }

    fn buffered_samples(&self) -> usize {
        self.channels.first().map_or(0, VecDeque::len)
    }

    fn pop_full_frame(&mut self) -> Option<frame::Audio> {
        if self.frame_size == 0 || self.buffered_samples() < self.frame_size {
            return None;
        }
        self.pop_frame(self.frame_size)
    }

    fn pop_partial_frame(&mut self) -> Option<frame::Audio> {
        let samples = self.buffered_samples();
        if samples == 0 {
            return None;
        }
        self.pop_frame(samples.min(self.frame_size.max(1)))
    }

    fn pop_frame(&mut self, samples: usize) -> Option<frame::Audio> {
        let pts = self.buffer_start_pts?;
        let mut out = frame::Audio::new(
            Sample::F32(format::sample::Type::Planar),
            samples,
            ChannelLayout::STEREO,
        );
        out.set_rate(SAMPLE_RATE as u32);
        out.set_pts(Some(pts));

        for channel in 0..self.channels.len() {
            let dst = out.plane_mut::<f32>(channel);
            for sample in dst.iter_mut() {
                *sample = self.channels[channel].pop_front().unwrap_or(0.0);
            }
        }

        if self.buffered_samples() == 0 {
            self.buffer_start_pts = None;
        } else {
            self.buffer_start_pts = Some(pts + samples as i64);
        }

        Some(out)
    }
}

// ---------------------------------------------------------------------------
// SCK CMSampleBuffer → ffmpeg::frame conversion (macOS only)
// ---------------------------------------------------------------------------
//
// Direct port of Cap.so's `crates/scap-ffmpeg/src/screencapturekit.rs`.
// SCK delivers BGRA-32 pixel buffers on macOS 13 and later, the hot path.
// On macOS 12 the stream asks for 420v (`capture/macos.rs`
// `StreamFormat`), which arrives here as NV12. Cap's helper trait + RAII
// lock guard is reproduced here because cidre's own `BaseAddrLockGuard`
// doesn't expose `plane_data()`.

/// RAII wrapper around `CVPixelBufferLockBaseAddress` that exposes the
/// per-plane byte slice while the lock is held. Drop releases the lock.
#[cfg(target_os = "macos")]
struct PixelLockGuard<'a> {
    buf: &'a mut cv::PixelBuf,
    flags: cv::pixel_buffer::LockFlags,
}

#[cfg(target_os = "macos")]
impl<'a> PixelLockGuard<'a> {
    fn lock(buf: &'a mut cv::PixelBuf, flags: cv::pixel_buffer::LockFlags) -> Result<Self> {
        unsafe { buf.lock_base_addr(flags) }
            .result()
            .map_err(|e| anyhow!("CVPixelBufferLockBaseAddress: {e:?}"))?;
        Ok(Self { buf, flags })
    }

    fn plane_data(&self, index: usize) -> &[u8] {
        let base = self.buf.plane_base_address(index);
        let stride = self.buf.plane_bytes_per_row(index);
        let height = self.buf.plane_height(index);
        // Safe: CV plane buffers are size = stride * height bytes; CV holds
        // the lock until Drop runs.
        unsafe { std::slice::from_raw_parts(base, stride * height) }
    }
}

#[cfg(target_os = "macos")]
impl<'a> Drop for PixelLockGuard<'a> {
    fn drop(&mut self) {
        let _ = unsafe { self.buf.unlock_lock_base_addr(self.flags) };
    }
}

/// Convert SCK's video CMSampleBuffer into an `ffmpeg::frame::Video`,
/// stamped with the supplied PTS in the encoder's video time base
/// (`(1, VIDEO_TIME_BASE)`). Always copies the pixel rows — SCK's
/// CVPixelBuffer is recycled by the dispatch queue and we can't keep
/// references to it past this call.
#[cfg(target_os = "macos")]
pub fn cm_video_to_frame(sbuf: &cm::SampleBuf, pts_us: i64) -> Result<frame::Video> {
    let img_buf = sbuf
        .image_buf()
        .ok_or_else(|| anyhow!("video sample buf has no image buf"))?;
    let mut img_buf = img_buf.retained();
    let width = img_buf.width();
    let height = img_buf.height();
    if width == 0 || height == 0 {
        bail!("video sample buf has zero dimensions");
    }

    let format = img_buf.pixel_format();
    let lock = PixelLockGuard::lock(img_buf.as_mut(), cv::pixel_buffer::LockFlags::READ_ONLY)?;

    match format {
        cv::PixelFormat::_32_BGRA => {
            let mut ff = frame::Video::new(Pixel::BGRA, width as u32, height as u32);
            let src = lock.plane_data(0);
            let src_stride = lock.buf.plane_bytes_per_row(0);
            let dst_stride = ff.stride(0);
            let row_bytes = width * 4;
            let dst = ff.data_mut(0);
            for y in 0..height {
                let s = y * src_stride;
                let d = y * dst_stride;
                dst[d..d + row_bytes].copy_from_slice(&src[s..s + row_bytes]);
            }
            ff.set_pts(Some(pts_us));
            Ok(ff)
        }
        cv::PixelFormat::_420V | cv::PixelFormat::_420F => {
            let mut ff = frame::Video::new(Pixel::NV12, width as u32, height as u32);

            // Y plane.
            {
                let src = lock.plane_data(0);
                let src_stride = lock.buf.plane_bytes_per_row(0);
                let dst_stride = ff.stride(0);
                let dst = ff.data_mut(0);
                for y in 0..height {
                    let s = y * src_stride;
                    let d = y * dst_stride;
                    dst[d..d + width].copy_from_slice(&src[s..s + width]);
                }
            }
            // UV plane (interleaved, half height in NV12).
            {
                let src = lock.plane_data(1);
                let src_stride = lock.buf.plane_bytes_per_row(1);
                let dst_stride = ff.stride(1);
                let dst = ff.data_mut(1);
                // An odd-sized buffer (only possible when SCK sends a size
                // other than the configured one) still has a chroma sample
                // for its last column and row: round both up, within what
                // either plane holds.
                let row_bytes = ((width + 1) & !1).min(src_stride).min(dst_stride);
                let rows = ((height + 1) / 2)
                    .min(lock.buf.plane_height(1))
                    .min(dst.len() / dst_stride.max(1));
                for y in 0..rows {
                    let s = y * src_stride;
                    let d = y * dst_stride;
                    dst[d..d + row_bytes].copy_from_slice(&src[s..s + row_bytes]);
                }
            }
            ff.set_pts(Some(pts_us));
            Ok(ff)
        }
        other => bail!("unsupported SCK pixel format: {other:?}"),
    }
}

/// Convert SCK's system-audio CMSampleBuffer into an `ffmpeg::frame::Audio`
/// (planar f32 stereo @ 48 kHz), stamped with the supplied PTS in the
/// encoder's audio time base (`(1, SAMPLE_RATE)`).
#[cfg(target_os = "macos")]
pub fn cm_audio_to_frame(sbuf: &cm::SampleBuf, pts: i64) -> Result<frame::Audio> {
    let format_desc = sbuf
        .format_desc()
        .ok_or_else(|| anyhow!("audio sample buf has no format desc"))?;
    let asbd = format_desc
        .stream_basic_desc()
        .ok_or_else(|| anyhow!("audio sample buf has no stream basic desc"))?;
    if !asbd
        .format_flags
        .contains(cat::audio::FormatFlags::IS_FLOAT)
        || asbd.bits_per_channel != 32
    {
        bail!(
            "unsupported SCK audio format: flags={:?} bits_per_channel={}",
            asbd.format_flags,
            asbd.bits_per_channel
        );
    }
    let sample_rate = asbd.sample_rate.round() as i32;
    if sample_rate != SAMPLE_RATE {
        bail!(
            "SCK audio sample rate mismatch: got {}, expected {}",
            sample_rate,
            SAMPLE_RATE
        );
    }

    // CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer with 16-byte
    // alignment. Depending on the ASBD, macOS may return one packed stereo
    // buffer or one mono buffer per channel; normalize both forms to planar
    // f32 stereo before the AAC lane batches exact encoder-sized frames.
    let buf_list = sbuf
        .audio_buf_list::<2>()
        .map_err(|e| anyhow!("audio_buf_list (sys audio): {e:?}"))?;
    let list = buf_list.list();
    let number_buffers = list.number_buffers as usize;
    if number_buffers == 0 {
        bail!("SCK audio buffer list has no buffers");
    }

    let num_samples = sbuf.num_samples().max(1) as usize;
    let input_channels = asbd.channels_per_frame.max(1) as usize;

    let mut ff = frame::Audio::new(
        Sample::F32(format::sample::Type::Planar),
        num_samples,
        ChannelLayout::STEREO,
    );
    ff.set_rate(SAMPLE_RATE as u32);

    if asbd.is_interleaved() {
        let src = audio_buffer_bytes(&list.buffers[0]);
        let expected_bytes = num_samples
            .checked_mul(input_channels)
            .and_then(|n| n.checked_mul(std::mem::size_of::<f32>()))
            .ok_or_else(|| anyhow!("SCK interleaved audio byte count overflow"))?;
        if src.len() < expected_bytes {
            bail!(
                "SCK interleaved audio buffer too small: got {} bytes, expected at least {}",
                src.len(),
                expected_bytes
            );
        }

        for out_channel in 0..AUDIO_CHANNELS as usize {
            let src_channel = if input_channels == 1 {
                0
            } else {
                out_channel.min(input_channels - 1)
            };
            let dst = ff.plane_mut::<f32>(out_channel);
            for (sample_idx, sample) in dst.iter_mut().take(num_samples).enumerate() {
                let interleaved_idx = sample_idx * input_channels + src_channel;
                *sample = read_f32_sample(src, interleaved_idx)?;
            }
        }
    } else {
        for out_channel in 0..AUDIO_CHANNELS as usize {
            let src_channel = if input_channels == 1 {
                0
            } else {
                out_channel.min(input_channels - 1)
            };
            if src_channel >= number_buffers {
                bail!(
                    "SCK non-interleaved audio missing channel {} (buffers={})",
                    src_channel,
                    number_buffers
                );
            }

            let src = audio_buffer_bytes(&list.buffers[src_channel]);
            let expected_bytes = num_samples
                .checked_mul(std::mem::size_of::<f32>())
                .ok_or_else(|| anyhow!("SCK planar audio byte count overflow"))?;
            if src.len() < expected_bytes {
                bail!(
                    "SCK planar audio buffer too small: got {} bytes, expected at least {}",
                    src.len(),
                    expected_bytes
                );
            }

            let dst = ff.plane_mut::<f32>(out_channel);
            for (sample_idx, sample) in dst.iter_mut().take(num_samples).enumerate() {
                *sample = read_f32_sample(src, sample_idx)?;
            }
        }
    }

    ff.set_pts(Some(pts));
    Ok(ff)
}

#[cfg(target_os = "macos")]
fn audio_buffer_bytes(buf: &cat::audio::Buf) -> &[u8] {
    unsafe { std::slice::from_raw_parts(buf.data, buf.data_bytes_size as usize) }
}

#[cfg(target_os = "macos")]
fn read_f32_sample(bytes: &[u8], sample_idx: usize) -> Result<f32> {
    let start = sample_idx
        .checked_mul(std::mem::size_of::<f32>())
        .ok_or_else(|| anyhow!("audio sample index overflow"))?;
    let end = start + std::mem::size_of::<f32>();
    if end > bytes.len() {
        bail!(
            "audio sample {} out of bounds: end={} len={}",
            sample_idx,
            end,
            bytes.len()
        );
    }
    Ok(f32::from_ne_bytes(bytes[start..end].try_into().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constrained_vbr_allows_fifty_percent_peak_headroom() {
        assert_eq!(constrained_vbr_max_bitrate(3_500_000), 5_250_000);
    }

    #[test]
    fn encoder_candidates_put_hardware_first_and_libx264_last() {
        assert_eq!(
            video_encoder_candidates("windows"),
            ["h264_nvenc", "h264_amf", "h264_mf", "libx264"]
        );
        assert!(
            !video_encoder_candidates("windows").contains(&"h264_qsv"),
            "Quick Sync stays out of Windows takes"
        );
        assert_eq!(
            video_encoder_candidates("macos"),
            ["h264_videotoolbox", "libx264"]
        );
        assert_eq!(video_encoder_candidates("linux"), ["libx264"]);
        for os in ["windows", "macos", "linux"] {
            assert_eq!(video_encoder_candidates(os).last(), Some(&"libx264"));
        }
    }

    #[test]
    fn only_hardware_that_can_be_missing_is_probed() {
        for name in ["h264_nvenc", "h264_qsv", "h264_amf", "h264_mf"] {
            assert!(needs_probe(name), "{name}");
        }
        assert!(!needs_probe("libx264"));
        assert!(!needs_probe("h264_videotoolbox"));
    }

    #[test]
    fn encoder_options_are_low_latency_with_two_second_keyframes() {
        let cfg = Config::default();
        let opts = |name| video_encoder_options(name, &cfg);
        let has = |name, key: &str, value: &str| {
            opts(name)
                .iter()
                .any(|(k, v)| *k == key && v.as_str() == value)
        };
        assert!(has("h264_nvenc", "tune", "ll"));
        assert!(has("h264_nvenc", "zerolatency", "1"));
        assert!(has("h264_amf", "usage", "lowlatency"));
        assert!(has("h264_qsv", "look_ahead", "0"));
        assert!(has("h264_mf", "hw_encoding", "1"));
        // libx264 keeps today's settings: ultrafast, zerolatency, 2 s GOP.
        assert!(has("libx264", "preset", "ultrafast"));
        assert!(has("libx264", "tune", "zerolatency"));
        assert!(has("libx264", "g", "60"));
        assert!(has("libx264", "keyint_min", "60"));
        assert!(has("h264_videotoolbox", "realtime", "true"));
    }

    #[test]
    fn a_failing_hardware_encoder_falls_through_to_the_next() {
        let candidates = ["h264_nvenc", "h264_qsv", "h264_amf", "h264_mf", "libx264"];
        // QSV is not in the build, NVENC opens but fails its test frame,
        // AMF works.
        let mut tried = Vec::new();
        let (name, opened, skipped) = choose_video_encoder(
            &candidates,
            |name| name != "h264_qsv",
            |name| {
                tried.push(name);
                match name {
                    "h264_nvenc" => Err(anyhow!(
                        "test frame refused: Generic error in an external library"
                    )),
                    other => Ok(other.len()),
                }
            },
        )
        .unwrap();
        assert_eq!(name, "h264_amf");
        assert_eq!(opened, "h264_amf".len());
        assert_eq!(tried, ["h264_nvenc", "h264_amf"]);
        assert_eq!(skipped.len(), 2);
        assert!(skipped[0].starts_with("h264_nvenc: test frame refused"));
        assert_eq!(skipped[1], "h264_qsv: not in this FFmpeg build");
    }

    #[test]
    fn no_working_hardware_still_records_with_libx264() {
        let candidates = video_encoder_candidates("windows");
        let (name, _, skipped) = choose_video_encoder(
            candidates,
            |_| true,
            |name| {
                if name == "libx264" {
                    Ok(())
                } else {
                    Err(anyhow!("no device"))
                }
            },
        )
        .unwrap();
        assert_eq!(name, "libx264");
        assert_eq!(skipped.len(), 3);
    }

    #[test]
    fn no_encoder_at_all_is_an_error_that_lists_every_reason() {
        let err = choose_video_encoder(
            &["h264_nvenc", "libx264"],
            |name| name == "libx264",
            |_| -> Result<()> { Err(anyhow!("open failed")) },
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("h264_nvenc: not in this FFmpeg build"),
            "{err}"
        );
        assert!(err.contains("libx264: open failed"), "{err}");
    }

    /// On this machine's FFmpeg the chosen encoder is one of the candidates
    /// and writes a take: hardware where the machine has it, libx264 where
    /// it has none (CI runners have no GPU).
    #[test]
    fn the_chosen_encoder_writes_a_take() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chosen.mp4");
        let cfg = Config {
            width: 1280,
            height: 720,
            fps: 30,
            video_bitrate_bps: 2_500_000,
        };
        let mut enc = Mp4Encoder::open(&path, cfg).expect("open encoder");
        let name = enc.video_encoder_name();
        assert!(
            video_encoder_candidates(std::env::consts::OS).contains(&name),
            "{name}"
        );
        for i in 0..60i64 {
            let pts = i * (VIDEO_TIME_BASE as i64 / 30);
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, pts))
                .expect("queue_video");
        }
        enc.finish().expect("finish");
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 1_000, "{name} wrote {} bytes", bytes.len());
        assert!(
            bytes.windows(4).any(|w| w == b"moof"),
            "{name} wrote no fragment"
        );
    }

    fn small_cfg() -> Config {
        Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_000_000,
        }
    }

    fn libx264() -> Codec {
        encoder::find_by_name("libx264").expect("libx264 in this FFmpeg build")
    }

    /// libx264 with GLOBAL_HEADER, as a take opens it, and the packets of
    /// `SELF_TEST_FRAMES` flat frames of `value`.
    fn libx264_output(value: u8) -> (Vec<u8>, Vec<ffmpeg::Packet>) {
        Mp4Encoder::init_global();
        let cfg = small_cfg();
        let mut enc = open_video_encoder(libx264(), "libx264", &cfg, true).unwrap();
        let header = encoder_extradata(&enc).to_vec();
        let packets = encode_test_frames(&mut enc, &cfg, value).unwrap();
        (header, packets)
    }

    #[test]
    fn the_round_trip_self_test_passes_a_working_encoder() {
        Mp4Encoder::init_global();
        probe_video_encoder(libx264(), "libx264", &small_cfg(), true)
            .expect("libx264 survives the round trip");
        // Without GLOBAL_HEADER the parameter sets travel in the packets.
        probe_video_encoder(libx264(), "libx264", &small_cfg(), false)
            .expect("in-band parameter sets survive the round trip");
    }

    /// Opens libx264 without extradata on this thread until dropped.
    fn emulate_missing_extradata() -> impl Drop {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                EMULATE_MISSING_EXTRADATA.with(|flag| flag.set(false));
            }
        }
        EMULATE_MISSING_EXTRADATA.with(|flag| flag.set(true));
        Reset
    }

    #[test]
    fn the_self_test_takes_the_header_from_the_packets_when_there_is_no_other() {
        Mp4Encoder::init_global();
        let _emulated = emulate_missing_extradata();
        let cfg = small_cfg();
        let opened = open_video_encoder(libx264(), "libx264", &cfg, true).unwrap();
        assert!(encoder_extradata(&opened).is_empty(), "stand-in has a header");
        let header = probe_video_encoder(libx264(), "libx264", &cfg, true)
            .expect("Intel's Media Foundation encoder must not be refused");
        assert_eq!(crate::h264_bitstream::header_problem(&header), None);
    }

    #[test]
    fn an_encoder_with_no_header_anywhere_has_none_to_offer() {
        // With GLOBAL_HEADER, libx264 keeps SPS and PPS out of its packets.
        let (header, packets) = libx264_output(SELF_TEST_GRAY);
        assert!(late_header(&[], &packets).is_empty());
        // One filled in after the first frames wins over the packets.
        assert_eq!(late_header(&header, &packets), header);
    }

    #[test]
    fn the_take_header_of_a_working_encoder_is_usable() {
        let (header, packets) = libx264_output(SELF_TEST_GRAY);
        assert_eq!(crate::h264_bitstream::header_problem(&header), None);
        let mut checker = crate::h264_bitstream::PacketChecker::new(&header);
        for packet in &packets {
            assert_eq!(checker.check(packet.data().unwrap()), Ok(()));
        }
        assert!(round_trip_decode(&header, &packets, Some(SELF_TEST_GRAY)).unwrap() >= 1);
    }

    #[test]
    fn packets_without_the_header_they_need_fail_the_round_trip() {
        // The reported failure: slices whose parameter sets are not in the
        // header the file got. libx264 with GLOBAL_HEADER sends none in-band.
        let (_, packets) = libx264_output(SELF_TEST_GRAY);
        let err = round_trip_decode(&[], &packets, Some(SELF_TEST_GRAY)).unwrap_err();
        assert!(
            err.to_string().contains("would not decode (unknown_pps)"),
            "{err:#}"
        );
    }

    #[test]
    fn output_that_is_not_the_gray_encoded_fails_the_round_trip() {
        // Decodes cleanly but is black: what a driver that zeroes or drops
        // the picture looks like.
        let (header, packets) = libx264_output(16);
        assert!(round_trip_decode(&header, &packets, None).unwrap() >= 1);
        let err = round_trip_decode(&header, &packets, Some(SELF_TEST_GRAY)).unwrap_err();
        assert!(err.to_string().contains("mean"), "{err:#}");
    }

    #[test]
    fn a_decoder_error_fails_the_round_trip() {
        // Header and packet framing look fine, but the slice data is junk.
        let (header, mut packets) = libx264_output(SELF_TEST_GRAY);
        let data = packets[0].data_mut().unwrap();
        let len = data.len();
        for byte in &mut data[len / 2..] {
            *byte = 0xff;
        }
        assert!(round_trip_decode(&header, &packets, Some(SELF_TEST_GRAY)).is_err());
    }

    #[test]
    fn software_and_videotoolbox_takes_are_not_read_back() {
        assert!(!self_check_wanted("libx264"));
        assert!(!self_check_wanted("h264_videotoolbox"));
        for name in ["h264_nvenc", "h264_amf", "h264_mf"] {
            assert!(self_check_wanted(name), "{name}");
        }
    }

    fn write_libx264_take(path: &Path, seconds: i64) {
        let cfg = small_cfg();
        let mut enc = Mp4Encoder::open_with_encoders(path, cfg, &["libx264"]).unwrap();
        for i in 0..seconds * 30 {
            let pts = i * (VIDEO_TIME_BASE as i64 / 30);
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, pts))
                .unwrap();
        }
        enc.finish().unwrap();
        let report = enc.video_report();
        assert_eq!(report.name, "libx264");
        assert!(!report.self_tested, "software encoders are not self-tested");
        assert_eq!(report.bad_output, 0);
        assert!(!report.retired);
    }

    #[test]
    fn a_finished_take_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("good.mp4");
        write_libx264_take(&path, 4);
        match check_recorded_video(&path) {
            crate::encoder_health::SelfCheck::Passed { packets, frames } => {
                assert_eq!(packets, SELF_CHECK_PACKETS, "bounded to the first packets");
                assert!(frames >= packets - 2, "{frames} of {packets}");
            }
            other => panic!("expected a pass, got {other:?}"),
        }
        assert!(path.exists(), "the take itself is left alone");
    }

    #[test]
    fn a_take_whose_avcc_lacks_the_pps_fails_the_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.mp4");
        write_libx264_take(&path, 2);
        let mut bytes = std::fs::read(&path).unwrap();
        // avcC: version, profile, compat, level, length size, SPS count,
        // then each SPS (u16 length + bytes), then the PPS count.
        let at = bytes.windows(4).position(|w| w == b"avcC").unwrap() + 4;
        assert_eq!(bytes[at], 1);
        let sps_count = usize::from(bytes[at + 5] & 0x1f);
        let mut cursor = at + 6;
        for _ in 0..sps_count {
            let len = usize::from(u16::from_be_bytes([bytes[cursor], bytes[cursor + 1]]));
            cursor += 2 + len;
        }
        assert!(bytes[cursor] >= 1, "the avcC had a PPS");
        bytes[cursor] = 0;
        std::fs::write(&path, &bytes).unwrap();
        let outcome = check_recorded_video(&path);
        assert!(outcome.retires_encoder(), "{outcome:?}");
    }

    #[test]
    fn a_missing_or_empty_take_is_not_judged() {
        let dir = tempfile::tempdir().unwrap();
        let gone = check_recorded_video(&dir.path().join("gone.mp4"));
        assert!(!gone.retires_encoder(), "{gone:?}");
        let empty = dir.path().join("empty.mp4");
        std::fs::write(&empty, b"").unwrap();
        assert!(!check_recorded_video(&empty).retires_encoder());
    }

    #[test]
    fn sanitize_passes_increasing_timestamps_through() {
        assert_eq!(sanitize_video_ts(Some(100), Some(100), Some(99)), (100, 100));
        assert_eq!(sanitize_video_ts(Some(0), Some(0), None), (0, 0));
        // Reordered but valid: pts ahead of dts.
        assert_eq!(sanitize_video_ts(Some(300), Some(200), Some(100)), (300, 200));
    }

    #[test]
    fn sanitize_moves_a_repeated_dts_forward() {
        assert_eq!(sanitize_video_ts(Some(100), Some(100), Some(100)), (101, 101));
        // pts already ahead of the fixed dts stays where it was.
        assert_eq!(sanitize_video_ts(Some(500), Some(100), Some(100)), (500, 101));
    }

    #[test]
    fn sanitize_moves_a_backwards_dts_forward() {
        assert_eq!(sanitize_video_ts(Some(40), Some(40), Some(100)), (101, 101));
        assert_eq!(sanitize_video_ts(Some(90), Some(80), Some(100)), (101, 101));
    }

    #[test]
    fn sanitize_raises_pts_behind_dts() {
        assert_eq!(sanitize_video_ts(Some(150), Some(200), Some(100)), (200, 200));
        assert_eq!(sanitize_video_ts(Some(-5), Some(0), None), (0, 0));
    }

    #[test]
    fn sanitize_fills_missing_values() {
        assert_eq!(sanitize_video_ts(Some(300), None, Some(100)), (300, 300));
        assert_eq!(sanitize_video_ts(None, Some(300), Some(100)), (300, 300));
        assert_eq!(sanitize_video_ts(None, None, Some(100)), (101, 101));
        assert_eq!(sanitize_video_ts(None, None, None), (0, 0));
        // A filled-in value still has to move past the last dts.
        assert_eq!(sanitize_video_ts(Some(50), None, Some(100)), (101, 101));
    }

    #[test]
    fn sanitized_dts_always_increases() {
        let packets = [
            (Some(0), Some(0)),
            (Some(33), Some(33)),
            (Some(33), Some(33)),
            (Some(20), Some(30)),
            (None, None),
            (Some(100), None),
            (None, Some(90)),
            (Some(i64::MAX), Some(i64::MAX)),
            (Some(5), Some(5)),
        ];
        let mut last = None;
        for (pts, dts) in packets {
            let (pts, dts) = sanitize_video_ts(pts, dts, last);
            assert!(pts >= dts, "pts {pts} < dts {dts}");
            if let Some(last) = last {
                assert!(dts > last || last == i64::MAX, "dts {dts} after {last}");
            }
            last = Some(dts);
        }
    }

    #[test]
    fn input_pts_ties_and_steps_back_move_one_tick() {
        assert_eq!(normalize_input_pts(33_333, None), 33_333);
        assert_eq!(normalize_input_pts(33_333, Some(0)), 33_333);
        assert_eq!(normalize_input_pts(33_333, Some(33_333)), 33_334);
        assert_eq!(normalize_input_pts(10, Some(33_333)), 33_334);
    }

    #[test]
    fn only_the_muxer_invalid_argument_is_skipped() {
        assert!(is_invalid_argument(ffmpeg::Error::Other {
            errno: ffmpeg::error::EINVAL
        }));
        assert!(is_invalid_argument(ffmpeg::Error::Other {
            errno: -ffmpeg::error::EINVAL
        }));
        assert!(!is_invalid_argument(ffmpeg::Error::Other {
            errno: ffmpeg::error::EIO
        }));
        assert!(!is_invalid_argument(ffmpeg::Error::Eof));
    }

    #[test]
    fn repeated_warnings_are_rate_limited() {
        let logged: Vec<u64> = (1..=100).filter(|&n| worth_logging(n)).collect();
        assert_eq!(logged, [1, 2, 3, 4, 8, 16, 32, 64]);
    }

    /// Every encoder this platform can open is opened with B-frames off.
    #[test]
    fn video_encoders_open_without_b_frames() {
        Mp4Encoder::init_global();
        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_000_000,
        };
        let mut opened = 0;
        for &name in video_encoder_candidates(std::env::consts::OS) {
            let Some(codec) = encoder::find_by_name(name) else {
                continue;
            };
            let Ok(video) = open_video_encoder(codec, name, &cfg, true) else {
                continue;
            };
            // SAFETY: reading a plain int field of an open codec context.
            let max_b_frames = unsafe { (*video.as_ptr()).max_b_frames };
            assert_eq!(max_b_frames, 0, "{name}");
            opened += 1;
        }
        assert!(opened > 0, "no encoder could be opened");
    }

    /// Frames that repeat or step back in time, as irregular capture timing
    /// sends them, still make a whole take: no packet is refused, and the
    /// corrections are counted.
    #[test]
    fn repeated_and_backwards_frame_times_still_write_a_take() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("irregular.mp4");
        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_000_000,
        };
        let mut enc = Mp4Encoder::open(&path, cfg).expect("open encoder");
        let frame_us = VIDEO_TIME_BASE as i64 / 30;
        for i in 0..90i64 {
            let pts = match i % 10 {
                // A repeat of the previous frame's time.
                4 => (i - 1) * frame_us,
                // A step back by two frames.
                7 => (i - 3) * frame_us,
                _ => i * frame_us,
            };
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, pts))
                .expect("queue_video");
        }
        enc.finish().expect("finish");
        assert!(enc.video_ts_corrections() >= 18, "{}", enc.video_ts_corrections());
        assert_eq!(enc.video_packets_dropped(), 0);
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.windows(4).any(|w| w == b"moof"), "no fragment written");
    }

    /// CPU each available H.264 encoder uses for ten seconds of moving 1080p
    /// and 1440p video, BGRA in as from Windows Graphics Capture. Opt-in:
    /// `cargo test --lib encoder::tests::encoder_cpu_benchmark -- --ignored --nocapture`
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore = "benchmark; needs the GPU it measures"]
    fn encoder_cpu_benchmark() {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        fn cpu() -> std::time::Duration {
            let (mut a, mut b, mut k, mut u) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            // SAFETY: four valid out-pointers, pseudo-handle for this process.
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) }
                .unwrap();
            let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
            std::time::Duration::from_nanos((t(k) + t(u)) * 100)
        }
        const FPS: i64 = 30;
        const FRAMES: i64 = 300;
        for (width, height) in [(1920u32, 1080u32), (2560, 1440)] {
            // Thirty distinct frames of scrolling bars and noise, made once,
            // so building them is not part of the measurement.
            let frames: Vec<frame::Video> = (0..30u32)
                .map(|i| {
                    let mut f = frame::Video::new(Pixel::BGRA, width, height);
                    let stride = f.stride(0);
                    let data = f.data_mut(0);
                    let mut seed = 0x9e37_79b9u32.wrapping_mul(i + 1);
                    for y in 0..height as usize {
                        for x in 0..width as usize {
                            seed ^= seed << 13;
                            seed ^= seed >> 17;
                            seed ^= seed << 5;
                            let bar = (((x as u32 + i * 24) / 64) % 2) as u8 * 160;
                            let o = y * stride + x * 4;
                            data[o] = bar.wrapping_add((seed & 0x1f) as u8);
                            data[o + 1] = ((y as u32 + i * 8) % 256) as u8;
                            data[o + 2] = (seed >> 24) as u8 / 4;
                            data[o + 3] = 255;
                        }
                    }
                    f
                })
                .collect();
            for &name in video_encoder_candidates("windows") {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("bench.mp4");
                let cfg = Config {
                    width,
                    height,
                    fps: FPS as u32,
                    video_bitrate_bps: 8_000_000,
                };
                let mut enc = match Mp4Encoder::open_with_encoders(&path, cfg, &[name]) {
                    Ok(enc) => enc,
                    Err(err) => {
                        println!("{width}x{height} {name:>10}: unavailable ({err:#})");
                        continue;
                    }
                };
                let (cpu0, wall0) = (cpu(), std::time::Instant::now());
                for i in 0..FRAMES {
                    let mut f = frames[(i % 30) as usize].clone();
                    f.set_pts(Some(i * (VIDEO_TIME_BASE as i64 / FPS)));
                    enc.queue_video(f).unwrap();
                }
                enc.finish().unwrap();
                let (cpu_used, wall) = (cpu() - cpu0, wall0.elapsed());
                let size = std::fs::metadata(&path).unwrap().len();
                println!(
                    "{width}x{height} {name:>10}: {:5.2} s CPU for 10 s of video ({:4.0}% of one core), {:4.1} s wall, {:5.1} MB",
                    cpu_used.as_secs_f64(),
                    100.0 * cpu_used.as_secs_f64() / 10.0,
                    wall.as_secs_f64(),
                    size as f64 / 1e6
                );
            }
        }
    }

    /// Black NV12 frame at PTS, ready to feed straight to the encoder.
    fn black_nv12_frame(width: u32, height: u32, pts_us: i64) -> frame::Video {
        let mut f = frame::Video::new(Pixel::NV12, width, height);
        // Y plane = 16 (limited-range black), UV plane = 128 (chroma neutral).
        f.data_mut(0).fill(16);
        f.data_mut(1).fill(128);
        f.set_pts(Some(pts_us));
        f
    }

    /// 1024-sample silent planar f32 stereo frame at PTS.
    fn silent_audio_frame(samples: usize, pts: i64) -> frame::Audio {
        let mut f = frame::Audio::new(
            Sample::F32(format::sample::Type::Planar),
            samples,
            ffmpeg::ChannelLayout::STEREO,
        );
        f.set_rate(SAMPLE_RATE as u32);
        for plane in 0..2 {
            f.data_mut(plane).fill(0);
        }
        f.set_pts(Some(pts));
        f
    }

    #[test]
    fn fit_rect_keeps_aspect_ratio_and_even_values() {
        // Same aspect ratio: fills the frame.
        assert_eq!(
            fit_rect(2880, 1800, 1152, 720),
            FitRect {
                x: 0,
                y: 0,
                width: 1152,
                height: 720
            }
        );
        // Wider source: bars top and bottom.
        assert_eq!(
            fit_rect(1920, 1080, 1152, 720),
            FitRect {
                x: 0,
                y: 36,
                width: 1152,
                height: 648
            }
        );
        // Taller source: bars left and right.
        let fit = fit_rect(1080, 1920, 1280, 720);
        assert_eq!((fit.height, fit.y), (720, 0));
        assert_eq!(fit.width % 2, 0);
        assert_eq!(fit.x % 2, 0);
        assert!(fit.x + fit.width <= 1280);
        // Degenerate input never yields a zero-sized rect.
        let tiny = fit_rect(1, 10_000, 640, 360);
        assert!(tiny.width >= 2 && tiny.height >= 2);
    }

    #[test]
    fn letterbox_places_the_frame_inside_black_bars() {
        let mut src = frame::Video::new(Pixel::NV12, 4, 2);
        src.data_mut(0).fill(200);
        src.data_mut(1).fill(90);
        let fit = FitRect {
            x: 2,
            y: 2,
            width: 4,
            height: 2,
        };
        let out = letterbox_nv12(&src, 8, 6, fit);
        assert_eq!((out.width(), out.height()), (8, 6));
        let y_stride = out.stride(0);
        let y = out.data(0);
        assert_eq!(y[0], 16);
        assert_eq!(y[2 * y_stride + 2], 200);
        assert_eq!(y[3 * y_stride + 5], 200);
        assert_eq!(y[3 * y_stride + 6], 16);
        assert_eq!(y[4 * y_stride + 2], 16);
        let uv_stride = out.stride(1);
        let uv = out.data(1);
        assert_eq!(uv[0], 128);
        assert_eq!(uv[uv_stride + 2], 90);
        assert_eq!(uv[uv_stride + 6], 128);
    }

    #[test]
    fn frames_of_another_size_are_scaled_not_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resize.mp4");
        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_500_000,
        };
        let mut enc = Mp4Encoder::open(&path, cfg).expect("open encoder");
        // The configured size, then a larger one (a display that changed
        // mode mid-take), then BGRA at yet another size.
        enc.queue_video(black_nv12_frame(640, 360, 0))
            .expect("same size");
        enc.queue_video(black_nv12_frame(1280, 800, 33_333))
            .expect("larger NV12");
        let mut bgra = frame::Video::new(Pixel::BGRA, 800, 600);
        bgra.set_pts(Some(66_666));
        enc.queue_video(bgra).expect("BGRA of another size");
        assert_eq!(enc.rescaled_video_frames(), 2);
        enc.finish().expect("finish");
    }

    /// Intel's Media Foundation encoder gives no extradata (1.1.104 on
    /// Windows wrote an 8-byte avcC and every take was unreadable). libx264
    /// opened the same way stands in for it here.
    #[test]
    fn encoder_without_extradata_still_writes_a_readable_header() {
        let _emulated = emulate_missing_extradata();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("no-extradata.mp4");
        let cfg = Config {
            width: 320,
            height: 180,
            fps: 30,
            video_bitrate_bps: 800_000,
        };
        let mut enc = Mp4Encoder::open_with_encoders(&path, cfg, &["libx264"]).expect("open");
        assert!(enc.video.self_tested);
        for i in 0..45i64 {
            let pts = i * (VIDEO_TIME_BASE as i64 / 30);
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, pts))
                .expect("queue_video");
        }
        enc.finish().expect("finish");

        // The packet check compares with the header the file got, so a
        // healthy take on such an encoder must not count as bad output.
        let check = enc.video.output_check.as_ref().expect("output watched");
        assert_eq!(check.health.bad_total(), 0, "{:?}", check.health.first_bad());
        assert_eq!(crate::h264_bitstream::header_problem(&check.header), None);
        // Nor may the read-back after Stop retire it.
        match check_recorded_video(&path) {
            crate::encoder_health::SelfCheck::Passed { .. } => {}
            other => panic!("the take must read back: {other:?}"),
        }

        let bytes = std::fs::read(&path).unwrap();
        let at = bytes.windows(4).position(|w| w == b"avcC").expect("avcC") - 4;
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        assert!(size > 8 + 7, "avcC must hold the SPS and PPS, got {size} bytes");
        assert_eq!(bytes[at + 8], 1, "avcC configuration version");

        let decoded = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(&path)
            .args(["-f", "null", "-"])
            .status();
        if let Ok(status) = decoded {
            assert!(status.success(), "ffmpeg could not decode the take");
        }
    }

    #[test]
    fn smoke_encodes_fragmented_mp4() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("smoke.mp4");

        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_500_000,
        };
        let mut enc = Mp4Encoder::open(&path, cfg).expect("open encoder");

        // ~1 second of black video + matching silent audio.
        for i in 0..30i64 {
            let pts = i * (VIDEO_TIME_BASE as i64 / 30);
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, pts))
                .expect("queue_video");
        }

        let frame_size = 1024;
        let total_audio_frames = SAMPLE_RATE as usize / frame_size; // ~46 of 1024 in 1s
        for i in 0..total_audio_frames as i64 {
            let pts = i * frame_size as i64;
            enc.queue_audio(silent_audio_frame(frame_size, pts))
                .expect("queue_audio");
        }

        enc.finish().expect("finish");

        // Verify the file is a fragmented MP4: starts with `ftyp` at byte 4,
        // contains at least one `moof` box, contains the empty `moov` header.
        let bytes = std::fs::read(&path).expect("read smoke.mp4");
        eprintln!("smoke.mp4 produced {} bytes", bytes.len());
        assert!(
            bytes.len() > 1024,
            "encoded file should be > 1 KiB; got {}",
            bytes.len()
        );
        assert_eq!(&bytes[4..8], b"ftyp", "file must start with an ftyp box");
        assert!(
            bytes.windows(4).any(|w| w == b"moof"),
            "fragmented MP4 must contain at least one moof box"
        );
        assert!(
            bytes.windows(4).any(|w| w == b"moov"),
            "MP4 must contain a moov box"
        );
        #[cfg(target_os = "linux")]
        {
            // `finish` gave the movie header its length (version 0 mvhd:
            // timescale, then duration, after the two times).
            let at = bytes.windows(4).position(|w| w == b"mvhd").expect("mvhd");
            let word = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
            assert_eq!(bytes[at + 4], 0, "mvhd version");
            let duration_ms = u64::from(word(at + 20)) * 1000 / u64::from(word(at + 16));
            assert!(
                (900..=1100).contains(&duration_ms),
                "mvhd duration {duration_ms} ms"
            );
        }

        // Hand the file to ffprobe — if it can demux video + audio
        // streams cleanly, we're confident the muxer output is sound.
        let pinned = std::path::Path::new("/opt/homebrew/opt/ffmpeg@7/bin/ffprobe");
        let ffprobe_bin = if pinned.exists() { pinned.as_os_str() } else { std::ffi::OsStr::new("ffprobe") };
        let ffprobe = std::process::Command::new(ffprobe_bin)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,codec_name,width,height,sample_rate",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&path)
            .output()
            .expect("invoke ffprobe");
        let stdout = String::from_utf8_lossy(&ffprobe.stdout);
        let stderr = String::from_utf8_lossy(&ffprobe.stderr);
        eprintln!("ffprobe stdout:\n{stdout}");
        if !stderr.is_empty() {
            eprintln!("ffprobe stderr:\n{stderr}");
        }
        assert!(
            stdout.contains("codec_name=h264"),
            "ffprobe didn't see h264 stream"
        );
        assert!(
            stdout.contains("codec_name=aac"),
            "ffprobe didn't see aac stream"
        );
    }

    /// The streaming uploader tails this file while recording — bytes must
    /// reach the disk *during* the encode, not only at finish(). Feeds 6 s
    /// of interleaved video+audio (mimicking the live pump's arrival order)
    /// and asserts the file has grown well past the fMP4 header before the
    /// trailer is written.
    #[test]
    fn fragments_flush_to_disk_during_encode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live-flush.mp4");

        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_500_000,
        };
        let mut enc = Mp4Encoder::open(&path, cfg).expect("open encoder");

        let file_size = |label: &str| -> u64 {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            eprintln!("on-disk size {label}: {size} bytes");
            size
        };
        let header_size = file_size("after header");

        // Noise frames so the encoder emits realistic bitrate — black
        // frames compress to ~nothing and the whole test output would fit
        // inside libavformat's 32 KiB avio buffer, masking the result.
        let mut rng_state = 0x12345678u32;
        let mut noise_nv12_frame = |width: u32, height: u32, pts_us: i64| -> frame::Video {
            let mut f = frame::Video::new(Pixel::NV12, width, height);
            for byte in f.data_mut(0).iter_mut() {
                rng_state = rng_state.wrapping_mul(1664525).wrapping_add(1013904223);
                *byte = (rng_state >> 24) as u8;
            }
            f.data_mut(1).fill(128);
            f.set_pts(Some(pts_us));
            f
        };

        let frame_size = 1024usize;
        let audio_frames_per_sec = SAMPLE_RATE as usize / frame_size;
        let mut sizes_per_sec = Vec::new();
        for sec in 0..6i64 {
            for i in 0..30i64 {
                let n = sec * 30 + i;
                let video_pts = n * (VIDEO_TIME_BASE as i64 / 30);
                enc.queue_video(noise_nv12_frame(cfg.width, cfg.height, video_pts))
                    .expect("queue_video");
                // ~1.5 audio frames per video frame keeps both lanes fed in
                // arrival order, like the real pump.
                let a0 = (n * audio_frames_per_sec as i64) / 30;
                let a1 = ((n + 1) * audio_frames_per_sec as i64) / 30;
                for a in a0..a1 {
                    enc.queue_audio(silent_audio_frame(frame_size, a * frame_size as i64))
                        .expect("queue_audio");
                }
            }
            sizes_per_sec.push(file_size(&format!("after {}s", sec + 1)));
        }

        let mid_encode = *sizes_per_sec.last().unwrap();
        enc.finish().expect("finish");
        let final_size = file_size("after finish");
        let bytes = std::fs::read(&path).expect("read output");
        let moof_count = bytes.windows(4).filter(|w| *w == b"moof").count();
        eprintln!("moof fragments in final file: {moof_count}");

        // frag_duration=1s → roughly one fragment per second of media.
        // After 6 s of media at 1.5 Mbps, most of the encode must already
        // be on disk. If this fails, the muxer is buffering until the
        // trailer and "streaming upload during recording" is fiction.
        assert!(
            mid_encode > header_size + 500 * 1024,
            "expected ≥500 KiB of fragments on disk mid-encode; header={header_size}, \
             mid-encode={mid_encode}, final={final_size}"
        );
        assert!(
            moof_count >= 5,
            "frag_duration=1s should cut ~6 fragments over 6 s of media; got {moof_count}"
        );
        // Upload latency = fragment cadence: bytes must start landing
        // within the first 2 s of media, not pool until a 2 s GOP closes.
        assert!(
            sizes_per_sec[1] > header_size,
            "no bytes on disk after 2 s of media — fragment cadence regressed \
             (sizes per second: {sizes_per_sec:?})"
        );
        // And keep landing: at least 4 of the 6 one-second checkpoints
        // must show growth over their predecessor.
        let growth_steps = sizes_per_sec
            .windows(2)
            .filter(|pair| pair[1] > pair[0])
            .count();
        assert!(
            growth_steps >= 3,
            "expected steady per-second growth; sizes: {sizes_per_sec:?}"
        );
    }

    /// A take where no audio frame ever arrives must not end with a
    /// zero-packet audio track (seen on Windows).
    #[test]
    fn silence_prefill_fills_audio_track_when_no_audio_arrives() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silent-prefill.mp4");
        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_500_000,
        };
        let frame_us = VIDEO_TIME_BASE as i64 / 30;
        let mut enc = Mp4Encoder::open(&path, cfg).expect("open encoder");
        enc.enable_silence_prefill();
        for i in 0..90i64 {
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, i * frame_us))
                .expect("queue_video");
        }
        // While recording, silence trails the newest video frame.
        let last_us = 89 * frame_us;
        assert_eq!(
            enc.audio.buffer.next_sample_pts,
            Some((last_us - SILENCE_PREFILL_LAG_US) * SAMPLE_RATE as i64 / VIDEO_TIME_BASE as i64),
        );
        enc.finish().expect("finish");
        // At finish it reaches the end of the video.
        assert_eq!(
            enc.audio.buffer.next_sample_pts,
            Some((last_us + frame_us) * SAMPLE_RATE as i64 / VIDEO_TIME_BASE as i64),
        );
    }

    #[test]
    fn silence_prefill_pads_after_real_audio_stops_and_is_off_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_500_000,
        };
        let frame_us = VIDEO_TIME_BASE as i64 / 30;

        let mut plain = Mp4Encoder::open(&dir.path().join("plain.mp4"), cfg).expect("open");
        for i in 0..90i64 {
            plain
                .queue_video(black_nv12_frame(cfg.width, cfg.height, i * frame_us))
                .expect("queue_video");
        }
        assert_eq!(plain.audio.buffer.next_sample_pts, None);
        plain.finish().expect("finish");

        let mut enc = Mp4Encoder::open(&dir.path().join("real.mp4"), cfg).expect("open");
        enc.enable_silence_prefill();
        enc.queue_audio(silent_audio_frame(1024, 0)).expect("queue_audio");
        for i in 0..90i64 {
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, i * frame_us))
                .expect("queue_video");
        }
        // Real audio stopped after 1024 samples; silence carries the track
        // on behind the video instead of leaving it short.
        let last_us = 89 * frame_us;
        assert_eq!(
            enc.audio.buffer.next_sample_pts,
            Some((last_us - SILENCE_PREFILL_LAG_US) * SAMPLE_RATE as i64 / VIDEO_TIME_BASE as i64),
        );
        // Real audio inside the lag window still lands where it belongs.
        let at = enc.audio.buffer.next_sample_pts.unwrap();
        enc.queue_audio(silent_audio_frame(1024, at)).expect("queue_audio");
        assert_eq!(enc.audio.buffer.next_sample_pts, Some(at + 1024));
        enc.finish().expect("finish");
        assert_eq!(
            enc.audio.buffer.next_sample_pts,
            Some((last_us + frame_us) * SAMPLE_RATE as i64 / VIDEO_TIME_BASE as i64),
        );
    }

    /// A long gap is encoded in bounded pieces: after padding, no more than
    /// one AAC frame of silence is left buffered.
    #[test]
    fn silence_prefill_pads_a_long_gap_in_bounded_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_500_000,
        };
        let mut enc = Mp4Encoder::open(&dir.path().join("gap.mp4"), cfg).expect("open");
        enc.enable_silence_prefill();
        enc.queue_video(black_nv12_frame(cfg.width, cfg.height, 0))
            .expect("queue_video");
        // Ten minutes later, as after a long pause.
        let later_us = 600 * VIDEO_TIME_BASE as i64;
        enc.queue_video(black_nv12_frame(cfg.width, cfg.height, later_us))
            .expect("queue_video");
        assert_eq!(
            enc.audio.buffer.next_sample_pts,
            Some((later_us - SILENCE_PREFILL_LAG_US) * SAMPLE_RATE as i64 / VIDEO_TIME_BASE as i64),
        );
        let buffered = enc.audio.buffer.channels[0].len();
        assert!(
            buffered < enc.audio.buffer.frame_size,
            "only a partial frame may stay buffered, got {buffered} samples"
        );
        enc.finish().expect("finish");
    }

    #[test]
    fn smoke_accepts_variable_sized_audio_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("variable-audio.mp4");

        let cfg = Config {
            width: 640,
            height: 360,
            fps: 30,
            video_bitrate_bps: 1_500_000,
        };
        let mut enc = Mp4Encoder::open(&path, cfg).expect("open encoder");

        for i in 0..30i64 {
            let pts = i * (VIDEO_TIME_BASE as i64 / 30);
            enc.queue_video(black_nv12_frame(cfg.width, cfg.height, pts))
                .expect("queue_video");
        }

        let mut pts = 0i64;
        for samples in [
            512usize, 1536, 960, 2048, 128, 3000, 777, 1024, 2047, 4096, 333,
        ] {
            enc.queue_audio(silent_audio_frame(samples, pts))
                .expect("queue_audio");
            pts += samples as i64;
        }

        enc.finish().expect("finish");

        let bytes = std::fs::read(&path).expect("read variable-audio.mp4");
        assert!(
            bytes.windows(4).any(|w| w == b"moof"),
            "fragmented MP4 must contain at least one moof box"
        );
    }
}
