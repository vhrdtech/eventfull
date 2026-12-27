//! [TapeFrames]: a video packet track's frame index, read from its keys and its packets on demand.
//!
//! The index holds every frame of the track in presentation order, as one placement of all its packets in decode
//! order places them ([`place`](crate::place)). A key with an ordinal is an anchor: its frame's place is known, and a
//! placement started afresh at its packet places the frames from its tick on as the whole placement does. So the
//! frames between two anchors, a group, are read alone: the packets from the first anchor's on, until a frame at or
//! after the second's tick is placed. The frames before the first anchor are read from the track's first packet, and
//! those after the last anchor are read once and kept, growing while the run is written.
//!
//! The anchors and the frames after the last are in memory: the keys, the index's length and the frames of its tail
//! answer at once. A group is read where a call needs it: in the call for the blocking [FrameIndex] calls, on the
//! reader thread ([`reader`]) for the `poll_` calls, which answer pending meanwhile.

mod kept;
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
use crate::keys::Keys;
use crate::place::{Placed, Placement};
use crate::read::TrackFile;
use crate::replay::Replay;
use crate::source::TrackIds;
use kept::Kept;
use reader::Reader;
pub use reader::Ready;

/// How long a thread leaves a read alone whose bytes were away, before it makes it again.
const AWAY_PAUSE: Duration = Duration::from_secs(1);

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
    anchors: Vec<Anchor>,
    /// Key ordinals less the index's: the frames a track whose first packets were dropped no longer holds
    base: Option<u64>,
    /// Groups read: group `g` is the frames before anchor `g` and from the one before it
    kept: Kept,
    /// Frame 0's start once group 0 was read: key 0 where frame 0 is no anchor's
    first_start: Option<i64>,
    tail: Tail,
    fault: Option<Arc<PacketTrackError>>,
    /// Why the last read got no bytes of another PC; None once a read got its bytes
    away: Option<Arc<PacketTrackError>>,
    /// Groups the reader thread failed to read: the `poll_` calls answer none for them and ask no more
    failed: BTreeSet<usize>,
}

/// Where a group lies as the index knew it when a call missed it: what a read of it needs.
#[derive(Debug, Clone, Copy)]
struct GroupAt {
    g: usize,
    lower: Option<Anchor>,
    upper: Anchor,
    /// The ordinal of its first frame
    first: u64,
    /// Items sealed when it was missed: a reader's file sees them all
    items: u64,
}

/// A look at the index in memory: its answer, or the group it needs read.
type Look<T> = Result<Option<T>, usize>;

impl Inner {
    fn len(&self) -> u64 {
        self.tail.first + self.tail.frames.len() as u64
    }

    /// The first ordinal of group `g`.
    fn group_first(&self, g: usize) -> u64 {
        g.checked_sub(1).and_then(|i| self.anchors.get(i)).map_or(0, |a| a.ordinal)
    }

    /// Group `g` from memory.
    fn group(&mut self, g: usize) -> Result<Arc<[Frame]>, usize> {
        if let Some(frames) = self.kept.get(g) {
            return Ok(frames);
        }
        // group 0 is empty where frame 0 is the first anchor's
        if self.anchors.get(g).is_some_and(|a| a.ordinal == self.group_first(g)) {
            return Ok(Arc::from([]));
        }
        Err(g)
    }

    /// What a read of group `g` needs; none past the anchors.
    fn group_at(&self, g: usize) -> Option<GroupAt> {
        let upper = *self.anchors.get(g)?;
        let lower = g.checked_sub(1).and_then(|i| self.anchors.get(i)).copied();
        Some(GroupAt { g, lower, upper, first: self.group_first(g), items: self.items })
    }

    /// What the reader thread reads for group `g`; none where it is kept or failed already.
    fn to_read(&self, g: usize) -> Option<GroupAt> {
        (!self.kept.contains(g) && !self.failed.contains(&g)).then(|| self.group_at(g)).flatten()
    }

    /// Keep the group read at `at`.
    fn keep(&mut self, at: GroupAt, frames: Arc<[Frame]>) {
        if at.g == 0 {
            self.first_start = frames.first().map(|f| f.start);
        }
        self.away = None;
        self.kept.put(at.g, frames);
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
                    self.failed.insert(at.g);
                }
                self.fail(e);
            }
        }
    }

    fn disagree(&self) -> PacketTrackError {
        let (run, track) = self.place;
        disagree(run, track)
    }

    fn frame(&mut self, ordinal: u64) -> Look<FrameRef> {
        let g = self.anchors.partition_point(|a| a.ordinal <= ordinal);
        let (f, next) = if g == self.anchors.len() {
            let Some(i) = ordinal.checked_sub(self.tail.first).and_then(|i| usize::try_from(i).ok()) else {
                return Ok(None);
            };
            let Some(f) = self.tail.frames.get(i).copied() else {
                return Ok(None);
            };
            (f, self.tail.frames.get(i + 1).map(|n| n.start))
        } else {
            let frames = self.group(g)?;
            let i = usize::try_from(ordinal - self.group_first(g)).expect("a group's frames are in memory");
            let f = *frames.get(i).expect("the group holds the frames before its anchor");
            let next = frames.get(i + 1).map_or_else(|| self.anchors.get(g).map(|a| a.at), |n| Some(n.start));
            (f, next)
        };
        let end = next.unwrap_or_else(|| f.start.saturating_add(f.duration.0));
        Ok(TickSpan::new(Tick(f.start), Tick(end)).map(|span| FrameRef { ordinal, span, keyframe: f.keyframe }))
    }

    fn ordinal_at(&mut self, t: i64) -> Look<u64> {
        let g = self.anchors.partition_point(|a| a.at <= t);
        let (first, n) = if g == self.anchors.len() {
            (self.tail.first, self.tail.frames.partition_point(|f| f.start <= t))
        } else {
            (self.group_first(g), self.group(g)?.partition_point(|f| f.start <= t))
        };
        Ok((n as u64).checked_sub(1).map(|i| first + i))
    }

    /// Frame 0's start: the first anchor's, the tail's first frame's, or group 0's once read.
    fn first_start(&self) -> Look<i64> {
        match self.anchors.first() {
            None => Ok(self.tail.frames.first().map(|f| f.start)),
            Some(a) if a.ordinal == 0 => Ok(Some(a.at)),
            Some(_) => self.first_start.map(Some).ok_or(0),
        }
    }

    /// Keys before the first anchor's: frame 0 where it is no anchor's.
    fn keys_before_anchors(&self) -> u64 {
        u64::from(self.anchors.first().is_none_or(|a| a.ordinal > 0))
    }

    fn keys_len(&self) -> u64 {
        if self.anchors.is_empty() {
            return u64::from(self.len() > 0);
        }
        self.anchors.len() as u64 + self.keys_before_anchors()
    }

    fn key(&self, index: u64) -> Look<KeyRef> {
        let before = self.keys_before_anchors();
        let Some(i) = index.checked_sub(before) else {
            return Ok(self.first_start()?.map(|start| KeyRef { index, ordinal: 0, start: Tick(start) }));
        };
        let a = usize::try_from(i).ok().and_then(|i| self.anchors.get(i));
        Ok(a.map(|a| KeyRef { index, ordinal: a.ordinal, start: Tick(a.at) }))
    }

    fn key_at(&self, t: i64) -> Look<KeyRef> {
        let n = self.anchors.partition_point(|a| a.at <= t);
        if let Some(i) = n.checked_sub(1) {
            return self.key(i as u64 + self.keys_before_anchors());
        }
        match self.first_start()? {
            Some(start) if start <= t => self.key(0),
            _ => Ok(None),
        }
    }

    /// Take the anchors among `keys` past the last one held whose frames the tail has placed.
    fn take_anchors(&mut self, keys: &Keys) -> Result<(), PacketTrackError> {
        let (run, _) = self.place;
        let (first_item, sealed) = (self.first_item, self.items);
        let mut found: Vec<(u64, i64, u64)> = keys
            .all()
            .iter()
            .filter(|k| k.key.run == run && (first_item..sealed).contains(&k.key.item))
            .filter_map(|k| Some((k.key.item, k.at.0, k.key.ordinal?)))
            .collect();
        found.sort_unstable_by_key(|(_, _, ordinal)| *ordinal);
        let mut before = self.anchors.last().copied();
        let held = before.map(|b| b.item);
        for (item, at, key_ordinal) in found {
            if held.is_some_and(|h| item <= h) {
                continue;
            }
            if before.is_some_and(|b| item <= b.item || at <= b.at) {
                return Err(self.disagree());
            }
            // a key whose frame the tail has not placed yet is taken at a later look
            if self.tail.frames.last().is_none_or(|f| f.start < at) {
                break;
            }
            let Some(tail_ordinal) = self.tail.ordinal_of(at) else {
                return Err(self.disagree());
            };
            let base = *self.base.get_or_insert(key_ordinal.wrapping_sub(tail_ordinal));
            if key_ordinal.checked_sub(base) != Some(tail_ordinal) {
                return Err(self.disagree());
            }
            let anchor = Anchor { item, at, ordinal: tail_ordinal };
            self.anchors.push(anchor);
            self.tail.start_at(anchor);
            before = Some(anchor);
        }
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

/// Group `at.g` read with `file`, opened on the first read and looked at again where it has not seen the group's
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
    if frames.len() as u64 != at.upper.ordinal - at.first {
        return Err(disagree(run, track));
    }
    Ok(frames.into())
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
/// Opening reads the keys and the frames after the last anchor. A frame before it is in a group, the frames between
/// the two anchors about it, read when a call needs it and kept, the least recently used dropped past 1280 groups.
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
    /// The keys as last read: a refresh reads only those sealed since
    keys: Mutex<Option<Keys>>,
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
        let base = (file.first_item() == 0).then_some(0);
        let mut inner = Inner {
            place: file.place(),
            first_item: file.first_item(),
            items: file.items(),
            anchors: Vec::new(),
            base,
            kept: Kept::default(),
            first_start: None,
            tail: Tail::new(None),
            fault: None,
            away: None,
            failed: BTreeSet::new(),
        };
        let keys = ids.keys.map(|k| Keys::read(&store, run, k)).transpose()?;
        let last = match &keys {
            Some(keys) => open_at_last_anchor(&mut inner, &mut file, keys)?,
            None => None,
        };
        let (mut tail, mut placed) = (TailRead::new(file, last), Vec::new());
        tail.read_on(&mut placed)?;
        inner.grow(&tail, placed);
        if let Some(last) = inner.anchors.last()
            && inner.tail.frames.first().map(|f| f.start) != Some(last.at)
        {
            return Err(inner.disagree());
        }
        if let Some(keys) = &keys {
            inner.take_anchors(keys)?;
        }
        Ok(Self {
            store,
            run,
            ids,
            inner: Arc::new(Mutex::new(inner)),
            tail: Mutex::new(tail),
            keys: Mutex::new(keys),
            reading: Mutex::new(None),
            reader: Arc::new(Reader::default()),
            thread: Mutex::new(None),
            counts: Arc::new(Counts::default()),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("the frame index's lock is not poisoned")
    }

    fn kept(&self) -> MutexGuard<'_, Option<Keys>> {
        self.keys.lock().expect("the keys' lock is not poisoned")
    }

    /// Look at the store again and read the packets and keys sealed since; whether the index grew. Inside a
    /// [ReadView::read] while another thread is at it, nothing is read and the answer is false.
    pub fn refresh(&self) -> Result<bool, PacketTrackError> {
        if self.store.is_read_only() {
            self.store.refresh()?;
        }
        // taken out while they are read: a refresh beside this one reads them whole
        let mut keys = self.kept().take();
        match (&mut keys, self.ids.keys) {
            (Some(read), Some(track)) => {
                if let Err(e) = read.read_on(&self.store, self.run, track) {
                    if e.is_away() {
                        // none of them was taken: the next refresh reads on from those held
                        *self.kept() = keys;
                    }
                    return Err(e);
                }
            }
            (None, Some(track)) => keys = Some(Keys::read(&self.store, self.run, track)?),
            (_, None) => {}
        }
        let grew = self.place_on(keys.as_ref());
        *self.kept() = keys;
        grew
    }

    /// The packets sealed since placed, and the anchors among `keys` taken; whether the index grew.
    fn place_on(&self, keys: Option<&Keys>) -> Result<bool, PacketTrackError> {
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
        let read = &mut *read;
        let mut placed = Vec::new();
        let whole = match read.file.refresh(&self.store) {
            Ok(_) => read.read_on(&mut placed),
            Err(e) => Err(e),
        };
        let mut inner = self.inner();
        let before = inner.len();
        inner.grow(read, placed);
        whole?;
        inner.away = None;
        if let Some(keys) = keys {
            inner.take_anchors(keys)?;
        }
        Ok(inner.len() > before)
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

    /// Groups the `poll_` calls asked for that the reader thread has not begun to read.
    pub fn groups_asked(&self) -> usize {
        self.reader.asked()
    }

    /// Reads the groups the `poll_` calls miss on a thread of its own, the newest ask first, calling `ready` after
    /// each read that got its bytes; dropping the index stops and joins it. A call after the first replaces `ready` only. Until it is
    /// started, the asks wait.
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
                reader: Arc::clone(&self.reader),
                counts: Arc::clone(&self.counts),
            })?);
        }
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

    /// `look` answered, the group it needs read in the call where it is not kept; a failed read kept as the fault.
    fn blocking<T>(&self, look: impl Fn(&mut Inner) -> Look<T>) -> Option<T> {
        let at = {
            let mut inner = self.inner();
            match look(&mut inner) {
                Ok(v) => return v,
                Err(g) => inner.group_at(g).expect("a look misses a group before an anchor"),
            }
        };
        let read = read_group(
            &self.store,
            (self.run, self.ids.packets),
            &mut self.reading.lock().expect("no panic holds the reading file"),
            at,
        );
        self.counts.blocking.fetch_add(1, Ordering::Relaxed);
        let mut inner = self.inner();
        match read {
            Ok(frames) => {
                inner.keep(at, frames);
                look(&mut inner).expect("a look needs one group, kept now")
            }
            Err(e) => {
                inner.fail(e);
                None
            }
        }
    }

    /// `look` answered from memory; a group it needs is asked of the reader thread, none where its read failed.
    fn poll<T>(&self, look: impl FnOnce(&mut Inner) -> Look<T>) -> Poll<Option<T>> {
        let mut inner = self.inner();
        match look(&mut inner) {
            Ok(v) => Poll::Ready(v),
            Err(g) if inner.failed.contains(&g) => Poll::Ready(None),
            Err(g) => {
                drop(inner);
                self.reader.ask(g);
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

/// Anchors up to the last key whose ordinal the tail can start at, the tail started there, and the base known. The last
/// anchor, None without one.
fn open_at_last_anchor(inner: &mut Inner, file: &mut TrackFile, keys: &Keys) -> Result<Option<Anchor>, PacketTrackError> {
    let (run, _) = inner.place;
    let (first_item, sealed) = (inner.first_item, inner.items);
    let mut found: Vec<Anchor> = keys
        .all()
        .iter()
        .filter(|k| k.key.run == run && (first_item..sealed).contains(&k.key.item))
        .filter_map(|k| Some(Anchor { item: k.key.item, at: k.at.0, ordinal: k.key.ordinal? }))
        .collect();
    found.sort_unstable_by_key(|a| a.ordinal);
    if found.iter().zip(found.iter().skip(1)).any(|(a, b)| b.item <= a.item || b.at <= a.at) {
        return Err(inner.disagree());
    }
    let Some(&first) = found.first() else { return Ok(None) };
    // where the track's first packets were dropped, the frames before the first anchor count from its first packet:
    // group 0, read to count it and kept
    let base = if let Some(b) = inner.base {
        b
    } else {
        let group = read_between(file, None, first)?;
        let base = first.ordinal.checked_sub(group.len() as u64).ok_or_else(|| inner.disagree())?;
        inner.first_start = group.first().map(|f| f.start);
        inner.kept.put(0, group.into());
        base
    };
    inner.base = Some(base);
    for a in &mut found {
        a.ordinal = a.ordinal.checked_sub(base).ok_or_else(|| inner.disagree())?;
    }
    let last = *found.last().expect("one at least");
    inner.tail = Tail::new(Some(last));
    inner.anchors = found;
    Ok(Some(last))
}

impl FrameIndex for TapeFrames {
    fn len(&self) -> u64 {
        self.inner().len()
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.blocking(|i| i.frame(ordinal))
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.blocking(|i| i.ordinal_at(t.0))
    }

    fn poll_frame(&self, ordinal: u64) -> Poll<Option<FrameRef>> {
        self.poll(|i| i.frame(ordinal))
    }

    fn poll_ordinal_at(&self, t: Tick) -> Poll<Option<u64>> {
        self.poll(|i| i.ordinal_at(t.0))
    }

    fn keys_len(&self) -> u64 {
        self.inner().keys_len()
    }

    fn poll_key(&self, index: u64) -> Poll<Option<KeyRef>> {
        self.poll(|i| i.key(index))
    }

    fn poll_key_at(&self, t: Tick) -> Poll<Option<KeyRef>> {
        self.poll(|i| i.key_at(t.0))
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
