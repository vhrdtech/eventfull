//! Lanes for the numbers inside the items of an events track (TRK-9): each number a view draws as a graph of its own is
//! in [Tracks] under an id of its own, so colour, scale, order and place are kept per number as for any track.
//!
//! The store keeps one track. A copy of [Tracks] with the numbers in it is a view's ([Tracks::with_fields]); what
//! reads data asks [Tracks::stored] for the facts of the track that holds it.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_core::{ShownHint, TrackId};
use ww_tape::{Dimension, TrackKey, track_id};

use super::{TrackFacts, TrackShape, Tracks};
use crate::apart::LaneTrack;

/// The name the id of a number is made with; no producer's dimension has a space in front.
const FIELD_DIMENSION: &str = " field";

/// An events track to draw as graphs of the numbers its items hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitTrack {
    /// The track.
    pub lane: LaneTrack,
    /// The path of each number in an item, in the order the type declares them: `current`, `phases.0`. One empty path for
    /// items that are a number themselves: the track's own lane is its graph then.
    pub paths: Vec<String>,
    /// Whether the items keep a lane of their own beside the graphs.
    pub items: bool,
}

/// A number of an events track's items that a view draws as a graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldFacts {
    /// The track whose items hold it.
    pub of: LaneTrack,
    /// Where the number is in an item; empty where the item is the number.
    pub path: String,
    /// Its place among the track's numbers, from 0.
    pub index: usize,
    /// The segments of the track's own path, which the number's path follows.
    pub under: usize,
    /// The facts of the track as the store has them.
    stored: Arc<TrackFacts>,
}

impl FieldFacts {
    /// The facts of the track whose items hold the number, as the store has them.
    pub fn stored(&self) -> &TrackFacts {
        &self.stored
    }
}

/// The id a view keeps the settings of the number at `path` of `track` under: the same in every session.
pub(crate) fn field_id(track: TrackId, path: &str) -> TrackId {
    if path.is_empty() {
        track
    } else {
        TrackId(track_id(TrackKey::new(track.0), [Dimension { name: FIELD_DIMENSION, value: path }]).get())
    }
}

/// The facts a view shows for the number at `path` of the items of `track`: a series of one channel.
fn facts_of_field(track: &TrackFacts, path: &str) -> TrackFacts {
    let kind = TrackShape::Series { channels: 1 };
    if path.is_empty() {
        return TrackFacts { kind, ..track.clone() };
    }
    let label = format!("{}.{path}", track.label);
    // the dimensions that tell the track apart tell its numbers apart too
    let display = format!("{label}{}", track.display.strip_prefix(track.label.as_str()).unwrap_or_default());
    let mut hints = track.hints;
    // a hue each, by its own name
    hints.colour = None;
    // hidden with its track, or by a person
    hints.shown = ShownHint::Shown;
    TrackFacts {
        id: field_id(track.id, path),
        path: track.path.iter().cloned().chain(path.split('.').map(str::to_owned)).collect(),
        label,
        display,
        kind,
        hints,
        ..track.clone()
    }
}

impl Tracks {
    /// These tracks with the numbers of the tracks `split` as lanes of their own, as version `version`, which the caller
    /// moves with every change. A track that is not here, or is no events track, stays as it is.
    #[must_use]
    pub fn with_fields(&self, split: &[SplitTrack], version: u64) -> Self {
        let mut out = Self {
            version,
            facts: self.facts.clone(),
            banks: self.banks.clone(),
            clocks: Arc::clone(&self.clocks),
            apart: self.apart.clone(),
            fields: BTreeMap::new(),
            split: BTreeMap::new(),
        };
        for s in split {
            let events = |f: &&TrackFacts| matches!(f.kind, TrackShape::Events { .. });
            let Some(track) = self.facts.get(&s.lane).filter(events) else {
                continue;
            };
            let stored = Arc::new(track.clone());
            for (index, path) in s.paths.iter().enumerate() {
                let facts = facts_of_field(track, path);
                let field = FieldFacts {
                    of: s.lane,
                    path: path.clone(),
                    index,
                    under: track.path.len(),
                    stored: Arc::clone(&stored),
                };
                out.fields.insert(facts.lane(), field);
                out.facts.insert(facts.lane(), facts);
            }
            if s.paths.iter().any(|p| !p.is_empty()) {
                out.split.insert(s.lane, s.items);
            }
        }
        out
    }

    /// The number lane `lane` draws; None for a track's own lane of anything else.
    pub fn field(&self, lane: impl Into<LaneTrack>) -> Option<&FieldFacts> {
        self.fields.get(&LaneTrack { run: None, ..lane.into() })
    }

    /// Whether the numbers of track `lane` have lanes of their own, and if so whether its items keep one too.
    pub fn split(&self, lane: impl Into<LaneTrack>) -> Option<bool> {
        self.split.get(&LaneTrack { run: None, ..lane.into() }).copied()
    }

    /// The facts to read the data of `lane` by: those of the track whose items hold it, for a number's lane.
    pub fn stored(&self, lane: impl Into<LaneTrack>) -> Option<&TrackFacts> {
        let lane = lane.into();
        match self.field(lane) {
            Some(f) => Some(f.stored()),
            None => self.get(lane),
        }
    }

    /// The facts to read each layer of the track `id` by, as [Self::parts] gives its layers.
    pub fn stored_parts(&self, id: TrackId) -> impl Iterator<Item = &TrackFacts> + '_ {
        self.parts(id).filter_map(|f| self.stored(f.lane()))
    }

    /// The lane of the track that holds the data of `lane`: itself, but for a number's.
    pub fn track_of(&self, lane: LaneTrack) -> LaneTrack {
        self.field(lane).map_or(lane, |f| LaneTrack { run: lane.run, ..f.of })
    }

    /// The facts of each track of the store, a split one's as the store has them, without the lanes of its numbers.
    pub fn stored_tracks(&self) -> impl Iterator<Item = &TrackFacts> + '_ {
        let stored = |(lane, f): (&LaneTrack, _)| match self.fields.get(lane) {
            Some(field) if field.of == *lane => Some(field.stored()),
            Some(_) => None,
            None => Some(f),
        };
        self.facts.iter().filter_map(stored)
    }
}

#[cfg(test)]
mod tests {
    use eventfull_core::{RunId, TrackHints};
    use eventfull_time::ClockKey;

    use super::*;

    fn reading() -> TrackFacts {
        TrackFacts {
            id: TrackId(7),
            project: None,
            run: RunId { record: [1; 16], nonce: 1 },
            live: false,
            label: "meter.reading".to_owned(),
            path: vec!["meter".to_owned(), "reading".to_owned()],
            display: "meter.reading (port=2)".to_owned(),
            dimensions: Vec::new(),
            clock: ClockKey(1),
            counts_time: true,
            kind: TrackShape::Events { spans: false, flags: false },
            values: None,
            relations: Vec::new(),
            hints: TrackHints::default(),
            origin: Vec::new(),
        }
    }

    fn tracks() -> Tracks {
        let f = reading();
        Tracks {
            version: 3,
            facts: BTreeMap::from([(f.lane(), f)]),
            ..Tracks::default()
        }
    }

    fn split(paths: &[&str], items: bool) -> SplitTrack {
        SplitTrack {
            lane: reading().lane(),
            paths: paths.iter().map(|p| (*p).to_owned()).collect(),
            items,
        }
    }

    #[test]
    fn each_number_has_facts_of_its_own_and_reads_its_track() {
        let raw = tracks();
        let t = raw.with_fields(&[split(&["vbus", "pos.x"], true)], 9);
        assert_eq!((t.version(), t.facts().len()), (9, 3));
        let x = LaneTrack::of(field_id(TrackId(7), "pos.x"));
        let facts = t.get(x).expect("the number's facts");
        assert_eq!(facts.lane(), x);
        assert_eq!(facts.path, ["meter", "reading", "pos", "x"]);
        assert_eq!(facts.display, "meter.reading.pos.x (port=2)");
        assert_eq!(facts.kind, TrackShape::Series { channels: 1 });
        let field = t.field(x).expect("a number");
        assert_eq!((field.path.as_str(), field.index, field.under), ("pos.x", 1, 2));
        assert_eq!(t.stored(x), raw.get(TrackId(7)));
        assert_eq!(t.track_of(x), LaneTrack::of(TrackId(7)));
        assert_eq!(t.split(TrackId(7)), Some(true));
        assert!(t.stored_tracks().eq(raw.facts()), "the store has one track");
    }

    #[test]
    fn a_track_of_one_number_keeps_its_id() {
        let raw = tracks();
        let t = raw.with_fields(&[split(&[""], false)], 4);
        assert_eq!(t.facts().len(), 1);
        assert_eq!(t.get(TrackId(7)).expect("its facts").kind, TrackShape::Series { channels: 1 });
        assert_eq!(t.stored(TrackId(7)), raw.get(TrackId(7)));
        assert_eq!(t.split(TrackId(7)), None, "its own lane is the graph");
        assert!(t.stored_tracks().eq(raw.facts()));
    }

    #[test]
    fn the_id_of_a_number_never_moves() {
        let id = field_id(TrackId(7), "vbus");
        assert_eq!(id, field_id(TrackId(7), "vbus"));
        assert_ne!(id, field_id(TrackId(8), "vbus"));
        assert_ne!(id, field_id(TrackId(7), "current"));
        assert_eq!(field_id(TrackId(7), ""), TrackId(7));
    }
}
