//! Signals in memory and axes over them: what the tests lay out.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eventfull_signal::{
    Alphabet, ColumnsBuf, Level, Levels, MemorySignal, ReadError, Repeats, SignalCursor, SignalInfo, SignalRead, Strength,
};
use eventfull_signal_view::{LogicLane, LogicRow, LogicScratch, LogicView, ValueStyle};
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick, TickSpan, Ticks};
use eventfull_view::{IdleMode, Spans, TimeAxis, Viewport, Window};
use exact_units::{Count, Index, Magnitude};

pub const CLOCK: ClockKey = ClockKey(1);

/// A clock of 1 ns ticks.
pub fn clock() -> Clock {
    Clock::with_tick_resolution(CLOCK, ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "logic".into()).expect("a clock")
}

/// An axis of `len_px` points from tick `from` over `ticks` ticks.
pub fn axis(from: i64, ticks: i64, len_px: f64) -> TimeAxis {
    let window = Window::new(AxisAnchor::new(CLOCK, Tick(from)), FloatSecs::of(0.0), FloatSecs::of(ticks as f64 * 1e-9));
    let view = Viewport::new(len_px).expect("positive");
    TimeAxis::new(&clock(), window.expect("a window"), view, &Spans::default(), IdleMode::TrueTime).expect("an axis")
}

pub fn info(width: u32) -> SignalInfo {
    SignalInfo {
        width: Count::new(width),
        alphabet: Alphabet::Nine,
        clock: CLOCK,
        early: Ticks(0),
    }
}

/// Runs `with` on the levels of `letters`, the highest wire first.
pub fn levels<R>(letters: &str, with: impl FnOnce(Levels<'_>) -> R) -> R {
    let (mut value, mut other, mut weak, mut special) = (0_u64, 0_u64, 0_u64, 0_u64);
    for (i, letter) in letters.chars().rev().enumerate() {
        let level = Level::ALL.into_iter().find(|l| l.letter() == letter).expect("a level");
        for (k, plane) in [&mut value, &mut other, &mut weak, &mut special].into_iter().enumerate() {
            *plane |= u64::from(level.code() >> k & 1) << i;
        }
    }
    with(Levels {
        value: &[value],
        other: Some(&[other]),
        strength: Some(Strength { weak: &[weak], special: &[special] }),
    })
}

/// A signal at `first` from tick 0 on, with `changes`, told up to `known_to`.
pub fn signal(first: &str, changes: &[(i64, &str)], known_to: i64) -> MemorySignal {
    let mut signal = MemorySignal::new(info(u32::try_from(first.len()).expect("few wires"))).expect("a signal");
    levels(first, |l| signal.start(Tick(0), l)).expect("a start");
    for (tick, to) in changes {
        levels(to, |l| signal.change(Tick(*tick), l)).expect("a change");
    }
    signal.hold_to(Tick(known_to)).expect("in order");
    signal
}

pub fn row(signal: impl SignalRead + 'static) -> LogicRow {
    LogicRow::new(Arc::new(signal), "signal", ValueStyle::default())
}

/// Lays `rows` out over `axis`.
pub fn lay_out(rows: &mut [LogicRow], axis: &TimeAxis) -> LogicLane {
    let mut lane = LogicLane::default();
    lane.lay_out(&view(axis, &clock()), rows, &mut LogicScratch::default());
    lane
}

pub fn view<'a>(axis: &'a TimeAxis, clock: &'a Clock) -> LogicView<'a> {
    LogicView { axis, clock, across_px: 20.0, char_px: 7.0 }
}

/// A signal that counts the columns read of it.
#[derive(Debug)]
pub struct Counted<S> {
    pub signal: S,
    pub columns: Arc<AtomicUsize>,
}

impl<S: SignalRead> SignalRead for Counted<S> {
    fn info(&self) -> &SignalInfo {
        self.signal.info()
    }

    fn known_to(&self) -> Tick {
        self.signal.known_to()
    }

    fn is_ended(&self) -> bool {
        self.signal.is_ended()
    }

    fn changes(&self, range: TickSpan, repeats: Repeats) -> Result<Box<dyn SignalCursor + '_>, ReadError> {
        self.signal.changes(range, repeats)
    }

    fn columns(&self, bounds: &[Tick], out: &mut ColumnsBuf) -> Result<(), ReadError> {
        self.columns.fetch_add(bounds.len() - 1, Ordering::Relaxed);
        self.signal.columns(bounds, out)
    }

    fn picked(&self, wires: &[Index<eventfull_signal::Wire, u32>]) -> Option<Arc<dyn SignalRead>> {
        self.signal.picked(wires)
    }
}
