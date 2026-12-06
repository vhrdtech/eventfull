//! A series lane's new samples fading in (TL-179).
//!
//! The samples a live track gained since the frame before draw at their true places at once, the segments to them at an
//! opacity that rises from [Motion::new_segment_from](crate::theme::Motion::new_segment_from) to 1 over
//! [Motion::new_segment_fade_s](crate::theme::Motion::new_segment_fade_s) of wall time: the time of egui's input, which
//! runs while a run is paused. Only the opacity changes, and it is never 0: a sample is on screen from the frame it
//! arrives in. A lane seen for the first time, and one whose window reaches its track's end only now, draw whole.

use std::collections::BTreeMap;

use eventfull_core::TrackId;
use eventfull_view::series::SeriesLane;

use super::list::{DrawList, LaneBody};
use crate::surface::Fresh;
use crate::theme::Motion;

/// A series lane's samples as last drawn.
#[derive(Debug, Default)]
struct Seen {
    /// The track's newest sample, while the lane showed the track's end.
    newest: Option<u64>,
    /// The samples that came since, by their first: each with the wall time it first drew at.
    born: Vec<(u64, f64)>,
    /// The same fading in at this frame's opacities.
    fading: Vec<Fresh>,
}

/// The newest sample each series lane drew, and the ones fading in.
#[derive(Debug, Default)]
pub(crate) struct FreshSamples {
    seen: BTreeMap<TrackId, Seen>,
}

impl FreshSamples {
    /// Notes each series lane's newest sample in `list`, laid out over `len_px` along, at `now_s` of wall time, and
    /// the samples still fading in by `motion`; true while some are.
    pub(crate) fn note(&mut self, list: &DrawList, len_px: f64, now_s: f64, motion: &Motion) -> bool {
        self.seen.retain(|t, _| matches!(list.lanes.get(t), Some(LaneBody::Series(_))));
        let mut fading = false;
        for (track, body) in &list.lanes {
            let LaneBody::Series(lane) = body else { continue };
            let known = self.seen.contains_key(track);
            let seen = self.seen.entry(*track).or_default();
            let newest = newest(lane, len_px);
            if let (Some(before), Some(now)) = (seen.newest, newest)
                && now > before
                && known
            {
                seen.born.push((before + 1, now_s));
            }
            seen.newest = newest;
            if newest.is_none() {
                seen.born.clear();
            }
            let fade_s = motion.new_segment_fade_s;
            seen.born.retain(|(_, born_s)| fade_s > 0.0 && now_s - born_s < fade_s);
            seen.fading.clear();
            let from = f64::from(motion.new_segment_from.clamp(f32::MIN_POSITIVE, 1.0));
            for &(first, born_s) in &seen.born {
                let alpha = from + (1.0 - from) * ((now_s - born_s) / fade_s).clamp(0.0, 1.0);
                #[expect(clippy::cast_possible_truncation, reason = "an opacity from 0 to 1")]
                seen.fading.push(Fresh { from: first, alpha: alpha as f32 });
            }
            fading |= !seen.fading.is_empty();
        }
        fading
    }

    /// The samples of `track`'s lane fading in, by their first, in their order.
    pub(crate) fn of(&self, track: TrackId) -> &[Fresh] {
        self.seen.get(&track).map_or(&[], |s| &s.fading)
    }
}

/// The index of `lane`'s newest sample when the lane shows its track's end: no trace goes on past `len_px`, the
/// lane's length along. None for a lane of bits or of envelopes, and for one whose traces go on past the window.
fn newest(lane: &SeriesLane, len_px: f64) -> Option<u64> {
    if lane.digital {
        return None;
    }
    let mut newest = None;
    for p in lane.traces.iter().filter_map(|t| lane.points_of(t).last()) {
        if p.along > len_px {
            return None;
        }
        newest = newest.max(Some(p.index));
    }
    newest
}
