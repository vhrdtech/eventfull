//! What a look over a link costs while its bytes come in many small answers: each range is asked for once, and an answer
//! lays out the lanes that lacked it alone.

use logweaver_marks::fakes::{Collect, Owned};
use logweaver_marks::{Drain, Filter, Level, set_filter};

use super::*;

/// Events tracks, each a run of its own in the window [LOOK].
const LANES: u64 = 16;
/// Items of each: a millisecond apart.
const ITEMS: i64 = 100_000;
/// Start and span in seconds: every block of 2048 items is wide enough for its times to be read.
const LOOK: (f64, f64) = (10.0, 40.0);

/// What the marks since the last look say.
#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    /// Calls that asked another PC for bytes, and the ranges and bytes they asked for.
    asks: usize,
    ranges: u64,
    bytes: u64,
    /// Lanes laid out.
    lanes: usize,
    /// Lists laid out.
    lists: usize,
}

fn counts() -> Counts {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    let mut out = Counts::default();
    for m in &sink.marks {
        let Some(site) = logweaver_marks::callsite(m.callsite) else {
            continue;
        };
        match site.name() {
            "store.remote.ask" => {
                out.asks += 1;
                if let [(_, Owned::U64(ranges)), (_, Owned::U64(bytes))] = m.args.as_slice() {
                    out.ranges += ranges;
                    out.bytes += bytes;
                }
            }
            "timeline.lane.layout" => out.lanes += 1,
            "timeline.list.layout" => out.lists += 1,
            _ => {}
        }
    }
    out
}

#[test]
fn each_range_is_asked_for_once_as_small_answers_come() {
    let b = both_of(|near| {
        let write = |n: u64| {
            let at = (0..ITEMS).map(|i| (Tick(i * 1_000_000), 0));
            near.noise_events(&format!("bus.{n}"), at, n).expect("events")
        };
        (0..LANES).fold(None, |_, n| Some(write(n))).expect("a track")
    });
    let mut sample = SampleStore::short(2).expect("a sample store");
    sample.store = b.far_store();
    let mut state = state_of(sample);
    show_in(&mut state, LOOK);
    let options = TimelineOptions { refine_bytes: 0, ..TimelineOptions::default() };
    let mut h = harness_sized(state, options, [1200.0, 1600.0]);
    let store = Arc::clone(&h.state().sample.store);
    until_told(&store, || {
        rest(&mut h);
        (h.state().timeline.as_ref()?.lane_times().len() as u64 >= LANES).then_some(())
    });
    b.complete(&mut h);
    set_filter(Filter::up_to(Level::Debug));
    counts();
    let given = b.home.given().len();
    b.home.shut();
    show(&mut h, (60.0, 30.0));
    rest(&mut h);
    let jump = counts();
    assert!(jump.ranges >= LANES, "every lane lacks some of it: {jump:?}");
    h.step();
    let still = counts();
    assert_eq!((still.asks, still.lanes, still.lists), (0, 0, 0), "a frame in which nothing came does nothing");

    let mut asked = jump;
    let mut told = store.subscribe();
    told.take();
    while timeline_missed(&h).is_some() {
        b.home.let_through(1);
        // the timeline hears of it before this does
        told.wait(LONG);
        told.take();
        rest(&mut h);
        let now = counts();
        assert!(now.lanes <= 1, "an answer is for one lane, and lays out no other: {now:?}");
        assert!(now.lists <= 1, "and once: {now:?}");
        asked.ranges += now.ranges;
        asked.bytes += now.bytes;
    }
    b.home.open_gate();
    let given: Vec<_> = b.home.given().split_off(given);
    let bytes: u64 = given.iter().map(|(_, r)| r.end - r.start).sum();
    assert!(given.len() > 2 * LANES as usize, "{} answers", given.len());
    // what was on its way at the jump came too
    assert!(asked.bytes <= bytes, "no byte is asked for twice: {asked:?}, {bytes} given");
}

/// A lane outside the timeline asks for nothing more while it waits, and takes each answer once.
#[test]
fn a_small_lane_asks_for_each_range_once() {
    let b = both();
    let store = b.far_store();
    // what opening its run asks for, on a thread of its own, is not the lane's
    for run in runs_of(&store) {
        drop(store.opened_run(run).expect("the run opens"));
    }
    set_filter(Filter::up_to(Level::Debug));
    let given = b.home.given().len();
    b.home.shut();
    let mut h = small(Arc::clone(&store), b.track);
    assert_eq!(answer(&mut h).state, LaneState::Waiting);
    counts();
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(counts().asks, 0, "what it lacks is on its way");

    let mut bytes = 0;
    until_told(&store, || {
        let whole = answer(&mut h).extremes.clone();
        bytes += counts().bytes;
        b.home.let_through(1);
        whole
    });
    b.home.open_gate();
    let came: u64 = b.home.given().split_off(given).iter().map(|(_, r)| r.end - r.start).sum();
    assert!(bytes <= came, "no byte is asked for twice: {bytes} asked, {came} given");
}
