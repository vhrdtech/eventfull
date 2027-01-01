//! One job as each side of it sees it: a module's kit and a host learn the same facts in another order.

use core::time::Duration;

use eventfull_feed_api::{EndOwned, Gap, GapCause, HowOwned};
use eventfull_reader_api::{FeedBreach, FoundOwned, JobCheck, NextOwned, ReadBreach, RestOwned, StepOwned, WantedOwned};
use eventfull_table_api::BlockOwned;
use eventfull_time::{Clock, Tick};
use ww_tape::{ClockNum, ItemNum, TrackDefOwned, TrackNum};

use crate::recordings::{clock, recording};

/// What a frame of the feed holds.
#[derive(Debug, Clone)]
pub enum Frame {
    Clock(ClockNum, Box<Clock>),
    Define(Box<TrackDefOwned>),
    /// The track, its first item, how many, and the time of the last.
    Items(TrackNum, u64, u64, i64),
    Gap(TrackNum, u64, u64),
    /// The bank, its first change, how many, and the ticks from the first up to before the second.
    Levels(TrackNum, u64, u64, (i64, i64)),
    End(TrackNum, u64, HowOwned),
    Finish,
}

/// What a module does between two calls: it writes frames, then answers.
#[derive(Debug, Clone)]
pub struct Turn {
    pub frames: Vec<Frame>,
    pub step: StepOwned,
}

pub fn turn(frames: Vec<Frame>, next: NextOwned) -> Turn {
    Turn { frames, step: StepOwned { block: None, next } }
}

pub fn with_rows(mut turn: Turn, block: BlockOwned) -> Turn {
    turn.step.block = Some(block);
    turn
}

pub const fn open(recording: u16) -> NextOwned {
    NextOwned::Open { recording }
}

pub const fn room(until: u64) -> NextOwned {
    NextOwned::Room { until, done: None }
}

pub const WORK: NextOwned = NextOwned::Take { done: None };

pub fn done() -> NextOwned {
    NextOwned::Done(RestOwned::default())
}

/// The definitions of `track` as they were said.
pub fn define(track: TrackNum) -> Vec<Frame> {
    let found = recording()
        .tracks
        .into_iter()
        .find(|found| found.def.number == track)
        .expect("a track of the recording");
    let clock = clock();
    vec![
        Frame::Clock(clock.number, Box::new(Clock::try_from(&clock.clock).expect("a clock"))),
        Frame::Define(Box::new(found.def)),
    ]
}

/// The end of a track after so many items, and of its feed.
pub fn end(track: TrackNum, items: u64) -> Vec<Frame> {
    vec![Frame::End(track, items, HowOwned::Finished), Frame::Finish]
}

/// Tells `check` what is in `frame`. `Finish` is told once it is taken.
pub fn tell(check: &mut JobCheck, frame: &Frame) -> Result<(), ReadBreach> {
    match frame {
        Frame::Clock(number, clock) => check.clock_defined(*number, clock),
        Frame::Define(def) => check.track_defined(def),
        Frame::Items(track, first, count, last) => check.items(*track, ItemNum::new(*first), *count, Tick(*last)),
        Frame::Levels(track, first, count, (from, to)) => check.levels(*track, ItemNum::new(*first), *count, (Tick(*from), Tick(*to))),
        Frame::Gap(track, first, items) => check.gap(&Gap {
            track: *track,
            first_item: ItemNum::new(*first),
            items: *items,
            cause: GapCause::Damaged,
        }),
        Frame::End(track, items, how) => check.track_ended(&EndOwned { track: *track, items: ItemNum::new(*items), how: how.clone() }),
        Frame::Finish => Ok(()),
    }
}

/// Whose check it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Module,
    Host,
}

pub const SIDES: [Side; 2] = [Side::Module, Side::Host];

/// A job after `read` was called, on one side.
pub struct Sided {
    pub check: JobCheck,
    pub side: Side,
    attach: u32,
    /// The frames written in this attach.
    written: u64,
    recording: u16,
    has_finished: bool,
}

impl Sided {
    pub fn new(side: Side, found: FoundOwned, wanted: &WantedOwned) -> Self {
        let mut check = JobCheck::new(1 << 20);
        check.take().expect("due");
        check.step(&StepOwned { block: None, next: NextOwned::Choose(found) }).expect("due");
        check.read(wanted).expect("due");
        Self {
            check,
            side,
            attach: 0,
            written: 0,
            recording: 0,
            has_finished: false,
        }
    }

    /// One turn, and what the host makes of it: it takes every frame that was written, and calls again.
    pub fn turn(&mut self, turn: &Turn) -> Result<(), ReadBreach> {
        self.answer(turn)?;
        match &turn.step.next {
            NextOwned::Open { recording } => {
                (self.recording, self.written, self.has_finished) = (*recording, 0, false);
                self.attach += 1;
                self.check.attached(self.attach)?;
            }
            NextOwned::Done(_) => return Ok(()),
            _ => self.taken()?,
        }
        // a host that has every frame and still may not call waits, on its own clock
        match self.check.take() {
            Err(breach @ ReadBreach::Feed(FeedBreach::Unmet { .. })) => {
                self.check.waited(Duration::from_millis(9_999))?;
                self.check.waited(Duration::from_secs(10))?;
                panic!("a wait with nothing under way: {breach:?}")
            }
            called => called,
        }
    }

    /// The frames of a turn and its answer, in the order in which this side has them.
    pub fn answer(&mut self, turn: &Turn) -> Result<(), ReadBreach> {
        self.written += turn.frames.len() as u64;
        self.has_finished |= turn.frames.iter().any(|frame| matches!(frame, Frame::Finish));
        let told = |check: &mut JobCheck| turn.frames.iter().try_for_each(|frame| tell(check, frame));
        match self.side {
            Side::Module => {
                told(&mut self.check)?;
                self.check.step(&turn.step)
            }
            Side::Host => {
                self.check.step(&turn.step)?;
                told(&mut self.check)
            }
        }
    }

    /// The host has taken all that was written.
    pub fn taken(&mut self) -> Result<(), ReadBreach> {
        if self.attach > 0 {
            self.check.frames(self.written)?;
            if core::mem::take(&mut self.has_finished) {
                self.check.ended(self.recording, true)?;
            }
        }
        Ok(())
    }
}
