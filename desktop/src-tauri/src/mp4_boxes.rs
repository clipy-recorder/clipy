//! Does a local MP4 hold any media, judged from its top-level boxes only.
//!
//! Beta 1.1.81 on Windows left a 1.2 KB `<id>.mp4` behind when a start
//! failed offline: the encoder had written `ftyp` + `moov` (fragmented MP4,
//! `empty_moov`) and nothing else. Home then offered it for recovery, and
//! once uploaded the server's ffmpeg failed on it. A file like that holds
//! nothing anyone could want back.
//!
//! The walk reads 8 or 16 header bytes per box and seeks past the payload,
//! so a long recording costs a handful of reads. It is deliberately
//! one-sided: only a clean walk to the end of the file that saw no `moof`
//! and no non-empty `mdat` is [`Mp4Media::HeaderOnly`]. Anything it cannot
//! read with certainty is [`Mp4Media::Unknown`] and callers must treat that
//! as "keep it", so a damaged take that may still hold video is never
//! deleted. The server applies the same rule at `/finalize`.

#[cfg(any(target_os = "linux", test))]
use std::io::Write;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mp4Media {
    /// At least one `moof`, or an `mdat` with payload bytes.
    HasMedia,
    /// A clean walk found only header boxes (`ftyp`, `moov`, `free`, ...).
    HeaderOnly,
    /// Not an MP4, or a box the walk could not follow. Keep the file.
    Unknown,
}

/// More top-level boxes than any real recording reaches before its first
/// fragment; past this the answer is `Unknown`, never `HeaderOnly`.
const MAX_TOP_LEVEL_BOXES: u32 = 4096;

pub fn scan<R: Read + Seek>(reader: &mut R, len: u64) -> io::Result<Mp4Media> {
    let mut offset: u64 = 0;
    for index in 0..MAX_TOP_LEVEL_BOXES {
        if offset == len {
            return Ok(if index == 0 {
                Mp4Media::Unknown
            } else {
                Mp4Media::HeaderOnly
            });
        }
        let remaining = len - offset;
        if remaining < 8 {
            return Ok(Mp4Media::Unknown);
        }
        reader.seek(SeekFrom::Start(offset))?;
        let mut head = [0u8; 16];
        let want = remaining.min(16) as usize;
        reader.read_exact(&mut head[..want])?;
        let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let kind = [head[4], head[5], head[6], head[7]];
        if index == 0 && &kind != b"ftyp" {
            return Ok(Mp4Media::Unknown);
        }
        let (box_size, header_len) = match size32 {
            1 => {
                if want < 16 {
                    return Ok(Mp4Media::Unknown);
                }
                let mut large = [0u8; 8];
                large.copy_from_slice(&head[8..16]);
                (u64::from_be_bytes(large), 16u64)
            }
            0 => (remaining, 8u64),
            n => (u64::from(n), 8u64),
        };
        if box_size < header_len {
            return Ok(Mp4Media::Unknown);
        }
        let available = box_size.min(remaining);
        match &kind {
            b"moof" => return Ok(Mp4Media::HasMedia),
            b"mdat" => {
                if available > header_len {
                    return Ok(Mp4Media::HasMedia);
                }
                if box_size > header_len {
                    // Declared payload, none of it on disk yet.
                    return Ok(Mp4Media::Unknown);
                }
            }
            _ => {}
        }
        if box_size > remaining {
            return Ok(Mp4Media::Unknown);
        }
        offset += box_size;
    }
    Ok(Mp4Media::Unknown)
}

/// [`scan`] on a file. Any I/O error reads as `Unknown` (keep the file).
pub fn scan_file(path: &Path) -> Mp4Media {
    let result = std::fs::File::open(path).and_then(|mut file| {
        let len = file.metadata()?.len();
        scan(&mut file, len)
    });
    match result {
        Ok(media) => media,
        Err(err) => {
            tracing::debug!(path = %path.display(), "mp4 box scan failed: {err}");
            Mp4Media::Unknown
        }
    }
}

/// How many leading bytes of a fragmented MP4 to read back so that only
/// whole fragments are kept: up to the end of the last `mdat` that ends
/// within `limit`, and at least through the first `mdat` if it ends within
/// `hard_limit`. `None`
/// when no `mdat` ends within `hard_limit`, or the file is not an MP4 the
/// walk can follow. Used by the encoder's post-stop check
/// (`encoder::check_recorded_video`), which must never feed the decoder a
/// cut-off fragment and blame the encoder for it.
pub fn complete_prefix_len<R: Read + Seek>(
    reader: &mut R,
    len: u64,
    limit: u64,
    hard_limit: u64,
) -> io::Result<Option<u64>> {
    let mut offset: u64 = 0;
    let mut last_mdat_end: Option<u64> = None;
    for index in 0..MAX_TOP_LEVEL_BOXES {
        let remaining = len.saturating_sub(offset);
        if remaining < 8 {
            break;
        }
        reader.seek(SeekFrom::Start(offset))?;
        let mut head = [0u8; 16];
        let want = remaining.min(16) as usize;
        reader.read_exact(&mut head[..want])?;
        let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
        let kind = [head[4], head[5], head[6], head[7]];
        if index == 0 && &kind != b"ftyp" {
            return Ok(None);
        }
        let box_size = match size32 {
            1 if want == 16 => u64::from_be_bytes(head[8..16].try_into().expect("8 bytes")),
            // A box running to the end of the file, or a cut-off one.
            0 | 1 => break,
            n => u64::from(n),
        };
        if box_size < 8 || box_size > remaining {
            break;
        }
        let end = offset + box_size;
        let cap = if last_mdat_end.is_some() {
            limit
        } else {
            hard_limit
        };
        if end > cap {
            break;
        }
        offset = end;
        if &kind == b"mdat" && box_size > 8 {
            last_mdat_end = Some(end);
        }
    }
    Ok(last_mdat_end)
}

/// Write `duration_ms` into the movie header (`mvhd`) of a finished take.
///
/// The encoder writes a fragmented MP4 with `empty_moov`: the `moov` goes
/// out before any media, so its `mvhd` says the movie lasts 0, and with
/// `skip_trailer` there is no `mfra` index either. AVFoundation and Media
/// Foundation add up the fragments; GStreamer, which plays the Linux library
/// and viewer through WebKitGTK, trusts the 0 and shows the length of the
/// first fragment or so, with a seek bar to match. The `moov` keeps its size,
/// so the field is rewritten in place. `Ok(false)` when the file has no
/// `mvhd` where a recording keeps it.
#[cfg(any(target_os = "linux", test))]
pub fn set_movie_duration<F: Read + Write + Seek>(
    file: &mut F,
    len: u64,
    duration_ms: u64,
) -> io::Result<bool> {
    movie_duration(file, len, duration_ms, false)
}

/// [`set_movie_duration`], but only when `mvhd` still says 0: for takes whose
/// encoder never finished cleanly (a crash, a flush error) or that an older
/// build wrote. `Ok(false)` when there was nothing to fill.
#[cfg(any(target_os = "linux", test))]
pub fn fill_movie_duration<F: Read + Write + Seek>(
    file: &mut F,
    len: u64,
    duration_ms: u64,
) -> io::Result<bool> {
    movie_duration(file, len, duration_ms, true)
}

/// [`fill_movie_duration`] on a file, best effort.
#[cfg(target_os = "linux")]
pub fn fill_movie_duration_in(path: &Path, duration_ms: u64) -> bool {
    let result = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .and_then(|mut file| {
            let len = file.metadata()?.len();
            fill_movie_duration(&mut file, len, duration_ms)
        });
    match result {
        Ok(filled) => filled,
        Err(err) => {
            tracing::debug!(path = %path.display(), "mvhd duration not filled: {err}");
            false
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn movie_duration<F: Read + Write + Seek>(
    file: &mut F,
    len: u64,
    duration_ms: u64,
    only_if_zero: bool,
) -> io::Result<bool> {
    let mut offset = 0u64;
    // `ftyp`, then `moov`: a recording has a handful of boxes before it.
    for _ in 0..8 {
        let Some((size, header)) = box_at(file, offset, len)? else {
            return Ok(false);
        };
        if &header.kind == b"moov" {
            let end = offset + size;
            let mut child = offset + header.len;
            while child < end {
                let Some((child_size, child_header)) = box_at(file, child, end)? else {
                    return Ok(false);
                };
                if &child_header.kind == b"mvhd" {
                    return write_mvhd_duration(
                        file,
                        child + child_header.len,
                        duration_ms,
                        only_if_zero,
                    );
                }
                child += child_size;
            }
            return Ok(false);
        }
        offset += size;
    }
    Ok(false)
}

#[cfg(any(target_os = "linux", test))]
struct BoxHeader {
    kind: [u8; 4],
    len: u64,
}

/// The size and header of the box at `offset`, when it fits before `end`.
#[cfg(any(target_os = "linux", test))]
fn box_at<F: Read + Seek>(
    file: &mut F,
    offset: u64,
    end: u64,
) -> io::Result<Option<(u64, BoxHeader)>> {
    if end.saturating_sub(offset) < 8 {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut head = [0u8; 8];
    file.read_exact(&mut head)?;
    let kind = [head[4], head[5], head[6], head[7]];
    let (size, len) = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
        1 => {
            let mut large = [0u8; 8];
            file.read_exact(&mut large)?;
            (u64::from_be_bytes(large), 16)
        }
        0 => (end - offset, 8),
        n => (u64::from(n), 8),
    };
    Ok((size >= len && size <= end - offset).then_some((size, BoxHeader { kind, len })))
}

/// `payload` is where the `mvhd` full-box version byte sits.
#[cfg(any(target_os = "linux", test))]
fn write_mvhd_duration<F: Read + Write + Seek>(
    file: &mut F,
    payload: u64,
    duration_ms: u64,
    only_if_zero: bool,
) -> io::Result<bool> {
    file.seek(SeekFrom::Start(payload))?;
    let mut version = [0u8; 4];
    file.read_exact(&mut version)?;
    // Creation and modification times come first: 4 bytes each in version
    // 0, 8 in version 1. Then the timescale (4) and the duration (4 or 8).
    let times = match version[0] {
        0 => 8,
        1 => 16,
        _ => return Ok(false),
    };
    file.seek(SeekFrom::Start(payload + 4 + times))?;
    let mut timescale = [0u8; 4];
    file.read_exact(&mut timescale)?;
    let timescale = u64::from(u32::from_be_bytes(timescale));
    if timescale == 0 {
        return Ok(false);
    }
    let duration = duration_ms.saturating_mul(timescale) / 1000;
    if only_if_zero {
        let at = file.stream_position()?;
        let mut current = [0u8; 8];
        let width = if version[0] == 0 { 4 } else { 8 };
        file.read_exact(&mut current[..width])?;
        if current[..width].iter().any(|&b| b != 0) {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(at))?;
    }
    if version[0] == 0 {
        let Ok(duration) = u32::try_from(duration) else {
            return Ok(false);
        };
        file.write_all(&duration.to_be_bytes())?;
    } else {
        file.write_all(&duration.to_be_bytes())?;
    }
    file.flush()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn boxed(kind: &[u8; 4], payload: usize) -> Vec<u8> {
        let mut out = ((8 + payload) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend(std::iter::repeat_n(1u8, payload));
        out
    }

    fn header() -> Vec<u8> {
        let mut out = boxed(b"ftyp", 20);
        out.extend(boxed(b"moov", 1200));
        out
    }

    fn run(bytes: &[u8]) -> Mp4Media {
        scan(&mut Cursor::new(bytes), bytes.len() as u64).unwrap()
    }

    fn prefix(bytes: &[u8], limit: u64, hard: u64) -> Option<u64> {
        complete_prefix_len(&mut Cursor::new(bytes), bytes.len() as u64, limit, hard).unwrap()
    }

    #[test]
    fn the_read_back_prefix_keeps_whole_fragments_only() {
        let mut bytes = header();
        let after_header = bytes.len() as u64;
        for _ in 0..3 {
            bytes.extend(boxed(b"moof", 40));
            bytes.extend(boxed(b"mdat", 1000));
        }
        let fragment = 48 + 1008;
        // Everything fits.
        assert_eq!(prefix(&bytes, 1 << 20, 1 << 20), Some(bytes.len() as u64));
        // A limit inside the second fragment keeps the first whole.
        let limit = after_header + fragment + 500;
        assert_eq!(
            prefix(&bytes, limit, 1 << 20),
            Some(after_header + fragment)
        );
        // A first fragment past the limit is still kept, up to the hard limit.
        assert_eq!(prefix(&bytes, 10, 1 << 20), Some(after_header + fragment));
        assert_eq!(prefix(&bytes, 10, after_header + 100), None);
        // A file cut inside its first mdat has nothing whole to read.
        let cut = &bytes[..(after_header + 48 + 500) as usize];
        assert_eq!(prefix(cut, 1 << 20, 1 << 20), None);
        // A cut further on keeps what came before it.
        let cut = &bytes[..(after_header + fragment + 600) as usize];
        assert_eq!(prefix(cut, 1 << 20, 1 << 20), Some(after_header + fragment));
        // Not an MP4.
        assert_eq!(prefix(&boxed(b"moov", 10), 1 << 20, 1 << 20), None);
        assert_eq!(prefix(&header(), 1 << 20, 1 << 20), None);
    }

    #[test]
    fn header_only_fragmented_mp4_has_no_media() {
        assert_eq!(run(&header()), Mp4Media::HeaderOnly);
    }

    #[test]
    fn one_fragment_is_media() {
        let mut bytes = header();
        bytes.extend(boxed(b"moof", 40));
        bytes.extend(boxed(b"mdat", 500));
        assert_eq!(run(&bytes), Mp4Media::HasMedia);
    }

    #[test]
    fn progressive_mdat_is_media() {
        let mut bytes = boxed(b"ftyp", 20);
        bytes.extend(boxed(b"mdat", 900));
        bytes.extend(boxed(b"moov", 100));
        assert_eq!(run(&bytes), Mp4Media::HasMedia);
    }

    #[test]
    fn empty_mdat_is_not_media() {
        let mut bytes = header();
        bytes.extend(boxed(b"mdat", 0));
        assert_eq!(run(&bytes), Mp4Media::HeaderOnly);
    }

    #[test]
    fn truncated_header_box_is_unknown_not_header_only() {
        let bytes = header();
        assert_eq!(run(&bytes[..600]), Mp4Media::Unknown);
    }

    #[test]
    fn truncated_fragment_is_media() {
        let mut bytes = header();
        bytes.extend(boxed(b"moof", 40));
        bytes.extend(boxed(b"mdat", 500));
        let cut = bytes.len() - 100;
        assert_eq!(run(&bytes[..cut]), Mp4Media::HasMedia);
        // Cut inside the moof header itself: still a fragment was started.
        let moof_at = header().len();
        assert_eq!(run(&bytes[..moof_at + 8]), Mp4Media::HasMedia);
    }

    #[test]
    fn a_few_stray_bytes_after_the_header_are_unknown() {
        let mut bytes = header();
        bytes.extend_from_slice(&[0, 0, 0]);
        assert_eq!(run(&bytes), Mp4Media::Unknown);
    }

    #[test]
    fn mdat_to_end_of_file_and_64_bit_sizes() {
        let mut to_eof = header();
        let mut mdat = boxed(b"mdat", 300);
        mdat[..4].copy_from_slice(&0u32.to_be_bytes());
        to_eof.extend(mdat);
        assert_eq!(run(&to_eof), Mp4Media::HasMedia);

        let mut large = header();
        large.extend_from_slice(&1u32.to_be_bytes());
        large.extend_from_slice(b"mdat");
        large.extend_from_slice(&(16u64 + 200).to_be_bytes());
        large.extend(std::iter::repeat_n(1u8, 200));
        assert_eq!(run(&large), Mp4Media::HasMedia);
    }

    #[test]
    fn not_an_mp4_is_unknown() {
        assert_eq!(run(&[]), Mp4Media::Unknown);
        assert_eq!(
            run(&[0x1a, 0x45, 0xdf, 0xa3, 0, 0, 0, 0, 0]),
            Mp4Media::Unknown
        );
        assert_eq!(run(&boxed(b"moov", 50)), Mp4Media::Unknown);
    }

    #[test]
    fn a_box_smaller_than_its_header_is_unknown() {
        let mut bytes = boxed(b"ftyp", 20);
        bytes.extend_from_slice(&4u32.to_be_bytes());
        bytes.extend_from_slice(b"free");
        assert_eq!(run(&bytes), Mp4Media::Unknown);
    }

    /// `mvhd` version 0: version/flags, two times, timescale, duration.
    fn mvhd_v0(timescale: u32, duration: u32) -> Vec<u8> {
        let mut payload = vec![0u8; 12];
        payload.extend_from_slice(&timescale.to_be_bytes());
        payload.extend_from_slice(&duration.to_be_bytes());
        payload.extend(std::iter::repeat_n(0u8, 80));
        let mut out = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(b"mvhd");
        out.extend(payload);
        out
    }

    fn container(kind: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = children.concat();
        let mut out = ((8 + body.len()) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend(body);
        out
    }

    #[test]
    fn movie_duration_is_written_into_mvhd_in_place() {
        let moov = container(b"moov", &[mvhd_v0(1000, 0), boxed(b"trak", 64)]);
        let mut bytes = boxed(b"ftyp", 20);
        bytes.extend(&moov);
        bytes.extend(boxed(b"moof", 40));
        bytes.extend(boxed(b"mdat", 500));
        let before = bytes.clone();
        let len = bytes.len() as u64;
        let mut file = Cursor::new(bytes);
        assert!(set_movie_duration(&mut file, len, 288_074).unwrap());
        let after = file.into_inner();
        assert_eq!(after.len(), before.len());
        // ftyp (28) + moov header (8) + mvhd header (8) + 12 bytes + timescale.
        let at = 28 + 8 + 8 + 16;
        assert_eq!(after[at..at + 4], 288_074u32.to_be_bytes());
        let mut changed = (0..after.len()).filter(|&i| after[i] != before[i]);
        assert!(changed.all(|i| (at..at + 4).contains(&i)));
    }

    #[test]
    fn fill_only_writes_a_zero_duration() {
        let moov = container(b"moov", &[mvhd_v0(1000, 0), boxed(b"trak", 64)]);
        let mut bytes = boxed(b"ftyp", 20);
        bytes.extend(&moov);
        let len = bytes.len() as u64;
        let at = 28 + 8 + 8 + 16;
        let mut file = Cursor::new(bytes);
        assert!(fill_movie_duration(&mut file, len, 5_000).unwrap());
        assert_eq!(file.get_ref()[at..at + 4], 5_000u32.to_be_bytes());
        assert!(!fill_movie_duration(&mut file, len, 9_000).unwrap());
        assert_eq!(file.get_ref()[at..at + 4], 5_000u32.to_be_bytes());
    }

    #[test]
    fn movie_duration_needs_an_mvhd() {
        let mut bytes = boxed(b"ftyp", 20);
        bytes.extend(container(b"moov", &[boxed(b"trak", 64)]));
        let len = bytes.len() as u64;
        let before = bytes.clone();
        let mut file = Cursor::new(bytes);
        assert!(!set_movie_duration(&mut file, len, 1000).unwrap());
        assert_eq!(file.into_inner(), before);
        let mut junk = Cursor::new(vec![0xffu8; 64]);
        assert!(!set_movie_duration(&mut junk, 64, 1000).unwrap());
    }

    #[test]
    fn scan_file_reads_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("header.mp4");
        std::fs::write(&path, header()).unwrap();
        assert_eq!(scan_file(&path), Mp4Media::HeaderOnly);
        assert_eq!(
            scan_file(&dir.path().join("missing.mp4")),
            Mp4Media::Unknown
        );
    }
}
