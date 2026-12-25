//! The counter's windows against a naive count over every window, edges and empty windows included, on one channel
//! and on several.

use std::num::NonZeroU32;

use eventfull_rate::{CountError, CountSink, Counter, Counts};
use eventfull_time::{Tick, TickSpan};

use crate::{expand, naive, windows};

/// The counter's first window's start and counts over `starts`, every item counted.
fn counted(window: u64, step: u64, starts: &[i64], span: Option<(i64, i64)>) -> (Option<i64>, Vec<Counts>) {
    let span = span.map(|(a, b)| TickSpan::new(Tick(a), Tick(b)).expect("a span"));
    let mut c = Counter::new(windows(window, step), span);
    let mut out = Vec::new();
    for &t in starts {
        c.push(t, Some(0), &mut out).expect("in order");
    }
    c.finish(&mut out).expect("finished");
    (c.first_start(), out)
}

/// Increasing starts from a seed: runs of close items, repeats, long gaps, some below tick 0.
fn starts(seed: u64, n: usize) -> Vec<i64> {
    let mut x = seed | 1;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut t = -100;
    (0..n)
        .map(|_| {
            let r = next();
            t += match r % 8 {
                0 => 0,
                1 => 200 + (r >> 8).cast_signed() % 400,
                _ => (r >> 8).cast_signed() % 13,
            };
            t
        })
        .collect()
}

#[test]
fn items_on_window_edges_count_in_the_window_they_start() {
    let (first, out) = counted(10, 10, &[0, 9, 10, 20, 50], None);
    assert_eq!(first, Some(0));
    assert_eq!(
        out,
        [
            Counts { count: 2, windows: 1 },
            Counts { count: 1, windows: 2 },
            Counts { count: 0, windows: 2 },
            Counts { count: 1, windows: 1 },
        ],
        "a window's start counts, its end does not; empty windows come as one run"
    );
}

#[test]
fn ticks_below_0_have_windows_on_the_same_grid() {
    let (first, out) = counted(10, 10, &[-5, -1, 3], None);
    assert_eq!(first, Some(-10), "the window of -5 starts at -10");
    assert_eq!(expand(&out), [2, 1]);
}

#[test]
fn every_shape_of_windows_matches_the_naive_count() {
    for (window, step) in [(10, 10), (30, 10), (25, 10), (10, 30), (7, 3), (3, 7), (1, 1), (600, 50)] {
        for seed in 1..6 {
            let s = starts(seed, 300);
            let (first, out) = counted(window, step, &s, None);
            let (want_first, want) = naive(window.cast_signed(), step.cast_signed(), &s, None);
            assert_eq!(first, Some(want_first), "first window, {window}/{step} seed {seed}");
            assert_eq!(expand(&out), want, "counts, {window}/{step} seed {seed}");
            assert!(out.windows(2).all(|p| p[0].count != p[1].count), "runs of one count are joined");
        }
    }
}

#[test]
fn a_span_takes_the_windows_over_it_and_the_items_in_it() {
    let (first, out) = counted(10, 10, &[5, 12, 16, 44, 45, 60], Some((15, 45)));
    assert_eq!(first, Some(10), "the window holding the span's start");
    assert_eq!(expand(&out), [1, 0, 0, 1], "12 is in the first window but not in the span; 45 is past it");
    for (window, step) in [(30, 10), (10, 30), (7, 3)] {
        let s = starts(7, 200);
        let span = (s[20] + 1, s[150]);
        let (first, out) = counted(window, step, &s, Some(span));
        let (want_first, want) = naive(window.cast_signed(), step.cast_signed(), &s, Some(span));
        assert_eq!((first, expand(&out)), (Some(want_first), want), "{window}/{step}");
    }
}

#[test]
fn a_span_without_items_gives_empty_windows() {
    let (first, out) = counted(10, 5, &[], Some((0, 100)));
    assert_eq!(first, Some(-5), "the window from -5 overlaps the span's start");
    assert_eq!(out, [Counts { count: 0, windows: 21 }]);
}

#[test]
fn a_window_is_given_once_an_item_starts_at_its_end() {
    let mut c = Counter::new(windows(10, 10), None);
    let mut out = Vec::new();
    for t in [1, 12, 25] {
        c.push(t, Some(0), &mut out).expect("in order");
    }
    assert_eq!(expand(&out), [1, 1], "the window of 25 is still open");
    c.push(30, None, &mut out).expect("in order");
    assert_eq!(expand(&out), [1, 1, 1], "an item not counted still closes windows");
    c.finish(&mut out).expect("finished");
    assert_eq!(expand(&out), [1, 1, 1, 0], "the last item's window, the item not counted");
}

#[test]
fn an_item_before_the_last_is_refused() {
    let mut c = Counter::new(windows(10, 10), None);
    let mut out = Vec::new();
    c.push(10, Some(0), &mut out).expect("first");
    c.push(10, Some(0), &mut out).expect("a repeat is in order");
    assert_eq!(c.push(9, Some(0), &mut out), Err(CountError::Late));
}

/// Each window's start and counts per channel, from runs of windows.
#[derive(Default)]
struct Rows {
    channels: usize,
    step: i64,
    starts: Vec<i64>,
    rows: Vec<Vec<u32>>,
}

impl CountSink for Rows {
    type Error = CountError;

    fn put(&mut self, start: i64, counts: &[u32], windows: u64) -> Result<(), CountError> {
        assert_eq!(counts.len(), self.channels, "a count a channel");
        if let Some(last) = self.starts.last() {
            assert_eq!(start, last + self.step, "a run starts at the window after the last");
        }
        assert!(windows == 1 || counts.iter().all(|c| *c == 0), "only empty windows come in runs");
        for k in 0..windows {
            self.starts.push(start + i64::try_from(k).expect("few windows") * self.step);
            self.rows.push(counts.to_vec());
        }
        Ok(())
    }
}

#[test]
fn each_channel_counts_as_a_counter_of_its_items_alone() {
    const CHANNELS: u32 = 5;
    for (seed, (window, step), span) in [(3, (40, 10), None), (8, (10, 25), Some((0, 900))), (21, (35, 35), None)] {
        let all = starts(seed, 600);
        // every seventh item on no channel, the rest spread over the channels by their index
        let channel = |i: usize| (i % 7 != 6).then_some(u32::try_from(i).expect("few items") % CHANNELS);
        let tick_span = span.map(|(a, b)| TickSpan::new(Tick(a), Tick(b)).expect("a span"));
        let mut c = Counter::of_channels(windows(window, step), tick_span, NonZeroU32::new(CHANNELS).expect("channels"));
        let mut rows = Rows {
            channels: CHANNELS as usize,
            step: step.cast_signed(),
            ..Rows::default()
        };
        for (i, &t) in all.iter().enumerate() {
            c.push(t, channel(i), &mut rows).expect("in order");
        }
        c.finish(&mut rows).expect("finished");
        let (first, total) = naive(window.cast_signed(), step.cast_signed(), &all, span);
        assert_eq!(c.first_start(), Some(first), "seed {seed}");
        assert_eq!(rows.starts.first(), Some(&first), "the first window given starts the counter's first, seed {seed}");
        assert_eq!(rows.rows.len(), total.len(), "the windows of a counter of one channel, seed {seed}");
        for ch in 0..CHANNELS {
            let mine: Vec<i64> = all.iter().enumerate().filter(|(i, _)| channel(*i) == Some(ch)).map(|(_, t)| *t).collect();
            let want: Vec<u32> = (0..total.len())
                .map(|k| {
                    let at = first + i64::try_from(k).expect("few windows") * step.cast_signed();
                    let inside = |t: i64| span.is_none_or(|(a, b)| a <= t && t < b);
                    mine.iter().filter(|&&t| at <= t && t < at + window.cast_signed() && inside(t)).count() as u32
                })
                .collect();
            let got: Vec<u32> = rows.rows.iter().map(|r| r[ch as usize]).collect();
            assert_eq!(got, want, "channel {ch}, seed {seed}");
        }
    }
}
