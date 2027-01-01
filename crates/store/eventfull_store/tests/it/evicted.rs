//! What a memory bound drops is deliberately missing: a timeline read gives an [Evicted](HoleWhy::Evicted) hole over
//! it, naming the bound, which the run's layer still owns, and the items held start where it ends.

use eventfull_core::{Ends, EventsDef, TrackId};
use eventfull_store::{CloseAs, EventsChain, EventsOptions, HoleWhy, MEMORY_BYTES_MIN, MemoryBound, RunOptions, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};

use crate::common::{self, W};

fn rx() -> ww_tape::TrackDefOwned {
    common::track(1, 1, "rx", "a", EventsDef { ends: Ends::Spans, flags: false })
}

fn rx_id() -> TrackId {
    eventfull_store::describe::track_def_id(&rx())
}

#[test]
fn a_dropped_stretch_reads_as_an_evicted_hole_its_run_owns() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = W::new(store.begin_run(&common::run_record(7), crate::live::options(4, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let h = w
        .add_events_track_with(&rx(), EventsOptions { window: None, chain: EventsChain::Shared })
        .expect("track");
    w.events.insert(1, h);
    let run = w.id();
    let payload = [7u8; 512];
    let mut t = 0i64;
    while store.evicted(run, rx_id()).is_empty() {
        assert!(t < 100_000_000, "nothing dropped after {t} ticks");
        for _ in 0..256 {
            w.push(1, Tick(t), Tick(t + 5), 0, &payload).expect("push");
            t += 10;
        }
        w.seal_all().expect("seal");
    }
    let [e] = store.evicted(run, rx_id())[..] else {
        panic!("one stretch")
    };
    assert_eq!((e.span.start(), e.bytes_max.get()), (Tick(0), MEMORY_BYTES_MIN), "{e:?}");
    store.set_current(run).expect("current");

    let track = store.timeline().expect("timeline").track(rx_id()).expect("track");
    let read = track.items(None).expect("items");
    let holes: Vec<_> = read.holes.iter().map(|h| (h.run, h.span, h.why)).collect();
    assert_eq!(holes, [(run, e.span, HoleWhy::Evicted(e))]);
    assert_eq!(track.holes(None), read.holes, "the holes known without a read are the read's");
    assert_eq!(read.items.first().map(|i| i.start), Some(e.span.end().0), "the items held start at the hole's end");
    let owners: Vec<_> = track.coverage(e.span).iter().map(|c| c.owner.map(|o| o.run)).collect();
    assert_eq!(owners, [Some(run)], "the run's layer owns what it lost");

    let inside = TickSpan::new(e.span.start(), Tick(e.span.start().0 + 100)).expect("ordered");
    let part = track.items(Some(inside)).expect("items");
    assert_eq!(part.holes.iter().map(|h| (h.span, h.why)).collect::<Vec<_>>(), [(inside, HoleWhy::Evicted(e))]);
    assert!(part.items.is_empty(), "{:?}", part.items);
    assert_eq!(track.holes(Some(inside)), part.holes, "and of a range");
    w.close(CloseAs::Closed).expect("close");
}

crate::common::on_both_layouts! {
/// A series track's dropped samples read as an [Evicted](HoleWhy::Evicted) hole of its merge, its stretches after it.
fn a_series_merge_holds_an_evicted_hole_before_its_samples() {
    use ww_tape::{Element, ElementDesc};
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("memory");
    let mut w = W::new(store.begin_run(&common::run_record(8), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = crate::refresh::ms_series(0);
    let id = crate::series::id(&def);
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    let run = w.id();
    let mut s = 0;
    while store.evicted(run, id).is_empty() {
        assert!(s < 3000, "nothing dropped after {s} seconds");
        w.push_samples(20, &crate::series::wave_i32(1000, s)).expect("samples");
        w.seal_all().expect("seal");
        s += 1;
    }
    let [e] = store.evicted(run, id)[..] else { panic!("one stretch") };
    store.set_current(run).expect("current");
    let m = store.timeline().expect("timeline").track(id).expect("track").series_merge().expect("a series");
    assert_eq!(
        m.holes.iter().map(|h| (h.run, h.span, h.why)).collect::<Vec<_>>(),
        [(run, e.span, HoleWhy::Evicted(e))]
    );
    let first = m.stretches.first().expect("samples held");
    let first_tick = i64::try_from(first.stretch.first_item.get()).expect("small") * 1_000_000;
    assert_eq!(Tick(first_tick), e.span.end(), "the first sample held starts where the hole ends: {first:?}");
    w.close(CloseAs::Closed).expect("close");
}
}
