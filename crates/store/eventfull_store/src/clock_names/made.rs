//! The names of a store's clocks as of now, kept while nothing they follow from changes.
//!
//! [Inner::names_and_says] alone decides when names are made again. A view asks on the thread that draws, each frame: a
//! run being written that defines a clock more changes the names of that clock alone ([ClockNames::with_clocks]).

use logweaver_marks::span;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use eventfull_core::{CallOwned, KeptClock, ProjectId, RunId};

use super::save::holds_clock;
use super::{Came, ClockNames, RunSays, Said};
use crate::StoreError;
use crate::clock_graph::{RunClocks, Session, can_tell_clocks};
use crate::files::away::lacking;
use crate::opener::Lacked;
use crate::store::Inner;

/// How far a store's entries, files and written runs are: while it stays the same, so does what its runs say.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoreStamp {
    entries: u64,
    compacts: u64,
    runs: usize,
    /// The runs being written or followed, with how often what they say of clocks changed
    held: Vec<(RunId, Definitions)>,
}

/// The stores that the names rest on, each as of now: this one, its unsaved runs' and those of the projects it refers to.
/// The same stamp means the same names; another one may.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NamesOf {
    own: StoreStamp,
    unsaved: Vec<(RunId, StoreStamp)>,
    others: Vec<(ProjectId, StoreStamp)>,
}

/// How far the definitions of a run are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Definitions {
    /// No process writes it now, as far as known
    AtRest,
    /// Written or followed, and what it says of clocks changed so often ([Described::clock_changes])
    Changed(u64),
    /// Written or followed, and not to be read
    Unread,
}

/// The state of a run that what it says of clocks follows from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunNow {
    run: RunId,
    came: Came,
    /// Its bytes are gone: this is what a compact kept of its clocks
    removed: Option<Vec<KeptClock>>,
    /// What entries that name its clocks kept of them: said for it where it does not say them itself
    kept: Vec<KeptClock>,
    /// The project does not have it: `kept` is all there is
    absent: bool,
    /// The project whose file holds it, when it is another
    elsewhere: Option<ProjectId>,
    /// It is of an unsaved run, or of one saved since
    unsaved: bool,
    session: Option<Session>,
    definitions: Definitions,
}

/// What every run of a project says of clocks.
pub(crate) type SaysOf = Arc<Vec<Arc<RunSays>>>;

/// The names as last made, and what they were made of.
#[derive(Debug)]
pub(crate) struct NamesMade {
    of: NamesOf,
    runs: Vec<RunNow>,
    /// Some run did not read: it is asked again whenever something changed
    unread: bool,
    /// Bytes they rest on were away, or runs still being opened: they are made again once some came
    lacked: Option<Lacked>,
    says: SaysOf,
    names: Arc<ClockNames>,
}

/// The place where the definitions of a run being written or followed are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// This store
    Own,
    /// The store of this unsaved run
    Unsaved,
    /// The store of this other project
    Other(ProjectId),
}

/// A run whose definitions of clocks changed.
#[derive(Debug, Clone, Copy)]
struct Redefined {
    place: Place,
    run: RunId,
    definitions: Definitions,
}

impl StoreStamp {
    /// Add to `out` the runs that `now` says otherwise than this; None when more than their definitions changed.
    fn redefined(&self, now: &Self, place: Place, out: &mut Vec<Redefined>) -> Option<()> {
        let same = (self.entries, self.compacts, self.runs, self.held.len()) == (now.entries, now.compacts, now.runs, now.held.len());
        if !same {
            return None;
        }
        for (&(run, before), &(run_now, definitions)) in self.held.iter().zip(&now.held) {
            if before == definitions && run == run_now {
                continue;
            }
            let (Definitions::Changed(_), Definitions::Changed(_), true) = (before, definitions, run == run_now) else {
                return None;
            };
            out.push(Redefined { place, run, definitions });
        }
        Some(())
    }
}

impl NamesOf {
    /// The runs whose definitions changed until `now`; None when anything else did.
    fn redefined(&self, now: &Self) -> Option<Vec<Redefined>> {
        let mut out = Vec::new();
        self.own.redefined(&now.own, Place::Own, &mut out)?;
        if self.unsaved.len() != now.unsaved.len() || self.others.len() != now.others.len() {
            return None;
        }
        for ((run, before), (run_now, after)) in self.unsaved.iter().zip(&now.unsaved) {
            (run == run_now).then(|| before.redefined(after, Place::Unsaved, &mut out))??;
        }
        for ((project, before), (project_now, after)) in self.others.iter().zip(&now.others) {
            (project == project_now).then(|| before.redefined(after, Place::Other(*project), &mut out))??;
        }
        Some(out)
    }
}

impl RunNow {
    /// A run that the project's state does not name.
    fn unstated(run: RunId) -> Self {
        Self {
            run,
            came: Came::New,
            removed: None,
            kept: Vec::new(),
            absent: false,
            elsewhere: None,
            unsaved: false,
            session: None,
            definitions: Definitions::AtRest,
        }
    }

    /// Whether this is `before` but for what is kept, and that is what the run says itself in `says`: the names stay.
    fn says_as(&self, before: &Self, says: &[Arc<RunSays>]) -> bool {
        if self.kept == before.kept {
            return self == before;
        }
        let said = says.binary_search_by_key(&self.run, |s| s.run).ok().and_then(|i| says.get(i));
        let of_itself = said.is_some_and(|s| s.kept.is_empty() && self.kept.iter().map(said_of).all(|c| s.said().contains(&c)));
        of_itself && *self == Self { kept: self.kept.clone(), ..before.clone() }
    }

    /// Whether its definitions are those of the store at `place`, as [Inner::runs_now] takes them.
    fn is_defined_in(&self, place: Place) -> bool {
        match place {
            Place::Own => true,
            Place::Unsaved => self.unsaved,
            Place::Other(p) => !self.unsaved && self.elsewhere == Some(p),
        }
    }
}

/// What kept clock `c` is.
fn said_of(c: &KeptClock) -> Said {
    (c.key, c.time_rate(), c.origin)
}

impl NamesMade {
    pub(crate) fn names(&self) -> &Arc<ClockNames> {
        &self.names
    }
}

impl Inner {
    /// The names of the project's clocks as of now, of every run it knows, shown or not: what a key means must not
    /// depend on what is shown. A run that does not read says nothing.
    pub(crate) fn clock_names(&self) -> Arc<ClockNames> {
        self.names_and_says().0
    }

    /// `call` with every clock in it as it is saved ([ClockNames::save_call]); the names are not asked for one without a
    /// clock. The names it was saved by, for the clocks its entry keeps.
    pub(crate) fn save_call(&self, call: &mut CallOwned) -> Result<Option<Arc<ClockNames>>, StoreError> {
        if !holds_clock(call) {
            return Ok(None);
        }
        let names = self.clock_names();
        self.project.inner().with_model(|model| names.save_call(call, model))?;
        Ok(Some(names))
    }

    /// Make the names as of now, on the thread that opens the project, reads on in it or changes a run: a view asks for them
    /// as it is drawn, and then finds them made. Called with no lock of any store held.
    pub(crate) fn make_clock_names(&self) {
        let _hushed = self.marks().hush();
        let _marked = self.marks().span(|| span!("store.clocks.name"));
        self.names_and_says();
    }

    /// [Self::clock_names] with what each run says of clocks.
    ///
    /// This alone decides when names are made again: when the state of some run differs from the one they were made of
    /// ([RunNow]). No list of events is kept that would have to name every way a run changes.
    pub(crate) fn names_and_says(&self) -> (Arc<ClockNames>, SaysOf) {
        // each is taken before what it stands for is read: a change between makes the next question look again
        let of = self.names_of();
        if let Some(made) = self.lock_clock_names().as_ref()
            && made.of == of
            && made.lacked.is_none_or(|lacked| !lacked.may_read_on(self))
        {
            return (Arc::clone(&made.names), Arc::clone(&made.says));
        }
        if let Some(added) = self.clocks_added(&of) {
            return added;
        }
        let runs = self.runs_now();
        if let Some(made) = self.lock_clock_names().as_mut()
            && !made.unread
            && made.runs.len() == runs.len()
            && runs.iter().zip(&made.runs).all(|(now, before)| now.says_as(before, &made.says))
        {
            (made.of, made.runs) = (of, runs);
            return (Arc::clone(&made.names), Arc::clone(&made.says));
        }
        // bytes that come while it reads make the names be made once more
        let came = self.came();
        let ((says, unread), missed) = lacking(|| self.runs_say(&runs));
        let mut names = ClockNames::of(says.iter().map(AsRef::as_ref));
        names.idle = Arc::clone(&self.lock_idle_clocks());
        let says = Arc::new(says);
        let mut held = self.lock_clock_names();
        // names that did not change stay the same allocation: a view reads again only for others
        let names = match held.take() {
            Some(made) if *made.names == names => made.names,
            _ => Arc::new(names),
        };
        *held = Some(NamesMade {
            of,
            runs,
            unread: unread || missed.is_some(),
            lacked: missed.map(|missed| Lacked { missed, came }),
            says: Arc::clone(&says),
            names: Arc::clone(&names),
        });
        (names, says)
    }

    /// The names as last made with the clocks added that runs being written defined since, when `of` says that nothing else
    /// changed; None when they are to be made anew.
    fn clocks_added(&self, of: &NamesOf) -> Option<(Arc<ClockNames>, SaysOf)> {
        let (changed, mut names, mut says) = {
            let held = self.lock_clock_names();
            let made = held.as_ref().filter(|made| !made.unread)?;
            (made.of.redefined(of)?, Arc::clone(&made.names), Arc::clone(&made.says))
        };
        let was = (Arc::clone(&names), Arc::clone(&says));
        let runs: BTreeSet<RunId> = changed.iter().map(|c| c.run).collect();
        for run in runs {
            // one of another project that this one does not show
            let Ok(i) = says.binary_search_by_key(&run, |s| s.run) else {
                continue;
            };
            let before = says.get(i)?;
            let now = self.run_clocks(run).ok()??;
            let clocks = Arc::clone(&now.said);
            let known = before.clocks.as_deref()?;
            let more = clocks.strip_prefix(known).filter(|_| now.by_module == before.by_module)?;
            // a clock kept under the key was said for the run until now
            if more.iter().any(|c| before.kept.iter().any(|kept| kept.0 == c.0)) {
                return None;
            }
            if !more.is_empty() {
                names = Arc::new(names.with_clocks(run, more).ok()?);
                let after = RunSays { clocks: Some(clocks), ..RunSays::clone(before) };
                *Arc::make_mut(&mut says).get_mut(i)? = Arc::new(after);
            }
        }
        let mut held = self.lock_clock_names();
        // another thread may have made them for a later state meanwhile: those stay
        let Some(made) = held.as_mut().filter(|made| Arc::ptr_eq(&made.names, &was.0) && Arc::ptr_eq(&made.says, &was.1)) else {
            return Some((names, says));
        };
        for c in changed {
            if let Ok(i) = made.runs.binary_search_by_key(&c.run, |r| r.run)
                && let Some(r) = made.runs.get_mut(i)
                && r.is_defined_in(c.place)
            {
                r.definitions = c.definitions;
            }
        }
        made.of = of.clone();
        (made.names, made.says) = (Arc::clone(&names), Arc::clone(&says));
        Some((names, says))
    }

    /// The names once run `run` of another project, whose clocks are `of`, is in this one too.
    pub(crate) fn clock_names_with(&self, run: RunId, of: &RunClocks) -> ClockNames {
        let says = self.names_and_says().1;
        let kept = says.iter().filter(|s| s.run == run).flat_map(|s| s.said().iter().chain(&s.kept)).copied();
        let new = RunSays {
            run,
            by_module: of.by_module,
            elsewhere: true,
            came: Came::New,
            clocks: Some(Arc::clone(&of.said)),
            kept: kept.filter(|c| !of.said.contains(c)).collect(),
        };
        let others = says.iter().map(AsRef::as_ref).filter(|s| s.run != run);
        ClockNames::of(others.chain([&new]))
    }

    /// What the names rest on as of now.
    pub(crate) fn names_of(&self) -> NamesOf {
        let others = self.references.stores();
        NamesOf {
            own: self.store_stamp(),
            unsaved: self.unsaved_now().into_iter().map(|(run, _, store)| (run, store.inner.store_stamp())).collect(),
            others: others.into_iter().map(|(p, store)| (p, store.inner.store_stamp())).collect(),
        }
    }

    fn store_stamp(&self) -> StoreStamp {
        let project = self.project.inner();
        let runs = self.lock_runs().len();
        StoreStamp {
            entries: project.version(),
            compacts: project.compacts(),
            runs,
            held: self.unclosed_runs().into_iter().map(|run| (run, self.definitions_of(run))).collect(),
        }
    }

    /// How far the definitions of run `run` are.
    fn definitions_of(&self, run: RunId) -> Definitions {
        match self.described_held(run) {
            Some(Ok(d)) => Definitions::Changed(d.clock_changes()),
            Some(Err(_)) => Definitions::Unread,
            None => Definitions::AtRest,
        }
    }

    /// The state of every run the project knows, in the order of their ids.
    fn runs_now(&self) -> Vec<RunNow> {
        let unsaved: BTreeMap<RunId, (u64, Arc<crate::Store>)> =
            self.unsaved_now().into_iter().map(|(run, begun, store)| (run, (begun, store))).collect();
        let held: BTreeSet<RunId> = self.unclosed_runs().into_iter().collect();
        let own = self.project.id();
        let compacts = self.project.inner().compacts();
        let mut runs = self.project.inner().map_runs(|run, state, model| {
            let elsewhere = model.data_in(run).filter(|p| *p != own);
            // the entries of another project are counted apart from this one's
            let came = match elsewhere {
                None => Came::With(state.began),
                Some(_) => model.first_put(run).map_or(Came::Below(state.began), Came::With),
            };
            RunNow {
                run,
                came,
                removed: state.removed.then(|| state.clocks.clone()),
                elsewhere,
                session: Some(Session::of(compacts, state)),
                ..RunNow::unstated(run)
            }
        });
        let mut kept: BTreeMap<RunId, _> = self.project.inner().kept_clocks().into_iter().map(|(run, k, put)| (run, (k, put))).collect();
        // a run that a trim took out: this store may list it still, and knows no more of it than what was kept
        let trimmed = |run: &RunId| kept.get(run).is_some_and(|(k, _)| k.trimmed);
        let known: BTreeSet<RunId> = self.lock_runs().keys().copied().filter(|run| !trimmed(run)).collect();
        let mut more: BTreeSet<RunId> = known.into_iter().chain(unsaved.keys().copied()).collect();
        for r in &runs {
            more.remove(&r.run);
        }
        runs.extend(more.into_iter().map(RunNow::unstated));
        for r in &mut runs {
            if let Some((begun, store)) = unsaved.get(&r.run) {
                r.removed = store.inner.with_run_state(r.run, |s| s.removed.then(|| s.clocks.clone())).flatten();
                (r.came, r.unsaved) = (Came::Unsaved(*begun), true);
                (r.session, r.definitions) = (store.inner.session_of(r.run), store.inner.definitions_of(r.run));
            } else if let Some(p) = r.elsewhere {
                // its own store says how far it is, which may be ahead of what this project took of it
                let source = self.referenced_store(p).ok();
                r.session = source.as_ref().and_then(|s| s.inner.session_of(r.run));
                r.definitions = source.map_or(Definitions::AtRest, |s| s.inner.definitions_of(r.run));
            }
            if held.contains(&r.run) {
                r.definitions = self.definitions_of(r.run);
            }
        }
        // what a run says itself goes before what was kept of it, which stands alone only where the project has no such run
        for r in &mut runs {
            r.kept = kept.remove(&r.run).map(|(k, _)| k.clocks).unwrap_or_default();
        }
        runs.extend(kept.into_iter().map(|(run, (k, put))| RunNow {
            came: if k.trimmed {
                Came::Before
            } else {
                put.map_or(Came::New, Came::With)
            },
            kept: k.clocks,
            absent: true,
            ..RunNow::unstated(run)
        }));
        runs.sort_unstable_by_key(|r| r.run);
        runs
    }

    /// What each of `runs` says of clocks, those a compact removed by what it kept of them; and whether one did not read.
    fn runs_say(&self, runs: &[RunNow]) -> (Vec<Arc<RunSays>>, bool) {
        let project = self.project.inner();
        // the pieces of a folder are read for the first run and serve every other
        let _indexes = project
            .path()
            .filter(|_| runs.len() > 1)
            .map(|path| crate::read::project_index::of_folder(path, &self.files, project.grows()));
        let from_file =
            |r: &&RunNow| !r.absent && r.removed.is_none() && r.elsewhere.is_none() && !r.unsaved && r.definitions == Definitions::AtRest;
        let told = |r: &&RunNow| self.with_run_state(r.run, can_tell_clocks) == Some(true);
        self.read_run_clocks(
            &runs
                .iter()
                .filter(from_file)
                .filter(told)
                .filter_map(|r| Some((r.run, r.session?)))
                .collect::<Vec<_>>(),
        );
        let mut unread = false;
        let says = runs.iter().filter_map(|r| {
            let of_module = |kept: &[KeptClock]| kept.iter().any(|c| c.by_module);
            let (by_module, clocks) = if r.absent {
                (of_module(&r.kept), Some(Arc::default()))
            } else if let Some(removed) = &r.removed {
                (of_module(removed), Some(removed.iter().map(said_of).collect()))
            } else if let Ok(of) = self.run_clocks(r.run) {
                match of {
                    Some(of) => (of.by_module, Some(Arc::clone(&of.said))),
                    // listed still, and in no project that this one has: what was kept of it is all there is
                    None if !r.kept.is_empty() => (of_module(&r.kept), Some(Arc::default())),
                    None => return None,
                }
            } else {
                unread = true;
                (of_module(&r.kept), None)
            };
            let said = clocks.as_deref().unwrap_or_default();
            let said: HashSet<&Said> = if r.kept.is_empty() { HashSet::new() } else { said.iter().collect() };
            let kept = r.kept.iter().map(said_of).filter(|c| !said.contains(c)).collect();
            Some(Arc::new(RunSays {
                run: r.run,
                by_module,
                elsewhere: r.elsewhere.is_some() || r.unsaved || r.absent,
                came: r.came,
                clocks,
                kept,
            }))
        });
        let says = says.collect();
        (says, unread)
    }
}

impl crate::Store {
    /// The names of the project's clocks as of now, see [ClockNames]. The same allocation while they stay
    /// the same.
    pub fn clock_names(&self) -> Arc<ClockNames> {
        self.inner.clock_names()
    }
}
