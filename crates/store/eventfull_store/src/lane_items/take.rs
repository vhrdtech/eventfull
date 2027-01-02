//! An ask's lanes taken at one version of the project.

use std::sync::Arc;

use eventfull_core::TouchedTracks;
use eventfull_time::ClockKey;

use super::ask::{ItemsRefused, LaneAsk, LaneEnd, LaneStamp, Question, Within};
use super::ranges::Group;
use super::stamp::Stamping;
use super::{LaneItems, TRIES_MAX};
use crate::StoreError;
use crate::files::away::whole;
use crate::kept_timeline::LayersStamp;
use crate::timeline::{Timeline, TimelineTrack};

/// The lanes of an ask as of one version.
pub(super) struct Taken {
    pub version: u64,
    pub lanes: Vec<TakenLane>,
}

pub(super) struct TakenLane {
    pub clock: Option<ClockKey>,
    pub what: What,
}

pub(super) enum What {
    /// Answered without a read
    Ended(LaneEnd),
    Read(ToRead),
}

/// A lane whose items are read.
pub(super) struct ToRead {
    pub track: Arc<TimelineTrack>,
    pub stamp: LaneStamp,
    /// The parts of it found bad when the stamp was made
    pub faults: u64,
    pub groups: Vec<Group>,
}

/// What the lanes taken rest on.
#[derive(PartialEq)]
struct Moment {
    layers: LayersStamp,
    compacts: u64,
}

impl Moment {
    /// The tracks that may differ between it and `later`: all where more than the project's entries moved.
    fn touched_until(&self, later: &Self, items: &LaneItems) -> TouchedTracks {
        let (from, to) = (self.layers.project.version, later.layers.project.version);
        let project = crate::kept_timeline::ProjectStamp { version: to, ..self.layers.project.clone() };
        let only_entries = Self {
            layers: LayersStamp { project, ..self.layers.clone() },
            compacts: self.compacts,
        };
        if only_entries != *later {
            return TouchedTracks::All;
        }
        items.inner.project.inner().touched_since(from, to)
    }
}

impl LaneItems {
    fn moment(&self) -> Moment {
        Moment {
            layers: self.inner.layers_stamp(),
            compacts: self.inner.project.inner().compacts(),
        }
    }

    /// The lanes of `question` as of one version: those touched by an entry made meanwhile are taken again.
    pub(super) fn take(&self, question: &Question) -> Result<Taken, ItemsRefused> {
        let mut lanes: Vec<Option<TakenLane>> = question.lanes.iter().map(|_| None).collect();
        let mut moment = self.moment();
        for _ in 0..TRIES_MAX {
            let timeline = Timeline::now(&self.inner, &question.apart);
            for (asked, lane) in question.lanes.iter().zip(&mut lanes).filter(|(_, l)| l.is_none()) {
                *lane = Some(self.take_lane(&timeline, question, asked)?);
            }
            let now = self.moment();
            let touched = moment.touched_until(&now, self);
            for (asked, lane) in question.lanes.iter().zip(&mut lanes) {
                if touched.has(asked.lane.track) {
                    *lane = None;
                }
            }
            moment = now;
            if lanes.iter().all(Option::is_some) {
                let lanes: Vec<TakenLane> = lanes.into_iter().flatten().collect();
                self.count_taken(&lanes);
                return Ok(Taken { version: moment.layers.project.version, lanes });
            }
        }
        Err(ItemsRefused::Moving)
    }

    fn count_taken(&self, lanes: &[TakenLane]) {
        use std::sync::atomic::Ordering::Relaxed;
        for lane in lanes {
            match &lane.what {
                What::Read(_) => self.lanes_read.fetch_add(1, Relaxed),
                What::Ended(LaneEnd::Same(_)) => self.lanes_same.fetch_add(1, Relaxed),
                What::Ended(_) => 0,
            };
        }
    }

    /// Lane `asked` as `timeline` has it; bytes of another PC that are not here fail the ask, other faults end the lane.
    fn take_lane(&self, timeline: &Timeline, question: &Question, asked: &LaneAsk) -> Result<TakenLane, ItemsRefused> {
        let track = match asked.lane.run {
            Some(run) => whole(|| timeline.pinned_track(run, asked.lane.track)),
            None => timeline.lane(asked.lane),
        };
        let ended = |clock, end| Ok(TakenLane { clock, what: What::Ended(end) });
        let track = match track {
            Ok(track) => track,
            Err(e) if e.is_away() => return Err(e.into()),
            Err(e) => return ended(None, failed(&e)),
        };
        if track.has_other_than_items() {
            return ended(track.clock, LaneEnd::OtherKind);
        }
        let ranges = match question.within(track.clock) {
            Within::OtherClock(clock) => return ended(track.clock, LaneEnd::OtherClock { clock }),
            Within::Ranges(ranges) => Some(ranges),
            Within::Every => None,
        };
        #[cfg(test)]
        super::tests::between();
        let faults = track.faults();
        let stamp = Stamping::of(self.nonce, question, asked, ranges).track(&track, faults);
        if asked.stamp == Some(stamp) {
            return ended(track.clock, LaneEnd::Same(stamp));
        }
        let groups = match ranges {
            None => vec![Group::all()],
            Some(ranges) => Group::of(ranges, |from, to| track.reads_over(from, to)),
        };
        Ok(TakenLane {
            clock: track.clock,
            what: What::Read(ToRead { track, stamp, faults, groups }),
        })
    }
}

/// The end of a lane that did not read.
pub(super) fn failed(e: &StoreError) -> LaneEnd {
    LaneEnd::Failed { why: e.to_string() }
}
