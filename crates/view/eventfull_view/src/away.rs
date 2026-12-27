//! What a lane lacks while the bytes of its window are on another PC ([Lacking]).

use eventfull_store::{Missed, StoreError};

/// What the read that gave `e` waits for: bytes of another PC, or a run that is still being opened; None for any other
/// error.
pub fn missed(e: &StoreError) -> Option<Missed> {
    match e {
        StoreError::Opening { .. } => Some(Missed::Opening),
        StoreError::NotHere(_) => Some(Missed::NotHere),
        StoreError::Link(_) => Some(Missed::Link),
        _ => None,
    }
}

/// What a lane says of a place whose data is on another PC, as short as a lane's words are.
pub fn words(why: Missed) -> &'static str {
    match why {
        Missed::Opening | Missed::NotHere => "loading",
        Missed::Link => "the other PC is not reached",
    }
}

/// What the transport says of a player that waits for data of another PC (TL-379).
pub fn player_words(why: Missed) -> &'static str {
    match why {
        Missed::Opening | Missed::NotHere => "waiting for data",
        Missed::Link => "the other PC is not reached",
    }
}

/// The stretches of a lane whose data is not here yet, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Lacking {
    /// The worst answer its reads got.
    pub why: Missed,
    /// The stretches along the axis with nothing to draw, in order; none where a coarser or an older picture stands in.
    pub stretches: Vec<(f64, f64)>,
}
