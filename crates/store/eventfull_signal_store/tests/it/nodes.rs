//! Columns and changes by bit summaries (CORE-276) against those by every sample, on series long enough for nodes.

use eventfull_signal::{
    ColumnsBuf, Edge, Level, LevelSet, Repeats, SignalCursor, SignalRead, Step, column_bounds, columns_by_changes, next_change_by_changes,
    prev_change_by_changes,
};
use eventfull_signal_testkit::Random;
use eventfull_store::{MemoryBound, RunOptions};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::{Index, Ratio64};
use ww_tape::Element;

use crate::written::{IN_SAMPLES, Place, Written, summaries};

/// A series of `channels` that keeps summaries, its first sample at tick 0.
fn summed(place: Place, channels: u32, (num, den): (u64, u64), chunk_bytes: usize) -> Written {
    let options = RunOptions { chunk_bytes, ..RunOptions::deterministic() };
    let period = Ratio64::new(num, den).expect("a period");
    Written::begin_with(place, (ClockKey(7), Element::Bool), (channels, period), (0, Some(summaries())), options)
}

fn memory() -> Place {
    Place::Memory(MemoryBound::dropping(1 << 30))
}

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("in order")
}

/// Whether two changes lie at one tick.
fn is_repeated(steps: &mut dyn SignalCursor) -> bool {
    loop {
        match steps.next().expect("it reads") {
            Step::Changes(changes) if changes.ticks.windows(2).any(|pair| pair[0] == pair[1]) => return true,
            Step::End(_) | Step::Held(_) => return false,
            _ => {}
        }
    }
}

/// The columns by nodes tell what those by samples do, and a change taken back within a tick; where a column changed its ends may be left out.
fn check(signal: &dyn SignalRead, of: TickSpan, count: u32) {
    let bounds = column_bounds(of, count);
    let (mut told, mut whole) = (ColumnsBuf::default(), ColumnsBuf::default());
    signal.columns(&bounds, &mut told).expect("it reads");
    columns_by_changes(signal, &bounds, &mut whole).expect("it reads");
    assert_eq!(told.columns().len(), whole.columns().len(), "{count} columns over {of:?}");
    for (i, (column, by_samples)) in told.columns().iter().zip(whole.columns()).enumerate() {
        if column != by_samples {
            let both = LevelSet::EMPTY.with(Level::Zero).with(Level::One);
            assert!(
                column.changed && column.seen == both,
                "column {i} of {count} over {of:?}: {column:?}, {by_samples:?}"
            );
            assert_eq!(column.gap, by_samples.gap, "column {i} of {count} over {of:?}");
            let ticks = TickSpan::new(bounds[i], bounds[i + 1]).expect("in order");
            let mut steps = signal.changes(ticks, Repeats::All).expect("it reads");
            assert!(is_repeated(&mut *steps), "column {i} of {count} over {of:?} changed within one tick");
        }
        for (told, whole) in [(told.first(i), whole.first(i)), (told.last(i), whole.last(i))] {
            assert!(told == whole || told.is_none() && column.changed, "the ends of column {i} of {count} over {of:?}");
        }
    }
}

/// The nearest changes of `tick` by nodes and by samples.
fn check_edges(signal: &dyn SignalRead, tick: i64) {
    let tick = Tick(tick);
    assert_eq!(
        signal.next_change(tick).expect("it reads"),
        next_change_by_changes(signal, tick).expect("it reads"),
        "after {tick:?}"
    );
    assert_eq!(
        signal.prev_change(tick).expect("it reads"),
        prev_change_by_changes(signal, tick).expect("it reads"),
        "before {tick:?}"
    );
}

#[test]
fn nodes_tell_what_every_sample_does() {
    let mut random = Random::new(276);
    for (channels, every, period) in [
        (1, 3, (1, 1)),
        (1, 400, (5, 2)),
        (3, 40, (7, 1)),
        (3, 2_000, (1, 1)),
        (9, 90, (1, 4)),
    ] {
        let mut w = summed(memory(), channels, period, 512);
        let mut sample = vec![false; channels as usize];
        let mut tick = 0;
        for part in 0..3 {
            let mut samples = Vec::new();
            for _ in 0..9_000 + random.below(999) {
                if random.one_in(every) {
                    let lane = random.below(channels as usize);
                    sample[lane] = !sample[lane];
                }
                samples.extend_from_slice(&sample);
            }
            tick += (samples.len() / channels as usize) as i64 * period.0 as i64 / period.1 as i64;
            w.series().push_samples(&samples).expect("samples");
            if part < 2 {
                tick += 1_000 + random.below(700) as i64;
                w.series().gap(Tick(tick)).expect("a gap");
            }
        }
        // the last samples are in no chunk, then in one
        for is_closed in [false, true] {
            if is_closed {
                w.close();
            }
            let signal = w.signal();
            let end = signal.known_to().0;
            for count in [1, 7, 33, 150, 999] {
                check(&signal, span(0, end), count);
                let from = random.below(end as usize / 2) as i64;
                check(&signal, span(from, from + end / 3), count);
                check(&signal, span(-500, end + 700), count);
            }
            for _ in 0..60 {
                check_edges(&signal, random.below(end as usize + 50) as i64 - 20);
            }
            if channels == 3 {
                let picked = signal.picked(&[Index::new(2), Index::new(0)]).expect("its own wires");
                check(&*picked, span(0, end), 120);
                check_edges(&*picked, end / 2);
            }
        }
    }
}

#[test]
fn a_lone_pulse_in_a_long_series_is_seen_and_found() {
    let mut w = summed(memory(), 1, (1, 1), 1 << 16);
    let (count, at) = (4 << 20, 2_345_678);
    let samples: Vec<bool> = (0..count).map(|i| i == at).collect();
    w.series().push_samples(&samples).expect("samples");
    w.close();
    let signal = w.signal();
    let (count, at) = (count as i64, at as i64);
    let bounds = column_bounds(span(0, count), 1_000);
    let mut out = ColumnsBuf::default();
    signal.columns(&bounds, &mut out).expect("it reads");
    let changed: Vec<_> = out.columns().iter().enumerate().filter(|(_, c)| c.changed).collect();
    assert_eq!(changed.len(), 1, "one column changed");
    assert_eq!(changed[0].0 as i64, at * 1_000 / count);
    assert_eq!(changed[0].1.seen, LevelSet::EMPTY.with(Level::Zero).with(Level::One));
    assert_eq!(signal.next_change(Tick(5)).expect("it reads"), Edge::Change(Tick(at)));
    assert_eq!(signal.prev_change(Tick(count)).expect("it reads"), Edge::Change(Tick(at + 1)));
    assert_eq!(signal.next_change(Tick(at + 1)).expect("it reads"), Edge::None { looked_to: Tick(count) });
}

#[test]
fn a_chunk_found_damaged_is_a_gap_in_columns_and_no_level() {
    let mut w = summed(Place::file(), 1, (1, 1), 1 << 20);
    for _ in 0..6 {
        w.series().push_samples(&[false; 4_096]).expect("samples");
        w.series().seal().expect("a chunk ends");
    }
    w.close();
    w.damage(&[2 * 4_096], IN_SAMPLES);
    let signal = w.signal();
    // a read of the samples finds it
    let whole = signal.changes(span(0, 6 * 4_096), Repeats::Last).expect("it reads");
    drop(whole);
    assert_eq!(next_change_by_changes(&signal, Tick(0)).expect("it reads"), Edge::Gap(span(2 * 4_096, 3 * 4_096)));
    check(&signal, span(0, 6 * 4_096), 48);
    check_edges(&signal, 10);
    check_edges(&signal, 5 * 4_096);
}
