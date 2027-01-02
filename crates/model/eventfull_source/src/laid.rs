//! An app's own edits over the answers of any source, until the answers have them.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_core::{ActorDefOwned, EntryRef, OnOwned, ProjectId, ProjectRef, UserItemOwned};
use eventfull_marks_api::{
    AskOwned, At, CallId, May, NewsOwned, QuestionId, UserAskOwned, UserHeldOwned, UserPartOwned, UserRowOwned, ViewId,
};

use crate::answer::{Answer, Held};
use crate::news::Seen;
use crate::source::{CallGot, Got, LinkState, NotTaken, Question, QuestionGot, ViewSource};
use crate::user::{is_asked, reach};

/// The edits laid over the answers at once. Past them an app waits for the first to be done.
pub const EDITS_MAX: usize = 1024;

/// An edit, numbered by the app; never used again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EditId(pub u64);

/// What an edit does to the user items.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// A new item. Its id counts for nothing: [Laid::lay] gives the one it is shown by.
    New(UserItemOwned),
    /// Another content for an item, also for one that is itself not written yet.
    Change {
        /// The item.
        of: EntryRef,
        /// All of it, as it is to be.
        item: UserItemOwned,
    },
    /// The item goes.
    Gone(EntryRef),
}

/// How far an edit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditPhase {
    /// The app has not said how it ended.
    Waiting,
    /// It is done; some answer on show does not have it yet.
    Done(At),
}

/// Why an edit is not laid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotLaid {
    /// [EDITS_MAX] are laid already.
    Full,
    /// An edit of this number is laid already.
    Twice,
    /// An edit before it lets the item go.
    Gone,
}

impl fmt::Display for NotLaid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => write!(f, "{EDITS_MAX} edits wait already"),
            Self::Twice => f.write_str("an edit of this number waits already"),
            Self::Gone => f.write_str("the item is being removed"),
        }
    }
}

impl std::error::Error for NotLaid {}

/// A source with the edits that an app has made and not yet seen in an answer.
///
/// The app writes by itself: here it only says what it is about to write, and later how that ended.
#[derive(Debug)]
pub struct Laid<S> {
    source: S,
    edits: Mutex<Edits>,
}

#[derive(Debug, Default)]
struct Edits {
    /// Who makes them
    author: Option<ActorDefOwned>,
    /// In the order they were made
    laid: Vec<Waiting>,
    /// The ids that new items got once they were written, by the ids they were shown by; the newest [EDITS_MAX]
    written: BTreeMap<EntryRef, EntryRef>,
    /// Moves with each change of the two above
    count: u64,
    wanted: BTreeMap<ViewId, Vec<Arc<AskOwned>>>,
    made: Vec<Made>,
}

#[derive(Debug)]
struct Waiting {
    id: EditId,
    /// The item it is about, by the id it was shown by when the edit was made
    of: EntryRef,
    /// None: the item goes
    item: Option<UserItemOwned>,
    /// The edits before it that it goes with
    needs: BTreeSet<EditId>,
    phase: EditPhase,
}

/// An answer with edits over it, kept while neither changes.
#[derive(Debug)]
struct Made {
    ask: Arc<AskOwned>,
    from: Option<Arc<Answer>>,
    at: Option<At>,
    count: u64,
    answer: Arc<Answer>,
}

/// Whether an answer of `at` has what was done at `done`. A later opening of the project has all that was done before.
fn has(at: Option<At>, done: At) -> bool {
    at.is_some_and(|at| at.session != done.session || at.version >= done.version)
}

/// The id by which a new item is shown until an answer has it.
fn shown_as(id: EditId) -> EntryRef {
    EntryRef::Project(ProjectRef { project: ProjectId([0xff; 16]), ordinal: id.0 })
}

/// The items that `item` answers.
fn answers(item: &UserItemOwned) -> impl Iterator<Item = EntryRef> + '_ {
    let on = item.anchors.iter().filter_map(|a| if let OnOwned::User(id) = a.on { Some(id) } else { None });
    on.chain(item.parent)
}

impl<S: ViewSource> Laid<S> {
    /// `source` with no edit over it yet. New and changed items are shown as made by `author`.
    pub fn new(source: S, author: Option<ActorDefOwned>) -> Self {
        Self { source, edits: Mutex::new(Edits { author, ..Edits::default() }) }
    }

    /// The source beneath.
    pub fn source(&self) -> &S {
        &self.source
    }

    fn lock(&self) -> MutexGuard<'_, Edits> {
        self.edits.lock().expect("no panic while it is held")
    }

    /// Shows `edit` from now on. Gives the id by which its item is shown.
    ///
    /// # Errors
    ///
    /// Too many edits wait, or the item is being removed.
    pub fn lay(&self, id: EditId, edit: Edit) -> Result<EntryRef, NotLaid> {
        let mut edits = self.lock();
        self.forget_seen(&mut edits);
        if edits.laid.len() >= EDITS_MAX {
            return Err(NotLaid::Full);
        }
        if edits.laid.iter().any(|e| e.id == id) {
            return Err(NotLaid::Twice);
        }
        let (of, item) = match edit {
            Edit::New(item) => (shown_as(id), Some(item)),
            Edit::Change { of, item } => (of, Some(item)),
            Edit::Gone(of) => (of, None),
        };
        let all = &*edits;
        let on = |of: EntryRef| all.laid.iter().rev().filter(move |e| all.is_same(e.of, of));
        let named: Vec<EntryRef> = item.iter().flat_map(answers).collect();
        if named.iter().chain([&of]).any(|of| on(*of).next().is_some_and(|e| e.item.is_none())) {
            return Err(NotLaid::Gone);
        }
        // another content builds on the one before it, an answer only on the item being there
        let made = named.iter().filter_map(|of| on(*of).find(|e| e.of == shown_as(e.id)));
        let needs = on(of).next().into_iter().chain(made).map(|e| e.id).collect();
        let item = item.map(|item| UserItemOwned { id: of, ..item });
        edits.laid.push(Waiting { id, of, item, needs, phase: EditPhase::Waiting });
        edits.count += 1;
        Ok(of)
    }

    /// Edit `id` is done: answers from `at` on have it. `written` is the id that a new item got. Until such an answer
    /// comes, the edit stays over the older one.
    pub fn done(&self, id: EditId, at: At, written: Option<EntryRef>) {
        let mut edits = self.lock();
        let Some(edit) = edits.laid.iter_mut().find(|e| e.id == id) else {
            return;
        };
        edit.phase = EditPhase::Done(at);
        if let Some(written) = written.filter(|w| *w != shown_as(id)) {
            edits.written.insert(shown_as(id), written);
            while edits.written.len() > EDITS_MAX {
                edits.written.pop_first();
            }
        }
        edits.count += 1;
        self.forget_seen(&mut edits);
    }

    /// Edit `id` is refused: it goes, and with it each edit made on top of it. Gives all that went, in the order made.
    pub fn refused(&self, id: EditId) -> Vec<EditId> {
        let mut edits = self.lock();
        let mut gone = BTreeSet::from([id]);
        let mut out = Vec::new();
        // one only needs edits before it
        edits.laid.retain(|e| {
            let goes = e.phase == EditPhase::Waiting && (gone.contains(&e.id) || !e.needs.is_disjoint(&gone));
            if goes {
                gone.insert(e.id);
                out.push(e.id);
            }
            !goes
        });
        edits.count += u64::from(!out.is_empty());
        out
    }

    /// The edits over the answers, in the order made.
    pub fn edits(&self) -> Vec<(EditId, EditPhase)> {
        self.lock().laid.iter().map(|e| (e.id, e.phase)).collect()
    }

    /// The newest edit of the item shown as `item`, while one is laid: it is not written yet, or not seen yet.
    pub fn edit_of(&self, item: EntryRef) -> Option<EditId> {
        let edits = self.lock();
        edits.laid.iter().rev().find(|e| edits.is_same(e.of, item)).map(|e| e.id)
    }

    /// Lets go of each edit that every answer on show has.
    fn forget_seen(&self, edits: &mut Edits) {
        let done = |e: &Waiting| if let EditPhase::Done(at) = e.phase { Some(at) } else { None };
        if edits.laid.iter().all(|e| done(e).is_none()) {
            return;
        }
        let asks = edits.wanted.values().flatten().filter(|a| matches!(***a, AskOwned::User(_)));
        let shown: Vec<Option<At>> = asks.map(|a| self.source.get(a).at).collect();
        let before = edits.laid.len();
        edits.laid.retain(|e| done(e).is_none_or(|done| !shown.iter().all(|at| has(*at, done))));
        edits.count += u64::from(edits.laid.len() != before);
    }

    fn over(&self, ask: &AskOwned, asked: &UserAskOwned, got: Got) -> Got {
        let mut edits = self.lock();
        self.forget_seen(&mut edits);
        if edits.laid.is_empty() || got.answer.as_ref().is_some_and(|a| !matches!(a.held, Held::User(_))) {
            return got;
        }
        let same =
            |m: &Made| m.count == edits.count && m.at == got.at && m.from.as_ref().map(Arc::as_ptr) == got.answer.as_ref().map(Arc::as_ptr);
        if let Some(made) = edits.made.iter().find(|m| *m.ask == *ask)
            && same(made)
        {
            return Got { answer: Some(Arc::clone(&made.answer)), ..got };
        }
        let Some(answer) = edits.lay_over(asked, &got) else { return got };
        let answer = Arc::new(answer);
        edits.made.retain(|m| *m.ask != *ask);
        // only for asks on show, so that it stays small
        if let Some(ask) = edits.wanted.values().flatten().find(|a| ***a == *ask).cloned() {
            let (from, at, count) = (got.answer.clone(), got.at, edits.count);
            edits.made.push(Made { ask, from, at, count, answer: Arc::clone(&answer) });
        }
        Got { answer: Some(answer), ..got }
    }
}

impl Edits {
    /// Whether two ids name one item: a new one has another id once it is written.
    fn is_same(&self, a: EntryRef, b: EntryRef) -> bool {
        let written = |id: EntryRef| self.written.get(&id).copied().unwrap_or(id);
        written(a) == written(b)
    }

    /// The rows of `got` with the edits that they lack; None where they lack none.
    fn lay_over(&self, asked: &UserAskOwned, got: &Got) -> Option<Answer> {
        let lacks = |e: &&Waiting| {
            if let EditPhase::Done(at) = e.phase {
                !has(got.at, at)
            } else {
                true
            }
        };
        let edits: Vec<&Waiting> = self.laid.iter().filter(lacks).collect();
        if edits.is_empty() {
            return None;
        }
        let (stamp, cut, part) = match got.answer.as_deref() {
            Some(Answer { stamp, cut, held: Held::User(part) }) => (*stamp, *cut, part.clone()),
            _ => (None, false, UserPartOwned { items: vec![], actors: vec![] }),
        };
        let mut actors = part.actors;
        let mut rows: BTreeMap<EntryRef, UserRowOwned> = part.items.into_iter().map(|r| (r.id, r)).collect();
        // a new item is under the id it was shown by while its own edit is over the answer, else under the one written
        let new: BTreeSet<EntryRef> = edits.iter().filter(|e| e.of == shown_as(e.id)).map(|e| e.of).collect();
        let id_here = |id: EntryRef| {
            if new.contains(&id) {
                id
            } else {
                self.written.get(&id).copied().unwrap_or(id)
            }
        };
        let mut edited = BTreeSet::new();
        for edit in edits {
            let id = id_here(edit.of);
            edited.insert(id);
            let Some(item) = &edit.item else {
                rows.remove(&id);
                continue;
            };
            let mut item = UserItemOwned { id, ..item.clone() };
            item.parent = item.parent.map(id_here);
            for anchor in &mut item.anchors {
                if let OnOwned::User(on) = &mut anchor.on {
                    *on = id_here(*on);
                }
            }
            let changed = rows.get(&id).map_or(id, |r| r.changed);
            let by = self.author.as_ref().map(|a| a.id);
            rows.insert(id, UserRowOwned { id, changed, by, wall: None, item: UserHeldOwned::Here(item) });
        }
        let find = |id: EntryRef| match rows.get(&id).map(|r| &r.item) {
            Some(UserHeldOwned::Here(item)) => Some(item),
            _ => None,
        };
        let goes = |id: &EntryRef| {
            let Some(item) = find(*id) else { return false };
            let reach = reach(item, find);
            // one that answers an item the answer does not have: better shown than lost
            !(reach.is_open && reach.tracks.is_empty() || is_asked(asked, item, &reach))
        };
        let gone: Vec<EntryRef> = edited.iter().filter(|id| goes(id)).copied().collect();
        for id in gone {
            rows.remove(&id);
        }
        if let Some(author) = &self.author
            && actors.iter().all(|a| a.id != author.id)
        {
            actors.push(author.clone());
        }
        Some(Answer {
            stamp,
            cut,
            held: Held::User(UserPartOwned { items: rows.into_values().collect(), actors }),
        })
    }
}

impl<S: ViewSource> ViewSource for Laid<S> {
    fn want(&self, view: ViewId, asks: &[Arc<AskOwned>]) {
        self.source.want(view, asks);
        let mut edits = self.lock();
        if asks.is_empty() {
            edits.wanted.remove(&view);
        } else {
            edits.wanted.insert(view, asks.to_vec());
        }
        let Edits { wanted, made, .. } = &mut *edits;
        made.retain(|m| wanted.values().flatten().any(|a| *a == m.ask));
    }

    fn get(&self, ask: &AskOwned) -> Got {
        let got = self.source.get(ask);
        match ask {
            AskOwned::User(asked) => self.over(ask, asked, got),
            _ => got,
        }
    }

    fn news(&self, seen: &mut Seen) -> Option<NewsOwned> {
        self.source.news(seen)
    }

    fn on_news(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.source.on_news(wake);
    }

    fn may(&self) -> May {
        self.source.may()
    }

    fn link(&self) -> LinkState {
        self.source.link()
    }

    fn question(&self, question: &Question) -> Result<QuestionId, NotTaken> {
        self.source.question(question)
    }

    fn answered(&self, id: QuestionId) -> QuestionGot {
        self.source.answered(id)
    }

    fn stop(&self, id: QuestionId) {
        self.source.stop(id);
    }

    fn call(&self, bytes: &[u8]) -> Result<CallId, NotTaken> {
        self.source.call(bytes)
    }

    fn called(&self, id: CallId) -> CallGot {
        self.source.called(id)
    }
}
