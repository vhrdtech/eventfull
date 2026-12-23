//! The card a host gives for what is under the pointer (TL-55): the host knows what a value or an item belongs with, a
//! run it is compared to, a value expected, an answer; the timeline does not.

use eventfull_store::LaneTrack;
use eventfull_view::card::PairCard;

/// A card a host shows in place of an item's or a lane's own ([Timeline::set_pair_card](super::Timeline::set_pair_card)).
#[derive(Debug, Clone, PartialEq)]
pub struct PairOver {
    /// The lane it is over.
    pub lane: LaneTrack,
    /// The item it is over, numbered as [Timeline::hovered](super::Timeline::hovered) does; None for the values of a
    /// series lane.
    pub item: Option<u64>,
    /// The lane of what it is linked to: the card lies outside both lanes and those between, so it hides neither end.
    pub reaches: Option<LaneTrack>,
    /// What it says, its ticks on the view's clock.
    pub card: PairCard,
}

impl PairOver {
    /// Whether it is about `item` of `lane`, or about the lane's values for None.
    pub(super) fn is_over(&self, lane: LaneTrack, item: Option<u64>) -> bool {
        (self.lane, self.item) == (lane, item)
    }
}
