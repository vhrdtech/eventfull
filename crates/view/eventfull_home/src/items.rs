//! The items of lanes, as the store pages them.

use std::collections::BTreeMap;

use eventfull_core::RunId;
use eventfull_marks_api::limits::{ANSWER_MAX, MESSAGE_MAX, PAGE_ROWS_MAX, ROW_BYTES_MAX};
use eventfull_marks_api::{
    AskId, At, DropKind, Dropped, HoleKind, HoleRow, ItemRowOwned, ItemsAskOwned, LaneEnd, LanePartOwned, Missing, PageEnd, PageOwned,
    PartOwned, RangesOwned, Refusal, SessionId, Stamp,
};
use eventfull_store::{
    ClockRanges, Hole, HoleWhy, ItemName, ItemsAsk, ItemsPage, ItemsRefused, KeepHoleWhy, LaneAsk, LaneItems, LaneItemsLimits, LaneRanges,
    LaneStamp, PageToken, Store, TimelineItem,
};
use eventfull_time::Tick;
use exact_units::{Bytes, Count, Nanos};
use shrink_wrap::prelude::UNib32;

use crate::pages::refused;
use crate::rows::{Lists, lane_of};

/// The bytes of items that a page of the store has. Half a message, as each item has more around it than its bytes.
const READ_BYTES: u64 = MESSAGE_MAX.get() as u64 / 2;

/// An item in a page beside its bytes, and a lane beside its items, at most.
const AROUND_ITEM: usize = 64;
const AROUND_LANE: usize = 64;

/// The limits of the store's pages, so that each fits a message.
pub(crate) fn limits(asks_held: u32, held: Nanos<u64>) -> LaneItemsLimits {
    LaneItemsLimits {
        asks_held_max: Count::new(asks_held),
        held,
        page_items_max: Count::new(u32::try_from(PAGE_ROWS_MAX).unwrap_or(u32::MAX)),
        page_bytes_max: Bytes::new(READ_BYTES),
    }
}

/// The answer to an ask for items, being given.
#[derive(Debug)]
pub(crate) struct ItemPages {
    id: AskId,
    session: SessionId,
    ask: ItemsAsk,
    /// The lane of the ask that each lane of the store's ask is
    places: Vec<u32>,
    /// Lanes that there are not
    unknown: Vec<u32>,
    head: usize,
    left: u32,
    bytes: usize,
    next: Next,
    narrow: bool,
}

#[derive(Debug)]
enum Next {
    First(u64),
    Page(PageToken),
    Nothing,
}

impl ItemPages {
    /// For `ask` of the tracks as of `version`, asked with a stamp for each lane or none.
    ///
    /// A window that sees some lanes is not told of what lies beside those of `lists`.
    pub fn new(id: AskId, session: SessionId, (asked, held): (&ItemsAskOwned, &[Option<Stamp>]), version: u64, lists: &Lists<'_>) -> Self {
        let ranges = match &asked.ranges {
            RangesOwned::All | RangesOwned::Unknown(_) => LaneRanges::All,
            RangesOwned::Of(clocks) => {
                LaneRanges::Of(clocks.iter().map(|c| ClockRanges { clock: c.clock, ranges: c.ranges.clone() }).collect())
            }
        };
        let (mut lanes, mut places, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
        for (n, key) in (0..).zip(&asked.lanes) {
            if lists.has_lane(*key) {
                let stamp = usize::try_from(n).ok().and_then(|n| held.get(n).copied().flatten());
                lanes.push(LaneAsk { lane: lane_of(*key), stamp: stamp.map(|s| LaneStamp(s.0)) });
                places.push(n);
            } else {
                unknown.push(n);
            }
        }
        Self {
            id,
            session,
            ask: ItemsAsk { lanes, apart: asked.apart.iter().copied().collect(), ranges },
            places,
            unknown,
            head: asked.head.unwrap_or(ROW_BYTES_MAX).min(ROW_BYTES_MAX).get() as usize,
            left: asked.items.get(),
            bytes: 0,
            next: Next::First(version),
            narrow: lists.grant.is_narrow(),
        }
    }

    /// The next page; None after the last. An error when the version is another one than that of the tracks: nothing was
    /// given yet, and the ask is to be made anew.
    pub fn next(&mut self, (store, items): (&Store, &LaneItems), now: Nanos<u64>) -> Result<Option<PageOwned>, Other> {
        let (read, version) = match std::mem::replace(&mut self.next, Next::Nothing) {
            Next::Nothing => return Ok(None),
            Next::First(version) => (items.ask(&self.ask, now), Some(version)),
            Next::Page(token) => (items.page(&token, now), None),
        };
        let page = match read {
            Ok(page) if version.is_some_and(|v| v != page.version) => return Err(Other::Version),
            Ok(page) => page,
            Err(why) => return Err(Other::Refused(refusal(&why))),
        };
        Ok(Some(self.page(store, page)))
    }

    fn page(&mut self, store: &Store, page: ItemsPage) -> PageOwned {
        let none = |lane, end| LanePartOwned {
            lane,
            clock: None,
            runs: vec![],
            items: vec![],
            holes: vec![],
            end,
        };
        let mut parts: Vec<LanePartOwned> = std::mem::take(&mut self.unknown).into_iter().map(|n| none(n, LaneEnd::NotKnown)).collect();
        let mut last = None;
        let mut is_cut = false;
        for part in page.parts {
            let lane = self.places.get(part.lane as usize).copied().unwrap_or(u32::MAX);
            let end = match part.end {
                None => LaneEnd::More,
                Some(eventfull_store::LaneEnd::Whole(s)) => LaneEnd::Whole(Stamp(s.0)),
                Some(eventfull_store::LaneEnd::Same(s)) => LaneEnd::Same(Stamp(s.0)),
                Some(eventfull_store::LaneEnd::OtherKind) => LaneEnd::OtherKind,
                Some(eventfull_store::LaneEnd::OtherClock { clock }) => LaneEnd::OtherClock(clock),
                Some(eventfull_store::LaneEnd::Failed { .. }) => LaneEnd::Failed,
            };
            let track = self.ask.lanes.get(part.lane as usize).map(|l| l.lane.track);
            let mut out = Rows::default();
            let mut until = Tick(i64::MAX);
            for item in part.items {
                let len = item.payload.len().min(self.head) + AROUND_ITEM;
                if self.left == 0 || self.bytes + len > ANSWER_MAX - MESSAGE_MAX.get() as usize {
                    (is_cut, until) = (true, Tick(item.start));
                    break;
                }
                self.left -= 1;
                self.bytes += len;
                out.item(item, self.head);
            }
            part.holes.iter().filter(|h| h.span.start() < until).for_each(|h| {
                let has_overview = |items| track.is_some_and(|track| store.has_overview((h.run, track), items));
                out.hole(h, has_overview, self.narrow);
            });
            self.bytes += AROUND_LANE + out.holes.len() * AROUND_ITEM;
            let end = if is_cut { LaneEnd::Cut } else { end };
            last = Some(part.lane);
            parts.push(LanePartOwned {
                lane,
                clock: part.clock,
                runs: out.runs,
                items: out.items,
                holes: out.holes,
                end,
            });
            if is_cut {
                break;
            }
        }
        if is_cut {
            let rest = last.map_or(0, |l| l as usize + 1);
            parts.extend(self.places.iter().skip(rest).map(|n| none(*n, LaneEnd::Cut)));
        } else if let Some(token) = page.next {
            self.next = Next::Page(token);
        }
        let end = match self.next {
            Next::Page(_) => PageEnd::More,
            _ if is_cut => PageEnd::Cut,
            _ => PageEnd::Whole,
        };
        let at = At { session: self.session, version: page.version };
        PageOwned {
            ask: self.id,
            at,
            end,
            stamp: None,
            part: PartOwned::Items(parts),
        }
    }

    /// The page that ends the answer with `why`.
    pub fn end(&mut self, at: At, why: Refusal) -> PageOwned {
        self.next = Next::Nothing;
        refused(self.id, at, why)
    }
}

/// Why there is no page.
#[derive(Debug)]
pub(crate) enum Other {
    Version,
    Refused(Refusal),
}

pub(crate) fn refusal(why: &ItemsRefused) -> Refusal {
    match why {
        ItemsRefused::TooManyLanes { .. } | ItemsRefused::TooManyClocks { .. } | ItemsRefused::TooManyRanges { .. } => Refusal::TooMuch,
        ItemsRefused::VersionGone | ItemsRefused::Token => Refusal::VersionGone,
        ItemsRefused::Moving => Refusal::Moving,
        ItemsRefused::Store(e) => store_refusal(e),
    }
}

/// What a read that failed is to the asker: never its text, which may name files.
pub(crate) fn store_refusal(e: &eventfull_store::StoreError) -> Refusal {
    if e.is_away() { Refusal::Moving } else { Refusal::Failed }
}

/// The rows of a part, its runs named once.
#[derive(Default)]
struct Rows {
    runs: Vec<RunId>,
    places: BTreeMap<RunId, UNib32>,
    items: Vec<ItemRowOwned>,
    holes: Vec<HoleRow>,
}

impl Rows {
    fn run(&mut self, run: RunId) -> UNib32 {
        *self.places.entry(run).or_insert_with(|| {
            self.runs.push(run);
            UNib32(u32::try_from(self.runs.len() - 1).unwrap_or(u32::MAX))
        })
    }

    fn item(&mut self, item: TimelineItem, head: usize) {
        let (run, layer) = (self.run(item.run()), self.run(item.layer));
        let len = Bytes::new(u32::try_from(item.payload.len()).unwrap_or(u32::MAX));
        let (ordinal, open) = match &item.name {
            ItemName::Sealed(item) => (item.ordinal, false),
            ItemName::Provisional(item) => (item.seen_ordinal(), true),
        };
        let mut payload = item.payload;
        payload.truncate(head);
        let (start, end) = (Tick(item.start), Tick(item.end));
        let row = ItemRowOwned {
            run,
            layer,
            ordinal,
            open,
            start,
            end,
            flags: item.flags,
            suspect: item.suspect,
            len,
            head: payload,
        };
        self.items.push(row);
    }

    fn hole(&mut self, hole: &Hole, has_overview: impl Fn((u64, u64)) -> bool, narrow: bool) {
        let (layer, run) = (self.run(hole.layer), self.run(hole.run));
        let why = match hole.why {
            HoleWhy::Missing(m) => HoleKind::Missing(missing(m, narrow)),
            HoleWhy::Backfill(m) => HoleKind::Backfill(missing(m, narrow)),
            HoleWhy::Damaged(_) => HoleKind::Damaged,
            HoleWhy::Pruned => HoleKind::Pruned,
            HoleWhy::Gap => HoleKind::Gap,
            HoleWhy::Evicted(e) => HoleKind::Evicted(e),
            HoleWhy::Dropped(k) => HoleKind::Dropped(Dropped {
                first: k.items.0,
                end: k.items.1,
                bytes: k.bytes,
                rule: (!narrow).then_some(k.rule),
                why: dropped(k.why),
                has_overview: has_overview(k.items),
            }),
        };
        self.holes.push(HoleRow { layer, run, span: hole.span, why });
    }
}

fn dropped(why: KeepHoleWhy) -> DropKind {
    match why {
        KeepHoleWhy::PastWindow(w) => DropKind::PastWindow(w),
        KeepHoleWhy::Unjudged(b) => DropKind::Unjudged(b),
        KeepHoleWhy::KeptFull(b) => DropKind::KeptFull(b),
        KeepHoleWhy::LetGo(b) => DropKind::LetGo(b),
        KeepHoleWhy::NotOnDisk(why) => DropKind::NotOnDisk(why),
        // one of a newer build, as the store names it too
        _ => DropKind::Unknown(0),
    }
}

fn missing(why: eventfull_store::Missing, narrow: bool) -> Missing {
    use eventfull_store::Missing as Of;
    match why {
        Of::Gone => Missing::Gone,
        Of::NoTrack => Missing::NoTrack,
        Of::Unreadable => Missing::Unreadable,
        Of::OtherClock { clock } if !narrow => Missing::OtherClock(clock),
        Of::OtherClock { .. } | Of::UnknownClock => Missing::UnknownClock,
        Of::OtherShape => Missing::OtherShape,
        Of::Pruned => Missing::Pruned,
        Of::Away(_) => Missing::Away,
    }
}

#[cfg(test)]
mod tests {
    use eventfull_core::{KeepWindow, NotOnDisk};

    use super::*;

    #[test]
    fn each_reason_of_a_rule_is_told_as_itself() {
        let (window, bytes) = (KeepWindow { age: None, bytes: Some(Bytes::new(5)) }, Bytes::new(6));
        let whys = [
            (KeepHoleWhy::PastWindow(window), DropKind::PastWindow(window)),
            (KeepHoleWhy::Unjudged(bytes), DropKind::Unjudged(bytes)),
            (KeepHoleWhy::KeptFull(bytes), DropKind::KeptFull(bytes)),
            (KeepHoleWhy::LetGo(bytes), DropKind::LetGo(bytes)),
            (KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped), DropKind::NotOnDisk(NotOnDisk::WriterStopped)),
            (KeepHoleWhy::NotOnDisk(NotOnDisk::DiskRefused), DropKind::NotOnDisk(NotOnDisk::DiskRefused)),
            (KeepHoleWhy::Newer, DropKind::Unknown(0)),
        ];
        for (why, told) in whys {
            assert_eq!(dropped(why), told);
        }
    }
}
