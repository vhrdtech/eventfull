//! [KeyTape]: a run's keys track read by parts, each a chunk where its chunks lie apart in time.
//!
//! The index of the store's files says where each chunk is and which ticks and items it holds, so what to read is known
//! before any key is. A run written live has thousands of small chunks of keys all over its project file: a reader that
//! needs the keys about a tick reads one or two of them.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{FrameType, Key, ProjectState, RunId, TrackId};
use eventfull_store::{HeldRelations, ItemsRead, RunReader, Store, TrackSnapshot};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::error::PacketTrackError;
use crate::keys::KeyAt;

/// Which of the two runs that hold a run's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Side {
    /// The run itself: its keys in order of their ticks.
    Run,
    /// Its backfill run: the keys that came late.
    Late,
}

/// The keys tracks of a run and of its backfill run, as the store held them at one moment.
pub(crate) enum KeySource {
    /// The run is written, or followed: what a snapshot holds.
    Live(Box<LiveKeys>),
    /// The run is closed: its files' reader.
    Closed(Box<HeldRelations>),
}

/// The keys of a run that is written or followed.
pub(crate) struct LiveKeys {
    /// The run's track
    run: Option<TrackSnapshot>,
    /// Whether the run has a backfill run
    has_late: bool,
    /// The backfill run's track, where that run has keys
    late: Option<TrackSnapshot>,
}

/// Items of a keys track that lie together: ticks and item numbers of one chunk, or of chunks whose ticks touch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct KeyPart {
    pub first_item: u64,
    /// Past its last item
    pub end_item: u64,
    pub first_tick: i64,
    /// Its last item's tick
    pub last_tick: i64,
}

/// What a read of a part gave.
#[derive(Debug)]
pub(crate) struct PartKeys {
    /// Its keys, less those a cut removed, in order of their ticks; those before a chunk that does not read.
    pub keys: Vec<KeyAt>,
    /// A chunk of it does not read.
    pub damaged: bool,
}

impl KeySource {
    /// The tracks `keys` of run `run` in `store` now.
    pub(crate) fn open(store: &Store, run: RunId, keys: TrackId) -> Result<Self, PacketTrackError> {
        let mut snap = store.snapshot()?;
        if let Some(mut r) = snap.runs.remove(&run) {
            let backfill = r.backfill.take();
            return Ok(Self::Live(Box::new(LiveKeys {
                run: r.tracks.remove(&keys),
                has_late: backfill.is_some(),
                late: backfill.and_then(|mut b| b.tracks.remove(&keys)),
            })));
        }
        Ok(Self::Closed(Box::new(store.read_relations(run)?)))
    }

    /// Whether the run has a backfill run.
    pub(crate) fn has_late(&self) -> bool {
        match self {
            Self::Live(live) => live.has_late,
            Self::Closed(held) => held.backfill().is_some(),
        }
    }

    fn live(&self, side: Side) -> Option<&TrackSnapshot> {
        match (self, side) {
            (Self::Live(live), Side::Run) => live.run.as_ref(),
            (Self::Live(live), Side::Late) => live.late.as_ref(),
            (Self::Closed(_), _) => None,
        }
    }

    /// The reader of `side`'s closed run, where it holds track `keys`.
    fn closed(&self, side: Side, keys: TrackId) -> Option<&RunReader> {
        let Self::Closed(held) = self else { return None };
        let reader = match side {
            Side::Run => Some(held.run()),
            Side::Late => held.backfill(),
        };
        reader.filter(|r| r.events.tracks().any(|(id, _)| id == keys))
    }

    /// The items of `side`'s track `keys` over `range`, all of them for None.
    pub(crate) fn items(
        &self,
        store: &Store,
        (side, keys): (Side, TrackId),
        range: Option<TickSpan>,
    ) -> Result<ItemsRead, PacketTrackError> {
        if let Some(t) = self.live(side) {
            return Ok(t.items(range, store.cache())?);
        }
        match self.closed(side, keys) {
            Some(r) => Ok(r.chain_of(keys).items(keys, range)?),
            None => Ok(ItemsRead { items: Vec::new(), stopped: None }),
        }
    }

    /// The parts of `side`'s track `keys` in order of their ticks, by the chunk index alone: no key is read.
    fn parts(&self, side: Side, keys: TrackId) -> Result<Vec<KeyPart>, PacketTrackError> {
        let mut chunks = Vec::new();
        if let Some(t) = self.live(side) {
            chunks.extend(t.sealed.iter().map(|c| KeyPart {
                first_item: c.first_item,
                end_item: c.first_item.saturating_add(c.count),
                first_tick: c.first_tick,
                last_tick: c.last_tick,
            }));
            if let (Some(first), Some(last)) = (t.open.starts.first(), t.open.starts.last()) {
                chunks.push(KeyPart {
                    first_item: t.sealed_items(),
                    end_item: t.len(),
                    first_tick: *first,
                    last_tick: *last,
                });
            }
        } else if let Some(r) = self.closed(side, keys) {
            chunks.extend(r.chain_of(keys).chunks(keys)?.iter().map(|c| KeyPart {
                first_item: c.first_item,
                end_item: c.end_item(),
                first_tick: c.first_tick,
                last_tick: c.last_tick,
            }));
        }
        Ok(apart(chunks))
    }
}

/// `chunks` in order of their ticks, those whose ticks touch made one part.
fn apart(mut chunks: Vec<KeyPart>) -> Vec<KeyPart> {
    chunks.sort_by_key(|c| (c.first_tick, c.first_item));
    let mut parts: Vec<KeyPart> = Vec::with_capacity(chunks.len());
    for c in chunks {
        match parts.last_mut().filter(|p| c.first_tick <= p.last_tick) {
            Some(p) => {
                p.first_item = p.first_item.min(c.first_item);
                p.end_item = p.end_item.max(c.end_item);
                p.last_tick = p.last_tick.max(c.last_tick);
            }
            None => parts.push(c),
        }
    }
    parts
}

/// The cuts of a run at one moment, and the items recorded then: they judge the items they saw first.
#[derive(Clone)]
struct Cuts {
    /// Items of the run's keys track and of its backfill run's when they were looked at
    seen: [u64; 2],
    /// A state of the run's cuts alone
    state: Arc<ProjectState>,
}

impl Cuts {
    fn of(store: &Store, run: RunId, seen: [u64; 2]) -> Self {
        let mut state = ProjectState::default();
        state.cuts = store.project().state().cuts;
        state.cuts.retain(|c, _| c.run == run);
        Self { seen, state: Arc::new(state) }
    }
}

/// A run's keys track by parts.
///
/// A key is judged by the cuts there were when a tape first saw it, so the keys read early and late from one tape, and
/// from those that [go on](Self::after) from it, are those one read of all of them would have given.
pub(crate) struct KeyTape {
    run: RunId,
    keys: TrackId,
    source: KeySource,
    parts: [Vec<KeyPart>; 2],
    /// Items recorded by either run
    seen: [u64; 2],
    /// The oldest first
    cuts: Vec<Cuts>,
}

impl KeyTape {
    /// The keys track `keys` of run `run` in `store`: its parts listed, none read.
    pub(crate) fn open(store: &Store, run: RunId, keys: TrackId) -> Result<Self, PacketTrackError> {
        let mut tape = Self::list(store, run, keys)?;
        tape.cuts = vec![Cuts::of(store, run, tape.seen)];
        Ok(tape)
    }

    fn list(store: &Store, run: RunId, keys: TrackId) -> Result<Self, PacketTrackError> {
        let source = KeySource::open(store, run, keys)?;
        let parts = [source.parts(Side::Run, keys)?, source.parts(Side::Late, keys)?];
        let seen = parts.each_ref().map(|p| p.iter().map(|p| p.end_item).max().unwrap_or(0));
        Ok(Self { run, keys, source, parts, seen, cuts: Vec::new() })
    }

    /// The track as `store` holds it now, the keys `self` saw judged as by `self`; None where none was added since.
    pub(crate) fn after(&self, store: &Store) -> Result<Option<Self>, PacketTrackError> {
        let now = Self::list(store, self.run, self.keys)?;
        if now.seen == self.seen && now.has_late() == self.has_late() {
            return Ok(None);
        }
        Ok(Some(self.judge(store, now)))
    }

    /// The track listed again, where a read of a part failed because its file was written anew.
    pub(crate) fn again(&self, store: &Store) -> Result<Self, PacketTrackError> {
        Ok(self.judge(store, Self::list(store, self.run, self.keys)?))
    }

    fn judge(&self, store: &Store, mut now: Self) -> Self {
        now.cuts.clone_from(&self.cuts);
        let newest = Cuts::of(store, self.run, now.seen);
        match now.cuts.last_mut().filter(|c| c.state.cuts == newest.state.cuts) {
            Some(last) => last.seen = newest.seen,
            None => now.cuts.push(newest),
        }
        now
    }

    pub(crate) fn has_late(&self) -> bool {
        self.source.has_late()
    }

    /// The parts of `side`, in order of their ticks.
    pub(crate) fn parts(&self, side: Side) -> &[KeyPart] {
        match side {
            Side::Run => &self.parts[0],
            Side::Late => &self.parts[1],
        }
    }

    /// Items `side`'s track holds, cut or not.
    pub(crate) fn seen(&self, side: Side) -> u64 {
        match side {
            Side::Run => self.seen[0],
            Side::Late => self.seen[1],
        }
    }

    /// Whether a cut removed item `ordinal` of `side`, at `at`.
    fn is_cut(&self, side: Side, at: Tick, ordinal: u64) -> bool {
        let sees = |c: &&Cuts| {
            ordinal
                < match side {
                    Side::Run => c.seen[0],
                    Side::Late => c.seen[1],
                }
        };
        let Some(cuts) = self.cuts.iter().find(sees).or(self.cuts.last()) else {
            return false;
        };
        match side {
            Side::Run => cuts.state.removed(self.run, self.keys, at, ordinal).is_some(),
            Side::Late => cuts.state.removed_late(self.run, self.keys, at, ordinal).is_some(),
        }
    }

    /// The keys of `part` of `side`.
    pub(crate) fn read(&self, store: &Store, side: Side, part: KeyPart) -> Result<PartKeys, PacketTrackError> {
        let ticks = TickSpan::new(Tick(part.first_tick), Tick(part.last_tick.saturating_add(1)));
        let read = self.source.items(store, (side, self.keys), ticks)?;
        let mut keys = Vec::with_capacity(read.items.len());
        for i in &read.items {
            let at = Tick(i.start);
            if !(part.first_item..part.end_item).contains(&i.ordinal) || self.is_cut(side, at, i.ordinal) {
                continue;
            }
            let key = Key::from_ww_bytes(&i.payload).map_err(PacketTrackError::Decode)?;
            keys.push(KeyAt { at, key });
        }
        Ok(PartKeys { keys, damaged: read.stopped.is_some() })
    }

    /// Every late key, up to the first that does not read.
    pub(crate) fn read_late(&self, store: &Store) -> Result<Vec<KeyAt>, PacketTrackError> {
        let mut keys = Vec::new();
        for part in self.parts(Side::Late) {
            let read = self.read(store, Side::Late, *part)?;
            keys.extend(read.keys);
            if read.damaged {
                break;
            }
        }
        Ok(keys)
    }
}

/// The IDR pictures about a tick, the parts of the keys that name them read as they are asked for and kept.
pub(crate) struct SeekKeys {
    tape: KeyTape,
    read: BTreeMap<(Side, KeyPart), Vec<KeyAt>>,
}

impl SeekKeys {
    pub(crate) fn open(store: &Store, run: RunId, keys: TrackId) -> Result<Self, PacketTrackError> {
        Ok(Self { tape: KeyTape::open(store, run, keys)?, read: BTreeMap::new() })
    }

    /// Look at the store again for keys added since.
    pub(crate) fn read_on(&mut self, store: &Store) -> Result<(), PacketTrackError> {
        if let Some(tape) = self.tape.after(store)? {
            self.tape = tape;
            let tape = &self.tape;
            self.read.retain(|(side, part), _| tape.parts(*side).contains(part));
        }
        Ok(())
    }

    /// The first IDR picture `is_it` takes of `side`'s `parts`, each read in the order given, its keys by `within`.
    fn find<'a>(
        &mut self,
        store: &Store,
        side: Side,
        parts: impl Iterator<Item = &'a KeyPart>,
        within: impl Fn(&[KeyAt]) -> Option<KeyAt>,
    ) -> Result<Option<KeyAt>, PacketTrackError> {
        for part in parts {
            let keys = match self.read.entry((side, *part)) {
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::btree_map::Entry::Vacant(e) => e.insert(self.tape.read(store, side, *part)?.keys),
            };
            if let Some(found) = within(keys) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// The last IDR picture that shows at or before `at`.
    pub(crate) fn idr_at_or_before(&mut self, store: &Store, at: Tick) -> Result<Option<KeyAt>, PacketTrackError> {
        let mut best: Option<KeyAt> = None;
        for side in [Side::Run, Side::Late] {
            let parts = self.tape.parts(side).to_vec();
            let n = parts.partition_point(|p| p.first_tick <= at.0);
            let last = |keys: &[KeyAt]| keys.iter().rev().find(|k| k.at <= at && is_idr(k)).copied();
            let found = self.find(store, side, parts.iter().take(n).rev(), last)?;
            best = [best, found].into_iter().flatten().max_by_key(|k| (k.at, k.key.item));
        }
        Ok(best)
    }

    /// The first IDR picture that shows after `at`.
    pub(crate) fn idr_after(&mut self, store: &Store, at: Tick) -> Result<Option<KeyAt>, PacketTrackError> {
        let mut best: Option<KeyAt> = None;
        for side in [Side::Run, Side::Late] {
            let parts = self.tape.parts(side).to_vec();
            let n = parts.partition_point(|p| p.last_tick <= at.0);
            let first = |keys: &[KeyAt]| keys.iter().find(|k| k.at > at && is_idr(k)).copied();
            let found = self.find(store, side, parts.iter().skip(n), first)?;
            best = [best, found].into_iter().flatten().min_by_key(|k| (k.at, k.key.item));
        }
        Ok(best)
    }
}

fn is_idr(k: &KeyAt) -> bool {
    k.key.frame_type == FrameType::Idr
}
