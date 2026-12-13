//! A sweep (TL-197, [crate::FollowStyle::Sweep]): the data stands still and the write point runs along the window,
//! wrapping to its start edge over the page before, behind a gap.
//!
//! The view lays the window out as a plain one ending at the followed time. A sweep draws that picture cut at the
//! write point, its two parts swapped: the newest data before the write point, the page before after the gap. A time
//! keeps its place on screen until the write point overwrites it.

use eventfull_time::FloatSecs;

/// The gap after the write point, a part of the window's length: the oldest data there is not drawn.
pub const SWEEP_GAP: f64 = 0.03;

/// A sweep over a window `len_px` points long, its write point `write_px` points from the start edge.
///
/// Along means points from the start edge of the plain window the view laid out; screen means points from the start
/// edge as the sweep draws them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sweep {
    /// The window's length in points.
    pub len_px: f64,
    /// Where the followed time is drawn, in screen points: 0 when a page starts, up to the length.
    pub write_px: f64,
    /// The gap after the write point, in points.
    pub gap_px: f64,
}

/// One part of a sweep: a stretch of the screen and what to add to along to draw there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SweepPart {
    /// Where it starts on screen, in points.
    pub from_px: f64,
    /// Where it ends on screen, in points; no more than [Self::from_px] for an empty part.
    pub to_px: f64,
    /// Added to along to give its screen place.
    pub shift_px: f64,
}

impl SweepPart {
    /// Whether the part shows nothing.
    pub fn is_empty(&self) -> bool {
        self.to_px <= self.from_px
    }
}

impl Sweep {
    /// The sweep of a window `len_px` long whose page started `into` before the followed time, of a window `span`
    /// long. A page longer than the span wraps.
    pub fn new(len_px: f64, into: FloatSecs, span: FloatSecs) -> Self {
        let (into, span) = (into.get(), span.get());
        let into = if span > 0.0 && into.is_finite() {
            into.rem_euclid(span) / span
        } else {
            0.0
        };
        Self {
            len_px,
            write_px: into * len_px,
            gap_px: (SWEEP_GAP * len_px).min(len_px),
        }
    }

    /// The two parts: the newest data, from the start edge to the write point; then the page before, from after the
    /// gap to the end edge.
    pub fn parts(&self) -> [SweepPart; 2] {
        let newest = SweepPart {
            from_px: 0.0,
            to_px: self.write_px,
            shift_px: self.write_px - self.len_px,
        };
        let before = SweepPart {
            from_px: self.write_px + self.gap_px,
            to_px: self.len_px,
            shift_px: self.write_px,
        };
        [newest, before]
    }

    /// The screen place of `along`; none in the gap or past the window's edges.
    pub fn screen_of(&self, along: f64) -> Option<f64> {
        self.parts()
            .into_iter()
            .map(|p| along + p.shift_px)
            .find(|x| (0.0..=self.len_px).contains(x) && !self.in_gap(*x))
    }

    /// The along of `screen`: in the gap, the nearer edge of the data either side of it.
    pub fn along_of(&self, screen: f64) -> f64 {
        let [newest, before] = self.parts();
        if screen <= newest.to_px {
            screen - newest.shift_px
        } else if screen >= before.from_px {
            screen - before.shift_px
        } else if screen - newest.to_px <= before.from_px - screen {
            self.len_px
        } else {
            self.gap_px
        }
    }

    /// Whether `screen` lies in the gap.
    pub fn in_gap(&self, screen: f64) -> bool {
        screen > self.write_px && screen < self.write_px + self.gap_px
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::FloatSecs;

    use super::{SWEEP_GAP, Sweep};

    /// A third into a page: the newest third before the write point, the page before after the gap.
    #[test]
    fn a_sweep_swaps_the_window_s_two_parts_about_the_write_point() {
        let s = Sweep::new(300.0, FloatSecs::of(1.0), FloatSecs::of(3.0));
        assert!((s.write_px - 100.0).abs() < 1e-9);
        let gap = SWEEP_GAP * 300.0;
        let [newest, before] = s.parts();
        assert_eq!((newest.from_px, newest.to_px), (0.0, s.write_px));
        assert!((before.from_px - (100.0 + gap)).abs() < 1e-9);
        assert_eq!(s.screen_of(300.0), Some(s.write_px), "the followed time at the write point");
        assert_eq!(s.screen_of(200.0), Some(0.0), "a page's start at the start edge");
        assert_eq!(s.screen_of(150.0), Some(250.0), "the page before after the gap");
        assert_eq!(s.screen_of(1.0), None, "the oldest data lies in the gap");
        for screen in [0.0, 50.0, 100.0, 120.0, 299.0] {
            assert!((s.screen_of(s.along_of(screen)).expect("drawn") - screen).abs() < 1e-9, "{screen}");
        }
        assert_eq!(s.along_of(101.0), 300.0, "in the gap, the nearer edge: the newest");
        assert_eq!(s.along_of(108.0), gap, "or the oldest drawn");
    }

    /// A page as long as the span wraps: the write point starts over at the start edge.
    #[test]
    fn a_full_page_wraps_to_the_start_edge() {
        assert_eq!(Sweep::new(300.0, FloatSecs::of(3.0), FloatSecs::of(3.0)).write_px, 0.0);
        assert!((Sweep::new(300.0, FloatSecs::of(4.5), FloatSecs::of(3.0)).write_px - 150.0).abs() < 1e-9);
        let s = Sweep::new(300.0, FloatSecs::of(0.0), FloatSecs::of(3.0));
        assert!(s.parts()[0].is_empty(), "a new page has no newest part yet");
        assert_eq!(s.screen_of(300.0), Some(0.0));
    }
}
