//! An events track's paged directory (TL-98) shares its run's verdicts with every reader of them: an entry that says
//! other things of a chunk than the one its verdict is judged by is refused.

use std::sync::Arc;

use super::tests::{def, from_bytes, project_file, run_with};
use crate::read::ReadMode;
use crate::{Refused, StoreError};

/// Items of each chunk of [piece].
const CHUNK: u32 = 700;

/// The project file of a run of `items` items in chunks of [CHUNK].
fn piece(items: i64) -> Vec<u8> {
    let root = tempfile::tempdir().expect("scratch");
    run_with(root.path(), CHUNK, items);
    std::fs::read(project_file(root.path())).expect("the piece")
}

/// Two readers of one run's verdicts whose indexes say other things of its last chunk: the second's read of it is
/// refused, and the first reads on. Fails with a group of pages opened without claiming its chunks' cells.
#[test]
fn a_paged_entry_differing_from_the_first_is_refused() {
    let id = crate::describe::track_def_id(&def());
    let run = eventfull_core::RunId { record: [5; 16], nonce: 0 };
    let table = crate::verdicts::VerdictTable::new();
    let open = |bytes| from_bytes(vec![bytes], ReadMode::Prefix).expect("open").with_verdicts(Arc::clone(&table), run, 0);
    let (first, other) = (open(piece(6144)), open(piece(6143)));
    let reads = first.event_reads(id).expect("reads");
    reads.verify(0..6144).expect("verify");
    let last = 8 * u64::from(CHUNK);
    let got = other.event_reads(id).and_then(|r| r.start(last + 10));
    assert!(
        matches!(got, Err(StoreError::Refused(Refused::EntriesDiffer { first_item, .. })) if first_item == last),
        "{got:?}"
    );
    assert_eq!(reads.start(last + 10).expect("the first reader reads on"), Some(10 * (last + 10).cast_signed()));
}

/// A paged directory's tally of any chunks over many groups, some of their chunks checked, adds up their verdicts; its
/// ticks are those of its entries. Fails with groups joined past the range's last chunk or a group's cells counted twice.
#[test]
fn a_tally_over_groups_adds_up_its_chunks_verdicts() {
    use crate::read::directory::Tally;
    use crate::read::paged_dir::{PagedView, Ticks, TrackPages};
    const ITEMS: i64 = 400 * 50;
    let id = crate::describe::track_def_id(&def());
    let root = tempfile::tempdir().expect("scratch");
    let reader = run_with(root.path(), 50, ITEMS);
    let reads = reader.event_reads(id).expect("reads");
    for r in [0..120, 3000..9000, 15_000..15_100, 19_990..20_000] {
        reads.verify(r).expect("verify");
    }
    let dir = reader.paged_dir(id).expect("the directory");
    let pages = TrackPages { chain: &reader, track: id };
    let view = PagedView { dir: &dir, open: &pages };
    let n = dir.len();
    assert_eq!(n, 400, "a chunk per 50 items");
    assert!(dir.group_count() > 3, "groups: {}", dir.group_count());
    let verdicts: Vec<_> = (0..n).map(|i| view.try_verdict(i).expect("a verdict")).collect();
    for a in (0..n).step_by(7) {
        for b in (a..=n + 3).step_by(13) {
            let mut want = Tally::default();
            verdicts.get(a..b.min(n)).expect("within").iter().for_each(|v| want.add(*v));
            assert_eq!(view.try_tally(a..b).expect("a tally"), want, "chunks {a}..{b}");
        }
    }
    let entries = (0..n).map(|i| view.try_entry(i).expect("an entry").expect("listed"));
    let want = entries.fold(Ticks::default(), |t, e| t.with(e.first_tick, e.last_tick, e.latest_end));
    assert_eq!(dir.ticks(), Some(want));
    assert_eq!(view.try_gaps_in(0..n).expect("gaps"), Vec::<usize>::new());
}
