//! The item of an edges track.

use exact_units::Fixed;
use exact_units::prefix::One;
use exact_units::units::Ratio;
use shrink_wrap::prelude::*;
use ww_tape::TypeRefOwned;

/// An edge of a series, the item of an edges track: its instant is the last whole tick at or before the edge.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq))]
pub struct Edge {
    /// The part of a tick from the item's instant to the edge, from 0 to under 1.
    pub rest: Fixed<Ratio, One, f32>,
    /// Whether the signal rises there; else it falls.
    pub rising: bool,
}

/// The path [edge_type] names [Edge] by.
pub const EDGE_PATH: &str = "Edge";

/// The type of an edges track's items, defined by this crate's bundle, which the producer's runs hold.
pub fn edge_type() -> TypeRefOwned {
    let krate = eventfull_follow::producer_crate!(crate, eventfull_follow::COMMIT);
    TypeRefOwned {
        bundle: krate.bundle.0.to_vec(),
        krate: krate.krate,
        path: EDGE_PATH.into(),
        wire: krate.wire,
    }
}
