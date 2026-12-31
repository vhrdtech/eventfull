//! [TapeFrames]: a video packet track's frame index, read from its keys and its packets on demand.
//!
//! The index holds every frame of the track in presentation order, as one placement of all its packets in decode
//! order places them ([`place`](crate::place)). A key with an ordinal is an anchor: its frame's place is known, and a
//! placement started afresh at its packet places the frames from its tick on as the whole placement does. So the
//! frames between two anchors, a group, are read alone: the packets from the first anchor's on, until a frame at or
//! after the second's tick is placed. The frames before the first anchor are read from the track's first packet, and
//! those after the last anchor are read once and kept, growing while the run is written.
//!
//! An opening reads the last anchor and the frames after it: the index's length and its tail answer at once. The keys
//! before are read part by part ([`key_map`]): a frame needs the two anchors about it, which the ticks of the keys'
//! chunks lead to in a few reads. A key's number needs every key before it, so the keys are numbered from the front on
//! while the reader thread reads the parts left, one at a time and only when no call waits for another read.
//!
//! What a call needs is read in the call for the blocking [FrameIndex] calls, on the reader thread ([`reader`]) for
//! the `poll_` calls, which answer pending meanwhile.

mod kept;
mod key_map;
mod reader;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, TryLockError};
use std::task::Poll;
use std::thread::JoinHandle;
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_picture::{FrameIndex, FrameRef, KeyRef};
use eventfull_store::{ReadView, ReadWait, Store};
use eventfull_time::{Tick, TickSpan, Ticks};

use crate::error::PacketTrackError;
use crate::key_tape::{KeyPart, KeyTape, PartKeys, Side};
use crate::keys::KeyAt;
use crate::place::{Placed, Placement};
use crate::read::TrackFile;
use crate::reader::TrackIds;
use crate::replay::Replay;
use kept::Kept;
use key_map::{KeyMap, Rest};
pub use reader::Ready;
use reader::{Query, Reader};

/// How long a thread leaves a read alone whose bytes were away, before it makes it again.
const AWAY_PAUSE: Duration = Duration::from_secs(1);

/// A host is told of keys numbered since a `poll_` call missed one this many times at most while they are read.
const TOLD_PARTS: usize = 16;

/// A key whose frame's place is known, its ordinal the index's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Anchor {
    item: u64,
    at: i64,
    ordinal: u64,
}

/// A frame of the index, its ordinal aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Frame {
    start: i64,
    keyframe: bool,
    duration: Ticks,
}

impl From<Placed> for Frame {
    fn from(p: Placed) -> Self {
        Self { start: p.start, keyframe: p.keyframe, duration: p.duration }
    }
}

/// The frames after the last anchor, as the packets sealed so far place them.
#[derive(Debug, Default)]
struct Tail {
    /// The tick of the anchor it starts at: frames before it belong to the group before
    from: Option<i64>,
    frames: Vec<Frame>,
    /// The ordinal of its first frame
    first: u64,
    /// The run is closed and every packet read: every frame is placed
    ended: bool,
}

/// The reading of the packets the tail is placed from, behind a lock of its own: it may wait for another PC, and the
/// index answers meanwhile.
#[derive(Debug)]
struct TailRead {
    file: TrackFile,
    replay: Replay,
    placement: Placement,
    /// As [Tail::ended]
    ended: bool,
}

impl TailRead {
    /// The packets of `file` from `anchor`'s on, from its first one without an anchor.
    fn new(file: TrackFile, anchor: Option<Anchor>) -> Self {
        Self {
            replay: Replay::from(anchor.map_or_else(|| file.first_item(), |a| a.item)),
            file,
            placement: Placement::default(),
            ended: false,
        }
    }

    /// Read the packets sealed since; the frames they place go to `placed`, also those before an error.
    fn read_on(&mut self, placed: &mut Vec<Placed>) -> Result<(), PacketTrackError> {
        let mut keep = |p: Placed| placed.push(p);
        while let Some(p) = self.replay.step(&mut self.file)? {
            self.placement.packet(p.decode, p.frame, &mut keep);
        }
        if !self.ended && !self.file.is_written() {
            self.placement.finish(&mut keep);
            self.ended = true;
        }
        Ok(())
    }
}

impl Tail {
    fn new(anchor: Option<Anchor>) -> Self {
        Self {
            from: anchor.map(|a| a.at),
            first: anchor.map_or(0, |a| a.ordinal),
            ..Self::default()
        }
    }

    /// Take the frames `placed` after those it holds.
    fn take(&mut self, placed: Vec<Placed>) {
        let from = self.from;
        self.frames
            .extend(placed.into_iter().filter(|p| from.is_none_or(|f| p.start >= f)).map(Frame::from));
    }

    /// The tail's ordinal of the frame at `at`; None where it has not placed it.
    fn ordinal_of(&self, at: i64) -> Option<u64> {
        let i = self.frames.binary_search_by_key(&at, |f| f.start).ok()?;
        Some(self.first + i as u64)
    }

    /// Start at `anchor`, a frame the tail holds: the frames before it belong to the group before.
    fn start_at(&mut self, anchor: Anchor) {
        let n = self.frames.partition_point(|f| f.start < anchor.at);
        self.frames.drain(..n);
        self.first = anchor.ordinal;
        self.from = Some(anchor.at);
    }
}

/// What the index holds, behind its lock.
#[derive(Debug)]
struct Inner {
    /// The run and the track
    place: (RunId, TrackId),
    /// The track's first item, and the items sealed, at the last look
    first_item: u64,
    items: u64,
    keys: KeyMap,
    /// Keys seen whose frames the tail has not placed: each an anchor once it has
    waiting: Vec<KeyAt>,
    /// Key ordinals less the index's: the frames a track whose first packets were dropped no longer holds
    base: Option<u64>,
    /// Groups read, each by the ordinal of the anchor after it: the frames before it and from the anchor before
    kept: Kept,
    /// Frame 0's start once a read found it
    first_start: Option<i64>,
    tail: Tail,
    fault: Option<Arc<PacketTrackError>>,
    /// Why the last read got no bytes of another PC; None once a read got its bytes
    away: Option<Arc<PacketTrackError>>,
    /// Groups the reader thread failed to read: the `poll_` calls answer none for them and ask no more
    failed: BTreeSet<u64>,
    /// The parts of the keys read since [Ready] was last called for a key's number a `poll_` call missed; None when
    /// none did
    numbers_missed: Option<usize>,
}

/// Where a group lies as the index knew it when a call missed it: what a read of it needs.
#[derive(Debug, Clone, Copy)]
struct GroupAt {
    lower: Option<Anchor>,
    upper: Anchor,
    /// Items sealed when it was missed: a reader's file sees them all
    items: u64,
}

/// What a look at the index in memory lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    /// This part of the keys.
    Part(usize),
    /// The group before the anchor of this ordinal.
    Group(u64),
    /// Keys not numbered yet: the reader thread reads on to them.
    Keys,
}

/// A look at the index in memory: its answer, or what it needs read.
type Look<T> = Result<Option<T>, Need>;

/// A read a look needs, as it is made with no lock held.
#[derive(Debug, Clone, Copy)]
enum ToRead {
    Part(usize, KeyPart),
    Group(GroupAt),
}

/// The late keys, or a part of the run's, as the reader thread reads them to number the keys.
#[derive(Debug, Clone, Copy)]
enum RestRead {
    Late,
    Part(usize, KeyPart),
}

impl Inner {
    fn new(file: &TrackFile, keys: KeyMap) -> Self {
        Self {
            place: file.place(),
            first_item: file.first_item(),
            items: file.items(),
            keys,
            waiting: Vec::new(),
            base: (file.first_item() == 0).then_some(0),
            kept: Kept::default(),
            first_start: None,
            tail: Tail::new(None),
            fault: None,
            away: None,
            failed: BTreeSet::new(),
            numbers_missed: None,
        }
    }

    fn len(&self) -> u64 {
        self.tail.first + self.tail.frames.len() as u64
    }

    /// The frames before `upper` and from `lower`, from memory.
    fn group(&mut self, lower: Option<Anchor>, upper: Anchor) -> Result<Arc<[Frame]>, Need> {
        if let Some(frames) = self.kept.get(upper.ordinal) {
            return Ok(frames);
        }
        // nothing is before frame 0
        if lower.is_none() && upper.ordinal == 0 {
            return Ok(Arc::from([]));
        }
        Err(Need::Group(upper.ordinal))
    }

    /// What a read of `need` takes; None where it was read already or failed for good, `again` also where it failed on
    /// the reader thread.
    fn to_read(&self, need: Need, again: bool) -> Option<ToRead> {
        match need {
            Need::Part(i) => self.keys.unread(i).map(|part| ToRead::Part(i, part)),
            Need::Group(g) if self.kept.contains(g) || (!again && self.failed.contains(&g)) => None,
            Need::Group(g) => {
                let (lower, upper) = self.keys.group(g)?;
                Some(ToRead::Group(GroupAt { lower, upper, items: self.items }))
            }
            Need::Keys => None,
        }
    }

    /// Whether no read will give `need` any more.
    fn has_failed(&self, need: Need) -> bool {
        match need {
            Need::Part(_) => false,
            Need::Group(g) => self.failed.contains(&g),
            Need::Keys => self.keys.numbers_failed(),
        }
    }

    /// Keep the group read at `at`.
    fn keep(&mut self, at: GroupAt, frames: Arc<[Frame]>) {
        if at.lower.is_none() {
            self.first_start = frames.first().map(|f| f.start);
        }
        self.away = None;
        self.kept.put(at.upper.ordinal, frames);
    }

    /// Keep why a read failed: for good, or until a read gets its bytes where they were away.
    fn fail(&mut self, e: PacketTrackError) {
        let kept = if e.is_away() { &mut self.away } else { &mut self.fault };
        *kept = Some(Arc::new(e));
    }

    /// Take what the reading of the tail `read` placed, up to an error or whole.
    fn grow(&mut self, read: &TailRead, placed: Vec<Placed>) {
        self.first_item = read.file.first_item();
        self.items = read.file.items();
        self.tail.take(placed);
        self.tail.ended = read.ended;
    }

    /// Take the reader thread's read of the group at `at`: kept, unread still where its bytes were away, or failed for
    /// good.
    fn took(&mut self, at: GroupAt, read: Result<Arc<[Frame]>, PacketTrackError>) {
        match read {
            Ok(frames) => self.keep(at, frames),
            Err(e) => {
                if !e.is_away() {
                    self.failed.insert(at.upper.ordinal);
                }
                self.fail(e);
            }
        }
    }

    /// The anchors among `keys`, in order of their ordinals: the keys of packets the track holds, whose ordinals are
    /// known. None where an ordinal is of a frame before the track's first.
    fn anchors_of(&self, keys: &[KeyAt]) -> Option<Vec<Anchor>> {
        let (run, _) = self.place;
        let base = self.base.unwrap_or(0);
        let mut anchors = Vec::with_capacity(keys.len());
        for k in keys {
            if k.key.run != run || !(self.first_item..self.items).contains(&k.key.item) {
                continue;
            }
            let Some(ordinal) = k.key.ordinal else { continue };
            anchors.push(Anchor {
                item: k.key.item,
                at: k.at.0,
                ordinal: ordinal.checked_sub(base)?,
            });
        }
        anchors.sort_unstable_by_key(|a| a.ordinal);
        Some(anchors)
    }

    /// Take the read of part `i` of the keys: an error is kept as the fault and given.
    fn took_part(&mut self, i: usize, read: Result<PartKeys, PacketTrackError>) -> Result<(), Arc<PacketTrackError>> {
        let taken = match read {
            Ok(read) => {
                self.away = None;
                let anchors = self.anchors_of(&read.keys);
                match anchors.filter(|a| self.keys.put(i, a, read.damaged)) {
                    Some(_) => Ok(()),
                    None => Err(self.disagree()),
                }
            }
            Err(e) => Err(e),
        };
        taken.map_err(|e| {
            if !e.is_away() {
                self.keys.fail(i);
            }
            let e = Arc::new(e);
            let kept = if e.is_away() { &mut self.away } else { &mut self.fault };
            *kept = Some(Arc::clone(&e));
            e
        })
    }

    /// Take the read of the late keys; an error is kept as the fault.
    fn took_late(&mut self, read: Result<Vec<KeyAt>, PacketTrackError>) {
        let taken = match read {
            Ok(keys) => {
                self.away = None;
                match self.anchors_of(&keys).filter(|a| self.keys.put_late(a.clone())) {
                    Some(_) => Ok(()),
                    None => Err(self.disagree()),
                }
            }
            Err(e) => Err(e),
        };
        if let Err(e) = taken {
            if !e.is_away() {
                self.keys.fail_late();
            }
            self.fail(e);
        }
    }

    /// Check the late keys against the run's, once the last of them is numbered.
    fn check_late(&mut self) {
        if !self.keys.late_agree() {
            self.keys.fail_late();
            self.fail(self.disagree());
        }
    }

    /// What to read next to number the keys.
    fn rest(&self) -> Option<RestRead> {
        match self.keys.rest()? {
            Rest::Late => Some(RestRead::Late),
            Rest::Part(i) => self.keys.unread(i).map(|part| RestRead::Part(i, part)),
        }
    }

    /// Whether to call [Ready] after a read that numbers keys, where a `poll_` call missed a number: once all are, and
    /// at each [TOLD_PARTS]th of them, so that a host does not repaint for every chunk.
    fn tells_numbers(&mut self) -> bool {
        let Some(read) = self.numbers_missed.as_mut() else { return false };
        *read += 1;
        let tells = self.keys.rest().is_none() || *read * TOLD_PARTS >= self.keys.parts_len();
        if tells {
            self.numbers_missed = None;
        }
        tells
    }

    fn disagree(&self) -> PacketTrackError {
        let (run, track) = self.place;
        disagree(run, track)
    }

    fn frame(&mut self, ordinal: u64, step: u32) -> Look<FrameRef> {
        let (lower, upper) = self.keys.about_ordinal(ordinal, step)?;
        let (f, next) = if let Some(upper) = upper {
            let frames = self.group(lower, upper)?;
            let first = lower.map_or(0, |a| a.ordinal);
            let i = usize::try_from(ordinal - first).expect("a group's frames are in memory");
            let f = *frames.get(i).expect("the group holds the frames before its anchor");
            (f, Some(frames.get(i + 1).map_or(upper.at, |n| n.start)))
        } else {
            let Some(i) = ordinal.checked_sub(self.tail.first).and_then(|i| usize::try_from(i).ok()) else {
                return Ok(None);
            };
            let Some(f) = self.tail.frames.get(i).copied() else {
                return Ok(None);
            };
            (f, self.tail.frames.get(i + 1).map(|n| n.start))
        };
        let end = next.unwrap_or_else(|| f.start.saturating_add(f.duration.0));
        Ok(TickSpan::new(Tick(f.start), Tick(end)).map(|span| FrameRef { ordinal, span, keyframe: f.keyframe }))
    }

    fn ordinal_at(&mut self, t: i64) -> Look<u64> {
        let (lower, upper) = self.keys.about_tick(t)?;
        let (first, n) = match upper {
            Some(upper) => {
                let n = self.group(lower, upper)?.partition_point(|f| f.start <= t);
                (lower.map_or(0, |a| a.ordinal), n)
            }
            None => (self.tail.first, self.tail.frames.partition_point(|f| f.start <= t)),
        };
        Ok((n as u64).checked_sub(1).map(|i| first + i))
    }

    /// Frame 0's start: the first anchor's, the tail's first frame's, or that of the group before the first anchor.
    fn first_start(&mut self, step: u32) -> Look<i64> {
        if self.first_start.is_none() {
            self.first_start = match self.keys.about_ordinal(0, step)? {
                (Some(first), _) => Some(first.at),
                (None, Some(upper)) => self.group(None, upper)?.first().map(|f| f.start),
                (None, None) => self.tail.frames.first().map(|f| f.start),
            };
        }
        Ok(self.first_start)
    }

    /// Key 0: frame 0.
    fn first_key(&mut self, step: u32) -> Look<KeyRef> {
        Ok(self.first_start(step)?.map(|start| KeyRef { index: 0, ordinal: 0, start: Tick(start) }))
    }

    fn keys_len(&self) -> Look<u64> {
        if self.len() == 0 {
            return Ok(Some(0));
        }
        Ok(Some(self.keys.keys_after_first()? + 1))
    }

    fn key(&mut self, index: u64, step: u32) -> Look<KeyRef> {
        if index == 0 {
            return self.first_key(step);
        }
        Ok(self.keys.key(index)?.map(|a| KeyRef { index, ordinal: a.ordinal, start: Tick(a.at) }))
    }

    fn key_at(&mut self, t: i64, step: u32) -> Look<KeyRef> {
        match self.keys.key_at(t)? {
            (index, Some(a)) => Ok(Some(KeyRef { index, ordinal: a.ordinal, start: Tick(a.at) })),
            (_, None) => Ok(self.first_key(step)?.filter(|k| k.start.0 <= t)),
        }
    }

    /// What `query` needs read next, `step` parts of the keys read for it so far; None once it is answered.
    fn missing(&mut self, query: Query, step: u32) -> Option<Need> {
        match query {
            Query::Frame(ordinal) => self.frame(ordinal, step).err(),
            Query::At(t) => self.ordinal_at(t).err(),
            Query::First => self.first_start(step).err(),
        }
    }

    /// Take the anchors among the keys waiting, those past the last one held whose frames the tail has placed.
    fn take_anchors(&mut self) -> Result<(), PacketTrackError> {
        let (run, _) = self.place;
        let (first_item, sealed) = (self.first_item, self.items);
        let held = self.keys.last().map(|b| b.item);
        self.waiting
            .retain(|k| k.key.run == run && k.key.item >= first_item && held.is_none_or(|h| k.key.item > h) && k.key.ordinal.is_some());
        self.waiting.sort_unstable_by_key(|k| k.key.ordinal);
        let mut before = self.keys.last();
        let mut taken = 0;
        for k in &self.waiting {
            let (item, at) = (k.key.item, k.at.0);
            let Some(key_ordinal) = k.key.ordinal else { break };
            // a key whose frame the tail has not placed yet is taken at a later look
            if item >= sealed || self.tail.frames.last().is_none_or(|f| f.start < at) {
                break;
            }
            if before.is_some_and(|b| item <= b.item || at <= b.at) {
                return Err(self.disagree());
            }
            let Some(tail_ordinal) = self.tail.ordinal_of(at) else {
                return Err(self.disagree());
            };
            let base = *self.base.get_or_insert(key_ordinal.wrapping_sub(tail_ordinal));
            if key_ordinal.checked_sub(base) != Some(tail_ordinal) {
                return Err(self.disagree());
            }
            let anchor = Anchor { item, at, ordinal: tail_ordinal };
            self.keys.push(anchor);
            self.tail.start_at(anchor);
            before = Some(anchor);
            taken += 1;
        }
        self.waiting.drain(..taken);
        Ok(())
    }
}

fn disagree(run: RunId, track: TrackId) -> PacketTrackError {
    PacketTrackError::Track {
        run,
        track,
        not: "holding keys whose ordinals agree with its packets",
    }
}

/// The frames placed from `lower`'s packet on (the track's first where None), from its tick to `upper`'s.
fn read_between(file: &mut TrackFile, lower: Option<Anchor>, upper: Anchor) -> Result<Vec<Frame>, PacketTrackError> {
    let mut replay = Replay::from(lower.map_or_else(|| file.first_item(), |a| a.item));
    let mut placement = Placement::default();
    let mut frames = Vec::new();
    let from = lower.map(|a| a.at);
    let done = core::cell::Cell::new(false);
    let mut keep = |p: Placed| {
        if p.start >= upper.at {
            done.set(true);
        } else if from.is_none_or(|f| p.start >= f) {
            frames.push(Frame::from(p));
        }
    };
    while !done.get() {
        let Some(p) = replay.step(file)? else {
            let (run, track) = file.place();
            return Err(PacketTrackError::Track { run, track, not: "holding the packets its keys name" });
        };
        placement.packet(p.decode, p.frame, &mut keep);
    }
    Ok(frames)
}

/// The group at `at` read with `file`, opened on the first read and looked at again where it has not seen the group's
/// packets sealed.
fn read_group(
    store: &Store,
    (run, track): (RunId, TrackId),
    file: &mut Option<TrackFile>,
    at: GroupAt,
) -> Result<Arc<[Frame]>, PacketTrackError> {
    let file = match file {
        Some(f) => f,
        None => file.insert(TrackFile::open(store, run, track)?),
    };
    if file.items() < at.items {
        file.refresh(store)?;
    }
    let frames = read_between(file, at.lower, at.upper)?;
    if frames.len() as u64 != at.upper.ordinal - at.lower.map_or(0, |a| a.ordinal) {
        return Err(disagree(run, track));
    }
    Ok(frames.into())
}

/// Part `part` of the run's keys read through `keys`, listed again once where it does not read: the project's file may
/// have been written anew since.
fn read_part(store: &Store, keys: &Mutex<Option<Arc<KeyTape>>>, part: KeyPart) -> Result<PartKeys, PacketTrackError> {
    with_keys(store, keys, |tape| tape.read(store, Side::Run, part))
}

/// The late keys, as [read_part] reads.
fn read_late(store: &Store, keys: &Mutex<Option<Arc<KeyTape>>>) -> Result<Vec<KeyAt>, PacketTrackError> {
    with_keys(store, keys, |tape| tape.read_late(store))
}

fn with_keys<T>(
    store: &Store,
    keys: &Mutex<Option<Arc<KeyTape>>>,
    read: impl Fn(&KeyTape) -> Result<T, PacketTrackError>,
) -> Result<T, PacketTrackError> {
    let locked = || keys.lock().expect("no panic holds the keys' tape");
    let tape = locked().clone().expect("a part is of a keys track");
    let first = read(&tape);
    if first.as_ref().err().is_none_or(PacketTrackError::is_away) {
        return first;
    }
    let again = tape.again(store)?;
    let second = read(&again)?;
    // one a refresh put in its place meanwhile stays
    let mut now = locked();
    if now.as_ref().is_some_and(|now| Arc::ptr_eq(now, &tape)) {
        *now = Some(Arc::new(again));
    }
    Ok(second)
}

/// Group reads, by the calls that waited for them and by the reader thread.
#[derive(Debug, Default)]
struct Counts {
    blocking: AtomicU64,
    background: AtomicU64,
}

/// Groups a [TapeFrames] read so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroupReads {
    /// Read in a blocking [FrameIndex] call, on the caller's thread.
    pub blocking: u64,
    /// Read on the reader thread, for the `poll_` calls.
    pub background: u64,
}

/// A video packet track's frame index, read on demand from its keys and its packets: a [FrameIndex] for a player and
/// a picture lane.
///
/// Opening reads the last anchor of the keys and the frames after it, so [FrameIndex::len] is known. A frame before it is
/// in a group, the frames between the two anchors about it: a call that needs it reads the few chunks of the keys that lead
/// to those two, then the group, which is kept, the least recently used dropped past 1280 groups.
///
/// A key's number ([FrameIndex::poll_key], [FrameIndex::poll_key_at]) is known once every key before it is read, and
/// [FrameIndex::poll_keys_len] once all are: the reader thread reads them from the front on, one chunk at a time, when no
/// call waits for another read. They answer pending until then. Key 0 is frame 0, and needs no other key.
///
/// While the run is written, [Self::refresh] (or [Self::follow]) reads on: the index grows by the frames whose place
/// is final, as a placement of every packet would give them.
///
/// The blocking [FrameIndex] calls read a group they need in the call, with a file of their own: the index's lock is
/// held only to look and to keep, so a call that finds its frames in memory never waits for a read. The `poll_` calls
/// never read: a group they miss is asked of the reader thread ([Self::start_reader]) and they answer pending until
/// it is kept. A read that fails answers None, and [Self::fault] tells why.
///
/// Bytes of another PC may be away. The reader thread waits for them and tries again while a group lacks them, and the
/// `poll_` calls answer pending; a blocking call answers None, and reads again when it is called again. A
/// [refresh](Self::refresh) reads with no lock held that another call takes, so the index answers meanwhile.
pub struct TapeFrames {
    store: Arc<Store>,
    run: RunId,
    ids: TrackIds,
    inner: Arc<Mutex<Inner>>,
    /// Locked before [Self::inner], never after it
    tail: Mutex<TailRead>,
    /// The keys track as last listed; None for a track without one
    keys: Arc<Mutex<Option<Arc<KeyTape>>>>,
    /// The file the blocking calls read groups with, opened at their first read
    reading: Mutex<Option<TrackFile>>,
    reader: Arc<Reader>,
    /// The reader thread, once started
    thread: Mutex<Option<JoinHandle<()>>>,
    counts: Arc<Counts>,
}

impl core::fmt::Debug for TapeFrames {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TapeFrames")
            .field("run", &self.run)
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

impl TapeFrames {
    /// The frame index of the video packet track `ids` of run `run` in `store`.
    pub fn open(store: Arc<Store>, run: RunId, ids: TrackIds) -> Result<Self, PacketTrackError> {
        let mut file = TrackFile::open(&store, run, ids.packets)?;
        let tape = ids.keys.map(|k| KeyTape::open(&store, run, k)).transpose()?;
        let keys = tape
            .as_ref()
            .map_or_else(|| KeyMap::new(&[], false), |tape| KeyMap::new(tape.parts(Side::Run), tape.has_late()));
        let mut inner = Inner::new(&file, keys);
        let last = match &tape {
            Some(tape) => open_at_last_anchor(&mut inner, &mut file, &|part| tape.read(&store, Side::Run, part))?,
            None => None,
        };
        let (mut tail, mut placed) = (TailRead::new(file, last), Vec::new());
        tail.read_on(&mut placed)?;
        inner.grow(&tail, placed);
        if let Some(last) = last
            && inner.tail.frames.first().map(|f| f.start) != Some(last.at)
        {
            return Err(inner.disagree());
        }
        Ok(Self {
            store,
            run,
            ids,
            inner: Arc::new(Mutex::new(inner)),
            tail: Mutex::new(tail),
            keys: Arc::new(Mutex::new(tape.map(Arc::new))),
            reading: Mutex::new(None),
            reader: Arc::new(Reader::default()),
            thread: Mutex::new(None),
            counts: Arc::new(Counts::default()),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("the frame index's lock is not poisoned")
    }

    fn tape(&self) -> MutexGuard<'_, Option<Arc<KeyTape>>> {
        self.keys.lock().expect("no panic holds the keys' tape")
    }

    /// Look at the store again and read the packets and keys sealed since; whether the index grew. Inside a
    /// [ReadView::read] while another thread is at it, nothing is read and the answer is false.
    ///
    /// # Panics
    ///
    /// Another thread panicked while it read the track.
    pub fn refresh(&self) -> Result<bool, PacketTrackError> {
        if self.store.is_read_only() {
            self.store.refresh()?;
        }
        let mut read = if ReadView::current().is_some() {
            match self.tail.try_lock() {
                Ok(read) => read,
                // another thread reads it, perhaps waiting for the other PC
                Err(TryLockError::WouldBlock) => return Ok(false),
                Err(TryLockError::Poisoned(_)) => self.tail.lock().expect("no panic holds the tail's reading"),
            }
        } else {
            self.tail.lock().expect("no panic holds the tail's reading")
        };
        // the keys first: the packets they name are sealed by the time the packets are looked at
        let late = self.keys_on()?;
        let read = &mut *read;
        let mut placed = Vec::new();
        let whole = match read.file.refresh(&self.store) {
            Ok(_) => read.read_on(&mut placed),
            Err(e) => Err(e),
        };
        let mut inner = self.inner();
        let before = inner.len();
        inner.grow(read, placed);
        if let Some(late) = late {
            inner.took_late(Ok(late));
        }
        whole?;
        inner.away = None;
        inner.take_anchors()?;
        inner.check_late();
        let (grew, left) = (inner.len() > before, inner.rest().is_some());
        drop(inner);
        if left {
            self.reader.ask_rest();
        }
        Ok(grew)
    }

    /// Read the keys added since the last look, which wait for their frames; the late keys whole where some were added
    /// and those before were read. An error leaves them for the next refresh.
    fn keys_on(&self) -> Result<Option<Vec<KeyAt>>, PacketTrackError> {
        let Some(tape) = self.tape().clone() else { return Ok(None) };
        let Some(now) = tape.after(&self.store)? else { return Ok(None) };
        let seen = tape.seen(Side::Run);
        let mut new = Vec::new();
        for part in now.parts(Side::Run).iter().filter(|p| p.end_item > seen) {
            let part = KeyPart { first_item: part.first_item.max(seen), ..*part };
            let read = now.read(&self.store, Side::Run, part)?;
            new.push((part, read));
        }
        let more_late = now.has_late() && now.seen(Side::Late) != tape.seen(Side::Late);
        let late = if more_late && self.inner().keys.has_late() {
            Some(now.read_late(&self.store)?)
        } else {
            None
        };
        *self.tape() = Some(Arc::new(now));
        let mut inner = self.inner();
        for (part, read) in new {
            inner.keys.grew(part, read.damaged);
            inner.waiting.extend(read.keys);
        }
        Ok(late)
    }

    /// Whether the index holds every frame: the run is closed and its packets read.
    pub fn is_complete(&self) -> bool {
        self.inner().tail.ended
    }

    /// Why the last read of the track failed, where one did. Bytes of another PC that were away ([PacketTrackError::is_away])
    /// are told of until a read gets its bytes.
    pub fn fault(&self) -> Option<Arc<PacketTrackError>> {
        let inner = self.inner();
        inner.fault.clone().or_else(|| inner.away.clone())
    }

    /// Groups read so far, by the blocking calls and by the reader thread.
    pub fn group_reads(&self) -> GroupReads {
        GroupReads {
            blocking: self.counts.blocking.load(Ordering::Relaxed),
            background: self.counts.background.load(Ordering::Relaxed),
        }
    }

    /// Reads the `poll_` calls asked for that the reader thread has not begun.
    pub fn groups_asked(&self) -> usize {
        self.reader.asked()
    }

    /// Reads what the `poll_` calls miss on a thread of its own, the newest ask first, calling `ready` after each ask it
    /// read for; dropping the index stops and joins it. Between asks it reads the keys left, calling `ready` when keys a
    /// `poll_` call missed are numbered. A call after the first replaces `ready` only. Until it is started, the asks wait.
    ///
    /// # Errors
    ///
    /// The thread cannot start.
    ///
    /// # Panics
    ///
    /// An earlier call panicked while it started the thread.
    pub fn start_reader(&self, ready: Option<Ready>) -> std::io::Result<()> {
        self.reader.set_ready(ready);
        let mut thread = self.thread.lock().expect("no panic holds the reader thread's handle");
        if thread.is_none() {
            *thread = Some(reader::spawn(reader::Job {
                store: Arc::clone(&self.store),
                place: (self.run, self.ids.packets),
                inner: Arc::clone(&self.inner),
                keys: Arc::clone(&self.keys),
                reader: Arc::clone(&self.reader),
                counts: Arc::clone(&self.counts),
            })?);
        }
        drop(thread);
        self.reader.ask_rest();
        Ok(())
    }

    /// Reads on in a thread of its own while the run is written, calling `grown` after the index grew or the reading
    /// ended; dropping the [Following] stops it. A failed read ends the thread and is kept as [Self::fault]; one whose
    /// bytes were away is made again.
    ///
    /// # Errors
    ///
    /// The thread cannot start.
    pub fn follow(self: &Arc<Self>, grown: Option<Grown>) -> std::io::Result<Following> {
        let shared = Arc::new(Shared::default());
        let mut subscription = self.store.subscribe();
        let woken = Arc::clone(&shared);
        subscription.on_change(move || woken.change(|w| w.sealed = true));
        let (frames, stop) = (Arc::clone(self), Arc::clone(&shared));
        let thread = std::thread::Builder::new().name("eventfull-frame-index".to_owned()).spawn(move || {
            let tell = || grown.as_ref().inspect(|g| g());
            loop {
                // the look re-arms the call that wakes the wait: a seal from here on wakes it
                subscription.take();
                let before = frames.len();
                let mut again = None;
                match stop.wait.read(|| frames.refresh()) {
                    Ok(_) => {}
                    Err(e) => {
                        let ends = !e.is_away();
                        frames.inner().fail(e);
                        if ends {
                            _ = tell();
                            return;
                        }
                        again = Some(AWAY_PAUSE);
                    }
                }
                if frames.len() > before {
                    _ = tell();
                }
                if frames.is_complete() {
                    _ = tell();
                    return;
                }
                if !stop.wait_for_seal(again) {
                    return;
                }
            }
        })?;
        Ok(Following { shared, thread: Some(thread) })
    }

    /// `look` answered, what it needs read in the call where it is not in memory; a failed read kept as the fault.
    /// `look` is given how many reads were made for it.
    fn blocking<T>(&self, look: impl Fn(&mut Inner, u32) -> Look<T>) -> Option<T> {
        let mut step = 0;
        loop {
            let to_read = {
                let mut inner = self.inner();
                match look(&mut inner, step) {
                    Ok(v) => return v,
                    Err(need) => inner.to_read(need, true)?,
                }
            };
            step += 1;
            let read = match to_read {
                ToRead::Part(i, part) => {
                    let read = read_part(&self.store, &self.keys, part);
                    self.inner().took_part(i, read).is_ok()
                }
                ToRead::Group(at) => {
                    let mut file = self.reading.lock().expect("no panic holds the reading file");
                    let read = read_group(&self.store, (self.run, self.ids.packets), &mut file, at);
                    drop(file);
                    self.counts.blocking.fetch_add(1, Ordering::Relaxed);
                    let mut inner = self.inner();
                    match read {
                        Ok(frames) => {
                            inner.keep(at, frames);
                            true
                        }
                        Err(e) => {
                            inner.fail(e);
                            false
                        }
                    }
                }
            };
            if !read {
                return None;
            }
        }
    }

    /// `look` answered from memory; what it needs is asked of the reader thread as `query`, none where its read failed.
    fn poll<T>(&self, query: Query, look: impl FnOnce(&mut Inner) -> Look<T>) -> Poll<Option<T>> {
        let mut inner = self.inner();
        match look(&mut inner) {
            Ok(v) => Poll::Ready(v),
            Err(need) if inner.has_failed(need) => Poll::Ready(None),
            Err(Need::Keys) => {
                inner.numbers_missed.get_or_insert(0);
                Poll::Pending
            }
            Err(need) => {
                drop(inner);
                self.reader.ask(need, query);
                Poll::Pending
            }
        }
    }
}

impl Drop for TapeFrames {
    fn drop(&mut self) {
        self.reader.stop();
        let thread = self.thread.get_mut().map(Option::take).unwrap_or_default();
        if let Some(thread) = thread {
            // a thread that panicked has nothing left to stop; its panic was printed by the runtime
            thread.join().ok();
        }
    }
}

/// The parts of the keys read from the end back to the last anchor, the tail started there, and the base known; that
/// anchor, None without one.
fn open_at_last_anchor(
    inner: &mut Inner,
    file: &mut TrackFile,
    read: &dyn Fn(KeyPart) -> Result<PartKeys, PacketTrackError>,
) -> Result<Option<Anchor>, PacketTrackError> {
    let read_part = |inner: &mut Inner, i: usize| -> Result<(), PacketTrackError> {
        let Some(part) = inner.keys.unread(i) else { return Ok(()) };
        let read = read(part)?;
        // sealed since the packets were looked at
        let items = inner.items;
        inner.waiting.extend(read.keys.iter().filter(|k| k.key.item >= items));
        let anchors = inner.anchors_of(&read.keys);
        match anchors.filter(|a| inner.keys.put(i, a, read.damaged)) {
            Some(_) => Ok(()),
            None => Err(inner.disagree()),
        }
    };
    let parts = inner.keys.parts_len();
    if inner.base.is_none() {
        // the track's first packets were dropped: the frames before the first anchor count from its first packet. That
        // group is read to count them, and kept
        let Some(first) = first_anchor(inner, read)? else { return Ok(None) };
        let group = read_between(file, None, first)?;
        let base = first.ordinal.checked_sub(group.len() as u64).ok_or_else(|| inner.disagree())?;
        inner.base = Some(base);
        let upper = Anchor { ordinal: first.ordinal - base, ..first };
        inner.keep(GroupAt { lower: None, upper, items: inner.items }, group.into());
    }
    for i in (0..parts).rev() {
        read_part(inner, i)?;
        if let Some(last) = inner.keys.last() {
            inner.tail = Tail::new(Some(last));
            return Ok(Some(last));
        }
    }
    Ok(None)
}

/// The first anchor of a track whose first packets were dropped, its ordinal as its key has it: the parts whose keys all
/// name dropped packets are passed by halving.
fn first_anchor(inner: &Inner, read: &dyn Fn(KeyPart) -> Result<PartKeys, PacketTrackError>) -> Result<Option<Anchor>, PacketTrackError> {
    let keys_of = |i: usize| match inner.keys.unread(i) {
        Some(part) => Ok(read(part)?.keys),
        None => Ok::<_, PacketTrackError>(Vec::new()),
    };
    let (mut from, mut to) = (0, inner.keys.parts_len());
    while from < to {
        let middle = from.midpoint(to);
        let keys = keys_of(middle)?;
        if !keys.is_empty() && keys.iter().all(|k| k.key.item < inner.first_item) {
            from = middle + 1;
        } else {
            to = middle;
        }
    }
    for i in from..inner.keys.parts_len() {
        // no base is known yet: the ordinals are the keys'
        let anchors = inner.anchors_of(&keys_of(i)?).unwrap_or_default();
        if let Some(first) = anchors.first() {
            return Ok(Some(*first));
        }
    }
    Ok(None)
}

impl FrameIndex for TapeFrames {
    fn len(&self) -> u64 {
        self.inner().len()
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.blocking(|i, step| i.frame(ordinal, step))
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.blocking(|i, _| i.ordinal_at(t.0))
    }

    fn poll_frame(&self, ordinal: u64) -> Poll<Option<FrameRef>> {
        self.poll(Query::Frame(ordinal), |i| i.frame(ordinal, 0))
    }

    fn poll_ordinal_at(&self, t: Tick) -> Poll<Option<u64>> {
        self.poll(Query::At(t.0), |i| i.ordinal_at(t.0))
    }

    fn poll_keys_len(&self) -> Poll<Option<u64>> {
        self.poll(Query::First, |i| i.keys_len())
    }

    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        self.poll(Query::First, |i| i.key(index, 0))
    }

    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        self.poll(Query::First, |i| i.key_at(t.0, 0))
    }
}

/// Called from the following thread after the index grew or the reading ended.
pub type Grown = Arc<dyn Fn() + Send + Sync>;

/// What the following thread and its owner share.
#[derive(Default)]
struct Shared {
    /// The thread's reads, called back when it is stopped
    wait: ReadWait,
    state: Mutex<Wake>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Wake {
    /// The store changed since the thread last looked
    sealed: bool,
    stop: bool,
}

impl Shared {
    fn locked(&self) -> MutexGuard<'_, Wake> {
        self.state.lock().expect("no panic holds the following's state")
    }

    fn change(&self, f: impl FnOnce(&mut Wake)) {
        f(&mut self.locked());
        self.changed.notify_all();
    }

    /// Waits until the store changes or a stop, `at_most` that long where given; whether to go on.
    fn wait_for_seal(&self, at_most: Option<Duration>) -> bool {
        let state = self.locked();
        let idle = |s: &mut Wake| !s.sealed && !s.stop;
        let poisoned = "no panic holds the following's state";
        let mut state = match at_most {
            None => self.changed.wait_while(state, idle).expect(poisoned),
            Some(at_most) => self.changed.wait_timeout_while(state, at_most, idle).expect(poisoned).0,
        };
        state.sealed = false;
        !state.stop
    }
}

/// The thread that reads a [TapeFrames] on while its run is written; dropping it stops the thread.
pub struct Following {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl core::fmt::Debug for Following {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Following").finish_non_exhaustive()
    }
}

impl Following {
    /// Whether the thread ended: the index is complete, or a read failed.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        self.shared.change(|s| s.stop = true);
        self.shared.wait.end();
        if let Some(thread) = self.thread.take() {
            // a thread that panicked has nothing left to stop; its panic was printed by the runtime
            thread.join().ok();
        }
    }
}
