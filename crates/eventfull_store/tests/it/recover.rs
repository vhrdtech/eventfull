//! Recovery of a run whose writer stopped: the project's next open seals every item a reader takes of it, and the
//! run ends with `Recovered` and `Closed` entries.

use crate::common;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_store::{
    CloseAs, EventItem, LiveClock, LiveLog, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunReader, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;

use crate::common::RunAt;
use crate::live::{options, track_id, writer};

const LATENCY: Duration = Duration::from_millis(50);

/// Options of a writer whose live log runs on a clock the test moves, a piece cut every `cut` chunks.
fn logged_options(clock: &Arc<AtomicU64>, cut: u64) -> RunOptions {
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(cut);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(clock)) });
    o
}

/// Move the live log's clock past its latency and let the writer write the log.
fn log(w: &mut common::W, clock: &AtomicU64) {
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("tick");
}

/// Write `n` items to track 1, each logged before the next, and stop without a close; the run and the items written.
fn stopped(root: &Path, seed: u64, n: i64, o: RunOptions, clock: &AtomicU64) -> (RunAt, Vec<EventItem>) {
    let mut w = writer(root, seed, o);
    for i in 0..n {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8; 5]).expect("push");
        log(&mut w, clock);
    }
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let at = RunAt::new(root, w.id());
    drop(w);
    (at, want)
}

/// The project under `root` opened, which recovers the runs it holds unclosed, and closed.
fn reopen(root: &Path) {
    ProjectFile::open(&common::project_path(root), ProjectOptions::deterministic())
        .expect("open and recover")
        .close()
        .expect("close");
}

/// The sealed items of track 1; none where the file holds no chunk of it.
fn sealed(r: &RunReader) -> Vec<EventItem> {
    match r.events.items(track_id(), None) {
        Ok(read) => read.items,
        Err(StoreError::Refused(eventfull_store::Refused::UnknownTrackId { .. })) => Vec::new(),
        Err(e) => panic!("items: {e:?}"),
    }
}

/// Every item a prefix read takes of the run: its chunks, then what the live log holds past them.
fn read_all(at: &RunAt) -> Vec<EventItem> {
    let Ok(r) = at.open(ReadMode::Prefix) else {
        return Vec::new();
    };
    let mut items = sealed(&r);
    if let Some((first, open)) = r.events.unsealed(track_id()) {
        open.items(first, None, &mut items);
    }
    items
}

/// Offsets of the block boundaries of the unaligned piece `bytes`.
pub(crate) fn boundaries(bytes: &[u8]) -> Vec<usize> {
    let mut at = 0;
    let mut out = vec![0];
    while let Some(rest) = bytes.get(at..) {
        let Ok(len) = ww_tape::block_len(rest) else { break };
        if at + len > bytes.len() {
            break;
        }
        at += len;
        out.push(at);
    }
    out
}

/// The run at `at` ended by a recovery, every item it logged in chunks: `want`.
fn assert_recovered(at: &RunAt, want: &[EventItem]) {
    let state = common::run_state(&at.root, at.id);
    assert!(state.recovered, "a recovery closed it: {state:?}");
    assert!(state.last_closed.is_some_and(|c| c > state.began), "{state:?}");
    assert_eq!(state.abort, None, "a recovery is no abort");
    let r = at.open(ReadMode::Prefix).expect("open");
    assert_eq!(r.events.unsealed(track_id()), None, "every logged item is in a chunk");
    assert!(r.events.damage().is_empty(), "{:?}", r.events.damage());
    assert_eq!(sealed(&r), want);
}

#[test]
fn a_stopped_run_recovers_with_every_item_it_logged() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, want) = stopped(root.path(), 41, 60, logged_options(&clock, 3), &clock);
    assert_eq!(read_all(&at), want, "the log holds every item");
    reopen(root.path());
    assert_recovered(&at, &want);
    let before = std::fs::read(at.project()).expect("the file");
    reopen(root.path());
    assert_eq!(
        std::fs::read(at.project()).expect("the file"),
        before,
        "a recovered run has nothing left to recover"
    );
}

#[test]
fn a_run_killed_at_every_block_boundary_recovers_what_a_reader_took() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, want) = stopped(root.path(), 42, 40, logged_options(&clock, 0), &clock);
    let bytes = std::fs::read(at.project()).expect("the file");
    let ends = boundaries(&bytes);
    assert!(ends.len() > 10, "a file of many blocks");
    let mut whole = 0;
    let mut opened = false;
    for &end in &ends {
        // cut at the boundary, and inside the next block as a torn write leaves it
        for cut in [end, end + 7] {
            if cut > bytes.len() {
                continue;
            }
            let scratch = tempfile::tempdir().expect("scratch");
            let copy = RunAt::new(scratch.path(), at.id);
            std::fs::write(copy.project(), &bytes[..cut]).expect("cut");
            let before = read_all(&copy);
            let p = match ProjectFile::open(&copy.project(), ProjectOptions::deterministic()) {
                Ok(p) => p,
                Err(e) => {
                    // cut inside the project's first blocks: no project to open, and no item to lose
                    assert!(!opened, "at {cut}: a longer file opened: {e:?}");
                    assert_eq!(before, [] as [EventItem; 0], "at {cut}");
                    continue;
                }
            };
            opened = true;
            let began = p.state().runs.contains_key(&at.id);
            p.close().unwrap_or_else(|e| panic!("close at {cut}: {e:?}"));
            if !began {
                assert_eq!(before, [] as [EventItem; 0], "at {cut}");
                continue;
            }
            let state = common::run_state(scratch.path(), at.id);
            assert!(state.recovered && state.last_closed.is_some(), "at {cut}: {state:?}");
            assert_eq!(read_all(&copy), before, "at {cut}: the items a reader took");
            if before == want {
                whole += 1;
            }
        }
    }
    assert!(whole >= 1, "the uncut file recovers every item written");
}

/// A writer of one events track in `store`, as [writer] makes one.
fn store_writer(store: &Store, seed: u64, o: RunOptions) -> common::W<eventfull_store::StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), o).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    w
}

/// The design's project of many runs in a store on `root`: a closed run with a backfill run and its straightened run,
/// then three runs written at once with puts and a cut between them, returned still written.
fn many_runs(root: &Path, clock: &Arc<AtomicU64>) -> (Store, Vec<common::W<eventfull_store::StoreWriter>>) {
    let store = Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open");
    let tick = |w: &mut common::W<eventfull_store::StoreWriter>| {
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    };
    let mut late = store_writer(&store, 60, logged_options(clock, 0));
    for i in 0..24i64 {
        // every fifth item far back: a late item, for the backfill run
        let t = if i % 5 == 4 { 2 } else { i * 10 };
        late.push(1, Tick(t), Tick(t), 0, &[i as u8; 3]).expect("push");
        tick(&mut late);
    }
    let main = late.id();
    late.close(CloseAs::Closed).expect("close");
    store.straighten(main).expect("straighten").expect("a backfill run");
    let mut ws: Vec<_> = (61..64).map(|seed| store_writer(&store, seed, logged_options(clock, 0))).collect();
    for i in 0..24i64 {
        for w in &mut ws {
            w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8; 5]).expect("push");
            tick(w);
        }
        if i == 8 {
            store.put(ws[0].id(), &[track_id()], None, eventfull_store::Aborted::Allow).expect("put");
        }
        if i == 12 {
            store.cut().expect("cut");
        }
        if i == 16 {
            let range = eventfull_core::ClockSpan {
                clock: common::HOST,
                span: eventfull_time::TickSpan::new(Tick(9), Tick(30)).expect("ordered"),
            };
            store.put(ws[1].id(), &[track_id()], Some(range), eventfull_store::Aborted::Allow).expect("put");
        }
    }
    (store, ws)
}

/// The design's crash test: [many_runs] killed. Cut at every block boundary, and inside the next block, the open
/// keeps every whole entry, recovers every run left open and seals the items a reader took of each.
#[test]
fn a_project_of_many_runs_killed_at_every_block_keeps_every_whole_entry() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (store, ws) = many_runs(root.path(), &clock);
    // killed: nothing closed, the mux's last units placed
    drop((ws, store));

    let bytes = std::fs::read(common::project_path(root.path())).expect("the file");
    let all = ProjectFile::read_state(&common::project_path(root.path())).expect("state");
    assert_eq!((all.runs.len(), all.puts.len()), (6, 2), "four runs, a backfill run, a straightened one; two puts");
    let mut opened = false;
    let mut whole = 0;
    for end in boundaries(&bytes) {
        for cut in [end, end + 7].into_iter().filter(|c| *c <= bytes.len()) {
            match open_cut(&bytes[..cut], opened) {
                Some(before) => {
                    opened = true;
                    whole += usize::from(before.runs.len() == all.runs.len() && before.puts == all.puts);
                }
                None => assert!(!opened, "at {cut}: a longer file held entries"),
            }
        }
    }
    assert!(whole >= 1, "the uncut file holds every run and put");
}

/// The project file cut to `bytes` opened: every whole entry kept, every run left open recovered, the items a reader
/// took of each sealed. The state before the open; None for a file torn before its first entry.
fn open_cut(bytes: &[u8], opened: bool) -> Option<eventfull_core::ProjectState> {
    let cut = bytes.len();
    let scratch = tempfile::tempdir().expect("scratch");
    let path = common::project_path(scratch.path());
    std::fs::write(&path, bytes).expect("cut");
    let Ok(before) = ProjectFile::read_state(&path) else {
        // torn inside its head, or before its first entry: none to keep
        if let Ok(p) = ProjectFile::open(&path, ProjectOptions::deterministic()) {
            assert!(p.state().runs.is_empty(), "at {cut}");
            p.close().expect("close");
        }
        return None;
    };
    let items: Vec<_> = before.runs.keys().map(|id| read_all(&RunAt::new(scratch.path(), *id))).collect();
    let p = ProjectFile::open(&path, ProjectOptions::deterministic()).unwrap_or_else(|e| panic!("open at {cut} ({opened}): {e:?}"));
    assert!(p.holes().is_empty(), "at {cut}: {:?}", p.holes());
    let after = p.state();
    p.close().unwrap_or_else(|e| panic!("close at {cut}: {e:?}"));
    assert_eq!(after.puts, before.puts, "at {cut}: every whole put, nothing more");
    for ((id, was), items) in before.runs.iter().zip(&items) {
        let now = &after.runs[id];
        if was.is_closed() {
            assert_eq!(now, was, "at {cut}: a closed run is left as it was");
        } else {
            assert!(now.recovered && now.is_closed(), "at {cut}: {now:?}");
        }
        assert_eq!(&read_all(&RunAt::new(scratch.path(), *id)), items, "at {cut}: the items a reader took of {id:?}");
    }
    // a store lists its runs by their records: every run the file names has its record, one killed as it began too
    let store = Store::open(&path, StoreOptions::deterministic()).unwrap_or_else(|e| panic!("store at {cut}: {e:?}"));
    for id in after.runs.keys() {
        store.run_record(*id).unwrap_or_else(|e| panic!("at {cut}: the record of {id:?}: {e:?}"));
    }
    Some(before)
}

/// The pieces of the project file `bytes` and the tracks each owner's definitions name in them, as a reader of
/// ww_tape alone lists them: each piece's definitions, its track-0 records, in order.
fn owners(bytes: &[u8]) -> (usize, std::collections::BTreeMap<[u8; 32], std::collections::BTreeSet<u64>>) {
    let mut pieces = 0;
    let mut defs = ww_tape::Definitions::new();
    let mut by_owner: std::collections::BTreeMap<[u8; 32], std::collections::BTreeSet<u64>> = Default::default();
    let mut at = 0;
    while let Some(rest) = bytes.get(at..) {
        let Ok(len) = ww_tape::block_len(rest) else { break };
        let Some(block) = rest.get(..len).and_then(|b| ww_tape::Block::read(b).ok()) else {
            break;
        };
        match block.kind {
            ww_tape::BlockKind::PieceHead => {
                pieces += 1;
                defs = ww_tape::Definitions::new();
            }
            ww_tape::BlockKind::Records => {
                defs.take_block(&block).expect("definitions");
                for n in defs.tracks().collect::<Vec<_>>() {
                    let (id, owner) = defs.track_identity(n).expect("a track held");
                    by_owner.entry(owner).or_default().insert(id.get());
                }
            }
            _ => {}
        }
        at += len;
    }
    (pieces, by_owner)
}

/// [many_runs] closed: an open that writes goes on in the last piece, and a reader of ww_tape alone splits the
/// tracks by owner, every run's own.
#[test]
fn a_closed_project_of_many_runs_reopens_with_no_new_piece_and_splits_by_owner() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (store, ws) = many_runs(root.path(), &clock);
    for w in ws {
        w.close(CloseAs::Closed).expect("close");
    }
    store.close().expect("close");
    let path = common::project_path(root.path());
    let before = std::fs::read(&path).expect("the file");
    ProjectFile::open(&path, ProjectOptions::deterministic()).expect("open").close().expect("close");
    assert_eq!(std::fs::read(&path).expect("the file"), before, "an open that does nothing writes nothing");
    let p = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("open");
    let state = p.state();
    let any = *state.runs.keys().next().expect("a run");
    p.call(eventfull_core::CallOwned::SetMirror(eventfull_core::SetMirrorOwned {
        path: "m".to_owned(),
        tracks: None,
    }))
    .expect("a call");
    p.close().expect("close");
    let after = std::fs::read(&path).expect("the file");
    assert!(after.len() > before.len() && after.starts_with(&before), "written on after the last close");
    let ((pieces_before, _), (pieces_after, split)) = (owners(&before), owners(&after));
    assert_eq!(pieces_after, pieces_before, "no new piece");
    assert!(pieces_before >= 2, "the cut started a piece");
    let rx = track_id().0;
    for id in state.runs.keys() {
        let tracks = split.get(&id.to_tape().0).unwrap_or_else(|| panic!("{id:?} owns tracks"));
        assert!(tracks.contains(&rx), "{id:?}: its own rx track");
    }
    assert!(
        split.get(&any.to_tape().0).is_some_and(|t| t.len() >= 2),
        "the run's rx and facts tracks: {split:?}"
    );
}

#[test]
fn a_project_being_written_is_not_opened_again() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 43, options(8, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    let id = w.id();
    let second = ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic());
    assert!(second.is_err(), "the writer holds the file");
    w.close(CloseAs::Closed).expect("close");
    assert!(!common::run_state(root.path(), id).recovered, "a closed run is not recovered");
}

#[test]
fn damage_with_data_after_it_is_not_dropped() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, _) = stopped(root.path(), 44, 40, logged_options(&clock, 0), &clock);
    let path = at.project();
    let mut bytes = std::fs::read(&path).expect("the file");
    let ends = boundaries(&bytes);
    let mid = ends[ends.len() / 2] + 20;
    bytes[mid] ^= 0xff;
    std::fs::write(&path, &bytes).expect("damaged");
    let opened = ProjectFile::open(&path, ProjectOptions::deterministic());
    assert!(opened.is_err(), "an open that would cut good blocks off is refused");
    drop(opened);
    assert_eq!(std::fs::read(&path).expect("the file"), bytes, "nothing is cut off");
}

#[test]
fn a_run_with_a_series_chain_of_its_own_recovers_every_chain() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = logged_options(&clock, 2);
    o.chunk_bytes = 4096;
    let mut w = writer(root.path(), 45, o);
    w.chain = eventfull_store::SeriesChain::Own;
    let volts = crate::series::voltage();
    w.add_series_track(
        &volts,
        Tick(crate::series::V_START),
        eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)),
    )
    .expect("series");
    let values = crate::series::wave_i32(20_000, 3);
    for (i, part) in values.chunks(1000).enumerate() {
        w.push_samples(10, part).expect("samples");
        let s = (i as u64).cast_signed() * 7;
        w.push(1, Tick(s), Tick(s), 0, b"ev").expect("push");
        log(&mut w, &clock);
    }
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    let volts_id = eventfull_store::describe::track_def_id(&volts);
    let stream = |mode| common::open_stream(root.path(), at.id, volts_id, mode).expect("the stream file");
    let before = stream(ReadMode::Prefix).samples::<i32>(volts_id, None).expect("samples").runs;
    assert!(!before.is_empty(), "sealed samples before the stop");
    reopen(root.path());
    assert_recovered(&at, &want);
    let v = stream(ReadMode::Prefix);
    assert_eq!(v.end(), ww_tape::piece::ChainEnd::Closed { reason: ww_tape::CloseReason::Closed });
    let after = v.samples::<i32>(volts_id, None).expect("samples");
    assert_eq!((after.runs, after.stopped), (before, None), "the sealed samples stay");
}

#[test]
fn a_store_recovers_a_run_another_session_left() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let first = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let mut w = common::W::new(first.begin_run(&common::run_record(46), options(8, 0)).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    for i in 0..20 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let id = w.id();
    // the writer stops without a close, its store with it
    drop(w);
    drop(first);
    let second = Store::open(&path, StoreOptions::deterministic()).expect("open");
    assert!(second.snapshot().expect("snapshot").closed.contains(&id));
    assert!(second.project().state().runs[&id].recovered);
    assert_eq!(sealed(&second.read_run(id).expect("read")), first_sixteen(), "the sealed chunks stay");
}

/// The items of the two chunks of 8 a writer of 20 items with chunks of 8 sealed.
fn first_sixteen() -> Vec<EventItem> {
    (0..16)
        .map(|i| EventItem {
            ordinal: i as u64,
            start: i,
            end: i,
            flags: 0,
            payload: b"x".to_vec(),
            suspect: false,
        })
        .collect()
}

#[test]
fn a_stopped_backfill_run_recovers_its_items_in_any_order() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = writer(root.path(), 43, logged_options(&clock, 2));
    for i in 0..120i64 {
        // every third item far back: the backfill run's chunks overlap, and its open items start before them
        let s = if i % 3 == 2 { 1000 - i * 7 } else { 1000 + i * 10 };
        w.push(1, Tick(s), Tick(s), 0, &[i as u8; 3]).expect("push");
        log(&mut w, &clock);
    }
    let main = w.id();
    let snapshot = w.live().snapshot();
    let b = snapshot.backfill.as_ref().expect("a backfill run");
    let late = b.tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    let backfill = b.run;
    drop(w);
    reopen(root.path());
    for id in [main, backfill] {
        let state = common::run_state(root.path(), id);
        assert!(state.recovered && state.last_closed.is_some(), "{state:?}");
    }
    let r = RunAt::new(root.path(), backfill).open(ReadMode::Prefix).expect("open");
    assert!(r.events.damage().is_empty(), "{:?}", r.events.damage());
    assert_eq!(r.events.unsealed(track_id()), None, "every logged item is in a chunk");
    let got = sealed(&r);
    assert!(got.len() >= 30, "late items: {}", got.len());
    assert_eq!(got, late, "every late item, in order of start");
}

#[test]
fn a_recovered_run_puts_its_state_tracks_item_in_its_new_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = writer(root.path(), 44, logged_options(&clock, 2));
    let state = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        ..common::track(2, 1, "mode", "m", eventfull_core::EventsDef::INSTANTS)
    };
    w.add_events_track(&state).expect("state track");
    let mut newest = None;
    for i in 0..60i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8]).expect("push");
        if i % 7 == 0 {
            w.push(2, Tick(i * 3), Tick(i * 3), 0, &[i as u8, 7]).expect("put");
            newest = Some((i * 3, vec![i as u8, 7]));
        }
        log(&mut w, &clock);
    }
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    let pieces = common::project_pieces(root.path()).len();
    reopen(root.path());
    let id = eventfull_store::describe::track_def_id(&state);
    let r = at.open(ReadMode::Prefix).expect("open");
    assert_eq!(
        r.events
            .state_at(id, Tick(i64::MAX))
            .expect("the state reads")
            .and_then(common::whole)
            .map(|i| (i.start, i.payload)),
        newest
    );
    // the piece the recovery wrote the open items to reads the state alone
    let all = common::project_pieces(root.path());
    assert!(all.len() >= pieces, "{} pieces, {pieces} before", all.len());
    let last = all.last().expect("a piece").clone();
    let alone = common::from_bytes(vec![last], ReadMode::Prefix).expect("a piece");
    assert_eq!(
        alone
            .state_at(id, Tick(i64::MAX))
            .expect("the state reads")
            .and_then(common::whole)
            .map(|i| (i.start, i.payload)),
        newest
    );
}

#[test]
fn a_recovered_run_keeps_a_track_that_holds_no_data() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = writer(root.path(), 45, logged_options(&clock, 2));
    let empty = common::track(2, 1, "idle", "i", eventfull_core::EventsDef::INSTANTS);
    w.add_events_track(&empty).expect("track");
    for i in 0..40i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8]).expect("push");
        log(&mut w, &clock);
    }
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    reopen(root.path());
    let r = at.open(ReadMode::Prefix).expect("open");
    let id = eventfull_store::describe::track_def_id(&empty);
    assert!(r.manifest[&eventfull_core::ChainRef::Shared].contains(&id), "{:?}", r.manifest);
    assert_eq!(r.events.items(id, None).expect("present and empty").items, []);
}

/// The lock files under `dir`.
fn lock_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).expect("list") {
        let path = e.expect("entry").path();
        if path.is_dir() {
            out.extend(lock_files(&path));
        } else if path.extension().is_some_and(|e| e == "lock") {
            out.push(path);
        }
    }
    out.sort();
    out
}

/// The project file is locked by the kernel on its open file (ww_tape_fs): no lock file beside it, while it is
/// written, after a crash or after its close.
#[test]
fn a_project_has_no_lock_file() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = writer(root.path(), 47, logged_options(&clock, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    assert_eq!(lock_files(root.path()), [] as [std::path::PathBuf; 0], "while written");
    drop(w);
    assert_eq!(lock_files(root.path()), [] as [std::path::PathBuf; 0], "after a crash");
    reopen(root.path());
    assert_eq!(lock_files(root.path()), [] as [std::path::PathBuf; 0], "after a recovery");
}

/// A child forked while a writer lives and not exec'd holds no lock of the project file (ww_tape_fs gives it back in
/// the child): an open right after the writer is dropped recovers the run while the child lives.
#[cfg(unix)]
#[test]
fn a_child_forked_without_exec_holds_no_project_lock() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 46, options(8, 0));
    w.push(1, Tick(1), Tick(1), 0, b"x").expect("push");
    let id = w.id();
    let child = eventfull_testfork::HeldChild::fork();
    drop(w);
    reopen(root.path());
    drop(child);
    assert!(common::run_state(root.path(), id).recovered, "taken while the child lives");
}

/// A stopped writer's last chunk lost to a salvaging read, its live log after it: the log still holds the chunk's
/// items, so the count is whole and says nothing lost.
#[test]
fn a_lost_last_chunk_before_the_live_log_costs_no_item() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, want) = stopped(root.path(), 7, 100, logged_options(&clock, 1000), &clock);
    let r = at.open(ReadMode::Prefix).expect("open");
    let last = *r.events.chunks(track_id()).unwrap().last().expect("chunks");
    let (first, _) = r.events.unsealed(track_id()).expect("the live log holds items past the chunks");
    assert_eq!(first, last.first_item + last.count, "the log follows the last chunk");
    drop(r);
    let path = at.project();
    let mut bytes = std::fs::read(&path).expect("the file");
    bytes[(last.offset + 12) as usize] ^= 0x5a;
    std::fs::write(&path, &bytes).expect("hurt");
    let r = at.open(ReadMode::Salvage).expect("open");
    assert_eq!(
        r.events.chunks(track_id()).unwrap().last().map(|c| c.first_item + c.count),
        Some(last.first_item),
        "the chunk lost"
    );
    let reads = r.events.event_reads(track_id()).expect("reads");
    let all = eventfull_time::TickSpan::new(Tick(0), Tick((want.len() as u64).cast_signed() * 3)).expect("a span");
    let c = reads.count(all).expect("count");
    assert_eq!((c.items, c.lost, c.lost_at_ends.len(), c.tail_damage.len()), (want.len() as u64, 0, 0, 0), "{c:?}");
}

#[test]
fn a_stream_file_that_does_not_read_is_a_hole_of_its_run_not_a_failed_open() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = logged_options(&clock, 2);
    o.chunk_bytes = 4096;
    let mut w = writer(root.path(), 45, o);
    w.chain = eventfull_store::SeriesChain::Own;
    let volts = crate::series::voltage();
    let codec = eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32));
    w.add_series_track(&volts, Tick(crate::series::V_START), codec).expect("series");
    let values = crate::series::wave_i32(2_000, 3);
    let mut want = Vec::new();
    for (i, part) in values.chunks(1000).enumerate() {
        w.push_samples(10, part).expect("samples");
        let s = (i as u64).cast_signed() * 7;
        w.push(1, Tick(s), Tick(s), 0, b"ev").expect("push");
        log(&mut w, &clock);
    }
    want.extend(w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items);
    let at = RunAt::new(root.path(), w.id());
    drop(w);
    let files = common::project_path(root.path()).with_extension("files");
    for e in std::fs::read_dir(&files).expect("files dir") {
        let f = std::fs::OpenOptions::new().write(true).open(e.expect("entry").path()).expect("open");
        f.set_len(10).expect("truncate");
    }

    let p = ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic()).expect("the open goes on");
    let holes: Vec<_> = p.holes().iter().map(|h| h.run).collect();
    assert_eq!(holes, [at.id], "the stream file is the run's hole: {:?}", p.holes());
    p.close().expect("close");
    assert_recovered(&at, &want);
    let p = ProjectFile::open(&common::project_path(root.path()), ProjectOptions::deterministic()).expect("opened again");
    assert!(p.holes().is_empty(), "nothing left to recover: {:?}", p.holes());
    p.close().expect("close");
}

#[test]
fn a_crash_in_a_reopened_session_recovers_every_logged_item() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let (at, first) = stopped(root.path(), 7, 20, logged_options(&clock, 2), &clock);
    reopen(root.path());
    assert_recovered(&at, &first);
    let w = common::InProject::reopen(root.path(), at.id, logged_options(&clock, 2)).expect("reopen");
    {
        let number = w.track_number(track_id()).expect("track");
        let mut h = w.events(number).expect("handle");
        for i in 20..40i64 {
            h.push(Tick(i * 3), Tick(i * 3), 0, &[i as u8; 5]).expect("push");
            clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        }
    }
    w.tick().expect("tick");
    let want = w.live().snapshot().tracks[&track_id()].items(None, &crate::live::cache()).expect("items").items;
    drop(w);
    reopen(root.path());
    let state = common::run_state(root.path(), at.id);
    assert!(state.is_closed(), "the crashed session is closed by the recovery: {state:?}");
    let r = at.open(ReadMode::Prefix).expect("open");
    assert_eq!(r.events.unsealed(track_id()), None, "every logged item is in a chunk");
    assert_eq!(sealed(&r), want, "both sessions' items");
}

/// A writer killed after a track's definition and before its `TracksAdded` entry: the recovery names the track in an
/// entry, so a put over it is not refused, before and after a reopen that writes to it. A stream file of its own holds
/// its definition before the project file holds the entry; in the project file the mux writes the definition later.
#[test]
fn a_track_defined_before_a_kill_without_its_entry_is_named_by_the_recovery() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let clock = Arc::new(AtomicU64::new(0));
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let mut w = store_writer(&store, 70, logged_options(&clock, 0));
    for i in 0..8i64 {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8; 4]).expect("push");
        clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    let run = w.id();
    let added_at = std::fs::metadata(&path).expect("the file").len();
    let keys = common::track(2, 1, "keys", "k", eventfull_core::EventsDef::INSTANTS);
    let keys_id = eventfull_store::describe::track_def_id(&keys);
    let options = eventfull_store::EventsOptions { window: None, chain: eventfull_store::EventsChain::Own };
    w.add_events_track_with(&keys, options).expect("keys");
    // killed: nothing closed
    drop((w, store));

    let bytes = std::fs::read(&path).expect("the file");
    let streams = eventfull_store::layout::files_dir(&path);
    let mut cuts = 0;
    for end in boundaries(&bytes).into_iter().filter(|e| *e as u64 >= added_at) {
        let scratch = tempfile::tempdir().expect("scratch");
        let cut = common::project_path(scratch.path());
        std::fs::write(&cut, &bytes[..end]).expect("cut");
        if streams.exists() {
            copy_dir(&streams, &eventfull_store::layout::files_dir(&cut));
        }
        let state = ProjectFile::read_state(&cut).expect("state");
        let r = RunAt::new(scratch.path(), run).open(ReadMode::Prefix).expect("read");
        let defined = r
            .manifest
            .iter()
            .any(|(c, ts)| ts.contains(&keys_id) || *c == eventfull_core::ChainRef::Stream(keys_id));
        if !defined || state.runs[&run].tracks.contains(&keys_id) {
            continue;
        }
        cuts += 1;
        let store = Store::open(&cut, StoreOptions::deterministic()).expect("open and recover");
        assert!(store.project().state().runs[&run].tracks.contains(&keys_id), "at {end}: named");
        let both = [track_id(), keys_id];
        store.put(run, &both, None, eventfull_store::Aborted::Allow).expect("a put over both tracks");
        let mut w = store.reopen(run, crate::live::options(4, 0)).expect("reopen");
        let mut h = w.events(w.track_number(keys_id).expect("keys")).expect("keys' handle");
        h.push(Tick(100), Tick(100), 0, b"k").expect("push");
        drop(h);
        w.close(CloseAs::Closed).expect("close");
        store.put(run, &both, None, eventfull_store::Aborted::Allow).expect("a put after the reopen");
        store.close().expect("close the store");
    }
    assert!(cuts >= 1, "a cut between the definition and the entry");
}

/// Copy the files of directory `from` into a new directory `to`.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("dir");
    for e in std::fs::read_dir(from).expect("read dir") {
        let e = e.expect("entry");
        std::fs::copy(e.path(), to.join(e.file_name())).expect("copy");
    }
}
