//! A run whose writer went without a close reads on in its process as far as it was written, also for a reader that comes only
//! then (CORE-19).

use eventfull_store::{BankOptions, EventsChain, RunOptions, Store};
use eventfull_time::{Tick, TickSpan};
use ww_tape::{Element, ElementDesc};

use crate::common::W;
use crate::keep_lost::open;
use crate::keep_window::{begin_with, memory, push, read, rx_id};

fn bank_def() -> ww_tape::TrackDefOwned {
    ww_tape::TrackDefOwned { number: ww_tape::TrackNum::new(30), ..crate::banks::def(2) }
}

/// Writes a run of 100 items, 1000 samples and a bank of 20 ticks, read by nobody meanwhile, and lets its writer go, by a panic
/// with `panics`.
fn left(store: &Store, panics: bool) -> eventfull_core::RunId {
    let mut w = begin_with(store, EventsChain::Shared, RunOptions::deterministic());
    let run = w.id();
    push(&mut w, 0, 100);
    w.add_series_track(
        &crate::refresh::ms_series(0),
        Tick(0),
        eventfull_store::default_codec(ElementDesc::of(Element::I32)),
    )
    .expect("series");
    w.push_samples(20, &crate::series::wave_i32(1000, 0)).expect("samples");
    let mut bank = w.add_bank_track(&bank_def(), Tick(0), BankOptions::default()).expect("a bank");
    bank.push_word(0, Tick(3), 1).expect("in order");
    bank.advance(Tick(20)).expect("in order");
    w.seal_all().expect("sealed");
    bank.seal().expect("sealed");
    // the tracks added since with it
    store.set_current(run).expect("current");
    let goes = std::thread::spawn(move || {
        let held: (_, W<_>) = (bank, w);
        assert!(!panics, "the source of the test's run is gone");
        drop(held);
    });
    assert_eq!(goes.join().is_err(), panics);
    run
}

#[test]
fn a_reader_that_comes_after_the_writer_went_finds_every_track() {
    for panics in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        for store in [memory(), open(root.path())] {
            let run = left(&store, panics);
            let series = crate::series::id(&crate::refresh::ms_series(0));
            let bank = eventfull_store::describe::track_def_id(&bank_def());
            let described = store.described(run).expect("its definitions");
            let named: Vec<_> = described.tracks.values().map(eventfull_store::describe::track_def_id).collect();
            for id in [rx_id(), series, bank] {
                assert!(named.contains(&id), "{id:?} in {named:?}");
            }
            assert_eq!(read(&store), ((0..100).collect(), vec![]));
            let timeline = store.timeline().expect("timeline");
            let all = TickSpan::new(Tick(0), Tick(i64::MAX)).expect("a span");
            let track = timeline.track(series).expect("the series");
            let samples = track.series().expect("a series").samples::<i32>(all).expect("samples");
            assert_eq!(samples.iter().flat_map(|p| &p.read.runs).map(|r| r.values.len()).sum::<usize>(), 1000);
            let r = store.read_run(run).expect("the run");
            assert_eq!(r.chain_of(bank).chunks(bank).expect("chunks").len(), 1);
        }
    }
}
