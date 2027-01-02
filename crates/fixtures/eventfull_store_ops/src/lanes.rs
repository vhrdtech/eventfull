//! The items of lanes with their stamps (CORE-288), over random histories: runs put over each other, late items, gaps, undo,
//! runs hidden, pruned and compacted, in a file, in memory and in a store that follows the file.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use eventfull_core::{ClockSpan, FactRef, RunId, TrackId};
use eventfull_store::{
    Aborted, Apart, ClockRanges, CloseAs, EventsWriter, Follow, Hole, ItemsAsk, ItemsPage, LaneAsk, LaneEnd, LaneItems, LaneItemsLimits,
    LaneRanges, LaneStamp, LaneTrack, MemoryBound, Store, StoreError, StoreOptions, StoreWriter, TimelineItem, TimelineTrack,
};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::{Bytes, Count, Nanos};

use crate::drive::{host, options, record, track_def};

/// Most operations of a sequence that are applied.
pub const LANE_OPS_MAX: usize = 64;

/// Most runs of a sequence.
pub const LANE_RUNS_MAX: usize = 6;

/// The tracks every run writes.
pub const LANE_TRACKS: usize = 2;

/// The ranges asked for, in no order, some overlapping, some instants.
const RANGES: [(i64, i64); 9] = [
    (200, 260),
    (0, 5),
    (7, 7),
    (9, 40),
    (41, 60),
    (40, 41),
    (100, 100),
    (250, 300),
    (350, 1000),
];

/// One operation; a run is named modulo those begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneOp {
    Begin,
    /// Push `count` items from `start` on, each `len` long in a track of spans.
    Push {
        run: u8,
        track: u8,
        start: u16,
        len: u8,
        count: u8,
    },
    /// Nothing is recorded for `len` ticks from `start` on.
    Gap {
        run: u8,
        track: u8,
        start: u16,
        len: u8,
    },
    Seal {
        run: u8,
    },
    Close {
        run: u8,
    },
    Reopen {
        run: u8,
    },
    /// Put the run over the others, on some ticks alone or on all.
    Put {
        run: u8,
        part: Option<(u16, u8)>,
    },
    /// Take back the put made `back` before the newest.
    Withdraw {
        back: u8,
    },
    Delete {
        run: u8,
    },
    Restore {
        run: u8,
    },
    Undo,
    Redo,
    Prune {
        run: u8,
        track: u8,
    },
    Cut,
    Compact,
}

/// What a sequence did, over its stores.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LanesSeen {
    /// Lanes answered by their stamp.
    pub same: u64,
    /// Lanes read again as their stamp moved.
    pub moved: u64,
    /// Lanes that gave a hole.
    pub with_holes: u64,
    /// Lanes that showed several runs.
    pub merged: u64,
    /// Operations the store refused.
    pub refused: u64,
}

/// An answer that is not as the store's timeline reads, or a stamp that stood while the items moved.
#[derive(Debug)]
pub enum LanesMismatch {
    Scratch(std::io::Error),
    Store(Box<StoreError>),
    Differs {
        after: Option<LaneOp>,
        store: &'static str,
        why: String,
    },
}

impl From<StoreError> for LanesMismatch {
    fn from(e: StoreError) -> Self {
        Self::Store(Box::new(e))
    }
}

/// What was given of a lane.
struct Given {
    items: Vec<TimelineItem>,
    holes: Vec<Hole>,
    end: Option<LaneEnd>,
}

/// Asks one store for its lanes again and again, and keeps what every stamp stood for.
pub(crate) struct LaneAsker {
    lanes: LaneItems,
    clock: ClockKey,
    /// By question, lane and stamp, the hash of the items and holes given with it
    stood_for: BTreeMap<(usize, LaneTrack, [u8; 16]), u64>,
    /// The newest stamp of each question and lane
    newest: BTreeMap<(usize, LaneTrack), LaneStamp>,
    /// Lanes asked before: one that shows nothing any more is asked on
    known: BTreeSet<LaneTrack>,
    pub(crate) seen: LanesSeen,
}

/// The time of every ask: nothing is let go of for its age.
const NOW: Nanos<u64> = Nanos::new(0);

impl LaneAsker {
    /// One of `store`, its pages of `page_items` items at most.
    pub(crate) fn new(store: &Store, page_items: u32) -> Self {
        let limits = LaneItemsLimits {
            page_items_max: Count::new(page_items),
            page_bytes_max: Bytes::new(u64::from(page_items) * 1024),
            ..LaneItemsLimits::default()
        };
        Self {
            lanes: store.lane_items(limits),
            clock: host().key(),
            stood_for: BTreeMap::new(),
            newest: BTreeMap::new(),
            known: BTreeSet::new(),
            seen: LanesSeen::default(),
        }
    }

    /// Ask for every lane of `store` and for `pinned` runs: each answer is what the timeline reads now, a stamp given before
    /// stands for the same items, and a lane asked with its stamp is answered the same exactly where the stamp stands.
    pub(crate) fn check(&mut self, store: &Store, pinned: &[LaneTrack]) -> Result<(), String> {
        let timeline = store.timeline().map_err(|e| format!("timeline: {e}"))?;
        self.known.extend(timeline.lanes().chain(pinned.iter().copied()));
        let lanes: Vec<LaneTrack> = self.known.iter().copied().collect();
        let spans: Vec<TickSpan> = RANGES.iter().filter_map(|(a, b)| TickSpan::new(Tick(*a), Tick(*b))).collect();
        let questions = [None, Some(spans)];
        for (q, ranges) in questions.iter().enumerate() {
            let plain: Vec<LaneAsk> = lanes.iter().map(|l| LaneAsk::from(*l)).collect();
            let given = self.ask(plain, ranges.as_deref())?;
            let with_stamps = lanes.iter().map(|l| LaneAsk { lane: *l, stamp: self.newest.get(&(q, *l)).copied() }).collect();
            let again = self.ask(with_stamps, ranges.as_deref())?;
            for ((lane, given), again) in lanes.iter().zip(&given).zip(&again) {
                let at = |why: String| format!("{lane:?}, question {q}: {why}");
                if lane.run.is_none() {
                    let track = timeline.lane(*lane);
                    self.fits(track, given, ranges.as_deref()).map_err(at)?;
                }
                self.stamp_stands((q, *lane), given, again).map_err(at)?;
            }
        }
        if self.lanes.held() > 0 {
            return Err(format!("{} asks held after their last page", self.lanes.held()));
        }
        Ok(())
    }

    /// Every page of an ask, joined by lane.
    fn ask(&self, lanes: Vec<LaneAsk>, ranges: Option<&[TickSpan]>) -> Result<Vec<Given>, String> {
        let mut all: Vec<Given> = lanes.iter().map(|_| Given { items: Vec::new(), holes: Vec::new(), end: None }).collect();
        let ranges = ranges.map_or(LaneRanges::All, |r| LaneRanges::Of(vec![ClockRanges { clock: self.clock, ranges: r.to_vec() }]));
        let ask = ItemsAsk { lanes, apart: Apart::new(), ranges };
        let refused = |e: eventfull_store::ItemsRefused| format!("refused: {e}");
        let mut page: ItemsPage = self.lanes.ask(&ask, NOW).map_err(refused)?;
        let version = page.version;
        loop {
            if page.version != version {
                return Err(format!("a page of version {} after one of {version}", page.version));
            }
            for part in page.parts {
                let lane = all.get_mut(part.lane as usize).ok_or("a lane nobody asked for")?;
                if lane.end.is_some() {
                    return Err("a part after the lane's end".into());
                }
                lane.items.extend(part.items);
                lane.holes.extend(part.holes);
                lane.end = part.end;
            }
            let Some(next) = page.next else { break };
            page = self.lanes.page(&next, NOW).map_err(refused)?;
        }
        if all.iter().any(|g| g.end.is_none()) {
            return Err("a lane without an end".into());
        }
        Ok(all)
    }

    /// Whether `given` is what `track` reads in `ranges`.
    fn fits(
        &mut self,
        track: Result<std::sync::Arc<TimelineTrack>, StoreError>,
        given: &Given,
        ranges: Option<&[TickSpan]>,
    ) -> Result<(), String> {
        let track = match (track, &given.end) {
            (Err(_), Some(LaneEnd::Failed { .. })) => return Ok(()),
            (Err(e), end) => return Err(format!("{end:?}, the timeline does not read: {e}")),
            (Ok(track), _) => track,
        };
        if !matches!(given.end, Some(LaneEnd::Whole(_))) {
            return Err(format!("ended {:?}", given.end));
        }
        // ticks of no known clock are in no range: its holes are told whole
        let ranges = ranges.filter(|_| track.clock.is_some());
        let reads = match ranges {
            None => vec![track.items(None)],
            Some(ranges) => ranges.iter().map(|r| track.items(Some(*r))).collect(),
        };
        let mut want = BTreeMap::new();
        let mut holes = Vec::new();
        for (i, read) in reads.into_iter().enumerate() {
            let read = read.map_err(|e| format!("the timeline read: {e}"))?;
            want.extend(read.items.into_iter().map(|i| ((i.start, i.name), i)));
            let range = ranges.and_then(|r| r.get(i)).copied();
            holes.extend(read.holes.into_iter().map(|h| (range, h)));
        }
        if given.items.windows(2).any(|w| matches!(w, [a, b] if a.start > b.start)) {
            return Err("out of order of start".into());
        }
        let got: BTreeMap<_, _> = given.items.iter().map(|i| ((i.start, i.name), i)).collect();
        if got.len() != given.items.len() {
            return Err("an item was given twice".into());
        }
        if !got.values().copied().eq(want.values()) {
            return Err(format!("items {got:?}, the timeline reads {want:?}"));
        }
        self.seen.with_holes += u64::from(!given.holes.is_empty());
        self.seen.merged += u64::from(given.items.iter().any(|i| given.items.first().is_some_and(|f| f.layer != i.layer)));
        same_holes(&given.holes, &holes, ranges)
    }

    /// Whether the stamp of `given` and those given before for the question and lane `of` stand for what they stood for, and
    /// `again`, asked with the newest stamp, says so.
    fn stamp_stands(&mut self, of: (usize, LaneTrack), given: &Given, again: &Given) -> Result<(), String> {
        let Some(LaneEnd::Whole(stamp)) = given.end else { return Ok(()) };
        let hash = hash_of(given);
        let before = self.newest.insert(of, stamp);
        if self.stood_for.insert((of.0, of.1, stamp.0), hash).is_some_and(|was| was != hash) {
            return Err(format!("{stamp:?} stood for other items before"));
        }
        match again.end {
            Some(LaneEnd::Same(s)) if before == Some(stamp) && s == stamp => {
                self.seen.same += 1;
                if again.items.is_empty() && again.holes.is_empty() {
                    Ok(())
                } else {
                    Err("items beside the same stamp".into())
                }
            }
            Some(LaneEnd::Whole(s)) if before != Some(stamp) && s == stamp => {
                self.seen.moved += u64::from(before.is_some());
                if hash_of(again) == hash {
                    Ok(())
                } else {
                    Err("two reads at once differ".into())
                }
            }
            ref end => Err(format!("{end:?} with stamp {before:?}, which is {stamp:?} now")),
        }
    }
}

fn hash_of(given: &Given) -> u64 {
    let mut h = DefaultHasher::new();
    for i in &given.items {
        (i.name, i.layer, i.start, i.end, i.flags, &i.payload, i.suspect).hash(&mut h);
    }
    format!("{:?}", given.holes).hash(&mut h);
    h.finish()
}

/// Whether the holes `got` tell the same of each tick of `ranges` as `want`, read range by range.
fn same_holes(got: &[Hole], want: &[(Option<TickSpan>, Hole)], ranges: Option<&[TickSpan]>) -> Result<(), String> {
    let holds = |s: TickSpan, t: Tick| s.contains(t) || (s.is_instant() && s.start() == t);
    let in_ranges = |t: Tick| ranges.is_none_or(|r| r.iter().any(|r| holds(*r, t)));
    let spans = got
        .iter()
        .map(|h| h.span)
        .chain(want.iter().map(|(_, h)| h.span))
        .chain(ranges.into_iter().flatten().copied());
    let ticks: BTreeSet<Tick> = spans.flat_map(|s| [s.start(), s.end(), Tick(s.start().0.saturating_add(1))]).collect();
    for t in ticks {
        let name = |h: &Hole| format!("{:?} {:?} {:?}", h.layer, h.run, h.why);
        let told: Vec<String> = got.iter().filter(|h| holds(h.span, t)).map(name).collect();
        let is_read = |r: Option<TickSpan>| r.is_none_or(|r| holds(r, t));
        let wanted: BTreeSet<String> = want.iter().filter(|(r, h)| is_read(*r) && holds(h.span, t)).map(|(_, h)| name(h)).collect();
        let once: BTreeSet<String> = told.iter().cloned().collect();
        if once != wanted || (!told.is_empty() && !in_ranges(t)) {
            return Err(format!("at tick {} the holes {told:?}, the timeline's {wanted:?}", t.0));
        }
    }
    Ok(())
}

struct LaneRun {
    id: RunId,
    writer: Option<StoreWriter>,
    handles: Vec<Option<EventsWriter>>,
    pushed: u32,
}

/// A store, and one that follows its file.
struct Driven {
    name: &'static str,
    runs: Vec<LaneRun>,
    puts: Vec<FactRef>,
    asker: LaneAsker,
    follower: Option<(Store, LaneAsker)>,
    store: Store,
    _dir: tempfile::TempDir,
}

/// The ids of the tracks that every run writes: the second one of spans.
fn track_ids() -> [TrackId; LANE_TRACKS] {
    [0, 1].map(|t| eventfull_store::describe::track_def_id(&track_def(0, t, (1, 1), t == 1)))
}

/// Apply `ops` to a store in a file, beside one that follows it, and to one in memory: after each, every lane is asked for.
pub fn check_lanes(ops: &[LaneOp]) -> Result<LanesSeen, LanesMismatch> {
    let mut all = LanesSeen::default();
    for in_memory in [false, true] {
        let mut driven = Driven::new(in_memory)?;
        for &op in ops.iter().take(LANE_OPS_MAX) {
            driven.asker.seen.refused += u64::from(driven.apply(op).is_err());
            driven.look(Some(op))?;
        }
        for s in [Some(driven.asker.seen), driven.follower.as_ref().map(|(_, a)| a.seen)].into_iter().flatten() {
            all.same += s.same;
            all.moved += s.moved;
            all.with_holes += s.with_holes;
            all.merged += s.merged;
            all.refused += s.refused;
        }
    }
    Ok(all)
}

impl Driven {
    fn new(in_memory: bool) -> Result<Self, LanesMismatch> {
        let dir = crate::drive::scratch().map_err(LanesMismatch::Scratch)?;
        let path = dir.path().join("p.wwt");
        let (store, follower) = if in_memory {
            (Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 30))?, None)
        } else {
            let store = Store::open(&path, StoreOptions::deterministic())?;
            let follower = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh)?;
            let asker = LaneAsker::new(&follower, 3);
            (store, Some((follower, asker)))
        };
        Ok(Self {
            name: if in_memory { "memory" } else { "file" },
            runs: Vec::new(),
            puts: Vec::new(),
            asker: LaneAsker::new(&store, 3),
            follower,
            store,
            _dir: dir,
        })
    }

    fn look(&mut self, after: Option<LaneOp>) -> Result<(), LanesMismatch> {
        // the first run is read by itself too, shown or not
        let first = self.runs.first().map(|r| r.id);
        let pinned: Vec<LaneTrack> = first.iter().flat_map(|r| track_ids().map(|t| LaneTrack::of(t).pinned(*r))).collect();
        let store = self.name;
        self.asker.check(&self.store, &pinned).map_err(|why| LanesMismatch::Differs { after, store, why })?;
        if let Some((follower, asker)) = &mut self.follower {
            follower.refresh()?;
            let why = asker.check(follower, &[]);
            why.map_err(|why| LanesMismatch::Differs { after, store: "follower", why })?;
        }
        Ok(())
    }

    fn run(&mut self, run: u8) -> Option<&mut LaneRun> {
        let n = self.runs.len();
        self.runs.get_mut(usize::from(run).checked_rem(n)?)
    }

    /// Do `op`; the store may refuse it, and the answers are the timeline's all the same.
    fn apply(&mut self, op: LaneOp) -> Result<(), StoreError> {
        let id = |s: &mut Self, run| s.run(run).map(|r| r.id);
        match op {
            LaneOp::Begin if self.runs.len() < LANE_RUNS_MAX => self.begin()?,
            LaneOp::Begin => {}
            LaneOp::Push { .. } | LaneOp::Gap { .. } | LaneOp::Seal { .. } | LaneOp::Close { .. } => self.write(op)?,
            LaneOp::Reopen { .. } | LaneOp::Put { .. } | LaneOp::Withdraw { .. } | LaneOp::Delete { .. } | LaneOp::Restore { .. } => {
                self.show(op)?;
            }
            LaneOp::Undo => self.store.undo().map(drop)?,
            LaneOp::Redo => self.store.redo().map(drop)?,
            LaneOp::Prune { run, track } => {
                let Some(run) = id(self, run) else { return Ok(()) };
                let [a, b] = track_ids();
                self.store.prune_track(run, if track % 2 == 0 { a } else { b }).map(drop)?;
            }
            LaneOp::Cut => self.store.cut()?,
            LaneOp::Compact => self.store.compact().map(drop)?,
        }
        Ok(())
    }

    /// An operation on the writer of a run.
    fn write(&mut self, op: LaneOp) -> Result<(), StoreError> {
        match op {
            LaneOp::Push { run, track, start, len, count } => {
                let Some(r) = self.run(run) else { return Ok(()) };
                let track = usize::from(track) % LANE_TRACKS;
                let LaneRun { handles, pushed, .. } = r;
                let Some(h) = handles.get_mut(track).and_then(Option::as_mut) else {
                    return Ok(());
                };
                for i in 0..i64::from(count % 8) {
                    let at = i64::from(start) + 3 * i;
                    *pushed += 1;
                    let end = at + if track == 1 { i64::from(len) } else { 0 };
                    h.push(Tick(at), Tick(end), 0, &pushed.to_le_bytes())?;
                }
            }
            LaneOp::Gap { run, track, start, len } => {
                let Some(r) = self.run(run) else { return Ok(()) };
                let Some(h) = r.handles.get_mut(usize::from(track) % LANE_TRACKS).and_then(Option::as_mut) else {
                    return Ok(());
                };
                let start = i64::from(start);
                let over = TickSpan::new(Tick(start), Tick(start + i64::from(len) + 1)).expect("ordered");
                h.gap_over(over)?;
            }
            LaneOp::Seal { run } => self.run(run).and_then(|r| r.writer.as_ref()).map_or(Ok(()), |w| w.seal_all())?,
            LaneOp::Close { run } => {
                let Some(r) = self.run(run) else { return Ok(()) };
                r.handles.iter_mut().for_each(|h| *h = None);
                if let Some(mut w) = r.writer.take() {
                    w.close(CloseAs::Closed)?;
                }
            }
            _ => unreachable!("not of a run's writer"),
        }
        Ok(())
    }

    /// A run opened again, or what the layers show.
    fn show(&mut self, op: LaneOp) -> Result<(), StoreError> {
        let id = |s: &mut Self, run| s.run(run).map(|r| r.id);
        match op {
            LaneOp::Reopen { run } => {
                let Some(run) = id(self, run) else { return Ok(()) };
                let w = self.store.reopen(run, options())?;
                let r = self.runs.iter_mut().find(|r| r.id == run).expect("found above");
                r.handles = track_ids().iter().map(|t| w.track_number(*t).and_then(|n| w.events(n))).collect();
                r.writer = Some(w);
            }
            LaneOp::Put { run, part } => {
                let Some(run) = id(self, run) else { return Ok(()) };
                let range = part.and_then(|(start, len)| {
                    let start = i64::from(start);
                    let span = TickSpan::new(Tick(start), Tick(start + i64::from(len) + 1))?;
                    Some(ClockSpan { clock: host().key(), span })
                });
                self.puts.push(self.store.put(run, &track_ids(), range, Aborted::Allow)?);
            }
            LaneOp::Withdraw { back } => {
                let Some(at) = self.puts.len().checked_sub(1 + usize::from(back)) else {
                    return Ok(());
                };
                self.store.withdraw(self.puts.remove(at), &track_ids())?;
            }
            LaneOp::Delete { run } => id(self, run).map_or(Ok(()), |r| self.store.delete_run(r))?,
            LaneOp::Restore { run } => id(self, run).map_or(Ok(()), |r| self.store.restore_run(r))?,
            _ => unreachable!("not of what the layers show"),
        }
        Ok(())
    }

    fn begin(&mut self) -> Result<(), StoreError> {
        let mut w = self.store.begin_run(&record(self.runs.len()), options())?;
        let clock = w.add_clock(&host())?;
        let mut handles = Vec::new();
        for t in 0..LANE_TRACKS {
            let def = track_def(0, t, (w.next_track_number()?, clock), t == 1);
            handles.push(Some(w.add_events_track(&def)?));
        }
        self.runs.push(LaneRun { id: w.id(), writer: Some(w), handles, pushed: 0 });
        Ok(())
    }
}
