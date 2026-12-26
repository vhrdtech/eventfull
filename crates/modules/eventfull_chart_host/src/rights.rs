//! What the clicks on a module's chart may do.

/// What clicks on charts may do to devices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Actions {
    /// Nothing: a click shows, selects, filters or copies.
    #[default]
    ReadOnly,
    /// A click may set a property that the app offers.
    SetProperties,
}

/// Whether a person allowed clicks to set properties: for charts at all, and for this module. Both are needed, and
/// neither is there unless somebody said so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Rights {
    /// The setting for all charts of the app.
    pub charts: Actions,
    /// The person's word for this module.
    pub module: Actions,
}

impl Rights {
    /// Whether both allow it.
    pub fn may_set(self) -> bool {
        self.charts == Actions::SetProperties && self.module == Actions::SetProperties
    }
}
