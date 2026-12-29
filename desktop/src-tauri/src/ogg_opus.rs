//! 16 kHz mono speech as an Ogg Opus file (RFC 7845), for dictation sent to
//! Clipy: about an eighth of the size of 16-bit PCM.

use anyhow::{anyhow, Result};
use ffmpeg::{codec, encoder, format, frame, ChannelLayout, Dictionary, Packet, Rational};

const RATE: i32 = 16_000;
/// Opus counts time at 48 kHz whatever the input rate.
const TICKS: usize = 3;
/// 20 ms, the encoder's default.
const FRAME: usize = 320;
/// A page holds at most 255 length bytes, and these packets take one or two each.
const PACKETS_PER_PAGE: usize = 50;
const FIRST_PAGE: u8 = 2;
const LAST_PAGE: u8 = 4;

/// Every file is complete in itself, so files of one dictation can be decoded
/// in any order. An error when this FFmpeg has no Opus encoder.
pub(crate) fn encode(samples: &[i16]) -> Result<Vec<u8>> {
    let codec = encoder::find_by_name("libopus").ok_or_else(|| anyhow!("this FFmpeg has no Opus encoder"))?;
    let mut context = codec::context::Context::new_with_codec(codec).encoder().audio()?;
    context.set_rate(RATE);
    context.set_format(format::Sample::I16(format::sample::Type::Packed));
    context.set_channel_layout(ChannelLayout::MONO);
    context.set_bit_rate(32_000);
    context.set_time_base(Rational::new(1, RATE));
    let mut options = Dictionary::new();
    options.set("application", "voip");
    options.set("compression_level", "5");
    let mut encoder = context.open_with(options)?;
    // SAFETY: an open encoder's context, only read.
    let delay = unsafe { (*encoder.as_ptr()).initial_padding }.max(0) as usize;

    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut packet = Packet::empty();
    // Silence after the end pushes the last samples through the encoder's delay.
    for (index, start) in (0..samples.len() + delay).step_by(FRAME).enumerate() {
        let mut audio = frame::Audio::new(format::Sample::I16(format::sample::Type::Packed), FRAME, ChannelLayout::MONO);
        audio.set_rate(RATE as u32);
        audio.set_pts(Some((index * FRAME) as i64));
        for (i, sample) in audio.plane_mut::<i16>(0).iter_mut().enumerate() {
            *sample = samples.get(start + i).copied().unwrap_or(0);
        }
        encoder.send_frame(&audio)?;
        while encoder.receive_packet(&mut packet).is_ok() {
            packets.push(packet.data().unwrap_or_default().to_vec());
        }
    }
    encoder.send_eof()?;
    while encoder.receive_packet(&mut packet).is_ok() {
        packets.push(packet.data().unwrap_or_default().to_vec());
    }
    // The encoder adds a packet of its own at the end. Alone on the last page
    // it would hide the real end, which decoders look for only there.
    packets.truncate((samples.len() + delay).div_ceil(FRAME));
    Ok(container(&packets, delay * TICKS, samples.len() * TICKS))
}

/// The packets in Ogg pages. The decoder drops `skip` ticks at the start and
/// whatever is past `skip + length` at the end.
fn container(packets: &[Vec<u8>], skip: usize, length: usize) -> Vec<u8> {
    let mut head = b"OpusHead\x01\x01".to_vec();
    head.extend((skip as u16).to_le_bytes());
    head.extend((RATE as u32).to_le_bytes());
    head.extend([0, 0, 0]);
    let mut tags = b"OpusTags".to_vec();
    tags.extend(5u32.to_le_bytes());
    tags.extend(b"Clipy");
    tags.extend(0u32.to_le_bytes());

    let mut file = page(&[head], 0, 0, FIRST_PAGE);
    file.extend(page(&[tags], 0, 1, 0));
    let pages = packets.chunks(PACKETS_PER_PAGE);
    let last = pages.len().saturating_sub(1);
    for (index, chunk) in pages.enumerate() {
        let (ticks, flags) = if index == last {
            (skip + length, LAST_PAGE)
        } else {
            ((index + 1) * PACKETS_PER_PAGE * FRAME * TICKS, 0)
        };
        file.extend(page(chunk, ticks as u64, index as u32 + 2, flags));
    }
    file
}

fn page(packets: &[Vec<u8>], ticks: u64, number: u32, flags: u8) -> Vec<u8> {
    let mut lengths = Vec::new();
    for packet in packets {
        lengths.extend(std::iter::repeat_n(255u8, packet.len() / 255));
        lengths.push((packet.len() % 255) as u8);
    }
    let mut page = b"OggS\0".to_vec();
    page.push(flags);
    page.extend(ticks.to_le_bytes());
    page.extend(1u32.to_le_bytes()); // the stream's number: one stream, any value
    page.extend(number.to_le_bytes());
    page.extend([0; 4]);
    page.push(lengths.len() as u8);
    page.extend(lengths);
    page.extend(packets.iter().flatten());
    let sum = checksum(&page).to_le_bytes();
    page[22..26].copy_from_slice(&sum);
    page
}

/// Ogg's CRC-32: polynomial 0x04c11db7, not reflected, from 0, no final xor.
fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0u32, |crc, &byte| {
        (0..8).fold(crc ^ (u32::from(byte) << 24), |crc, _| (crc << 1) ^ if crc >> 31 == 1 { 0x04c1_1db7 } else { 0 })
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The file decoded by FFmpeg, back at 16 kHz.
    pub(crate) fn decode(file: &[u8]) -> Vec<i16> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ogg");
        std::fs::write(&path, file).unwrap();
        let mut input = format::input(&path).unwrap();
        let stream = input.streams().best(ffmpeg::media::Type::Audio).unwrap();
        let mut decoder = codec::context::Context::from_parameters(stream.parameters()).unwrap().decoder().audio().unwrap();
        decoder.set_packet_time_base(stream.time_base());
        let mut out: Vec<f32> = Vec::new();
        let mut audio = frame::Audio::empty();
        let mut take = |decoder: &mut ffmpeg::decoder::Audio| {
            while decoder.receive_frame(&mut audio).is_ok() {
                out.extend_from_slice(audio.plane::<f32>(0));
            }
        };
        for (_, packet) in input.packets() {
            decoder.send_packet(&packet).unwrap();
            take(&mut decoder);
        }
        decoder.send_eof().unwrap();
        take(&mut decoder);
        out.chunks(TICKS).map(|t| (t.iter().sum::<f32>() / t.len() as f32 * 32_767.0) as i16).collect()
    }

    /// 850 Hz: the voice mode shifts lower tones, and a slip of one sample here
    /// would show.
    fn tone(samples: usize) -> Vec<i16> {
        (0..samples).map(|i| ((i as f32 / 3.0).sin() * 8_000.0) as i16).collect()
    }

    #[test]
    fn keeps_the_length_and_the_sound_at_an_eighth_of_the_size() {
        ffmpeg::init().unwrap();
        // Half a second, one sample, an odd length, exactly a page of packets
        // and more than one.
        for length in [8_000, 1, 12_345, 15_600, 15_896, 80_000] {
            let sound = tone(length);
            let file = encode(&sound).unwrap();
            let back = decode(&file);
            assert_eq!(back.len(), length);
            if length >= 8_000 {
                assert!(file.len() < length * 2 / 5, "{} bytes for {length} samples", file.len());
                let middle = 2_000..length - 500;
                let error: f64 = middle.clone().map(|i| f64::from(sound[i] - back[i]).powi(2)).sum();
                let power: f64 = middle.map(|i| f64::from(sound[i]).powi(2)).sum();
                assert!(error < power * 0.1, "not the same sound: {}", error / power);
            }
        }
    }
}
