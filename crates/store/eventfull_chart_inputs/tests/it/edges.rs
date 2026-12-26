//! Edge times: those of an edges track against the jitter it was made with, and the starts of any other track.

use eventfull_chart_inputs::{Error, read_edges};
use eventfull_core::{EventsDef, ItemsOwned};
use eventfull_edges::{Direction, Edge, edge_type, events_def};
use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, Store, StoreOptions};
use eventfull_time::Tick;
use exact_units::Fixed;
use shrink_wrap::prelude::*;
use ww_self::signature::no_resolve;
use ww_tape::{Ends, TrackDefOwned, TrackKindOwned};

use crate::{Made, clock, near, number, record, track_def};

/// A day into the recording, in ticks of a microsecond.
const LATE: i64 = 86_400_000_000;

/// When edge `k` is, in ticks from [LATE] on: every 10 ticks, off by up to 0.4 of one.
fn jittered(k: i64) -> f64 {
    k as f64 * 10.0 + 0.4 * ((k * 37 % 101) as f64 / 50.0 - 1.0) + 0.5
}

#[test]
fn a_jitter_under_a_tick_is_read_as_it_was_made() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut options = RunOptions::deterministic();
    options
        .bundles
        .push((eventfull_edges::SOURCE_API_HASH.to_vec(), eventfull_edges::SOURCE_BUNDLE.to_vec()));
    let mut run = store.begin_run(&record(), options).expect("a run");
    run.add_clock(&clock()).expect("clock");
    let def: TrackDefOwned = events_def(&track_def(1, Ends::Instants), 1, 1, 0);
    assert_eq!(def.items, ItemsOwned::ShrinkWrap(edge_type()));
    assert_eq!(def.kind, TrackKindOwned::Events(EventsDef { ends: Ends::Instants, flags: false }));
    let mut events = run.add_events_track(&def).expect("events");
    for k in 0..200 {
        let at = jittered(k);
        let tick = Tick(LATE + at.floor() as i64);
        let edge = Edge {
            rest: Fixed::try_new(at.fract() as f32).expect("finite"),
            rising: k % 2 == 0,
        };
        events.push(tick, tick, 0, &edge.to_ww_bytes_owned().expect("encodes")).expect("pushed");
    }
    drop(events);
    let id = run.id();
    run.close(CloseAs::Closed).expect("closed");
    store.close().expect("store closed");

    let track = eventfull_store::describe::track_def_id(&def);
    let reader = RunReader::open(&path, id, ReadMode::Prefix).expect("read");
    let chain = reader.chain_of(track);
    let all = read_edges(chain, track, (Direction::Both, None), &no_resolve).expect("edges");
    assert_eq!((all.times.len(), all.left, all.unread), (200, 0, 0));
    let falling = read_edges(chain, track, (Direction::Falling, None), &no_resolve).expect("edges");
    assert_eq!(falling.ordinals, (0..100).map(|k| 2 * k + 1).collect::<Vec<u64>>());
    for (edges, first, step) in [(&all, 0, 1), (&falling, 1, 2)] {
        for (k, time) in (0..).zip(&edges.times) {
            let want = (jittered(first + k * step) - jittered(first)) * 1e-6;
            // a ten-thousandth of a tick
            assert!((time - want).abs() < 1e-10, "edge {k}: {time} is not {want}");
        }
    }
}

#[test]
fn the_starts_of_any_events_are_edges_without_a_direction() {
    let items = [5, 9, 20].map(|at| ([at, at], vec![("n", number(1))])).to_vec();
    let made = Made::new(Ends::Instants, &[items]);
    let reader = made.reader();
    let track = made.tracks[0];
    let edges = read_edges(reader.chain_of(track), track, (Direction::Both, None), &no_resolve).expect("edges");
    assert_eq!((edges.origin, edges.times[0]), (Tick(5), 0.0));
    near(edges.times[2], 15e-6);
    let refused = read_edges(reader.chain_of(track), track, (Direction::Rising, None), &no_resolve);
    assert!(matches!(refused, Err(Error::NoDirection)));
}
