//! A project file followed from a store open to read while it grows: what a reader in another process sees.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{CloseAs, EventItem, Follow, ReadMode, Refused, RunReader, Store, StoreError, StoreOptions};
use eventfull_time::Tick;

use crate::common;
use crate::live::{cache, options, track_id, writer};

/// The project under `root` open to read, read on at each refresh.
fn reading(root: &Path) -> Store {
    Store::open_read(&common::project_path(root), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read")
}

/// The items of run `run`'s track as the store open to read shows them now: of its snapshot while another process
/// writes it, else of the file; none before the store knows the run.
fn followed(store: &Store, run: RunId) -> Vec<EventItem> {
    let snap = store.snapshot().expect("snapshot");
    if let Some(r) = snap.runs.get(&run) {
        let Some(t) = r.tracks.get(&track_id()) else { return Vec::new() };
        let read = t.items(None, &cache()).expect("items");
        assert_eq!(read.stopped, None);
        return read.items;
    }
    if !snap.closed.contains(&run) {
        return Vec::new();
    }
    let held = store.read_run(run).expect("read the run");
    held.events.items(track_id(), None).expect("items").items
}

/// Every item of run `run`'s track in the project file under `root`, read by a reader of the closed file.
fn in_file(root: &Path, run: RunId) -> Vec<EventItem> {
    RunReader::open(&common::project_path(root), run, ReadMode::Prefix)
        .expect("open")
        .events
        .items(track_id(), None)
        .expect("items")
        .items
}

#[test]
fn a_follower_sees_every_sealed_chunk_of_a_writer() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(3);
    let mut w = writer(root.path(), 11, o);
    let run = w.id();
    let live = w.live();
    let r = reading(root.path());
    assert!(r.is_read_only());
    assert!(followed(&r, run).is_empty(), "nothing sealed yet");
    for i in 0..1000i64 {
        w.push(1, Tick(i), Tick(i), 0, &i.to_le_bytes()).expect("push");
        if i % 50 == 49 {
            w.w.project.flush().expect("flush");
            r.refresh().expect("refresh");
            let snap = live.snapshot();
            let t = &snap.tracks[&track_id()];
            let sealed = t.sealed.items() as usize;
            let mine = t.items(None, &cache()).expect("items").items;
            assert_eq!(followed(&r, run), mine[..sealed], "after item {i}");
            assert!(r.snapshot().expect("snapshot").runs.contains_key(&run), "followed while written");
        }
    }
    w.close(CloseAs::Closed).expect("close");
    r.refresh().expect("refresh");
    let snap = r.snapshot().expect("snapshot");
    assert!(snap.closed.contains(&run) && !snap.runs.contains_key(&run), "read from the file once closed");
    assert_eq!(followed(&r, run), in_file(root.path(), run));
    assert!(r.follow_damage().is_empty(), "{:?}", r.follow_damage());
    assert_eq!(r.follow_passed(), 0);
}

/// A store open to read writes nothing, takes no lock and refuses every call that would write.
#[test]
fn a_store_open_to_read_refuses_writes_and_takes_no_lock() {
    let root = tempfile::tempdir().expect("scratch");
    let (closed, _) = common::write(root.path(), 50, 3, options(8, 0));
    let path = common::project_path(root.path());
    let before = std::fs::read(&path).expect("read");
    let r = reading(root.path());
    let refused = |e: StoreError| assert!(matches!(e, StoreError::Refused(Refused::ReadOnly)), "{e:?}");
    refused(r.begin_run(&common::run_record(4), options(8, 0)).err().expect("refused"));
    refused(r.reopen(closed.id, options(8, 0)).err().expect("refused"));
    refused(r.delete_run(closed.id).expect_err("refused"));
    refused(r.withdraw(eventfull_core::FactRef { run: closed.id, ordinal: 0 }, &[]).expect_err("refused"));
    refused(r.cut().expect_err("refused"));
    // a writer opens the file while it is open to read
    let w = Store::open(&path, StoreOptions::deterministic()).expect("a writer opens it");
    w.close().expect("close");
    r.close().expect("close");
    assert_eq!(std::fs::read(&path).expect("read"), before, "nothing written");
}

/// Copy the project file `from` into `to` the way a writer grows it, `step` bytes at a time; `each` runs after every
/// step with the length copied.
fn grow(from: &Path, to: &Path, step: usize, mut each: impl FnMut(usize)) {
    let bytes = std::fs::read(from).expect("the project file");
    let mut at = 0;
    while at < bytes.len() {
        at = at.saturating_add(step).min(bytes.len());
        std::fs::write(to, &bytes[..at]).expect("write");
        each(at);
    }
}

/// A closed project under `root` with one run of 200 items, its pieces cut every `chunks_per_piece` chunks.
fn written(root: &Path, seed: u64, chunks_per_piece: u64) -> RunId {
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(chunks_per_piece);
    let mut w = writer(root, seed, o);
    for i in 0..200i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), (i % 4) as u32, &[i as u8; 5]).expect("push");
    }
    w.close(CloseAs::Closed).expect("close").id
}

/// The store open to read on `path` once the file names its project, else None.
fn open_when_there(path: &Path) -> Option<Store> {
    match Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh) {
        Ok(s) => Some(s),
        Err(StoreError::Refused(Refused::NotAProject)) => None,
        Err(e) => panic!("open to read: {e:?}"),
    }
}

#[test]
fn a_follower_waits_at_a_block_cut_by_the_end_of_the_file() {
    let root = tempfile::tempdir().expect("scratch");
    let run = written(root.path(), 12, 4);
    let want = in_file(root.path(), run);
    let other = tempfile::tempdir().expect("scratch");
    let to = common::project_path(other.path());
    let mut r: Option<Store> = None;
    let mut seen = 0;
    // 37 bytes: most steps end inside a block
    grow(&common::project_path(root.path()), &to, 37, |_| {
        if r.is_none() {
            r = open_when_there(&to);
        }
        let Some(r) = &r else { return };
        r.refresh().expect("refresh");
        let got = followed(r, run);
        assert!(got.len() >= seen, "items are never taken back");
        assert_eq!(got, want[..got.len()]);
        seen = got.len();
    });
    let r = r.expect("opened");
    assert_eq!(seen, want.len());
    assert!(r.snapshot().expect("snapshot").closed.contains(&run));
    assert!(r.follow_damage().is_empty(), "{:?}", r.follow_damage());
    assert_eq!(r.follow_passed(), 0);
}

/// A bad byte in a chunk the writer finished: the walk passes over the block and reads on; the items after it are
/// all there.
#[test]
#[ignore = "CORE-123: ww_tape_fs's ChainFollower stops for good at a block that doesn't check"]
fn damage_in_a_finished_chunk_is_passed_and_the_rest_read() {
    let root = tempfile::tempdir().expect("scratch");
    let run = written(root.path(), 13, 4);
    let want = in_file(root.path(), run);
    let read = common::read_run(root.path(), run);
    let first = read.chunks(track_id()).unwrap().first().copied().expect("a chunk");
    let at = (first.offset + u64::from(first.len) / 2) as usize;
    let other = tempfile::tempdir().expect("scratch");
    let to = common::project_path(other.path());
    let mut r: Option<Store> = None;
    let mut broke = false;
    grow(&common::project_path(root.path()), &to, 64, |len| {
        if len > at {
            let mut bytes = std::fs::read(&to).expect("read");
            bytes[at] ^= 0x55;
            std::fs::write(&to, &bytes).expect("write");
            broke = true;
        }
        if r.is_none() {
            r = open_when_there(&to);
        }
        if let Some(r) = &r {
            r.refresh().expect("refresh");
        }
    });
    assert!(broke);
    let r = r.expect("opened");
    assert!(r.snapshot().expect("snapshot").closed.contains(&run));
    // the file read once closed: its reader passes over the bad chunk as the follower did
    let got = followed(&r, run);
    assert!(got.len() < want.len(), "the damaged chunk is left out");
    assert_eq!(got.last(), want.last(), "the chunks after the damage are read");
}

#[test]
fn a_follower_sees_a_state_tracks_items() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 32, options(4, 0));
    let run = w.id();
    w.add_events_track(&common::state_track()).expect("state track");
    let r = reading(root.path());
    let state = |r: &Store| {
        let snap = r.snapshot().expect("snapshot");
        let Some(t) = snap.runs.get(&run).and_then(|s| s.tracks.get(&common::state_id())) else {
            return Vec::new();
        };
        common::starts_payloads(&t.items(None, &cache()).expect("items").items)
    };
    w.push(2, Tick(5), Tick(5), 0, b"a").expect("put");
    // a sealed chunk puts what the piece holds before it
    for i in 0..4i64 {
        w.push(1, Tick(10 + i), Tick(10 + i), 0, b"x").expect("push");
    }
    w.w.project.flush().expect("flush");
    assert!(r.refresh().expect("refresh"), "a change");
    assert_eq!(state(&r), [(5, b"a".to_vec())], "while written");
    w.push(2, Tick(20), Tick(20), 0, b"b").expect("put");
    w.seal_all().expect("seal");
    w.w.project.flush().expect("flush");
    assert!(r.refresh().expect("refresh"), "a change");
    assert_eq!(state(&r), [(5, b"a".to_vec()), (20, b"b".to_vec())], "both puts");
    w.close(CloseAs::Closed).expect("close");
}

/// A run followed to its close, reopened and written on: the follower reads on past the close into what the new
/// session wrote, as a reader of the file reads it, in both the first and the next session. Pieces are cut every
/// three chunks, so a session's chunks lie in other pieces than the blocks the reopen takes from the index.
#[test]
fn a_follower_reads_on_past_a_close_into_a_reopened_session() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(3);
    let mut w = writer(root.path(), 12, o.clone());
    let run = w.id();
    let r = reading(root.path());
    let mut n = 0i64;
    let mut push = |w: &mut common::W, count: i64| {
        for _ in 0..count {
            w.push(1, Tick(n), Tick(n), 0, &n.to_le_bytes()).expect("push");
            n += 1;
        }
    };
    push(&mut w, 100);
    w.close(CloseAs::Closed).expect("close");
    r.refresh().expect("refresh");
    assert!(r.snapshot().expect("snapshot").closed.contains(&run));
    assert_eq!(followed(&r, run), in_file(root.path(), run));

    for session in 0..2 {
        let mut w = common::W::new(common::InProject::reopen(root.path(), run, o.clone()).expect("reopen"));
        let number = w.track_number(track_id()).expect("the track");
        // the tests push to track 1 by the number the writer was given it under
        let handle = w.events(number).expect("the track's handle");
        w.events.insert(1, handle);
        push(&mut w, 40);
        w.seal_all().expect("seal");
        for h in w.events.values_mut() {
            h.seal().expect("seal");
        }
        w.w.project.flush().expect("flush");
        r.refresh().expect("refresh");
        assert!(r.snapshot().expect("snapshot").runs.contains_key(&run), "session {session}: a writer holds it");
        assert_eq!(followed(&r, run).len(), 140 + 80 * session, "session {session}: the sealed items");
        push(&mut w, 40);
        w.close(CloseAs::Closed).expect("close");
        r.refresh().expect("refresh");
        assert!(r.snapshot().expect("snapshot").closed.contains(&run), "session {session}");
        assert_eq!(followed(&r, run), in_file(root.path(), run), "session {session}");
        assert!(r.follow_damage().is_empty(), "session {session}: {:?}", r.follow_damage());
    }
}

/// A store open to read with its own thread raises its subscription at each change of the file: a wait on it ends
/// once the items are there, never by a timer.
#[test]
fn a_watched_store_raises_its_subscription_as_the_file_grows() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 21, options(8, 0));
    let run = w.id();
    let path = common::project_path(root.path());
    let r = Store::open_read(&path, StoreOptions::deterministic(), Follow::default()).expect("open to read");
    let mut sub = r.subscribe();
    for i in 0..64i64 {
        w.push(1, Tick(i), Tick(i), 0, &i.to_le_bytes()).expect("push");
    }
    w.w.project.flush().expect("flush");
    while followed(&r, run).len() < 64 {
        // an hour: only a change ends it
        sub.wait(std::time::Duration::from_secs(3600));
    }
    w.close(CloseAs::Closed).expect("close");
    while !r.snapshot().expect("snapshot").closed.contains(&run) {
        sub.wait(std::time::Duration::from_secs(3600));
    }
    assert_eq!(followed(&r, run), in_file(root.path(), run));
    r.close().expect("close");
}

/// The closed project file `bytes`, of the project at `path`, cut inside the index of its last close, and written there.
fn not_closed(path: &Path, bytes: &mut Vec<u8>) {
    std::fs::write(path, &bytes[..bytes.len() - 1]).expect("write");
    let r = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    let index_end = r.follow_start().expect("the index of the close is a checkpoint");
    bytes.truncate(usize::try_from(index_end).expect("a small file") - 1);
    std::fs::write(path, bytes).expect("write");
}

/// In the closed project under `root` the chunk `lost` of the track of `run`, its last, doesn't read: an open says
/// nothing of it and counts its items as the index lists them, and every read that touches it says which chunk and items
/// are lost, one that doesn't nothing.
fn the_first_read_names_the_lost_chunk(root: &Path, run: RunId, lost: &eventfull_store::ChunkRef) {
    let r = reading(root);
    let len = std::fs::metadata(common::project_path(root)).expect("the file").len();
    assert_eq!(r.follow_start(), Some(len), "a closed file is not walked");
    assert!(r.follow_damage().is_empty(), "{:?}", r.follow_damage());
    let held = r.read_run(run).expect("the run");
    let events = &held.events;
    let all = eventfull_time::TickSpan::new(Tick(0), Tick(600)).expect("a span");
    let count = events.event_reads(track_id()).expect("reads").count(all).expect("count");
    assert_eq!(count.items, 200, "no item is missing without a word");
    let read = events.items(track_id(), None).expect("items");
    let stopped = read.stopped.expect("the read says where it stopped");
    assert_eq!((stopped.offset, stopped.len), (lost.offset, u64::from(lost.len)), "the place");
    let ordinals = stopped.ordinals.expect("the items lost");
    assert_eq!((ordinals.first, ordinals.past), (read.items.len() as u64, 200), "the items");
    let early = eventfull_time::TickSpan::new(Tick(0), Tick(30)).expect("a span");
    assert_eq!(events.items(track_id(), Some(early)).expect("items").stopped, None, "a read before it");
}

/// A closed file cut short or with bytes after its last close is not taken as closed: it is walked as a file still
/// written is, from its last piece's checkpoint where the cut left one, else from its first block, and shows what the
/// whole file shows.
#[test]
fn a_file_that_does_not_end_at_its_close_is_not_taken_as_closed() {
    let root = tempfile::tempdir().expect("scratch");
    let run = written(root.path(), 14, 4);
    let path = common::project_path(root.path());
    let whole = std::fs::read(&path).expect("read");
    let want = followed(&reading(root.path()), run);
    assert_eq!(want.len(), 200, "every item");
    let starts = |bytes: &[u8]| {
        std::fs::write(&path, bytes).expect("write");
        let r = reading(root.path());
        assert_eq!(followed(&r, run), want, "{} of {} bytes", bytes.len(), whole.len());
        r.follow_start()
    };
    // the index before the close whole: a checkpoint, as in a file still written
    let checkpoint = starts(&whole[..whole.len() - 1]).expect("the index of the close");
    for more in [&[0u8; 1][..], &[0x5a; 100]] {
        assert_eq!(starts(&[&whole, more].concat()), Some(checkpoint), "{} bytes after the close", more.len());
    }
    let mut torn = whole.clone();
    not_closed(&path, &mut torn);
    assert_eq!(starts(&torn), None, "the index torn too");
    assert_eq!(starts(&[&torn[..], &[0x5a; 100]].concat()), None, "bytes after it");
}

/// A track's last chunk lost to the follower of a file that is not closed: the walk stops there and the rest of the
/// file is damage no block is known to own. The count never says fewer items without saying so: it names that damage
/// after the track's end, as a reader of the files does (CORE-89). A closed file is not walked: the count says every
/// item its index lists, and the first read that touches the chunk names it (CORE-225).
#[test]
fn a_followers_count_says_the_damage_after_a_lost_last_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let run = written(root.path(), 14, 4);
    let read = common::read_run(root.path(), run);
    let last = *read.chunks(track_id()).unwrap().last().expect("chunks");
    let path = common::project_path(root.path());
    let mut bytes = std::fs::read(&path).expect("read");
    bytes[(last.offset + 12) as usize] ^= 0x5a;
    std::fs::write(&path, &bytes).expect("write");
    the_first_read_names_the_lost_chunk(root.path(), run, &last);
    // the writer ended before its close: neither it nor the index written with it is there
    not_closed(&path, &mut bytes);
    let r = reading(root.path());
    assert_eq!(r.follow_start(), None, "walked from its first block");
    assert_eq!(r.follow_damage().len(), 1, "{:?}", r.follow_damage());
    let snap = r.snapshot().expect("snapshot");
    let reads = snap.runs[&run].tracks[&track_id()].reads(cache()).expect("reads");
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

/// Push `count` items to track 1 of `w`, from item `*n` on, and send what is sealed to the file.
fn pushed(w: &mut common::W, n: &mut i64, count: i64) {
    for _ in 0..count {
        w.push(1, Tick(*n), Tick(*n), 0, &n.to_le_bytes()).expect("push");
        *n += 1;
    }
    w.w.project.flush().expect("flush");
}

/// What two stores open to read on one file show alike: their runs, the closed ones, each run's items, what their
/// walks passed over.
fn assert_same(seeded: &Store, walked: &Store, at: usize) {
    let (s, w) = (seeded.snapshot().expect("snapshot"), walked.snapshot().expect("snapshot"));
    assert_eq!(
        s.runs.keys().collect::<Vec<_>>(),
        w.runs.keys().collect::<Vec<_>>(),
        "byte {at}: the runs written to"
    );
    assert_eq!(s.closed, w.closed, "byte {at}: the closed runs");
    for run in w.runs.keys().chain(&w.closed) {
        assert_eq!(followed(seeded, *run), followed(walked, *run), "byte {at}: run {run:?}");
    }
    assert_eq!(seeded.follow_damage(), walked.follow_damage(), "byte {at}");
    assert_eq!(seeded.follow_passed(), walked.follow_passed(), "byte {at}");
}

/// A store opened to read at any length of a growing file starts its walk after the newest checkpoint, taking what
/// lies before from the file's index, and shows what a store that walked the file from its start shows: closed runs,
/// a run reopened after its close, and a run still written.
#[test]
fn a_store_opened_after_checkpoints_shows_what_one_walking_from_the_start_shows() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(16, 0);
    o.index.bytes = exact_units::Bytes::new(2048);
    let mut n = 0i64;
    let mut closed = Vec::new();
    for seed in 20..24 {
        let mut w = writer(root.path(), seed, o.clone());
        pushed(&mut w, &mut n, 100);
        closed.push(w.close(CloseAs::Closed).expect("close").id);
    }
    let first = *closed.first().expect("a closed run");
    let mut again = common::W::new(common::InProject::reopen(root.path(), first, o.clone()).expect("reopen"));
    let number = again.track_number(track_id()).expect("the track");
    let handle = again.events(number).expect("the track's handle");
    again.events.insert(1, handle);
    pushed(&mut again, &mut n, 40);
    again.close(CloseAs::Closed).expect("close");
    let mut open = writer(root.path(), 30, o);
    pushed(&mut open, &mut n, 200);

    let copy = tempfile::tempdir().expect("scratch");
    let to = common::project_path(copy.path());
    let mut walked: Option<Store> = None;
    let mut seeded_at = Vec::new();
    grow(&common::project_path(root.path()), &to, 512, |at| {
        let Some(seeded) = open_when_there(&to) else { return };
        let walked = walked.get_or_insert_with(|| {
            let s = open_when_there(&to).expect("the project");
            assert_eq!(s.follow_start(), None, "byte {at}: no checkpoint yet");
            s
        });
        walked.refresh().expect("refresh");
        if let Some(start) = seeded.follow_start() {
            seeded_at.push(start);
        }
        assert_same(&seeded, walked, at);
    });
    assert!(seeded_at.len() > 10, "most opens start after a checkpoint: {seeded_at:?}");
    drop(open);
}

/// The items of track `track` of run `run`, still written, as the store open to read shows them now.
fn followed_track(store: &Store, run: RunId, track: eventfull_core::TrackId) -> Vec<EventItem> {
    let snap = store.snapshot().expect("snapshot");
    let Some(t) = snap.runs.get(&run).and_then(|r| r.tracks.get(&track)) else {
        return Vec::new();
    };
    let read = t.items(None, &cache()).expect("items");
    assert_eq!(read.stopped, None);
    read.items
}

crate::common::on_both_layouts! {
/// A store opened to read at any length of the stream file of a run still written starts that file's walk after its
/// newest checkpoint, an older piece's while the newest has none, taking what lies before from the file's index across
/// its pieces, and shows what a store that walked the file from its start shows.
fn a_stream_file_opened_after_checkpoints_shows_what_one_walking_from_the_start_shows() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = eventfull_store::RunOptions::deterministic();
    o.chunk_items = 16;
    o.window = 0;
    o.embed_bundles = false;
    o.index.bytes = exact_units::Bytes::new(4 << 10);
    o.cut.bytes = exact_units::Bytes::new(24 << 10);
    let project = common::project_path(root.path());
    let store = Store::open(&project, StoreOptions::deterministic()).expect("open");
    let mut w = common::W::new(store.begin_run(&common::run_record(40), o).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let own = eventfull_store::EventsOptions { window: None, chain: crate::common::own_events() };
    let mut p = w.add_events_track_with(&crate::prune::packets(), own).expect("packets");
    for i in 0..800i64 {
        p.push(Tick(i * 1_000), Tick(i * 1_000 + 700), 0, &[(i % 251) as u8; 40]).expect("push");
    }
    p.seal().expect("seal");
    let run = w.id();
    let track = p.id();
    let streams = common::stream_paths(root.path(), run, track);
    let len: u64 = streams.iter().map(|s| std::fs::metadata(s).expect("the stream file").len()).sum();
    assert!(len > 32 << 10, "several pieces");

    let copy = tempfile::tempdir().expect("scratch");
    let to = common::project_path(copy.path());
    std::fs::copy(&project, &to).expect("copy the project file");
    let (files, to_files) = (eventfull_store::layout::files_dir(&project), eventfull_store::layout::files_dir(&to));
    std::fs::create_dir_all(common::stream_place(copy.path(), run, track).parent().expect("a folder")).expect("the files folder");
    let walked = Store::open_read(&to, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    walked.refresh().expect("refresh");
    let mut seeded_at = Vec::new();
    let mut look = |at| {
        let seeded = Store::open_read(&to, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
        walked.refresh().expect("refresh");
        if let Some(start) = seeded.stream_follow_start(run, track) {
            seeded_at.push(start);
        } else {
            // one closed piece in a folder is walked, with nothing before it
            let is_one_piece = common::in_folders() && common::stream_paths(copy.path(), run, track).len() == 1;
            assert!(seeded_at.is_empty() || is_one_piece, "byte {at}: a piece just cut starts behind the older ones");
        }
        assert_eq!(walked.stream_follow_start(run, track), None, "byte {at}: the file was empty when first followed");
        assert_eq!(followed_track(&seeded, run, track), followed_track(&walked, run, track), "byte {at}");
        assert_eq!(seeded.follow_damage(), walked.follow_damage(), "byte {at}");
        assert_eq!(seeded.follow_passed(), walked.follow_passed(), "byte {at}");
    };
    for stream in &streams {
        let to = to_files.join(stream.strip_prefix(&files).expect("in the folder"));
        std::fs::create_dir_all(to.parent().expect("a folder")).expect("its folder");
        grow(stream, &to, 1024, &mut look);
    }
    assert_eq!(followed_track(&walked, run, track).len(), 800, "every item followed");
    let in_last = |at: &u64| common::in_folders() || *at > 200 << 10;
    assert!(seeded_at.iter().any(in_last), "opens start in the last pieces: {seeded_at:?}");
    assert!(seeded_at.len() > 150, "most opens start after a checkpoint: {}", seeded_at.len());
    drop(p);
    drop(w);
}
}

/// Bytes the process holds now; nextest runs each test alone in its process, so they are the test's.
fn live() -> i64 {
    crate::alloc::live_bytes()
}

/// A reader of a run of a few chunks per track holds those chunks, not room for a segment of them per track.
#[test]
fn a_reader_of_a_short_run_holds_little() {
    let root = tempfile::tempdir().expect("scratch");
    let (closed, written) = common::write(root.path(), 100, 7, options(16, 0));
    assert_eq!(written.len(), 3, "three tracks");
    let store = reading(root.path());
    let first = store.read_run(closed.id).expect("read the run");
    let before = live();
    let reader = store.read_run(closed.id).expect("read the run");
    let held = live() - before;
    assert!(held < 64 << 10, "a reader of {} tracks of 100 items holds {held} bytes", written.len());
    drop((reader, first));
}

/// A store open to read followed through hundreds of refreshes while runs are written one after another, a reader of
/// each run opened again at every refresh as a window does, holds about what a store opened once on the same bytes
/// holds: what it keeps grows with what the file holds, not with the refreshes.
#[test]
fn a_store_followed_through_many_refreshes_holds_what_one_opened_once_holds() {
    let root = tempfile::tempdir().expect("scratch");
    for seed in 0..40 {
        common::write(root.path(), 100, 200 + seed, options(16, 0));
    }
    let project = common::project_path(root.path());
    // a reader of each run of `store`, opened now: what a window holds
    let readers = |store: &Store| {
        let snap = store.snapshot().expect("snapshot");
        snap.closed
            .iter()
            .map(|run| (*run, store.read_run(*run).expect("read the run")))
            .collect::<std::collections::BTreeMap<_, _>>()
    };

    let whole = tempfile::tempdir().expect("scratch");
    std::fs::copy(&project, common::project_path(whole.path())).expect("copy");
    let before = live();
    let once = reading(whole.path());
    let held = readers(&once);
    let opened_once = live() - before;
    drop((held, once));

    let copy = tempfile::tempdir().expect("scratch");
    let to = common::project_path(copy.path());
    let before = live();
    let mut followed: Option<Store> = None;
    let mut held = std::collections::BTreeMap::new();
    let mut refreshes = 0;
    grow(&project, &to, 2048, |_| {
        if followed.is_none() {
            followed = open_when_there(&to);
        }
        let Some(store) = &followed else { return };
        store.refresh().expect("refresh");
        refreshes += 1;
        held = readers(store);
    });
    let store = followed.expect("the project");
    assert_eq!(held.len(), 40, "every run read");
    let followed_bytes = live() - before;
    assert!(refreshes > 200, "{refreshes} refreshes");
    assert!(
        followed_bytes < opened_once + opened_once / 4,
        "followed through {refreshes} refreshes: {followed_bytes} bytes; opened once: {opened_once}"
    );
    drop((held, store));
}

/// A store open to read refreshed while a writer in the same process appends runs one after another, each read at
/// every refresh as a window reads it, lets go of a run's chunks at its close: what a closed run leaves behind is a
/// small part of what it held while written, and does not grow with the refreshes.
#[test]
fn a_store_refreshed_while_a_writer_appends_lets_go_of_closed_runs() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project(root.path());
    let store = reading(root.path());
    // what the refreshes and reads leave behind; a closed run is not read, its reader would keep the file's index
    let mut kept = 0i64;
    let look = |store: &Store, kept: &mut i64| {
        let before = live();
        store.refresh().expect("refresh");
        let snap = store.snapshot().expect("snapshot");
        for r in snap.runs.values() {
            for t in r.tracks.values() {
                drop(t.items(None, &cache()).expect("items"));
            }
        }
        drop(snap);
        *kept += live() - before;
    };
    look(&store, &mut kept);
    for seed in 0..6u64 {
        let begun = kept;
        let mut w = common::W::begin_in(&project, &common::run_record(600 + seed), options(16, 0)).expect("begin");
        common::add_clocks(&mut w);
        let tracks = common::workloads(6000, seed);
        for (def, _) in &tracks {
            w.add_events_track(def).expect("track");
        }
        for i in 0..6000 {
            for (def, items) in &tracks {
                let it = &items[i];
                w.push(def.number.get(), Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
            }
            if i % 300 == 299 {
                project.flush().expect("flush");
                look(&store, &mut kept);
            }
        }
        let written = kept - begun;
        let run = w.id();
        w.close(CloseAs::Closed).expect("close");
        project.flush().expect("flush");
        look(&store, &mut kept);
        let left = kept - begun;
        assert!(store.snapshot().expect("snapshot").closed.contains(&run), "run {seed} closed");
        assert!(left < written / 4, "run {seed}: held {written} bytes while written, {left} once closed");
    }
    project.close().expect("close");
    drop(store);
}

/// A catalogue of a project of many closed runs, its piece still written, keeps little per run: each run's reader
/// keeps its own chunks and the file's pieces without the piece's index entries, and the process keeps the index once.
#[test]
fn a_catalogue_of_many_closed_runs_keeps_little_per_run() {
    const RUNS: u64 = 40;
    let root = tempfile::tempdir().expect("scratch");
    let writer = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open to write");
    for seed in 0..RUNS {
        // tracks of its own, as passes of other inputs write
        let mut tracks = common::workloads(800, seed);
        for (def, _) in &mut tracks {
            def.dimensions.push(ww_tape::DimensionOwned { name: "run".into(), value: seed.to_string() });
        }
        let mut w = common::W::new(writer.begin_run(&common::run_record(700 + seed), options(16, 0)).expect("begin"));
        common::add_clocks(&mut w);
        for (def, _) in &tracks {
            w.add_events_track(def).expect("track");
        }
        for i in 0..800 {
            for (def, items) in &tracks {
                let it = &items[i];
                w.push(def.number.get(), Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
            }
        }
        let run = w.close(CloseAs::Closed).expect("close").id;
        // shown over its tracks, as a rerun is: the catalogue describes the runs shown
        writer.set_current(run).expect("show the run");
    }
    writer.project().flush().expect("flush");
    let store = reading(root.path());
    store.refresh().expect("refresh");
    let before = live();
    let mut catalogue = eventfull_store::Catalogue::new();
    catalogue.refresh(&store, &[]).expect("catalogue");
    let kept = live() - before;
    let snap = store.snapshot().expect("snapshot");
    assert_eq!(snap.closed.len(), RUNS as usize);
    let shown: std::collections::BTreeSet<_> = snap.layers.values().flatten().map(|l| l.run).collect();
    assert_eq!(shown.len(), RUNS as usize, "every run shown");
    drop(snap);
    assert!(catalogue.failed().is_empty(), "{:?}", catalogue.failed());
    // each reader holding the file's index entries kept 1.5 MB a run here
    assert!(kept < RUNS.cast_signed() * (128 << 10), "a catalogue of {RUNS} runs keeps {kept} bytes");
    drop((catalogue, store));
    writer.close().expect("close");
}

/// A store open to read and catalogued at each refresh, while a writer appends runs of tracks of their own between
/// the refreshes, keeps a few KB per refresh and little per closed run. A run's reader keeps the hashes of the
/// definitions it took, not the file's definitions as the index read at its close had them, and the follow lets go of
/// a closed run's shared definitions.
#[test]
fn a_catalogue_refreshed_while_runs_are_appended_stays_flat() {
    const RUNS: u64 = 24;
    /// Tracks of a run besides those it writes: the file's definitions grow by several KB a run
    const EMPTY: u32 = 40;
    const BATCHES: usize = 20;
    const ITEMS: usize = 40;
    let root = tempfile::tempdir().expect("scratch");
    let writer = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open to write");
    let store = reading(root.path());
    let mut sub = store.subscribe();
    let mut catalogue = eventfull_store::Catalogue::new();
    let mut look = |kept: &mut i64| {
        let before = live();
        store.refresh().expect("refresh");
        catalogue.refresh(&store, &sub.take()).expect("catalogue");
        *kept += live() - before;
    };
    look(&mut 0);
    // a run's first refresh takes its tracks; the refreshes after it while it is written are measured alone
    let (mut begun, mut written, mut closed) = (0i64, 0i64, 0i64);
    // what each run keeps in all: its first refresh, the refreshes while it is written, its close
    let mut per_run = Vec::new();
    for seed in 0..RUNS {
        let at_begin = begun + written + closed;
        let mut tracks = common::workloads(BATCHES * ITEMS, seed);
        for (def, _) in &mut tracks {
            def.dimensions.push(ww_tape::DimensionOwned { name: "run".into(), value: seed.to_string() });
        }
        let empty = (0..EMPTY).map(|k| {
            let mut def = common::track(10 + k, 1, &format!("empty.{k}"), "c", ww_tape::EventsDef::INSTANTS);
            def.dimensions.push(ww_tape::DimensionOwned { name: "run".into(), value: seed.to_string() });
            def
        });
        let mut w = common::W::new(writer.begin_run(&common::run_record(800 + seed), options(16, 0)).expect("begin"));
        common::add_clocks(&mut w);
        for def in tracks.iter().map(|(def, _)| def.clone()).chain(empty) {
            w.add_events_track(&def).expect("track");
        }
        for i in 0..BATCHES * ITEMS {
            for (def, items) in &tracks {
                let it = &items[i];
                w.push(def.number.get(), Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
            }
            if i % ITEMS == ITEMS - 1 {
                writer.project().flush().expect("flush");
                look(if i < ITEMS { &mut begun } else { &mut written });
            }
        }
        let run = w.close(CloseAs::Closed).expect("close").id;
        writer.set_current(run).expect("show the run");
        writer.project().flush().expect("flush");
        look(&mut closed);
        per_run.push(begun + written + closed - at_begin);
    }
    assert_eq!(store.snapshot().expect("snapshot").closed.len(), RUNS as usize, "every run closed");
    assert!(catalogue.failed().is_empty(), "{:?}", catalogue.failed());
    let refreshes = RUNS.cast_signed() * i64::try_from(BATCHES - 1).expect("a few batches");
    let half = per_run.len() / 2;
    let mean = |v: &[i64]| v.iter().sum::<i64>() / i64::try_from(v.len()).expect("a few runs");
    let (first, second) = (mean(&per_run[..half]), mean(&per_run[half..]));
    // the written run's own chunk lists and logged items, let go at its close: about 3.5 KB a refresh here
    assert!(written < refreshes * (8 << 10), "{refreshes} refreshes while written keep {written} bytes");
    // each closed run's reader holding the file's definitions as of its close kept 390 KB a run here, and the
    // follow's shared copy of a closed run's definitions 75 KB more
    assert!(closed < RUNS.cast_signed() * (100 << 10), "{RUNS} runs closed keep {closed} bytes");
    // a closed run's reader and its index share one copy of its definitions, its follow keeps none, and the maps of the
    // definitions and of the facts are full: 265 KB a run here, 300 KB with half-empty maps
    assert!(mean(&per_run) < 272 << 10, "a run keeps {} bytes", mean(&per_run));
    // a run keeps as much as the runs before it: with each reader listing every other run's tracks, the later half of
    // the runs kept 68 KB a run more than the first
    assert!(
        second - first < 8 << 10,
        "the first half of the runs keeps {first} bytes a run, the second {second}"
    );
    drop((catalogue, store));
    writer.close().expect("close");
}

/// Where the block of the entry that began `run` lies in the project file `bytes`.
fn began_at(bytes: &[u8], run: RunId) -> std::ops::Range<usize> {
    use shrink_wrap::prelude::*;
    let mut at = 0;
    while at < bytes.len() {
        let b = ww_tape::Block::read(&bytes[at..]).expect("a whole block");
        let mut buf = Vec::new();
        if b.kind == ww_tape::BlockKind::Records {
            let records = b.decode(&mut buf).expect("records");
            for r in records.records().map(|r| r.expect("a record")) {
                if let Ok(e) = eventfull_core::EntryOwned::from_ww_bytes_owned(r.item)
                    && matches!(&e.call, eventfull_core::CallOwned::Began(t) if t.run == run)
                {
                    return at..at + b.len();
                }
            }
        }
        at += b.len();
    }
    panic!("the run began in the file")
}

/// The file lacks the entry that began a run: the store says so, and follows the run its slots hold with every item,
/// opened before the entry or after it, while the run is written and once it is closed.
#[test]
fn a_run_whose_first_entry_is_lost_is_followed_with_every_item() {
    let root = tempfile::tempdir().expect("scratch");
    let made = common::project_path(root.path());
    let mut w = writer(root.path(), 71, options(8, 0));
    let run = w.id();
    let whole = reading(root.path());
    let mut n = 0;
    let mut lacking = |w: &mut common::W| {
        pushed(w, &mut n, 100);
        let bytes = std::fs::read(&made).expect("read");
        let began = began_at(&bytes, run);
        whole.refresh().expect("refresh");
        ([&bytes[..began.start], &bytes[began.end..]].concat(), began.start, followed(&whole, run))
    };
    let (first, began, want) = lacking(&mut w);
    assert!(want.len() > 8, "chunks are sealed: {}", want.len());
    let (early, late) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    std::fs::write(common::project_path(early.path()), &first[..began]).expect("write");
    let before = reading(early.path());
    assert!(before.project().lost().is_empty());
    std::fs::write(common::project_path(early.path()), &first).expect("write");
    std::fs::write(common::project_path(late.path()), &first).expect("write");
    assert!(before.refresh().expect("refresh"));
    let after = reading(late.path());
    let same = |want: &[EventItem], when: &str| {
        for (r, how) in [(&before, "opened before"), (&after, "opened after")] {
            let lost = r.project().lost();
            assert_eq!(lost.missing.len(), 1, "{when}, {how}: {lost:?}");
            assert!(lost.from_slots, "{when}, {how}: {lost:?}");
            assert_eq!(followed(r, run), want, "{when}, {how}");
        }
    };
    same(&want, "at the loss");
    let on = |bytes: &[u8]| {
        for (dir, r) in [(&early, &before), (&late, &after)] {
            std::fs::write(common::project_path(dir.path()), bytes).expect("write");
            r.refresh().expect("refresh");
        }
    };
    let (bytes, _, want) = lacking(&mut w);
    on(&bytes);
    same(&want, "written on");
    w.close(CloseAs::Closed).expect("close");
    let bytes = std::fs::read(common::project_path(root.path())).expect("read");
    let began = began_at(&bytes, run);
    on(&[&bytes[..began.start], &bytes[began.end..]].concat());
    same(&in_file(root.path(), run), "closed");
}

/// The definitions the runs of a project of `closed` closed runs and one open took as it opened to read, past a
/// checkpoint: every run brought a bundle of its own.
fn definitions_taken(closed: u64) -> u64 {
    let root = tempfile::tempdir().expect("scratch");
    let mut n = 0i64;
    let mut open = None;
    for seed in 0..=closed {
        let mut o = options(16, 0);
        o.index.bytes = exact_units::Bytes::new(2048);
        o.embed_bundles = true;
        let bytes = [[7; 56].as_slice(), &seed.to_le_bytes()].concat();
        let hash = ww_self::signature::api_hash(&bytes).to_vec();
        o.bundles.push((hash.clone(), bytes));
        let mut w = writer(root.path(), 100 + seed, o);
        // a file holds the bundles its tracks name
        let mut typed = common::track(2, 1, "typed", "a", ww_tape::EventsDef::INSTANTS);
        if let ww_tape::ItemsOwned::WireWeaver { bundle, .. } = &mut typed.items {
            *bundle = hash;
        }
        w.add_events_track(&typed).expect("a track of the run's own bundle");
        pushed(&mut w, &mut n, 100);
        if seed < closed {
            w.close(CloseAs::Closed).expect("close");
        } else {
            open = Some(w);
        }
    }
    let run = open.as_ref().expect("a run left open").id();
    let reader = reading(root.path());
    assert!(reader.follow_start().is_some(), "the walk starts after a checkpoint");
    let taken = reader.follow_definitions();
    let bundles = reader.described(run).expect("described").bundles.len() as u64;
    assert!(bundles > closed, "the open run took every run's bundle: {bundles} of {closed} closed runs");
    taken
}

/// Only a run not closed takes the definitions all runs share: four times the closed runs bring four times as many, not
/// sixteen times, which each closed run taking them too would cost.
#[test]
fn closed_runs_take_no_shared_definitions_as_a_project_opens_to_read() {
    let (few, many) = (definitions_taken(8), definitions_taken(32));
    assert!(few > 8, "the open run took each closed run's bundle: {few}");
    assert!(many < 5 * few, "{few} definitions taken with 8 closed runs, {many} with 32");
}
