//! Pages read from the lanes of an ask.

use std::num::NonZeroUsize;

use super::ask::{ItemsPage, ItemsRefused, LaneEnd, LanePart, LaneStamp, PageToken};
use super::ranges::Group;
use super::take::{Taken, ToRead, What, failed};
use super::{LaneItems, LaneItemsLimits};
use crate::StoreError;
use crate::error::Refused;
use crate::files::away::whole;
use crate::merge::ReadStats;
use crate::timeline::{Batch, Cursor};

/// A position counts steps of this size: an item, or the holes found at once.
const STEP: NonZeroUsize = NonZeroUsize::MIN;

/// Where a page starts or stopped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Place {
    lane: usize,
    group: usize,
    steps: u64,
}

impl Place {
    pub(super) fn of(token: &PageToken) -> Self {
        Self {
            lane: token.lane as usize,
            group: token.read as usize,
            steps: token.steps,
        }
    }

    fn token(self, ask: [u8; 16]) -> PageToken {
        let small = |n: usize| u32::try_from(n).expect("lanes and ranges are limited");
        PageToken {
            ask,
            lane: small(self.lane),
            read: small(self.group),
            steps: self.steps,
        }
    }
}

/// A read under way.
pub(super) struct Open {
    /// Where it stands
    at: Place,
    cursor: Cursor,
    /// The step at its place, read and too long for the page before
    ahead: Option<Batch>,
    /// What was counted of it
    told: ReadStats,
}

impl Open {
    /// The next step, of it what `group` gives.
    fn step(&mut self, group: &Group) -> Result<Option<Batch>, StoreError> {
        if let Some(step) = self.ahead.take() {
            return Ok(Some(step));
        }
        Ok(self.cursor.next_batch(STEP)?.map(|mut b| {
            b.items.retain(|i| group.gives(i));
            let mut holes = Vec::new();
            b.holes.drain(..).for_each(|h| group.cut(h, &mut holes));
            b.holes = holes;
            b
        }))
    }
}

/// The bytes `step` takes in a page.
fn bytes_of(step: &Batch) -> u64 {
    let payloads: usize = step.items.iter().map(|i| i.payload.len()).sum();
    (payloads + size_of_val(step.items.as_slice()) + size_of_val(step.holes.as_slice())) as u64
}

/// What a page may still take.
struct Room {
    steps: u32,
    bytes: u64,
    /// The page holds an item or a hole
    is_used: bool,
    /// The page took from a read: each further one counts as a step, held from the page before or not, so that a page asked for
    /// again ends where it did
    has_read: bool,
}

impl Room {
    fn of(limits: &LaneItemsLimits) -> Self {
        Self {
            steps: limits.page_items_max.get().max(1),
            bytes: limits.page_bytes_max.get(),
            is_used: false,
            has_read: false,
        }
    }

    /// Whether a step of `bytes` bytes goes into the page; it is taken then.
    fn takes(&mut self, bytes: u64) -> bool {
        if bytes > self.bytes && self.is_used {
            self.steps = 0;
            return false;
        }
        self.bytes = self.bytes.saturating_sub(bytes);
        self.is_used |= bytes > 0;
        self.steps -= 1;
        true
    }
}

/// Why a lane's read stopped short.
enum Stop {
    /// The lane ends with it
    Lane(StoreError),
    Page(ItemsRefused),
}

impl From<StoreError> for Stop {
    fn from(e: StoreError) -> Self {
        match e {
            e if e.is_away() => Self::Page(ItemsRefused::Store(e)),
            StoreError::NoLongerHeld { .. } | StoreError::Refused(Refused::PartChanged { .. }) => Self::Page(ItemsRefused::VersionGone),
            e => Self::Lane(e),
        }
    }
}

/// One page being read.
struct Reading<'a> {
    of: &'a LaneItems,
    taken: &'a Taken,
    room: Room,
    open: Option<Open>,
}

impl LaneItems {
    /// The page of `taken`, ask `id`, from `at` on, and the read where it stops; `open` is the one the page before stopped at.
    pub(super) fn read(
        &self,
        taken: &Taken,
        id: [u8; 16],
        at: Place,
        open: Option<Open>,
    ) -> Result<(ItemsPage, Option<Open>), ItemsRefused> {
        let mut reading = Reading { of: self, taken, room: Room::of(&self.limits), open };
        // bytes that a read lacked are no damage: the page is refused, never told with holes
        let (parts, next) = whole(|| Ok(reading.page(at)))??;
        let page = ItemsPage { version: taken.version, parts, next: next.map(|p| p.token(id)) };
        Ok((page, reading.open.filter(|_| next.is_some())))
    }
}

impl Reading<'_> {
    fn page(&mut self, mut at: Place) -> Result<(Vec<LanePart>, Option<Place>), ItemsRefused> {
        if at.lane >= self.taken.lanes.len() && at != Place::default() {
            return Err(ItemsRefused::Token);
        }
        let taken = self.taken;
        let mut parts = Vec::new();
        for (n, lane) in taken.lanes.iter().enumerate().skip(at.lane) {
            let mut part = LanePart {
                lane: u32::try_from(n).expect("lanes are limited"),
                clock: lane.clock,
                items: Vec::new(),
                holes: Vec::new(),
                end: None,
            };
            part.end = match &lane.what {
                What::Ended(_) if (at.group, at.steps) != (0, 0) => return Err(ItemsRefused::Token),
                What::Ended(end) => Some(end.clone()),
                What::Read(r) => match self.lane(r, &mut at, &mut part) {
                    Ok(end) => end,
                    Err(Stop::Lane(e)) => Some(failed(&e)),
                    Err(Stop::Page(refused)) => return Err(refused),
                },
            };
            // a hole over several ranges is told for all of them where the first starts
            part.holes.sort_by_key(|h| h.span.start());
            let goes_on = part.end.is_none();
            if !goes_on || !part.items.is_empty() || !part.holes.is_empty() {
                parts.push(part);
            }
            if goes_on {
                return Ok((parts, Some(at)));
            }
            at = Place { lane: n + 1, ..Place::default() };
        }
        Ok((parts, None))
    }

    /// Read lane `r` from `at` on into `part` until the page is full or the lane ends: how it ended then.
    fn lane(&mut self, r: &ToRead, at: &mut Place, part: &mut LanePart) -> Result<Option<LaneEnd>, Stop> {
        if at.group > r.groups.len() || (at.group == r.groups.len() && *at != Place { lane: at.lane, ..Place::default() }) {
            return Err(Stop::Page(ItemsRefused::Token));
        }
        while let Some(group) = r.groups.get(at.group) {
            if self.room.steps == 0 {
                return Ok(None);
            }
            if std::mem::replace(&mut self.room.has_read, true) {
                self.room.steps -= 1;
            }
            let mut open = match self.open.take().filter(|o| o.at == *at) {
                Some(open) => open,
                None => self.open_at(r, group, *at)?,
            };
            let out = self.steps(&mut open, group, part);
            self.of.count(open.cursor.stats(), &mut open.told);
            *at = open.at;
            if !out? {
                self.open = Some(open);
                return Ok(None);
            }
            *at = Place { lane: at.lane, group: at.group + 1, steps: 0 };
        }
        // a part found bad since the stamp was made: the next read may give other items beside it
        let stands = r.track.faults() == r.faults;
        Ok(Some(LaneEnd::Whole(if stands { r.stamp } else { LaneStamp::unlike_any(self.of.nonce) })))
    }

    /// Take steps of `open` into `part` while the page has room: whether the read is done.
    fn steps(&mut self, open: &mut Open, group: &Group, part: &mut LanePart) -> Result<bool, StoreError> {
        while self.room.steps > 0 {
            let Some(step) = open.step(group)? else { return Ok(true) };
            if !self.room.takes(bytes_of(&step)) {
                open.ahead = Some(step);
                return Ok(false);
            }
            open.at.steps += 1;
            let Batch { items, holes } = step;
            part.items.extend(items);
            part.holes.extend(holes);
        }
        Ok(false)
    }

    /// The read of `group` at `at`, the steps before it passed over.
    fn open_at(&self, r: &ToRead, group: &Group, at: Place) -> Result<Open, Stop> {
        // a part found bad since gives its hole instead of items: the steps are other ones
        if at.steps > 0 && r.track.faults() != r.faults {
            return Err(Stop::Page(ItemsRefused::VersionGone));
        }
        let mut open = Open {
            at,
            cursor: r.track.cursor(group.read)?,
            ahead: None,
            told: ReadStats::default(),
        };
        for _ in 0..at.steps {
            let passed = open.cursor.next_batch(STEP);
            self.of.count(open.cursor.stats(), &mut open.told);
            if passed?.is_none() {
                return Err(Stop::Page(ItemsRefused::Token));
            }
        }
        Ok(open)
    }
}
