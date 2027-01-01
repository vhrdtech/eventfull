//! Whose turn it is in a job, and whether what comes is what was said.

use std::time::Duration;

use eventfull_feed_api::{EndOwned, Gap};
use eventfull_table_api::{BlockCheck, BlockOwned, Breach, IdleCheck, What, require};
use eventfull_time::{Clock, Tick};
use ww_tape::{ClockNum, ItemNum, TrackDefOwned, TrackNum};

use crate::flow::Flow;
use crate::{
    ASK_BYTES_MAX, ASK_COST_MIN, ASKED_FREE_MAX, Ask, FoundOwned, NextOwned, PASSES_MAX, ReadBreach, RestOwned, StepOwned, WantedOwned,
};

/// A job as it runs, checked call by call: the host's calls and the module's answers.
///
/// A host asks it before each call and with each answer, a module's kit the other way round. Both see the same faults.
///
/// It is told of the feed too, by the side that has the facts: a host tells what its receiver took and checked, a
/// module's kit what it wrote and how much of it the host says it has taken. The facts of one frame come first, then the
/// count of [frames](Self::frames) with it, then [ended](Self::ended) after `Finish`.
///
/// | What comes | What it is told |
/// |---|---|
/// | The answer to an attach | [attached](Self::attached) |
/// | A definition | [clock_defined](Self::clock_defined), [track_defined](Self::track_defined) |
/// | A block | [items](Self::items), of a bank of digital signals [levels](Self::levels) |
/// | A gap, the end of a track | [gap](Self::gap), [track_ended](Self::track_ended) |
/// | A new count of the frames taken | [frames](Self::frames) |
/// | `Finish`, once it is taken | [ended](Self::ended) |
/// | No frame for some time while the host waits | [waited](Self::waited) |
#[derive(Debug, Clone)]
pub struct JobCheck {
    /// The bytes of the file.
    size: u64,
    /// What the module asked for so far, the smallest question at [ASK_COST_MIN].
    asked: u64,
    found: Option<FoundOwned>,
    /// The parts being read, once the host chose.
    blocks: Option<BlockCheck>,
    /// The recordings being read.
    flow: Flow,
    idle: IdleCheck,
    turn: Turn,
}

/// What is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// A call of `take`.
    Take,
    /// A call of `take` once the feed is attached.
    Attach,
    /// A call of `take` once the frames were taken.
    Room,
    /// A call of `give` with these bytes.
    Give(Ask),
    /// A call of `read`.
    Read,
    /// The module's answer.
    Answer,
    /// Nothing: the job is over.
    Over,
}

impl JobCheck {
    /// The job on a file of `size` bytes that `begin` started. A call of `take` is due.
    pub fn new(size: u64) -> Self {
        Self {
            size,
            asked: 0,
            found: None,
            blocks: None,
            flow: Flow::default(),
            idle: IdleCheck::default(),
            turn: Turn::Take,
        }
    }

    /// The host calls `take`.
    ///
    /// # Errors
    ///
    /// It is not due: after `Next::Open` before the feed is attached, after `Next::Room` before the frames were taken.
    pub fn take(&mut self) -> Result<(), ReadBreach> {
        match self.turn {
            Turn::Take => {}
            Turn::Attach => self.flow.is_attached()?,
            Turn::Room => self.flow.has_room()?,
            Turn::Give(_) | Turn::Read | Turn::Answer | Turn::Over => return Err(Breach::OutOfTurn.into()),
        }
        self.turn = Turn::Answer;
        Ok(())
    }

    /// The host calls `give` with so many bytes.
    ///
    /// # Errors
    ///
    /// It is not due, or they are more or fewer than were asked for.
    pub fn give(&mut self, given: usize) -> Result<(), ReadBreach> {
        let Turn::Give(ask) = self.turn else {
            return Err(Breach::OutOfTurn.into());
        };
        self.turn = Turn::Answer;
        let (given, asked) = (given as u64, u64::from(ask.len));
        if given == asked {
            Ok(())
        } else {
            Err(ReadBreach::Given { given, asked })
        }
    }

    /// The host calls `read` for what is `wanted` of what was found.
    ///
    /// # Errors
    ///
    /// It is not due, or what is wanted is nothing, not there or not in order.
    pub fn read(&mut self, wanted: &WantedOwned) -> Result<(), ReadBreach> {
        require(self.turn == Turn::Read, Breach::OutOfTurn)?;
        self.turn = Turn::Answer;
        let found = self.found.as_ref().ok_or(Breach::OutOfTurn)?;
        wanted.check(found)?;
        let expected = wanted.parts.iter().map(|at| found.parts.get(usize::from(*at)).map(|part| part.expected(*at)));
        let expected = expected.collect::<Option<Vec<_>>>().ok_or(Breach::NoPlace(What::Table))?;
        self.blocks = Some(BlockCheck::new(expected));
        self.flow = Flow::new(&wanted.recordings);
        self.idle = IdleCheck::default();
        Ok(())
    }

    /// The module answers with `step`.
    ///
    /// # Errors
    ///
    /// It is not due, asks for bytes it can't have, or is not what the module said before.
    pub fn step(&mut self, step: &StepOwned) -> Result<(), ReadBreach> {
        require(self.turn == Turn::Answer, Breach::OutOfTurn)?;
        let rows = step.block.as_ref().map_or(Ok(0), |block| self.rows(block))?;
        self.turn = match &step.next {
            NextOwned::Give(ask) => {
                self.ask(*ask)?;
                Turn::Give(*ask)
            }
            NextOwned::Take { done } => {
                self.idle.step(self.flow.take_fresh() || rows > 0, *done)?;
                Turn::Take
            }
            NextOwned::Choose(found) => {
                self.choose(found)?;
                Turn::Read
            }
            NextOwned::Done(rest) => {
                self.end(rest)?;
                Turn::Over
            }
            NextOwned::Open { recording } => {
                self.open(*recording)?;
                Turn::Attach
            }
            NextOwned::Room { until, done } => {
                self.flow.room(*until)?;
                self.idle.step(self.flow.take_fresh(), *done)?;
                Turn::Room
            }
            NextOwned::Unknown(_) => return Err(Breach::Newer(What::Progress).into()),
        };
        Ok(())
    }

    /// Counts the rows of `block`. None may come once a recording was opened.
    fn rows(&mut self, block: &BlockOwned) -> Result<u64, Breach> {
        match &mut self.blocks {
            Some(blocks) if !self.flow.has_begun() => blocks.block(block),
            _ => Err(Breach::OutOfTurn),
        }
    }

    fn choose(&mut self, found: &FoundOwned) -> Result<(), Breach> {
        require(self.found.is_none(), Breach::OutOfTurn)?;
        found.check(self.size)?;
        self.found = Some(found.clone());
        Ok(())
    }

    /// What was found and is being read, once every row of its tables has come.
    fn past_rows<'a>(found: Option<&'a FoundOwned>, blocks: Option<&BlockCheck>) -> Result<&'a FoundOwned, Breach> {
        let (Some(found), Some(blocks)) = (found, blocks) else {
            return Err(Breach::OutOfTurn);
        };
        blocks.end()?;
        Ok(found)
    }

    fn end(&self, rest: &RestOwned) -> Result<(), ReadBreach> {
        let found = Self::past_rows(self.found.as_ref(), self.blocks.as_ref())?;
        self.flow.is_done()?;
        rest.check(self.size, &found.columns())?;
        Ok(self.flow.check_short(&rest.short, rest.left_out.len())?)
    }

    fn open(&mut self, recording: u16) -> Result<(), ReadBreach> {
        let found = Self::past_rows(self.found.as_ref(), self.blocks.as_ref())?;
        Ok(self.flow.open(recording, &found.recordings)?)
    }

    /// The feed is attached for the recording that `Next::Open` named, by the attach `number`.
    ///
    /// # Errors
    ///
    /// No recording waits for it, or the number is not above that of the attach before.
    pub fn attached(&mut self, number: u32) -> Result<(), ReadBreach> {
        require(self.turn == Turn::Attach, Breach::OutOfTurn)?;
        Ok(self.flow.attached(number)?)
    }

    /// The feed defines the clock `number`.
    ///
    /// # Errors
    ///
    /// No feed runs, or the clock is not the one that was found.
    pub fn clock_defined(&mut self, number: ClockNum, clock: &Clock) -> Result<(), ReadBreach> {
        Ok(self.flow.clock(number, clock)?)
    }

    /// The feed defines a track. It may do so again.
    ///
    /// # Errors
    ///
    /// No feed runs, nobody asked for the track, or it is not as it was found.
    pub fn track_defined(&mut self, def: &TrackDefOwned) -> Result<(), ReadBreach> {
        Ok(self.flow.defined(def)?)
    }

    /// `count` items or samples of a track came: those from `first` on, the last one at the time `last`.
    ///
    /// # Errors
    ///
    /// No feed runs, the track is not there or a bank, or they are not those that were due or more than the file states.
    pub fn items(&mut self, track: TrackNum, first: ItemNum, count: u64, last: Tick) -> Result<(), ReadBreach> {
        Ok(self.flow.items(track, first, count, last)?)
    }

    /// What a bank of digital signals does over the ticks `span`, from the first up to before the second, came: `count` changes,
    /// those from `first` on. Without any it says the levels all the same.
    ///
    /// That each change is one of a signal of the bank, in order and within `span`, is checked where the levels are read.
    ///
    /// # Errors
    ///
    /// As [items](Self::items), or the track is no bank, or its levels came already for some of that time.
    pub fn levels(&mut self, track: TrackNum, first: ItemNum, count: u64, span: (Tick, Tick)) -> Result<(), ReadBreach> {
        Ok(self.flow.levels(track, first, count, span)?)
    }

    /// A gap came.
    ///
    /// # Errors
    ///
    /// As [items](Self::items), or the last lost sample has no time on the track's clock. A gap of a bank has no items.
    pub fn gap(&mut self, gap: &Gap) -> Result<(), ReadBreach> {
        Ok(self.flow.gap(gap)?)
    }

    /// A track ended.
    ///
    /// # Errors
    ///
    /// No feed runs, the track is not there or over, has had another number of items, or did not end well.
    pub fn track_ended(&mut self, end: &EndOwned) -> Result<(), ReadBreach> {
        Ok(self.flow.track_ended(end)?)
    }

    /// The host has taken so many frames of this attach.
    ///
    /// # Errors
    ///
    /// No feed is attached, or the count goes back, or goes on after the end.
    pub fn frames(&mut self, taken: u64) -> Result<(), ReadBreach> {
        Ok(self.flow.frames(taken)?)
    }

    /// The feed of `recording` is over, and `Finish` was taken if it is `finished`. [frames](Self::frames) counts it before.
    ///
    /// # Errors
    ///
    /// No feed runs for it, not all of it came, or the module waits for more frames than there were.
    pub fn ended(&mut self, recording: u16, finished: bool) -> Result<(), ReadBreach> {
        Ok(self.flow.ended(recording, finished)?)
    }

    /// The host has nothing left to take, and no frame came for the time `silent`.
    ///
    /// # Errors
    ///
    /// The module promised frames by `Next::Room`, and the time is [FRAME_WAIT_MAX](crate::FRAME_WAIT_MAX) or more.
    pub fn waited(&self, silent: Duration) -> Result<(), ReadBreach> {
        if self.turn == Turn::Room {
            Ok(self.flow.waited(silent)?)
        } else {
            Ok(())
        }
    }

    /// What the module found in the file, once it said so.
    pub const fn found(&self) -> Option<&FoundOwned> {
        self.found.as_ref()
    }

    /// Whether the job is over.
    pub fn is_over(&self) -> bool {
        self.turn == Turn::Over
    }

    fn ask(&mut self, ask: Ask) -> Result<(), ReadBreach> {
        let within = ask.at.checked_add(u64::from(ask.len)).is_some_and(|end| end <= self.size);
        if !within || ask.len == 0 || ask.len > ASK_BYTES_MAX {
            return Err(ReadBreach::Ask { ask, size: self.size });
        }
        self.asked = self.asked.saturating_add(u64::from(ask.len).max(ASK_COST_MIN));
        let max = self.size.saturating_mul(PASSES_MAX).saturating_add(ASKED_FREE_MAX);
        if self.asked > max {
            Err(ReadBreach::AskedTooMuch { max })
        } else {
            Ok(())
        }
    }
}
