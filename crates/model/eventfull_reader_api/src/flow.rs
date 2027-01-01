//! The recordings of a job as they come through the feed.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use eventfull_feed_api::{EndOwned, Gap, HowOwned};
use eventfull_time::{Clock, Tick};
use ww_tape::series::SeriesGrid;
use ww_tape::{ClockNum, ItemNum, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::{Amount, FRAME_WAIT_MAX, FeedBreach, ROOM_FRAMES_MAX, RecordingOwned, Short, TrackBreach, WantedRecordingOwned};

/// The recordings that were asked for, and the feed of the one that is being written.
#[derive(Debug, Clone, Default)]
pub(crate) struct Flow {
    /// Those not opened yet, the next one last.
    wanted: Vec<WantedRecordingOwned>,
    /// The number of the last attach.
    attach: u32,
    /// The last one opened. It stays until the next, as the answers to its last frames come after them.
    open: Option<Open>,
    /// The tracks that ended with fewer items than the file states.
    short: BTreeSet<(u16, TrackNum)>,
}

/// A recording whose feed runs or has ended.
#[derive(Debug, Clone)]
struct Open {
    recording: u16,
    attached: bool,
    /// The frames taken of this attach.
    taken: u64,
    /// The count the last `Next::Room` named.
    until: u64,
    /// Whether frames were taken since the module last had to show progress.
    fresh: bool,
    ended: bool,
    clocks: BTreeMap<ClockNum, Clock>,
    tracks: BTreeMap<TrackNum, Track>,
}

/// A track that was asked for.
#[derive(Debug, Clone)]
struct Track {
    def: TrackDefOwned,
    stated: Option<u64>,
    defined: bool,
    /// The number of its next item.
    next: ItemNum,
    /// The number and the time of the last item that came.
    last: Option<(u64, Tick)>,
    /// Up to where its levels came, of a bank
    known_to: Option<Tick>,
    ended: bool,
}

impl Flow {
    pub fn new(wanted: &[WantedRecordingOwned]) -> Self {
        Self {
            wanted: wanted.iter().rev().cloned().collect(),
            ..Self::default()
        }
    }

    /// Whether a recording was opened: then no row of a table may come.
    pub const fn has_begun(&self) -> bool {
        self.open.is_some()
    }

    /// The module opens `recording`. `found` gives what was said of it.
    pub fn open(&mut self, recording: u16, found: &[RecordingOwned]) -> Result<(), FeedBreach> {
        self.is_whole()?;
        let undue = FeedBreach::NotDue { recording };
        let wanted = self.wanted.pop_if(|next| next.recording == recording).ok_or(undue)?;
        let said = found.get(usize::from(recording)).ok_or(undue)?;
        let asked: BTreeSet<_> = wanted.tracks.iter().collect();
        let tracks = said.tracks.iter().filter(|track| asked.contains(&track.def.number)).map(|track| {
            let stated = match track.amount {
                Some(Amount::Stated(items)) => Some(items),
                _ => None,
            };
            (track.def.number, Track::new(once(&track.def), stated))
        });
        let clocks = said.clocks.iter().filter_map(|found| Some((found.number, Clock::try_from(&found.clock).ok()?)));
        self.open = Some(Open {
            recording,
            attached: false,
            taken: 0,
            until: 0,
            fresh: false,
            ended: false,
            clocks: clocks.collect(),
            tracks: tracks.collect(),
        });
        Ok(())
    }

    /// Whether the last recording that was opened is over.
    fn is_whole(&self) -> Result<(), FeedBreach> {
        match &self.open {
            Some(open) if !open.ended => Err(FeedBreach::NotWhole { recording: open.recording }),
            _ => Ok(()),
        }
    }

    /// Whether every recording has come whole.
    pub fn is_done(&self) -> Result<(), FeedBreach> {
        self.is_whole()?;
        match self.wanted.last() {
            Some(next) => Err(FeedBreach::NotWhole { recording: next.recording }),
            None => Ok(()),
        }
    }

    /// Whether `short` names every track that is short, each once, and one of the `left_out` things for it.
    pub fn check_short(&self, short: &[Short], left_out: usize) -> Result<(), FeedBreach> {
        let mut missing = self.short.clone();
        for one in short {
            let is_right = usize::from(one.left_out) < left_out && missing.remove(&(one.recording, one.track));
            if !is_right {
                return Err(FeedBreach::Excuse { recording: one.recording, track: one.track });
            }
        }
        match missing.first() {
            Some(&(recording, track)) => Err(FeedBreach::Short { recording, track }),
            None => Ok(()),
        }
    }

    pub fn attached(&mut self, number: u32) -> Result<(), FeedBreach> {
        let before = self.attach;
        let open = self.open.as_mut().filter(|open| !open.attached).ok_or(FeedBreach::NoFeed)?;
        if number <= before {
            return Err(FeedBreach::Attach { number, before });
        }
        open.attached = true;
        self.attach = number;
        Ok(())
    }

    /// The recording whose feed runs, before its end.
    fn running(&mut self) -> Result<&mut Open, FeedBreach> {
        self.open.as_mut().filter(|open| open.attached && !open.ended).ok_or(FeedBreach::NoFeed)
    }

    /// The feed as an answer or a call may name it, also after its end.
    fn fed(&self) -> Result<&Open, FeedBreach> {
        self.open.as_ref().filter(|open| open.attached).ok_or(FeedBreach::NoFeed)
    }

    pub fn clock(&mut self, number: ClockNum, clock: &Clock) -> Result<(), FeedBreach> {
        if self.running()?.clocks.get(&number) == Some(clock) {
            Ok(())
        } else {
            Err(FeedBreach::Clock { clock: number })
        }
    }

    /// Lets `act` go on with the track `number`.
    fn track(&mut self, number: TrackNum, act: impl FnOnce(&mut Track) -> Result<(), TrackBreach>) -> Result<(), FeedBreach> {
        let track = self.running()?.tracks.get_mut(&number).ok_or(TrackBreach::Unasked);
        track.and_then(act).map_err(|how| FeedBreach::Track { track: number, how })
    }

    pub fn defined(&mut self, def: &TrackDefOwned) -> Result<(), FeedBreach> {
        self.track(def.number, |track| {
            track.defined = true;
            if track.def == once(def) {
                Ok(())
            } else {
                Err(TrackBreach::Definition)
            }
        })
    }

    pub fn items(&mut self, track: TrackNum, first: ItemNum, count: u64, last: Tick) -> Result<(), FeedBreach> {
        self.track(track, |track| {
            track.takes()?;
            if track.is_bank() {
                return Err(TrackBreach::Kind);
            }
            let end = track.go_on(first, count)?;
            track.last = Some((end, last));
            Ok(())
        })
    }

    pub fn levels(&mut self, track: TrackNum, first: ItemNum, count: u64, (from, to): (Tick, Tick)) -> Result<(), FeedBreach> {
        self.track(track, |track| {
            track.takes()?;
            if !track.is_bank() {
                return Err(TrackBreach::Kind);
            }
            if from >= to || track.known_to.is_some_and(|known_to| from < known_to) {
                return Err(TrackBreach::Time { from, to });
            }
            if count == 0 {
                // the levels at a time, and that nothing changes after it
                track.is_next(first)?;
            } else {
                track.go_on(first, count)?;
            }
            track.known_to = Some(to);
            Ok(())
        })
    }

    pub fn gap(&mut self, gap: &Gap) -> Result<(), FeedBreach> {
        self.track(gap.track, |track| {
            if track.is_bank() {
                track.takes()?;
                // nobody knows how many changes are lost
                return if gap.items == 0 {
                    track.is_next(gap.first_item)
                } else {
                    Err(TrackBreach::Kind)
                };
            }
            let end = track.go_on(gap.first_item, gap.items)?;
            if track.keeps_time(end) { Ok(()) } else { Err(TrackBreach::Range) }
        })
    }

    pub fn track_ended(&mut self, end: &EndOwned) -> Result<(), FeedBreach> {
        self.track(end.track, |track| {
            track.takes()?;
            track.is_next(end.items)?;
            if end.how != HowOwned::Finished {
                return Err(TrackBreach::Unfinished);
            }
            track.ended = true;
            Ok(())
        })
    }

    pub fn frames(&mut self, taken: u64) -> Result<(), FeedBreach> {
        let open = self.open.as_mut().filter(|open| open.attached).ok_or(FeedBreach::NoFeed)?;
        let before = open.taken;
        if taken < before || (open.ended && taken > before) {
            return Err(FeedBreach::Taken { taken, before });
        }
        open.fresh |= taken > before;
        open.taken = taken;
        Ok(())
    }

    pub fn ended(&mut self, recording: u16, finished: bool) -> Result<(), FeedBreach> {
        let open = self.running()?;
        let all = open.tracks.values().all(|track| track.ended);
        if open.recording != recording || !finished || !all {
            return Err(FeedBreach::NotWhole { recording });
        }
        if open.until > open.taken {
            return Err(FeedBreach::Unmet { until: open.until, taken: open.taken });
        }
        open.ended = true;
        let short = open.tracks.iter().filter(|(_, track)| track.stated.is_some_and(|stated| track.next.get() < stated));
        let short: Vec<_> = short.map(|(number, _)| (recording, *number)).collect();
        self.short.extend(short);
        Ok(())
    }

    /// The module has no room until the host has taken `until` frames.
    pub fn room(&mut self, until: u64) -> Result<(), FeedBreach> {
        let open = self.fed()?;
        let most = if open.ended {
            open.taken
        } else {
            open.taken.saturating_add(ROOM_FRAMES_MAX)
        };
        let before = open.until;
        if until <= before || until > most {
            return Err(FeedBreach::Room { until, before, most });
        }
        if let Some(open) = &mut self.open {
            open.until = until;
        }
        Ok(())
    }

    /// Whether the host may call `take` after `Next::Open`: the feed is attached.
    pub fn is_attached(&self) -> Result<(), FeedBreach> {
        self.fed().map(drop)
    }

    /// Whether the host may call `take` after `Next::Room`: the frames were taken.
    pub fn has_room(&self) -> Result<(), FeedBreach> {
        let Open { until, taken, .. } = *self.fed()?;
        if taken >= until {
            Ok(())
        } else {
            Err(FeedBreach::Unmet { until, taken })
        }
    }

    /// The host has waited so long for a frame.
    pub fn waited(&self, silent: Duration) -> Result<(), FeedBreach> {
        match self.has_room() {
            Err(FeedBreach::Unmet { until, taken }) if silent >= FRAME_WAIT_MAX => Err(FeedBreach::Silent { until, taken }),
            _ => Ok(()),
        }
    }

    /// Whether frames were taken since the last call.
    pub fn take_fresh(&mut self) -> bool {
        self.open.as_mut().is_some_and(|open| std::mem::take(&mut open.fresh))
    }
}

impl Track {
    const fn new(def: TrackDefOwned, stated: Option<u64>) -> Self {
        Self {
            def,
            stated,
            defined: false,
            next: ItemNum::ZERO,
            last: None,
            known_to: None,
            ended: false,
        }
    }

    /// Whether it is a bank of digital signals.
    const fn is_bank(&self) -> bool {
        matches!(self.def.kind, TrackKindOwned::Levels(_))
    }

    /// Whether something of it may come.
    const fn takes(&self) -> Result<(), TrackBreach> {
        match (self.defined, self.ended) {
            (false, _) => Err(TrackBreach::Undefined),
            (true, true) => Err(TrackBreach::Over),
            (true, false) => Ok(()),
        }
    }

    /// Whether the item `first` is the next one.
    fn is_next(&self, first: ItemNum) -> Result<(), TrackBreach> {
        if first == self.next {
            Ok(())
        } else {
            Err(TrackBreach::Order { item: first, next: self.next })
        }
    }

    /// Counts `count` items from `first` on, and gives the number of the last one.
    fn go_on(&mut self, first: ItemNum, count: u64) -> Result<u64, TrackBreach> {
        self.takes()?;
        self.is_next(first)?;
        let last = count.checked_sub(1).ok_or(TrackBreach::Empty)?;
        let last = first.checked_add(last).ok_or(TrackBreach::Range)?;
        let next = last.checked_add(1).ok_or(TrackBreach::Range)?;
        if let Some(stated) = self.stated
            && next.get() > stated
        {
            return Err(TrackBreach::TooMany { stated });
        }
        self.next = next;
        Ok(last.get())
    }

    /// Whether the sample `item` has a time. Items of an events track have their own.
    fn keeps_time(&self, item: u64) -> bool {
        let TrackKindOwned::Series(grid) = &self.def.kind else {
            return true;
        };
        // samples lost at the start count from 0, as nobody knows yet when the first one was
        let (index, tick) = self.last.unwrap_or_default();
        SeriesGrid::start(index, tick.0, grid.scale).tick(grid.period, ItemNum::new(item)).is_some()
    }
}

/// `def` without the mark that its run defines it a second time.
fn once(def: &TrackDefOwned) -> TrackDefOwned {
    TrackDefOwned { defined_twice: false, ..def.clone() }
}
