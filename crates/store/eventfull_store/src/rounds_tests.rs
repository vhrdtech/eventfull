//! A run more costs what a run costs, however many the project holds: counted in bytes read and layers made (CORE-289).
//! A drop more costs what a drop costs, however many a run made (CORE-277).

use std::sync::Arc;

use eventfull_time::{ClockKey, Tick, TickSpan};

use crate::store::tests::{live_writer, live_writer_in};
use crate::{Aborted, CloseAs, EventsChain, NotedFiles, RunOptions, Store, StoreOptions};
use eventfull_core::{ClockSpan, KeepRule, KeepWindow};

/// What the rounds at some number of runs cost, the most of any.
#[derive(Debug, Clone, Copy, Default)]
struct Cost {
    /// Bytes read at the close
    close: u64,
    /// Bytes read at the put and the timeline asked for after it
    put: u64,
    /// Layers made for them
    layers: u64,
}

/// A run begun, written, closed and put over the runs before it, then the timeline asked for, as an app does; its cost.
fn round(store: &Store, files: &NotedFiles, n: i64) -> Cost {
    let read = || files.bytes_read().get();
    let made = || store.inner.lock_readers().timelines.layers_made;
    let (mut writer, track) = live_writer(store, RunOptions { nonce: n.cast_unsigned() + 1, ..RunOptions::deterministic() });
    for tick in n * 100..n * 100 + 50 {
        track.borrow_mut().push(Tick(tick), Tick(tick), 0, &[1; 16]).expect("pushed");
    }
    let id = track.borrow().id();
    drop(track);
    let before = read();
    let run = writer.close(CloseAs::Closed).expect("closed").id;
    let closed = read();
    let layers = made();
    let span = TickSpan::new(Tick(n * 100), Tick(n * 100 + 60)).expect("a span");
    store.put(run, &[id], Some(ClockSpan { clock: ClockKey(1), span }), Aborted::Refuse).expect("put");
    assert_eq!(store.timeline().expect("timeline").tracks().count(), 1, "one lane");
    Cost {
        close: closed - before,
        put: read() - closed,
        layers: made() - layers,
    }
}

/// At 400 runs in one lane a close and a put read as much as at 50, and a put makes as many layers: one. Before the index was
/// read on and the layers kept by track, each grew with the runs.
#[test]
fn a_round_costs_the_same_at_50_and_at_400_runs() {
    let root = tempfile::tempdir().expect("scratch");
    let files = Arc::new(NotedFiles::of_writer());
    let options = StoreOptions { files: Arc::clone(&files) as _, ..StoreOptions::deterministic() };
    let store = Store::open(&root.path().join("p.wwt"), options).expect("store");
    let mut costs = [Cost::default(); 2];
    for n in 0..400 {
        let cost = round(&store, &files, n);
        // the most of ten rounds: what each reads varies by where the file's blocks end
        for (at, most) in [50, 400].into_iter().zip(&mut costs) {
            if (at - 10..at).contains(&n) {
                *most = Cost {
                    close: most.close.max(cost.close),
                    put: most.put.max(cost.put),
                    layers: most.layers.max(cost.layers),
                };
            }
        }
    }
    let [few, many] = costs;
    assert!(few.put > 0, "the put reads the run just closed: {few:?}");
    assert!(many.close <= few.close + (4 << 10), "a close at 50 runs {few:?}, at 400 {many:?}");
    assert!(many.put <= few.put + few.put / 4 + (4 << 10), "a put at 50 runs {few:?}, at 400 {many:?}");
    assert_eq!((few.layers, many.layers), (1, 1), "a put on top is one layer more");
}

/// Small overviews are joined from memory. Each was read back before, past all that the project file had got since it was opened: a
/// drop took longer the longer the run.
#[test]
fn a_drop_reads_no_overview_back() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("store");
    let (writer, track) = live_writer_in(&store, RunOptions::deterministic(), EventsChain::Pieces);
    let key = (writer.id(), track.borrow().id());
    let window = KeepWindow { age: Some(exact_units::Nanos::new(32_000)), bytes: None };
    let budget = exact_units::Bytes::new(1 << 20);
    store.set_keep_rule(None, key, KeepRule::new(window, budget, budget)).expect("a rule");
    // a piece each hundred items
    for n in 0..20_000 {
        for tick in (n * 1000..(n + 1) * 1000).step_by(10) {
            track.borrow_mut().push(Tick(tick), Tick(tick), 0, &[1; 16]).expect("pushed");
        }
        track.borrow_mut().seal().expect("sealed");
    }
    let (asked, read) = store.project().inner().own_chains().get((key.0, key.1.0)).expect("its chain").small_read;
    assert!(asked > 50, "small values were joined several times: {asked} of them");
    assert_eq!(read, 0, "of {asked} small values none is read from the file");
}
