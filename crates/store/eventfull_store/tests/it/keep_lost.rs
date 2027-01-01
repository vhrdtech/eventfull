//! Piece files of a track's folder that went, and what says so (CORE-277): a file that nothing names as let go of is lost to a
//! follower.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{EventsChain, Follow, RunOptions, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;

use crate::common;
use crate::keep_window::{MIB, begin_with, push, rx_id, set, window};

pub(crate) fn open(root: &Path) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("the project")
}

pub(crate) fn open_read(root: &Path) -> Arc<Store> {
    let path = common::project_path(root);
    Arc::new(Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a reader"))
}

fn folder(root: &Path, run: RunId) -> PathBuf {
    eventfull_store::layout::stream_folder(&eventfull_store::layout::files_dir(&common::project_path(root)), run, rx_id())
}

/// The numbers of the pieces there.
pub(crate) fn pieces(root: &Path, run: RunId) -> Vec<u64> {
    let names = std::fs::read_dir(folder(root, run)).expect("its folder").map(|e| e.expect("a file").file_name());
    let mut seqs: Vec<u64> = names.filter_map(|n| n.to_str()?.strip_suffix(".wwt")?.parse().ok()).collect();
    seqs.sort_unstable();
    seqs
}

fn piece(root: &Path, run: RunId, seq: u64) -> PathBuf {
    folder(root, run).join(format!("{seq:08}.wwt"))
}

/// Of the items `0..to`, as a follower counts them: lost, and let go of.
fn missing(store: &Store, run: RunId, to: u64) -> (u64, u64) {
    let snap = store.snapshot().expect("a snapshot");
    let all = TickSpan::new(Tick(0), Tick(i64::try_from(10 * to).expect("small"))).expect("a span");
    let count = snap.runs[&run].tracks[&rx_id()]
        .reads(Arc::clone(store.cache()))
        .expect("its reads")
        .count(all)
        .expect("counted");
    let at_ends: u64 = count.lost_at_ends.iter().map(|r| r.end - r.start).sum();
    let dropped = count.dropped.into_iter().chain(count.dropped_between).map(|r| r.end - r.start).sum();
    (count.lost + at_ends, dropped)
}

/// A file that a person removes, with a rule on the track and without: what it held is lost to a follower, and what an entry names
/// is not.
#[test]
fn a_follower_counts_a_removed_file_as_lost() {
    for has_rule in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let store = open(root.path());
        let mut options = RunOptions::deterministic();
        options.cut.bytes = Bytes::new(MIB);
        let mut w = begin_with(&store, EventsChain::Pieces, options);
        let run = w.id();
        if has_rule {
            set(&store, run, rx_id(), Some(window(None, Some(3 * MIB))));
        }
        push(&mut w, 0, 9000);
        w.seal_all().expect("sealed");
        let reader = open_read(root.path());
        reader.refresh().expect("refreshed");
        let before = missing(&reader, run, 9000);
        assert_eq!((before.0, before.1 > 0), (0, has_rule));
        // those no entry names, a piece having 1 MiB of items of 1 KiB: those named last go with the next piece
        let unnamed = || pieces(root.path(), run).into_iter().filter(|seq| seq * 1024 >= before.1).collect::<Vec<_>>();
        let there = unnamed();
        assert!(there.len() >= 3, "{there:?}");
        let removed = there[there.len() / 2];
        std::fs::remove_file(piece(root.path(), run, removed)).expect("removed");
        for _ in 0..2 {
            reader.refresh().expect("refreshed");
        }
        let now = missing(&reader, run, 9000);
        assert!(now.0 > 0, "lost: {now:?}");
        assert_eq!(now.1, before.1, "no more was let go of");
        // the first one there: nothing before it is named either
        let first = unnamed()[0];
        std::fs::remove_file(piece(root.path(), run, first)).expect("removed");
        for _ in 0..2 {
            reader.refresh().expect("refreshed");
        }
        let last = missing(&reader, run, 9000);
        assert!(last.0 > now.0, "lost too: {last:?}");
        assert_eq!(last.1, before.1, "no more was let go of");
        drop((w, reader));
    }
}
