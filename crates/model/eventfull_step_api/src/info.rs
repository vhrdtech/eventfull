//! What a module says about its steps.

use eventfull_table_api::InputInfo;
#[cfg(feature = "std")]
use eventfull_table_api::InputInfoOwned;
use shrink_wrap::prelude::*;

/// The steps of a module, as its shape carries them. [Steps::of] reads and checks them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Steps<'i> {
    /// Each step once, 1 to [ENTRIES_MAX](eventfull_table_api::ENTRIES_MAX).
    pub steps: RefVec<'i, StepInfo<'i>>,
}

/// One step: what an app shows of it, and which tables it takes.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct StepInfo<'i> {
    /// Its id, unique in the module: `baseline`.
    pub id: &'i str,
    /// Its name in a menu.
    pub label: &'i str,
    /// What it does and when it misleads, as a sentence or two.
    pub about: &'i str,
    /// The group of the menu it is in: `Baseline`. Steps of several modules with the same text are together.
    pub menu: &'i str,
    /// The ids of the settings groups it reads. The shape describes them.
    pub settings: RefVec<'i, &'i str>,
    /// The tables it takes, the one it works on first.
    pub inputs: RefVec<'i, InputInfo<'i>>,
    /// The settings a person can draw in the plot.
    pub drawn: RefVec<'i, Drawn<'i>>,
}

/// A setting a person can draw in the plot of a table.
///
/// The field is of the type in `eventfull_table_api` that [DrawnAs] names, which carries the unit of the axis.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Drawn<'i> {
    /// The settings group, one of the step's own list.
    pub group: &'i str,
    /// The name of the field in the group.
    pub field: &'i str,
    /// What is drawn.
    pub shape: DrawnAs,
    /// How many a person may draw, at most [DRAWN_MAX](eventfull_table_api::DRAWN_MAX).
    pub items_max: u16,
    /// The input whose plot it is drawn in: its place in the step's list. At most one table of it is taken.
    pub input: u16,
    /// The column across: the place of its need in the input. It is one column of numbers.
    pub across: u16,
}

/// What a person draws for a setting.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum DrawnAs {
    /// Places: the field is a [DrawnPlaces](eventfull_table_api::DrawnPlaces).
    Places,
    /// Regions: the field is a [DrawnRegions](eventfull_table_api::DrawnRegions).
    Regions,
    /// Bands: the field is a [DrawnBands](eventfull_table_api::DrawnBands).
    Bands,
}
