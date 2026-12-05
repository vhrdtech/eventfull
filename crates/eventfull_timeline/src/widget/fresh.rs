//! A series lane's newest segment fading in (TL-179).
//!
//! A sample that arrives on a live track draws its segment, from the sample before, at an opacity that rises from 0 to
//! 1 over [Motion::new_segment_fade_s](crate::theme::Motion::new_segment_fade_s) of the timeline's play clock. Its
//! place is its own from the first frame: only the opacity changes. A lane seen for the first time draws whole.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use eventfull_core::TrackId;
use eventfull_view::series::SeriesLane;

use super::worker::{DrawList, LaneBody};
use crate::surface::Fresh;

/// A track's newest sample drawn, and when it first drew.
#[derive(Debug, Clone, Copy)]
struct Seen {
    index: u64,
    since_s: f64,
}

/// The newest sample each series lane drew, and the ones fading in.
#[derive(Debug, Default)]
pub(crate) struct FreshSamples {
    seen: BTreeMap<TrackId, Seen>,
    fading: BTreeMap<TrackId, Fresh>,
}

impl FreshSamples {
    /// Notes each series lane's newest sample in `list` at `now_s` of the play clock, and the ones whose segments are
    /// still fading in over `fade_s`; true while one is.
    pub(crate) fn note(&mut self, list: &DrawList, now_s: f64, fade_s: f64) -> bool {
        self.seen.retain(|t, _| list.lanes.contains_key(t));
        self.fading.clear();
        for (track, body) in &list.lanes {
            let (LaneBody::Series(lane), Some(&(_, len_px))) = (body, list.laid_over.get(track)) else {
                continue;
            };
            let Some(index) = newest(lane, len_px) else { continue };
            let seen = match self.seen.entry(*track) {
                Entry::Vacant(e) => *e.insert(Seen { index, since_s: f64::NEG_INFINITY }),
                Entry::Occupied(mut e) => {
                    if index > e.get().index {
                        e.insert(Seen { index, since_s: now_s });
                    }
                    *e.get()
                }
            };
            let alpha = if fade_s > 0.0 { (now_s - seen.since_s) / fade_s } else { 1.0 };
            if alpha < 1.0 {
                #[expect(clippy::cast_possible_truncation, reason = "an opacity from 0 to 1")]
                let alpha = alpha.max(0.0) as f32;
                self.fading.insert(*track, Fresh { index: seen.index, alpha });
            }
        }
        !self.fading.is_empty()
    }

    /// The newest sample of `track`'s lane while its segment fades in.
    pub(crate) fn of(&self, track: TrackId) -> Option<Fresh> {
        self.fading.get(&track).copied()
    }
}

/// The index of `lane`'s newest sample when it is its track's last: no sample of a trace lies past it, `len_px` the
/// lane's length along. None for a lane of bits, or one whose traces go on past the window.
fn newest(lane: &SeriesLane, len_px: f64) -> Option<u64> {
    if lane.digital {
        return None;
    }
    lane.traces
        .iter()
        .filter_map(|t| lane.points_of(t).last())
        .filter(|p| p.along <= len_px)
        .map(|p| p.index)
        .max()
}
