//! The rows of a list, cut into pages.

use std::collections::VecDeque;

use eventfull_core::ActorDefOwned;
use eventfull_marks_api::limits::{ANSWER_MAX, MESSAGE_MAX, PAGE_ROWS_MAX, ROW_BYTES_MAX};
use eventfull_marks_api::{
    AskId, AskOwned, At, BundleHeldOwned, BundleRowOwned, ClocksPartOwned, MapRowOwned, PageEnd, PageOwned, PartOwned, ProjectFacts,
    Refusal, RunRowOwned, Stamp, TrackRowOwned, UserPartOwned, UserRowOwned,
};
use eventfull_time::ClockDefOwned;
use exact_units::Bytes;
use shrink_wrap::SerializeShrinkWrapOwned;

/// What a page has beside its rows, and each row beside its bytes, at most.
const AROUND: usize = 256;
const AROUND_ROW: usize = 8;

/// The rows of a page together: no row is larger than what is left for it.
const PAGE_BYTES_MAX: usize = MESSAGE_MAX.get() as usize - AROUND;

/// The rows of an answer together.
const ROWS_BYTES_MAX: usize = ANSWER_MAX - (ANSWER_MAX / MESSAGE_MAX.get() as usize) * AROUND * 2;

/// A row of any list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Row {
    Project(ProjectFacts),
    Clock(ClockDefOwned),
    Map(MapRowOwned),
    Track(Box<TrackRowOwned>),
    Run(RunRowOwned),
    User(UserRowOwned),
    Actor(ActorDefOwned),
    Bundle(BundleRowOwned),
}

impl Row {
    fn bytes(&self) -> Option<Vec<u8>> {
        match self {
            Self::Project(r) => r.to_ww_bytes_owned(),
            Self::Clock(r) => r.to_ww_bytes_owned(),
            Self::Map(r) => r.to_ww_bytes_owned(),
            Self::Track(r) => r.to_ww_bytes_owned(),
            Self::Run(r) => r.to_ww_bytes_owned(),
            Self::User(r) => r.to_ww_bytes_owned(),
            Self::Actor(r) => r.to_ww_bytes_owned(),
            Self::Bundle(r) => r.to_ww_bytes_owned(),
        }
        .ok()
    }
}

/// How large `row` is, when a row may not be as large.
pub(crate) fn too_large(row: &Row) -> Option<Bytes<u64>> {
    let len = row.bytes()?.len();
    (len > ROW_BYTES_MAX.get() as usize).then(|| Bytes::new(len as u64))
}

/// A list being made.
pub(crate) struct List {
    pages: Vec<Vec<Row>>,
    page: usize,
    all: usize,
    hash: blake3::Hasher,
    is_cut: bool,
}

impl List {
    pub fn new() -> Self {
        Self {
            pages: vec![Vec::new()],
            page: 0,
            all: 0,
            hash: blake3::Hasher::new(),
            is_cut: false,
        }
    }

    /// Adds `row`. False when it can't be given: the list is cut then, and takes no more.
    pub fn push(&mut self, row: Row) -> bool {
        if self.is_cut {
            return false;
        }
        let bytes = row.bytes().filter(|b| b.len() <= ROW_BYTES_MAX.get() as usize);
        let Some(bytes) = bytes.filter(|b| self.all.saturating_add(b.len()) <= ROWS_BYTES_MAX) else {
            self.is_cut = true;
            return false;
        };
        let len = bytes.len() + AROUND_ROW;
        self.all += len;
        self.hash.update(&bytes);
        if self.page + len > PAGE_BYTES_MAX || self.pages.last().is_some_and(|p| p.len() >= PAGE_ROWS_MAX) {
            self.pages.push(Vec::new());
            self.page = 0;
        }
        self.page += len;
        if let Some(page) = self.pages.last_mut() {
            page.push(row);
        }
        true
    }

    /// The project has more than the list.
    pub fn cut(&mut self) {
        self.is_cut = true;
    }

    /// Whether `bytes` more still fit.
    pub fn has_room(&self, bytes: usize) -> bool {
        self.all.saturating_add(bytes) <= ROWS_BYTES_MAX
    }

    /// Its pages; one that says so when it is what `held` stands for.
    pub fn pages(mut self, (id, ask): (AskId, &AskOwned), at: At, held: Option<Stamp>) -> VecDeque<PageOwned> {
        self.hash.update(&[u8::from(self.is_cut)]);
        let mut stamp = [0; 16];
        self.hash.finalize_xof().fill(&mut stamp);
        let stamp = Stamp(stamp);
        if held == Some(stamp) {
            return VecDeque::from([PageOwned {
                ask: id,
                at,
                end: PageEnd::Whole,
                stamp: Some(stamp),
                part: PartOwned::Same,
            }]);
        }
        let last = self.pages.len() - 1;
        let end = |i| match i == last {
            false => PageEnd::More,
            true if self.is_cut => PageEnd::Cut,
            true => PageEnd::Whole,
        };
        let page = |(i, rows)| PageOwned {
            ask: id,
            at,
            end: end(i),
            stamp: (i == last).then_some(stamp),
            part: part(ask, rows),
        };
        self.pages.into_iter().enumerate().map(page).collect()
    }
}

/// The only page of an answer that there is not.
pub(crate) fn refused(ask: AskId, at: At, why: Refusal) -> PageOwned {
    PageOwned {
        ask,
        at,
        end: PageEnd::Whole,
        stamp: None,
        part: PartOwned::Refused(why),
    }
}

/// `rows`, all made for `ask`.
fn part(ask: &AskOwned, rows: Vec<Row>) -> PartOwned {
    let (mut clocks, mut maps, mut tracks, mut runs) = (vec![], vec![], vec![], vec![]);
    let (mut items, mut actors, mut bundles) = (vec![], vec![], vec![]);
    for row in rows {
        match row {
            Row::Project(r) => return PartOwned::Project(r),
            Row::Clock(r) => clocks.push(r),
            Row::Map(r) => maps.push(r),
            Row::Track(r) => tracks.push(*r),
            Row::Run(r) => runs.push(r),
            Row::User(r) => items.push(r),
            Row::Actor(r) => actors.push(r),
            Row::Bundle(r) => bundles.push(r),
        }
    }
    match ask {
        AskOwned::Clocks(_) => PartOwned::Clocks(ClocksPartOwned { clocks, maps }),
        AskOwned::Tracks(_) => PartOwned::Tracks(tracks),
        AskOwned::Runs(_) => PartOwned::Runs(runs),
        AskOwned::User(_) => PartOwned::User(UserPartOwned { items, actors }),
        AskOwned::Types(_) => PartOwned::Types(bundles),
        AskOwned::Project | AskOwned::Items(_) | AskOwned::Unknown(_) => PartOwned::Refused(Refusal::NotKnown),
    }
}

/// The definition of bundle `bundle`, or that it does not fit.
pub(crate) fn bundle(list: &List, bundle: u32, bytes: &[u8]) -> Row {
    let fits = bytes.len() + AROUND <= ROW_BYTES_MAX.get() as usize && list.has_room(bytes.len() + AROUND);
    let held = if fits {
        BundleHeldOwned::Here(bytes.to_vec())
    } else {
        BundleHeldOwned::TooLarge(Bytes::new(bytes.len() as u64))
    };
    Row::Bundle(BundleRowOwned { bundle, held })
}
