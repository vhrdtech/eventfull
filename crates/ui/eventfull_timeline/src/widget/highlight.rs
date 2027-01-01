//! The items another view marked (AX-2), as each lane numbers them: a late item's number is its place among all of the
//! track's, which no other view knows (TL-388).

use std::collections::BTreeMap;

use eventfull_store::LaneTrack;
use eventfull_view::Highlight;
use eventfull_view::events::LayerNumbering;

use super::Timeline;

/// The highlight as each lane that shows its track numbers it.
#[derive(Default)]
pub(super) struct Highlights {
    /// What was marked when it was numbered.
    of: Option<Highlight>,
    /// What each lane's numbers stood on then.
    seen: BTreeMap<LaneTrack, Vec<LayerNumbering>>,
    pub(super) lanes: BTreeMap<LaneTrack, Highlight>,
}

impl Timeline {
    /// Numbers `highlight` as the lanes showing its track do, those whose numbers moved since the last frame alone.
    pub(super) fn number_highlight(&mut self, highlight: Option<&Highlight>) {
        if self.highlights.of.as_ref() != highlight {
            self.highlights = Highlights { of: highlight.cloned(), ..Highlights::default() };
        }
        let Some(h) = highlight else { return };
        let by = (&self.request, &*self.shown.tracks);
        let asks = self.request.lanes.iter().map(|a| a.track).filter(|t| t.track == h.track);
        for lane in asks {
            let seen = self.highlights.seen.get(&lane);
            let found = self.list_layout.with_layers(&self.store, by, lane, |layers| {
                let now = layers.numbering();
                let moved = (seen != Some(&now)).then(|| h.on_lane(layers)).transpose()?;
                Ok((now, moved))
            });
            match found {
                Some((_, None)) => {}
                Some((now, Some(on_lane))) => {
                    self.highlights.seen.insert(lane, now);
                    self.highlights.lanes.insert(lane, on_lane);
                }
                // a lane that does not read outlines nothing
                None => {
                    self.highlights.seen.remove(&lane);
                    self.highlights.lanes.remove(&lane);
                }
            }
        }
    }
}
