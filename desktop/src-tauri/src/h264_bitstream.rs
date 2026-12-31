//! Just enough of the H.264 byte stream to tell whether a hardware encoder's
//! output can be decoded: which parameter sets its header carries, and which
//! picture parameter set each slice names.
//!
//! Why: a Windows 11 Insider PC on 1.1.104 made three takes the server could
//! not decode ("non-existing PPS 2 referenced", "No start code is found",
//! "Error splitting the input into NAL units"). The take is a fragmented MP4
//! with `empty_moov`, so the `avcC` (the SPS and PPS) is written once, from
//! the encoder's header (`extradata`) as it stands when the file opens. An
//! encoder whose header is empty, arrives late, or names other parameter set
//! ids than its slices use makes exactly those errors. Cap reads the same
//! failure that way (`crates/enc-ffmpeg/src/video/h264.rs`, its encoder
//! self-test); this is our own check of it.
//!
//! Pure std, no FFmpeg, so it is tested on every platform.

use std::collections::BTreeSet;

const NAL_SLICE: u8 = 1;
const NAL_IDR_SLICE: u8 = 5;
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;

/// What is wrong with an encoder's header for a fragmented MP4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderProblem {
    /// No header at all: the `avcC` would be empty.
    Empty,
    /// Not an `avcC` record nor start-code framed NAL units.
    Unreadable,
    NoSps,
    NoPps,
}

impl HeaderProblem {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Empty => "header_empty",
            Self::Unreadable => "header_unreadable",
            Self::NoSps => "header_no_sps",
            Self::NoPps => "header_no_pps",
        }
    }
}

/// The parameter set ids a header or stream carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParameterSets {
    pub sps: BTreeSet<u32>,
    pub pps: BTreeSet<u32>,
}

impl ParameterSets {
    fn add(&mut self, nal: &[u8]) {
        match nal.first().map(|b| b & 0x1f) {
            Some(NAL_SPS) => {
                if let Some(id) = sps_id(nal) {
                    self.sps.insert(id);
                }
            }
            Some(NAL_PPS) => {
                if let Some(id) = pps_id(nal) {
                    self.pps.insert(id);
                }
            }
            _ => {}
        }
    }
}

/// How NAL units are framed in packets that go with a header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// `00 00 01` start codes (what FFmpeg's H.264 encoders emit).
    AnnexB,
    /// Big-endian length prefixes of this many bytes (an `avcC` header).
    Length(usize),
}

fn is_avcc(header: &[u8]) -> bool {
    header.len() >= 7 && header[0] == 1
}

/// The parameter sets in `header`: an `avcC` record or Annex B NAL units.
/// `None` when it cannot be read.
pub(crate) fn parameter_sets(header: &[u8]) -> Option<ParameterSets> {
    let mut sets = ParameterSets::default();
    if is_avcc(header) {
        for nal in avcc_nal_units(header)? {
            sets.add(nal);
        }
    } else {
        for nal in annexb_nal_units(header)? {
            sets.add(nal);
        }
    }
    Some(sets)
}

/// Why `header` cannot stand as the take's `avcC`, if it cannot.
pub(crate) fn header_problem(header: &[u8]) -> Option<HeaderProblem> {
    if header.is_empty() {
        return Some(HeaderProblem::Empty);
    }
    let Some(sets) = parameter_sets(header) else {
        return Some(HeaderProblem::Unreadable);
    };
    if sets.sps.is_empty() {
        Some(HeaderProblem::NoSps)
    } else if sets.pps.is_empty() {
        Some(HeaderProblem::NoPps)
    } else {
        None
    }
}

/// The SPS and PPS NAL units of an `avcC` record, bounds checked.
fn avcc_nal_units(record: &[u8]) -> Option<Vec<&[u8]>> {
    let mut units = Vec::new();
    let mut at = 5usize;
    let sps_count = usize::from(*record.get(at)? & 0x1f);
    at += 1;
    for _ in 0..sps_count {
        let (unit, next) = length16_unit(record, at)?;
        units.push(unit);
        at = next;
    }
    let pps_count = usize::from(*record.get(at)?);
    at += 1;
    for _ in 0..pps_count {
        let (unit, next) = length16_unit(record, at)?;
        units.push(unit);
        at = next;
    }
    Some(units)
}

fn length16_unit(data: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let len = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
    let start = at + 2;
    let end = start.checked_add(len)?;
    Some((data.get(start..end)?, end))
}

/// The NAL units of start-code framed `data`. `None` when it does not begin
/// with a start code (after optional zero bytes), which is what a decoder
/// reports as "No start code is found".
fn annexb_nal_units(data: &[u8]) -> Option<Vec<&[u8]>> {
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let first = *starts.first()?;
    // Only zero bytes may come before the first start code.
    if data[..first - 3].iter().any(|b| *b != 0) {
        return None;
    }
    let mut units = Vec::with_capacity(starts.len());
    for (index, start) in starts.iter().enumerate() {
        let mut end = starts.get(index + 1).map_or(data.len(), |next| next - 3);
        // Trailing zeros belong to the next four-byte start code.
        while end > *start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > *start {
            units.push(&data[*start..end]);
        }
    }
    Some(units)
}

fn length_nal_units(data: &[u8], size: usize) -> Option<Vec<&[u8]>> {
    let mut units = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let prefix = data.get(at..at.checked_add(size)?)?;
        let len = prefix
            .iter()
            .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
        // A zero length is not a NAL unit: report the framing as bad
        // rather than hand on an empty unit.
        if len == 0 {
            return None;
        }
        let start = at + size;
        let end = start.checked_add(len)?;
        units.push(data.get(start..end)?);
        at = end;
    }
    Some(units)
}

/// Why a packet would not decode with the take's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PacketProblem {
    /// Start-code framing expected and none found.
    NoStartCode,
    /// Length-prefixed framing that runs past the packet.
    BadLength,
    /// A slice names a picture parameter set neither the header nor the
    /// stream has carried ("non-existing PPS 2 referenced").
    UnknownPps(u32),
}

impl PacketProblem {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NoStartCode => "no_start_code",
            Self::BadLength => "bad_nal_length",
            Self::UnknownPps(_) => "unknown_pps",
        }
    }
}

/// Checks each packet of a take against the header written into its `avcC`.
/// Parameter sets sent in the stream itself count once seen.
#[derive(Debug, Clone)]
pub(crate) struct PacketChecker {
    framing: Framing,
    known: ParameterSets,
}

impl PacketChecker {
    pub(crate) fn new(header: &[u8]) -> Self {
        let framing = if is_avcc(header) {
            Framing::Length(usize::from(header[4] & 0x03) + 1)
        } else {
            Framing::AnnexB
        };
        Self {
            framing,
            known: parameter_sets(header).unwrap_or_default(),
        }
    }

    pub(crate) fn check(&mut self, packet: &[u8]) -> Result<(), PacketProblem> {
        if packet.is_empty() {
            return Ok(());
        }
        let units = match self.framing {
            Framing::AnnexB => annexb_nal_units(packet).ok_or(PacketProblem::NoStartCode)?,
            Framing::Length(size) => {
                length_nal_units(packet, size).ok_or(PacketProblem::BadLength)?
            }
        };
        for nal in units {
            let Some(header) = nal.first() else {
                continue;
            };
            match header & 0x1f {
                NAL_SPS | NAL_PPS => self.known.add(nal),
                NAL_SLICE | NAL_IDR_SLICE => {
                    if let Some(id) = slice_pps_id(nal) {
                        if !self.known.pps.contains(&id) {
                            return Err(PacketProblem::UnknownPps(id));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Reads Exp-Golomb values from a NAL unit's payload, dropping emulation
/// prevention bytes as it goes. Only the first few fields are ever read.
struct Bits<'a> {
    data: &'a [u8],
    byte: usize,
    bit: u8,
    zeros: u8,
}

impl<'a> Bits<'a> {
    /// The payload after the one-byte NAL header.
    fn after_header(nal: &'a [u8]) -> Self {
        Self {
            data: nal.get(1..).unwrap_or(&[]),
            byte: 0,
            bit: 0,
            zeros: 0,
        }
    }

    fn read_bit(&mut self) -> Option<u32> {
        if self.bit == 0 {
            // 00 00 03: the 03 is an emulation prevention byte.
            if self.zeros >= 2 && self.data.get(self.byte) == Some(&3) {
                self.byte += 1;
                self.zeros = 0;
            }
            let current = *self.data.get(self.byte)?;
            self.zeros = if current == 0 { self.zeros + 1 } else { 0 };
        }
        let current = *self.data.get(self.byte)?;
        let value = (current >> (7 - self.bit)) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.byte += 1;
        }
        Some(u32::from(value))
    }

    fn skip(&mut self, bits: u32) -> Option<()> {
        for _ in 0..bits {
            self.read_bit()?;
        }
        Some(())
    }

    fn ue(&mut self) -> Option<u32> {
        let mut leading = 0u32;
        while self.read_bit()? == 0 {
            leading += 1;
            if leading > 31 {
                return None;
            }
        }
        let mut rest = 0u64;
        for _ in 0..leading {
            rest = (rest << 1) | u64::from(self.read_bit()?);
        }
        u32::try_from((1u64 << leading) - 1 + rest).ok()
    }
}

/// `seq_parameter_set_id`, after profile, constraint flags and level.
fn sps_id(nal: &[u8]) -> Option<u32> {
    let mut bits = Bits::after_header(nal);
    bits.skip(24)?;
    bits.ue()
}

/// `pic_parameter_set_id`, the PPS's first field.
fn pps_id(nal: &[u8]) -> Option<u32> {
    Bits::after_header(nal).ue()
}

/// The `pic_parameter_set_id` a slice header names, after
/// `first_mb_in_slice` and `slice_type`.
fn slice_pps_id(nal: &[u8]) -> Option<u32> {
    let mut bits = Bits::after_header(nal);
    bits.ue()?;
    bits.ue()?;
    bits.ue()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes Exp-Golomb fields MSB first, then pads to a byte with a stop bit.
    struct Writer {
        bits: Vec<u8>,
    }

    impl Writer {
        fn new() -> Self {
            Self { bits: Vec::new() }
        }
        fn bits(&mut self, value: u32, count: u32) -> &mut Self {
            for i in (0..count).rev() {
                self.bits.push(((value >> i) & 1) as u8);
            }
            self
        }
        fn ue(&mut self, value: u32) -> &mut Self {
            let coded = value + 1;
            let len = 32 - coded.leading_zeros();
            self.bits(0, len - 1);
            self.bits(coded, len)
        }
        fn finish(&mut self, header: u8) -> Vec<u8> {
            self.bits.push(1);
            while !self.bits.len().is_multiple_of(8) {
                self.bits.push(0);
            }
            let mut out = vec![header];
            for chunk in self.bits.chunks(8) {
                out.push(chunk.iter().fold(0u8, |acc, b| (acc << 1) | b));
            }
            out
        }
    }

    fn sps(id: u32) -> Vec<u8> {
        // profile 100, constraints 0, level 31, then the id.
        Writer::new()
            .bits(100, 8)
            .bits(0, 8)
            .bits(31, 8)
            .ue(id)
            .finish(0x67)
    }

    fn pps(id: u32) -> Vec<u8> {
        Writer::new().ue(id).ue(0).finish(0x68)
    }

    fn slice(idr: bool, pps_id: u32) -> Vec<u8> {
        let mut writer = Writer::new();
        writer.ue(0).ue(if idr { 7 } else { 5 }).ue(pps_id);
        // Some slice data after the header.
        writer.bits(0b1011_0110, 8);
        writer.finish(if idr { 0x65 } else { 0x41 })
    }

    fn annexb(units: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(unit);
        }
        out
    }

    fn avcc(sps_units: &[Vec<u8>], pps_units: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![1, 100, 0, 31, 0xff, 0xe0 | sps_units.len() as u8];
        for unit in sps_units {
            out.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            out.extend_from_slice(unit);
        }
        out.push(pps_units.len() as u8);
        for unit in pps_units {
            out.extend_from_slice(&(unit.len() as u16).to_be_bytes());
            out.extend_from_slice(unit);
        }
        out
    }

    #[test]
    fn reads_parameter_set_ids_from_annexb_and_avcc_headers() {
        let header = annexb(&[sps(0), pps(0)]);
        assert_eq!(header_problem(&header), None);
        let sets = parameter_sets(&header).unwrap();
        assert_eq!(sets.sps, [0].into());
        assert_eq!(sets.pps, [0].into());

        let record = avcc(&[sps(1)], &[pps(2), pps(3)]);
        assert_eq!(header_problem(&record), None);
        let sets = parameter_sets(&record).unwrap();
        assert_eq!(sets.sps, [1].into());
        assert_eq!(sets.pps, [2, 3].into());
    }

    #[test]
    fn a_header_without_both_parameter_sets_is_refused() {
        assert_eq!(header_problem(&[]), Some(HeaderProblem::Empty));
        assert_eq!(
            header_problem(&annexb(&[sps(0)])),
            Some(HeaderProblem::NoPps)
        );
        assert_eq!(
            header_problem(&annexb(&[pps(0)])),
            Some(HeaderProblem::NoSps)
        );
        assert_eq!(
            header_problem(&avcc(&[sps(0)], &[])),
            Some(HeaderProblem::NoPps)
        );
        // Bytes that are neither framing.
        assert_eq!(
            header_problem(&[0x42, 0x13, 0x37, 0x00]),
            Some(HeaderProblem::Unreadable)
        );
        // An avcC whose PPS runs past the end.
        let mut cut = avcc(&[sps(0)], &[pps(0)]);
        cut.truncate(cut.len() - 1);
        assert_eq!(header_problem(&cut), Some(HeaderProblem::Unreadable));
    }

    #[test]
    fn large_ids_and_emulation_prevention_are_read() {
        assert_eq!(pps_id(&pps(31)), Some(31));
        assert_eq!(sps_id(&sps(17)), Some(17));
        // Payload 00 00 01 FF FF FE is 23 zero bits, a one, then 23 ones:
        // (2^23 - 1) + (2^23 - 1). On the wire the encoder inserts an
        // emulation prevention byte (00 00 03 01 ...), which must be dropped.
        let nal = [0x68, 0x00, 0x00, 0x03, 0x01, 0xff, 0xff, 0xfe];
        assert_eq!(pps_id(&nal), Some((1 << 23) - 1 + (1 << 23) - 1));
    }

    #[test]
    fn slices_naming_a_known_pps_pass() {
        let header = annexb(&[sps(0), pps(0)]);
        let mut checker = PacketChecker::new(&header);
        assert_eq!(checker.check(&annexb(&[slice(true, 0)])), Ok(()));
        assert_eq!(checker.check(&annexb(&[slice(false, 0)])), Ok(()));
        // A three-byte start code works too.
        let mut short = vec![0, 0, 1];
        short.extend_from_slice(&slice(false, 0));
        assert_eq!(checker.check(&short), Ok(()));
        assert_eq!(checker.check(&[]), Ok(()));
    }

    #[test]
    fn a_slice_naming_a_pps_the_header_lacks_is_the_reported_bug() {
        // "non-existing PPS 2 referenced": header has PPS 0, slices use 2.
        let header = annexb(&[sps(0), pps(0)]);
        let mut checker = PacketChecker::new(&header);
        assert_eq!(
            checker.check(&annexb(&[slice(true, 2)])),
            Err(PacketProblem::UnknownPps(2))
        );
        // Once the stream carries PPS 2 itself, slices that use it decode.
        assert_eq!(checker.check(&annexb(&[pps(2), slice(true, 2)])), Ok(()));
        assert_eq!(checker.check(&annexb(&[slice(false, 2)])), Ok(()));
    }

    #[test]
    fn an_empty_header_with_in_band_parameter_sets_still_checks() {
        let mut checker = PacketChecker::new(&[]);
        assert_eq!(
            checker.check(&annexb(&[slice(true, 0)])),
            Err(PacketProblem::UnknownPps(0))
        );
        assert_eq!(
            checker.check(&annexb(&[sps(0), pps(0), slice(true, 0)])),
            Ok(())
        );
    }

    #[test]
    fn a_packet_without_a_start_code_is_refused() {
        let header = annexb(&[sps(0), pps(0)]);
        let mut checker = PacketChecker::new(&header);
        // Length-prefixed data handed over where start codes are expected:
        // "No start code is found".
        let unit = slice(true, 0);
        let mut prefixed = (unit.len() as u32).to_be_bytes().to_vec();
        prefixed.extend_from_slice(&unit);
        assert_eq!(checker.check(&prefixed), Err(PacketProblem::NoStartCode));
        assert_eq!(
            checker.check(&[0x65, 0x88, 0x84]),
            Err(PacketProblem::NoStartCode)
        );
    }

    #[test]
    fn avcc_headers_expect_length_prefixed_packets() {
        let header = avcc(&[sps(0)], &[pps(0)]);
        let mut checker = PacketChecker::new(&header);
        let unit = slice(true, 0);
        let mut prefixed = (unit.len() as u32).to_be_bytes().to_vec();
        prefixed.extend_from_slice(&unit);
        assert_eq!(checker.check(&prefixed), Ok(()));
        prefixed.truncate(prefixed.len() - 1);
        assert_eq!(checker.check(&prefixed), Err(PacketProblem::BadLength));
    }

    #[test]
    fn a_zero_length_unit_is_bad_framing_not_a_panic() {
        let header = avcc(&[sps(0)], &[pps(0)]);
        let mut checker = PacketChecker::new(&header);
        assert_eq!(checker.check(&[0, 0, 0, 0]), Err(PacketProblem::BadLength));
        let unit = slice(true, 0);
        let mut packet = (unit.len() as u32).to_be_bytes().to_vec();
        packet.extend_from_slice(&unit);
        packet.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(checker.check(&packet), Err(PacketProblem::BadLength));
    }
}
