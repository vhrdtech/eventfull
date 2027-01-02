//! The pages of one answer joined, each checked against the ask.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use eventfull_core::{ActorId, RunId};
use eventfull_marks_api::limits::{ANSWER_MAX, ROW_BYTES_MAX};
use eventfull_marks_api::{
    AskOwned, At, BundleHeldOwned, ClocksPartOwned, HoleRow, ItemRowOwned, ItemsAskOwned, LaneEnd, LanePartOwned, PageEnd, PageOwned,
    PartOwned, Stamp, UserPartOwned,
};
use eventfull_time::{ClockKey, Tick};
use exact_units::Bytes;
use ww_self::signature::api_hash;

use crate::answer::{Answer, Held, LaneHeld};

/// A page that is no part of the answer it says it is of: who sent it broke the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    /// It is of another version than the pages before it.
    OtherVersion,
    /// It answers another kind of ask.
    OtherKind,
    /// It says that what the asker holds still stands, and the asker named nothing.
    NothingHeld,
    /// It has a row that was not asked for, one a second time, or rows out of order.
    Row,
    /// It has more rows than asked for, or a longer head.
    TooMuch,
    /// The whole answer is larger than one may be.
    TooLarge,
    /// The answer ended, and something asked for was not told.
    Missing,
    /// The definition of a type is not the one of its name.
    Hash,
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OtherVersion => "a page is of another version than the one before it",
            Self::OtherKind => "a page answers another kind of ask",
            Self::NothingHeld => "a page says that nothing changed, and nothing was held",
            Self::Row => "a page has a row that was not asked for, or out of order",
            Self::TooMuch => "a page has more than was asked for",
            Self::TooLarge => "an answer is larger than one may be",
            Self::Missing => "an answer ended without all that was asked for",
            Self::Hash => "the definition of a type does not have the hash it is asked by",
        })
    }
}

impl std::error::Error for Wrong {}

/// Joins the pages of the answer to one ask.
#[derive(Debug)]
pub struct Collect {
    ask: Arc<AskOwned>,
    /// The answer whose stamps the ask named
    before: Option<Arc<Answer>>,
    at: Option<At>,
    size: u64,
    /// The items that came, without those of lanes that did not change
    items: usize,
    so_far: SoFar,
}

/// What came before the last page.
#[derive(Debug)]
enum SoFar {
    Nothing,
    Rows(Held),
    Lanes(Vec<LaneSoFar>),
    Types(Vec<Option<BundleHeldOwned>>),
}

#[derive(Debug, Clone)]
enum LaneSoFar {
    Coming(Coming),
    Whole(Arc<LaneHeld>),
}

/// A lane whose end has not come.
#[derive(Debug, Clone, Default)]
struct Coming {
    clock: Option<ClockKey>,
    runs: Vec<RunId>,
    items: Vec<ItemRowOwned>,
    holes: Vec<HoleRow>,
}

fn size(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

impl Collect {
    /// For the answer to `ask`, asked with the stamps of `before`.
    pub fn new(ask: Arc<AskOwned>, before: Option<Arc<Answer>>) -> Self {
        Self { ask, before, at: None, size: 0, items: 0, so_far: SoFar::Nothing }
    }

    /// Takes the next page, which was `bytes` long. Gives the answer with its version after the last one.
    ///
    /// # Errors
    ///
    /// The page is no part of this answer. What came before is lost then.
    pub fn take(&mut self, page: PageOwned, bytes: Bytes<u64>) -> Result<Option<(At, Arc<Answer>)>, Wrong> {
        // one that ends the answer without one may be of a later version
        if let PartOwned::Refused(why) = page.part {
            return Ok(Some((page.at, Arc::new(Answer { stamp: None, cut: false, held: Held::Refused(why) }))));
        }
        if *self.at.get_or_insert(page.at) != page.at {
            return Err(Wrong::OtherVersion);
        }
        self.size = self.size.saturating_add(bytes.get());
        if self.size > ANSWER_MAX.try_into().unwrap_or(u64::MAX) {
            return Err(Wrong::TooLarge);
        }
        let done = |answer| Ok(Some((page.at, answer)));
        let (stamp, cut) = (page.stamp, page.end == PageEnd::Cut);
        match page.part {
            PartOwned::Same if page.end != PageEnd::Whole => return Err(Wrong::OtherKind),
            PartOwned::Same => return self.before.clone().filter(|b| b.stamp.is_some()).ok_or(Wrong::NothingHeld).and_then(done),
            part => self.part(part)?,
        }
        if page.end == PageEnd::More {
            return Ok(None);
        }
        let answer = self.end(stamp, cut)?;
        // an answer of lanes that are all the same is the one before
        let same = self.before.as_ref().filter(|b| is_same(b, &answer));
        done(same.cloned().unwrap_or_else(|| Arc::new(answer)))
    }

    fn part(&mut self, part: PartOwned) -> Result<(), Wrong> {
        let ask = Arc::clone(&self.ask);
        match (part, &*ask) {
            (PartOwned::Items(parts), AskOwned::Items(ask)) => parts.into_iter().try_for_each(|p| self.lane(ask, p)),
            (PartOwned::Types(rows), AskOwned::Types(ask)) => {
                if matches!(self.so_far, SoFar::Nothing) {
                    self.so_far = SoFar::Types(vec![None; ask.bundles.len()]);
                }
                let SoFar::Types(got) = &mut self.so_far else {
                    return Err(Wrong::OtherKind);
                };
                for row in rows {
                    let at = size(row.bundle);
                    let name = ask.bundles.get(at).ok_or(Wrong::Row)?;
                    if let BundleHeldOwned::Here(bytes) = &row.held
                        && api_hash(bytes)[..] != name.hash[..]
                    {
                        return Err(Wrong::Hash);
                    }
                    let place = got.get_mut(at).ok_or(Wrong::Row)?;
                    if place.replace(row.held).is_some() {
                        return Err(Wrong::Row);
                    }
                }
                Ok(())
            }
            (part, ask) => {
                let held = match std::mem::replace(&mut self.so_far, SoFar::Nothing) {
                    SoFar::Nothing => None,
                    SoFar::Rows(held) => Some(held),
                    SoFar::Lanes(_) | SoFar::Types(_) => return Err(Wrong::OtherKind),
                };
                self.so_far = SoFar::Rows(rows(ask, held, part)?);
                Ok(())
            }
        }
    }

    fn lane(&mut self, ask: &ItemsAskOwned, part: LanePartOwned) -> Result<(), Wrong> {
        if matches!(self.so_far, SoFar::Nothing) {
            self.so_far = SoFar::Lanes(vec![LaneSoFar::Coming(Coming::default()); ask.lanes.len()]);
        }
        let SoFar::Lanes(lanes) = &mut self.so_far else {
            return Err(Wrong::OtherKind);
        };
        let at = size(part.lane);
        let Some(LaneSoFar::Coming(lane)) = lanes.get_mut(at) else {
            return Err(Wrong::Row);
        };
        let head = ask.head.unwrap_or(ROW_BYTES_MAX).get();
        if part.items.iter().any(|i| i.head.len() > size(head)) {
            return Err(Wrong::TooMuch);
        }
        self.items = self.items.saturating_add(part.items.len());
        if self.items > size(ask.items.get()) {
            return Err(Wrong::TooMuch);
        }
        if part.end == LaneEnd::More || !part.items.is_empty() || !part.holes.is_empty() {
            lane.add(part.clock, &part.runs, part.items, part.holes)?;
        } else {
            lane.clock = lane.clock.or(part.clock);
        }
        let end = match part.end {
            LaneEnd::More => None,
            LaneEnd::Same(stamp) => {
                let Some(Held::Items(before)) = self.before.as_ref().map(|b| &b.held) else {
                    return Err(Wrong::NothingHeld);
                };
                let same = before
                    .get(at)
                    .filter(|l| l.stamp() == Some(stamp) && lane.items.is_empty() && lane.holes.is_empty());
                Some(Arc::clone(same.ok_or(Wrong::NothingHeld)?))
            }
            end => {
                let Coming { clock, runs, items, holes } = std::mem::take(lane);
                Some(Arc::new(LaneHeld { clock, runs, items, holes, end }))
            }
        };
        if let Some(whole) = end
            && let Some(place) = lanes.get_mut(at)
        {
            *place = LaneSoFar::Whole(whole);
        }
        Ok(())
    }

    fn end(&mut self, stamp: Option<Stamp>, cut: bool) -> Result<Answer, Wrong> {
        match std::mem::replace(&mut self.so_far, SoFar::Nothing) {
            SoFar::Nothing => Err(Wrong::Missing),
            SoFar::Rows(held) => Ok(Answer { stamp, cut, held }),
            SoFar::Lanes(lanes) => {
                let whole = |lane| match lane {
                    LaneSoFar::Whole(lane) => Ok(lane),
                    LaneSoFar::Coming(_) => Err(Wrong::Missing),
                };
                let lanes: Vec<_> = lanes.into_iter().map(whole).collect::<Result<_, _>>()?;
                let cut = lanes.iter().any(|l| l.end == LaneEnd::Cut);
                Ok(Answer { stamp: None, cut, held: Held::Items(lanes) })
            }
            SoFar::Types(got) => {
                let got = got.into_iter().collect::<Option<Vec<_>>>().ok_or(Wrong::Missing)?;
                Ok(Answer { stamp, cut, held: Held::Types(got) })
            }
        }
    }
}

impl Coming {
    /// Joins `part`, whose runs are numbered anew.
    fn add(&mut self, clock: Option<ClockKey>, runs: &[RunId], items: Vec<ItemRowOwned>, holes: Vec<HoleRow>) -> Result<(), Wrong> {
        let goes_on = self.items.is_empty() && self.holes.is_empty();
        if !goes_on && self.clock != clock {
            return Err(Wrong::Row);
        }
        self.clock = clock;
        let mut places = Vec::with_capacity(runs.len());
        for run in runs {
            let at = self.runs.iter().position(|r| r == run).unwrap_or_else(|| {
                self.runs.push(*run);
                self.runs.len() - 1
            });
            places.push(u32::try_from(at).map_err(|_past| Wrong::TooMuch)?);
        }
        let mut last = self.items.last().map_or(Tick(i64::MIN), |i| i.start);
        for mut item in items {
            if item.start < last {
                return Err(Wrong::Row);
            }
            last = item.start;
            item.run.0 = *places.get(size(item.run.0)).ok_or(Wrong::Row)?;
            item.layer.0 = *places.get(size(item.layer.0)).ok_or(Wrong::Row)?;
            self.items.push(item);
        }
        for mut hole in holes {
            hole.run.0 = *places.get(size(hole.run.0)).ok_or(Wrong::Row)?;
            hole.layer.0 = *places.get(size(hole.layer.0)).ok_or(Wrong::Row)?;
            self.holes.push(hole);
        }
        Ok(())
    }
}

/// Whether each of `new` is past the one before it, the first past `last`.
fn ascend<T: Ord>(last: Option<T>, new: impl IntoIterator<Item = T>) -> Result<(), Wrong> {
    let mut last = last;
    for next in new {
        if last.as_ref().is_some_and(|last| *last >= next) {
            return Err(Wrong::Row);
        }
        last = Some(next);
    }
    Ok(())
}

/// The rows of `part` after those of `held`.
fn rows(ask: &AskOwned, held: Option<Held>, part: PartOwned) -> Result<Held, Wrong> {
    let at_most = |has: usize, max: u32| if has > size(max) { Err(Wrong::TooMuch) } else { Ok(()) };
    match (ask, part, held) {
        (AskOwned::Project, PartOwned::Project(facts), None) => Ok(Held::Project(facts)),
        (AskOwned::Clocks(ask), PartOwned::Clocks(part), held) => {
            let mut all = match held {
                Some(Held::Clocks(all)) => all,
                None => ClocksPartOwned { clocks: vec![], maps: vec![] },
                Some(_) => return Err(Wrong::OtherKind),
            };
            all.clocks.extend(part.clocks);
            all.maps.extend(part.maps);
            at_most(all.clocks.len().saturating_add(all.maps.len()), ask.rows.get())?;
            Ok(Held::Clocks(all))
        }
        (AskOwned::Tracks(ask), PartOwned::Tracks(part), held) => {
            let mut all = match held {
                Some(Held::Tracks(all)) => all,
                None => vec![],
                Some(_) => return Err(Wrong::OtherKind),
            };
            ascend(all.last().map(|t| t.lane).or(ask.after), part.iter().map(|t| t.lane))?;
            all.extend(part);
            at_most(all.len(), ask.rows.get())?;
            Ok(Held::Tracks(all))
        }
        (AskOwned::Runs(ask), PartOwned::Runs(part), held) => {
            let mut all = match held {
                Some(Held::Runs(all)) => all,
                None => vec![],
                Some(_) => return Err(Wrong::OtherKind),
            };
            all.extend(part);
            at_most(all.len(), ask.rows.get())?;
            let mut seen: BTreeSet<RunId> = ask.after.into_iter().collect();
            if all.iter().all(|r| seen.insert(r.id)) {
                Ok(Held::Runs(all))
            } else {
                Err(Wrong::Row)
            }
        }
        (AskOwned::User(ask), PartOwned::User(part), held) => {
            let mut all = match held {
                Some(Held::User(all)) => all,
                None => UserPartOwned { items: vec![], actors: vec![] },
                Some(_) => return Err(Wrong::OtherKind),
            };
            ascend(all.items.last().map(|i| i.id).or(ask.after), part.items.iter().map(|i| i.id))?;
            all.items.extend(part.items);
            all.actors.extend(part.actors);
            at_most(all.items.len(), ask.rows.get())?;
            let mut seen = BTreeSet::<ActorId>::new();
            if all.actors.iter().all(|a| seen.insert(a.id)) {
                Ok(Held::User(all))
            } else {
                Err(Wrong::Row)
            }
        }
        _ => Err(Wrong::OtherKind),
    }
}

/// Whether `now` has the very lanes of `before`.
fn is_same(before: &Answer, now: &Answer) -> bool {
    let (Held::Items(old), Held::Items(new)) = (&before.held, &now.held) else {
        return false;
    };
    (before.cut, before.stamp) == (now.cut, now.stamp) && old.len() == new.len() && old.iter().zip(new).all(|(a, b)| Arc::ptr_eq(a, b))
}
