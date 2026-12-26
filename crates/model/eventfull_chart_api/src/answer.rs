//! What a call gives back.

use exact_units::Ppm;
use shrink_wrap::prelude::*;

/// A part of a picture, and what the host does next.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Answer<'i> {
    /// The next message: first the bytes of a [Drawing](crate::Drawing), then those of a [Block](crate::Block) each.
    ///
    /// They are bytes, so that the app checks them before it takes any memory for what they say.
    pub message: Option<RefVec<'i, u8>>,
    /// What the host does next.
    pub next: Next,
}

/// What the host does after an answer.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq), ww_repr = unib32)]
pub enum Next {
    /// It sends the next block of rows, or calls `finish` after the last one.
    Block,
    /// The module has more to compute or to give: it calls `take`.
    Take {
        /// How much of the work is done, where known.
        done: Option<Ppm<u32>>,
    },
    /// The drawing and all its columns were sent, and the job is gone.
    Done,
}
