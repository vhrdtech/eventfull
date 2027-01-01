//! What a track's definition says about its blocks.

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use shrink_wrap::prelude::*;
use ww_tape::levels::{BankError, BankShape};
use ww_tape::times::StoredRelations;
use ww_tape::{Describe, Ends, Ratio64, RelationSet, SampleShape, TrackDef, TrackId, TrackKind, TrackNum, TrackRepeat};

/// What is needed to write and read the blocks of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackForm {
    /// Its id.
    pub id: TrackId,
    /// Its number in the feed.
    pub number: TrackNum,
    /// Its kind.
    pub shape: TrackShape,
}

/// The kinds of track that travel in a feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackShape {
    /// Events.
    Events {
        /// Whether items have an end apart from their start.
        spans: bool,
        /// Whether items have flags.
        flags: bool,
        /// The relations whose values are kept.
        stored: RelationSet,
        /// Those of them that never decrease.
        monotone: RelationSet,
    },
    /// A series without axes beside time.
    Series {
        /// The element and the channels.
        shape: SampleShape,
        /// Ticks between two samples.
        period: Ratio64,
    },
    /// A bank of digital signals, with the width and the levels of each.
    Levels(Arc<BankShape>),
}

/// Why a track has no form in a feed.
#[derive(Debug)]
pub enum FormError {
    /// The record does not read.
    Record(shrink_wrap::Error),
    /// The record defines something else than a track.
    NotATrack,
    /// The track is of a kind that has no numbered items to follow: state, bytes, or a grid with axes beside time.
    Kind(TrackNum),
    /// The signals of the definition make no bank.
    Bank(BankError),
}

impl fmt::Display for FormError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(_) => f.write_str("the definition does not read"),
            Self::NotATrack => f.write_str("the definition is not a track's"),
            Self::Kind(track) => write!(f, "track {}: a feed carries events, series and banks of signals only", track.get()),
            Self::Bank(_) => f.write_str("the signals of the definition make no bank"),
        }
    }
}

impl Error for FormError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Record(e) => Some(e),
            Self::Bank(e) => Some(e),
            Self::NotATrack | Self::Kind(_) => None,
        }
    }
}

impl TrackForm {
    /// The form that `record`, a ww_tape `Describe` record of a track, says.
    pub fn read(record: &[u8]) -> Result<Self, FormError> {
        match Describe::from_ww_bytes(record).map_err(FormError::Record)? {
            Describe::Track(def) => Self::of(&def),
            _ => Err(FormError::NotATrack),
        }
    }

    /// The form of `def`.
    pub fn of(def: &TrackDef<'_>) -> Result<Self, FormError> {
        let kind = FormError::Kind(def.number);
        if def.repeat != TrackRepeat::Stream {
            return Err(kind);
        }
        let shape = match &def.kind {
            TrackKind::Events(e) => {
                let StoredRelations { stored, monotone } = StoredRelations::of(def);
                TrackShape::Events { spans: e.ends == Ends::Spans, flags: e.flags, stored, monotone }
            }
            TrackKind::Series(grid) if grid.axes.is_empty() => {
                TrackShape::Series { shape: def.series_shape().ok_or(kind)?, period: grid.period }
            }
            TrackKind::Levels(bank) => TrackShape::Levels(Arc::new(BankShape::of(bank).map_err(FormError::Bank)?)),
            _ => return Err(kind),
        };
        Ok(Self { id: def.id(), number: def.number, shape })
    }
}
