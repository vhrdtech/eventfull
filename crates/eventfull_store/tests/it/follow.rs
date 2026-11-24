//! A run followed from its files while it grows: what a reader in another process sees.

use std::path::Path;

use eventfull_store::{CloseAs, EventItem, OpenFiles, ReadMode, RunDir, RunFollower, RunReader};
use eventfull_time::Tick;

use crate::live::{cache, options, track_id, writer};

fn files() -> std::sync::Arc<OpenFiles> {
    OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4"))
}

fn followed(f: &RunFollower) -> Vec<EventItem> {
    let snap = f.snapshot();
    let Some(t) = snap.tracks.get(&track_id()) else { return Vec::new() };
    let read = t.items(None, &cache()).expect("items");
    assert_eq!(read.stopped, None);
    read.items
}

#[test]
fn a_follower_sees_every_sealed_chunk_of_a_writer() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(3);
    let mut w = writer(root.path(), 11, o);
    let live = w.live();
    let mut f = RunFollower::new(w.dir().expect("a folder"), files());
    assert!(!f.refresh().expect("refresh"), "nothing sealed yet");
    for i in 0..1000i64 {
        w.push(1, Tick(i), Tick(i), 0, &i.to_le_bytes()).expect("push");
        if i % 50 == 49 {
            f.refresh().expect("refresh");
            let snap = live.snapshot();
            let t = &snap.tracks[&track_id()];
            let sealed = t.sealed.items() as usize;
            let mine = t.items(None, &cache()).expect("items").items;
            assert_eq!(followed(&f), mine[..sealed], "after item {i}");
            assert_eq!(f.closed(), None);
        }
    }
    let done = w.close(CloseAs::Closed).expect("close");
    f.refresh().expect("refresh");
    assert_eq!(f.closed(), Some(ww_tape::CloseReason::Closed));
    let r = RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("open");
    assert_eq!(followed(&f), r.events.items(track_id(), None).expect("items").items);
    assert!(f.damage().is_empty(), "{:?}", f.damage());
}

/// Copy the events chain of `from` into `to` the way a writer grows it: each piece as a partial file, `step` bytes at
/// a time, renamed once whole; `each` runs after every step.
pub(crate) fn grow(from: &RunDir, to: &RunDir, step: usize, mut each: impl FnMut(usize)) {
    let src = from.events();
    let dst = to.events();
    std::fs::create_dir_all(&dst).expect("events folder");
    let mut pieces: Vec<_> = std::fs::read_dir(&src).expect("list").map(|e| e.expect("entry").path()).collect();
    pieces.sort();
    let mut n = 0;
    for p in pieces {
        let bytes = std::fs::read(&p).expect("piece");
        let done = dst.join(p.file_name().expect("a name"));
        let partial = crate::common::partial_name(&done);
        let mut at = 0;
        while at < bytes.len() {
            at = at.saturating_add(step).min(bytes.len());
            std::fs::write(&partial, &bytes[..at]).expect("write");
            each(n);
            n += 1;
        }
        std::fs::rename(&partial, &done).expect("rename");
        each(n);
        n += 1;
    }
}

pub(crate) fn written(root: &Path, seed: u64, chunks_per_piece: u64) -> RunDir {
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(chunks_per_piece);
    let mut w = writer(root, seed, o);
    for i in 0..200i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), (i % 4) as u32, &[i as u8; 5]).expect("push");
    }
    w.close(CloseAs::Closed).expect("close").dir.expect("a folder")
}

#[test]
fn a_follower_waits_at_a_block_cut_by_the_end_of_the_file() {
    let root = tempfile::tempdir().expect("scratch");
    let from = written(root.path(), 12, 4);
    let want = RunReader::open(&from, ReadMode::Prefix)
        .expect("open")
        .events
        .items(track_id(), None)
        .expect("items")
        .items;
    let other = tempfile::tempdir().expect("scratch");
    let to = RunDir::new(other.path(), from.id());
    let mut f = RunFollower::new(&to, files());
    let mut seen = 0;
    // 37 bytes: most steps end inside a block
    grow(&from, &to, 37, |_| {
        f.refresh().expect("refresh");
        let got = followed(&f);
        assert!(got.len() >= seen, "items are never taken back");
        assert_eq!(got, want[..got.len()]);
        seen = got.len();
    });
    assert_eq!(seen, want.len());
    assert_eq!(f.closed(), Some(ww_tape::CloseReason::Closed));
    assert!(f.damage().is_empty(), "{:?}", f.damage());
}

#[test]
fn damage_in_a_finished_piece_is_passed_and_the_next_piece_read() {
    let root = tempfile::tempdir().expect("scratch");
    let from = written(root.path(), 13, 4);
    let read = RunReader::open(&from, ReadMode::Prefix).expect("open");
    let want = read.events.items(track_id(), None).expect("items").items;
    // the middle of the first chunk: a finished piece ends padded to 4 KiB, its middle may be padding
    let chunk = read
        .events
        .chunks(track_id())
        .iter()
        .find(|c| c.piece == 0)
        .copied()
        .expect("a chunk in the first piece");
    let at = (chunk.offset + u64::from(chunk.len) / 2) as usize;
    let other = tempfile::tempdir().expect("scratch");
    let to = RunDir::new(other.path(), from.id());
    let mut f = RunFollower::new(&to, files());
    let first = to.events().join(ww_tape_fs::piece_name(0));
    let partial = crate::common::partial_name(&first);
    let mut broke = false;
    grow(&from, &to, usize::MAX, |_| {
        // the first piece, whole but not yet renamed, gets a bad byte in its middle
        if !broke && partial.exists() && !first.exists() {
            let mut bytes = std::fs::read(&partial).expect("read");
            let len = std::fs::metadata(from.events().join(ww_tape_fs::piece_name(0))).expect("len").len() as usize;
            if bytes.len() == len {
                bytes[at] ^= 0x55;
                std::fs::write(&partial, &bytes).expect("write");
                broke = true;
            }
        }
        f.refresh().expect("refresh");
    });
    assert!(broke);
    assert_eq!(f.closed(), Some(ww_tape::CloseReason::Closed));
    assert_eq!(f.damage().len(), 1, "{:?}", f.damage());
    assert_eq!(f.damage()[0].source, 0);
    let got = followed(&f);
    assert!(got.len() < want.len(), "the damaged chunks are left out");
    let last = want.last().expect("items");
    assert_eq!(got.last(), Some(last), "the pieces after the damage are read");
}

#[test]
fn a_follower_sees_a_state_tracks_items() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 32, options(4, 0));
    w.add_events_track(&crate::common::state_track()).expect("state track");
    let mut f = RunFollower::new(w.dir().expect("a folder"), files());
    let state = |f: &RunFollower| {
        let snap = f.snapshot();
        let Some(t) = snap.tracks.get(&crate::common::state_id()) else {
            return Vec::new();
        };
        crate::common::starts_payloads(&t.items(None, &cache()).expect("items").items)
    };
    w.push(2, Tick(5), Tick(5), 0, b"a").expect("put");
    // a sealed chunk puts what the piece holds before it
    for i in 0..4i64 {
        w.push(1, Tick(10 + i), Tick(10 + i), 0, b"x").expect("push");
    }
    assert!(f.refresh().expect("refresh"), "a change");
    assert_eq!(state(&f), [(5, b"a".to_vec())], "while written");
    w.push(2, Tick(20), Tick(20), 0, b"b").expect("put");
    w.close(CloseAs::Closed).expect("close");
    assert!(f.refresh().expect("refresh"), "a change");
    assert_eq!(state(&f), [(5, b"a".to_vec()), (20, b"b".to_vec())], "finished");
}

/// A track's last chunk lost to a follower, in the piece it walked: the walk stops there and the rest of the piece is
/// damage no block is known to own. The count never says fewer items without saying so: it names that damage after
/// the track's end, as a reader of the files does.
#[test]
fn a_followers_count_says_the_damage_after_a_lost_last_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let from = written(root.path(), 14, 4);
    let read = RunReader::open(&from, ReadMode::Prefix).expect("open");
    let last = *read.events.chunks(track_id()).last().expect("chunks");
    let name = ww_tape_fs::piece_name(read.events.pieces()[last.piece].source as u64);
    let at = (last.offset + 12) as usize;
    let other = tempfile::tempdir().expect("scratch");
    let to = RunDir::new(other.path(), from.id());
    let mut f = RunFollower::new(&to, files());
    let piece = to.events().join(&name);
    let partial = crate::common::partial_name(&piece);
    let len = std::fs::metadata(from.events().join(&name)).expect("len").len() as usize;
    let mut broke = false;
    grow(&from, &to, usize::MAX, |_| {
        if !broke && partial.exists() && !piece.exists() {
            let mut bytes = std::fs::read(&partial).expect("read");
            if bytes.len() == len {
                bytes[at] ^= 0x5a;
                std::fs::write(&partial, &bytes).expect("write");
                broke = true;
            }
        }
        f.refresh().expect("refresh");
    });
    assert!(broke);
    let snap = f.snapshot();
    let reads = snap.tracks[&track_id()].reads(cache()).expect("reads");
    let all = eventfull_time::TickSpan::new(Tick(0), Tick(600)).expect("a span");
    let c = reads.count(all).expect("count");
    assert!(c.items < 200, "the last chunk lost: {c:?}");
    assert!(
        c.tail_damage_places >= 1 && !c.tail_damage.is_empty(),
        "the damage after the track's end is said: {c:?}"
    );
    let early = reads.count(eventfull_time::TickSpan::new(Tick(0), Tick(30)).expect("a span")).expect("count");
    assert_eq!((early.items, early.tail_damage_places), (10, 0), "a range before the end says nothing of it");
}

/// A run followed to its close, reopened and written on: the follower walks on past the close into what the new
/// session wrote, as a reader of the files reads it, with no damage, in both the first and the next session.
#[test]
fn a_follower_walks_on_past_a_close_into_a_reopened_session() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 12, options(16, 0));
    let dir = w.dir().expect("a folder").clone();
    let mut f = RunFollower::new(&dir, files());
    let mut n = 0i64;
    let mut push = |w: &mut crate::common::W, count: i64| {
        for _ in 0..count {
            w.push(1, Tick(n), Tick(n), 0, &n.to_le_bytes()).expect("push");
            n += 1;
        }
    };
    push(&mut w, 100);
    let done = w.close(CloseAs::Closed).expect("close");
    f.refresh().expect("refresh");
    assert_eq!(f.closed(), Some(ww_tape::CloseReason::Closed));
    let read = || {
        RunReader::open(&dir, ReadMode::Prefix)
            .expect("open")
            .events
            .items(track_id(), None)
            .expect("items")
            .items
    };
    assert_eq!(followed(&f), read());

    for session in 0..2 {
        let w = eventfull_store::RunWriter::reopen(root.path(), done.id, options(16, 0)).expect("reopen");
        let mut w = crate::common::W::new(w);
        w.events.insert(1, w.w.events(1).expect("the track's handle"));
        push(&mut w, 40);
        w.seal_all().expect("seal");
        f.refresh().expect("refresh");
        assert_eq!(f.closed(), None, "session {session}: a writer holds it");
        assert_eq!(followed(&f).len(), 140 + 80 * session, "session {session}: the sealed items");
        push(&mut w, 40);
        drop(w.events.remove(&1));
        w.w.close(CloseAs::Closed).expect("close");
        f.refresh().expect("refresh");
        assert_eq!(f.closed(), Some(ww_tape::CloseReason::Closed), "session {session}");
        assert_eq!(followed(&f), read(), "session {session}");
        assert!(f.damage().is_empty(), "session {session}: {:?}", f.damage());
    }
}
