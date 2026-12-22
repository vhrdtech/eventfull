//! What a host says on the facts line of a lane's head in place of the track's own facts (TL-319).

use eventfull_store::LaneTrack;

use super::Timeline;
use crate::cut::Cut;
use crate::head::PaintedHead;

/// A host's facts for a track's lane: what the track is, or how it was made, in a few words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeadFacts {
    /// The words, a ` · ` between two facts: `FFT 1024 · Hann`.
    pub text: String,
    /// What they mean, shown while the pointer rests on them; empty: nothing more.
    pub hover: String,
}

impl HeadFacts {
    /// Makes the facts painted in `head` answer the pointer with their hover text, after the words themselves where
    /// the head cut them.
    pub(super) fn answer(&self, head: &mut PaintedHead) {
        let Some(rect) = head.facts.filter(|_| !self.hover.is_empty()) else {
            return;
        };
        if let Some(cut) = head.cuts.iter_mut().find(|c| c.rect == rect) {
            cut.full = format!("{}\n{}", cut.full, self.hover);
        } else {
            head.cuts.push(Cut { rect, shown: self.text.clone(), full: self.hover.clone() });
        }
    }
}

impl Timeline {
    /// Shows `facts` on the head of `track`'s lane from the next frame on, in place of the track's own (TL-319); none
    /// shows those again. On a head without a line for them they show on its name's tooltip. The timeline keeps them:
    /// a host gives them when they change, not each frame.
    pub fn set_head_facts(&mut self, track: impl Into<LaneTrack>, facts: Option<HeadFacts>) {
        let track = track.into();
        match facts {
            Some(facts) => self.head_facts.insert(track, facts),
            None => self.head_facts.remove(&track),
        };
    }

    /// The host's facts of `track`'s lane; none where the track's own show.
    pub fn head_facts(&self, track: impl Into<LaneTrack>) -> Option<&HeadFacts> {
        self.head_facts.get(&track.into())
    }
}
