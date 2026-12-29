//! H.264 parameter sets (SPS and PPS): finding them in a stream and writing
//! the `avcC` header an MP4 keeps them in.
//!
//! Why this exists (1.1.104, Windows): Intel's Media Foundation H.264
//! encoder (`h264_mf` on an Intel-only PC) never hands FFmpeg its SPS and
//! PPS as extradata, only inside each keyframe. FFmpeg's own `mfenc.c` says
//! so ("some versions of the QSV H264 encoder ... don't provide extradata
//! ... it's only available prepended to frames"). The MP4 muxer writes the
//! `moov` at the start of a fragmented file (`empty_moov`), so the `avcC`
//! came out empty (8 bytes, the box header alone) and FFmpeg could not open
//! the take ("Invalid data found when processing input"). Every frame was
//! fine. The encoder now takes the parameter sets from its test frame
//! (`encoder.rs`), and `mp4_avcc_repair` rebuilds the header of a take
//! already written that way.
//!
//! Pure std, no FFmpeg, so it is tested on every platform.

/// NAL unit types (ITU-T H.264, table 7-1).
const NAL_SPS: u8 = 7;
const NAL_PPS: u8 = 8;
/// More than any encoder sends; a guard against reading garbage.
const MAX_SETS: usize = 31;

/// The SPS and PPS of a stream, each without start code or length prefix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParameterSets {
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

impl ParameterSets {
    pub fn is_complete(&self) -> bool {
        !self.sps.is_empty() && !self.pps.is_empty()
    }

    fn push(&mut self, nal: &[u8]) {
        let Some(&header) = nal.first() else { return };
        // forbidden_zero_bit must be 0.
        if header & 0x80 != 0 {
            return;
        }
        let list = match header & 0x1f {
            NAL_SPS if nal.len() >= 4 => &mut self.sps,
            NAL_PPS if nal.len() >= 2 => &mut self.pps,
            _ => return,
        };
        if list.len() < MAX_SETS && !list.iter().any(|known| known == nal) {
            list.push(nal.to_vec());
        }
    }

    /// Annex B form (`00 00 00 01` before each set): what FFmpeg accepts as
    /// H.264 extradata, and what the MP4 muxer turns into an `avcC`.
    pub fn to_annex_b(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for nal in self.sps.iter().chain(self.pps.iter()) {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
        out
    }
}

/// The NAL units of an Annex B buffer (start codes `00 00 01` or
/// `00 00 00 01`). Empty when the buffer has no start code.
pub fn annex_b_nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::with_capacity(starts.len());
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |next| next - 3);
        // Trailing zeros belong to the next four-byte start code.
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            units.push(&data[start..end]);
        }
    }
    units
}

/// Parameter sets in an Annex B packet (an encoder's output). `None` when
/// the packet does not start with a start code.
pub fn from_annex_b(data: &[u8]) -> Option<ParameterSets> {
    let starts_with_code = data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]);
    if !starts_with_code {
        return None;
    }
    let mut sets = ParameterSets::default();
    for nal in annex_b_nal_units(data) {
        sets.push(nal);
    }
    Some(sets)
}

/// Add the parameter sets of one MP4 sample (NAL units, each after a
/// `length_size`-byte big-endian length). Returns false when the sample does
/// not parse that way, so the caller can stop trusting it.
pub fn collect_length_prefixed(data: &[u8], length_size: usize, sets: &mut ParameterSets) -> bool {
    if !(1..=4).contains(&length_size) {
        return false;
    }
    let mut at = 0;
    while at < data.len() {
        if at + length_size > data.len() {
            return false;
        }
        let mut len = 0usize;
        for byte in &data[at..at + length_size] {
            len = (len << 8) | usize::from(*byte);
        }
        at += length_size;
        if len == 0 || at + len > data.len() {
            return false;
        }
        sets.push(&data[at..at + len]);
        at += len;
    }
    true
}

/// The payload of an `avcC` box (AVCDecoderConfigurationRecord, ISO/IEC
/// 14496-15 5.3.3.1) with four-byte NAL lengths, as FFmpeg's
/// `ff_isom_write_avcc` writes it. `None` without an SPS and a PPS.
pub fn avcc_payload(sets: &ParameterSets) -> Option<Vec<u8>> {
    if !sets.is_complete() {
        return None;
    }
    let sps0 = &sets.sps[0];
    let mut out = vec![
        1,       // configurationVersion
        sps0[1], // AVCProfileIndication
        sps0[2], // profile_compatibility
        sps0[3], // AVCLevelIndication
        0xff,    // reserved, lengthSizeMinusOne = 3
        0xe0 | sets.sps.len() as u8,
    ];
    for sps in &sets.sps {
        out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        out.extend_from_slice(sps);
    }
    out.push(sets.pps.len() as u8);
    for pps in &sets.pps {
        out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        out.extend_from_slice(pps);
    }
    // High profiles carry chroma format and bit depths too.
    if matches!(sps0[1], 100 | 110 | 122 | 144) {
        let ext = high_profile_fields(sps0)?;
        out.push(0xfc | ext.chroma_format_idc);
        out.push(0xf8 | ext.bit_depth_luma_minus8);
        out.push(0xf8 | ext.bit_depth_chroma_minus8);
        out.push(0); // numOfSequenceParameterSetExt
    }
    Some(out)
}

struct HighProfileFields {
    chroma_format_idc: u8,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
}

fn high_profile_fields(sps: &[u8]) -> Option<HighProfileFields> {
    // Drop emulation prevention bytes (00 00 03 -> 00 00).
    let mut rbsp = Vec::with_capacity(sps.len());
    let mut zeros = 0;
    for &b in &sps[1..] {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        rbsp.push(b);
    }
    let mut bits = BitReader { data: &rbsp, pos: 24 }; // past profile, flags, level
    bits.ue()?; // seq_parameter_set_id
    let chroma_format_idc = bits.ue()?;
    if chroma_format_idc == 3 {
        bits.bit()?; // separate_colour_plane_flag
    }
    let luma = bits.ue()?;
    let chroma = bits.ue()?;
    if chroma_format_idc > 3 || luma > 7 || chroma > 7 {
        return None;
    }
    Some(HighProfileFields {
        chroma_format_idc: chroma_format_idc as u8,
        bit_depth_luma_minus8: luma as u8,
        bit_depth_chroma_minus8: chroma as u8,
    })
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl BitReader<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.pos / 8)?;
        let bit = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(u32::from(bit))
    }

    /// Unsigned Exp-Golomb.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        let mut value = 0u32;
        for _ in 0..zeros {
            value = (value << 1) | self.bit()?;
        }
        Some((1u32 << zeros) - 1 + value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A baseline SPS/PPS pair. NAL units never end in a zero byte.
    const SPS: [u8; 11] = [0x67, 0x42, 0xc0, 0x0a, 0xd9, 0x11, 0x3e, 0x7f, 0xe0, 0x02, 0x80];
    const PPS: [u8; 4] = [0x68, 0xcb, 0x83, 0xcb];

    #[test]
    fn annex_b_packet_gives_its_sps_and_pps() {
        let mut packet = vec![0, 0, 0, 1];
        packet.extend_from_slice(&SPS);
        packet.extend_from_slice(&[0, 0, 1]);
        packet.extend_from_slice(&PPS);
        packet.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00]);
        let sets = from_annex_b(&packet).unwrap();
        assert_eq!(sets.sps, vec![SPS.to_vec()]);
        assert_eq!(sets.pps, vec![PPS.to_vec()]);
        let again = from_annex_b(&sets.to_annex_b()).unwrap();
        assert_eq!(again, sets);
    }

    #[test]
    fn packet_without_start_code_is_not_annex_b() {
        assert!(from_annex_b(&[0, 0, 0, 11, 0x67, 1, 2, 3]).is_none());
    }

    #[test]
    fn keyframe_without_parameter_sets_is_incomplete() {
        let sets = from_annex_b(&[0, 0, 0, 1, 0x65, 0x88, 0x84]).unwrap();
        assert!(!sets.is_complete());
        assert!(avcc_payload(&sets).is_none());
    }

    #[test]
    fn length_prefixed_sample_parses_and_rejects_garbage() {
        let mut sample = Vec::new();
        for nal in [&SPS[..], &PPS[..], &[0x65, 0x88, 0x84][..]] {
            sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            sample.extend_from_slice(nal);
        }
        let mut sets = ParameterSets::default();
        assert!(collect_length_prefixed(&sample, 4, &mut sets));
        assert!(sets.is_complete());
        let mut none = ParameterSets::default();
        assert!(!collect_length_prefixed(&[0, 0, 0, 99, 1], 4, &mut none));
    }

    #[test]
    fn baseline_avcc_matches_the_record_layout() {
        let sets = ParameterSets {
            sps: vec![SPS.to_vec()],
            pps: vec![PPS.to_vec()],
        };
        let avcc = avcc_payload(&sets).unwrap();
        assert_eq!(&avcc[..6], &[1, 0x42, 0xc0, 0x0a, 0xff, 0xe1]);
        assert_eq!(&avcc[6..8], &[0, 11]);
        assert_eq!(&avcc[8..19], &SPS);
        assert_eq!(avcc[19], 1);
        assert_eq!(&avcc[20..22], &[0, 4]);
        assert_eq!(&avcc[22..], &PPS);
    }

    #[test]
    fn high_profile_avcc_carries_chroma_and_bit_depth() {
        // profile 100, level 31; sps_id=0 (1), chroma 1 (010), luma 0 (1),
        // chroma depth 0 (1), then padding: 1 010 1 1 00 = 0xac.
        let sps = vec![0x67, 100, 0, 31, 0xac, 0x00];
        let sets = ParameterSets {
            sps: vec![sps],
            pps: vec![PPS.to_vec()],
        };
        let avcc = avcc_payload(&sets).unwrap();
        assert_eq!(&avcc[avcc.len() - 4..], &[0xfd, 0xf8, 0xf8, 0]);
    }
}
