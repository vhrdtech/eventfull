//! The frame-time readout: the last, median and worst of the last frames, as text that keeps its width.

use std::collections::VecDeque;

use egui::{RichText, Ui};
use eventfull_time::FloatSecs;
use exact_units::units::Second;
use exact_units::{Fixed, MaybeNan, prefix::One};

/// Seconds in an `f32` that keeps NaN as `f32` does: a frame's times as egui and eframe give them.
pub type FrameSecs = Fixed<Second, One, f32, MaybeNan>;

/// How many frames the readout covers.
const FRAMES_MAX: usize = 240;

/// How often the readout's numbers change, per second: fast enough to follow, slow enough to read.
const READOUT_HZ: f64 = 10.0;

/// Time between two refreshes of the readout.
const READOUT_PERIOD: FloatSecs = FloatSecs::of(1.0 / READOUT_HZ);

/// Width of one number in the readout, in characters: up to `9999.9`.
const FIELD_CHARS: usize = 6;

/// The largest time a field shows as a number, in milliseconds; longer ones show as `>9999`.
// spirit-level: allow(C0033) the readout's field width in milliseconds: a value that only formats output
const FIELD_MS_MAX: f32 = 9999.9;

/// The last [FRAMES_MAX] values of one time, in seconds.
#[derive(Debug, Default)]
pub(crate) struct Ring {
    values: VecDeque<f32>,
}

/// Last, median and worst of a [Ring], in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stats {
    pub(crate) last: f32,
    pub(crate) median: f32,
    pub(crate) worst: f32,
}

impl Ring {
    pub(crate) fn push(&mut self, v: f32) {
        if self.values.len() == FRAMES_MAX {
            self.values.pop_front();
        }
        self.values.push_back(v);
    }

    pub(crate) fn len(&self) -> usize {
        self.values.len()
    }

    /// None until the first value.
    pub(crate) fn stats(&self) -> Option<Stats> {
        let last = *self.values.back()?;
        let mut sorted: Vec<f32> = self.values.iter().copied().collect();
        sorted.sort_by(f32::total_cmp);
        let median = *sorted.get(sorted.len() / 2)?;
        let worst = *sorted.last()?;
        Some(Stats { last, median, worst })
    }
}

/// The frame interval and the CPU time per frame, and the readout of both, refreshed every [READOUT_PERIOD].
#[derive(Debug, Default)]
pub(crate) struct FrameTimes {
    /// Time from one frame to the next.
    interval_s: Ring,
    /// The host's time spent on a frame, when it tells.
    cpu_s: Ring,
    /// The readout as last refreshed.
    text: String,
    /// When `text` is next refreshed, in egui's input time; none before the first frame.
    next_text_at: Option<FloatSecs>,
}

impl FrameTimes {
    /// Records one frame at `now` (egui's input time) and refreshes the readout once [READOUT_PERIOD] passed.
    pub(crate) fn push(&mut self, now: FloatSecs, interval: FrameSecs, cpu: Option<FrameSecs>) {
        self.interval_s.push(interval.get());
        if let Some(c) = cpu {
            self.cpu_s.push(c.get());
        }
        if self.next_text_at.is_none_or(|at| now.get() >= at.get()) {
            self.text = format!("interval ms {}   CPU ms {}", fields(self.interval_s.stats()), fields(self.cpu_s.stats()));
            self.next_text_at = Some(now + READOUT_PERIOD);
        }
    }

    /// The readout: the same width whatever the numbers.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// How many frames the numbers cover, up to [FRAMES_MAX].
    pub(crate) fn frames(&self) -> usize {
        self.interval_s.len()
    }
}

/// The readout of `t` as one fixed-width label, its meaning on hover.
pub(crate) fn readout(ui: &mut Ui, t: &FrameTimes) {
    ui.label(RichText::new(t.text()).monospace()).on_hover_text(format!(
        "Of the last {} frames (up to {FRAMES_MAX}): last is the most recent frame, median the middle one (half were \
         faster), worst the slowest. Interval: time from one frame to the next; waiting for input counts unless \
         repainting continuously. CPU: time the gallery and egui spent on a frame, as eframe measures it. The numbers \
         refresh {READOUT_HZ} times a second.",
        t.frames()
    ));
}

/// `last  16.7 median  16.7 worst  33.4`, each number [FIELD_CHARS] wide.
fn fields(s: Option<Stats>) -> String {
    let (last, median, worst) = match s {
        Some(s) => (Some(s.last), Some(s.median), Some(s.worst)),
        None => (None, None, None),
    };
    format!("last {} median {} worst {}", field(last), field(median), field(worst))
}

/// One time in seconds as milliseconds, [FIELD_CHARS] wide with one decimal; `-` when there is none.
fn field(s: Option<f32>) -> String {
    match s.map(|s| s * 1e3) {
        Some(ms) if ms <= FIELD_MS_MAX => format!("{ms:>FIELD_CHARS$.1}"),
        Some(_) => format!("{:>FIELD_CHARS$}", ">9999"),
        None => format!("{:>FIELD_CHARS$}", "-"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_frames_only() {
        let mut r = Ring::default();
        assert_eq!(r.stats(), None);
        for i in 0..(FRAMES_MAX + 10) {
            r.push(i as f32);
        }
        assert_eq!(r.len(), FRAMES_MAX);
        let s = r.stats().expect("filled");
        assert_eq!(s.last, (FRAMES_MAX + 9) as f32);
        assert_eq!(s.worst, s.last);
        assert_eq!(s.median, (10 + FRAMES_MAX / 2) as f32);
    }

    #[test]
    fn the_readout_keeps_its_width() {
        let mut widths = Vec::new();
        let mut t = FrameTimes::default();
        t.push(FloatSecs::of(0.0), FrameSecs::of(0.0), None);
        widths.push(t.text().chars().count());
        for (i, v) in [0.0004, 0.0167, 0.0707, 0.1522, 1.5, 9.9999, 12.0, 3600.0].into_iter().enumerate() {
            t.push(FloatSecs::of(i as f64 + 1.0), FrameSecs::of(v), Some(FrameSecs::of(v / 3.0)));
            widths.push(t.text().chars().count());
        }
        assert!(widths.windows(2).all(|w| w.first() == w.last()), "{widths:?}: {}", t.text());
    }

    #[test]
    fn the_readout_changes_once_per_period() {
        let mut t = FrameTimes::default();
        t.push(FloatSecs::of(10.0), FrameSecs::of(0.010), None);
        let first = t.text().to_owned();
        t.push(FloatSecs::of(10.0 + READOUT_PERIOD.get() / 2.0), FrameSecs::of(0.050), None);
        assert_eq!(t.text(), first, "held within the period");
        t.push(FloatSecs::of(10.0 + READOUT_PERIOD.get()), FrameSecs::of(0.020), None);
        assert_ne!(t.text(), first, "refreshed after it");
        assert!(t.text().contains("last   20.0"), "{}", t.text());
        assert_eq!(t.frames(), 3);
    }
}
