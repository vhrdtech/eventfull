//! Banks of digital signals among the tracks that a feed sends: each goes on by its time, with a cursor of its own.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed::{BankLevels, LevelsBatch, LevelsRun, TrackForm, TrackShape, WantedError, cause_of, levels_of};
use eventfull_feed_api::{EndOwned, Gap, GapCause, Mark, Next};
use eventfull_store::{BankCursor, BankGap, BankHeld, OpenBank, OpenItems, Pressure, Store};
use eventfull_time::Tick;
use ww_tape::levels::{BankShape, Planes};
use ww_tape::{ItemNum, TrackNum};

use crate::source::{SourceError, StoreTrack};
use crate::steps::{Step, how};

/// Why a bank of digital signals cannot be sent as the other side asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelsRefused {
    /// The signals it wants cannot be picked.
    Wanted(WantedError),
    /// It asks to go on before the time from which the bank was attached.
    Before {
        /// The time it asks for.
        asked: Tick,
        /// From when on the bank goes.
        from: Tick,
    },
    /// It asks to go on at a time that the store does not know yet.
    Past {
        /// The time it asks for.
        asked: Tick,
        /// Up to where the bank is known; None where nothing is.
        known_to: Option<Tick>,
    },
}

impl fmt::Display for LevelsRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wanted(why) => why.fmt(f),
            Self::Before { asked, from } => write!(f, "it goes from tick {}, not from {}", from.0, asked.0),
            Self::Past { asked, known_to: Some(known_to) } => write!(f, "it is known up to tick {}, not to {}", known_to.0, asked.0),
            Self::Past { asked, known_to: None } => write!(f, "nothing of it is known, and it is to go on at tick {}", asked.0),
        }
    }
}

/// A bank that is sent.
pub(crate) struct Bank {
    pub track: StoreTrack,
    pub form: Arc<TrackForm>,
    shape: Arc<BankShape>,
    cursor: BankCursor,
    /// The number of the next change, as the other side counts those that it gets
    next_item: ItemNum,
    /// Since when something lies open
    waits: Option<Duration>,
    /// How many definitions the run had when they were given last; None when it is to be asked
    pub defined: Option<u64>,
    ended: bool,
}

impl Bank {
    /// Bank `track` of `form` from where `asked` says, else from where the track does.
    pub fn begin(
        store: &Arc<Store>,
        (track, form): (StoreTrack, Arc<TrackForm>),
        asked: Option<&Next>,
        pressure: Pressure,
    ) -> Result<Self, SourceError> {
        let TrackShape::Levels(shape) = &form.shape else {
            return Err(SourceError::NoTrack(track));
        };
        let refused = |why| SourceError::Levels { track: track.number, why };
        let at = match (asked.and_then(|next| next.known_to), track.known_to) {
            (Some(asked), Some(from)) if asked < from => return Err(refused(LevelsRefused::Before { asked, from })),
            (asked, from) => asked.or(from),
        };
        let cursor = BankCursor::new(Arc::clone(store), (track.run, track.id), at, pressure).map_err(SourceError::Store)?;
        let known_to = cursor.known_to();
        // what happened at the very tick where a run ended was given too, in a tick of its own
        let has_ended = i64::from(cursor.end().is_some());
        if let Some(asked) = at.filter(|at| known_to.is_none_or(|known_to| at.0 > known_to.0.saturating_add(has_ended))) {
            return Err(refused(LevelsRefused::Past { asked, known_to }));
        }
        Ok(Self {
            shape: Arc::clone(shape),
            form,
            cursor,
            next_item: asked.map_or(track.first_item, |next| next.item),
            track,
            waits: None,
            defined: None,
            ended: false,
        })
    }

    pub fn definitions(&self) -> u64 {
        self.cursor.definitions()
    }

    /// What was given last has the changes before `next_item`. The next says the levels anew unless all of it `went`.
    pub fn went(&mut self, next_item: ItemNum, went: bool) {
        self.next_item = next_item;
        if !went {
            self.cursor.restate();
        }
    }

    /// Since when something waits.
    pub fn waits_since(&self) -> Option<Duration> {
        self.waits
    }

    /// What comes next; None once it ended. What lies open is left for others no longer than `delay_max`.
    pub fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration, delay_max: Duration) -> Poll<Result<Option<BankHeld>, SourceError>> {
        if self.ended {
            return Poll::Ready(Ok(None));
        }
        loop {
            let is_due = self.waits.is_some_and(|since| since.saturating_add(delay_max) <= now) || self.cursor.open_due();
            let open = if is_due { OpenItems::Take } else { OpenItems::Leave };
            let polled = self.cursor.poll_next(cx, open).map_err(SourceError::Store);
            if polled.is_ready() {
                self.waits = None;
                return polled;
            }
            let waits = self.cursor.has_open().then(|| self.waits.unwrap_or(now));
            // the call looked at the run anew: what came may be due at once
            let is_over = |since: Duration| since.saturating_add(delay_max) <= now;
            self.waits = waits;
            if is_due || !(waits.is_some_and(is_over) || self.cursor.open_due()) {
                return Poll::Pending;
            }
        }
    }

    /// `held` as a step.
    pub fn step(&mut self, held: BankHeld) -> Step {
        let track = self.form.number;
        let first_item = self.next_item;
        match held {
            BankHeld::Chunk { from, to, bytes } => Step::LevelsChunk { form: Arc::clone(&self.form), first_item, from, to, bytes },
            BankHeld::Open { from, to, bank } => {
                let (start, runs) = open_levels(&bank, &self.shape, from.0, to.0);
                let batch = LevelsBatch { track, first_item, from, to, start, runs };
                Step::Levels { form: Arc::clone(&self.form), batch }
            }
            BankHeld::Quiet(until) => Step::Mark(Mark { track, until }),
            BankHeld::Gap(why) => Step::Gap(Gap {
                track,
                first_item,
                items: 0,
                cause: match why {
                    BankGap::Skipped => GapCause::FellBehind,
                    BankGap::Dropped => GapCause::MemoryLimit,
                    BankGap::Pruned => GapCause::Removed,
                    BankGap::Paused => GapCause::NotRecorded,
                    BankGap::Missing => GapCause::SourceLost,
                },
            }),
            BankHeld::End => {
                self.ended = true;
                Step::End(EndOwned { track, items: first_item, how: how(self.cursor.end()) })
            }
        }
    }
}

/// The signals wanted, of each bank that is not wanted whole.
pub(crate) type Wanted = BTreeMap<TrackNum, Vec<u32>>;

/// What `open` holds from `from` up to `to`: the levels at `from`, and what changes.
fn open_levels(open: &OpenBank, shape: &Arc<BankShape>, from: i64, to: i64) -> (BankLevels, Vec<LevelsRun>) {
    let mut start = BankLevels::unknown(Arc::clone(shape));
    let mut runs = Vec::new();
    for (number, signal) in (0_u32..).zip(shape.signals()) {
        let words = signal.width.words();
        let mut before: Option<Planes<'_>> = open.level(number);
        for run in (0..).map_while(|i| open.run(number, i)) {
            let ticks = run.ticks();
            let first = ticks.partition_point(|t| *t < from);
            let end = ticks.partition_point(|t| *t < to);
            if let Some(last) = first.checked_sub(1) {
                before = run.levels().part(last, 1, words);
            }
            let gap = run.gap().filter(|(at, _)| *at < to);
            if gap.is_some_and(|(at, _)| at < from) {
                before = None;
                continue;
            }
            if first >= end && gap.is_none() {
                continue;
            }
            let mut out = LevelsRun::new(number, words);
            for (i, tick) in ticks.iter().enumerate().take(end).skip(first) {
                if let Some(level) = run.levels().part(i, 1, words) {
                    out.changes.push(*tick, levels_of(level));
                }
            }
            out.gap = gap.map(|(at, cause)| (Tick(at), cause_of(cause)));
            runs.push(out);
        }
        start.set(number, before.map(levels_of));
    }
    (start, runs)
}
