//! What a host says on the facts line of a lane's head in place of the track's own facts, and in the card over it
//! (TL-319).

use eventfull_store::LaneTrack;

use super::Timeline;

/// A host's facts for a track's lane: what the track is, or how it was made.
///
/// The head shows `text`; the card over the line shows the title, the rows and the note, each left out where empty.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeadFacts {
    /// The head's line, a few words with a ` · ` between two facts: `FFT 1024 · Hann`.
    pub text: String,
    /// The card's title, what the track is: `Spectrogram`; empty: the line itself.
    pub title: String,
    /// The card's facts, a name and a value each.
    pub rows: Vec<HeadFact>,
    /// What no name and value say, a sentence or two.
    pub note: String,
}

/// One fact of a card.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeadFact {
    /// What it is: `window`.
    pub name: String,
    /// Its value as text: `1024`.
    pub value: String,
    /// The value's unit, drawn dimmer after it; empty for none.
    pub unit: String,
}

impl HeadFacts {
    /// Whether it says nothing at all.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl Timeline {
    /// Shows `facts` on the head of `track`'s lane from the next frame on, in place of the track's own (TL-319); none
    /// shows those again. On a head without a line for them they show in its name's card. The timeline keeps them: a
    /// host gives them when they change, not each frame.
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
