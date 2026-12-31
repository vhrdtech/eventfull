//! What crosses the wire in a call.

use eventfull_module_api::{Column, Fits, GroupValue};
#[cfg(feature = "std")]
use eventfull_module_api::{ColumnOwned, FitsOwned, GroupValueOwned};
#[cfg(feature = "std")]
use eventfull_time::ClockDefOwned;
use eventfull_time::{ClockDef, TickSpan};
use shrink_wrap::prelude::*;
use ww_version::WireVersion;

/// One call of a module.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Called<'i> {
    /// Which call: a name of [Calls](crate::Calls).
    pub name: &'i str,
    /// What the person clicked.
    pub clicked: Clicked<'i>,
    /// The settings groups the call names, each once, and no other.
    pub settings: RefVec<'i, GroupValue<'i>>,
}

/// What the person clicked. A kind added later reads as `Newer` in an older module, whose kit answers [CallFault::Unfit].
///
/// A track is told by its kind alone: the [Fits] names the one type of its items or the one element of its samples, or none
/// where the track states none.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32, future_version = Newer)]
pub enum Clicked<'i> {
    /// The entry in the menu of modules.
    Nothing,
    /// A lane.
    Lane {
        /// The kind of its track.
        track: Fits<'i>,
    },
    /// What is selected in a lane.
    Selection {
        /// The kind of its track.
        track: Fits<'i>,
        /// The clock of the spans: the project's reference clock. Its label is empty, as names are not passed.
        clock: ClockDef<'i>,
        /// The selected stretches, at most [SPANS_MAX](crate::SPANS_MAX).
        spans: RefVec<'i, TickSpan>,
    },
    /// A table.
    Table {
        /// All its columns, in their order.
        columns: RefVec<'i, Column<'i>>,
        /// How many rows it has. `None`: not known yet.
        rows: Option<u64>,
    },
    /// A connected device.
    Device {
        /// The crate of the API it serves.
        api: &'i str,
        /// The wire version of that API.
        wire: WireVersion,
    },
}

/// A call that did what it should.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq, Default))]
pub struct CallDone<'i> {
    /// What came of it, as a sentence for the person. Empty: there is nothing to say.
    pub said: &'i str,
}

/// Why a call did not do what it should. A kind added later reads as `Newer` in an older app: failed, without a sentence.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32, future_version = Newer)]
pub enum CallFault<'i> {
    /// The module has no call of this name.
    NoCall,
    /// It can't be done with what was clicked or with these settings. Nothing was done.
    Unfit {
        /// Why, as a sentence.
        why: &'i str,
    },
    /// It failed. A part may be done.
    Failed {
        /// Why, as a sentence.
        why: &'i str,
    },
}
