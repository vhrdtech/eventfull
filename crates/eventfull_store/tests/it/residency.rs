//! Residency reads (P2555#18nov-2042): per column of a range, the chunks held in RAM, on disk and checked, on disk
//! and unread, and found bad, from what reads found and what caches and reads hold, reading nothing.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use eventfull_store::{ChainReader, ChunkCache, CloseAs, OpenFiles, ReadMode, Residency, ResidencyColumn, RunClosed, RunReader};
use eventfull_time::{Tick, TickSpan};
use proptest::prelude::*;

use crate::live::{cache, options, track_id, writer};
use crate::series_verdicts::Counted;

/// Items written, 10 ticks apart, in chunks of 100.
const ITEMS: i64 = 1000;

fn span(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from), Tick(to)).expect("ordered")
}

/// A finished run of [ITEMS] items at ticks 0, 10, ...: ten chunks, each 1000 ticks.
fn finished(root: &std::path::Path, seed: u64) -> RunClosed {
    let mut w = writer(root, seed, options(100, 0));
    for i in 0..ITEMS {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, &[i as u8; 16]).expect("push");
    }
    w.close(CloseAs::Closed).expect("close")
}

/// Flip a byte near the end of chunk `k`'s block, keeping the file's change time, as bit rot does.
pub(crate) fn rot(done: &RunClosed, k: usize) {
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let c = r.events.chunks(track_id())[k];
    let path = &done.events[r.events.pieces()[c.piece].source].path.as_ref().expect("a file");
    let was = std::fs::metadata(path).expect("piece").modified().expect("mtime");
    let mut bytes = std::fs::read(path).expect("piece");
    bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
    std::fs::write(path, bytes).expect("write");
    std::fs::File::options().write(true).open(path).expect("piece").set_modified(was).expect("mtime");
}

fn states(cols: &[ResidencyColumn]) -> Vec<Residency> {
    cols.iter().map(ResidencyColumn::state).collect()
}

/// A finished run on files, one column per chunk: unread until read; a chunk a read keeps is in RAM for every reads
/// of the run, kept in the cache its readers share; one found bad is damaged for every reads. The version moves with
/// each, and only then.
#[test]
fn a_finished_run_shows_what_reads_found_and_keep() {
    use Residency::*;
    let root = tempfile::tempdir().expect("scratch");
    let done = finished(root.path(), 1);
    rot(&done, 7);
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    let all = span(0, ITEMS * 10);
    let reads = r.events.event_reads(track_id()).expect("reads");
    let before = reads.residency(all, 10);
    assert_eq!(states(&before.columns), vec![Unread; 10]);
    assert!(before.columns.iter().all(|c| c.chunks() == 1), "{:?}", before.columns);
    assert_eq!(reads.residency(all, 10), before, "nothing changed, nothing moved");
    reads.get(250).expect("chunk 2 reads");
    assert!(reads.get(750).is_err(), "chunk 7 is bad");
    let after = reads.residency(all, 10);
    assert_ne!(after.version, before.version);
    let mut want = vec![Unread; 10];
    want[2] = Ram;
    want[7] = Damaged;
    assert_eq!(states(&after.columns), want);
    let next = r.events.event_reads(track_id()).expect("reads");
    assert_eq!(states(&next.residency(all, 10).columns), want, "kept by the reader's cache for all its reads");
    let other = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    assert_eq!(
        states(&other.events.event_reads(track_id()).expect("reads").residency(all, 10).columns),
        want,
        "a second reader of the run shares the cache"
    );
    // a column over three chunks gives the worst and the mix
    let wide = next.residency(span(6000, 9000), 1);
    assert_eq!(wide.columns[0], ResidencyColumn { ram: 0, disk: 0, unread: 2, damaged: 1 });
    assert_eq!(wide.columns[0].state(), Damaged);
    // past the chunks: no data
    assert_eq!(states(&next.residency(span(20_000, 30_000), 3).columns), vec![NoData; 3]);
}

/// A live run read through the chunk cache: what the cache holds is in RAM for every snapshot's reads, until it is
/// let go past the budget; the open items are in RAM. The cache's changes move the version.
#[test]
fn a_live_run_shows_the_cache_and_the_open_items() {
    use Residency::*;
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 2, options(100, 0));
    for i in 0..350i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, &[i as u8; 16]).expect("push");
    }
    let cache = cache();
    let all = span(0, 4000);
    let snap = w.live().snapshot();
    let t = snap.tracks.get(&track_id()).expect("the track");
    let reads = t.reads(Arc::clone(&cache)).expect("reads");
    let first = reads.residency(all, 4);
    assert_eq!(
        states(&first.columns),
        vec![Unread, Unread, Unread, Ram],
        "three sealed chunks, then the open items"
    );
    reads.get(150).expect("chunk 1 reads");
    let snap = w.live().snapshot();
    let again = snap.tracks.get(&track_id()).expect("the track").reads(Arc::clone(&cache)).expect("reads");
    assert_eq!(states(&again.residency(all, 4).columns), vec![Unread, Ram, Unread, Ram], "held by the cache");
    assert_ne!(again.residency_version(), first.version);
    // a cache that keeps nothing: the chunk read is checked, on disk, once the reads that kept it are gone
    let none = ChunkCache::new(1, OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")));
    let held = t.reads(Arc::clone(&none)).expect("reads");
    held.get(50).expect("chunk 0 reads");
    assert_eq!(held.residency(all, 4).columns[0].state(), Disk, "checked, kept by no cache");
    let later = t.reads(none).expect("reads");
    assert_eq!(states(&later.residency(all, 4).columns), vec![Disk, Disk, Unread, Ram]);
    // a chunk already checked, kept by the shared cache through other reads: no verdict moves, the cache's count does
    let watching = t.reads(Arc::clone(&cache)).expect("reads");
    let before = watching.residency_version();
    t.reads(Arc::clone(&cache)).expect("reads").get(50).expect("chunk 0 reads");
    assert_eq!(watching.residency(all, 4).columns[0].state(), Ram, "kept by the cache");
    assert_ne!(watching.residency_version(), before, "the cache kept a chunk");
    w.close(CloseAs::Closed).expect("close");
}

/// Pieces given as bytes are the only copy, in memory: every chunk is in RAM, one found bad damaged.
#[test]
fn pieces_in_memory_are_in_ram() {
    use Residency::*;
    let root = tempfile::tempdir().expect("scratch");
    let done = finished(root.path(), 3);
    rot(&done, 4);
    let bytes: Vec<Vec<u8>> = done
        .events
        .iter()
        .map(|f| std::fs::read(f.path.as_ref().expect("a file")).expect("piece"))
        .collect();
    let chain = ChainReader::from_bytes(bytes, ReadMode::Prefix).expect("open");
    let reads = chain.event_reads(track_id()).expect("reads");
    assert_eq!(states(&reads.residency(span(0, ITEMS * 10), 10).columns), vec![Ram; 10]);
    assert!(reads.get(450).is_err());
    let mut want = vec![Ram; 10];
    want[4] = Damaged;
    assert_eq!(states(&reads.residency(span(0, ITEMS * 10), 10).columns), want);
}

/// A residency read reads no byte of any piece, however many columns. Fails with one fetching a chunk.
#[test]
fn a_residency_read_reads_nothing() {
    let root = tempfile::tempdir().expect("scratch");
    let done = finished(root.path(), 4);
    let pieces: Vec<Arc<[u8]>> = done
        .events
        .iter()
        .map(|f| Arc::from(std::fs::read(f.path.as_ref().expect("a file")).expect("piece")))
        .collect();
    let reads_made = Arc::new(AtomicUsize::new(0));
    let counted = Counted {
        chunks: Arc::new(Mutex::new(pieces.iter().enumerate().map(|(i, p)| (i, 0..p.len() as u64)).collect())),
        pieces,
        reads: Arc::clone(&reads_made),
    };
    let chain = ChainReader::open(counted, ReadMode::Prefix).expect("open");
    let reads = chain.event_reads(track_id()).expect("reads");
    reads_made.store(0, Ordering::Relaxed);
    for columns in [1, 7, 10, 1000] {
        let got = reads.residency(span(-500, ITEMS * 10 + 500), columns);
        assert_eq!(got.columns.len(), columns);
    }
    assert_eq!(reads_made.load(Ordering::Relaxed), 0, "piece reads made by residency reads");
}

mod model {
    //! Residency against a model that knows each chunk's ticks, which chunks' bytes are bad, what reads found and
    //! which chunks the reader's cache keeps.

    use super::*;

    #[derive(Debug, Clone)]
    enum Op {
        /// A read of the item at this ordinal
        Get(u64),
        /// A verify of these ordinals
        Verify(u64, u64),
        /// Bit rot in chunk `k`
        Rot(usize),
        /// New reads of the same reader: what its cache keeps stays
        NewReads,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            4 => (0..ITEMS as u64).prop_map(Op::Get),
            2 => (0..ITEMS as u64, 1..400u64).prop_map(|(a, n)| Op::Verify(a, (a + n).min(ITEMS as u64))),
            2 => (0usize..10).prop_map(Op::Rot),
            1 => Just(Op::NewReads),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 40, ..ProptestConfig::default() })]

        /// After every step, each column of a residency read of random columns over a random range counts the
        /// model's chunks there: damaged those a read found bad, in RAM those the reads keep, on disk those checked
        /// good and not kept, unread the rest; and a residency read that differs from the last of the same reads
        /// comes with another version. Fails with residency asking anything but the verdicts and what is held.
        #[test]
        fn residency_counts_what_reads_found_and_keep(
            ops in prop::collection::vec(op(), 1..20),
            columns in 1usize..40,
            margin in 0i64..3000,
        ) {
            let root = tempfile::tempdir().expect("scratch");
            let done = finished(root.path(), 9);
            let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
            let chunks: Vec<(u64, u64, i64, i64)> = r.events.chunks(track_id()).iter().map(|c| (c.first_item, c.first_item + c.count, c.first_tick, c.last_tick)).collect();
            let mut reads = r.events.event_reads(track_id()).expect("reads");
            let (mut rotten, mut found, mut good, mut held) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
            let range = span(-margin, ITEMS * 10 + margin);
            let mut last = reads.residency(range, columns);
            for op in ops {
                match op {
                    Op::Get(o) => {
                        let k = chunks.iter().position(|c| c.0 <= o && o < c.1).expect("a chunk");
                        let got = reads.get(o);
                        if found.contains(&k) || rotten.contains(&k) && !held.contains(&k) && !good.contains(&k) {
                            prop_assert!(got.is_err());
                            found.insert(k);
                        } else if !held.contains(&k) && good.contains(&k) && rotten.contains(&k) {
                            // read good before, its bytes gone bad since: a new read of them finds it
                            prop_assert!(got.is_err());
                            found.insert(k);
                            good.remove(&k);
                        } else {
                            prop_assert!(got.is_ok());
                            good.insert(k);
                            held.insert(k);
                        }
                    }
                    Op::Verify(a, b) => {
                        reads.verify(a..b).expect("verify");
                        for (k, c) in chunks.iter().enumerate() {
                            if c.0 < b && a < c.1 && !found.contains(&k) {
                                if rotten.contains(&k) {
                                    found.insert(k);
                                    good.remove(&k);
                                } else {
                                    good.insert(k);
                                }
                            }
                        }
                    }
                    Op::Rot(k) => {
                        if rotten.insert(k) {
                            rot(&done, k);
                        }
                    }
                    Op::NewReads => {
                        reads = r.events.event_reads(track_id()).expect("reads");
                        last = reads.residency(range, columns);
                    }
                }
                let got = reads.residency(range, columns);
                let w = i128::from(range.end().0 - range.start().0);
                for (c, col) in got.columns.iter().enumerate() {
                    let from = i128::from(range.start().0) + w * c as i128 / columns as i128;
                    let to = (i128::from(range.start().0) + w * (c as i128 + 1) / columns as i128).max(from + 1);
                    let here: Vec<usize> = (0..chunks.len()).filter(|&k| i128::from(chunks[k].3) >= from && i128::from(chunks[k].2) < to).collect();
                    let count = |f: &dyn Fn(usize) -> bool| here.iter().filter(|&&k| f(k)).count() as u32;
                    let want = ResidencyColumn {
                        damaged: count(&|k| found.contains(&k)),
                        ram: count(&|k| !found.contains(&k) && held.contains(&k)),
                        disk: count(&|k| !found.contains(&k) && !held.contains(&k) && good.contains(&k)),
                        unread: count(&|k| !found.contains(&k) && !held.contains(&k) && !good.contains(&k)),
                    };
                    prop_assert_eq!(*col, want, "column {} of {}", c, columns);
                }
                if got.columns != last.columns {
                    prop_assert_ne!(got.version, last.version);
                }
                last = got;
            }
        }
    }
}
