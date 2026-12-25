//! Names for the clocks of a project whose runs define one key differently.
//!
//! A clock is known by its key, but each run says itself what the key counts. Runs that agree on rate and origin mean
//! one clock. Runs that do not mean several, and no two of these lie on one axis by their key alone: only a map joins
//! them. A label or a resolution that differs makes no other clock.
//!
//! In memory every clock has a name of its own, a [ClockKey] again. The definition of the run that began first keeps
//! the key itself: the project's own runs go before unsaved ones and those of other projects, and a run that a module
//! made goes after every other, so neither a later recording nor a module takes the key away. Every other definition is named by the
//! key and the first run that says so, hashed. Such a name is never saved: what is saved names the key and the run
//! ([ClockRef], [ClockNames::saved]).
//!
//! Something saved that names a run means what that run defines, else what the key alone names. When a compact removes
//! a run, what it said of a key that is told apart stays with the project
//! ([Compact::clocks](eventfull_core::Compact::clocks)), so nothing moves to the clock of another run.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eventfull_core::{
    AnchorOwned, CallOwned, ClipOwned, ClockRef, ClockSpan, ItemEditOwned, OnOwned, ProjectId, RemovedClock, RunId, RunRecordOwned,
    UserItemOwned,
};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
use shrink_wrap::prelude::*;

use crate::clock_graph::{RunClocks, Session};
use crate::describe::Described;
use crate::store::Inner;
use crate::{Refused, StoreError};

/// One clock of a key that runs define differently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockSaid {
    /// Its name in memory: the key itself for the first.
    pub name: ClockKey,
    pub rate: Rate,
    pub origin: ClockOrigin,
    /// The runs that define it so, in the order they began, those without bytes left among them.
    pub runs: Vec<RunId>,
}

/// A key that runs define as clocks of different rates or origins: they are not lined up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockConflict {
    pub key: ClockKey,
    /// Each of its clocks, the one the key alone names first.
    pub clocks: Vec<ClockSaid>,
}

/// The name of each run's clocks, see the [module docs](self).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClockNames {
    /// The name of each clock a run defines
    names: BTreeMap<(RunId, ClockKey), ClockKey>,
    /// How what is saved names a clock whose name is not its key
    saved: BTreeMap<ClockKey, ClockRef>,
    /// The clocks of each key with more than one
    conflicts: Vec<ClockConflict>,
    /// The clocks that a run no module made defines
    recorded: BTreeSet<ClockKey>,
    /// The place of each run in the order they began
    places: BTreeMap<RunId, usize>,
}

/// What a run says of clocks, for [ClockNames::of].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunSays {
    pub run: RunId,
    pub by_module: bool,
    /// Another project holds it, or will once it is saved: its entries are counted apart from this project's
    pub elsewhere: bool,
    /// The place of its begin among its project's entries
    pub began: u64,
    pub clocks: Vec<(ClockKey, Rate, ClockOrigin)>,
}

impl ClockNames {
    pub(crate) fn of<'a>(runs: impl IntoIterator<Item = &'a RunSays>) -> Self {
        let mut runs: Vec<&RunSays> = runs.into_iter().collect();
        runs.sort_by_key(|r| (r.by_module, r.elsewhere, r.began, r.run));
        let mut keys: BTreeMap<ClockKey, Vec<ClockSaid>> = BTreeMap::new();
        let known: BTreeSet<ClockKey> = runs.iter().flat_map(|r| r.clocks.iter().map(|c| c.0)).collect();
        let mut out = Self::default();
        for (place, r) in runs.iter().enumerate() {
            out.places.insert(r.run, place);
            for &(key, rate, origin) in &r.clocks {
                let said = keys.entry(key).or_default();
                let at = said.iter().position(|c| (c.rate, c.origin) == (rate, origin));
                let name = if let Some(c) = at.and_then(|i| said.get_mut(i)) {
                    if c.runs.last() != Some(&r.run) {
                        c.runs.push(r.run);
                    }
                    c.name
                } else {
                    let name = if said.is_empty() {
                        key
                    } else {
                        derived(key, r.run, |n| known.contains(&n) || out.saved.contains_key(&n))
                    };
                    if name != key {
                        out.saved.insert(name, ClockRef { key, run: Some(r.run) });
                    }
                    said.push(ClockSaid { name, rate, origin, runs: vec![r.run] });
                    name
                };
                // a run of an older build may read a shared clock and one of its own under one key: they are alike
                out.names.entry((r.run, key)).or_insert(name);
                if !r.by_module {
                    out.recorded.insert(name);
                }
            }
        }
        let differ = keys.into_iter().filter(|(_, said)| said.len() > 1);
        out.conflicts = differ.map(|(key, clocks)| ClockConflict { key, clocks }).collect();
        out
    }

    /// The name of clock `key` as run `run` defines it; what the key alone names when the run does not define it.
    pub fn name(&self, run: RunId, key: ClockKey) -> ClockKey {
        self.names.get(&(run, key)).copied().unwrap_or(key)
    }

    /// The clock of name `name` as run `run` defines it in `described`, under that name; None when the run defines no
    /// such clock.
    pub fn clock_of<'d>(&self, run: RunId, described: &'d Described, name: ClockKey) -> Option<Cow<'d, Clock>> {
        let clock = described.clocks.values().find(|c| self.name(run, c.key()) == name)?;
        Some(if clock.key() == name {
            Cow::Borrowed(clock)
        } else {
            Cow::Owned(clock.clone().with_key(name))
        })
    }

    /// `described` of run `run` with each clock under its name, for a view that finds clocks by their names; the same
    /// allocation when every clock of the run goes by its key.
    pub fn named(&self, run: RunId, described: &Arc<Described>) -> Arc<Described> {
        let other = |c: &Clock| self.name(run, c.key()) != c.key();
        if !described.clocks.values().any(other) {
            return Arc::clone(described);
        }
        let mut named = Described::clone(described);
        for clock in named.clocks.values_mut() {
            let name = self.name(run, clock.key());
            *clock = clock.clone().with_key(name);
        }
        Arc::new(named)
    }

    /// The name of the clock that `clock`, as it is saved, means. None when it names a run that no longer says what
    /// the key counts: it is on no clock the project knows.
    pub fn resolve(&self, clock: ClockRef) -> Option<ClockKey> {
        match clock.run {
            None => Some(clock.key),
            Some(run) => self.names.get(&(run, clock.key)).copied(),
        }
    }

    /// How the clock of name `name` is saved: by its key, with a run where the key alone means another clock.
    pub fn saved(&self, name: ClockKey) -> ClockRef {
        self.saved.get(&name).copied().unwrap_or(ClockRef { key: name, run: None })
    }

    /// The key of the clock of name `name`, as its runs define it.
    pub fn key(&self, name: ClockKey) -> ClockKey {
        self.saved(name).key
    }

    /// The name of the clock that `anchor` counts. One on items that names no run counts the clock of the items' run.
    /// None as [Self::resolve] gives it.
    pub fn of_anchor(&self, anchor: &AnchorOwned) -> Option<ClockKey> {
        match &anchor.on {
            OnOwned::Items { first, .. } if anchor.run.is_none() => Some(self.name(first.run, anchor.clock)),
            _ => self.resolve(anchor.clock_ref()),
        }
    }

    /// `span`, which run `run` says or is said of it, on the name of its clock; one on a name already stays.
    pub fn span(&self, run: RunId, span: ClockSpan) -> ClockSpan {
        if self.saved.contains_key(&span.clock) {
            return span;
        }
        ClockSpan { clock: self.name(run, span.clock), ..span }
    }

    /// `span` of run `run` as it is saved, by the key: whoever reads it takes the clock that the run defines. Refused for
    /// a clock of that key which is not the run's.
    pub(crate) fn save_span(&self, run: RunId, span: ClockSpan) -> Result<ClockSpan, StoreError> {
        let Some(saved) = self.saved.get(&span.clock) else {
            return Ok(span);
        };
        if self.names.get(&(run, saved.key)).is_some_and(|own| *own != span.clock) {
            let clock = ClockRef { key: saved.key, run: Some(run) };
            return Err(StoreError::Refused(Refused::NoClock { clock }));
        }
        Ok(ClockSpan { clock: saved.key, ..span })
    }

    /// `record` with each clock it names as it is saved: a range read by the key, as its input defines it, and what the
    /// run covers by its own.
    pub(crate) fn save_record<'a>(&self, record: &'a RunRecordOwned) -> Result<Cow<'a, RunRecordOwned>, StoreError> {
        if self.saved.is_empty() {
            return Ok(Cow::Borrowed(record));
        }
        let mut record = record.clone();
        for input in &mut record.inputs {
            for range in input.tracks.iter_mut().filter_map(|t| t.range.as_mut()) {
                *range = self.save_span(input.run, *range)?;
            }
        }
        if let Some(covers) = &mut record.covers {
            covers.clock = self.key(covers.clock);
        }
        Ok(Cow::Owned(record))
    }

    /// The keys that runs define as different clocks.
    pub fn conflicts(&self) -> &[ClockConflict] {
        &self.conflicts
    }

    /// The clocks that a run no module made defines.
    pub(crate) fn recorded(&self) -> &BTreeSet<ClockKey> {
        &self.recorded
    }

    /// The place of run `run` in the order they began, those that modules made last.
    pub(crate) fn place(&self, run: RunId) -> usize {
        self.places.get(&run).copied().unwrap_or(usize::MAX)
    }

    /// `item`, as it is saved, with each clock it names by its name, for a view to compare with the clocks it shows.
    /// A clock that [Self::resolve] does not find keeps its key and its run: compare
    /// [clock_ref](AnchorOwned::clock_ref), not the key alone. [Store::call](crate::Store::call) takes the item so.
    pub fn shown_item(&self, mut item: UserItemOwned) -> UserItemOwned {
        for a in &mut item.anchors {
            if let Some(name) = self.of_anchor(a) {
                (a.clock, a.run) = (name, None);
            }
        }
        if eventfull_core::is_clip(&item.payload.ty)
            && let Ok(mut clip) = ClipOwned::from_ww_bytes_owned(&item.payload.value)
        {
            let mut changed = false;
            for s in clip.sources.iter_mut().filter(|s| s.run.is_some()) {
                if let Some(name) = self.resolve(s.clock_ref()) {
                    (s.clock, s.run) = (name, None);
                    changed = true;
                }
            }
            // a clip that does not encode stays as it is saved
            if changed && let Ok(value) = clip.to_ww_bytes_owned() {
                item.payload.value = value;
            }
        }
        item
    }

    /// `anchor` with its clock as it is saved: what goes to another process, which has names of its own.
    pub fn saved_anchor(&self, mut anchor: AnchorOwned) -> AnchorOwned {
        self.save(&mut anchor.clock, &mut anchor.run);
        anchor
    }

    /// `item` with each clock it names as it is saved, as [Self::saved_anchor]; the other way of [Self::shown_item].
    ///
    /// # Errors
    ///
    /// [StoreError::Encode] for a clip that does not encode.
    pub fn saved_item(&self, mut item: UserItemOwned) -> Result<UserItemOwned, StoreError> {
        self.save_item(&mut item)?;
        Ok(item)
    }

    /// `item` with each clock it names saved by key and run.
    fn save_item(&self, item: &mut UserItemOwned) -> Result<(), StoreError> {
        for a in &mut item.anchors {
            self.save(&mut a.clock, &mut a.run);
        }
        let Some(clip) = eventfull_core::is_clip(&item.payload.ty).then(|| ClipOwned::from_ww_bytes_owned(&item.payload.value)) else {
            return Ok(());
        };
        // a clip that does not decode is the project's to refuse
        let Ok(mut clip) = clip else { return Ok(()) };
        let mut changed = false;
        for s in &mut clip.sources {
            changed |= self.save(&mut s.clock, &mut s.run);
        }
        if changed {
            item.payload.value = clip.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        }
        Ok(())
    }

    /// Write clock `clock` by its key and a run, when it is a name; whether it was one.
    fn save(&self, clock: &mut ClockKey, run: &mut Option<RunId>) -> bool {
        let Some(saved) = self.saved.get(clock) else { return false };
        (*clock, *run) = (saved.key, saved.run);
        true
    }

    /// `call` with every clock in it as it is saved: a name of this memory never reaches a file.
    pub(crate) fn save_call(&self, call: &mut CallOwned) -> Result<(), StoreError> {
        if self.saved.is_empty() || !holds_clock(call) {
            return Ok(());
        }
        match call {
            CallOwned::PutItem(item) => self.save_item(item)?,
            CallOwned::PutItems(p) => p.items.iter_mut().try_for_each(|n| self.save_item(&mut n.item))?,
            CallOwned::EditItems(e) => {
                for edit in &mut e.edits {
                    if let ItemEditOwned::Put(item) = edit {
                        self.save_item(item)?;
                    }
                }
            }
            CallOwned::PutMapSegment(p) => {
                self.save(&mut p.from, &mut p.from_run);
                self.save(&mut p.to, &mut p.to_run);
            }
            CallOwned::DropMapSegment(d) => {
                self.save(&mut d.from, &mut d.from_run);
                self.save(&mut d.to, &mut d.to_run);
            }
            // these name the run whose clock they count
            CallOwned::Put(p) => p.range = p.range.map(|r| self.save_span(p.run, r)).transpose()?,
            CallOwned::Pin(p) => p.range = p.range.map(|r| self.save_span(p.run, r)).transpose()?,
            _ => {}
        }
        Ok(())
    }

    /// What a compact that removes `runs` keeps of their clocks: those whose key is told apart, and those whose key no
    /// run left defines.
    pub(crate) fn removed_clocks(&self, runs: &[RunId], says: &[RunSays]) -> Vec<RemovedClock> {
        let gone: BTreeSet<RunId> = runs.iter().copied().collect();
        let left: BTreeSet<ClockKey> = says.iter().filter(|s| !gone.contains(&s.run)).flat_map(|s| s.clocks.iter().map(|c| c.0)).collect();
        let keeps = |key: ClockKey| !left.contains(&key) || self.conflicts.iter().any(|c| c.key == key);
        let removed = says.iter().filter(|s| gone.contains(&s.run));
        removed
            .flat_map(|s| {
                let kept = s.clocks.iter().filter(|c| keeps(c.0));
                kept.map(|&(key, rate, origin)| RemovedClock { run: s.run, key, rate, origin, by_module: s.by_module })
            })
            .collect()
    }
}

/// Whether `call` may hold a clock, which [ClockNames::save_call] writes as it is saved: no other call needs the names.
fn holds_clock(call: &CallOwned) -> bool {
    match call {
        CallOwned::PutItem(_)
        | CallOwned::PutItems(_)
        | CallOwned::EditItems(_)
        | CallOwned::PutMapSegment(_)
        | CallOwned::DropMapSegment(_) => true,
        CallOwned::Put(p) => p.range.is_some(),
        CallOwned::Pin(p) => p.range.is_some(),
        _ => false,
    }
}

/// The name of the clock that run `run` defines under `key`, not one that `taken` knows.
fn derived(key: ClockKey, run: RunId, taken: impl Fn(ClockKey) -> bool) -> ClockKey {
    let name = |salt: u64| {
        let mut h = DefaultHasher::new();
        (key.0, run, salt).hash(&mut h);
        ClockKey(h.finish())
    };
    (0..=u64::MAX).map(name).find(|n| *n != key && !taken(*n)).expect("fewer clocks than keys")
}

/// How far a store's entries, files and written runs are: while it stays the same, so does what its runs say.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoreStamp {
    entries: u64,
    compacts: u64,
    runs: usize,
    /// The runs being written or followed, with how often their definitions changed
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
    /// Written or followed, and changed so often
    Changed(u64),
    /// Written or followed, and not to be read
    Unread,
}

/// The state of a run that what it says of clocks follows from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunNow {
    run: RunId,
    began: Option<u64>,
    /// Its bytes are gone: this is what was kept of its clocks
    removed: Option<Vec<RemovedClock>>,
    /// The project whose file holds it, when it is another
    elsewhere: Option<ProjectId>,
    /// Which of the unsaved runs it is of, by the order they began; kept once that is saved
    unsaved: Option<u64>,
    session: Option<Session>,
    definitions: Definitions,
}

/// The names as last made, and what they were made of.
#[derive(Debug)]
pub(crate) struct NamesMade {
    of: NamesOf,
    runs: Vec<RunNow>,
    /// Some run did not read: it is asked again whenever something changed
    unread: bool,
    says: Arc<Vec<RunSays>>,
    names: Arc<ClockNames>,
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
    /// clock.
    pub(crate) fn save_call(&self, call: &mut CallOwned) -> Result<(), StoreError> {
        if holds_clock(call) {
            self.clock_names().save_call(call)
        } else {
            Ok(())
        }
    }

    /// [Self::clock_names] with what each run says of clocks.
    ///
    /// This alone decides when names are made again: when the state of some run differs from the one they were made of
    /// ([RunNow]). No list of events is kept that would have to name every way a run changes.
    pub(crate) fn names_and_says(&self) -> (Arc<ClockNames>, Arc<Vec<RunSays>>) {
        // each is taken before what it stands for is read: a change between makes the next question look again
        let of = self.names_of();
        if let Some(made) = self.lock_clock_names().as_ref()
            && made.of == of
        {
            return (Arc::clone(&made.names), Arc::clone(&made.says));
        }
        let runs = self.runs_now();
        if let Some(made) = self.lock_clock_names().as_mut()
            && !made.unread
            && made.runs == runs
        {
            made.of = of;
            return (Arc::clone(&made.names), Arc::clone(&made.says));
        }
        let (says, unread) = self.runs_say(&runs);
        let names = ClockNames::of(&says);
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
            unread,
            says: Arc::clone(&says),
            names: Arc::clone(&names),
        });
        (names, says)
    }

    /// The names once run `run` of another project, whose clocks are `of`, is in this one too.
    pub(crate) fn clock_names_with(&self, run: RunId, of: &RunClocks) -> ClockNames {
        let says = self.names_and_says().1;
        let new = RunSays {
            run,
            by_module: of.by_module,
            elsewhere: true,
            began: u64::MAX,
            clocks: of.said(),
        };
        ClockNames::of(says.iter().chain([&new]))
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
            Some(Ok(d)) => Definitions::Changed(d.changes()),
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
        let mut runs = self.project.inner().map_runs(|run, state, data_in| RunNow {
            run,
            began: Some(state.began),
            removed: state.removed.then(|| state.clocks.clone()),
            elsewhere: data_in.filter(|p| *p != own),
            unsaved: None,
            session: Some(Session::of(compacts, state)),
            definitions: Definitions::AtRest,
        });
        let known: BTreeSet<RunId> = self.lock_runs().keys().copied().collect();
        let mut more: BTreeSet<RunId> = known.into_iter().chain(unsaved.keys().copied()).collect();
        for r in &runs {
            more.remove(&r.run);
        }
        runs.extend(more.into_iter().map(|run| RunNow {
            run,
            began: None,
            removed: None,
            elsewhere: None,
            unsaved: None,
            session: None,
            definitions: Definitions::AtRest,
        }));
        for r in &mut runs {
            if let Some((begun, store)) = unsaved.get(&r.run) {
                let state = store.inner.with_run_state(r.run, |s| (s.began, s.removed.then(|| s.clocks.clone())));
                r.unsaved = Some(*begun);
                (r.began, r.removed) = state.map_or((None, None), |(began, removed)| (Some(began), removed));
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
        runs.sort_unstable_by_key(|r| r.run);
        runs
    }

    /// What each of `runs` says of clocks, those a compact removed by what it kept of them; and whether one did not read.
    fn runs_say(&self, runs: &[RunNow]) -> (Vec<RunSays>, bool) {
        let from_file =
            |r: &&RunNow| r.removed.is_none() && r.elsewhere.is_none() && r.unsaved.is_none() && r.definitions == Definitions::AtRest;
        self.read_run_clocks(&runs.iter().filter(from_file).filter_map(|r| Some((r.run, r.session?))).collect::<Vec<_>>());
        let mut unread = false;
        let says = runs.iter().filter_map(|r| {
            let (by_module, clocks) = if let Some(kept) = &r.removed {
                (kept.iter().any(|c| c.by_module), kept.iter().map(|c| (c.key, c.rate, c.origin)).collect())
            } else {
                let of = self.run_clocks(r.run);
                unread |= of.is_err();
                let of = of.ok().flatten()?;
                (of.by_module, of.said())
            };
            Some(RunSays {
                run: r.run,
                by_module,
                elsewhere: r.elsewhere.is_some() || r.unsaved.is_some(),
                began: r.began.unwrap_or(u64::MAX),
                clocks,
            })
        });
        let says = says.collect();
        (says, unread)
    }
}

impl crate::Store {
    /// The names of the project's clocks as of now, see the [module docs](self). The same allocation while they stay
    /// the same.
    pub fn clock_names(&self) -> Arc<ClockNames> {
        self.inner.clock_names()
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod anew;

#[cfg(test)]
mod tests {
    use exact_units::Magnitude;

    use super::*;

    fn run(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: 0 }
    }

    fn says(n: u8, began: u64, by_module: bool, clocks: &[(u64, i8)]) -> RunSays {
        let clocks = clocks
            .iter()
            .map(|&(key, exp)| (ClockKey(key), Rate::new(Magnitude::pow10(exp)), ClockOrigin::Boot));
        RunSays {
            run: run(n),
            by_module,
            elsewhere: false,
            began,
            clocks: clocks.collect(),
        }
    }

    const KEY: ClockKey = ClockKey(7);

    #[test]
    fn the_run_that_began_first_keeps_the_key() {
        // the ids are in the other order
        let names = ClockNames::of(&[
            says(9, 1, false, &[(7, 9)]),
            says(3, 2, false, &[(7, 6)]),
            says(1, 3, false, &[(7, 6)]),
        ]);
        assert_eq!(names.name(run(9), KEY), KEY);
        let other = names.name(run(3), KEY);
        assert_ne!(other, KEY);
        assert_eq!(names.name(run(1), KEY), other, "the two agree");
        assert_eq!(names.saved(other), ClockRef { key: KEY, run: Some(run(3)) });
        assert_eq!(names.resolve(ClockRef { key: KEY, run: Some(run(1)) }), Some(other));
        assert_eq!(names.resolve(KEY.into()), Some(KEY));
        assert_eq!(names.resolve(ClockRef { key: KEY, run: Some(run(5)) }), None, "no such run");
        let [conflict] = names.conflicts() else { panic!("one key") };
        assert_eq!(
            conflict.clocks.iter().map(|c| c.runs.clone()).collect::<Vec<_>>(),
            [vec![run(9)], vec![run(3), run(1)]]
        );
    }

    #[test]
    fn a_module_never_takes_a_key_from_a_recording() {
        let names = ClockNames::of(&[says(1, 1, true, &[(7, 9)]), says(2, 2, false, &[(7, 6)])]);
        assert_eq!(names.name(run(2), KEY), KEY);
        assert_ne!(names.name(run(1), KEY), KEY);
        assert_eq!(names.recorded(), &BTreeSet::from([KEY]));
    }

    #[test]
    fn a_compact_keeps_what_tells_clocks_apart() {
        let all = [says(1, 1, false, &[(7, 9), (8, 0), (9, 0)]), says(2, 2, false, &[(7, 6), (8, 0)])];
        let kept = ClockNames::of(&all).removed_clocks(&[run(1)], &all);
        assert_eq!(kept.iter().map(|c| c.key.0).collect::<Vec<_>>(), [7, 9], "8 means the same without the run");
    }
}
