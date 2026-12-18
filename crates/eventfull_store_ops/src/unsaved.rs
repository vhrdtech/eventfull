//! Unsaved runs (CORE-188) as data: pushes, bounds changed while written, saves, discards and reads ([UnsavedOp]),
//! checked by [check_unsaved] on a file store against the same runs written saved from the start into a second one.
//!
//! What it holds whatever the operations:
//! - a run's held bytes stay within its bound plus one piece and a chunk; every unsaved run's together within the
//!   total plus that much per run;
//! - what a bound dropped is counted exactly: each track reads a contiguous stretch of the items pushed, its newest,
//!   and the items before it are those [UnsavedHeld::tracks](eventfull_store::UnsavedHeld::tracks) counts;
//! - a read gives an item as pushed or an evicted hole, never another item;
//! - a save keeps what was held then and everything after: reopened, the project reads the saved run as the
//!   reference store reads the same run less the items dropped before the save; a run not saved leaves nothing.

#![expect(clippy::indexing_slicing, reason = "a run's and a track's place in lists this check made itself")]

use eventfull_core::{RunId, TrackId};
use eventfull_store::{CloseAs, EventsWriter, HoleWhy, MEMORY_BYTES_MIN, MEMORY_CHUNK_BYTES_MAX, MEMORY_PIECE_BYTES_MAX, Storage};
use eventfull_store::{Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::Tick;

use crate::drive::{host, options, record, track_def};

/// Most unsaved runs a sequence begins.
pub const UNSAVED_RUNS_MAX: usize = 3;

/// Events tracks of each unsaved run.
pub const UNSAVED_TRACKS: usize = 2;

/// Most items one [UnsavedOp::Push] pushes.
pub const PUSH_ITEMS_MAX: u8 = 64;

/// Most operations [decode_unsaved] makes from one input.
pub const UNSAVED_OPS_MAX: usize = 64;

/// The bound every unsaved run shares at the start: 6 MiB.
const TOTAL_BYTES_START: u64 = 6 * MEMORY_BYTES_MIN;

/// One operation on a store's unsaved runs.
///
/// Runs and tracks are named by their place among those begun, modulo their count; an operation that doesn't apply
/// (a push to a closed run, a save of a saved one) is skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnsavedOp {
    /// Begin an unsaved run bounded by 1 to 4 MiB, with [UNSAVED_TRACKS] events tracks, at most [UNSAVED_RUNS_MAX].
    Begin { mib: u8 },
    /// Push 1 to [PUSH_ITEMS_MAX] items, each after the track's last, of 4 to 4,084 bytes.
    Push { run: u8, track: u8, count: u8, size: u8 },
    /// Seal every open chunk of a run being written.
    Seal { run: u8 },
    /// Set a run's bound to 1 to 6 MiB, while written or not.
    SetMax { run: u8, mib: u8 },
    /// Set the bound every unsaved run shares to 1 to 8 MiB.
    SetTotal { mib: u8 },
    /// Save a run.
    Save { run: u8 },
    /// Discard a run, its writer ended first.
    Discard { run: u8 },
    /// Close a run being written.
    Close { run: u8 },
    /// Read every run and check the bounds.
    Read,
}

/// Operations from `bytes`, at most [UNSAVED_OPS_MAX]: a tag byte, then the operation's fields, missing bytes read as 0.
pub fn decode_unsaved(bytes: &[u8]) -> Vec<UnsavedOp> {
    let mut r = crate::ops::Bytes(bytes);
    let mut ops = Vec::new();
    while !r.0.is_empty() && ops.len() < UNSAVED_OPS_MAX {
        let op = match r.byte() % 9 {
            0 => UnsavedOp::Begin { mib: r.byte() },
            1 => UnsavedOp::Push { run: r.byte(), track: r.byte(), count: r.byte(), size: r.byte() },
            2 => UnsavedOp::Seal { run: r.byte() },
            3 => UnsavedOp::SetMax { run: r.byte(), mib: r.byte() },
            4 => UnsavedOp::SetTotal { mib: r.byte() },
            5 => UnsavedOp::Save { run: r.byte() },
            6 => UnsavedOp::Discard { run: r.byte() },
            7 => UnsavedOp::Close { run: r.byte() },
            _ => UnsavedOp::Read,
        };
        ops.push(op);
    }
    ops
}

/// The bytes [decode_unsaved] makes `ops` from: a fuzz seed of a sequence written by hand.
pub fn encode_unsaved(ops: &[UnsavedOp]) -> Vec<u8> {
    let mut out = Vec::new();
    for op in ops {
        match *op {
            UnsavedOp::Begin { mib } => out.extend([0, mib]),
            UnsavedOp::Push { run, track, count, size } => out.extend([1, run, track, count, size]),
            UnsavedOp::Seal { run } => out.extend([2, run]),
            UnsavedOp::SetMax { run, mib } => out.extend([3, run, mib]),
            UnsavedOp::SetTotal { mib } => out.extend([4, mib]),
            UnsavedOp::Save { run } => out.extend([5, run]),
            UnsavedOp::Discard { run } => out.extend([6, run]),
            UnsavedOp::Close { run } => out.extend([7, run]),
            UnsavedOp::Read => out.push(8),
        }
    }
    out
}

/// Where a store's unsaved runs differ from what the operations say, or a call refused that should not be.
#[derive(Debug)]
pub enum UnsavedMismatch {
    /// No scratch folder.
    Scratch(std::io::Error),
    /// A call refused.
    Refused { at: String, error: Box<StoreError> },
    /// What a read or a bound gave.
    Differs {
        at: &'static str,
        run: usize,
        track: usize,
        why: String,
    },
}

/// What a check saw: that its operations reached what it checks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UnsavedSeen {
    /// Items read as dropped by a bound, most at any read
    pub dropped: u64,
    /// Items the saved runs had lost before their save
    pub saved_dropped: u64,
    /// Runs saved, discarded
    pub saved: usize,
    pub discarded: usize,
}

/// One unsaved run as the check writes it, and its twin in the reference store.
struct URun {
    id: RunId,
    writer: Option<StoreWriter>,
    twin_writer: Option<StoreWriter>,
    /// Each track's id, handle and twin's handle
    tracks: Vec<(TrackId, Option<EventsWriter>, Option<EventsWriter>)>,
    /// Each track's items pushed: their sizes, the n-th item numbered n
    pushed: Vec<Vec<u16>>,
    /// The piece bytes of its memory project, fixed at begin by its first bound
    piece_bytes: u64,
    bytes_max: u64,
    /// Per track, what its bounds had dropped when it was saved
    saved: Option<Vec<u64>>,
    discarded: bool,
}

impl URun {
    fn writing(&self) -> bool {
        self.writer.is_some()
    }

    fn open(&self) -> bool {
        self.saved.is_none() && !self.discarded
    }

    /// What one piece of it may hold past its bound: the piece written, and a chunk past its cut.
    fn slack(&self) -> u64 {
        self.piece_bytes + MEMORY_CHUNK_BYTES_MAX
    }
}

/// The checked store, the reference store and the runs they write.
struct Check {
    dir: tempfile::TempDir,
    store: Store,
    reference: Store,
    runs: Vec<URun>,
    total_max: u64,
    /// Most items read as dropped
    dropped: u64,
}

/// The payload of item `n` of track `track` of run `run`, of `size` bytes: its numbers, then filler that doesn't
/// compress, so chunks hold about what is pushed.
pub(crate) fn payload(run: usize, track: usize, n: usize, size: u16) -> Vec<u8> {
    let mut p = u32::try_from(n).expect("few items").to_le_bytes().to_vec();
    p.extend([u8::try_from(run).expect("few runs"), u8::try_from(track).expect("few tracks")]);
    // xorshift64 from the item's numbers
    let mut x = (u64::try_from(n).expect("few items") << 16 | u64::try_from(run * 8 + track).expect("few")) ^ 0x9e37_79b9_7f4a_7c15;
    while p.len() < usize::from(size) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        p.extend(x.to_le_bytes());
    }
    p.truncate(usize::from(size));
    p
}

/// Item `n`'s start: ten ticks apart, so every item comes after the track's last.
pub(crate) fn start(n: usize) -> i64 {
    i64::try_from(n).expect("few items") * 10
}

/// A store of `path`: one whose unsaved runs share [TOTAL_BYTES_START].
fn open(path: &std::path::Path) -> Result<Store, UnsavedMismatch> {
    let options = StoreOptions {
        unsaved_bytes_max: TOTAL_BYTES_START,
        ..StoreOptions::deterministic()
    };
    Store::open(path, options).map_err(|e| refused("open", e))
}

fn refused(at: impl Into<String>, error: StoreError) -> UnsavedMismatch {
    UnsavedMismatch::Refused { at: at.into(), error: Box::new(error) }
}

/// Apply `ops` to unsaved runs of a file store and to the same runs, saved, of a reference store.
///
/// Reads are checked at each [UnsavedOp::Read] and at the end, then the project reopened and its saved runs read
/// against the reference.
pub fn check_unsaved(ops: &[UnsavedOp]) -> Result<UnsavedSeen, UnsavedMismatch> {
    let dir = tempfile::tempdir().map_err(UnsavedMismatch::Scratch)?;
    let store = open(&dir.path().join("p.wwt"))?;
    let reference = open(&dir.path().join("reference.wwt"))?;
    let mut c = Check {
        dir,
        store,
        reference,
        runs: Vec::new(),
        total_max: TOTAL_BYTES_START,
        dropped: 0,
    };
    for op in ops {
        c.apply(op)?;
    }
    c.read()?;
    c.finish()
}

impl Check {
    /// The run `run` names, when any was begun.
    fn run_at(&self, run: u8) -> Option<usize> {
        (!self.runs.is_empty()).then(|| usize::from(run) % self.runs.len())
    }

    fn apply(&mut self, op: &UnsavedOp) -> Result<(), UnsavedMismatch> {
        let at = |what: &str| format!("{what} of {op:?}");
        match *op {
            UnsavedOp::Begin { mib } => {
                if self.runs.len() < UNSAVED_RUNS_MAX {
                    self.begin(u64::from(mib % 4 + 1) * MEMORY_BYTES_MIN).map_err(|e| refused(at("begin"), e))?;
                }
            }
            UnsavedOp::Push { run, track, count, size } => {
                if let Some(run) = self.run_at(run).filter(|r| self.runs[*r].writing()) {
                    let track = usize::from(track) % UNSAVED_TRACKS;
                    let size = 4 + u16::from(size) * 16;
                    self.push(run, track, count % PUSH_ITEMS_MAX + 1, size).map_err(|e| refused(at("push"), e))?;
                }
            }
            UnsavedOp::Seal { run } => {
                if let Some(r) = self.run_at(run).and_then(|r| self.runs.get(r)) {
                    for w in r.writer.iter().chain(&r.twin_writer) {
                        w.seal_all().map_err(|e| refused(at("seal"), e))?;
                    }
                }
            }
            UnsavedOp::SetMax { run, mib } => {
                if let Some(r) = self.run_at(run).and_then(|r| self.runs.get_mut(r)).filter(|r| r.open()) {
                    let bytes_max = u64::from(mib % 6 + 1) * MEMORY_BYTES_MIN;
                    self.store.set_unsaved_bytes_max(r.id, bytes_max).map_err(|e| refused(at("bound"), e))?;
                    r.bytes_max = bytes_max;
                }
            }
            UnsavedOp::SetTotal { mib } => {
                self.total_max = u64::from(mib % 8 + 1) * MEMORY_BYTES_MIN;
                self.store.set_unsaved_total_bytes_max(self.total_max).map_err(|e| refused(at("total"), e))?;
            }
            UnsavedOp::Save { run } => {
                if let Some(run) = self.run_at(run).filter(|r| self.runs[*r].open()) {
                    self.save(run).map_err(|e| refused(at("save"), e))?;
                }
            }
            UnsavedOp::Discard { run } => {
                if let Some(run) = self.run_at(run).filter(|r| self.runs[*r].open()) {
                    self.discard(run).map_err(|e| refused(at("discard"), e))?;
                }
            }
            UnsavedOp::Close { run } => {
                if let Some(run) = self.run_at(run) {
                    self.close(run).map_err(|e| refused(at("close"), e))?;
                }
            }
            UnsavedOp::Read => self.read()?,
        }
        Ok(())
    }

    fn begin(&mut self, bytes_max: u64) -> Result<(), StoreError> {
        let n = self.runs.len();
        let mut w = self
            .store
            .begin_run(&record(n), eventfull_store::RunOptions { storage: Storage::Unsaved { bytes_max }, ..options() })?;
        let mut twin = self.reference.begin_run(&record(n), options())?;
        let mut tracks = Vec::new();
        for track in 0..UNSAVED_TRACKS {
            let mut handles = [None, None];
            let mut id = None;
            for (h, (s, w)) in handles.iter_mut().zip([(&self.store, &mut w), (&self.reference, &mut twin)]) {
                let clock = match w.clock_number(&host()) {
                    Some(c) => c,
                    None => w.add_clock(&host())?,
                };
                let def = track_def(n, track, (w.next_track_number()?, clock), false);
                *h = Some(w.add_events_track(&def)?);
                let track_id = eventfull_store::describe::track_def_id(&def);
                s.put(w.id(), &[track_id], None, eventfull_store::Aborted::Allow)?;
                id = Some(track_id);
            }
            let [h, twin_h] = handles;
            tracks.push((id.expect("a track added"), h, twin_h));
        }
        self.runs.push(URun {
            id: w.id(),
            writer: Some(w),
            twin_writer: Some(twin),
            tracks,
            pushed: vec![Vec::new(); UNSAVED_TRACKS],
            piece_bytes: (bytes_max / 8).min(MEMORY_PIECE_BYTES_MAX),
            bytes_max,
            saved: None,
            discarded: false,
        });
        Ok(())
    }

    fn push(&mut self, run: usize, track: usize, count: u8, size: u16) -> Result<(), StoreError> {
        let r = &mut self.runs[run];
        let (_, h, twin) = &mut r.tracks[track];
        let pushed = &mut r.pushed[track];
        for _ in 0..count {
            let n = pushed.len();
            let p = payload(run, track, n, size);
            for h in [&mut *h, &mut *twin] {
                h.as_mut().expect("a run written has its handles").push(Tick(start(n)), Tick(start(n)), 0, &p)?;
            }
            pushed.push(size);
        }
        Ok(())
    }

    fn save(&mut self, run: usize) -> Result<(), StoreError> {
        let r = &mut self.runs[run];
        let held = self.store.unsaved_held(r.id)?;
        let dropped = r.tracks.iter().map(|(id, ..)| held.tracks.get(id).map_or(0, |d| d.items)).collect();
        self.store.save_run(r.id)?;
        r.saved = Some(dropped);
        Ok(())
    }

    fn discard(&mut self, run: usize) -> Result<(), StoreError> {
        let r = &mut self.runs[run];
        for (_, h, _) in &mut r.tracks {
            *h = None;
        }
        match r.writer.take() {
            Some(w) => w.discard()?,
            None => self.store.discard_run(r.id)?,
        }
        r.discarded = true;
        Ok(())
    }

    fn close(&mut self, run: usize) -> Result<(), StoreError> {
        let r = &mut self.runs[run];
        for (_, h, twin) in &mut r.tracks {
            *h = None;
            *twin = None;
        }
        for mut w in [r.writer.take(), r.twin_writer.take()].into_iter().flatten() {
            w.close(CloseAs::Closed)?;
        }
        Ok(())
    }

    /// Every run's tracks read and its bounds checked.
    fn read(&mut self) -> Result<(), UnsavedMismatch> {
        let timeline = self.store.timeline().map_err(|e| refused("timeline", e))?;
        let reference = self.reference.timeline().map_err(|e| refused("reference timeline", e))?;
        let (mut total, mut slack, mut dropped_all) = (0, 0, 0);
        for (run, r) in self.runs.iter().enumerate() {
            let differs = |track, why: String| UnsavedMismatch::Differs { at: "read", run, track, why };
            let held = if r.open() {
                let held = self.store.unsaved_held(r.id).map_err(|e| refused("held", e))?;
                if held.bytes > r.bytes_max + r.slack() {
                    return Err(differs(0, format!("holds {} bytes past {} and a piece: {held:?}", held.bytes, r.bytes_max)));
                }
                total += held.bytes;
                slack += r.slack();
                Some(held)
            } else {
                None
            };
            for (track, (id, ..)) in r.tracks.iter().enumerate() {
                let twin = reference.track(*id).and_then(|t| t.items(None)).map_err(|e| refused("reference read", e))?;
                let all: Vec<_> = (0..r.pushed[track].len()).collect();
                if twin.items.iter().map(|i| number(&i.payload)).collect::<Vec<_>>() != all.iter().map(|n| Some(*n)).collect::<Vec<_>>() {
                    return Err(differs(track, "the reference does not read what was pushed".into()));
                }
                if r.discarded {
                    if timeline.track(*id).is_ok_and(|t| t.items(None).is_ok_and(|i| !i.items.is_empty())) {
                        return Err(differs(track, "a discarded run reads".into()));
                    }
                    continue;
                }
                let dropped = match (&held, &r.saved) {
                    (Some(h), _) => h.tracks.get(id).map_or(0, |d| d.items),
                    (None, Some(saved)) => saved[track],
                    (None, None) => unreachable!("a run not discarded is open or saved"),
                };
                let got = timeline.track(*id).and_then(|t| t.items(None)).map_err(|e| refused("read", e))?;
                check_items(&r.pushed[track], run, track, &got, dropped).map_err(|why| UnsavedMismatch::Differs {
                    at: "items",
                    run,
                    track,
                    why,
                })?;
                dropped_all += dropped;
            }
        }
        self.dropped = self.dropped.max(dropped_all);
        if total > self.total_max + slack {
            return Err(UnsavedMismatch::Differs {
                at: "total",
                run: 0,
                track: 0,
                why: format!("unsaved runs hold {total} bytes past {} and their pieces", self.total_max),
            });
        }
        Ok(())
    }

    /// Every writer closed, the store closed and reopened: its saved runs read as their twins less what was
    /// dropped before their save, the others are gone.
    fn finish(mut self) -> Result<UnsavedSeen, UnsavedMismatch> {
        for run in 0..self.runs.len() {
            self.close(run).map_err(|e| refused("close at the end", e))?;
        }
        self.store.close().map_err(|e| refused("close the store", e))?;
        let store = open(&self.dir.path().join("p.wwt"))?;
        let timeline = store.timeline().map_err(|e| refused("timeline reopened", e))?;
        let reference = self.reference.timeline().map_err(|e| refused("reference timeline", e))?;
        for (run, r) in self.runs.iter().enumerate() {
            let Some(saved) = &r.saved else {
                if store.run_state(r.id).is_some() || store.unsaved_runs().contains(&r.id) {
                    let why = "a run not saved is in the reopened project".into();
                    return Err(UnsavedMismatch::Differs { at: "reopened", run, track: 0, why });
                }
                continue;
            };
            for (track, (id, ..)) in r.tracks.iter().enumerate() {
                let got = timeline.track(*id).and_then(|t| t.items(None)).map_err(|e| refused("read reopened", e))?;
                check_items(&r.pushed[track], run, track, &got, saved[track]).map_err(|why| UnsavedMismatch::Differs {
                    at: "items",
                    run,
                    track,
                    why,
                })?;
                let twin = reference.track(*id).and_then(|t| t.items(None)).map_err(|e| refused("reference read", e))?;
                let skip = usize::try_from(saved[track]).expect("few items");
                let want: Vec<_> = twin.items.iter().skip(skip).map(|i| (i.start, i.end, i.flags, &i.payload)).collect();
                if got.items.iter().map(|i| (i.start, i.end, i.flags, &i.payload)).collect::<Vec<_>>() != want {
                    let why = "reads otherwise than its twin less the items dropped before its save".into();
                    return Err(UnsavedMismatch::Differs { at: "reopened", run, track, why });
                }
            }
            let state = store.run_state(r.id).ok_or_else(|| UnsavedMismatch::Differs {
                at: "reopened",
                run,
                track: 0,
                why: "a saved run is not in the reopened project".into(),
            })?;
            if store.is_unsaved(r.id) || state.closes == 0 {
                let why = format!("a saved run reopened unsaved or not closed: {state:?}");
                return Err(UnsavedMismatch::Differs { at: "reopened", run, track: 0, why });
            }
        }
        store.close().map_err(|e| refused("close reopened", e))?;
        Ok(UnsavedSeen {
            dropped: self.dropped,
            saved_dropped: self.runs.iter().filter_map(|r| r.saved.as_ref()).flatten().sum(),
            saved: self.runs.iter().filter(|r| r.saved.is_some()).count(),
            discarded: self.runs.iter().filter(|r| r.discarded).count(),
        })
    }
}

/// The number item `payload` carries.
fn number(payload: &[u8]) -> Option<usize> {
    let bytes: [u8; 4] = payload.get(..4)?.try_into().ok()?;
    usize::try_from(u32::from_le_bytes(bytes)).ok()
}

/// Track `track` of run `run`, its items pushed of sizes `pushed`, read as `got`: the items from `dropped` on, each as
/// pushed, its holes evicted; why not.
pub(crate) fn check_items(pushed: &[u16], run: usize, track: usize, got: &eventfull_store::Batch, dropped: u64) -> Result<(), String> {
    let from = usize::try_from(dropped).expect("few items");
    if from > pushed.len() {
        return Err(format!("{dropped} dropped of {} pushed", pushed.len()));
    }
    if let Some(h) = got.holes.iter().find(|h| !matches!(h.why, HoleWhy::Evicted(_))) {
        return Err(format!("a hole not evicted: {h:?}"));
    }
    if from > 0 && got.holes.is_empty() {
        return Err(format!("{dropped} items dropped and no hole"));
    }
    if got.items.len() != pushed.len() - from {
        return Err(format!("{} read, {} pushed, {dropped} dropped", got.items.len(), pushed.len()));
    }
    for (n, i) in (from..).zip(&got.items) {
        let want = payload(run, track, n, pushed[n]);
        if i.start != start(n) || i.end != start(n) || i.flags != 0 || i.payload != want {
            return Err(format!("item {n} reads otherwise: {i:?}"));
        }
    }
    Ok(())
}
