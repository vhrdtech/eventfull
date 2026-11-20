//! The store's read and parse time counters: on, a read of a run counts its file reads and parses; off, nothing.

use eventfull_store::{LiveClock, ReadTimes, RunOptions, count_read_times};

use crate::common;

/// Counting on, reading a finished run back counts piece file reads, their bytes and parses; counting off again,
/// once it is dropped a second read adds nothing.
#[test]
fn reads_count_while_on() {
    let root = tempfile::tempdir().expect("scratch");
    let (done, written) = common::write(root.path(), 2000, 7, RunOptions::deterministic());
    let before = ReadTimes::now();
    let counting = count_read_times(LiveClock::System).expect("counting");
    common::assert_items(&common::read_dir(&done.dir.as_ref().expect("a folder").events()), &written);
    let on = ReadTimes::now().since(&before);
    assert!(on.reads > 0, "piece reads counted: {on:?}");
    assert!(on.read_bytes > 0, "their bytes counted: {on:?}");
    assert!(on.parses > 0, "parses counted: {on:?}");
    drop(counting);
    let off = ReadTimes::now();
    common::assert_items(&common::read_dir(&done.dir.as_ref().expect("a folder").events()), &written);
    assert_eq!(ReadTimes::now(), off, "counting off counts nothing");
}
