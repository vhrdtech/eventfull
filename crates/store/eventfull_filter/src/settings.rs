//! What a filter keeps: the filter on a field, the span of the input.

use eventfull_field::{Filter, FilterError, FilterOwned};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;

/// The settings of one filter result: a rerun with other settings is another run.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Settings<'i> {
    /// The items whose field passes are kept.
    pub filter: Filter<'i>,
    /// The stretch of the input read, on its clock: items starting outside it are not kept. None: the whole input.
    pub span: Option<TickSpan>,
    /// Which of several filter results of one input this is: 0 the first, any other number an events track of its own
    /// beside it ([derived_dimensions](eventfull_store::describe::derived_dimensions)).
    #[default = 0]
    pub instance: u32,
    /// The result track's label, its lane's title: "IDs 0x100-0x10F". None: the input's label and "filtered".
    #[default = None]
    pub label: Option<&'i str>,
}

/// Why settings are refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// The filter is out of its ranges.
    Filter(FilterError),
    /// The span is empty.
    Span,
    /// The label is empty or more than [LABEL_LEN_MAX](eventfull_follow::LABEL_LEN_MAX) bytes.
    Label,
}

impl core::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Filter(e) => write!(f, "the filter: {e}"),
            Self::Span => f.write_str("the span is empty"),
            Self::Label => f.write_str("the label: empty or more than 64 bytes"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl SettingsOwned {
    /// The items of the whole input whose field passes `filter`.
    pub fn of(filter: FilterOwned) -> Self {
        Self { filter, span: None, instance: 0, label: None }
    }

    /// Refused when a field is out of its range.
    pub fn check(&self) -> Result<(), SettingsError> {
        self.filter.check().map_err(SettingsError::Filter)?;
        if self.span.is_some_and(|s| s.start() >= s.end()) {
            return Err(SettingsError::Span);
        }
        if self.label.as_deref().is_some_and(|l| !eventfull_follow::label_in_range(l)) {
            return Err(SettingsError::Label);
        }
        Ok(())
    }

    /// Whether an item starting at `start` lies in the span read.
    pub(crate) fn within(&self, start: Tick) -> bool {
        self.span.is_none_or(|s| s.start() <= start && start < s.end())
    }
}
