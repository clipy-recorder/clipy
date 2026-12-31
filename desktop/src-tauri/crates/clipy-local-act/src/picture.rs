//! Small picture work: did something change, and where.

/// 8-bit RGB pixels, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pixels {
    pub w: usize,
    pub h: usize,
    rgb: Vec<u8>,
}

/// A channel has to move this far to count.
const STEP: u8 = 24;
/// Fewer changed pixels than this is a blinking caret, not a change, in a
/// picture this wide.
const CARET: (usize, usize) = (6, 200);

/// Sharp enough to read small text.
const QUALITY: u8 = 80;

/// What a model is sent: its type and the bytes. Most of the wait for an
/// answer was the picture going up, and a JPEG is about a third of the PNG.
pub(crate) fn to_send(png: &[u8]) -> (&'static str, Vec<u8>) {
    let jpeg = Pixels::decode(png).and_then(|p| {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, QUALITY)
            .encode(
                &p.rgb,
                p.w as u32,
                p.h as u32,
                image::ExtendedColorType::Rgb8,
            )
            .ok()?;
        Some(out)
    });
    match jpeg {
        Some(jpeg) if jpeg.len() < png.len() => ("jpeg", jpeg),
        _ => ("png", png.to_vec()),
    }
}

impl Pixels {
    pub fn decode(png: &[u8]) -> Option<Pixels> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        let mut buf = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut buf).ok()?;
        let channels = info.color_type.samples();
        let rgb = buf[..info.buffer_size()]
            .chunks_exact(channels)
            .flat_map(|p| {
                if channels < 3 {
                    [p[0]; 3]
                } else {
                    [p[0], p[1], p[2]]
                }
            })
            .collect::<Vec<u8>>();
        let (w, h) = (info.width as usize, info.height as usize);
        (rgb.len() == w * h * 3 && w > 0 && h > 0).then_some(Pixels { w, h, rgb })
    }

    pub fn encode(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.w as u32, self.h as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&self.rgb).ok()?;
        writer.finish().ok()?;
        Some(out)
    }

    fn at(&self, x: usize, y: usize) -> &[u8] {
        let i = (y * self.w + x) * 3;
        &self.rgb[i..i + 3]
    }

    fn differs(&self, other: &Pixels, x: usize, y: usize) -> bool {
        let pairs = self.at(x, y).iter().zip(other.at(x, y));
        pairs.into_iter().any(|(a, b)| a.abs_diff(*b) > STEP)
    }

    /// Did more than a caret change?
    pub fn changed(&self, other: &Pixels) -> bool {
        if (self.w, self.h) != (other.w, other.h) {
            return true;
        }
        let caret = CARET.0 * (self.w * self.w / (CARET.1 * CARET.1)).max(1);
        let all = (0..self.h).flat_map(|y| (0..self.w).map(move |x| (x, y)));
        all.filter(|&(x, y)| self.differs(other, x, y))
            .take(caret)
            .count()
            >= caret
    }

    /// The box around everything that changed: x, y, width, height. None when
    /// nothing did or the pictures have different sizes.
    pub fn changed_box(&self, other: &Pixels) -> Option<(usize, usize, usize, usize)> {
        if (self.w, self.h) != (other.w, other.h) {
            return None;
        }
        let (mut x1, mut y1, mut x2, mut y2) = (self.w, self.h, 0, 0);
        for y in 0..self.h {
            for x in 0..self.w {
                if self.differs(other, x, y) {
                    (x1, y1) = (x1.min(x), y1.min(y));
                    (x2, y2) = (x2.max(x), y2.max(y));
                }
            }
        }
        (x1 <= x2).then(|| (x1, y1, x2 - x1 + 1, y2 - y1 + 1))
    }

    /// Is the picture around a point still the one that was looked at?
    pub fn same_around(&self, other: &Pixels, x: usize, y: usize) -> bool {
        const R: usize = 24;
        if (self.w, self.h) != (other.w, other.h) || x >= self.w || y >= self.h {
            return false;
        }
        let (xs, ys) = (
            x.saturating_sub(R)..(x + R).min(self.w),
            y.saturating_sub(R)..(y + R).min(self.h),
        );
        let area = xs.len() * ys.len();
        let changed = ys
            .flat_map(|y| xs.clone().map(move |x| (x, y)))
            .filter(|&(x, y)| self.differs(other, x, y))
            .count();
        // Room for a caret or an anti-aliased edge.
        changed * 20 <= area
    }

    pub fn crop(&self, x: usize, y: usize, w: usize, h: usize) -> Pixels {
        let (x, y) = (x.min(self.w - 1), y.min(self.h - 1));
        let (w, h) = (w.clamp(1, self.w - x), h.clamp(1, self.h - y));
        let mut rgb = Vec::with_capacity(w * h * 3);
        for row in y..y + h {
            let i = (row * self.w + x) * 3;
            rgb.extend_from_slice(&self.rgb[i..i + w * 3]);
        }
        Pixels { w, h, rgb }
    }

    #[cfg(test)]
    pub fn blank(w: usize, h: usize) -> Pixels {
        Pixels {
            w,
            h,
            rgb: vec![255; w * h * 3],
        }
    }

    #[cfg(test)]
    pub fn fill(&mut self, x: usize, y: usize, w: usize, h: usize) {
        for row in y..y + h {
            let i = (row * self.w + x) * 3;
            self.rgb[i..i + w * 3].fill(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_changed_and_ignores_a_caret() {
        let a = Pixels::blank(200, 100);
        let mut caret = a.clone();
        caret.fill(50, 50, 1, 5);
        assert!(!a.changed(&caret) && a.changed(&Pixels::blank(200, 99)));
        let mut b = a.clone();
        b.fill(120, 40, 30, 10);
        assert!(a.changed(&b));
        assert_eq!(a.changed_box(&b), Some((120, 40, 30, 10)));
        assert!(a.same_around(&b, 40, 40) && !a.same_around(&b, 130, 45));
        assert!(!a.same_around(&b, 500, 45));
        assert_eq!(b.crop(190, 95, 30, 10).w, 10);
    }

    #[test]
    fn a_picture_goes_out_as_whichever_is_smaller() {
        let mut busy = Pixels::blank(200, 200);
        for (i, v) in busy.rgb.iter_mut().enumerate() {
            *v = ((i * i) / 97 % 60) as u8 + 100;
        }
        let png = busy.encode().unwrap();
        let (kind, sent) = to_send(&png);
        assert_eq!((kind, &sent[..2]), ("jpeg", &[0xff, 0xd8][..]));
        assert!(sent.len() < png.len());

        let plain = Pixels::blank(200, 200).encode().unwrap();
        assert_eq!(to_send(&plain), ("png", plain.clone()));
        assert_eq!(to_send(b"png"), ("png", b"png".to_vec()));
    }

    #[test]
    fn png_there_and_back() {
        let mut a = Pixels::blank(33, 7);
        a.fill(3, 3, 4, 2);
        assert_eq!(Pixels::decode(&a.encode().unwrap()), Some(a));
        assert_eq!(Pixels::decode(b"nope"), None);
    }
}
