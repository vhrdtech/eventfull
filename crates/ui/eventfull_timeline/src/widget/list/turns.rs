//! How an orientation's track stands at the pointer's tick and at the playhead's, read for the cards that show it turned
//! (TL-390).

use eventfull_store::{LaneTrack, Store};
use eventfull_time::Tick;
use eventfull_view::TimeAxis;
use eventfull_view::icons::{IconLane, IconValue};

use super::Request;
use crate::lane::layout::{Common, LaneBody, lay_out_icon_at};
use crate::lane::reads::Readers;

/// A track and the tick of the view's clock its orientation is asked at.
pub(crate) type TurnAsk = (LaneTrack, Tick);

/// One orientation read alone, its room kept between lists.
#[derive(Debug, Default)]
pub(crate) struct TurnRead {
    /// What was read; none where nothing was asked or the track does not read: its lane says why.
    ask: Option<TurnAsk>,
    body: LaneBody,
}

impl TurnRead {
    /// The value read for `ask` and the lane that holds it; none where there is none there.
    pub(crate) fn value(&self, ask: TurnAsk) -> Option<(&IconLane, IconValue<'_>)> {
        let LaneBody::Icons(lane) = &self.body else { return None };
        let icon = lane.icons.first().filter(|_| self.ask == Some(ask))?;
        Some((lane, lane.value(icon)?))
    }
}

/// Reads what `r` asks into `reads`, each as the lane of its track reads it at the cursor.
pub(super) fn read(store: &Store, readers: &mut Readers, (common, axis): (&Common<'_>, &TimeAxis), r: &Request, reads: &mut [TurnRead; 2]) {
    for (asked, read) in r.turned.iter().zip(reads) {
        read.ask = None;
        let Some((track, tick)) = *asked else { continue };
        // the tick counts the view's clock: a track of another one reads nothing by it
        let facts = common.tracks.stored(track).filter(|f| f.clock == r.clock.key());
        let lane = r.lanes.iter().find(|a| a.track == track);
        let (Some(facts), Some(lane)) = (facts, lane) else { continue };
        let of = (facts, f64::from(lane.across_px), None, lane.readout);
        if lay_out_icon_at(store, readers, (common, axis, &r.clock), of, tick, &mut read.body).is_ok() {
            read.ask = *asked;
        }
    }
}
