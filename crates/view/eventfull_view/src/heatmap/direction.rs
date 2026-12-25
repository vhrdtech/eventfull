//! Which way a heat-map lane's fixed axis runs across the lane (TL-270).

use shrink_wrap::prelude::*;

use crate::Orientation;

/// Which way a heat-map lane's fixed axis runs across the lane, saved per lane
/// ([LaneDef::fixed_axis](crate::LaneDef::fixed_axis)).
///
/// A measured quantity, such as a spectrogram's frequency, rises. A list read from the top, such as frames per
/// identifier, falls, so the lowest identifier sits where a list of lanes starts.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum AxisDirection {
    /// The low end at the bottom while time runs across, at the left while time runs down.
    #[default]
    Rising,
    /// The low end at the top while time runs across, at the right while time runs down.
    Falling,
}

impl AxisDirection {
    /// Whether the low end sits at the lane's top while time runs across `o`, or at its left while time runs down.
    pub fn low_end_first(self, o: Orientation) -> bool {
        let falling = matches!(self, Self::Falling);
        match o {
            Orientation::Horizontal => falling,
            Orientation::Vertical => !falling,
        }
    }

    /// The share `at` of the axis from its low end, 0 to 1, as a share of the lane from its top while time runs
    /// across `o`, or from its left while time runs down; the same the other way.
    pub fn across(self, at: f64, o: Orientation) -> f64 {
        if self.low_end_first(o) { at } else { 1.0 - at }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rising puts the low end at the bottom with time across and at the left with time down; falling the other way.
    #[test]
    fn each_direction_puts_the_low_end_where_it_says() {
        let at = |d: AxisDirection, o| d.across(0.0, o);
        assert_eq!(at(AxisDirection::Rising, Orientation::Horizontal), 1.0, "rising: the bottom");
        assert_eq!(at(AxisDirection::Rising, Orientation::Vertical), 0.0, "rising, time down: the left");
        assert_eq!(at(AxisDirection::Falling, Orientation::Horizontal), 0.0, "falling: the top");
        assert_eq!(at(AxisDirection::Falling, Orientation::Vertical), 1.0, "falling, time down: the right");
    }
}
