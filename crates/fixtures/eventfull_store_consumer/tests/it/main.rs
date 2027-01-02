//! The room an application has: every proof below the default limit of 128 by 32 levels.
#![recursion_limit = "96"]

use std::sync::{Arc, Mutex};

use eventfull_store::{
    AroundItems, AroundJudge, BankCursor, BankReader, BankWriter, BlobReader, BlobWriter, EventReads, EventsWriter, GridTiles, HeldRun,
    InputReader, JoinedItems, JoinedRun, Judge, LaneItems, LiveRun, LiveTrack, MapTrackWriter, MemoryBound, OpenedRun, PathWatch,
    ProjectFile, RunCursor, RunOpener, RunReader, RunSnapshot, RunWriter, SeriesWriter, Store, StoreError, StoreOptions, StoreSnapshot,
    StoreWriter, Subscription, Timeline, TimelineSeries, TimelineTrack,
};
use eventfull_store_consumer::{App, close_beside};

const fn assert_send_sync<T: Send + Sync>() {}

const fn assert_send<T: Send>() {}

const _: () = {
    assert_send::<SeriesWriter>();
    assert_send_sync::<Arc<Mutex<Vec<Option<App>>>>>();
    assert_send_sync::<(Store, StoreError, StoreSnapshot, StoreWriter, Subscription, ProjectFile, PathWatch)>();
    assert_send_sync::<(RunWriter, EventsWriter, BankWriter, MapTrackWriter, GridTiles<f32>, BlobWriter)>();
    assert_send_sync::<(RunOpener, OpenedRun, HeldRun, RunReader, JoinedRun, JoinedItems, EventReads, BankReader, BlobReader)>();
    assert_send_sync::<(RunCursor, BankCursor, InputReader, LiveRun, LiveTrack, RunSnapshot)>();
    assert_send_sync::<(Timeline, TimelineTrack, TimelineSeries, LaneItems)>();
    assert_send_sync::<(Judge, AroundJudge, AroundItems)>();
};

#[test]
fn a_store_closes_on_another_thread() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(1 << 24)).expect("a memory store");
    close_beside(store).join().expect("no panic").expect("closed");
}
