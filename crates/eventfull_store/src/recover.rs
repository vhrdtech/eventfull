//! Recovery of a run whose writer stopped before the finish ([RunWriter::recover](crate::RunWriter::recover)).
//!
//! A writer holds its run's writer lock (`<run>/writer.lock`) while it lives; the operating system lets it go when
//! the process dies. Recovery takes the lock, so it never touches a run a writer, in any process, still writes.
//!
//! Each chain's unfinished last piece is reopened by ww_tape ([PieceChain::resume_on](ww_tape::PieceChain::resume_on)):
//! kept up to its last block a reader takes, what the writer added after it written again. Nothing a reader takes is
//! dropped: a piece whose bytes past that point are more than one block cut off by the end (or zeros) is refused
//! ([RunRefused::WouldDrop]), and a salvage read still reads it. The writer's describe state is read back from the
//! definitions and typed items in force at the end of each piece of the shared chain, looked up by the index; each
//! chain holds them again and puts what it uses, which writes nothing where the same lies close behind. The items the live log holds past each events track's last chunk are sealed into
//! chunks of a new piece, with summaries of their own; the resumed piece keeps the summaries it had. Every chain then
//! closes after a [Recovered](eventfull_core::FactKind::Recovered) fact: the open chunks of tracks the log did not hold
//! are lost.
//!
//! A track whose items the log holds and whose last chunk doesn't read has lost the newest values of its relations
//! that never decrease, which ww_tape checks a new chunk against (but for the range relation, whose newest value the
//! chunk's index entry states). Recovery refuses such a run ([Refused::RelationUnread]) before it writes anything,
//! unless the caller accepts a break ([Breaks::Accept]): the new chunk is then checked from its own first value and
//! marked as a break, where lookups by value start a new stretch. The store never accepts one by itself.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
#[cfg(not(unix))]
use std::fs::TryLockError;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{RunId, RunRecordOwned, StoreNote, TrackId};
use shrink_wrap::prelude::*;
use ww_tape::piece::ChainEnd;
use ww_tape::{ByteSource, DescribeOwned, TapeReader, TrackKindOwned};
use ww_tape_fs::{FileSource, FsError};

use crate::chain::Chain;
use crate::describe::{DescribeState, Scope, track_def_id};
use crate::error::{Refused, RunRefused, StoreError, fs_err, io};
use crate::events::EventTrack;
use crate::follow::RunFollower;
use crate::input::LINEAGE_TRACK;
use crate::layout::{RunDir, piece_files};
use crate::live::{ChunkList, TrackRules};
use crate::live::{LiveRun, PieceHome, PieceLoc};
use crate::livelog::LIVE_LOG_TRACK;
use crate::read::{ChainReader, ReadMode, RunReader, read_err};
use crate::relations::StoredValues;
use crate::series_writer::SeriesTrack;
use crate::sink::Sinks;
use crate::sources::PieceFiles;
use crate::verdicts::VerdictTable;
use crate::write::Parked;
use crate::write::{Core, EVENTS_CHAIN, Ending, RunClosed, RunOptions, Shared};
use ww_tape::series::SeriesStretch;

/// What a recovery does where a track's newest value of a relation that never decreases is in a chunk that doesn't
/// read, see the [module docs](self).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Breaks {
    /// Refuse the recovery: [Refused::RelationUnread].
    #[default]
    Refuse,
    /// Go on: the track's recovered chunk starts a new stretch of the relation, marked as a break.
    Accept,
}

/// The lock file a run's writer holds, in its folder. It is never removed: a removal while locked would let a second
/// writer lock a new file of the same name while a third still waits on the old one.
pub const WRITER_LOCK: &str = "writer.lock";
/// Tries to take a run's writer lock held by someone else before it is refused: a probe holds it a moment.
pub const WRITER_LOCK_TRIES_MAX: u32 = 8;
/// Pause between two tries to take a run's writer lock.
const WRITER_LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(1);

/// Bytes read at once when checking a piece's tail for zeros.
const TAIL_READ_BYTES: usize = 64 << 10;

/// A run's writer lock, held while a writer, a recovery or a straighten's removal of the run lives; let go when
/// dropped, or by the operating system when the process dies.
///
/// On unix it is a POSIX record lock (`fcntl` `F_SETLK`), which belongs to the process: a child forked at any moment
/// (an application spawning a process, a test harness running a test binary) doesn't hold it, so a writer dropped
/// while such a child has not yet exec'd lets the run go at once. A `flock` belongs to the open file description,
/// which the child shares until its exec closes it: a recovery right after the drop was refused as
/// [RunRefused::Writing]. A record lock doesn't keep two holders of one process apart, and closing any descriptor of
/// the file lets the process's lock go, so the locks this process holds are also kept in a table, by file, and the
/// file is never opened while it is listed there. The table holds one entry per lock held, removed when it is dropped:
/// as many as the process's live writers, recoveries and straightens.
///
/// Elsewhere (Windows) it is std's file lock (`LockFileEx`): there is no fork, and std opens files with handles a
/// child process doesn't inherit, so a child never holds it; two holders in one process exclude each other by their
/// handles.
#[derive(Debug)]
pub(crate) struct WriterLock {
    /// The locked file; closed before the table lets the file go
    file: Option<File>,
    #[cfg(unix)]
    key: (u64, u64),
}

/// The writer locks this process holds, by device and inode of the lock file.
#[cfg(unix)]
// spirit-level: allow(static-interior-mutability) a record lock belongs to the process, so its table does too
static HELD: std::sync::Mutex<BTreeSet<(u64, u64)>> = std::sync::Mutex::new(BTreeSet::new());

#[cfg(unix)]
fn held() -> std::sync::MutexGuard<'static, BTreeSet<(u64, u64)>> {
    // the table is only inserted into and removed from: a panic elsewhere leaves it whole
    HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(unix)]
impl Drop for WriterLock {
    fn drop(&mut self) {
        let mut held = held();
        // closed first: the lock goes with the descriptor, then the file may be opened again
        drop(self.file.take());
        held.remove(&self.key);
    }
}

/// Take the writer lock of the run in `dir`; refused while a writer holds it, in this process or another, after
/// [WRITER_LOCK_TRIES_MAX] tries: a probe ([writer_holds]) holds it only a moment.
pub(crate) fn writer_lock(dir: &RunDir) -> Result<WriterLock, StoreError> {
    let mut tries = 1;
    loop {
        match try_writer_lock(dir) {
            Err(StoreError::Runs(RunRefused::Writing { .. })) if tries < WRITER_LOCK_TRIES_MAX => {
                tries += 1;
                std::thread::sleep(WRITER_LOCK_RETRY);
            }
            taken => return taken,
        }
    }
}

/// One try of [writer_lock].
#[cfg(unix)]
fn try_writer_lock(dir: &RunDir) -> Result<WriterLock, StoreError> {
    use std::os::unix::fs::MetadataExt;
    let path = dir.path().join(WRITER_LOCK);
    let writing = || StoreError::Runs(RunRefused::Writing { run: dir.id() });
    let mut held = held();
    // held here: opening and closing the file again would let the process's lock go
    if let Ok(m) = std::fs::metadata(&path)
        && held.contains(&(m.dev(), m.ino()))
    {
        return Err(writing());
    }
    let file = File::options()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(io("opening the writer lock", &path))?;
    let m = file.metadata().map_err(io("reading the writer lock", &path))?;
    let key = (m.dev(), m.ino());
    match rustix::fs::fcntl_lock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => {}
        // the file was not listed, so closing it lets no lock of this process go
        Err(rustix::io::Errno::AGAIN | rustix::io::Errno::ACCESS) => return Err(writing()),
        Err(e) => return Err(io("locking the run", &path)(e.into())),
    }
    held.insert(key);
    Ok(WriterLock { file: Some(file), key })
}

/// One try of [writer_lock].
#[cfg(not(unix))]
fn try_writer_lock(dir: &RunDir) -> Result<WriterLock, StoreError> {
    let path = dir.path().join(WRITER_LOCK);
    let file = File::options()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(io("opening the writer lock", &path))?;
    match file.try_lock() {
        Ok(()) => Ok(WriterLock { file: Some(file) }),
        Err(TryLockError::WouldBlock) => Err(StoreError::Runs(RunRefused::Writing { run: dir.id() })),
        Err(TryLockError::Error(e)) => Err(io("locking the run", &path)(e)),
    }
}

/// Whether a writer, in this process or another, holds the run in `dir` now: a probe of its writer lock, taken and let
/// go at once when free (a writer that tries meanwhile tries again, [WRITER_LOCK_TRIES_MAX]). False for a run without
/// a lock file: no writer ever started there.
pub(crate) fn writer_holds(dir: &RunDir) -> Result<bool, StoreError> {
    if !dir.path().join(WRITER_LOCK).exists() {
        return Ok(false);
    }
    match try_writer_lock(dir) {
        Ok(_free) => Ok(false),
        Err(StoreError::Runs(RunRefused::Writing { .. })) => Ok(true),
        Err(e) => Err(e),
    }
}

/// Recover the run `id` under `root`, see the [module docs](self); `options` are the ones it was written with.
pub(crate) fn recover(sinks: &Sinks, root: &Path, id: RunId, options: &RunOptions, breaks: Breaks) -> Result<RunClosed, StoreError> {
    let dir = RunDir::new(root, id);
    if !dir.path().is_dir() {
        return Err(StoreError::Runs(RunRefused::NotFound { run: id }));
    }
    let lock = writer_lock(&dir)?;
    let series = dir.series_chains().map_err(io("listing the run folder", dir.path()))?;
    check_tail(id, &dir.events())?;
    for (_, path) in &series {
        check_tail(id, path)?;
    }
    let reader = RunReader::open(&dir, ReadMode::Prefix)?;
    if !reader.failed.is_empty() {
        return Err(StoreError::Runs(RunRefused::Unreadable { run: id }));
    }
    // checked before anything is written: a run cut inside its first describe set has no record to end it with
    let run = reader.events.described().run.clone();
    if run.is_none() && reader.events.end() == ChainEnd::Unclosed {
        return Err(StoreError::Runs(RunRefused::Unreadable { run: id }));
    }
    let unread = unread_relations(&reader.events);
    if let (Some((track, relation, _)), Breaks::Refuse) = (unread.first(), breaks) {
        return Err(StoreError::Refused(Refused::RelationUnread { track: *track, relation: *relation }));
    }
    let mut own = Vec::with_capacity(series.len());
    for (track, _) in &series {
        let def = reader
            .series
            .get(track)
            .and_then(|c| c.described().track_by_id(*track))
            .ok_or(StoreError::Runs(RunRefused::Unreadable { run: id }))?;
        let bytes = DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?;
        own.push((def.number.0, *track, bytes));
    }
    let records = run_records(&dir, &series)?;
    let describe =
        DescribeState::from_records(id, records.records.iter().map(Vec::as_slice), own.iter().map(|(n, _, b)| (*n, b.as_slice())))?;
    let mut options = options.clone();
    options.live_log = None;
    // the options a chain was written with name the run's producer
    let producer = match (&run, &reader.events.described().producer) {
        (Some(r), _) => r.producer.id.clone(),
        (None, Some(p)) => p.clone(),
        (None, None) => String::new(),
    };
    let mut events = Chain::resume(sinks, &dir.events(), (Scope::Events, &producer), (id, EVENTS_CHAIN), reader.events.end(), &options)?;
    if let Some(chain) = events.as_mut() {
        chain.named(records.events.iter().copied());
    }
    let mut owns = Vec::new();
    for (number, track, _) in &own {
        let end = reader.series.get(track).map_or(ChainEnd::Unclosed, ChainReader::end);
        if let Some(mut c) = Chain::resume(sinks, &dir.series(*track), (Scope::Series(*number), &producer), (id, track.0), end, &options)? {
            c.named(records.own.get(track).into_iter().flatten().copied());
            owns.push((*track, c));
        }
    }
    let how = Ending::Recovered;
    let facts = how.facts_of(&options);
    let (mut done, describe) = match (events, run) {
        (Some(chain), Some(run)) => {
            let shared = shared_chain(sinks, &dir, &reader.events, describe, chain, (options, run), (lock, None))?;
            accept_breaks(&shared, &unread)?;
            let done = shared.end(how).map_err(unread_refused)?;
            (done, Holder::Shared(shared))
        }
        (Some(_), None) => unreachable!("an unfinished shared chain without a run record was refused above"),
        (None, _) if owns.is_empty() => return Err(StoreError::Refused(Refused::Closed)),
        (None, _) => {
            let mut describe = describe;
            describe.add_facts()?;
            let done = RunClosed {
                id: dir.id(),
                dir: Some(dir),
                close: how.close(),
                events: Vec::new(),
                series: BTreeMap::new(),
                backfill: None,
                late_items: BTreeMap::new(),
                refused_late_items: BTreeMap::new(),
            };
            (done, Holder::Own(describe))
        }
    };
    for (track, mut chain) in owns {
        let finished = describe.with(|d| {
            chain.sync(d)?;
            chain.declare()?;
            crate::facts::write(&mut chain.out()?, &facts)?;
            chain.close(how.close())
        })?;
        done.series.insert(track, finished);
    }
    Ok(done)
}

/// Take the run in `dir`, which every chain ends at a close, again to write on, see the [module docs](self):
/// `options` are the new session's, `verdicts` the table its chunks' verdicts are kept in.
pub(crate) fn reopen(sinks: &Sinks, dir: &RunDir, options: RunOptions, verdicts: Arc<VerdictTable>) -> Result<Arc<Shared>, StoreError> {
    let id = dir.id();
    if !dir.path().is_dir() {
        return Err(StoreError::Runs(RunRefused::NotFound { run: id }));
    }
    let lock = writer_lock(dir)?;
    let series = dir.series_chains().map_err(io("listing the run folder", dir.path()))?;
    let reader = RunReader::open(dir, ReadMode::Prefix)?;
    if !reader.failed.is_empty() {
        return Err(StoreError::Runs(RunRefused::Unreadable { run: id }));
    }
    let ends = std::iter::once(&reader.events).chain(reader.series.values()).map(ChainReader::end);
    if ends.into_iter().any(|e| !matches!(e, ChainEnd::Closed { .. })) {
        return Err(StoreError::Runs(RunRefused::Unclosed { run: id }));
    }
    let d = reader.events.described();
    let run = d.run.clone().ok_or(StoreError::Runs(RunRefused::Unreadable { run: id }))?;
    let mut own = Vec::with_capacity(series.len());
    for (track, _) in &series {
        let def = reader
            .series
            .get(track)
            .and_then(|c| c.described().track_by_id(*track))
            .ok_or(StoreError::Runs(RunRefused::Unreadable { run: id }))?;
        let bytes = DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?;
        own.push((def.number.0, *track, bytes));
    }
    let records = run_records(dir, &series)?;
    let describe =
        DescribeState::from_records(id, records.records.iter().map(Vec::as_slice), own.iter().map(|(n, _, b)| (*n, b.as_slice())))?;
    let producer = run.producer.id.clone();
    let mut events = Chain::reopen(sinks, &dir.events(), (Scope::Events, &producer), (id, EVENTS_CHAIN), &options)?;
    events.named(records.events.iter().copied());
    let mut owns = BTreeMap::new();
    for (number, track, _) in &own {
        let mut chain = Chain::reopen(sinks, &dir.series(*track), (Scope::Series(*number), &producer), (id, track.0), &options)?;
        chain.named(records.own.get(track).into_iter().flatten().copied());
        owns.insert(*track, chain);
    }
    let shared = shared_chain(sinks, dir, &reader.events, describe, events, (options, run), (lock, Some(verdicts)))?;
    for (track, mut chain) in owns {
        let def = reader.series.get(&track).and_then(|c| c.described().track_by_id(track)).expect("listed above");
        // what is written now gets a piece of its own, as in the shared chain
        chain.cut_later();
        let last = reader.series.get(&track).map(|c| series_last(c, track)).transpose()?.flatten();
        let t = SeriesTrack::reopened(&shared, def, last, Some(chain))?;
        shared.park(def.number.0, Parked::Series(t));
    }
    Ok(shared)
}

/// Park every events track and every series in the shared chain of the run of `shared`, reopened from `d`, the
/// describe state its shared chain read: each events track at its next ordinal, the chunks in its files listed.
fn park_reopened(
    shared: &Arc<Shared>,
    dir: &RunDir,
    events: &ChainReader<PieceFiles>,
    verdicts: Arc<VerdictTable>,
) -> Result<(), StoreError> {
    let d = events.described();
    let mut follower = RunFollower::new_in(dir, crate::sources::default_open_files(), verdicts);
    follower.refresh()?;
    let unordered = shared.unordered;
    for def in d.tracks.values() {
        let number = def.number.0;
        if [LIVE_LOG_TRACK, LINEAGE_TRACK, crate::facts::FACT_TRACK].contains(&number) {
            continue;
        }
        let track = track_def_id(def);
        match def.kind {
            TrackKindOwned::Events(kind) => {
                let state = def.repeat.state().is_some();
                let sealed = follower
                    .sealed(track)
                    .cloned()
                    .unwrap_or_else(|| ChunkList::new(shared.live.verdicts().track(dir.id(), track)));
                let clock = d.clocks.get(&def.clock.0).map(eventfull_time::Clock::key);
                let window = shared.options.window;
                let rules = TrackRules { window, ordered: !unordered && !state, puts: state };
                let (next_item, final_last) = (sealed.items(), sealed.last_tick());
                let live = shared.live.add_track_sealed(def.clone(), kind, track, clock, rules, sealed);
                shared.park_events(EventTrack {
                    id: track.0,
                    number,
                    kind,
                    stored: StoredValues::of(def),
                    def: def.clone(),
                    next_item,
                    window,
                    final_last,
                    live,
                    backfill: None,
                    unordered,
                    state,
                });
            }
            // a series with a chain of its own is reopened with its chain
            TrackKindOwned::Series(_) if dir.series(track).is_dir() => {}
            TrackKindOwned::Series(_) => {
                let last = series_last(events, track)?;
                let t = SeriesTrack::reopened(shared, def, last, None)?;
                shared.park(number, Parked::Series(t));
            }
            TrackKindOwned::Unknown(_) => {}
        }
    }
    Ok(())
}

/// The last stretch of series `track`'s samples in `chain`: its grid and where it ends; None when it has no sample.
fn series_last(chain: &ChainReader<PieceFiles>, track: TrackId) -> Result<Option<SeriesStretch>, StoreError> {
    let (timeline, _) = chain.series_timeline(track)?;
    Ok(timeline.stretches().last().copied())
}

/// Per events track whose items the live log holds past a last chunk that doesn't read, each relation that never
/// decreases and doesn't feed the range index: (track number, relation, the first logged value), see the
/// [module docs](self).
fn unread_relations(events: &ChainReader<PieceFiles>) -> Vec<(u32, u16, u64)> {
    let mut out = Vec::new();
    for def in events.described().tracks.values() {
        let id = track_def_id(def);
        let stored = StoredValues::of(def);
        let (Some(last), Some((_, open))) = (events.chunks(id).last(), events.unsealed(id)) else {
            continue;
        };
        if stored.0.iter().all(|r| !r.monotone || r.range) || events.chunk_reads(last) {
            continue;
        }
        for (k, r) in stored.0.iter().enumerate() {
            if let (true, false, Some(from)) = (r.monotone, r.range, open.relations.get(k).and_then(|c| c.first())) {
                out.push((def.number.0, r.index, *from));
            }
        }
    }
    out
}

/// Accept a break of each relation of `unread` in the writer of `shared`: the track's next chunk is checked from its
/// first value.
fn accept_breaks(shared: &Shared, unread: &[(u32, u16, u64)]) -> Result<(), StoreError> {
    let mut guard = shared.core();
    let core: &mut Core = &mut guard;
    for (track, relation, from) in unread {
        core.before_chunk(shared, *track)?;
        let out = core.chain.out()?;
        out.w.accept_relation_break(out.defs, *track, *relation, *from)?;
    }
    Ok(())
}

/// ww_tape's refusal of a chunk whose track's newest relation value doesn't read as [Refused::RelationUnread].
fn unread_refused(e: StoreError) -> StoreError {
    match e {
        StoreError::Write(ww_tape::WriteError::Describe(ww_tape::DescribeError::RelationUnread { track, relation })) => {
            StoreError::Refused(Refused::RelationUnread { track, relation })
        }
        e => e,
    }
}

/// Where the describe state is once the shared chain ended: in its writer, or alone.
enum Holder {
    Shared(Arc<Shared>),
    Own(DescribeState),
}

impl Holder {
    fn with<T>(&self, f: impl FnOnce(&DescribeState) -> Result<T, StoreError>) -> Result<T, StoreError> {
        match self {
            Self::Shared(s) => f(&s.core().describe),
            Self::Own(d) => f(d),
        }
    }
}

/// The run's writer over the resumed shared chain `chain`, each events track the live log holds items of parked with
/// them open.
fn shared_chain(
    sinks: &Sinks,
    dir: &RunDir,
    events: &ChainReader<PieceFiles>,
    describe: DescribeState,
    chain: Chain,
    (options, run): (RunOptions, RunRecordOwned),
    (lock, verdicts): (WriterLock, Option<Arc<VerdictTable>>),
) -> Result<Arc<Shared>, StoreError> {
    let id = dir.id();
    let d = events.described();
    // a reopened run takes every track again; a recovered one only those the live log holds items of
    let reopen = verdicts.is_some();
    let mut open = Vec::new();
    for def in d.tracks.values() {
        if let TrackKindOwned::Events(kind) = def.kind
            && !reopen
            && let Some(o) = events.unsealed(track_def_id(def))
        {
            open.push((def.clone(), kind, o));
        }
    }
    let seq = chain.seq();
    let (clocks, maps) = if reopen {
        (d.clocks.values().cloned().collect(), d.maps.values().cloned().collect())
    } else {
        (Vec::new(), Vec::new())
    };
    let mut core = Core {
        describe,
        clocks,
        maps,
        chain,
        piece: Arc::new(PieceLoc {
            run: id,
            chain: EVENTS_CHAIN,
            home: PieceHome::Dir(dir.events()),
            seq,
        }),
        trees: BTreeMap::new(),
        series: BTreeMap::new(),
        ids: d.tracks.values().map(|t| track_def_id(t).0).collect::<BTreeSet<_>>(),
        own_chains: 0,
        // the newest record of each state events track: what a new piece puts again
        states: d
            .tracks
            .values()
            .filter(|t| matches!(t.kind, TrackKindOwned::Events(_)) && t.repeat.state().is_some())
            .filter_map(|t| events.records(t.number.0).last().map(|r| (t.number.0, r.clone())))
            .collect(),
        // a recovered run reopens no input: it keeps the lineage written before the crash
        inputs: Vec::new(),
        lineage: None,
        adding_lineage: false,
        targets: Vec::new(),
    };
    // the resumed piece's item trees and summaries are not read back: what is written now gets a piece of its own,
    // at once for the open items a recovery seals
    if !open.is_empty() {
        core.cut()?;
    } else if reopen {
        core.chain.cut_later();
    }
    // a backfill run's tracks take items in any order: its sealed chunks may overlap, and it writes no item tree
    let unordered = d.notes.iter().any(|n| matches!(n, StoreNote::Backfill { .. }));
    let shared = Arc::new(Shared::new(
        (dir.id(), Some(dir.clone())),
        *sinks,
        options,
        run,
        unordered,
        core,
        Some(lock),
        LiveRun::new(dir.id(), verdicts.clone().unwrap_or_default()),
    ));
    if let Some(verdicts) = verdicts {
        park_reopened(&shared, dir, events, verdicts)?;
    }
    for (def, kind, (first, items)) in open {
        let track = track_def_id(&def);
        let clock = d.clocks.get(&def.clock.0).map(eventfull_time::Clock::key);
        // the window is the writer's, never recorded: a recovered run's open items are sealed by its end alone
        let live =
            shared
                .live
                .add_track(def.clone(), kind, track, clock, crate::live::TrackRules { window: 0, ordered: false, puts: false });
        for (i, payload) in items.payloads().enumerate() {
            let (Some(&start), Some(&end), Some(&flags)) = (items.starts.get(i), items.ends.get(i), items.flags.get(i)) else {
                break;
            };
            let values: Vec<u64> = items.relations.iter().map(|c| *c.get(i).expect("a value per item")).collect();
            live.insert((start, end, flags, payload), &values, None)?;
        }
        shared.park_events(EventTrack {
            id: track.0,
            number: def.number.0,
            kind,
            stored: crate::relations::StoredValues::of(&def),
            def,
            next_item: first,
            window: 0,
            final_last: None,
            live,
            backfill: None,
            unordered,
            state: false,
        });
    }
    Ok(shared)
}

/// The definitions and typed items of every chain of the run in `dir`, each once: the shared chain's first, then each
/// series chain's, which hold what only their own tracks use (a clock no events track names is written there only).
/// With them, the tracks whose definitions each chain holds ([Chain::named]): the shared chain's, then by series.
fn run_records(dir: &RunDir, series: &[(TrackId, std::path::PathBuf)]) -> Result<RunRecords, StoreError> {
    let (mut out, mut seen) = (Vec::new(), BTreeSet::new());
    let events = describe_records_into(&dir.events(), &mut out, &mut seen)?;
    let mut own = BTreeMap::new();
    for (track, path) in series {
        own.insert(*track, describe_records_into(path, &mut out, &mut seen)?);
    }
    Ok(RunRecords { records: out, events, own })
}

/// What [run_records] read.
struct RunRecords {
    records: Vec<Vec<u8>>,
    /// The tracks whose definitions the shared chain holds
    events: BTreeSet<u32>,
    /// The same of each series chain
    own: BTreeMap<TrackId, BTreeSet<u32>>,
}

/// The definitions and typed items of the chain in `dir`, in chain order: those in force at the end of each of its
/// pieces, looked up by the index, which together hold everything its writer put. Added to `out` where not `seen`.
/// The tracks whose definitions it holds, those only declared ([eventfull_core::Declared]) left out.
fn describe_records_into(dir: &Path, out: &mut Vec<Vec<u8>>, seen: &mut BTreeSet<Vec<u8>>) -> Result<BTreeSet<u32>, StoreError> {
    let files = piece_files(dir).map_err(io("listing a chain folder", dir))?;
    let mut named = BTreeSet::new();
    for path in &files {
        let file = FileSource::open(path).map_err(fs_err)?;
        let t = TapeReader::open(&file).map_err(read_err)?;
        for piece in 0..t.pieces().len() {
            // damage is never an error: an older record of a slot stands for one that didn't read
            let at = t.definitions_at(piece, u64::MAX).map_err(read_err)?;
            for (slot, item) in at.items.into_iter().map(|(slot, s)| (slot, s.item)) {
                if let ww_tape::Slot::Track { number } = slot {
                    named.insert(number);
                }
                if seen.insert(item.clone()) {
                    out.push(item);
                }
            }
        }
    }
    Ok(named)
}

/// Refused when resuming the unfinished last piece of the chain in `dir` would drop bytes a reader might take: past
/// where the piece stops reading, anything but one block the end cut off, or zeros.
fn check_tail(run: RunId, dir: &Path) -> Result<(), StoreError> {
    if !dir.is_dir() {
        return Ok(());
    }
    let files = piece_files(dir).map_err(io("listing a chain folder", dir))?;
    let Some(path) = files.last().filter(|p| p.extension().is_some_and(|e| e == "partial")) else {
        return Ok(());
    };
    let file = FileSource::open(path).map_err(fs_err)?;
    let size = ByteSource::size(&file).map_err(fs_err)?;
    let t = TapeReader::open(&file).map_err(read_err)?;
    let (at, gaps) = match t.pieces().last() {
        Some(p) => (p.cut, !p.gaps.is_empty()),
        None => (Some(0), false),
    };
    let refused = || StoreError::Runs(RunRefused::WouldDrop { run, path: path.clone() });
    if gaps {
        return Err(refused());
    }
    let Some(at) = at else { return Ok(()) };
    let rest = size.saturating_sub(at);
    let mut header = [0u8; ww_tape::HEADER_LEN];
    if rest < header.len() as u64 {
        return Ok(());
    }
    file.read_at(at, &mut header).map_err(fs_err)?;
    if ww_tape::block_len(&header).is_ok_and(|len| at.saturating_add(len as u64) > size) {
        return Ok(());
    }
    if zeros(&file, at, size).map_err(fs_err)? {
        return Ok(());
    }
    Err(refused())
}

/// Whether bytes `from..to` of `file` are all zero.
fn zeros(file: &FileSource, from: u64, to: u64) -> Result<bool, FsError> {
    let mut buf = vec![0u8; TAIL_READ_BYTES];
    let mut at = from;
    while at < to {
        let n = usize::try_from(to - at).unwrap_or(usize::MAX).min(buf.len());
        let chunk = buf.get_mut(..n).expect("n is at most the buffer's length");
        ByteSource::read_at(file, at, chunk)?;
        if chunk.iter().any(|b| *b != 0) {
            return Ok(false);
        }
        at += n as u64;
    }
    Ok(true)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A child forked while the writer lock is held keeps copies of its descriptor until it execs: the lock is the
    /// process's, so it goes when its holder drops it, and is taken again at once (P2555#18nov-2253). Held, it is
    /// refused in this process too, and a refusal leaves it held.
    #[test]
    fn the_writer_lock_goes_with_its_holder_not_with_the_descriptors_of_a_forked_child() {
        let root = tempfile::tempdir().expect("scratch");
        let dir = RunDir::new(root.path(), RunId { record: [7; 16], nonce: 0 });
        std::fs::create_dir(dir.path()).expect("run folder");
        let lock = writer_lock(&dir).expect("taken");
        for _ in 0..2 {
            assert!(
                matches!(writer_lock(&dir), Err(StoreError::Runs(RunRefused::Writing { .. }))),
                "held in this process"
            );
        }
        let child = eventfull_testfork::HeldChild::fork();
        drop(lock);
        let again = writer_lock(&dir);
        drop(child);
        let again = again.expect("taken again while the child holds the old descriptor");
        drop(again);
        writer_lock(&dir).expect("and again");
    }
}
