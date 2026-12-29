//! Give a fragmented MP4 whose `avcC` is empty the SPS and PPS its frames
//! carry, so FFmpeg and players can open it.
//!
//! Takes recorded by 1.1.104 on Intel-only Windows PCs (Media Foundation
//! encoder, see `avcc`) have an 8-byte `avcC`. Everything else in the file
//! is sound: the muxer still wrote every frame with four-byte NAL lengths,
//! and each keyframe starts with its SPS and PPS. The repair reads the
//! first video samples through `moof`/`trun`, builds the `avcC` and writes
//! the file again with the new `moov`. Fragments address their data from
//! their own `moof` (`default-base-is-moof`), so growing the `moov` moves
//! nothing they point at; a file that uses absolute offsets is left alone.
//!
//! Pure std, tested on every platform.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::avcc::{self, ParameterSets};

/// What [`repair_file`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Repair {
    /// The header already had its parameter sets (or there is no H.264
    /// track): nothing to do.
    NotNeeded,
    /// The `avcC` was empty and has been filled in.
    Repaired,
    /// The `avcC` is empty but the file could not be repaired safely.
    Unrepairable(&'static str),
}

/// The `moov` of any real recording is small; past this, give up.
const MAX_MOOV: u64 = 16 * 1024 * 1024;
/// How far into the take to look for a keyframe's parameter sets.
const MAX_FRAGMENTS: usize = 64;
const MAX_SAMPLE: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
struct BoxAt {
    offset: u64,
    size: u64,
    header: u64,
    kind: [u8; 4],
}

fn read_box_header<R: Read + Seek>(r: &mut R, offset: u64, end: u64) -> io::Result<Option<BoxAt>> {
    if end.saturating_sub(offset) < 8 {
        return Ok(None);
    }
    r.seek(SeekFrom::Start(offset))?;
    let mut head = [0u8; 8];
    r.read_exact(&mut head)?;
    let size32 = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
    let kind = [head[4], head[5], head[6], head[7]];
    let (size, header) = match size32 {
        0 => (end - offset, 8),
        1 => {
            let mut large = [0u8; 8];
            r.read_exact(&mut large)?;
            (u64::from_be_bytes(large), 16)
        }
        n => (u64::from(n), 8),
    };
    if size < header || offset + size > end {
        return Ok(None);
    }
    Ok(Some(BoxAt {
        offset,
        size,
        header,
        kind,
    }))
}

/// Child boxes of `data[start..end]` (an in-memory box payload).
fn children(data: &[u8], start: usize, end: usize) -> Vec<(usize, usize, [u8; 4])> {
    let mut out = Vec::new();
    let mut at = start;
    while at + 8 <= end {
        let size = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().unwrap();
        // 64-bit sizes do not occur inside a recording's moov or moof.
        if size < 8 || at + size > end {
            break;
        }
        out.push((at, size, kind));
        at += size;
    }
    out
}

fn child(data: &[u8], start: usize, end: usize, kind: &[u8; 4]) -> Option<(usize, usize)> {
    children(data, start, end)
        .into_iter()
        .find(|(_, _, k)| k == kind)
        .map(|(at, size, _)| (at, size))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()))
}

/// Where the empty `avcC` sits in the `moov`, and the boxes enclosing it
/// (their offsets within `moov`, `moov` itself first), whose sizes grow.
struct EmptyAvcc {
    track_id: u32,
    avcc_at: usize,
    ancestors: Vec<usize>,
}

fn find_empty_avcc(moov: &[u8]) -> Result<Option<EmptyAvcc>, &'static str> {
    for (trak_at, trak_size, kind) in children(moov, 8, moov.len()) {
        if &kind != b"trak" {
            continue;
        }
        let trak_end = trak_at + trak_size;
        let Some((mdia_at, mdia_size)) = child(moov, trak_at + 8, trak_end, b"mdia") else {
            continue;
        };
        let mdia_end = mdia_at + mdia_size;
        let is_video = child(moov, mdia_at + 8, mdia_end, b"hdlr")
            .and_then(|(at, _)| moov.get(at + 16..at + 20))
            .is_some_and(|handler| handler == b"vide");
        if !is_video {
            continue;
        }
        let Some((minf_at, minf_size)) = child(moov, mdia_at + 8, mdia_end, b"minf") else {
            continue;
        };
        let Some((stbl_at, stbl_size)) = child(moov, minf_at + 8, minf_at + minf_size, b"stbl")
        else {
            continue;
        };
        let stbl_end = stbl_at + stbl_size;
        // A file with chunk offsets in the moov is not fragmented the way
        // Clipy writes it; moving its moov would break them.
        for table in [b"stco", b"co64"] {
            if let Some((at, _)) = child(moov, stbl_at + 8, stbl_end, table) {
                if be32(moov, at + 12).unwrap_or(1) != 0 {
                    return Err("chunk offsets in the header");
                }
            }
        }
        let Some((stsd_at, stsd_size)) = child(moov, stbl_at + 8, stbl_end, b"stsd") else {
            continue;
        };
        // stsd: full box header (4) and entry count (4) before the entries.
        let Some((entry_at, entry_size, entry_kind)) =
            children(moov, stsd_at + 16, stsd_at + stsd_size).into_iter().next()
        else {
            continue;
        };
        if &entry_kind != b"avc1" {
            return Ok(None);
        }
        // VisualSampleEntry: 8 header + 78 bytes of fields, then boxes.
        let Some((avcc_at, avcc_size)) =
            child(moov, entry_at + 86, entry_at + entry_size, b"avcC")
        else {
            return Ok(None);
        };
        // version 1 + profile, compatibility, level, length size, SPS count.
        if avcc_size >= 8 + 7 {
            return Ok(None);
        }
        let tkhd = child(moov, trak_at + 8, trak_end, b"tkhd").ok_or("no track header")?;
        let version = moov.get(tkhd.0 + 8).copied().ok_or("short track header")?;
        let id_at = if version == 1 { tkhd.0 + 28 } else { tkhd.0 + 20 };
        let track_id = be32(moov, id_at).ok_or("short track header")?;
        return Ok(Some(EmptyAvcc {
            track_id,
            avcc_at,
            ancestors: vec![0, trak_at, mdia_at, minf_at, stbl_at, stsd_at, entry_at],
        }));
    }
    Ok(None)
}

/// The SPS and PPS in the first video samples of the take.
fn parameter_sets_from_fragments<R: Read + Seek>(
    r: &mut R,
    from: u64,
    len: u64,
    track_id: u32,
) -> Result<ParameterSets, &'static str> {
    let mut sets = ParameterSets::default();
    let mut offset = from;
    let mut fragments = 0;
    while let Some(top) = read_box_header(r, offset, len).map_err(|_| "read failed")? {
        offset = top.offset + top.size;
        if &top.kind != b"moof" {
            continue;
        }
        fragments += 1;
        if fragments > MAX_FRAGMENTS {
            break;
        }
        if top.size > MAX_MOOV {
            return Err("fragment header too large");
        }
        let mut moof = vec![0u8; top.size as usize];
        r.seek(SeekFrom::Start(top.offset)).map_err(|_| "read failed")?;
        r.read_exact(&mut moof).map_err(|_| "read failed")?;
        let start = top.header as usize;
        for (traf_at, traf_size, kind) in children(&moof, start, moof.len()) {
            if &kind != b"traf" {
                continue;
            }
            let traf_end = traf_at + traf_size;
            let Some((tfhd_at, _)) = child(&moof, traf_at + 8, traf_end, b"tfhd") else {
                continue;
            };
            let flags = be32(&moof, tfhd_at + 8).ok_or("short tfhd")? & 0x00ff_ffff;
            if be32(&moof, tfhd_at + 12) != Some(track_id) {
                continue;
            }
            if flags & 0x01 != 0 {
                return Err("absolute data offsets");
            }
            let mut field = tfhd_at + 16;
            if flags & 0x02 != 0 {
                field += 4;
            }
            if flags & 0x08 != 0 {
                field += 4;
            }
            let default_size = if flags & 0x10 != 0 { be32(&moof, field) } else { None };
            for (trun_at, _, kind) in children(&moof, traf_at + 8, traf_end) {
                if &kind != b"trun" {
                    continue;
                }
                let tflags = be32(&moof, trun_at + 8).ok_or("short trun")? & 0x00ff_ffff;
                let count = be32(&moof, trun_at + 12).ok_or("short trun")?;
                let mut at = trun_at + 16;
                // default-base-is-moof: data offsets count from the moof.
                let mut data = top.offset;
                if tflags & 0x01 != 0 {
                    let off = be32(&moof, at).ok_or("short trun")? as i32;
                    data = top.offset.checked_add_signed(i64::from(off)).ok_or("bad offset")?;
                    at += 4;
                }
                if tflags & 0x04 != 0 {
                    at += 4;
                }
                for _ in 0..count.min(4) {
                    if tflags & 0x100 != 0 {
                        at += 4;
                    }
                    let size = if tflags & 0x200 != 0 {
                        let s = be32(&moof, at).ok_or("short trun")?;
                        at += 4;
                        s
                    } else {
                        default_size.ok_or("no sample size")?
                    };
                    if tflags & 0x400 != 0 {
                        at += 4;
                    }
                    if tflags & 0x800 != 0 {
                        at += 4;
                    }
                    let size = u64::from(size);
                    if size > MAX_SAMPLE || data + size > len {
                        return Err("sample out of range");
                    }
                    let mut sample = vec![0u8; size as usize];
                    r.seek(SeekFrom::Start(data)).map_err(|_| "read failed")?;
                    r.read_exact(&mut sample).map_err(|_| "read failed")?;
                    if !avcc::collect_length_prefixed(&sample, 4, &mut sets) {
                        return Err("frames are not length-prefixed");
                    }
                    if sets.is_complete() {
                        return Ok(sets);
                    }
                    data += size;
                }
            }
        }
    }
    Err("no SPS/PPS in the first frames")
}

/// Repair `path` in place when its `avcC` is empty. The new file is written
/// beside it and renamed over it, so a failure leaves the original intact.
pub fn repair_file(path: &Path) -> io::Result<Repair> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut offset = 0;
    let mut moov_box = None;
    while let Some(top) = read_box_header(&mut file, offset, len)? {
        if &top.kind == b"moov" {
            moov_box = Some(top);
            break;
        }
        if &top.kind == b"moof" || &top.kind == b"mdat" {
            break;
        }
        offset = top.offset + top.size;
    }
    let Some(moov_box) = moov_box else {
        return Ok(Repair::NotNeeded);
    };
    if moov_box.header != 8 || moov_box.size > MAX_MOOV {
        return Ok(Repair::Unrepairable("unexpected movie header"));
    }
    let mut moov = vec![0u8; moov_box.size as usize];
    file.seek(SeekFrom::Start(moov_box.offset))?;
    file.read_exact(&mut moov)?;
    let empty = match find_empty_avcc(&moov) {
        Ok(Some(empty)) => empty,
        Ok(None) => return Ok(Repair::NotNeeded),
        Err(why) => return Ok(Repair::Unrepairable(why)),
    };
    let moov_end = moov_box.offset + moov_box.size;
    let sets = match parameter_sets_from_fragments(&mut file, moov_end, len, empty.track_id) {
        Ok(sets) => sets,
        Err(why) => return Ok(Repair::Unrepairable(why)),
    };
    let Some(payload) = avcc::avcc_payload(&sets) else {
        return Ok(Repair::Unrepairable("unreadable SPS"));
    };

    let old_size = be32(&moov, empty.avcc_at).unwrap() as usize;
    let mut avcc_box = Vec::with_capacity(8 + payload.len());
    avcc_box.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    avcc_box.extend_from_slice(b"avcC");
    avcc_box.extend_from_slice(&payload);
    let grow = (avcc_box.len() - old_size) as u32;
    for &at in &empty.ancestors {
        let size = be32(&moov, at).unwrap();
        moov[at..at + 4].copy_from_slice(&(size + grow).to_be_bytes());
    }
    moov.splice(empty.avcc_at..empty.avcc_at + old_size, avcc_box);

    let tmp = path.with_extension("mp4.repair");
    let result = (|| -> io::Result<()> {
        let mut out = File::create(&tmp)?;
        file.seek(SeekFrom::Start(0))?;
        io::copy(&mut (&mut file).take(moov_box.offset), &mut out)?;
        out.write_all(&moov)?;
        file.seek(SeekFrom::Start(moov_end))?;
        io::copy(&mut file, &mut out)?;
        out.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(Repair::Repaired)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fragmented MP4 like Clipy's (empty moov, default-base-is-moof,
    /// SPS/PPS in every keyframe), made by the system ffmpeg. `None` where
    /// there is no ffmpeg with libx264, so the test is skipped there.
    fn fragmented_take(dir: &Path, profile: &str) -> Option<std::path::PathBuf> {
        let out = dir.join(format!("take-{profile}.mp4"));
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=64x36:rate=30"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "3"])
            .args(["-c:v", "libx264", "-profile:v", profile, "-pix_fmt", "yuv420p", "-g", "30"])
            .args(["-x264-params", "repeat-headers=1", "-c:a", "aac"])
            .args(["-movflags", "+frag_keyframe+empty_moov+default_base_moof+skip_trailer"])
            .arg(&out)
            .status()
            .ok()?;
        status.success().then_some(out)
    }

    /// Empty the avcC the way the Media Foundation encoder left it,
    /// returning the payload that was there.
    fn empty_the_avcc(path: &Path) -> Vec<u8> {
        let mut bytes = std::fs::read(path).unwrap();
        let moov_at = bytes.windows(4).position(|w| w == b"moov").unwrap() - 4;
        let moov_size = be32(&bytes, moov_at).unwrap() as usize;
        let moov = bytes[moov_at..moov_at + moov_size].to_vec();
        let avcc_at = moov.windows(4).position(|w| w == b"avcC").unwrap() - 4;
        let avcc_size = be32(&moov, avcc_at).unwrap() as usize;
        let payload = moov[avcc_at + 8..avcc_at + avcc_size].to_vec();
        let shrink = (avcc_size - 8) as u32;
        let mut new_moov = moov.clone();
        // Every box from moov down to avc1 encloses the avcC.
        let mut at = 8;
        let mut ancestors = vec![0];
        for kind in [b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"avc1"] {
            let start = if kind == b"avc1" { at + 8 } else { at };
            let found = new_moov[start..avcc_at].windows(4).position(|w| w == kind).unwrap();
            at = start + found - 4;
            ancestors.push(at);
            at += 8;
        }
        for a in ancestors {
            let size = be32(&new_moov, a).unwrap();
            new_moov[a..a + 4].copy_from_slice(&(size - shrink).to_be_bytes());
        }
        new_moov.drain(avcc_at + 8..avcc_at + avcc_size);
        new_moov[avcc_at..avcc_at + 4].copy_from_slice(&8u32.to_be_bytes());
        bytes.splice(moov_at..moov_at + moov_size, new_moov);
        std::fs::write(path, bytes).unwrap();
        payload
    }

    fn ffmpeg_decodes(path: &Path) -> bool {
        std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(path)
            .args(["-f", "null", "-"])
            .status()
            .is_ok_and(|s| s.success())
    }

    fn avcc_of(path: &Path) -> Vec<u8> {
        let bytes = std::fs::read(path).unwrap();
        let at = bytes.windows(4).position(|w| w == b"avcC").unwrap() - 4;
        let size = be32(&bytes, at).unwrap() as usize;
        bytes[at + 8..at + size].to_vec()
    }

    #[test]
    fn rebuilds_an_empty_avcc_from_the_first_keyframe() {
        let dir = tempfile::tempdir().unwrap();
        for profile in ["baseline", "high"] {
            let Some(take) = fragmented_take(dir.path(), profile) else {
                eprintln!("no ffmpeg with libx264; skipping");
                return;
            };
            assert!(ffmpeg_decodes(&take), "{profile}: original decodes");
            let original = empty_the_avcc(&take);
            assert!(!ffmpeg_decodes(&take), "{profile}: empty avcC must not decode");
            assert_eq!(repair_file(&take).unwrap(), Repair::Repaired, "{profile}");
            assert_eq!(avcc_of(&take), original, "{profile}: rebuilt avcC");
            assert!(ffmpeg_decodes(&take), "{profile}: repaired take decodes");
            assert_eq!(repair_file(&take).unwrap(), Repair::NotNeeded, "{profile}");
        }
    }

    #[test]
    fn a_sound_file_and_a_non_mp4_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        if let Some(take) = fragmented_take(dir.path(), "baseline") {
            let before = std::fs::read(&take).unwrap();
            assert_eq!(repair_file(&take).unwrap(), Repair::NotNeeded);
            assert_eq!(std::fs::read(&take).unwrap(), before);
        }
        let junk = dir.path().join("junk.mp4");
        std::fs::write(&junk, b"not an mp4 at all").unwrap();
        assert_eq!(repair_file(&junk).unwrap(), Repair::NotNeeded);
    }
}
