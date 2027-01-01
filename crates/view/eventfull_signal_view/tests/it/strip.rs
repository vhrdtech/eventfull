//! Many signals as one strip.

use std::sync::Arc;

use eventfull_signal::{GapCause, MemorySignal, SignalRead};
use eventfull_signal_view::{ScopeStrip, StripRun, StripView};
use eventfull_time::Tick;

use crate::model::{axis, clock, signal, view};

fn of(signals: &[Arc<dyn SignalRead>]) -> impl Fn(usize) -> Option<Arc<dyn SignalRead>> {
    |i| signals.get(i).cloned()
}

fn lay_out(strip: &mut ScopeStrip, signals: &[Arc<dyn SignalRead>], (reads_max, version): (usize, u64), ticks: i64) {
    let (axis, clock) = (axis(0, ticks, 1_000.0), clock());
    let view = StripView { view: view(&axis, &clock), signals: signals.len(), reads_max };
    strip.lay_out(&view, version, of(signals));
}

/// The stretches where `is` holds, in whole points.
fn stretches(strip: &ScopeStrip, is: impl Fn(&StripRun) -> bool) -> Vec<(i64, i64)> {
    strip
        .runs()
        .iter()
        .filter(|r| is(r))
        .map(|r| (r.along0.round() as i64, r.along1.round() as i64))
        .collect()
}

fn quiet_but(changes: &[(i64, &str)]) -> Arc<dyn SignalRead> {
    Arc::new(signal("0", changes, 1_000_000))
}

#[test]
fn a_strip_says_where_any_signal_changes_or_is_unknown() {
    let mut signals = vec![quiet_but(&[]); 100];
    signals[7] = quiet_but(&[(300_100, "1")]);
    signals[93] = quiet_but(&[(600_100, "X"), (700_100, "0")]);
    let mut strip = ScopeStrip::default();
    lay_out(&mut strip, &signals, (1_000, 0), 1_000_000);
    assert!(strip.is_whole(signals.len()), "it read every signal at once");
    let changed = stretches(&strip, |r| r.is_changed);
    assert_eq!(changed.len(), 3, "{changed:?}");
    for ((from, to), at) in changed.iter().zip([300, 600, 700]) {
        assert!((from - at).abs() <= 1, "{from} is at {at}");
        assert!(to - from <= 2, "one column");
    }
    let unknown = stretches(&strip, |r| r.is_unknown);
    let covered: i64 = unknown.iter().map(|(a, b)| b - a).sum();
    assert!((99..=103).contains(&covered), "unknown over 100 points, not {unknown:?}");
}

#[test]
fn it_reads_some_signals_at_a_time_and_goes_on() {
    let signals: Vec<_> = (1..=100).map(|i| quiet_but(&[(i * 9_000, "1")])).collect();
    let mut strip = ScopeStrip::default();
    for read in 1..=10 {
        assert!(!strip.is_whole(signals.len()), "after {} signals", strip.signals_read());
        lay_out(&mut strip, &signals, (10, 0), 1_000_000);
        assert_eq!(strip.signals_read(), read * 10);
        assert_eq!(stretches(&strip, |r| r.is_changed).len(), read * 10);
    }
    assert!(strip.is_whole(signals.len()), "every signal is in");
}

#[test]
fn signals_told_further_are_read_anew_behind_the_picture_shown() {
    let mut signals = vec![quiet_but(&[]); 20];
    let mut strip = ScopeStrip::default();
    lay_out(&mut strip, &signals, (20, 0), 2_000_000);
    signals[19] = Arc::new(signal("0", &[(1_500_000, "1")], 2_000_000));
    for _ in 0..3 {
        lay_out(&mut strip, &signals, (5, 1), 2_000_000);
        assert!(stretches(&strip, |r| r.is_changed).is_empty(), "the picture before stays");
        assert!(!strip.is_whole(signals.len()), "more is to be read");
    }
    lay_out(&mut strip, &signals, (5, 1), 2_000_000);
    assert_eq!(stretches(&strip, |r| r.is_changed).len(), 1);
    assert!(strip.is_whole(signals.len()), "every signal is in");
}

#[test]
fn a_gap_of_one_signal_shows_and_one_not_begun_does_not() {
    let mut lost: MemorySignal = signal("0", &[], 400_000);
    lost.lose(Tick(400_000), GapCause::Lost).expect("a gap");
    lost.hold_to(Tick(1_000_000)).expect("in order");
    let signals: Vec<Arc<dyn SignalRead>> = vec![Arc::new(lost), quiet_but(&[])];
    let mut strip = ScopeStrip::default();
    lay_out(&mut strip, &signals, (10, 0), 1_000_000);
    let gaps: i64 = stretches(&strip, |r| r.has_gap).iter().map(|(a, b)| b - a).sum();
    assert!((598..=602).contains(&gaps), "a gap over 600 points, not {gaps}");
}
