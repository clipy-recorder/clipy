//! A Show take records the display the user is showing, not just the one
//! under the pointer when the take started (2026-12-07: a take recorded the
//! display above the laptop because the pointer was there when Option went
//! down, then the user pointed at a browser on the laptop for 84 seconds).
//!
//! The capture keeps one output size for the whole take and switches its
//! ScreenCaptureKit filter to another display once the pointer has rested
//! there for `DWELL_MS`; a display of another shape is fitted into the frame
//! with bars. Each switch lands in the cursor sidecar's `capture_timeline`,
//! so key moments, local moments and auto-zoom map the pointer onto the
//! display the frame shows. The rules here are pure; the macOS stream side
//! is in `capture/macos.rs` (`spawn_display_follower`).

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use parking_lot::Mutex;
use std::sync::Arc;

use crate::cursor_track::{window_capture_viewport, CaptureViewport, ContentPlacement};
use crate::types::SourceHighlightRectDto;

/// How long the pointer stays on another display before the recording
/// moves there. Long enough that crossing a display on the way to another
/// one, or a flick to a menu, does not switch; short enough that the first
/// thing shown there is in the video.
pub const DWELL_MS: u64 = 600;

/// How often the follower looks at the pointer.
pub const POLL_MS: u64 = 100;

/// After a switch the stream refused, how long before trying again.
pub const RETRY_MS: u64 = 2_000;

/// Decides when the recording moves to the display under the pointer.
#[derive(Debug)]
pub struct FollowDecider {
    current: u32,
    candidate: Option<(u32, u64)>,
    retry_after: Option<u64>,
}

impl FollowDecider {
    pub fn new(current: u32) -> Self {
        Self {
            current,
            candidate: None,
            retry_after: None,
        }
    }

    pub fn current(&self) -> u32 {
        self.current
    }

    /// Feed the display under the pointer (`None` between displays or when
    /// it cannot be read). Returns the display to switch to once the
    /// pointer has rested on it for `DWELL_MS`.
    pub fn observe(&mut self, now_ms: u64, under: Option<u32>) -> Option<u32> {
        let Some(under) = under.filter(|id| *id != self.current) else {
            self.candidate = None;
            return None;
        };
        if self.retry_after.is_some_and(|at| now_ms < at) {
            return None;
        }
        match self.candidate {
            Some((id, since)) if id == under => {
                (now_ms.saturating_sub(since) >= DWELL_MS).then_some(under)
            }
            _ => {
                self.candidate = Some((under, now_ms));
                None
            }
        }
    }

    /// The stream now shows `id`.
    pub fn switched(&mut self, id: u32) {
        self.current = id;
        self.candidate = None;
        self.retry_after = None;
    }

    /// The stream refused the switch; wait before asking again.
    pub fn failed(&mut self, now_ms: u64) {
        self.candidate = None;
        self.retry_after = Some(now_ms + RETRY_MS);
    }
}

/// A display's frame in global logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl DisplayBounds {
    pub fn rect(self) -> SourceHighlightRectDto {
        SourceHighlightRectDto {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// The display a following take records now. Written by the follower,
/// read by the cursor sampler.
pub type SharedFollowedDisplay = Arc<Mutex<DisplayBounds>>;

/// Where ScreenCaptureKit draws a display of `bounds` in an output of
/// `output` pixels: scaled to fit, keeping its shape, centred.
pub fn fitted_placement(bounds: DisplayBounds, output: (u32, u32)) -> ContentPlacement {
    let (out_w, out_h) = (f64::from(output.0.max(2)), f64::from(output.1.max(2)));
    let (w, h) = (bounds.width.max(2.0), bounds.height.max(2.0));
    let scale = (out_w / w).min(out_h / h);
    let (fit_w, fit_h) = (w * scale, h * scale);
    ContentPlacement {
        x: (out_w - fit_w) / 2.0,
        y: (out_h - fit_h) / 2.0,
        width: fit_w,
        height: fit_h,
    }
}

/// True when a placement read from a frame has the shape of `bounds`: a
/// frame from before a switch still carries the previous display's.
pub fn placement_fits(placement: ContentPlacement, bounds: DisplayBounds) -> bool {
    if placement.width < 2.0 || placement.height < 2.0 || bounds.height < 2.0 {
        return false;
    }
    let measured = placement.width / placement.height;
    let expected = bounds.width / bounds.height;
    (measured / expected - 1.0).abs() <= 0.02
}

/// The viewport that maps a pointer on the followed display to its pixel in
/// the frame. `measured` is the placement the latest frame reported, used
/// when it belongs to this display; otherwise the centred fit.
pub fn followed_viewport(
    bounds: DisplayBounds,
    measured: Option<ContentPlacement>,
    baseline: CaptureViewport,
) -> CaptureViewport {
    let placement = measured
        .filter(|placement| placement_fits(*placement, bounds))
        .unwrap_or_else(|| {
            fitted_placement(bounds, (baseline.output_width, baseline.output_height))
        });
    CaptureViewport {
        screen_x: Some(bounds.x),
        screen_y: Some(bounds.y),
        screen_width: Some(bounds.width),
        screen_height: Some(bounds.height),
        ..window_capture_viewport(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            Some(placement),
            baseline,
        )
    }
}

/// The display the live Show take records now, for overlays that need to
/// know whether the pointer is over what is recorded. `None` when no take
/// follows the pointer.
static RECORDED: Mutex<Option<DisplayBounds>> = Mutex::new(None);

pub fn recorded_rect() -> Option<SourceHighlightRectDto> {
    RECORDED.lock().map(DisplayBounds::rect)
}

pub(crate) fn set_recorded(bounds: Option<DisplayBounds>) {
    *RECORDED.lock() = bounds;
}

/// Runs `f` with the recorded display locked, so a follower's stop and its
/// last switch cannot interleave and leave a finished take's display behind.
pub(crate) fn with_recorded<T>(f: impl FnOnce(&mut Option<DisplayBounds>) -> T) -> T {
    f(&mut RECORDED.lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: DisplayBounds = DisplayBounds {
        x: 0.0,
        y: 0.0,
        width: 1512.0,
        height: 982.0,
    };
    const ABOVE: DisplayBounds = DisplayBounds {
        x: 732.0,
        y: -1440.0,
        width: 3440.0,
        height: 1440.0,
    };

    fn baseline() -> CaptureViewport {
        CaptureViewport {
            x: ABOVE.x,
            y: ABOVE.y,
            width: ABOVE.width,
            height: ABOVE.height,
            output_width: 3440,
            output_height: 1440,
            screen_x: Some(ABOVE.x),
            screen_y: Some(ABOVE.y),
            screen_width: Some(ABOVE.width),
            screen_height: Some(ABOVE.height),
        }
    }

    fn to_output(viewport: CaptureViewport, x: f64, y: f64) -> (f64, f64) {
        (
            (x - viewport.x) / viewport.width * f64::from(viewport.output_width),
            (y - viewport.y) / viewport.height * f64::from(viewport.output_height),
        )
    }

    #[test]
    fn switches_after_the_pointer_rests_on_another_display() {
        let mut decider = FollowDecider::new(3);
        assert_eq!(decider.observe(0, Some(1)), None);
        assert_eq!(decider.observe(DWELL_MS - 100, Some(1)), None);
        assert_eq!(decider.observe(DWELL_MS, Some(1)), Some(1));
        decider.switched(1);
        assert_eq!(decider.current(), 1);
        assert_eq!(decider.observe(DWELL_MS + 100, Some(1)), None);
    }

    #[test]
    fn passing_through_a_display_does_not_switch() {
        let mut decider = FollowDecider::new(1);
        assert_eq!(decider.observe(0, Some(2)), None);
        assert_eq!(decider.observe(300, Some(3)), None);
        assert_eq!(decider.observe(500, Some(1)), None);
        assert_eq!(decider.observe(800, Some(3)), None);
        assert_eq!(decider.observe(800 + DWELL_MS - 1, Some(3)), None);
        assert_eq!(decider.observe(800 + DWELL_MS, Some(3)), Some(3));
    }

    #[test]
    fn a_gap_between_displays_restarts_the_dwell() {
        let mut decider = FollowDecider::new(1);
        decider.observe(0, Some(2));
        decider.observe(400, None);
        assert_eq!(decider.observe(700, Some(2)), None);
        assert_eq!(decider.observe(700 + DWELL_MS, Some(2)), Some(2));
    }

    #[test]
    fn a_refused_switch_waits_before_asking_again() {
        let mut decider = FollowDecider::new(1);
        decider.observe(0, Some(2));
        assert_eq!(decider.observe(DWELL_MS, Some(2)), Some(2));
        decider.failed(DWELL_MS);
        assert_eq!(decider.observe(DWELL_MS + RETRY_MS - 1, Some(2)), None);
        assert_eq!(decider.observe(DWELL_MS + RETRY_MS, Some(2)), None);
        assert_eq!(
            decider.observe(DWELL_MS + RETRY_MS + DWELL_MS, Some(2)),
            Some(2)
        );
        assert_eq!(decider.current(), 1);
    }

    #[test]
    fn a_narrower_display_is_centred_with_bars() {
        let placement = fitted_placement(LAPTOP, (3440, 1440));
        assert!((placement.height - 1440.0).abs() < 1e-9);
        assert!((placement.width - 1512.0 * 1440.0 / 982.0).abs() < 1e-9);
        assert!((placement.x * 2.0 + placement.width - 3440.0).abs() < 1e-9);
        assert_eq!(placement.y, 0.0);
    }

    #[test]
    fn a_followed_display_maps_its_corners_to_the_picture() {
        let viewport = followed_viewport(LAPTOP, None, baseline());
        let placement = fitted_placement(LAPTOP, (3440, 1440));
        let (left, top) = to_output(viewport, 0.0, 0.0);
        let (right, bottom) = to_output(viewport, 1512.0, 982.0);
        assert!((left - placement.x).abs() < 1e-6);
        assert!(top.abs() < 1e-6);
        assert!((right - (placement.x + placement.width)).abs() < 1e-6);
        assert!((bottom - 1440.0).abs() < 1e-6);
        assert_eq!(viewport.screen_x, Some(0.0));
        assert_eq!(viewport.screen_width, Some(1512.0));
        assert_eq!(viewport.output_width, 3440);
    }

    #[test]
    fn the_starting_display_maps_as_before() {
        let viewport = followed_viewport(ABOVE, None, baseline());
        assert!((viewport.x - ABOVE.x).abs() < 1e-6);
        assert!((viewport.y - ABOVE.y).abs() < 1e-6);
        assert!((viewport.width - ABOVE.width).abs() < 1e-6);
        assert!((viewport.height - ABOVE.height).abs() < 1e-6);
    }

    #[test]
    fn a_frame_from_the_previous_display_is_not_trusted() {
        let previous = ContentPlacement {
            x: 0.0,
            y: 0.0,
            width: 3440.0,
            height: 1440.0,
        };
        assert!(!placement_fits(previous, LAPTOP));
        let measured = ContentPlacement {
            x: 618.0,
            y: 0.0,
            width: 2204.0,
            height: 1440.0,
        };
        assert!(placement_fits(measured, LAPTOP));
        let viewport = followed_viewport(LAPTOP, Some(measured), baseline());
        let (left, _) = to_output(viewport, 0.0, 0.0);
        assert!((left - 618.0).abs() < 1e-6);
    }
}
