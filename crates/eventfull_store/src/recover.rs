//! Recovery of a run whose writer stopped before the finish ([RunWriter::recover](crate::RunWriter::recover)).
//!
//! A writer holds its run's writer lock (`<run>/writer.lock`) while it lives; the operating system lets it go when
//! the process dies. Recovery takes the lock, so it never touches a run a writer, in any process, still writes.
//!
//! Each chain's unfinished last piece is reopened by ww_tape ([PieceChain::resume_on](ww_tape::PieceChain::resume_on)):
//! kept up to its last block a reader takes, what the writer added after it written again. Nothing a reader takes is
//! dropped: a piece whose bytes past that point are more than one block cut off by the end (or zeros) is refused
//! ([RunRefused::WouldDrop]), and a salvage read still reads it. The writer's describe state is read back from the
//! shared chain's describe records. The items the live log holds past each events track's last chunk are sealed into
//! chunks of a new piece, with summaries of their own; the resumed piece keeps the summaries it had. Every chain then
//! ends aborted, [RECOVERED_REASON] in its describe records: the open chunks of tracks the log did not hold are lost.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, TryLockError};
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{RunId, RunRecordOwned, StoreNote, TrackId};
use shrink_wrap::prelude::*;
use ww_tape::{ByteSource, DescribeOwned, FinishState, TapeReader, TrackKindOwned};

use crate::chain::Chain;
use crate::describe::{DescribeState, Scope, track_def_id};
use crate::error::{Refused, RunRefused, StoreError, io};
use crate::events::{EventTrack, event_record};
use crate::layout::{RunDir, piece_files};
use crate::live::PieceLoc;
use crate::read::{ChainReader, ReadMode, RunReader, read_err};
use crate::sink::Sinks;
use crate::sources::PieceFiles;
use crate::write::{Core, EVENTS_CHAIN, RunFinished, RunOptions, Shared, StickyRecord};

/// The abort reason of a recovered run.
pub const RECOVERED_REASON: &str = "the writer stopped before the finish; recovered";

/// The lock file a run's writer holds, in its folder.
pub const WRITER_LOCK: &str = "writer.lock";

/// Bytes read at once when checking a piece's tail for zeros.
const TAIL_READ_BYTES: usize = 64 << 10;

/// Take the writer lock of the run in `dir`; refused while a writer holds it.
pub(crate) fn writer_lock(dir: &RunDir) -> Result<File, StoreError> {
    let path = dir.path().join(WRITER_LOCK);
    let file = File::options()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(io("opening the writer lock", &path))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(StoreError::Runs(RunRefused::Writing { run: dir.id() })),
        Err(TryLockError::Error(e)) => Err(io("locking the run", &path)(e)),
    }
}

/// Remove the writer lock of the run in `dir`, which ended: a recovery taking it after finds every chain ended.
pub(crate) fn remove_writer_lock(dir: &RunDir) -> Result<(), StoreError> {
    let path = dir.path().join(WRITER_LOCK);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io("removing the writer lock", &path)(e)),
        _ => Ok(()),
    }
}

/// Recover the run `id` under `root`, see the [module docs](self); `options` are the ones it was written with.
pub(crate) fn recover(sinks: &Sinks, root: &Path, id: RunId, options: &RunOptions) -> Result<RunFinished, StoreError> {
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
    if run.is_none() && reader.events.finish_state().is_none() {
        return Err(StoreError::Runs(RunRefused::Unreadable { run: id }));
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
    let records = describe_records(&dir.events())?;
    let describe = DescribeState::from_records(id, records.iter().map(Vec::as_slice), own.iter().map(|(n, _, b)| (*n, b.as_slice())))?;
    let mut options = options.clone();
    options.live_log = None;
    let seen = describe.len();
    let events = Chain::resume(sinks, &dir.events(), Scope::Events, id, EVENTS_CHAIN, &options, seen)?;
    let mut owns = Vec::new();
    for (number, track, _) in &own {
        if let Some(c) = Chain::resume(sinks, &dir.series(*track), Scope::Series(*number), id, track.0, &options, seen)? {
            owns.push((*track, c));
        }
    }
    let state = FinishState::Aborted;
    let (mut done, describe) = match (events, run) {
        (Some(chain), Some(run)) => {
            let shared = shared_chain(sinks, &dir, &reader.events, describe, chain, (options, run), lock)?;
            let done = shared.end(state, Some(RECOVERED_REASON))?;
            (done, Holder::Shared(shared))
        }
        (Some(_), None) => unreachable!("an unfinished shared chain without a run record was refused above"),
        (None, _) if owns.is_empty() => return Err(StoreError::Refused(Refused::Ended)),
        (None, _) => {
            let mut describe = describe;
            describe.add_abort(RECOVERED_REASON)?;
            let done = RunFinished {
                dir,
                state,
                events: Vec::new(),
                series: BTreeMap::new(),
                backfill: None,
            };
            (done, Holder::Own(describe))
        }
    };
    for (track, mut chain) in owns {
        let finished = describe.with(|d| {
            chain.flush_describe(d, &[])?;
            chain.finish(state)
        })?;
        done.series.insert(track, finished);
    }
    remove_writer_lock(&done.dir)?;
    Ok(done)
}

/// Where the describe state is once the shared chain ended: in its writer, or alone.
enum Holder {
    Shared(Arc<Shared>),
    Own(DescribeState),
}

impl Holder {
    fn with<T>(&self, f: impl FnOnce(&DescribeState) -> Result<T, StoreError>) -> Result<T, StoreError> {
        match self {
            Holder::Shared(s) => f(&s.core().describe),
            Holder::Own(d) => f(d),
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
    lock: File,
) -> Result<Arc<Shared>, StoreError> {
    let id = dir.id();
    let d = events.described();
    let mut sticky = BTreeMap::new();
    let mut open = Vec::new();
    for def in d.tracks.values() {
        let track = track_def_id(def);
        let number = def.number.0;
        if let TrackKindOwned::Events(kind) = def.kind {
            if def.sticky
                && let Some(r) = newest_item(events, track)?
            {
                let item = event_record(kind, r.start, r.end, r.flags, &r.payload)?;
                sticky.insert(number, StickyRecord { clock: def.clock.0, at: r.start, item });
            }
            if let Some(o) = events.unsealed(track) {
                open.push((def.clone(), kind, o));
            }
        } else if def.sticky {
            // a series' newest segment: a record after the set, else the set's sticky record
            let newest = events.records(number).last().map(|(at, item)| (*at, item.clone()));
            if let Some((at, item)) = newest.or_else(|| d.sticky.get(&number).cloned()) {
                sticky.insert(number, StickyRecord { clock: def.clock.0, at, item });
            }
        }
    }
    let seq = chain.seq();
    let mut core = Core {
        describe,
        clocks: Vec::new(),
        maps: Vec::new(),
        chain,
        piece: Arc::new(PieceLoc { run: id, chain: EVENTS_CHAIN, dir: dir.events(), seq }),
        trees: BTreeMap::new(),
        sticky,
        series: BTreeMap::new(),
        ids: d.tracks.values().map(|t| track_def_id(t).0).collect::<BTreeSet<_>>(),
        own_chains: 0,
    };
    if !open.is_empty() {
        // the resumed piece's item trees are not read back: the sealed items get a piece with trees of its own
        core.cut()?;
    }
    // a backfill run's tracks take items in any order: its sealed chunks may overlap, and it writes no item tree
    let unordered = d.notes.iter().any(|n| matches!(n, StoreNote::Backfill { .. }));
    let shared = Arc::new(Shared::new(dir.clone(), *sinks, options, run, unordered, core, Some(lock)));
    for (def, kind, (first, items)) in open {
        let track = track_def_id(&def);
        let clock = d.clocks.get(&def.clock.0).map(eventfull_time::Clock::key);
        let live = shared.live.add_track(def.clone(), kind, track, clock);
        for (i, payload) in items.payloads().enumerate() {
            let (Some(&start), Some(&end), Some(&flags)) = (items.starts.get(i), items.ends.get(i), items.flags.get(i)) else {
                break;
            };
            live.insert((start, end, flags, payload), None)?;
        }
        shared.park_events(EventTrack {
            id: track.0,
            number: def.number.0,
            clock: def.clock.0,
            kind,
            sticky: def.sticky,
            def,
            next_item: first,
            sealed_last: None,
            live,
            backfill: None,
            unordered,
        });
    }
    Ok(shared)
}

/// The newest sealed item of events track `track`, by the writer's rule: the latest start, the later item of equal
/// ones. The last item of the chunk whose last start is latest; a backfill run's last chunk may start earlier.
fn newest_item(events: &ChainReader<PieceFiles>, track: TrackId) -> Result<Option<crate::EventItem>, StoreError> {
    let Some(last) = events.chunks(track).iter().max_by_key(|c| (c.last_tick, c.first_item)) else {
        return Ok(None);
    };
    // a chunk that doesn't read gives none, as no chunk would
    Ok(events
        .chunk_columns(last, 0, None, &|_| true)?
        .ok()
        .and_then(|c| c.len().checked_sub(1).map(|i| c.item(i))))
}

/// The describe records of the chain in `dir`, each once: of its newest piece whose describe set reads whole and
/// every piece after it, which together hold everything its writer described.
fn describe_records(dir: &Path) -> Result<Vec<Vec<u8>>, StoreError> {
    let files = piece_files(dir).map_err(io("listing a chain folder", dir))?;
    let mut from = 0;
    for (i, path) in files.iter().enumerate().rev() {
        let file = File::open(path).map_err(io("opening a piece", path))?;
        let t = TapeReader::open(&file).map_err(read_err)?;
        let whole = match t.pieces().len().checked_sub(1) {
            Some(last) => t.describe_set(last).is_ok_and(|s| s.base.is_some()),
            None => false,
        };
        if whole {
            from = i;
            break;
        }
    }
    let (mut out, mut seen) = (Vec::new(), BTreeSet::new());
    let (mut buf, mut decoded) = (Vec::new(), Vec::new());
    for path in files.get(from..).unwrap_or_default() {
        let file = File::open(path).map_err(io("opening a piece", path))?;
        let t = TapeReader::open(&file).map_err(read_err)?;
        for piece in 0..t.pieces().len() {
            let entries = t.track_entries(piece, u64::from(ww_tape::DESCRIBE_TRACK)).map_err(read_err)?;
            for e in entries.iter().filter(|e| e.kind == ww_tape::BlockKind::Describe) {
                // a damaged block: its records are in a copy, or were never taken by a reader either
                let Ok(block) = t.read_block(piece, e, &mut buf) else { continue };
                let Ok(block) = block.decode(&mut decoded) else { continue };
                for r in block.records() {
                    let r = r.map_err(StoreError::Block)?;
                    if r.track == ww_tape::DESCRIBE_TRACK && r.at.is_none() && seen.insert(r.item.to_vec()) {
                        out.push(r.item.to_vec());
                    }
                }
            }
        }
    }
    Ok(out)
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
    let file = File::open(path).map_err(io("opening a piece", path))?;
    let size = ByteSource::size(&file).map_err(io("reading a piece's length", path))?;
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
    file.read_at(at, &mut header).map_err(io("reading a piece", path))?;
    if ww_tape::block_len(&header).is_ok_and(|len| at.saturating_add(len as u64) > size) {
        return Ok(());
    }
    if zeros(&file, at, size).map_err(io("reading a piece", path))? {
        return Ok(());
    }
    Err(refused())
}

/// Whether bytes `from..to` of `file` are all zero.
fn zeros(file: &File, from: u64, to: u64) -> std::io::Result<bool> {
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
