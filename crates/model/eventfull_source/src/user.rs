//! Which user items an ask is about.

use std::collections::BTreeSet;

use eventfull_core::{EntryRef, OnOwned, Place, TrackId, UserItemOwned};
use eventfull_marks_api::{LanesOwned, RangesOwned, UserAskOwned};
use eventfull_time::{ClockKey, TickSpan};

/// How far an answer to an answer to an item is followed.
const ANSWERS_MAX: usize = 64;

/// The tracks that a user item is about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// Its own, and those of the item it answers.
    pub tracks: BTreeSet<TrackId>,
    /// It answers an item that was not found.
    pub is_open: bool,
}

/// The tracks that `item` is about, and those of the items it answers, which `find` finds.
pub fn reach<'a>(item: &'a UserItemOwned, find: impl Fn(EntryRef) -> Option<&'a UserItemOwned>) -> Reach {
    let mut out = Reach::default();
    let mut seen = BTreeSet::from([item.id]);
    let mut next = vec![item];
    while let Some(item) = next.pop() {
        let on = item.anchors.iter().filter_map(|a| if let OnOwned::User(id) = a.on { Some(id) } else { None });
        for id in on.chain(item.parent) {
            if seen.len() > ANSWERS_MAX {
                out.is_open = true;
            } else if seen.insert(id) {
                match find(id) {
                    Some(item) => next.push(item),
                    None => out.is_open = true,
                }
            }
        }
        out.tracks.extend(item.anchors.iter().filter_map(|a| a.on.track()));
    }
    out
}

/// Whether the answer to `ask` has `item`, which is about `reach`. Rows before [UserAskOwned::after] are for the caller.
pub fn is_asked(ask: &UserAskOwned, item: &UserItemOwned, reach: &Reach) -> bool {
    let lane = match &ask.lanes {
        LanesOwned::All => !reach.tracks.is_empty(),
        LanesOwned::Of(lanes) => lanes.iter().any(|l| reach.tracks.contains(&l.track)),
        LanesOwned::Unknown(_) => false,
    };
    let trackless = ask.with_trackless && reach.tracks.is_empty();
    (lane || trackless) && is_within(&ask.ranges, item)
}

/// Whether an anchor of `item` is in `ranges`, or on a clock they don't name. An item without an anchor is.
fn is_within(ranges: &RangesOwned, item: &UserItemOwned) -> bool {
    let RangesOwned::Of(clocks) = ranges else { return true };
    let on = |clock: ClockKey| clocks.iter().find(|c| c.clock == clock);
    let anchor = |a: &eventfull_core::AnchorOwned| on(a.clock).is_none_or(|c| c.ranges.iter().any(|r| touches(*r, a.place)));
    item.anchors.is_empty() || item.anchors.iter().any(anchor)
}

fn touches(range: TickSpan, place: Place) -> bool {
    match place {
        Place::At(at) => range.start() <= at && at < range.end(),
        // of a later version: better shown than lost
        Place::Unknown(_) => true,
        // one of no length is at its start
        Place::Span(span) => span.start() < range.end() && (range.start() < span.end() || span.start() == range.start()),
    }
}
