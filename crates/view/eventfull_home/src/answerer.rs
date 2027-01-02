//! The pages of the answer to one ask.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_marks_api::{AskId, AskOwned, At, PageOwned, Refusal, SessionId, Stamp};
use eventfull_store::{LaneItems, Store, Tracks};
use exact_units::Nanos;

use crate::grant::{Grant, LanesGranted, RunsGranted, UserGranted};
use crate::items::{ItemPages, Other, limits, store_refusal};
use crate::known::{Facts, Known, Moves, at};
use crate::pages::{List, refused};
use crate::rows::{Lists, NoList};

/// How often a list is made again when the project changes meanwhile.
const TRIES_MAX: usize = 8;

/// Answers asks about one store. Shared by all who ask about it.
pub struct Answerer {
    store: Arc<Store>,
    session: SessionId,
    items: LaneItems,
    known: Mutex<Known>,
}

impl std::fmt::Debug for Answerer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answerer")
            .field("session", &self.session)
            .field("items", &self.items)
            .finish_non_exhaustive()
    }
}

/// Whether a window with `grant` may ask `ask` at all.
fn is_allowed(grant: &Grant, ask: &AskOwned) -> bool {
    let lanes = grant.lanes != LanesGranted::None;
    match ask {
        AskOwned::Project => !grant.is_nothing(),
        AskOwned::Clocks(_) | AskOwned::Tracks(_) | AskOwned::Items(_) | AskOwned::Types(_) => lanes,
        AskOwned::Runs(_) => lanes && grant.runs != RunsGranted::None,
        AskOwned::User(_) => grant.user != UserGranted::None,
        // refused as what it is
        AskOwned::Unknown(_) => true,
    }
}

/// An answer being given, a page at a time.
#[derive(Debug)]
pub struct Giving {
    id: AskId,
    from: From,
}

#[derive(Debug)]
enum From {
    /// A list, made whole at once
    Made(VecDeque<PageOwned>),
    /// Items, read as they are given; the first page is read already
    Items(Box<(Option<PageOwned>, ItemPages)>),
}

/// The tracks and the state of one version.
type AsOf = (Arc<Tracks>, Arc<Facts>);

impl Giving {
    /// The ask that it answers.
    pub fn id(&self) -> AskId {
        self.id
    }
}

impl Answerer {
    /// Over `store`, opened as `session`: a number that no other opening of the project ever had. At most `asks_held`
    /// answers of items are open at once, each for `held` after its last page.
    pub fn new(store: Arc<Store>, session: SessionId, asks_held: u32, held: Nanos<u64>) -> Self {
        let items = store.lane_items(limits(asks_held, held));
        let known = Mutex::new(Known::of(&store));
        Self { store, session, items, known }
    }

    /// The store.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// The version now.
    pub fn at(&self) -> At {
        at(self.session, self.store.project().version())
    }

    /// Calls `wake` on the writing thread at the first change after each [moves](Self::moves). It must not block.
    pub fn on_change(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.known().on_change(wake);
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().expect("no panic while it is held")
    }

    /// What moved since the last call, and a version that has all of it and nothing more.
    pub fn moves(&self) -> (At, Moves) {
        let mut known = self.known();
        let mut at = self.at();
        for _ in 0..TRIES_MAX {
            known.catch_up(&self.store);
            let now = self.at();
            if now == at {
                break;
            }
            at = now;
        }
        (at, known.take_moves())
    }

    /// Begins the answer to `ask`, which is checked already, asked with the stamps `held` by a window that may see
    /// what `grant` says.
    pub fn begin(&self, id: AskId, ask: &AskOwned, held: &[Option<Stamp>], now: Nanos<u64>, grant: &Grant) -> Giving {
        let refusal = |why| Giving {
            id,
            from: From::Made(VecDeque::from([refused(id, self.at(), why)])),
        };
        for _ in 0..TRIES_MAX {
            match self.try_begin(id, ask, (held, grant), now) {
                Ok(Some(from)) => return Giving { id, from },
                Ok(None) => {}
                Err(NoList::Refused(why)) => return refusal(why),
                Err(NoList::Store(e)) => return refusal(store_refusal(&e)),
            }
        }
        refusal(Refusal::Moving)
    }

    /// None when the project moved meanwhile.
    fn try_begin(
        &self,
        id: AskId,
        ask: &AskOwned,
        (held, grant): (&[Option<Stamp>], &Grant),
        now: Nanos<u64>,
    ) -> Result<Option<From>, NoList> {
        let apart = match ask {
            AskOwned::Tracks(a) => &a.apart[..],
            AskOwned::Runs(a) => &a.apart[..],
            AskOwned::Items(a) => &a.apart[..],
            _ => &[],
        };
        if !is_allowed(grant, ask) || (grant.is_narrow() && !apart.is_empty()) {
            return Err(NoList::Refused(Refusal::NotAllowed));
        }
        let Some((tracks, facts)) = self.as_of_now(apart)? else {
            return Ok(None);
        };
        let at = at(self.session, facts.version);
        if let AskOwned::Items(asked) = ask {
            let pinned = Lists {
                store: &self.store,
                tracks: Arc::clone(&tracks),
                facts: Arc::clone(&facts),
                grant,
            };
            let has = |key| pinned.has_lane(key);
            let mut pages = ItemPages::new(id, self.session, (asked, held), facts.version, (&has, grant.is_narrow()));
            return match pages.next(&self.items, now) {
                Ok(first) => Ok(Some(From::Items(Box::new((first, pages))))),
                Err(Other::Version) => Ok(None),
                Err(Other::Refused(why)) => Err(NoList::Refused(why)),
            };
        }
        let lists = Lists { store: &self.store, tracks, facts, grant };
        let mut list = List::new();
        match ask {
            AskOwned::Project => lists.project(&mut list),
            AskOwned::Clocks(ask) => lists.clocks(ask, &mut list)?,
            AskOwned::Tracks(ask) => lists.tracks(ask, &mut list)?,
            AskOwned::Runs(ask) => lists.runs(ask, &mut list)?,
            AskOwned::User(ask) => lists.user(ask, &mut list)?,
            AskOwned::Types(ask) => lists.types(ask, &mut list),
            AskOwned::Items(_) | AskOwned::Unknown(_) => return Err(NoList::Refused(Refusal::NotKnown)),
        }
        let stands = self.at() == at;
        Ok(stands.then(|| From::Made(list.pages((id, ask), at, held.first().copied().flatten()))))
    }

    /// The tracks and the state of one version; None when it moved meanwhile.
    fn as_of_now(&self, apart: &[eventfull_core::ProjectId]) -> Result<Option<AsOf>, NoList> {
        let mut known = self.known();
        let version = self.store.project().version();
        // has all that the version has
        known.catch_up(&self.store);
        let tracks = known.tracks(&self.store, apart)?;
        let facts = known.facts(&self.store)?.filter(|f| f.version == version);
        Ok(facts.map(|facts| (tracks, facts)))
    }

    /// The next page of `giving`, all of the version of the first; None after the last.
    pub fn next(&self, giving: &mut Giving, now: Nanos<u64>) -> Option<PageOwned> {
        match &mut giving.from {
            From::Made(pages) => pages.pop_front(),
            From::Items(items) => {
                let (first, pages) = &mut **items;
                first.take().or_else(|| match pages.next(&self.items, now) {
                    Ok(page) => page,
                    Err(Other::Version) => Some(pages.end(self.at(), Refusal::VersionGone)),
                    Err(Other::Refused(why)) => Some(pages.end(self.at(), why)),
                })
            }
        }
    }

    /// Lets go of every answer of items that is open, as before a compact: each ends as
    /// [VersionGone](Refusal::VersionGone).
    pub fn let_go(&self) {
        self.items.let_go_all();
    }
}
