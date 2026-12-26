//! Whether the numbers inside an events track's items draw as graphs (TRK-9): the choice a layout makes for every track
//! and a lane for its own.

use shrink_wrap::prelude::*;

/// Graphs of one track that show before the others wait under a fold ([GroupKey::MoreFields](crate::GroupKey)).
pub const GRAPHS_SHOWN_MAX: usize = 8;

/// How the numbers in the items of an events track are drawn (TRK-9).
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum LaneNumbers {
    /// As the layout says for every track ([Layout::numbers](crate::LayoutOwned::numbers)); on the layout itself, as
    /// [Self::Items].
    #[default]
    Auto,
    /// The items alone, as marks, bands or packets.
    Items,
    /// A graph for each number, with its own unit and scale, and beside them the items' lane where they hold more than
    /// numbers.
    Graphs,
    /// The graphs alone.
    GraphsOnly,
}

impl LaneNumbers {
    /// Its name in a menu.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto | Self::Unknown(_) => "as the layout",
            Self::Items => "items",
            Self::Graphs => "graphs and items",
            Self::GraphsOnly => "graphs",
        }
    }

    /// The choice named, or `layout`'s where it names none; [Self::Items] where neither does.
    #[must_use]
    pub fn or(self, layout: Self) -> Self {
        match (self, layout) {
            (Self::Items | Self::Graphs | Self::GraphsOnly, _) => self,
            (_, Self::Items | Self::Graphs | Self::GraphsOnly) => layout,
            _ => Self::Items,
        }
    }

    /// Whether the numbers draw as graphs, once resolved by [Self::or].
    pub fn graphs(self) -> bool {
        matches!(self, Self::Graphs | Self::GraphsOnly)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lane_that_says_nothing_follows_the_layout() {
        assert_eq!(LaneNumbers::Auto.or(LaneNumbers::Graphs), LaneNumbers::Graphs);
        assert_eq!(LaneNumbers::Items.or(LaneNumbers::Graphs), LaneNumbers::Items);
        assert_eq!(LaneNumbers::Auto.or(LaneNumbers::Auto), LaneNumbers::Items, "a layout saved before graphs");
    }
}
