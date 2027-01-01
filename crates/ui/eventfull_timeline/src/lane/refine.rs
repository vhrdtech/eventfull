//! Coarse blocks of lanes over files of another PC made exact (TL-378): once a view stands still and its lanes are drawn,
//! the times those blocks lack are asked for in the background, within a budget of bytes a view.
//!
//! What was asked is dropped with a pan or a zoom. Blocks with errors come first, then those with warnings, then the
//! nearest to the pointer. What the budget does not reach stays coarse, and is marked so. A view that never stands still,
//! such as one that follows a live run, is not refined.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_store::{LackingTimes, LaneTrack, ReadView};
use eventfull_view::TimeAxis;
use eventfull_view::away::missed;
use eventfull_view::events::{CoarseMark, EventLane, EventLayers, Severity};

use super::layout::LaneBody;
use crate::widget::list::away::jumped;

/// What a view may fetch to make its coarse blocks exact, in bytes, unless its options say otherwise.
pub const REFINE_BYTES_PER_VIEW: u64 = 4 << 20;

/// A chunk's times asked for.
#[derive(Debug, Clone, Copy)]
struct Asked {
    /// Past its last item.
    end: u64,
    /// Bytes counted against the budget.
    counted: u64,
    /// Bytes it lacked when it was asked for last.
    lacked: u64,
    /// Whether it still lacked them at the last look.
    is_away: bool,
}

/// What is asked for the coarse blocks of a view.
#[derive(Default)]
pub(crate) struct Refine {
    /// What the asks are made for: they go with it.
    view: ReadView,
    /// [ReadView::answered] at the last look.
    answered: u64,
    /// The lanes with a coarse block whose times were all here at the last look.
    ready: BTreeSet<LaneTrack>,
    /// The axis of the last look.
    shown: Option<TimeAxis>,
    /// The view moved since the last look: the next look at the same axis asks.
    is_due: bool,
    /// The frame the view moved in last: one frame may lay its lanes out more than once.
    moved_in: u64,
    /// Where the chunks of a coarse block lie is on its way too: they are asked for once that is here.
    is_locating: bool,
    /// The chunks asked for that the view still shows, by their first item.
    asked: BTreeMap<(LaneTrack, u64), Asked>,
}

/// A block to refine: how soon, the chunk and what it lacks.
struct Wanted {
    lane: LaneTrack,
    chunk: LackingTimes,
    /// Asked for before, then by flags: errors, unknown ones, warnings, the rest.
    turn: (bool, u8),
    /// Points from the pointer.
    far_px: f64,
}

impl core::fmt::Debug for Refine {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Refine")
            .field("asked", &self.asked.len())
            .field("is_due", &self.is_due)
            .finish_non_exhaustive()
    }
}

/// The event lane of `body`, a packet lane's too.
pub(crate) fn events_of(body: &LaneBody) -> Option<&EventLane> {
    match body {
        LaneBody::Events(lane) => Some(lane),
        LaneBody::Packets(lane) => Some(lane.events()),
        _ => None,
    }
}

/// The coarse blocks `body` shows.
pub(crate) fn coarse_of(body: &LaneBody) -> &[CoarseMark] {
    events_of(body).map_or(&[], |lane| &lane.coarse)
}

impl Refine {
    /// Whether times asked for are on their way, or are to be asked for once the view stands still.
    pub(crate) fn is_refining(&self) -> bool {
        self.is_due || self.is_locating || self.asked.values().any(|a| a.is_away)
    }

    /// Whether the next frame of the same view asks for something.
    pub(crate) fn is_due(&self) -> bool {
        self.is_due
    }

    /// Whether something asked for came since the last look.
    pub(crate) fn is_answered(&self) -> bool {
        self.view.answered() != self.answered
    }

    /// Whether a lane with coarse blocks, laid out again, may show one of them exact.
    pub(crate) fn may_show_any(&self) -> bool {
        self.is_answered() || !self.ready.is_empty()
    }

    /// Whether `body` of `lane`, laid out again, may show a coarse block exact.
    pub(crate) fn may_show_more(&self, lane: LaneTrack, body: &LaneBody) -> bool {
        !coarse_of(body).is_empty() && (self.is_answered() || self.ready.contains(&lane))
    }

    /// Notes where the view is in `frame`, whether or not its lanes are whole: one that moved drops what was asked for it
    /// before, which would come before the bytes the lanes lack now.
    pub(crate) fn follow(&mut self, frame: u64, axis: &TimeAxis) {
        if self.shown.as_ref() == Some(axis) {
            return;
        }
        // the chunks a pan still shows stay counted; another scale starts anew
        if self.shown.as_ref().is_none_or(|was| jumped(was, axis)) {
            self.asked.clear();
        }
        for a in self.asked.values_mut() {
            a.is_away = false;
        }
        self.view.renew();
        self.answered = self.view.answered();
        self.ready.clear();
        self.shown = Some(axis.clone());
        self.moved_in = frame;
        (self.is_due, self.is_locating) = (false, false);
    }

    /// Drops all of it, where the lanes are over files of this PC; allocates only after a [Self::follow].
    pub(crate) fn stop(&mut self) {
        if self.shown.is_some() {
            *self = Self::default();
        }
    }

    /// Looks at what `lanes` show on `axis` once each is drawn, after [Self::follow]: a view that moved in this frame waits
    /// for the next one, one that stands asks for what its coarse blocks lack, `budget` bytes in all.
    /// `frame` counts the frames, `with_layers` lends the layers of a lane; `pointer` is where the pointer lies along the lanes.
    pub(crate) fn look<'a>(
        &mut self,
        (frame, axis, pointer, budget): (u64, &TimeAxis, Option<f64>, u64),
        lanes: impl Iterator<Item = (LaneTrack, &'a LaneBody)> + Clone,
        mut with_layers: impl FnMut(LaneTrack, &mut dyn FnMut(EventLayers<'_, '_>)),
    ) {
        let coarse = lanes.clone().filter(|(_, body)| !coarse_of(body).is_empty());
        if self.moved_in == frame {
            self.is_due |= coarse.clone().next().is_some();
            return;
        }
        (self.is_due, self.is_locating) = (false, false);
        let shows: BTreeMap<LaneTrack, (u64, u64)> = lanes.filter_map(|(t, body)| Some((t, shown(events_of(body)?)?))).collect();
        self.asked
            .retain(|(lane, first), a| shows.get(lane).is_some_and(|(from, to)| first < to && a.end > *from));
        for a in self.asked.values_mut() {
            a.is_away = false;
        }
        let at = pointer.unwrap_or(axis.len_px() / 2.0);
        let view = self.view.clone();
        self.answered = view.answered();
        self.ready.clear();
        view.read(|| {
            let mut wanted = Vec::new();
            for (lane, body) in coarse {
                let mut is_whole = true;
                with_layers(lane, &mut |layers| is_whole = self.want((lane, coarse_of(body), at), layers, &mut wanted));
                self.is_locating |= !is_whole && budget > 0;
            }
            for (lane, chunks) in self.take(wanted, budget) {
                // a read that fails here is made again by the lane, which says why
                with_layers(lane, &mut |layers| drop(layers.bring_times(&chunks)));
            }
        });
    }

    /// The chunks the blocks `coarse` of `lane` lack, into `out`; whether where they lie is known of every block.
    fn want(&mut self, (lane, coarse, at): (LaneTrack, &[CoarseMark], f64), layers: EventLayers<'_, '_>, out: &mut Vec<Wanted>) -> bool {
        let mut is_whole = true;
        for block in coarse {
            let far_px = (block.along.0 - at).max(at - block.along.1).max(0.0);
            let chunks = match layers.lacking_times(&block.ordinals) {
                Ok(chunks) => chunks,
                // pages of the index on another PC are asked for by the read that met them; any other fault is the lane's to say
                Err(e) => {
                    is_whole &= missed(&e).is_none();
                    continue;
                }
            };
            if chunks.is_empty() {
                self.ready.insert(lane);
            }
            for chunk in chunks {
                let is_new = !self.asked.contains_key(&(lane, chunk.items.start));
                let turn = (
                    is_new,
                    match block.severity {
                        // flags not read may say an error too
                        Some(Severity::Error) => 0,
                        None => 1,
                        Some(Severity::Warning) => 2,
                        Some(Severity::Normal) => 3,
                    },
                );
                out.push(Wanted { lane, chunk, turn, far_px });
            }
        }
        is_whole
    }

    /// Of `wanted`, the most pressing first, what `budget` bytes still reach, by lane: noted as asked.
    fn take(&mut self, mut wanted: Vec<Wanted>, budget: u64) -> BTreeMap<LaneTrack, Vec<LackingTimes>> {
        wanted.sort_by(|a, b| a.turn.cmp(&b.turn).then(a.far_px.total_cmp(&b.far_px)));
        let mut left = budget.saturating_sub(self.asked.values().map(|a| a.counted).sum());
        let mut out: BTreeMap<LaneTrack, Vec<LackingTimes>> = BTreeMap::new();
        for Wanted { lane, chunk, .. } in wanted {
            let key = (lane, chunk.items.start);
            let was = self.asked.get(&key).copied();
            // a chunk's head may say that its times are longer than what was asked for first: that much more is counted
            let more = if was.is_some_and(|a| a.lacked == chunk.bytes) {
                0
            } else {
                chunk.bytes
            };
            if more > left {
                continue;
            }
            left -= more;
            let counted = was.map_or(0, |a| a.counted) + more;
            self.asked.insert(
                key,
                Asked {
                    end: chunk.items.end,
                    counted,
                    lacked: chunk.bytes,
                    is_away: true,
                },
            );
            let of_lane = out.entry(lane).or_default();
            if of_lane.last().is_none_or(|c| c.items != chunk.items) {
                of_lane.push(chunk);
            }
        }
        out
    }
}

/// The items `lane` shows, from and to; None for an empty lane.
fn shown(lane: &EventLane) -> Option<(u64, u64)> {
    let from = lane.marks.iter().map(|m| m.ordinals.start).min()?;
    let to = lane.marks.iter().map(|m| m.ordinals.end).max()?;
    Some((from, to))
}

#[cfg(test)]
mod tests {
    use eventfull_core::TrackId;

    use super::*;

    fn lane() -> LaneTrack {
        LaneTrack::of(TrackId(1))
    }

    /// The chunk of items `first` to `first + 10`, lacking `bytes`, new unless asked for before.
    fn wanted(refine: &Refine, (first, bytes): (u64, u64), rank: u8, far_px: f64) -> Wanted {
        let is_new = !refine.asked.contains_key(&(lane(), first));
        Wanted {
            lane: lane(),
            chunk: LackingTimes { items: first..first + 10, bytes },
            turn: (is_new, rank),
            far_px,
        }
    }

    fn firsts(taken: &BTreeMap<LaneTrack, Vec<LackingTimes>>) -> Vec<u64> {
        taken.values().flatten().map(|c| c.items.start).collect()
    }

    /// Errors come first, then warnings, then what is nearest to the pointer, as far as the budget reaches.
    #[test]
    fn the_budget_goes_to_errors_first_then_to_the_nearest() {
        let mut refine = Refine::default();
        let all = |r: &Refine| {
            vec![
                wanted(r, (0, 100), 2, 5.0),
                wanted(r, (10, 100), 2, 1.0),
                wanted(r, (20, 100), 0, 90.0),
                wanted(r, (30, 100), 1, 80.0),
            ]
        };
        let ask = all(&refine);
        assert_eq!(firsts(&refine.take(ask, 350)), [20, 30, 10]);
        let again = all(&refine);
        assert_eq!(firsts(&refine.take(again, 350)).len(), 3, "asked again, counted once, nothing beside them");
        assert!(refine.is_refining());
        let none = all(&Refine::default());
        assert!(firsts(&Refine::default().take(none, 0)).is_empty(), "no budget");
    }

    /// A chunk whose head says that its times are longer takes the rest before a new one, and it counts.
    #[test]
    fn a_chunk_begun_is_finished_first() {
        let mut refine = Refine::default();
        let first = vec![wanted(&refine, (0, 100), 2, 50.0)];
        refine.take(first, 300);
        let next = vec![wanted(&refine, (10, 100), 0, 0.0), wanted(&refine, (0, 150), 2, 50.0)];
        assert_eq!(firsts(&refine.take(next, 300)), [0]);
        assert_eq!(refine.asked.values().map(|a| a.counted).sum::<u64>(), 250);
    }
}
