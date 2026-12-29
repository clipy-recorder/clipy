//! Whether a hardware video encoder's output has turned bad during a take,
//! and whether a finished take decodes.
//!
//! The take keeps going either way: our file has one `avcC` written when it
//! opens, so swapping encoders mid-take (as Cap does into its segmented
//! output) would make the rest of the file undecodable too. What changes is
//! the next take: an encoder that tripped here is retired until the next app
//! version (`encoder_guard::retire_bad_output`), the same way a crash retires
//! one.
//!
//! The threshold follows Cap's runtime fallback
//! (`crates/enc-ffmpeg/src/video/h264.rs`): 3 bad results in a row, or 8 in
//! the last 64. Pure std, tested on every platform.

/// Bad results in a row that trip the check.
pub(crate) const CONSECUTIVE_LIMIT: u32 = 3;
/// Bad results among the last `WINDOW` that trip the check.
pub(crate) const WINDOW_LIMIT: u32 = 8;
/// How many recent results count (bits in a `u64`).
pub(crate) const WINDOW: u32 = 64;
// The history is one bit per result in a `u64`.
const _: () = assert!(WINDOW == u64::BITS);

/// One thing that went wrong with a hardware encoder's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BadOutput {
    /// The encoder refused a frame (`send_frame`).
    EncodeFailed,
    /// The encoder returned an error instead of a packet.
    ReceiveFailed,
    /// The MP4 muxer refused a packet as invalid (EINVAL) and it was skipped.
    MuxerRefused,
    /// A packet without the start-code framing its header promises.
    NoStartCode,
    /// A length-prefixed packet that runs past its end.
    BadNalLength,
    /// A slice naming a PPS the take's `avcC` does not have.
    UnknownPps,
    /// The encoder sent a new header after the file's `avcC` was written.
    NewHeader,
}

impl BadOutput {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::EncodeFailed => "encode_failed",
            Self::ReceiveFailed => "receive_failed",
            Self::MuxerRefused => "muxer_refused",
            Self::NoStartCode => "no_start_code",
            Self::BadNalLength => "bad_nal_length",
            Self::UnknownPps => "unknown_pps",
            Self::NewHeader => "new_header",
        }
    }

    pub(crate) fn from_packet(problem: crate::h264_bitstream::PacketProblem) -> Self {
        use crate::h264_bitstream::PacketProblem;
        match problem {
            PacketProblem::NoStartCode => Self::NoStartCode,
            PacketProblem::BadLength => Self::BadNalLength,
            PacketProblem::UnknownPps(_) => Self::UnknownPps,
        }
    }
}

/// The last `WINDOW` results of an encoder's output, newest in bit 0.
#[derive(Debug, Clone, Default)]
pub(crate) struct OutputHealth {
    history: u64,
    consecutive: u32,
    bad_total: u64,
    first_bad: Option<BadOutput>,
    tripped: bool,
}

impl OutputHealth {
    pub(crate) fn good(&mut self) {
        self.history <<= 1;
        self.consecutive = 0;
    }

    /// Records a bad result. `true` only for the result that trips the check,
    /// so the caller retires the encoder and logs once.
    pub(crate) fn bad(&mut self, what: BadOutput) -> bool {
        self.history = (self.history << 1) | 1;
        self.consecutive = self.consecutive.saturating_add(1);
        self.bad_total = self.bad_total.saturating_add(1);
        self.first_bad.get_or_insert(what);
        if self.tripped {
            return false;
        }
        if self.consecutive >= CONSECUTIVE_LIMIT || self.bad_in_window() >= WINDOW_LIMIT {
            self.tripped = true;
            return true;
        }
        false
    }

    pub(crate) fn bad_in_window(&self) -> u32 {
        self.history.count_ones()
    }

    pub(crate) fn bad_total(&self) -> u64 {
        self.bad_total
    }

    pub(crate) fn first_bad(&self) -> Option<BadOutput> {
        self.first_bad
    }

    pub(crate) fn tripped(&self) -> bool {
        self.tripped
    }
}

/// What reading back the start of a finished take found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SelfCheck {
    /// Every packet read decoded.
    Passed { packets: u32, frames: u32 },
    /// The take's video does not decode: retire the encoder.
    Failed { reason: String },
    /// Nothing to judge (no video packets, the file is gone or unreadable):
    /// never a reason to retire anything.
    Skipped { reason: &'static str },
}

impl SelfCheck {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn retires_encoder(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }
}

/// The verdict from what the decoder did with the first packets of a take.
/// `first_error` is a slug for the first decoder error, if any.
pub(crate) fn self_check_verdict(
    packets: u32,
    frames: u32,
    first_error: Option<&str>,
) -> SelfCheck {
    if let Some(error) = first_error {
        return SelfCheck::Failed {
            reason: format!("decode_{error}"),
        };
    }
    if packets == 0 {
        return SelfCheck::Skipped {
            reason: "no_video_packets",
        };
    }
    if frames == 0 {
        return SelfCheck::Failed {
            reason: "no_frames_decoded".into(),
        };
    }
    SelfCheck::Passed { packets, frames }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_bad_results_in_a_row_trip_once() {
        let mut health = OutputHealth::default();
        health.good();
        assert!(!health.bad(BadOutput::MuxerRefused));
        assert!(!health.bad(BadOutput::UnknownPps));
        assert!(health.bad(BadOutput::MuxerRefused), "third in a row trips");
        assert!(health.tripped());
        assert!(!health.bad(BadOutput::MuxerRefused), "trips only once");
        assert_eq!(health.bad_total(), 4);
        assert_eq!(health.first_bad(), Some(BadOutput::MuxerRefused));
    }

    #[test]
    fn a_good_result_resets_the_run() {
        let mut health = OutputHealth::default();
        let mut trips = Vec::new();
        for round in 0..5 {
            for _ in 0..2 {
                if health.bad(BadOutput::MuxerRefused) {
                    trips.push(round);
                }
            }
            health.good();
        }
        // Never three in a row; the eighth bad result in the window trips.
        assert_eq!(trips, [3]);
        assert_eq!(health.bad_total(), 10);
    }

    #[test]
    fn eight_scattered_bad_results_in_sixty_four_trip() {
        let mut health = OutputHealth::default();
        let mut tripped_at = None;
        for i in 0..64 {
            let tripped = if i % 8 == 0 {
                health.bad(BadOutput::NoStartCode)
            } else {
                health.good();
                false
            };
            if tripped {
                tripped_at = Some(i);
            }
        }
        assert_eq!(tripped_at, Some(56), "the eighth bad result trips");
    }

    #[test]
    fn bad_results_older_than_the_window_are_forgotten() {
        let mut health = OutputHealth::default();
        // Seven bad results, then a long healthy stretch, then seven more.
        for _ in 0..7 {
            health.bad(BadOutput::MuxerRefused);
            health.good();
        }
        for _ in 0..100 {
            health.good();
        }
        assert_eq!(health.bad_in_window(), 0);
        for _ in 0..7 {
            assert!(!health.bad(BadOutput::MuxerRefused));
            health.good();
        }
        assert!(!health.tripped());
        assert_eq!(health.bad_total(), 14);
    }

    #[test]
    fn a_healthy_take_never_trips() {
        let mut health = OutputHealth::default();
        for _ in 0..10_000 {
            health.good();
        }
        assert!(!health.tripped());
        assert_eq!(health.first_bad(), None);
    }

    #[test]
    fn only_a_decode_failure_retires_the_encoder() {
        assert_eq!(
            self_check_verdict(90, 90, None),
            SelfCheck::Passed {
                packets: 90,
                frames: 90
            }
        );
        assert!(!self_check_verdict(90, 90, None).retires_encoder());

        let failed = self_check_verdict(10, 3, Some("invalid_data"));
        assert_eq!(
            failed,
            SelfCheck::Failed {
                reason: "decode_invalid_data".into()
            }
        );
        assert!(failed.retires_encoder());

        let nothing_decoded = self_check_verdict(12, 0, None);
        assert!(nothing_decoded.retires_encoder());

        // No video at all is not the encoder's doing (an empty take).
        let empty = self_check_verdict(0, 0, None);
        assert!(!empty.retires_encoder());
        assert!(matches!(empty, SelfCheck::Skipped { .. }));
    }
}
