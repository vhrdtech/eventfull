//! A state track's lane (TL-46): each state a band to the next state's start, equal neighbours merged, states within
//! one point one mixed mark, the last state to the run's end; what a frame reads bounded by its points.

use std::ops::Range;
use std::sync::OnceLock;

use eventfull_samples::{EventsRun, Item, events_run, ns_clock};
use eventfull_time::Tick;
use eventfull_view::events::{EventLane, EventLayers, Glyph, STATE_STEPS_PER_PX_MAX, StateLaneInput, layout_states_into, value_category};
use eventfull_view::{Texts, TimeAxis};

use crate::events::{LINE_PX, axis, width};

const S: i64 = 1_000_000_000;
/// Where the run ends.
const END: i64 = 6 * S;
/// The burst: six changes 10 µs apart from 4 s.
const BURST: i64 = 4 * S;
const BURST_EVERY: i64 = 10_000;

/// The modes: a, b, b again, c, a burst of a and b, d.
fn modes() -> Vec<(i64, &'static str)> {
    let mut v = vec![(0, "a"), (S, "b"), (2 * S, "b"), (3 * S, "c")];
    v.extend((0..6).map(|k| (BURST + k * BURST_EVERY, if k % 2 == 0 { "a" } else { "b" })));
    v.push((4 * S + S / 2, "d"));
    v
}

fn run() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| {
        let items = modes().into_iter().map(|(t, m)| Item {
            start: Tick(t),
            end: Tick(t),
            flags: 0,
            payload: m.as_bytes().to_vec(),
        });
        events_run(ns_clock().expect("a clock"), "mode", items).expect("the modes' run")
    })
}

/// The state lane of `run` over `axis`, its last state to `end`.
fn lane_of(run: &EventsRun, axis: &TimeAxis, end: Option<i64>) -> EventLane {
    let reads = run.reads().expect("reads");
    let look = |o: u64, _: u32, out: &mut Texts| {
        reads.with_payload(o, |p| out.list_str(&String::from_utf8_lossy(p))).expect("a payload");
    };
    let input = StateLaneInput {
        axis,
        clock: run.clock(),
        across_px: 24.0,
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        category: &|_| None,
        end: end.map(Tick),
    };
    let mut lane = EventLane::default();
    layout_states_into(EventLayers::One(&reads), &input, &mut lane).expect("a state lane");
    lane
}

/// Each mark as (start, end, ordinals, mixed).
fn marks(l: &EventLane) -> Vec<(i64, i64, Range<u64>, bool)> {
    l.marks
        .iter()
        .map(|m| match m.glyph {
            Glyph::State { mixed } => (m.start.0, m.end.0, m.ordinals.clone(), mixed),
            ref g => panic!("a state lane draws states only: {g:?}"),
        })
        .collect()
}

/// The whole run: a band per state, the two b merged, the burst one mixed mark and then its last state, the last
/// state to the run's end, each band named and coloured by its value.
#[test]
fn states_draw_as_bands_to_the_next_state() {
    let r = run();
    let l = lane_of(r, &axis(r.clock(), 0.0, 6.5, 650.0), Some(END));
    let last = BURST + 5 * BURST_EVERY;
    assert_eq!(
        marks(&l),
        [
            (0, S, 0..1, false),
            (S, 3 * S, 1..3, false),
            (3 * S, BURST, 3..4, false),
            (BURST, last, 4..9, true),
            (last, 4 * S + S / 2, 9..10, false),
            (4 * S + S / 2, END, 10..11, false),
        ]
    );
    let texts: Vec<&str> = l.labels.iter().map(|x| l.text(x)).collect();
    assert_eq!(texts, ["a", "b", "c", "b", "d"], "a label inside each band, none on the mixed mark");
    let colours: Vec<Option<u8>> = l.marks.iter().map(|m| m.category).collect();
    let b = Some(value_category(b"b"));
    assert_eq!(
        colours,
        [
            Some(value_category(b"a")),
            b,
            Some(value_category(b"c")),
            None,
            b,
            Some(value_category(b"d"))
        ]
    );
}

/// A window inside a band shows the state in force there from the window's start; without the run's end the last
/// state runs to the window's end.
#[test]
fn the_state_in_force_reaches_in_from_before_the_window() {
    let r = run();
    let l = lane_of(r, &axis(r.clock(), 1.5, 1.0, 400.0), None);
    let first = l.marks.first().expect("the state in force");
    assert_eq!((first.start.0, first.ordinals.clone(), first.along0), (S, 1..3, 0.0));
    assert!(first.reach.0 < 0.0, "it starts before the window: {first:?}");
    let l = lane_of(r, &axis(r.clock(), 5.0, 2.0, 400.0), None);
    let last = l.marks.last().expect("the last state");
    assert_eq!((last.ordinals.clone(), last.end.0), (10..11, 7 * S), "to the window's end");
}

/// A pan at one scale changes nothing a mark is: what merges and what is mixed is decided on points from tick 0.
#[test]
fn a_pan_never_changes_a_band() {
    let r = run();
    let shown = |start_s: f64| marks(&lane_of(r, &axis(r.clock(), start_s, 8.0, 800.0), Some(END)));
    let first = shown(-1.0);
    for k in 1..40 {
        assert_eq!(shown(-1.0 + f64::from(k) * 0.000_37), first, "panned {k} steps");
    }
}

/// A track that changes far more often than a point reads a few steps a point, never its length.
#[test]
fn a_dense_track_reads_a_few_steps_a_point() {
    static DENSE: OnceLock<EventsRun> = OnceLock::new();
    let r = DENSE.get_or_init(|| {
        let items = (0..200_000_i64).map(|i| Item {
            start: Tick(i * 1_000),
            end: Tick(i * 1_000),
            flags: 0,
            payload: vec![u8::try_from(i % 3).expect("under 3")],
        });
        events_run(ns_clock().expect("a clock"), "dense", items).expect("the dense run")
    });
    let len = 500.0;
    let l = lane_of(r, &axis(r.clock(), 0.0, 0.2, len), None);
    assert!(l.marks.len() as f64 <= len * STATE_STEPS_PER_PX_MAX, "{} marks", l.marks.len());
    assert!(
        l.marks.iter().any(|m| matches!(m.glyph, Glyph::State { mixed: true })),
        "mixed marks where states crowd"
    );
    assert_eq!(l.truncated_at, None, "within the bound");
}
