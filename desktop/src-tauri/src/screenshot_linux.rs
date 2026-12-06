//! X11 screen pixels and the image clipboard for `screenshot.rs` and the
//! picker thumbnails on Linux (#727).
//!
//! Pixels come from core `GetImage` on the root window (displays, areas) or
//! on the window itself (window shots and thumbnails), read in strips so a
//! large display never needs one huge reply. A screenshot is a single frame,
//! so the shared-memory path the recorder uses for 60 fps capture buys
//! nothing here and would need a segment per call.
//!
//! Coordinates are root-window pixels, the space `linux_x11` reports
//! displays and windows in. Pixel layout (depth, bits per pixel, channel
//! masks, byte order) is read from the server's setup rather than assumed,
//! so 16-bit and 30-bit-deep visuals decode too.
//!
//! A window is read from its own drawable: under a compositing window
//! manager that is the window's full contents even where other windows
//! cover it; without one, covered parts show whatever covers them, as any
//! X11 screenshot tool does.

use std::path::Path;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ConnectionExt as _, Drawable, ImageFormat, ImageOrder, MapState, Visualid,
};
use x11rb::rust_connection::RustConnection;

/// Biggest single `GetImage` reply, in bytes. Strips keep each reply (and
/// the X server's temporary buffer) to this, whatever the display size.
const STRIP_BYTES: usize = 8 << 20;

/// How a `ZPixmap` image lays out its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelFormat {
    pub bits_per_pixel: u8,
    pub scanline_pad: u8,
    pub lsb_first: bool,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
}

fn pixel_format(conn: &RustConnection, depth: u8, visual: Visualid) -> Option<PixelFormat> {
    let setup = conn.setup();
    let format = setup.pixmap_formats.iter().find(|f| f.depth == depth)?;
    let visual = setup
        .roots
        .iter()
        .flat_map(|screen| screen.allowed_depths.iter())
        .flat_map(|d| d.visuals.iter())
        .find(|v| v.visual_id == visual)?;
    Some(PixelFormat {
        bits_per_pixel: format.bits_per_pixel,
        scanline_pad: format.scanline_pad,
        lsb_first: setup.image_byte_order == ImageOrder::LSB_FIRST,
        red_mask: visual.red_mask,
        green_mask: visual.green_mask,
        blue_mask: visual.blue_mask,
    })
}

/// Bytes per row of a `ZPixmap` image `width` pixels wide.
pub(crate) fn row_stride(width: usize, format: &PixelFormat) -> usize {
    let pad = (format.scanline_pad.max(8)) as usize;
    let bits = width * format.bits_per_pixel as usize;
    bits.div_ceil(pad) * pad / 8
}

/// One channel's value scaled to 8 bits.
fn channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let value = (pixel & mask) >> shift;
    if bits >= 8 {
        (value >> (bits - 8)) as u8
    } else {
        (value * 255 / ((1 << bits) - 1)) as u8
    }
}

/// Decodes `height` rows of TrueColor `ZPixmap` data into opaque RGBA.
/// `None` for layouts X11 screens do not use (palettes, 1/4/8 bpp).
pub(crate) fn zpixmap_to_rgba(
    data: &[u8],
    width: usize,
    height: usize,
    format: &PixelFormat,
) -> Option<Vec<u8>> {
    let bytes = match format.bits_per_pixel {
        16 => 2,
        24 => 3,
        32 => 4,
        _ => return None,
    };
    let stride = row_stride(width, format);
    if data.len() < stride * height {
        return None;
    }
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in data.chunks_exact(stride).take(height) {
        for px in row[..width * bytes].chunks_exact(bytes) {
            let pixel = px.iter().enumerate().fold(0u32, |acc, (i, &b)| {
                let shift = if format.lsb_first {
                    i * 8
                } else {
                    (bytes - 1 - i) * 8
                };
                acc | (u32::from(b) << shift)
            });
            rgba.extend_from_slice(&[
                channel(pixel, format.red_mask),
                channel(pixel, format.green_mask),
                channel(pixel, format.blue_mask),
                0xFF,
            ]);
        }
    }
    Some(rgba)
}

/// Reads `width` x `height` pixels at (`x`, `y`) of `drawable` (relative to
/// it), in strips.
fn get_image(
    conn: &RustConnection,
    drawable: Drawable,
    x: i16,
    y: i16,
    width: u16,
    height: u16,
) -> Result<image::RgbaImage, String> {
    if width == 0 || height == 0 {
        return Err("nothing to capture: the area is empty".into());
    }
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    let mut row = 0u16;
    let mut format: Option<PixelFormat> = None;
    while row < height {
        // Rows per strip from a 32 bpp worst case until the format is known.
        let stride = format.map_or(width as usize * 4, |f| row_stride(width as usize, &f));
        let rows = (STRIP_BYTES / stride.max(1)).clamp(1, (height - row) as usize) as u16;
        let reply = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                drawable,
                x,
                y + row as i16,
                width,
                rows,
                !0,
            )
            .map_err(|e| format!("read the screen: {e}"))?
            .reply()
            .map_err(|e| format!("read the screen: {e}"))?;
        let strip_format = match format {
            Some(f) => f,
            None => {
                let f = pixel_format(conn, reply.depth, reply.visual)
                    .ok_or_else(|| format!("unsupported screen format (depth {})", reply.depth))?;
                format = Some(f);
                f
            }
        };
        let pixels = zpixmap_to_rgba(&reply.data, width as usize, rows as usize, &strip_format)
            .ok_or_else(|| {
                format!(
                    "unsupported screen format ({} bits per pixel)",
                    strip_format.bits_per_pixel
                )
            })?;
        rgba.extend_from_slice(&pixels);
        row += rows;
    }
    image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .ok_or_else(|| "screen read came back short".to_string())
}

/// `(x, y, width, height)` clipped to the root window, or `None` when
/// nothing of it is on screen.
pub(crate) fn clip_to_root(
    rect: (i32, i32, u32, u32),
    root: (u32, u32),
) -> Option<(i32, i32, u32, u32)> {
    let (x, y, w, h) = rect;
    let left = x.max(0);
    let top = y.max(0);
    let right = (x.saturating_add(w as i32)).min(root.0 as i32);
    let bottom = (y.saturating_add(h as i32)).min(root.1 as i32);
    (right > left && bottom > top)
        .then(|| (left, top, (right - left) as u32, (bottom - top) as u32))
}

fn connect() -> Result<(RustConnection, usize), String> {
    crate::linux_x11::connect().map_err(|e| format!("{e:#}"))
}

fn root_size(conn: &RustConnection, screen_num: usize) -> (u32, u32) {
    let screen = &conn.setup().roots[screen_num];
    (
        screen.width_in_pixels as u32,
        screen.height_in_pixels as u32,
    )
}

fn to_request(rect: (i32, i32, u32, u32)) -> Result<(i16, i16, u16, u16), String> {
    let (x, y, w, h) = rect;
    Ok((
        i16::try_from(x).map_err(|_| "area is off the screen")?,
        i16::try_from(y).map_err(|_| "area is off the screen")?,
        u16::try_from(w).map_err(|_| "area is too large")?,
        u16::try_from(h).map_err(|_| "area is too large")?,
    ))
}

/// The pixels of a root-window area (part of a display, a display, or
/// several). The part off screen is cut away.
pub(crate) fn capture_region(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
) -> Result<image::RgbaImage, String> {
    let (conn, screen_num) = connect()?;
    let root = conn.setup().roots[screen_num].root;
    let clipped = clip_to_root((x, y, width, height), root_size(&conn, screen_num))
        .ok_or("the area is not on any display")?;
    let (x, y, w, h) = to_request(clipped)?;
    get_image(&conn, root, x, y, w, h)
}

/// One display, by `linux_x11` display id.
pub(crate) fn capture_display(display_id: u32) -> Result<image::RgbaImage, String> {
    let (x, y, w, h) =
        crate::linux_x11::display_bounds(display_id).ok_or("that display is not connected")?;
    capture_region(x, y, w, h)
}

/// One window's client area, by XID. A window partly off screen comes back
/// as its on-screen part; a minimised or unmapped one is an error.
pub(crate) fn capture_window(window_id: u32) -> Result<image::RgbaImage, String> {
    let (conn, screen_num) = connect()?;
    let root = conn.setup().roots[screen_num].root;
    let attributes = conn
        .get_window_attributes(window_id)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|_| "that window is gone")?;
    if attributes.map_state != MapState::VIEWABLE {
        return Err("that window is not on screen".into());
    }
    let rect = crate::linux_x11::window_geometry_on(&conn, root, window_id)
        .ok_or("that window is gone")?;
    let visible = clip_to_root(rect, root_size(&conn, screen_num))
        .ok_or("that window is not on any display")?;
    let (vx, vy, vw, vh) = to_request(visible)?;
    // Relative to the window. GetImage on a window must stay inside the
    // screen, which `visible` does.
    let rel_x = (visible.0 - rect.0) as i16;
    let rel_y = (visible.1 - rect.1) as i16;
    get_image(&conn, window_id, rel_x, rel_y, vw, vh)
        // A window the server will not read directly (an odd visual) is
        // still on the screen: read that part of the root instead.
        .or_else(|_| get_image(&conn, root, vx, vy, vw, vh))
}

/// Writes an image as PNG, or JPEG for a `.jpg`/`.jpeg` path (JPEG has no
/// alpha, so it is dropped).
pub(crate) fn save_image(image: &image::RgbaImage, path: &Path) -> Result<(), String> {
    let jpeg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
    let result = if jpeg {
        image::DynamicImage::ImageRgba8(image.clone())
            .to_rgb8()
            .save_with_format(path, image::ImageFormat::Jpeg)
    } else {
        image.save_with_format(path, image::ImageFormat::Png)
    };
    result.map_err(|e| format!("write screenshot: {e}"))
}

/// Capture a root-window area and write it to `path` (PNG, or JPEG by
/// extension). The Linux counterpart of `screenshot_win::capture_region_to_png`.
pub(crate) fn capture_region_to_file(
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    path: &Path,
) -> Result<(), String> {
    save_image(&capture_region(x, y, width, height)?, path)
}

/// Puts a PNG file on the clipboard as an image, through the Tauri
/// clipboard plugin (which serves it to other apps as `image/png`).
pub(crate) fn copy_image_file_to_clipboard(
    app: &tauri::AppHandle,
    path: &Path,
) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let image = image::open(path)
        .map_err(|e| format!("clipboard: {e}"))?
        .to_rgba8();
    let (width, height) = image.dimensions();
    app.clipboard()
        .write_image(&tauri::image::Image::new_owned(
            image.into_raw(),
            width,
            height,
        ))
        .map_err(|e| format!("Could not copy the screenshot to the clipboard: {e}"))
}

/// Shows a file in the file manager: the freedesktop `ShowItems` call where
/// a file manager offers it (it selects the file), else the folder opened
/// with `xdg-open`.
pub(crate) fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    let shown = std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--print-reply",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
        ])
        .arg(format!("array:string:{}", file_uri(path)))
        .arg("string:")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if shown {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(path);
    std::process::Command::new("xdg-open")
        .arg(folder)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("open the screenshots folder: {e}"))
}

/// The screenshot the webview asks to reveal, canonicalized: an absolute
/// path to an existing regular file inside the screenshots folder `dir`.
pub(crate) fn screenshot_to_reveal(dir: &Path, path: &str) -> Result<std::path::PathBuf, String> {
    let refuse = || "Only screenshots in the Clipy Screenshots folder can be shown.".to_string();
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(refuse());
    }
    let dir = std::fs::canonicalize(dir).map_err(|_| refuse())?;
    let file = std::fs::canonicalize(path).map_err(|_| refuse())?;
    if !file.starts_with(&dir) || !std::fs::metadata(&file).is_ok_and(|m| m.is_file()) {
        return Err(refuse());
    }
    Ok(file)
}

/// A `file://` URI for an absolute path, percent-encoding everything but
/// unreserved characters and `/`.
pub(crate) fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_saved_screenshots_are_revealed() {
        use super::screenshot_to_reveal;
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("Clipy Screenshots");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let shot = dir.join("Shot 1.png");
        std::fs::write(&shot, b"png").unwrap();
        std::fs::write(base.path().join("secret.png"), b"no").unwrap();
        let canonical = std::fs::canonicalize(&shot).unwrap();

        let reveal = |path: &str| screenshot_to_reveal(&dir, path);
        assert_eq!(reveal(shot.to_str().unwrap()), Ok(canonical.clone()));
        // Through a `..` that comes back inside: canonicalized first.
        let roundabout = dir.join("sub/../Shot 1.png");
        assert_eq!(reveal(roundabout.to_str().unwrap()), Ok(canonical));
        // Relative, a URL, a folder, outside, missing, escaping by `..`.
        assert!(reveal("Shot 1.png").is_err());
        assert!(reveal("https://example.com/x.png").is_err());
        assert!(reveal(dir.join("sub").to_str().unwrap()).is_err());
        assert!(reveal(base.path().join("secret.png").to_str().unwrap()).is_err());
        assert!(reveal(dir.join("missing.png").to_str().unwrap()).is_err());
        assert!(reveal(dir.join("../secret.png").to_str().unwrap()).is_err());
        // A symlink in the folder pointing out of it.
        let link = dir.join("link.png");
        std::os::unix::fs::symlink(base.path().join("secret.png"), &link).unwrap();
        assert!(reveal(link.to_str().unwrap()).is_err());
    }

    use super::*;

    const BGRX: PixelFormat = PixelFormat {
        bits_per_pixel: 32,
        scanline_pad: 32,
        lsb_first: true,
        red_mask: 0x00ff_0000,
        green_mask: 0x0000_ff00,
        blue_mask: 0x0000_00ff,
    };

    #[test]
    fn decodes_32_bit_little_endian_pixels() {
        // Two pixels: pure red, then (0x12, 0x34, 0x56); X byte ignored.
        let data = [0x00, 0x00, 0xff, 0x99, 0x56, 0x34, 0x12, 0x00];
        let rgba = zpixmap_to_rgba(&data, 2, 1, &BGRX).unwrap();
        assert_eq!(rgba, vec![0xff, 0, 0, 0xff, 0x12, 0x34, 0x56, 0xff]);
    }

    #[test]
    fn decodes_big_endian_and_16_bit_pixels() {
        let msb = PixelFormat {
            lsb_first: false,
            ..BGRX
        };
        let rgba = zpixmap_to_rgba(&[0x00, 0x12, 0x34, 0x56], 1, 1, &msb).unwrap();
        assert_eq!(rgba, vec![0x12, 0x34, 0x56, 0xff]);

        let rgb565 = PixelFormat {
            bits_per_pixel: 16,
            scanline_pad: 32,
            lsb_first: true,
            red_mask: 0xf800,
            green_mask: 0x07e0,
            blue_mask: 0x001f,
        };
        // White then pure green; one pixel of padding to the 32-bit pad.
        let data = [0xff, 0xff, 0xe0, 0x07];
        let rgba = zpixmap_to_rgba(&data, 2, 1, &rgb565).unwrap();
        assert_eq!(rgba, vec![255, 255, 255, 255, 0, 255, 0, 255]);
        // Rows are padded to 32 bits: 3 pixels of 16 bits take 8 bytes.
        assert_eq!(row_stride(3, &rgb565), 8);
        assert_eq!(row_stride(3, &BGRX), 12);
    }

    #[test]
    fn rejects_short_data_and_palettes() {
        assert!(zpixmap_to_rgba(&[0; 4], 2, 1, &BGRX).is_none());
        let palette = PixelFormat {
            bits_per_pixel: 8,
            ..BGRX
        };
        assert!(zpixmap_to_rgba(&[0; 4], 4, 1, &palette).is_none());
    }

    #[test]
    fn clips_areas_to_the_root_window() {
        assert_eq!(
            clip_to_root((-10, 20, 100, 50), (1920, 1080)),
            Some((0, 20, 90, 50))
        );
        assert_eq!(
            clip_to_root((1900, 1000, 100, 200), (1920, 1080)),
            Some((1900, 1000, 20, 80))
        );
        assert_eq!(clip_to_root((2000, 0, 10, 10), (1920, 1080)), None);
    }

    #[test]
    fn file_uris_escape_spaces_and_unicode() {
        assert_eq!(
            file_uri(Path::new("/home/a/Clipy Screenshots/Shot 1.png")),
            "file:///home/a/Clipy%20Screenshots/Shot%201.png"
        );
        assert_eq!(file_uri(Path::new("/tmp/é")), "file:///tmp/%C3%A9");
    }
}

/// Runs against a real X server only when `CLIPY_X11_TEST_DISPLAY` names one;
/// skipped otherwise. Expects the scene the Linux input brief sets up: a
/// solid green root (`xsetroot -solid '#00ff00'`) and, when
/// `CLIPY_X11_TEST_RED_WINDOW` names an XID, a red window (`xterm -bg red`).
#[cfg(test)]
mod live_tests {
    use super::*;

    fn live() -> bool {
        match std::env::var("CLIPY_X11_TEST_DISPLAY") {
            Ok(display) => {
                std::env::set_var("DISPLAY", display);
                true
            }
            Err(_) => false,
        }
    }

    fn red_window() -> Option<u32> {
        let raw = std::env::var("CLIPY_X11_TEST_RED_WINDOW").ok()?;
        let raw = raw.trim();
        match raw.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => raw.parse().ok(),
        }
    }

    fn green_root() -> bool {
        std::env::var("CLIPY_X11_TEST_GREEN_ROOT").is_ok()
    }

    #[test]
    fn screenshots_displays_windows_and_regions() {
        if !live() {
            return;
        }
        let _x11 = crate::cursor_track::linux_input::live_x11_test_lock();
        let displays = crate::linux_x11::list_displays().expect("displays");
        for display in &displays {
            let shot = capture_display(display.id).expect("display shot");
            assert_eq!(shot.dimensions(), (display.width, display.height));
            eprintln!(
                "display {} ({}x{}+{}+{}) captured",
                display.name, display.width, display.height, display.x, display.y
            );
        }
        let region = capture_region(10, 20, 64, 48).expect("region");
        assert_eq!(region.dimensions(), (64, 48));
        if green_root() {
            // The corner of the desktop is the root's own colour.
            assert_eq!(region.get_pixel(0, 0).0, [0, 255, 0, 255]);
        }
        // Partly off screen: the on-screen part only.
        let edge = capture_region(-5, -5, 20, 20).expect("edge region");
        assert_eq!(edge.dimensions(), (15, 15));

        if let Some(id) = red_window() {
            let (x, y, w, h) = crate::linux_x11::window_geometry(id).expect("red window");
            let shot = capture_window(id).expect("window shot");
            assert_eq!(shot.dimensions(), (w, h));
            // xterm draws text in the top-left; sample its empty lower right.
            assert_eq!(shot.get_pixel(w - 5, h - 5).0, [255, 0, 0, 255]);
            // The same pixel read from the root, through the window's offset.
            let from_root = capture_region(x + w as i32 - 5, y + h as i32 - 5, 1, 1).unwrap();
            assert_eq!(from_root.get_pixel(0, 0).0, [255, 0, 0, 255]);
            if green_root() {
                // Just left of the window frame is desktop again (openbox
                // draws no frame wider than a few pixels on the left).
                let outside = capture_region(x - 20, y + h as i32 - 5, 1, 1).unwrap();
                assert_eq!(outside.get_pixel(0, 0).0, [0, 255, 0, 255]);
            }
            let dir = tempfile::tempdir().unwrap();
            let png = dir.path().join("shot.png");
            let jpg = dir.path().join("shot.jpg");
            capture_region_to_file(x, y, w, h, &png).unwrap();
            capture_region_to_file(x, y, w, h, &jpg).unwrap();
            let decoded = image::open(&png).unwrap().to_rgba8();
            assert_eq!(decoded.dimensions(), (w, h));
            assert_eq!(decoded.get_pixel(w - 5, h - 5).0, [255, 0, 0, 255]);
            let decoded = image::open(&jpg).unwrap().to_rgb8();
            assert_eq!(decoded.dimensions(), (w, h));
            let px = decoded.get_pixel(w - 5, h - 5).0;
            assert!(px[0] > 230 && px[1] < 25 && px[2] < 25, "jpeg red {px:?}");
        }
    }
}
