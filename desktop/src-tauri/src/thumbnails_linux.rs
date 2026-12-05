//! Linux source thumbnails for the recording picker (#727).
//!
//! Mirrors the contract of the macOS `thumbnails` and Windows
//! `thumbnails_win` modules: every entry point returns
//! `Some("data:image/png;base64,…")` capped at `THUMB_MAX_PIXEL_SIZE` on its
//! longest edge, or `None` when the source cannot be captured (window closed
//! or minimised, display unplugged, no X server). The picker renders a
//! placeholder for `None`, so failure here is cosmetic and never an error.
//!
//! Pixels come from `screenshot_linux`, which reads windows from their own
//! drawable (see there for what that shows under a compositor and without).

use base64::{engine::general_purpose::STANDARD, Engine};

/// Longest edge of a generated thumbnail, matching macOS and Windows.
const THUMB_MAX_PIXEL_SIZE: u32 = 256;

/// Thumbnail of one display, by `linux_x11` display id.
pub fn capture_display_thumbnail(display_id: u32) -> Option<String> {
    match super::linux::capture_display(display_id) {
        Ok(image) => encode(&image),
        Err(error) => {
            tracing::debug!("display {display_id} thumbnail failed: {error}");
            None
        }
    }
}

/// Thumbnail of one window, by XID.
pub fn capture_window_thumbnail(window_id: u32) -> Option<String> {
    match super::linux::capture_window(window_id) {
        Ok(image) => encode(&image),
        Err(error) => {
            tracing::debug!("window {window_id} thumbnail failed: {error}");
            None
        }
    }
}

/// Output size for a thumbnail: long edge capped, aspect kept, never
/// upscaled.
pub(crate) fn thumbnail_dimensions(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0);
    }
    let longest = width.max(height);
    if longest <= THUMB_MAX_PIXEL_SIZE {
        return (width, height);
    }
    let scale = THUMB_MAX_PIXEL_SIZE as f64 / longest as f64;
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

/// Downscale to the thumbnail cap and encode as a PNG data URL.
pub(crate) fn encode(source: &image::RgbaImage) -> Option<String> {
    let (width, height) = thumbnail_dimensions(source.width(), source.height());
    if width == 0 {
        return None;
    }
    let scaled;
    let image = if (width, height) == source.dimensions() {
        source
    } else {
        scaled =
            image::imageops::resize(source, width, height, image::imageops::FilterType::Triangle);
        &scaled
    };
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .ok()
        .map(|_| {
            format!(
                "data:image/png;base64,{}",
                STANDARD.encode(png.into_inner())
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_the_long_edge_and_keeps_aspect() {
        assert_eq!(thumbnail_dimensions(2560, 1440), (256, 144));
        assert_eq!(thumbnail_dimensions(1080, 1920), (144, 256));
        assert_eq!(thumbnail_dimensions(3840, 1080), (256, 72));
        assert_eq!(thumbnail_dimensions(120, 80), (120, 80));
        assert_eq!(thumbnail_dimensions(0, 900), (0, 0));
    }

    #[test]
    fn encodes_a_png_data_url_at_thumbnail_size() {
        let source = image::RgbaImage::from_pixel(1000, 500, image::Rgba([0, 255, 0, 255]));
        let url = encode(&source).unwrap();
        let png = STANDARD
            .decode(url.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (256, 128));
        assert_eq!(decoded.get_pixel(10, 10).0, [0, 255, 0, 255]);
    }

    /// Live: a thumbnail for every display and window `list_sources` shows.
    #[test]
    fn thumbnails_every_source_on_a_live_server() {
        let Ok(display) = std::env::var("CLIPY_X11_TEST_DISPLAY") else {
            return;
        };
        std::env::set_var("DISPLAY", display);
        let _x11 = crate::cursor_track::linux_input::live_x11_test_lock();
        let sources = crate::linux_x11::list_sources().expect("sources");
        for d in &sources.displays {
            let url = capture_display_thumbnail(d.id).expect("display thumbnail");
            assert!(url.starts_with("data:image/png;base64,"));
        }
        for w in &sources.windows {
            let url = capture_window_thumbnail(w.id)
                .unwrap_or_else(|| panic!("thumbnail for {} ({})", w.title, w.id));
            let png = STANDARD
                .decode(url.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap();
            let (tw, th) = image::load_from_memory(&png)
                .unwrap()
                .to_rgba8()
                .dimensions();
            assert_eq!(
                (tw, th),
                thumbnail_dimensions(w.width, w.height),
                "{}",
                w.title
            );
        }
        eprintln!(
            "thumbnails: {} displays, {} windows",
            sources.displays.len(),
            sources.windows.len()
        );
    }
}
