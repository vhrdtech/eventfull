//! A series track's layers merged on read: each stretch from the layer owning its ticks, seams marked, holes for
//! missing layers, and samples, summaries and columns read over the merge.

use eventfull_core::{RunId, TrackId};
use eventfull_store::{Aborted, CloseAs, HoleWhy, MergedColumns, Missing, RunOptions, Store, StoreOptions, default_codec};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, SampleShape, TrackDefOwned};

use crate::common::on_both;
use crate::common::{self, DEV, HOST, Layer};
use crate::series::{series_track, wave_i32};

/// Ticks per sample.
const PERIOD: i64 = 1000;

fn def(element: Element) -> TrackDefOwned {
    series_track(
        10,
        1,
        "adc.v",
        SampleShape::scalar(ww_tape::ElementDesc::of(element)),
        Ratio64::new(PERIOD.unsigned_abs(), 1).expect("positive"),
        Magnitude::pow10(-3),
    )
}

fn id() -> TrackId {
    eventfull_store::describe::track_def_id(&def(Element::I32))
}

fn open(at: &common::At) -> common::Opened {
    at.store(StoreOptions::deterministic())
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

/// A closed run of seed `seed` whose series holds `values` from tick `first`, one per [PERIOD].
fn write(store: &Store, seed: u64, first: i64, values: &[i32]) -> RunId {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_clock(&common::clock(DEV, "dev")).expect("clock");
    w.add_series_track(&def(Element::I32), Tick(first), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("track");
    w.push_samples(10, values).expect("samples");
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

/// Put each of `l` over the series in order: the last is on top.
fn layers(store: &Store, l: &[Layer]) {
    common::set_layers(store, id(), l, Aborted::Refuse);
}

fn whole(run: RunId) -> Layer {
    Layer { run, range: None }
}

/// An old run of 1000 samples from tick 0 and a rerun of 200 from sample 300's tick, put over it on its range.
fn rerun(store: &Store) -> (RunId, RunId, Vec<i32>, Vec<i32>) {
    let (a, b) = (wave_i32(1000, 1), wave_i32(200, 7));
    let old = write(store, 1, 0, &a);
    let new = write(store, 2, 300 * PERIOD, &b);
    let range = eventfull_core::ClockSpan { clock: HOST, span: span(300 * PERIOD, 500 * PERIOD) };
    layers(store, &[whole(old), Layer { run: new, range: Some(range) }]);
    (old, new, a, b)
}

crate::common::on_both_and_folder! {
fn a_rerun_replaces_the_samples_of_its_ticks_only(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let (old, new, a, b) = rerun(&store);
    let t = store.timeline().expect("timeline").track(id()).expect("track");
    let m = t.series_merge().expect("a series");
    let runs: Vec<RunId> = m.sources.iter().map(|s| s.run).collect();
    assert_eq!(runs, [old, new]);
    let got: Vec<(RunId, u64, u64, bool)> = m
        .stretches
        .iter()
        .map(|s| (runs[s.source], s.stretch.first_item.get(), s.stretch.end_item.get(), s.seam))
        .collect();
    assert_eq!(
        got,
        [(old, 0, 300, false), (new, 0, 200, true), (old, 500, 1000, true)],
        "two seams around the rerun"
    );
    assert_eq!(m.holes, []);

    let reads = t.series().expect("reads");
    let parts = reads.samples::<i32>(span(0, 1000 * PERIOD)).expect("samples");
    let mut values = Vec::new();
    for p in &parts {
        for r in &p.read.runs {
            values.extend_from_slice(&r.values);
        }
    }
    let mut want = a[..300].to_vec();
    want.extend_from_slice(&b);
    want.extend_from_slice(&a[500..]);
    assert_eq!(values, want, "each tick's sample from the run owning it");

    let inside = reads.samples::<i32>(span(350 * PERIOD, 360 * PERIOD)).expect("samples");
    assert_eq!(inside.len(), 1);
    assert_eq!(inside[0].read.runs[0].values, b[50..60], "a small range reads the rerun alone");
}
}

crate::common::on_both_and_folder! {
fn columns_hold_no_sample_of_another_layer(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let (_, _, a, b) = rerun(&store);
    let t = store.timeline().expect("timeline").track(id()).expect("track");
    let reads = t.series().expect("reads");
    let mut out = MergedColumns::default();
    reads.columns_into(span(0, 1000 * PERIOD), 8, &mut out).expect("columns");
    assert_eq!(out.parts().len(), 3);
    let mut covered = 0;
    for p in out.parts() {
        let s = &reads.merge().stretches[p.stretch];
        let own = s.samples();
        for (j, sp) in p.read.spans.iter().enumerate() {
            if sp.is_empty() {
                continue;
            }
            assert!(
                own.start <= sp.start && sp.end <= own.end,
                "column {j} of stretch {} folds {sp:?}, outside {own:?}",
                p.stretch
            );
            covered += sp.end - sp.start;
            let values = if s.source == 0 { &a } else { &b };
            let want = values[usize::try_from(sp.start).expect("small")..usize::try_from(sp.end).expect("small")]
                .iter()
                .max()
                .copied();
            let got = p.read.get(j, 0).expect("stats").max[0];
            assert!(
                (got - f64::from(want.expect("samples")) * 1e-3).abs() < 1e-9,
                "the column's maximum is its samples'"
            );
        }
        covered += p.read.uncovered.iter().map(|r| r.end - r.start).sum::<u64>();
    }
    assert_eq!(covered, 1000 - 200 + 200, "columns and uncovered parts take every shown sample once");
    // once its lists have grown, a read again of the same columns allocates nothing
    reads.columns_into(span(0, 1000 * PERIOD), 8, &mut out).expect("columns");
    let before = crate::alloc::counts().0;
    reads.columns_into(span(0, 1000 * PERIOD), 8, &mut out).expect("columns");
    assert_eq!(crate::alloc::counts().0 - before, 0, "a warm read allocates nothing");
}
}

crate::common::on_both_layouts! {
/// A layer whose stream file is gone is a hole: the older layer's samples never show through it.
fn a_missing_layer_is_a_hole_never_older_samples() {
    let root = common::At::file();
    let store = open(&root);
    let old = write(&store, 1, 0, &wave_i32(1000, 1));
    let gone = {
        let mut w = common::W::new(store.begin_run(&common::run_record(2), RunOptions::deterministic()).expect("begin"));
        w.chain = crate::common::own_series();
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.add_series_track(&def(Element::I32), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
            .expect("track");
        w.push_samples(10, &wave_i32(10, 2)).expect("samples");
        let id = w.id();
        w.close(CloseAs::Closed).expect("close");
        id
    };
    let range = eventfull_core::ClockSpan { clock: HOST, span: span(100 * PERIOD, 200 * PERIOD) };
    layers(&store, &[whole(old), Layer { run: gone, range: Some(range) }]);
    store.close().expect("closed");
    std::fs::remove_file(common::stream_path(root.path(), gone, id())).expect("lost by hand");
    let store = open(&root);
    let t = store.timeline().expect("timeline").track(id()).expect("track");
    let m = t.series_merge().expect("a series");
    assert_eq!(m.holes.len(), 1, "{:?}", m.holes);
    assert_eq!((m.holes[0].span, m.holes[0].why), (range.span, HoleWhy::Missing(Missing::Gone)));
    let got: Vec<(u64, u64, bool)> = m.stretches.iter().map(|s| (s.stretch.first_item.get(), s.stretch.end_item.get(), s.seam)).collect();
    assert_eq!(got, [(0, 100), (200, 1000)].map(|(a, b)| (a, b, b == 1000)), "after the hole a seam");
}
}

crate::common::on_both_and_folder! {
fn a_layer_of_another_element_gives_nothing(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let old = write(&store, 1, 0, &wave_i32(100, 1));
    let mut w = common::W::new(store.begin_run(&common::run_record(2), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_series_track(&def(Element::I16), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I16)))
        .expect("track");
    w.push_samples(10, &[1i16, 2, 3]).expect("samples");
    let wide = w.id();
    w.close(CloseAs::Closed).expect("close");
    layers(&store, &[whole(wide), whole(old)]);
    let t = store.timeline().expect("timeline").track(id()).expect("track");
    let m = t.series_merge().expect("a series");
    assert_eq!(
        m.sources.iter().map(|s| s.run).collect::<Vec<_>>(),
        [old],
        "the older layer of another element gives nothing"
    );
}
}

on_both! {
fn an_events_track_is_refused(b) {
    let root = common::At::new(b);
    let store = open(&root);
    let mut w = common::W::new(store.begin_run(&common::run_record(1), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let ev = common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&ev).expect("track");
    w.push(1, Tick(5), Tick(5), 0, b"x").expect("item");
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    let track = eventfull_store::describe::track_def_id(&ev);
    store.put(run, &[track], None, Aborted::Refuse).expect("put");
    let t = store.timeline().expect("timeline").track(track).expect("track");
    assert!(t.series_merge().is_err());
}
}

/// A run whose samples lie in a piece of its own and in one it shares with another run of the series: its layer reaches
/// all of them. The index states the stretches of the first piece alone, and of none where the other run is there from the
/// start.
#[test]
fn a_layer_reaches_the_samples_of_every_piece() {
    const N: usize = 100_000;
    for shared_first in [true, false] {
        let root = tempfile::tempdir().expect("scratch");
        let path = common::project_path(root.path());
        let store = Store::open(&path, StoreOptions::deterministic()).expect("a store");
        let begin = |seed| {
            let mut w = common::W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin"));
            w.chain = eventfull_store::SeriesChain::Shared;
            common::add_clocks(&mut w);
            w.add_series_track(&def(Element::I32), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
                .expect("track");
            w
        };
        // another run of the series, shown nowhere
        let other = || {
            let mut w = begin(3);
            w.push_samples(10, &wave_i32(100, 3)).expect("samples");
            w.close(CloseAs::Closed).expect("closed");
        };
        let mut w = begin(2);
        let values = wave_i32(2 * N, 1);
        if shared_first {
            other();
        }
        w.push_samples(10, &values[..N]).expect("samples");
        w.seal_all().expect("sealed");
        store.cut().expect("cut");
        if !shared_first {
            other();
        }
        w.push_samples(10, &values[N..]).expect("samples");
        let run = w.id();
        w.close(CloseAs::Closed).expect("closed");
        layers(&store, &[whole(run)]);
        store.close().expect("closed");

        let store = Store::open_read(&path, StoreOptions::deterministic(), eventfull_store::Follow::OnRefresh).expect("opened anew");
        let track = store.timeline().expect("a timeline").track(id()).expect("the track");
        let all = span(0, (i64::try_from(2 * N).expect("small") - 1) * PERIOD + 1);
        let owners: Vec<_> = track.coverage(all).iter().map(|c| c.owner.map(|o| o.run)).collect();
        assert_eq!(owners, [Some(run)], "shared first: {shared_first}");
        let mut read = Vec::new();
        for p in track.series().expect("reads").samples::<i32>(all).expect("samples") {
            p.read.runs.iter().for_each(|r| read.extend_from_slice(&r.values));
        }
        assert!(read == values, "shared first: {shared_first}, {} samples", read.len());
    }
}
