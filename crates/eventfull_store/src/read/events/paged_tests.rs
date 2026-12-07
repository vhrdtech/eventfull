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
