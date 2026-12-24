//! The relations of a track whose items carry values (ww_tape [RelationValues::Stored]): which they are, in the order
//! of the track's definition, and how a writer keeps them.
//!
//! Each item carries one u64 per such relation, given with [EventsWriter::push_related](crate::EventsWriter::push_related)
//! in this order. A chunk keeps each relation's values as one column ([ColumnKind::Relation](ww_tape::ColumnKind)). A
//! relation that never decreases ([RelationDef::monotone](ww_tape::RelationDef)) is checked at each push against both
//! neighbours at the item's place; a late item goes to the backfill run unchecked, whose copy of the track keeps the
//! relation without the rule and without the range index, as its chunks overlap and come in any order.

use ww_tape::times::StoredRelations;
use ww_tape::{RelationIndex, RelationValues, TrackDefOwned};

/// One relation whose items carry values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stored {
    /// Its place in the track definition's relations: a column's param
    pub index: u16,
    /// Its values never decrease along the track's items
    pub monotone: bool,
    /// It feeds the range index: each chunk's index entry holds its smallest and largest value
    pub range: bool,
}

/// The relations of a track whose items carry values, in definition order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct StoredValues(pub Vec<Stored>);

impl StoredValues {
    /// Those of `def`.
    pub fn of(def: &TrackDefOwned) -> Self {
        let stored = def
            .relations
            .iter()
            .enumerate()
            .filter(|(_, r)| r.values == RelationValues::Stored)
            .map(|(i, r)| Stored {
                index: u16::try_from(i).expect("a definition holds at most RELATIONS_MAX relations"),
                monotone: r.monotone,
                range: r.index == RelationIndex::Range,
            })
            .collect();
        Self(stored)
    }

    /// Values each item carries.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// One of these never decreases: a push is checked against its neighbours.
    pub fn any_monotone(&self) -> bool {
        self.0.iter().any(|s| s.monotone)
    }

    /// The place among these of the relation that feeds the range index.
    pub fn range(&self) -> Option<usize> {
        self.0.iter().position(|s| s.range)
    }

    /// As a ww_tape reader checks a chunk's relation columns.
    pub fn tape(&self) -> StoredRelations {
        let mut out = StoredRelations::default();
        for s in &self.0 {
            let bit = 1u16
                .checked_shl(u32::from(s.index))
                .expect("a definition holds at most RELATIONS_MAX (16) relations");
            out.stored = out.stored | ww_tape::RelationSet::from_bits(bit);
            if s.monotone {
                out.monotone = out.monotone | ww_tape::RelationSet::from_bits(bit);
            }
        }
        out
    }
}

/// `def` as the backfill run's copy of its track: its relations keep their target and values, but none never decreases
/// nor feeds an index, as a backfill run's chunks overlap and come in any order.
pub(crate) fn backfill_def(def: &TrackDefOwned) -> TrackDefOwned {
    let mut def = def.clone();
    for r in &mut def.relations {
        r.monotone = false;
        r.index = RelationIndex::None;
    }
    def
}
