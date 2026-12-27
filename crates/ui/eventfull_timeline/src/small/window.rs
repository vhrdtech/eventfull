//! The stretch of time a small lane shows, moved on in whole pixels of the screen.

use core::time::Duration;

use eventfull_time::{AxisAnchor, Clock, FloatSecs, Tick};
use eventfull_view::{Viewport, Window, WindowError};

use super::Span;

/// The spans a window may lie from its anchor: the anchor moves on this seldom, and offsets from it stay exact.
const ANCHOR_SPANS: i128 = 1 << 20;

/// Why a span has no window.
#[derive(Debug)]
pub(super) enum SpanError {
    /// The clock counts places, so a length of time has no meaning on it.
    CountsPlaces,
    /// The stretch ends where it starts or before.
    Empty,
    /// The lane is not as wide as a pixel.
    NoRoom,
    /// The window passes what a view can show.
    Window(WindowError),
}

impl core::fmt::Display for SpanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::CountsPlaces => f.write_str("Its clock counts places, not time."),
            Self::Empty => f.write_str("The stretch to show ends before it starts."),
            Self::NoRoom => f.write_str("The lane is too narrow."),
            Self::Window(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for SpanError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Window(e) => Some(e),
            Self::CountsPlaces | Self::Empty | Self::NoRoom => None,
        }
    }
}

impl From<WindowError> for SpanError {
    fn from(e: WindowError) -> Self {
        Self::Window(e)
    }
}

/// A window of time and what follows from it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shown {
    pub window: Window,
    pub viewport: Viewport,
    /// The newest tick asked about: now, or the end of a fixed stretch.
    pub at: Tick,
    /// The ticks it spans.
    pub ticks: i64,
    /// When it has moved by a pixel; none for a fixed stretch.
    pub next: Option<Duration>,
}

/// The window of `span` at `now` on `clock`, over a lane `pixels` pixels and `len_px` points long.
///
/// The last stretch ends on a multiple of a pixel's time at or after `now`, so two frames within one pixel show the same
/// window, and the newest value always lies in it.
pub(super) fn shown(clock: &Clock, (span, now): (Span, Tick), (pixels, len_px): (u32, f64)) -> Result<Shown, SpanError> {
    let viewport = Viewport::new(len_px).filter(|_| pixels > 0).ok_or(SpanError::NoRoom)?;
    let (num, den) = clock.ticks_per_second().ok_or(SpanError::CountsPlaces)?.parts();
    let tick_s = den as f64 / num as f64;
    let pixels = i128::from(pixels);
    // a window's end as `end / pixels` ticks
    let (end, ticks, at) = match span {
        Span::Last(length) => {
            let ticks = (i128::from(length.get()) * i128::from(num) / (1_000 * i128::from(den))).max(1);
            let steps = -(-i128::from(now.0) * pixels).div_euclid(ticks);
            (steps * ticks, ticks, now)
        }
        Span::Between(from, to) => {
            let ticks = i128::from(to.0) - i128::from(from.0);
            if ticks <= 0 {
                return Err(SpanError::Empty);
            }
            (i128::from(to.0) * pixels, ticks, now.min(to))
        }
    };
    let every = ticks.saturating_mul(ANCHOR_SPANS);
    let anchor = i64::try_from(end.div_euclid(pixels).div_euclid(every) * every).unwrap_or(0);
    let from_anchor = end - i128::from(anchor) * pixels;
    let span_s = ticks as f64 * tick_s;
    let end_s = from_anchor as f64 / pixels as f64 * tick_s;
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(anchor)), FloatSecs::of(end_s - span_s), FloatSecs::of(span_s))?;
    let next = matches!(span, Span::Last(_)).then(|| {
        let left = (end - i128::from(now.0) * pixels) as f64 / pixels as f64 * tick_s;
        Duration::try_from_secs_f64(left).unwrap_or_default().max(NEXT_MIN)
    });
    Ok(Shown {
        window,
        viewport,
        at,
        ticks: i64::try_from(ticks).unwrap_or(i64::MAX),
        next,
    })
}

/// How far the end of a track still written may lie behind now while its newest value counts as the value now: its writer
/// says in steps how far it is, up to 500 ms apart.
const BEHIND_MAX: Duration = Duration::from_secs(1);
/// The same in pixels, for a window whose pixel is longer than [BEHIND_MAX].
const BEHIND_PX_MAX: f64 = 2.0;

/// The tick to read the newest value at: `at`, or `written_to` where the track is written up to there and that lies no
/// further behind than a writer's steps, a pixel being `s_per_px` seconds.
pub(super) fn newest_at(clock: &Clock, (at, written_to): (Tick, Option<Tick>), s_per_px: f64) -> Tick {
    let Some((end, (num, den))) = written_to.zip(clock.ticks_per_second().map(|r| r.parts())) else {
        return at;
    };
    let behind_s = (i128::from(at.0) - i128::from(end.0)) as f64 * den as f64 / num as f64;
    if behind_s <= BEHIND_MAX.as_secs_f64().max(BEHIND_PX_MAX * s_per_px) {
        at.min(end)
    } else {
        at
    }
}

/// The shortest wait for the next pixel: a lane whose newest pixel ends now asks for no second frame at once.
const NEXT_MIN: Duration = Duration::from_millis(1);

#[cfg(test)]
mod tests {
    use eventfull_time::{Clock, Tick};
    use exact_units::Millis;

    use super::*;

    fn clock() -> Clock {
        eventfull_samples::ns_clock().expect("the samples' clock")
    }

    fn at(now: i64) -> Shown {
        shown(&clock(), (Span::Last(Millis::new(1_000)), Tick(now)), (100, 100.0)).expect("a window")
    }

    #[test]
    fn the_right_edge_moves_in_whole_pixels() {
        let pixel = 10_000_000;
        assert_eq!(at(1).window, at(pixel).window, "within one pixel nothing moves");
        let (before, after) = (at(pixel).window, at(pixel + 1).window);
        assert!((after.end().get() - before.end().get() - 0.01).abs() < 1e-12, "one pixel on");
        assert!((at(-1).window.end().get()).abs() < 1e-12, "before tick 0 too");
    }

    #[test]
    fn the_next_frame_is_due_when_the_window_has_moved_by_a_pixel() {
        assert_eq!(at(4_000_000).next, Some(Duration::from_millis(6)));
        let fixed = shown(&clock(), (Span::Between(Tick(0), Tick(10)), Tick(99)), (10, 10.0)).expect("a window");
        assert_eq!((fixed.next, fixed.at), (None, Tick(10)));
    }

    #[test]
    fn the_newest_value_is_read_where_the_track_is_written_to_unless_that_is_long_ago() {
        let read = |written_to_ms: i64, s_per_px| {
            let ms = |t: i64| Tick(t * 1_000_000);
            newest_at(&clock(), (ms(60_000), Some(ms(written_to_ms))), s_per_px).0 / 1_000_000
        };
        assert_eq!([read(59_500, 0.01), read(59_000, 0.01)], [59_500, 59_000], "between two steps");
        assert_eq!(read(58_999, 0.01), 60_000, "too long ago");
        assert_eq!(read(61_000, 0.01), 60_000, "written past now");
        assert_eq!([read(40_000, 10.0), read(39_999, 10.0)], [40_000, 60_000], "two pixels of 10 s");
    }

    #[test]
    fn a_stretch_that_ends_before_it_starts_has_no_window() {
        let empty = shown(&clock(), (Span::Between(Tick(5), Tick(5)), Tick(0)), (10, 10.0));
        assert!(matches!(empty, Err(SpanError::Empty)));
    }

    #[test]
    fn offsets_stay_small_on_a_clock_of_wall_time() {
        let window = at(1_800_000_000_123_456_789).window;
        assert!(window.end().get() < 2_f64.powi(21), "{window:?}");
    }
}
