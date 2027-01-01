//! The receiving end.

mod assemble;
pub(crate) mod check;
mod given;
mod owner;
pub(crate) mod texts;

use std::collections::{BTreeMap, BTreeSet};

use eventfull_feed_api::{
    Bad, BlockPartOwned, DefinePartOwned, EndOwned, FrameOwned, Gap, Input, Late, Limits, Mark, Next, Part, Position, RunId,
};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_self::signature::{SIGNATURE_LEN, api_hash};
use ww_tape::{ClockOrigin, Definitions, Describe, DescribeError, DescribeOwned, ItemNum, SeriesGrid, Slot, TrackDefOwned, TrackNum};

use crate::bank_place::BankPlace;
use crate::batch::News;
use crate::error::{Fault, Place, Wrong};
use crate::form::{TrackForm, TrackShape};
use crate::levels::LevelsBatch;
use assemble::{Assembly, Unfinished, size, wide};
use given::Given;
use owner::FalseOwner;

/// Puts frames together and checks them against what came before.
///
/// It keeps where each track goes on, so a feed whose link broke goes on without an item twice or left out in silence.
/// A block is given whole or not at all. After a [Fault] the feed is over: every
/// frame is refused until it begins again.
#[derive(Debug)]
pub struct Receiver {
    limits: Limits,
    side: Side,
    tracks: BTreeMap<TrackNum, Track>,
    /// The tracks whose run was left, not said yet
    left: BTreeSet<TrackNum>,
    /// What the last frame said after what was given of it
    waiting: Option<News>,
    definitions: Definitions,
    /// The bytes of the definitions of this attach, without maps replaced
    defined: usize,
    /// The definitions over all attaches of this run
    given: Given,
    /// The runs whose items an output may say it has, beside its own: the inputs of this attach
    sources: BTreeSet<RunId>,
    /// How many runs define here
    runs: usize,
    defining: Option<Assembly>,
    /// A clock that starts an epoch: a definition only together with its link to the epoch before, which is next
    unlinked: Option<Vec<u8>>,
    unfinished: Unfinished,
    stage: Stage,
}

/// Whether frames are taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// Not begun yet.
    Ahead,
    Open,
    /// The other side said that nothing follows.
    Finished,
    /// It broke the contract.
    Broken,
}

/// Which way the frames go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    /// Into a module: the attach names every track.
    Inputs,
    /// Out of a module: a track of this run is there once it is defined.
    Output(RunId),
}

#[derive(Debug)]
struct Track {
    run: RunId,
    /// Where it started: as long as this is the next item, no item and no gap has come
    first_item: ItemNum,
    next_item: ItemNum,
    /// The start of the last item, kept over a resume
    last_tick: Option<i64>,
    /// Every item before it has come, kept over a resume
    mark: Option<i64>,
    /// The last mark of this attach
    said: Option<i64>,
    /// How many items came too late, kept over a resume
    late: u64,
    /// The last such count of this attach
    late_said: u64,
    /// The grid of the last samples, kept over a resume
    grid: Option<SeriesGrid>,
    /// How far a bank is, kept over a resume
    bank: BankPlace,
    /// None until its first definition came, kept over a resume
    known: Option<Known>,
    /// Whether its definition came in this attach
    defined: bool,
    part: Option<Assembly>,
    /// Whether its end came in this attach
    ended: bool,
    /// Whether its end was given, kept over a resume: it is news once, and nothing of the track is news after it
    end_given: bool,
}

/// What a track is, by its definition.
#[derive(Debug, PartialEq, Eq)]
struct Known {
    form: TrackForm,
    /// Whether it asks to be written twice, which the record held does not say
    twice: bool,
    /// The hash of its record
    record: [u8; SIGNATURE_LEN],
    /// The hash of the record of its clock. The maps of the clock may grow, so nothing is kept of them
    clock: [u8; SIGNATURE_LEN],
}

impl Track {
    fn new(run: RunId, first_item: ItemNum) -> Self {
        Self {
            run,
            first_item,
            next_item: first_item,
            last_tick: None,
            mark: None,
            said: None,
            late: 0,
            late_said: 0,
            grid: None,
            bank: BankPlace::default(),
            known: None,
            defined: false,
            part: None,
            ended: false,
            end_given: false,
        }
    }

    /// Where it goes on. What was held back at the end of a bank's last block comes again from there.
    fn goes_on(&mut self) -> (ItemNum, Option<Tick>) {
        self.next_item = ItemNum::new(self.next_item.get().saturating_sub(self.bank.resume()));
        (self.next_item, self.bank.known_to())
    }

    /// The same track at the start of an attach.
    fn again(self) -> Self {
        Self {
            said: None,
            late_said: 0,
            defined: false,
            part: None,
            ended: false,
            ..self
        }
    }

    /// Starts at `first_item` when that is later and nothing has come yet; whether it does. A track is attached before its
    /// first item is there, so only a later attach knows the number of that item.
    fn start_later(&mut self, first_item: ItemNum) -> bool {
        let nothing = self.next_item == self.first_item && self.bank.known_to().is_none();
        let later = nothing && !self.end_given && first_item > self.next_item;
        if later {
            (self.first_item, self.next_item) = (first_item, first_item);
        }
        later
    }
}

impl Track {
    fn is_bank(&self) -> bool {
        self.known.as_ref().is_some_and(|k| matches!(k.form.shape, TrackShape::Levels(_)))
    }
}

impl Receiver {
    /// A receiver that takes at most `limits`. It takes no frame before [Self::begin_inputs] or [Self::begin_output].
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            side: Side::Inputs,
            tracks: BTreeMap::new(),
            left: BTreeSet::new(),
            waiting: None,
            definitions: Definitions::new(),
            defined: 0,
            given: Given::default(),
            sources: BTreeSet::new(),
            runs: 1,
            defining: None,
            unlinked: None,
            unfinished: Unfinished::default(),
            stage: Stage::Ahead,
        }
    }

    /// The most it takes, for the other side to send within.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The definitions of this attach.
    ///
    /// A track among them never asks to be written twice, as its [News::Define] may.
    pub fn definitions(&self) -> &Definitions {
        &self.definitions
    }

    /// Starts to receive `inputs`, or goes on: where, for each track whose run it holds items of. A track not among them
    /// is forgotten. One that holds no item yet goes along when its first item is a later one now, and is not named.
    ///
    /// The maps that take the place of another are counted on until a run comes in that was not there before.
    pub fn begin_inputs(&mut self, inputs: &[Input]) -> Vec<Position> {
        let runs: BTreeSet<RunId> = inputs.iter().map(|input| input.run).collect();
        let goes_on = self.side == Side::Inputs && runs.iter().all(|run| self.tracks.values().any(|t| t.run == *run));
        if goes_on {
            self.given.forget_definitions();
            // what a run replaced that is left out now counts on, and so does its share
            self.runs = self.runs.max(runs.len());
        } else {
            self.given = Given::default();
            self.runs = runs.len().max(1);
        }
        self.begin(Side::Inputs);
        self.sources.clear();
        let mut held = std::mem::take(&mut self.tracks);
        let mut positions = Vec::new();
        for input in inputs {
            let same = held.get(&input.track).is_some_and(|t| t.run == input.run);
            let mut same = same.then(|| held.remove(&input.track)).flatten();
            if let Some(t) = &mut same
                && !t.start_later(input.first_item)
            {
                let (next_item, known_to) = t.goes_on();
                positions.push(Position { track: input.track, run: input.run, next_item, known_to });
            }
            let track = same.map_or_else(|| Track::new(input.run, input.first_item), Track::again);
            self.tracks.insert(input.track, track);
        }
        self.leave(held);
        positions
    }

    /// Starts to receive what comes out as `run`, or goes on: where, for each track it holds items of. Another run than
    /// before starts from nothing.
    ///
    /// `inputs` are the runs that the module was given in this attach. Each definition of a track names as its owner no
    /// run, `run` or one of them; another is refused. A track goes on by its definition sent again, which holds for the
    /// attaches after it too: one that came before and names a run that is no input any more is refused then.
    ///
    /// The limits of definitions hold for all attaches of `run` together: one sent again counts once.
    pub fn begin_output(&mut self, run: RunId, inputs: &[RunId]) -> Vec<Next> {
        if self.side != Side::Output(run) {
            self.given = Given::default();
        }
        self.begin(Side::Output(run));
        self.sources = inputs.iter().copied().collect();
        self.runs = 1;
        let held = std::mem::take(&mut self.tracks);
        let (same, left): (BTreeMap<_, _>, BTreeMap<_, _>) = held.into_iter().partition(|(_, t)| t.run == run);
        self.leave(left);
        self.tracks = same.into_iter().map(|(n, t)| (n, t.again())).collect();
        let next = |(track, t): (&TrackNum, &mut Track)| {
            let (item, known_to) = t.goes_on();
            Next { track: *track, item, known_to }
        };
        self.tracks.iter_mut().map(next).collect()
    }

    /// What is to be said before the news of the next frame: a [News::Restart] for each track whose run was left since it
    /// was asked last. None when nothing is left to say.
    pub fn restarted(&mut self) -> Option<News> {
        self.left.pop_first().map(News::Restart)
    }

    /// The runs of `tracks` are over. Nothing was said of a track that was never defined.
    fn leave(&mut self, tracks: BTreeMap<TrackNum, Track>) {
        self.left.extend(tracks.into_iter().filter(|(_, t)| t.known.is_some()).map(|(number, _)| number));
    }

    /// Whether the other side said that nothing follows.
    pub fn is_finished(&self) -> bool {
        self.stage == Stage::Finished
    }

    /// What the last frame said beside what [take](Self::take) gave: asked before each frame, also before one of a new link.
    pub fn waiting(&mut self) -> Option<News> {
        self.waiting.take()
    }

    /// Takes the next frame; what it says, once that is whole. [waiting](Self::waiting) then has what it says beside that. After a
    /// begin, [restarted](Self::restarted) is asked first.
    pub fn take(&mut self, frame: FrameOwned) -> Result<Option<News>, Fault> {
        let taken = self.taken(frame);
        if taken.is_err() {
            self.stage = Stage::Broken;
            self.defining = None;
            self.unlinked = None;
            for t in self.tracks.values_mut() {
                t.part = None;
            }
        }
        taken
    }

    fn taken(&mut self, frame: FrameOwned) -> Result<Option<News>, Fault> {
        match self.stage {
            Stage::Open => {}
            Stage::Ahead => return Err(Fault::new(Wrong::Mismatch("a feed that has not begun"))),
            Stage::Finished | Stage::Broken => return Err(Fault::new(Wrong::Ended)),
        }
        if let Err(e) = frame.check(&self.limits) {
            let (track, item) = named(&frame);
            return Err(Fault { track, item, why: Wrong::Frame(e) });
        }
        match frame {
            FrameOwned::Define(part) => self.define(part),
            FrameOwned::Block(part) => self.block(part),
            FrameOwned::Gap(gap) => self.gap(gap),
            FrameOwned::Mark(mark) => self.mark(mark),
            FrameOwned::Late(late) => self.late(late),
            FrameOwned::End(end) => self.end(end),
            FrameOwned::Finish => self.finish().map(|()| None),
            FrameOwned::Unknown(_) => Err(Fault::new(Wrong::Frame(Bad::Unknown(Part::Frame)))),
        }
    }

    fn begin(&mut self, side: Side) {
        self.side = side;
        self.definitions = Definitions::new();
        self.defined = 0;
        self.defining = None;
        self.unlinked = None;
        self.unfinished = Unfinished::default();
        self.stage = Stage::Open;
    }

    /// None for a part of a definition, and for one that came before.
    fn define(&mut self, part: DefinePartOwned) -> Result<Option<News>, Fault> {
        let DefinePartOwned { at, len, bytes } = part;
        let slot = (Part::Definition, &mut self.defining);
        let Some(record) = self.unfinished.add(slot, (at, len), bytes, &self.limits).map_err(Fault::new)? else {
            return Ok(None);
        };
        let definition = DescribeOwned::from_ww_bytes_owned(&record).map_err(|e| Fault::new(Wrong::Content(Box::new(e))))?;
        let track = match &definition {
            DescribeOwned::Track(t) => Some(t.number),
            _ => None,
        };
        if matches!(self.side, Side::Output(_)) {
            texts::check(&definition).map_err(|e| Fault { track, item: None, why: Wrong::Content(Box::new(e)) })?;
        }
        if let DescribeOwned::Track(def) = &definition {
            self.owned(def).map_err(|e| Fault { track, item: None, why: Wrong::Content(Box::new(e)) })?;
        }
        let new = self.hold(&definition, record).map_err(|why| Fault { track, item: None, why })?;
        Ok(new.then(|| News::Define(Box::new(definition))))
    }

    /// Refuses `def` when it says that its items are of a run that this attach does not name for them: they would be
    /// stored and sent on as those of that run.
    fn owned(&self, def: &TrackDefOwned) -> Result<(), FalseOwner> {
        match self.side {
            // a track that is not attached is refused for that
            Side::Inputs => match self.tracks.get(&def.number) {
                Some(t) if !owner::is_of(&def.owner, &t.run) => Err(FalseOwner::Input(def.owner)),
                _ => Ok(()),
            },
            Side::Output(run) => {
                let is_known = owner::is_of(&def.owner, &run) || self.sources.iter().any(|source| owner::is_of(&def.owner, source));
                if is_known { Ok(()) } else { Err(FalseOwner::Output(def.owner)) }
            }
        }
    }

    /// The record held for what `definition` defines; refused for a kind that a feed does not carry.
    fn held(&self, definition: &DescribeOwned) -> Result<Option<&[u8]>, Wrong> {
        Ok(match definition {
            DescribeOwned::Track(t) => self.definitions.get(&Slot::Track { number: t.number }),
            DescribeOwned::Clock(c) => self.definitions.get(&Slot::Clock { number: c.number }),
            DescribeOwned::Map(m) => self.definitions.get(&Slot::Map { from: m.from, to: m.to }),
            DescribeOwned::Bundle { hash, .. } => self.definitions.bundle(hash).map(|(_, item)| item),
            DescribeOwned::Schema(s) => self.definitions.schema(&s.hash).map(|(_, item)| item),
            DescribeOwned::Unknown(_) => return Err(refused(DescribeError::Unknown)),
            DescribeOwned::Producer(_) | DescribeOwned::Layout(_) => return Err(refused(DescribeError::WriterOwned)),
            DescribeOwned::Item(_) => return Err(Wrong::Mismatch("the definitions that a feed carries")),
        })
    }

    /// Holds `definition`, read from `record`; whether it is new.
    fn hold(&mut self, definition: &DescribeOwned, record: Vec<u8>) -> Result<bool, Wrong> {
        let len = record.len();
        let (record, twice) = match definition {
            DescribeOwned::Track(def) if def.defined_twice => (once(def)?, true),
            _ => (record, false),
        };
        // of the maps between two clocks only the last counts: a long feed sends them again and again
        let before = match definition {
            DescribeOwned::Map(_) => self.held(definition)?.map_or(0, <[u8]>::len),
            _ => 0,
        };
        let defined = self.defined.saturating_sub(before).saturating_add(len);
        if defined > size(self.limits.definitions) {
            return Err(Wrong::TooMuch {
                part: Part::Definition,
                at_most: self.limits.definitions.get().into(),
            });
        }
        if let Some(held) = self.held(definition)? {
            let other_wish = matches!(definition, DescribeOwned::Track(def)
                if self.tracks.get(&def.number).is_some_and(|t| t.known.as_ref().is_some_and(|k| k.twice != twice)));
            let equal = held == record.as_slice();
            if other_wish || !(equal || matches!(definition, DescribeOwned::Map(_))) {
                return Err(Wrong::Redefined);
            }
            if equal && self.unlinked.is_some() {
                return Err(Wrong::Mismatch("the link of the clock before it"));
            }
            if equal {
                self.defined = defined;
                return Ok(false);
            }
        }
        known_by_its_hash(definition)?;
        self.given.count(definition, &record, self.runs, &self.limits)?;
        self.defined = defined;
        let starts_epoch = matches!(definition, DescribeOwned::Clock(c) if c.origin == ClockOrigin::Epoch);
        if starts_epoch && self.unlinked.is_none() {
            let clock = Describe::from_ww_bytes(&record).map_err(|e| Wrong::Content(Box::new(e)))?;
            ww_tape::open::check_definition(&clock).map_err(refused)?;
            self.unlinked = Some(record);
            return Ok(true);
        }
        let clock = self.unlinked.take();
        let batch = clock.iter().chain([&record]).map(Vec::as_slice);
        self.definitions.take_items(batch).map_err(refused)?;
        if let DescribeOwned::Track(def) = definition {
            self.defined_track(def, &record)?;
        }
        Ok(true)
    }

    /// The track of `def` has a definition now, held as `record`. Over a resume it stays the track that it was, on the
    /// clock that it was on: whoever has its items does not hear of another.
    fn defined_track(&mut self, def: &TrackDefOwned, record: &[u8]) -> Result<(), Wrong> {
        let number = def.number;
        let clock = self.definitions.get(&Slot::Clock { number: def.clock });
        let known = Known {
            form: TrackForm::read(record).map_err(|e| Wrong::Content(Box::new(e)))?,
            twice: def.defined_twice,
            record: api_hash(record),
            clock: api_hash(clock.ok_or(Wrong::Mismatch("the clock of its track"))?),
        };
        if let Side::Output(run) = self.side
            && !self.tracks.contains_key(&number)
        {
            let at_most = self.limits.tracks.get();
            if wide(self.tracks.len()) >= u64::from(at_most) {
                return Err(Wrong::TooMuch { part: Part::Tracks, at_most: at_most.into() });
            }
            self.tracks.insert(number, Track::new(run, ItemNum::ZERO));
        }
        let t = self.tracks.get_mut(&number).ok_or(Wrong::NoTrack)?;
        if t.known.as_ref().is_some_and(|before| *before != known) {
            return Err(Wrong::Redefined);
        }
        t.known = Some(known);
        t.defined = true;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Fault> {
        if let Some((track, t)) = self.tracks.iter().find(|(_, t)| !t.ended) {
            return Err(Fault::at(*track, t.next_item, Wrong::Mismatch("the end of every track")));
        }
        if self.defining.is_some() {
            return Err(Fault::new(Wrong::Mismatch("the definition that had begun")));
        }
        if self.unlinked.is_some() {
            return Err(Fault::new(Wrong::Mismatch("the link of the clock before it")));
        }
        self.stage = Stage::Finished;
        Ok(())
    }

    fn block(&mut self, part: BlockPartOwned) -> Result<Option<News>, Fault> {
        let BlockPartOwned { track, first_item, at, len, bytes } = part;
        let t = going_on(&mut self.tracks, track, Some(first_item))?;
        let fault = |why| Fault::at(track, first_item, why);
        if t.end_given {
            return Err(fault(Wrong::Ended));
        }
        let Some(bytes) = self.unfinished.add((Part::Block, &mut t.part), (at, len), bytes, &self.limits).map_err(fault)? else {
            return Ok(None);
        };
        let form = t.known.as_ref().map(|k| &k.form).ok_or_else(|| fault(Wrong::NoTrack))?;
        if let TrackShape::Levels(_) = form.shape {
            let batch = check::levels_block(&bytes, form, &self.definitions, first_item, &self.limits).map_err(fault)?;
            let overflow = || fault(Wrong::Mismatch("the last item number"));
            t.next_item = t.next_item.checked_add(wide(batch.len())).ok_or_else(overflow)?;
            return Ok(t.bank.levels(batch).map_err(fault)?.map(News::Levels));
        }
        let follows = check::Follows { first_item, last_tick: t.last_tick, mark: t.mark, grid: t.grid };
        let items = check::block(&bytes, form, &self.definitions, &follows, &self.limits).map_err(fault)?;
        t.next_item = items.next_item;
        t.last_tick = Some(items.last_tick);
        if let News::Samples(samples) = &items.news {
            t.grid = Some(samples.grid);
        }
        Ok(Some(items.news))
    }

    /// None for a gap of a bank that no block follows since one was given.
    fn gap(&mut self, gap: Gap) -> Result<Option<News>, Fault> {
        let t = going_on(&mut self.tracks, gap.track, Some(gap.first_item))?;
        let fault = |why| Fault::at(gap.track, gap.first_item, why);
        if t.end_given {
            return Err(fault(Wrong::Ended));
        }
        if t.part.is_some() {
            return Err(fault(Wrong::Mismatch("the block that had begun")));
        }
        if t.is_bank() != (gap.items == 0) {
            let why = if gap.items == 0 {
                Wrong::Frame(Bad::Empty(Part::Gap))
            } else {
                Wrong::Mismatch("a gap of a bank, which counts no items")
            };
            return Err(fault(why));
        }
        if t.is_bank() {
            let (held, is_new) = t.bank.gap(&gap);
            return Ok(self.in_turn(held, is_new.then_some(News::Gap(gap))));
        }
        let overflow = Bad::ItemsOverflow(gap.track);
        t.next_item = gap.first_item.checked_add(gap.items).ok_or_else(|| fault(Wrong::Frame(overflow)))?;
        Ok(Some(News::Gap(gap)))
    }

    /// None for a mark that says no more than one before a resume did, and after an end that was given.
    fn mark(&mut self, mark: Mark) -> Result<Option<News>, Fault> {
        let t = going_on(&mut self.tracks, mark.track, None)?;
        let until = mark.until.0;
        if t.said.is_some_and(|m| until < m) {
            return Err(Fault::at(mark.track, t.next_item, Wrong::Order));
        }
        t.said = Some(until);
        if t.is_bank() {
            let is_over = t.end_given;
            return Ok(t.bank.mark(mark, t.next_item).filter(|_| !is_over));
        }
        if t.end_given || t.mark.is_some_and(|m| until <= m) {
            return Ok(None);
        }
        t.mark = Some(until);
        Ok(Some(News::Mark(mark)))
    }

    /// None for a count that is no more than one before, and after an end that was given.
    fn late(&mut self, late: Late) -> Result<Option<News>, Fault> {
        let t = going_on(&mut self.tracks, late.track, None)?;
        if late.items < t.late_said {
            let why = Wrong::OutOfPlace { what: Place::Late, expected: t.late_said, got: late.items };
            return Err(Fault::at(late.track, t.next_item, why));
        }
        t.late_said = late.items;
        if t.end_given || late.items <= t.late {
            return Ok(None);
        }
        t.late = late.items;
        Ok(Some(News::Late(late)))
    }

    /// None for an end that was given before a resume: how the track ended stays as it was said first.
    fn end(&mut self, mut end: EndOwned) -> Result<Option<News>, Fault> {
        if matches!(self.side, Side::Output(_)) {
            end.how = texts::shown(end.how);
        }
        let t = going_on(&mut self.tracks, end.track, Some(end.items))?;
        if t.part.is_some() {
            return Err(Fault::at(end.track, end.items, Wrong::Mismatch("the block that had begun")));
        }
        t.ended = true;
        let again = std::mem::replace(&mut t.end_given, true);
        if again {
            return Ok(None);
        }
        let held = t.bank.end_here(end.track, end.items);
        Ok(self.in_turn(held, Some(News::End(end))))
    }

    /// `held` before `news`, which then waits.
    fn in_turn(&mut self, held: Option<LevelsBatch>, news: Option<News>) -> Option<News> {
        let Some(held) = held else { return news };
        self.waiting = news;
        Some(News::Levels(held))
    }
}

/// The track and the item that `frame` is about.
fn named(frame: &FrameOwned) -> (Option<TrackNum>, Option<ItemNum>) {
    match frame {
        FrameOwned::Block(b) => (Some(b.track), Some(b.first_item)),
        FrameOwned::Gap(g) => (Some(g.track), Some(g.first_item)),
        FrameOwned::Mark(m) => (Some(m.track), None),
        FrameOwned::Late(l) => (Some(l.track), None),
        FrameOwned::End(e) => (Some(e.track), Some(e.items)),
        FrameOwned::Define(_) | FrameOwned::Finish | FrameOwned::Unknown(_) => (None, None),
    }
}

/// The record of `def` without the wish to be written twice. [Definitions] walks all that each track with it needs at
/// every definition it takes, so a few of them and a long chain of clocks would cost the square of their number.
fn once(def: &TrackDefOwned) -> Result<Vec<u8>, Wrong> {
    let def = TrackDefOwned { defined_twice: false, ..def.clone() };
    DescribeOwned::Track(def).to_ww_bytes_owned().map_err(|e| Wrong::Content(Box::new(e)))
}

/// Refuses a bundle whose bytes do not have the hash it is known by: every track that names the hash would be read by
/// them. [Definitions] checks a schema's hash itself.
fn known_by_its_hash(definition: &DescribeOwned) -> Result<(), Wrong> {
    match definition {
        DescribeOwned::Bundle { hash, bytes } if api_hash(bytes) != hash.as_slice() => {
            Err(Wrong::Mismatch("the hash the bundle is known by"))
        }
        _ => Ok(()),
    }
}

fn refused(e: DescribeError) -> Wrong {
    Wrong::Definition(Box::new(e))
}

/// Track `track`, attached, defined and not ended, whose next item is `item` where one is said.
fn going_on(tracks: &mut BTreeMap<TrackNum, Track>, track: TrackNum, item: Option<ItemNum>) -> Result<&mut Track, Fault> {
    let no_track = |item| Fault { track: Some(track), item, why: Wrong::NoTrack };
    let t = tracks.get_mut(&track).ok_or_else(|| no_track(item))?;
    if !t.defined {
        return Err(no_track(item));
    }
    let next = t.next_item;
    if t.ended {
        return Err(Fault::at(track, next, Wrong::Ended));
    }
    match item {
        Some(got) if got != next => {
            let why = Wrong::OutOfPlace { what: Place::Item, expected: next.get(), got: got.get() };
            Err(Fault::at(track, next, why))
        }
        _ => Ok(t),
    }
}
