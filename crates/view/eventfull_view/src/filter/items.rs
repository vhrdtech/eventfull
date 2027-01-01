//! A filter read against the items of a lane: verdicts of its ranges, and the next match.

use std::ops::Range;

use eventfull_core::RunId;
use eventfull_store::{JoinedReads, StoreError};

use super::lane::ItemPart;
use super::late::LatePart;
use super::{LaneFilter, LaneParts, LateVerdicts, Verdict};
use crate::events::EventLayers;

/// A lane's items with its filter: what each verdict and each step to a match is read from.
///
/// Ordinals are the lane's. A lane without late items needs no layers and nothing in `late`; one whose layers are of
/// another state than its parts has its late items, and the run's own around them, not judged.
#[derive(Clone, Copy)]
pub struct FilteredItems<'a, 'r> {
    /// The layers the lane was laid out from.
    pub layers: EventLayers<'a, 'r>,
    /// What it shows of each run ([EventLayers::item_parts]).
    pub parts: &'a LaneParts,
    /// The filter.
    pub filter: &'a LaneFilter,
    /// What the filter says of the late items.
    pub late: &'a LateVerdicts,
}

/// Items of a part: the run's own ordinals and the ranks of its late items.
type Held = (Range<u64>, Range<u64>);

impl<'a, 'r> FilteredItems<'a, 'r> {
    fn parts(&self) -> &'a [ItemPart] {
        match self.parts {
            LaneParts::Items(parts) => parts,
            LaneParts::Time(_) | LaneParts::None => &[],
        }
    }

    /// The reads of the late items of `part`, where they are in the state it was taken from.
    fn reads(&self, part: &LatePart) -> Option<&'a JoinedReads<'r>> {
        let reads = self.layers.joined(part.layer)?;
        reads.late().filter(|l| l.version() == part.late.version()).map(|_| reads)
    }

    /// The items of `p` among the lane's `ordinals`; None where they can't be told.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    fn held(&self, p: &ItemPart, ordinals: &Range<u64>) -> Result<Option<Held>, StoreError> {
        let Some(late) = &p.late else {
            return Ok(Some((p.of_lane(ordinals), 0..0)));
        };
        let Some(reads) = self.reads(late) else { return Ok(None) };
        let to_place = |o: u64| late.places.start.saturating_add(o.saturating_sub(p.lane)).min(late.places.end);
        reads.split(&(to_place(ordinals.start)..to_place(ordinals.end))).map(Some)
    }

    /// The parts that hold one of the lane's `ordinals`, in order.
    fn parts_of(&self, ordinals: &Range<u64>) -> &'a [ItemPart] {
        let parts = self.parts();
        let from = parts.partition_point(|p| p.end() <= ordinals.start);
        let to = parts.partition_point(|p| p.lane < ordinals.end);
        parts.get(from..to).unwrap_or_default()
    }

    /// What the filter says of the lane's items `ordinals`; not judged where the store fails a read.
    pub fn verdict(&self, ordinals: &Range<u64>) -> Verdict {
        if !matches!(self.parts, LaneParts::Items(_)) {
            return Verdict::NotJudged;
        }
        let mut all = Verdict::NoMatch;
        for p in self.parts_of(ordinals) {
            all = all.and(match self.held(p, ordinals) {
                Ok(Some((own, ranks))) => {
                    let of_own = || p.matches(self.filter).map_or(Verdict::NotJudged, |m| m.verdict(&own));
                    let own = if own.is_empty() { Verdict::NoMatch } else { of_own() };
                    match &p.late {
                        Some(late) if !ranks.is_empty() => own.and(self.late.verdict(p.run, late, &ranks)),
                        _ => own,
                    }
                }
                Ok(None) | Err(_) => Verdict::NotJudged,
            });
            if all == Verdict::Match {
                break;
            }
        }
        all
    }

    /// How many of the lane's items `ordinals` are not judged yet; none for a lane of another form.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn not_judged(&self, ordinals: &Range<u64>) -> Result<u64, StoreError> {
        let mut left = 0;
        for p in self.parts_of(ordinals) {
            left += match self.held(p, ordinals)? {
                Some((own, ranks)) => {
                    let judged = p.matches(self.filter).map_or(0, |m| m.count(&own).judged);
                    let late = p.late.as_ref().map_or(0, |l| self.late.count(p.run, l, &ranks).judged);
                    (own.end - own.start - judged) + (ranks.end - ranks.start - late)
                }
                None => p.end().min(ordinals.end) - p.lane.max(ordinals.start),
            };
        }
        Ok(left)
    }

    /// The lane's first item at or after `from` that matches.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn match_from(&self, from: u64) -> Result<Option<u64>, StoreError> {
        for p in self.parts_of(&(from..u64::MAX)) {
            let Some((own, ranks)) = self.held(p, &(from.max(p.lane)..p.end()))? else {
                continue;
            };
            let of_own = p.matches(self.filter).and_then(|m| m.match_from(own.start)).filter(|o| *o < own.end);
            let of_late = p.late.as_ref().and_then(|l| self.late.first_match(p.run, l, &ranks));
            let (own, late) = (self.lane_of_own(p, of_own)?, self.lane_of_late(p, of_late)?);
            if let Some(o) = own.into_iter().chain(late).min() {
                return Ok(Some(o));
            }
        }
        Ok(None)
    }

    /// The lane's last item before `to` that matches.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn match_before(&self, to: u64) -> Result<Option<u64>, StoreError> {
        for p in self.parts_of(&(0..to)).iter().rev() {
            let Some((own, ranks)) = self.held(p, &(p.lane..to.min(p.end())))? else {
                continue;
            };
            let of_own = p.matches(self.filter).and_then(|m| m.match_before(own.end)).filter(|o| *o >= own.start);
            let of_late = p.late.as_ref().and_then(|l| self.late.last_match(p.run, l, &ranks));
            let (own, late) = (self.lane_of_own(p, of_own)?, self.lane_of_late(p, of_late)?);
            if let Some(o) = own.max(late) {
                return Ok(Some(o));
            }
        }
        Ok(None)
    }

    /// The lane's ordinal of the run's own item `o` of `p`.
    fn lane_of_own(&self, p: &ItemPart, o: Option<u64>) -> Result<Option<u64>, StoreError> {
        let Some(o) = o else { return Ok(None) };
        let Some(late) = &p.late else {
            return Ok(Some(p.lane + (o - p.own.start)));
        };
        let Some(reads) = self.reads(late) else { return Ok(None) };
        let place = reads.own_place(o)?;
        Ok(late.places.contains(&place).then(|| p.lane + (place - late.places.start)))
    }

    /// The lane's ordinal of the late item of rank `rank` of `p`.
    fn lane_of_late(&self, p: &ItemPart, rank: Option<u64>) -> Result<Option<u64>, StoreError> {
        let (Some(rank), Some(late)) = (rank, &p.late) else {
            return Ok(None);
        };
        let Some(reads) = self.reads(late) else { return Ok(None) };
        let place = reads.place_of_late(rank)?.filter(|p| late.places.contains(p));
        Ok(place.map(|at| p.lane + (at - late.places.start)))
    }

    /// The run of the lane's item `ordinal` and its number there, as an [ItemRef](eventfull_core::ItemRef) names it.
    ///
    /// # Errors
    ///
    /// The store failed a read.
    pub fn item(&self, ordinal: u64) -> Result<Option<(RunId, u64)>, StoreError> {
        let Some(p) = self.parts_of(&(ordinal..ordinal.saturating_add(1))).first() else {
            return Ok(None);
        };
        match &p.late {
            Some(_) => self.layers.item(ordinal),
            None => Ok(Some((p.run, p.own.start + (ordinal - p.lane)))),
        }
    }
}
