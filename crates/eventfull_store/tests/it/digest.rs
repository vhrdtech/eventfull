//! A track's digest ([Store::track_digest]): what proves two runs hold the same data.

use std::path::Path;

use eventfull_store::{CloseAs, Follow, Store, StoreOptions, TrackHash};
use eventfull_time::Tick;

use crate::common;
use crate::live::{options, track_id, writer};

/// The digest of the one track of a closed project under `root` of seed `seed`, its pieces cut every
/// `chunks_per_piece` chunks, holding 100 items whose payloads are `payload(i)`.
fn digest(root: &Path, seed: u64, chunks_per_piece: u64, payload: impl Fn(i64) -> u8) -> TrackHash {
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(chunks_per_piece);
    let mut w = writer(root, seed, o);
    for i in 0..100i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[payload(i); 5]).expect("push");
    }
    let run = w.close(CloseAs::Closed).expect("close").id;
    let store = Store::open_read(&common::project_path(root), StoreOptions::deterministic(), Follow::OnRefresh).expect("open");
    store.track_digest(run, track_id()).expect("digest")
}

#[test]
fn runs_of_the_same_items_digest_alike_and_one_item_changes_it() {
    let dirs: Vec<_> = (0..4).map(|_| tempfile::tempdir().expect("scratch")).collect();
    let plain = |i: i64| i as u8;
    let a = digest(dirs[0].path(), 1, 2, plain);
    assert_eq!(digest(dirs[1].path(), 2, 5, plain), a, "another run, its pieces cut elsewhere");
    assert_ne!(digest(dirs[2].path(), 1, 2, |i| if i == 57 { 0xff } else { i as u8 }), a, "one payload differs");
    assert_ne!(digest(dirs[3].path(), 1, 2, |_| 0), a);
}
