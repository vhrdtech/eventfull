//! The receiving end.

mod assemble;
pub(crate) mod check;

use std::collections::BTreeMap;

use eventfull_feed_api::{
    BlockPartOwned, DefinePartOwned, EndOwned, FrameOwned, Gap, Input, Late, Limits, Mark, Next, Part, Position, RunId,
};
use shrink_wrap::traits::DeserializeShrinkWrapOwned as _;
use ww_tape::{Definitions, DescribeOwned, ItemNum, Slot, TrackNum};

use crate::batch::News;
use crate::error::{Fault, Place, Wrong};
use crate::form::TrackForm;
use assemble::{Assembly, Unfinished, size, wide};

/// Puts frames together and checks them against what came before.
///
/// It keeps where each track goes on, so a feed whose link broke goes on without an item twice or left out in silence.
/// A block is given whole or not at all. After a [Fault] the feed is over.
#[derive(Debug)]
pub struct Receiver {
    limits: Limits,
    side: Side,
    tracks: BTreeMap<TrackNum, Track>,
    definitions: Definitions,
    /// The bytes of the definitions of this attach
    defined: usize,
    defining: Option<Assembly>,
    unfinished: Unfinished,
    finished: bool,
}

/// Which way the frames go.
#[derive(Debug, Clone, Copy)]
enum Side {
    /// Into a module: the attach names every track.
    Inputs,
    /// Out of a module: a track of this run is there once it is defined.
    Output(RunId),
}

#[derive(Debug)]
struct Track {
    run: RunId,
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
    /// None until its definition came in this attach
    form: Option<TrackForm>,
    part: Option<Assembly>,
    ended: bool,
}

impl Track {
    fn new(run: RunId, next_item: ItemNum) -> Self {
        Self {
            run,
            next_item,
            last_tick: None,
            mark: None,
            said: None,
            late: 0,
            late_said: 0,
            form: None,
            part: None,
            ended: false,
        }
    }

    /// The same track at the start of an attach.
    fn again(self) -> Self {
        Self {
            said: None,
            late_said: 0,
            form: None,
            part: None,
            ended: false,
            ..self
        }
    }
}

impl Receiver {
    /// A receiver that takes at most `limits`. It takes no frame before [Self::begin_inputs] or [Self::begin_output].
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            side: Side::Inputs,
            tracks: BTreeMap::new(),
            definitions: Definitions::new(),
            defined: 0,
            defining: None,
            unfinished: Unfinished::default(),
            finished: false,
        }
    }

    /// The most it takes, for the other side to send within.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// The definitions of this attach.
    pub fn definitions(&self) -> &Definitions {
        &self.definitions
    }

    /// Starts to receive `inputs`, or goes on: where, for each track whose run it holds items of. A track not among them
    /// is forgotten.
    pub fn begin_inputs(&mut self, inputs: &[Input]) -> Vec<Position> {
        self.begin(Side::Inputs);
        let mut held = std::mem::take(&mut self.tracks);
        let mut positions = Vec::new();
        for input in inputs {
            let same = held.remove(&input.track).filter(|t| t.run == input.run);
            if let Some(t) = &same {
                positions.push(Position { track: input.track, run: input.run, next_item: t.next_item });
            }
            let track = same.map_or_else(|| Track::new(input.run, input.first_item), Track::again);
            self.tracks.insert(input.track, track);
        }
        positions
    }

    /// Starts to receive what comes out as `run`, or goes on: where, for each track it holds items of. Another run than
    /// before starts from nothing.
    pub fn begin_output(&mut self, run: RunId) -> Vec<Next> {
        self.begin(Side::Output(run));
        let held = std::mem::take(&mut self.tracks);
        self.tracks = held.into_iter().filter(|(_, t)| t.run == run).map(|(n, t)| (n, t.again())).collect();
        self.tracks.iter().map(|(track, t)| Next { track: *track, item: t.next_item }).collect()
    }

    /// Whether the other side said that nothing follows.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Takes the next frame; what it says, once that is whole.
    pub fn take(&mut self, frame: FrameOwned) -> Result<Option<News>, Fault> {
        frame.check(&self.limits).map_err(|e| Fault::new(Wrong::Frame(e)))?;
        if self.finished {
            return Err(Fault::new(Wrong::Ended));
        }
        match frame {
            FrameOwned::Define(part) => self.define(part).map_err(Fault::new),
            FrameOwned::Block(part) => self.block(part),
            FrameOwned::Gap(gap) => self.gap(gap).map(Some),
            FrameOwned::Mark(mark) => self.mark(mark),
            FrameOwned::Late(late) => self.late(late),
            FrameOwned::End(end) => self.end(end).map(Some),
            FrameOwned::Finish => self.finish().map(|()| None),
            // the check refused it
            FrameOwned::Unknown(_) => Ok(None),
        }
    }

    fn begin(&mut self, side: Side) {
        self.side = side;
        self.definitions = Definitions::new();
        self.defined = 0;
        self.defining = None;
        self.unfinished = Unfinished::default();
        self.finished = false;
    }

    fn define(&mut self, part: DefinePartOwned) -> Result<Option<News>, Wrong> {
        let DefinePartOwned { at, len, bytes } = part;
        let Some(record) = self.unfinished.add(&mut self.defining, (at, len), bytes, &self.limits)? else {
            return Ok(None);
        };
        self.defined = self.defined.saturating_add(record.len());
        if self.defined > size(self.limits.definitions) {
            return Err(Wrong::TooMuch {
                part: Part::Definition,
                at_most: u64::from(self.limits.definitions.get()),
            });
        }
        let definition = DescribeOwned::from_ww_bytes_owned(&record).map_err(|e| Wrong::Content(Box::new(e)))?;
        let slot = match &definition {
            DescribeOwned::Track(t) => Some(Slot::Track { number: t.number }),
            DescribeOwned::Clock(c) => Some(Slot::Clock { number: c.number }),
            DescribeOwned::Map(m) => Some(Slot::Map { from: m.from, to: m.to }),
            _ => None,
        };
        if let Some(held) = slot.and_then(|s| self.definitions.get(&s)) {
            return if held == record.as_slice() {
                Ok(None)
            } else {
                Err(Wrong::Redefined)
            };
        }
        self.definitions.take_items([record.as_slice()]).map_err(|e| Wrong::Definition(Box::new(e)))?;
        if let DescribeOwned::Track(def) = &definition {
            let form = TrackForm::read(&record).map_err(|e| Wrong::Content(Box::new(e)))?;
            self.defined_track(def.number, form)?;
        }
        Ok(Some(News::Define(Box::new(definition))))
    }

    /// Track `number` has a definition now.
    fn defined_track(&mut self, number: TrackNum, form: TrackForm) -> Result<(), Wrong> {
        if let Side::Output(run) = self.side
            && !self.tracks.contains_key(&number)
        {
            let at_most = self.limits.tracks.get();
            if wide(self.tracks.len()) >= u64::from(at_most) {
                return Err(Wrong::TooMuch { part: Part::Tracks, at_most: at_most.into() });
            }
            self.tracks.insert(number, Track::new(run, ItemNum::ZERO));
        }
        self.tracks.get_mut(&number).ok_or(Wrong::NoTrack)?.form = Some(form);
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Fault> {
        if let Some((track, t)) = self.tracks.iter().find(|(_, t)| !t.ended) {
            return Err(Fault::at(*track, t.next_item, Wrong::Mismatch("the end of every track")));
        }
        if self.defining.is_some() {
            return Err(Fault::new(Wrong::Mismatch("the definition that had begun")));
        }
        self.finished = true;
        Ok(())
    }

    fn block(&mut self, part: BlockPartOwned) -> Result<Option<News>, Fault> {
        let BlockPartOwned { track, first_item, at, len, bytes } = part;
        let t = going_on(&mut self.tracks, track, Some(first_item))?;
        let fault = |why| Fault::at(track, first_item, why);
        let Some(bytes) = self.unfinished.add(&mut t.part, (at, len), bytes, &self.limits).map_err(fault)? else {
            return Ok(None);
        };
        let form = t.form.as_ref().ok_or_else(|| fault(Wrong::NoTrack))?;
        let follows = check::Follows { first_item, last_tick: t.last_tick, mark: t.mark };
        let items = check::block(&bytes, form, &self.definitions, &follows, &self.limits).map_err(fault)?;
        t.next_item = items.next_item;
        t.last_tick = Some(items.last_tick);
        Ok(Some(items.news))
    }

    fn gap(&mut self, gap: Gap) -> Result<News, Fault> {
        let t = going_on(&mut self.tracks, gap.track, Some(gap.first_item))?;
        let fault = |why| Fault::at(gap.track, gap.first_item, why);
        if t.part.is_some() {
            return Err(fault(Wrong::Mismatch("the block that had begun")));
        }
        let overflow = eventfull_feed_api::Bad::ItemsOverflow(gap.track);
        t.next_item = gap.first_item.checked_add(gap.items).ok_or_else(|| fault(Wrong::Frame(overflow)))?;
        Ok(News::Gap(gap))
    }

    /// None for a mark that says no more than one before a resume did.
    fn mark(&mut self, mark: Mark) -> Result<Option<News>, Fault> {
        let t = going_on(&mut self.tracks, mark.track, None)?;
        let until = mark.until.0;
        if t.said.is_some_and(|m| until < m) {
            return Err(Fault::at(mark.track, t.next_item, Wrong::Order));
        }
        t.said = Some(until);
        if t.mark.is_some_and(|m| until <= m) {
            return Ok(None);
        }
        t.mark = Some(until);
        Ok(Some(News::Mark(mark)))
    }

    /// None for a count that is no more than one before.
    fn late(&mut self, late: Late) -> Result<Option<News>, Fault> {
        let t = going_on(&mut self.tracks, late.track, None)?;
        if late.items < t.late_said {
            let why = Wrong::OutOfPlace { what: Place::Late, expected: t.late_said, got: late.items };
            return Err(Fault::at(late.track, t.next_item, why));
        }
        t.late_said = late.items;
        if late.items <= t.late {
            return Ok(None);
        }
        t.late = late.items;
        Ok(Some(News::Late(late)))
    }

    fn end(&mut self, end: EndOwned) -> Result<News, Fault> {
        let t = going_on(&mut self.tracks, end.track, Some(end.items))?;
        if t.part.is_some() {
            return Err(Fault::at(end.track, end.items, Wrong::Mismatch("the block that had begun")));
        }
        t.ended = true;
        Ok(News::End(end))
    }
}

/// Track `track`, attached, defined and not ended, whose next item is `item` where one is said.
fn going_on(tracks: &mut BTreeMap<TrackNum, Track>, track: TrackNum, item: Option<ItemNum>) -> Result<&mut Track, Fault> {
    let no_track = |item| Fault { track: Some(track), item, why: Wrong::NoTrack };
    let t = tracks.get_mut(&track).ok_or_else(|| no_track(item))?;
    if t.form.is_none() {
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
