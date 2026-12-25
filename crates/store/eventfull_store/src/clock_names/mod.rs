//! Names for the clocks of a project whose runs define one key differently.
//!
//! A clock is known by its key, but each run says itself what the key counts. Runs that agree on rate and origin mean
//! one clock. Runs that do not mean several, and no two of these lie on one axis by their key alone: only a map joins
//! them. A label or a resolution that differs makes no other clock.
//!
//! # In memory
//!
//! Every clock has a name of its own, a [ClockKey] again. One of the clocks of a key goes by the key itself, that of the run
//! that came first: a recording before a run that a module made, and a run of another project from when this project first
//! showed it. Each other clock has a name derived of the key and the first run that defines it. The clocks of the
//! recordings are named first, and only what recordings define counts there; so no module changes the name of a
//! recording's clock, whatever it defines, in this project or in one that this project refers to.
//!
//! A name holds as long as the runs known stay as they are. A run that is removed, no longer reads, or comes from a
//! project just found may change it: keep the clock as [ClockNames::saved] gives it, and ask [ClockNames::resolve].
//!
//! # Saved
//!
//! What a person's entry names is saved as a [ClockRef], and never by a derived name. A clock that some run defines is
//! saved with such a run, always, also where the key alone means it now ([Store::call](crate::Store::call) does so): what the
//! key alone means depends on the runs known. Only a clock that no run defines is saved by its key alone.
//!
//! Read back, a clock saved with a run is the one the run defines, never another clock of the same key. The entry that
//! named it keeps it too ([Entry::clocks](eventfull_core::Entry::clocks)), once a clock however many entries name it. So it is
//! known when the run is trimmed, discarded, let go with its project or does not read, and when the run was closed with no
//! track on the clock. It is not known where nothing kept it: named by an older build, or in a layout from elsewhere.
//! Where the run was taken again and defines the key otherwise, the clock kept is meant, and nothing new is saved on the
//! run's new clock ([Refused::ClockDefinedAgain]). The clocks of a run that a compact removes stay with the project whole
//! ([Compact::clocks](eventfull_core::Compact::clocks)).
//!
//! A clock saved by its key alone, as older builds did, is the one that goes by the key now; not known while a run that
//! came before the one that defines it does not read, as that run may define the key too. On items it is the clock of the
//! items' run.

mod made;
mod save;
mod taken;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eventfull_core::{ClockRef, ClockSpan, KeptClock, RunId, RunRecordOwned};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};

pub(crate) use self::made::{NamesMade, NamesOf};
pub use self::taken::TakenItem;
use crate::describe::Described;
use crate::{Refused, StoreError};

/// One clock of a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockSaid {
    /// Its name in memory: the key itself for the first.
    pub name: ClockKey,
    /// Its ticks a second; none for a clock that counts places.
    pub rate: Option<Rate>,
    pub origin: ClockOrigin,
    /// The runs that define it so, in the order they came, those without bytes left among them.
    pub runs: Vec<RunId>,
}

/// A key that runs define as clocks of different rates or origins: they are not lined up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockConflict {
    pub key: ClockKey,
    /// Each of its clocks, in the order of the first run of each.
    pub clocks: Vec<ClockSaid>,
}

/// The name of each run's clocks, see the [module docs](self).
///
/// Its parts are shared: names that differ in one run's clocks are a cheap copy (`with_clocks`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClockNames {
    /// The name of each clock a run defines, by its key: (key, name) in the order of the keys, as each run keeps few
    names: BTreeMap<RunId, Arc<[(ClockKey, ClockKey)]>>,
    /// The clocks of each key
    keys: BTreeMap<ClockKey, Arc<ClockConflict>>,
    /// The place of each clock of a key but the first among [Self::keys]: a file may hold any number for one key
    others: HashMap<Said, usize>,
    /// How each clock is saved, by its name; and each of [Self::unknown] by its stand-in
    saved: BTreeMap<ClockKey, ClockRef>,
    /// The clocks of each key with more than one
    conflicts: Vec<Arc<ClockConflict>>,
    /// The clocks that a run no module made defines
    recorded: BTreeSet<ClockKey>,
    /// Keys that mean no clock when saved alone, though one goes by the key or by a name equal to it; each with the stand-in
    /// that a view gets for it
    unknown: BTreeMap<ClockKey, ClockKey>,
    /// The name of the clock that a run and a key mean as saved, where the run says another one of the key now: taken again,
    /// it defined the key otherwise than when an entry kept the clock
    kept: BTreeMap<(RunId, ClockKey), ClockKey>,
    /// The clocks that only such runs define: a run and the key mean the one kept, so nothing is saved on these
    unsaved: BTreeSet<ClockKey>,
    /// What an entry names by a key that no run defines, where a run closed here did
    idle: Arc<IdleClocks>,
    runs: Arc<Runs>,
}

/// Clocks that recordings closed by this store defined for no track, by key: no file holds them, and a view may show one
/// still, for a person to put a comment on. Two of a key at most, which says already that the key alone does not tell.
pub(crate) type IdleClocks = BTreeMap<ClockKey, Vec<KeptClock>>;

/// Add `clocks`, of a run that is closed now, to `idle`.
pub(crate) fn add_idle(idle: &mut Arc<IdleClocks>, clocks: impl Iterator<Item = KeptClock>) {
    for c in clocks {
        let of_key = idle.get(&c.key).map_or(&[][..], |k| k);
        if of_key.len() < 2 && !of_key.iter().any(|k| (k.rate, k.origin) == (c.rate, c.origin)) {
            Arc::make_mut(idle).entry(c.key).or_default().push(c);
        }
    }
}

/// The runs of [ClockNames], in the order they came.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Runs {
    at: BTreeMap<RunId, RunAt>,
    /// Those that do not read now
    unread: BTreeSet<RunId>,
    /// The place of the first of these
    first_unread: Option<usize>,
}

/// Where a run comes among the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunAt {
    place: usize,
    by_module: bool,
    elsewhere: bool,
}

impl RunAt {
    /// Which run a clock is saved with, the least of those that define it: one that no module made and that is this
    /// project's own, as another project may be let go and an unsaved run discarded.
    fn saves(self) -> (bool, bool, usize) {
        (self.by_module, self.elsewhere, self.place)
    }
}

/// When a run came into the project, for the order of the runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Came {
    /// Before every run the project holds: a trim took it out
    Before,
    /// Before the project's own entries, begun with this entry of the project that it rests on
    Below(u64),
    /// With this entry of the project: its begin, or the first put of a run of another project
    With(u64),
    /// It is unsaved, begun as this one of them
    Unsaved(u64),
    /// No entry tells of it yet
    New,
}

/// What a clock is, as a run says it: its key, rate and origin.
pub(crate) type Said = (ClockKey, Option<Rate>, ClockOrigin);

/// What a run says of clocks, for [ClockNames::of].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunSays {
    pub run: RunId,
    pub by_module: bool,
    /// Another project holds it, or will once it is saved, or none does
    pub elsewhere: bool,
    pub came: Came,
    /// Its clocks; none when it does not read now
    pub clocks: Option<Arc<[Said]>>,
    /// Clocks that entries named by it and kept ([Entry::clocks](eventfull_core::Entry::clocks)), which it does not say now
    pub kept: Vec<Said>,
}

impl RunSays {
    fn said(&self) -> &[Said] {
        self.clocks.as_deref().unwrap_or_default()
    }
}

/// The first bits of every derived name, by which one kept past its clock is told from the key of a clock that no run
/// defines ([ClockNames::is_stale]).
const DERIVED: u64 = 0xef_c1_0c;
const DERIVED_SHIFT: u32 = 40;

/// Which keys and names a derived name keeps clear of.
struct Known<'a> {
    keys: &'a BTreeSet<ClockKey>,
    /// Refuse a name that is not the first choice, instead of taking the next
    first_only: bool,
}

/// The names must be made anew: what came is not simply added to them.
#[derive(Debug)]
struct Anew;

impl ClockNames {
    pub(crate) fn of<'a>(runs: impl IntoIterator<Item = &'a RunSays>) -> Self {
        let mut runs: Vec<&RunSays> = runs.into_iter().collect();
        // whether an unread run is a module's is not known: it goes with the recordings
        runs.sort_by_key(|r| (r.by_module, r.came, r.run));
        // each once: a run has one place among the others
        let mut seen = BTreeSet::new();
        runs.retain(|r| seen.insert(r.run));
        let mut out = Self::default();
        let at = |(place, r): (usize, &&RunSays)| (r.run, RunAt { place, by_module: r.by_module, elsewhere: r.elsewhere });
        out.runs = Arc::new(Runs {
            at: runs.iter().enumerate().map(at).collect(),
            unread: runs.iter().filter(|r| r.clocks.is_none()).map(|r| r.run).collect(),
            first_unread: runs.iter().position(|r| r.clocks.is_none()),
        });
        let mut keys = BTreeSet::new();
        // the keys under which a run says a clock and an entry kept another
        let mut over = BTreeSet::new();
        for of_kind in runs.chunk_by(|a, b| a.by_module == b.by_module) {
            // a module's keys are not known yet when the recordings' clocks are named
            keys.extend(of_kind.iter().flat_map(|r| r.said().iter().chain(&r.kept)).map(|c| c.0));
            for r in of_kind {
                let known = Known { keys: &keys, first_only: false };
                out.say(r.run, r.said(), &known).expect("the runs come in their order, each once");
                over.extend(out.say_kept(r.run, &r.kept, &known).expect("the runs come in their order, each once"));
            }
        }
        out.save_with_others(&over);
        out.told_apart();
        out
    }

    /// These names once run `run`, which they know, defines `clocks` too; [Anew] when that is not only an addition.
    fn with_clocks(&self, run: RunId, clocks: &[Said]) -> Result<Self, Anew> {
        let mut out = self.clone();
        // a key that a clock's name equals changes the name
        if clocks.iter().any(|c| self.saved.get(&c.0).is_some_and(|s| s.key != c.0)) {
            return Err(Anew);
        }
        let keys: BTreeSet<ClockKey> = clocks.iter().map(|c| c.0).filter(|key| !self.keys.contains_key(key)).collect();
        out.say(run, clocks, &Known { keys: &keys, first_only: true })?;
        out.told_apart();
        Ok(out)
    }

    /// Name `clocks`, which run `run` defines: those of the runs that came before it are named.
    fn say(&mut self, run: RunId, clocks: &[Said], known: &Known<'_>) -> Result<(), Anew> {
        let mut own: BTreeMap<ClockKey, ClockKey> = self.names.get(&run).map(|n| n.iter().copied().collect()).unwrap_or_default();
        for clock in clocks {
            let name = self.say_one(run, *clock, known)?;
            // a run of an older build may read a shared clock and one of its own under one key: they are alike
            own.entry(clock.0).or_insert(name);
        }
        if !own.is_empty() {
            self.names.insert(run, own.into_iter().collect());
        }
        Ok(())
    }

    /// Name `kept`, the clocks that entries kept of run `run` and it does not say: under a key of which it says another
    /// one, what is saved by the run and the key is on the one kept. These keys, for [Self::save_with_others].
    fn say_kept(&mut self, run: RunId, kept: &[Said], known: &Known<'_>) -> Result<Vec<ClockKey>, Anew> {
        let (over, unsaid): (Vec<Said>, Vec<Said>) = kept.iter().copied().partition(|c| self.own(run, c.0).is_some());
        self.say(run, &unsaid, known)?;
        for clock in &over {
            // the first kept counts
            if self.kept.contains_key(&(run, clock.0)) {
                continue;
            }
            let name = self.say_one(run, *clock, known)?;
            self.kept.insert((run, clock.0), name);
        }
        Ok(over.into_iter().map(|c| c.0).collect())
    }

    /// Save each clock of `keys` with a run that means it by the key, where the one chosen means the clock kept: none does,
    /// nothing is saved on it. Once all are named, as each choice looks at every run of the clock.
    fn save_with_others(&mut self, keys: &BTreeSet<ClockKey>) {
        for &key in keys {
            let Some(of_key) = self.keys.get(&key).map(Arc::clone) else {
                continue;
            };
            for ClockSaid { name, runs, .. } in &of_key.clocks {
                let means = |run: &RunId| self.kept.get(&(*run, key)).is_none_or(|kept| kept == name);
                if self.saved.get(name).and_then(|s| s.run).is_none_or(|run| means(&run)) {
                    continue;
                }
                let others = runs.iter().filter(|run| means(run));
                match others.filter_map(|run| Some((self.runs.at.get(run)?.saves(), *run))).min() {
                    Some((_, run)) => _ = self.saved.insert(*name, ClockRef { key, run: Some(run) }),
                    None => _ = self.unsaved.insert(*name),
                }
            }
        }
    }

    /// Name one clock that run `run` defines; its name.
    fn say_one(&mut self, run: RunId, (key, rate, origin): Said, known: &Known<'_>) -> Result<ClockKey, Anew> {
        let at = *self.runs.at.get(&run).ok_or(Anew)?;
        let of_key = self.keys.get(&key).map_or(&[][..], |k| &k.clocks);
        let place = |run: &RunId| self.runs.at.get(run).map_or(usize::MAX, |r| r.place);
        let found = if of_key.first().is_some_and(|c| (c.rate, c.origin) == (rate, origin)) {
            Some(0)
        } else {
            self.others.get(&(key, rate, origin)).copied()
        };
        let first = match found {
            Some(i) => of_key.get(i).and_then(|c| c.runs.first()),
            None => of_key.last().and_then(|c| c.runs.first()),
        };
        if first.is_some_and(|f| place(f) > at.place) {
            return Err(Anew);
        }
        let name = if let Some(c) = found.and_then(|i| of_key.get(i)) {
            c.name
        } else if of_key.is_empty() && !self.saved.contains_key(&key) {
            key
        } else {
            self.derived(key, Some(run), known)?
        };
        if of_key.is_empty() && (name != key || self.runs.first_unread.is_some_and(|u| u < at.place)) {
            let stand_in = self.derived(key, None, known)?;
            self.unknown.insert(key, stand_in);
            self.saved.insert(stand_in, ClockRef { key, run: None });
        }
        let better = self.saved.get(&name).and_then(|s| s.run).and_then(|r| self.runs.at.get(&r));
        if self.unsaved.remove(&name) || better.is_none_or(|r| at.saves() < r.saves()) {
            self.saved.insert(name, ClockRef { key, run: Some(run) });
        }
        let runs = Arc::clone(&self.runs);
        let of_key = self.keys.entry(key).or_insert_with(|| Arc::new(ClockConflict { key, clocks: Vec::new() }));
        let of_key = &mut Arc::make_mut(of_key).clocks;
        if let Some(c) = found.and_then(|i| of_key.get_mut(i)) {
            let before = |r: &RunId| runs.at.get(r).is_some_and(|r| r.place < at.place);
            let i = c.runs.partition_point(before);
            if c.runs.get(i) != Some(&run) {
                c.runs.insert(i, run);
            }
        } else {
            if !of_key.is_empty() {
                self.others.insert((key, rate, origin), of_key.len());
            }
            of_key.push(ClockSaid { name, rate, origin, runs: vec![run] });
        }
        if !at.by_module {
            self.recorded.insert(name);
        }
        Ok(name)
    }

    fn told_apart(&mut self) {
        self.conflicts = self.keys.values().filter(|k| k.clocks.len() > 1).cloned().collect();
    }

    /// The name of the clock that run `run` defines under `key`, or without one the stand-in for the key saved alone; not
    /// one in use.
    fn derived(&self, key: ClockKey, run: Option<RunId>, known: &Known<'_>) -> Result<ClockKey, Anew> {
        let name = |salt: u64| derived_name(key, run, salt);
        let free = |n: &ClockKey| *n != key && !known.keys.contains(n) && !self.saved.contains_key(n);
        if known.first_only {
            return Some(name(0)).filter(|n| free(n) && !self.keys.contains_key(n)).ok_or(Anew);
        }
        Ok((0..=u64::MAX).map(name).find(free).expect("fewer clocks than keys"))
    }

    /// The name of clock `key` as run `run` defines it; None when the run is not known, does not read or does not define it.
    fn own(&self, run: RunId, key: ClockKey) -> Option<ClockKey> {
        let of_run = self.names.get(&run)?;
        let i = of_run.binary_search_by_key(&key, |(key, _)| *key).ok()?;
        of_run.get(i).map(|(_, name)| *name)
    }

    /// The name of clock `key` as run `run` defines it; what the key alone names when the run does not define it.
    pub fn name(&self, run: RunId, key: ClockKey) -> ClockKey {
        self.own(run, key).unwrap_or(key)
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

    /// The name of the clock that `clock`, as it is saved, means. None when that is not known, see the
    /// [module docs](self): it is on no clock the project knows, and must not be taken for another one of its key.
    pub fn resolve(&self, clock: ClockRef) -> Option<ClockKey> {
        let ClockRef { key, run } = clock;
        if let Some(run) = run {
            return self.kept.get(&(run, key)).copied().or_else(|| self.own(run, key));
        }
        let other = self.is_derived(key) || self.is_stale(key) || self.unknown.contains_key(&key);
        (!other).then_some(key)
    }

    /// How the clock of name `name` is saved: by its key and a run that defines it; by the key alone where none does.
    pub fn saved(&self, name: ClockKey) -> ClockRef {
        self.saved.get(&name).copied().unwrap_or(ClockRef { key: name, run: None })
    }

    /// The key of the clock of name `name`, as its runs define it.
    pub fn key(&self, name: ClockKey) -> ClockKey {
        self.saved(name).key
    }

    /// Whether the clock of name `name` goes by another name than its key, which is another clock's: a view then says
    /// whose it is.
    pub fn is_told_apart(&self, name: ClockKey) -> bool {
        self.key(name) != name
    }

    /// The rate, none where it counts places, and the origin of the clock that `clock`, as it is saved, means; None when it
    /// is not known or no run defines it.
    pub fn said(&self, clock: ClockRef) -> Option<(Option<Rate>, ClockOrigin)> {
        let name = self.resolve(clock)?;
        let of_key = self.keys.get(&clock.key)?;
        of_key.clocks.iter().find(|c| c.name == name).map(|c| (c.rate, c.origin))
    }

    /// Whether `name` is a name other than its clock's key.
    fn is_derived(&self, name: ClockKey) -> bool {
        self.saved.get(&name).is_some_and(|s| s.key != name)
    }

    /// Whether `name` was the derived name of a clock and is no more.
    fn is_stale(&self, name: ClockKey) -> bool {
        name.0 >> DERIVED_SHIFT == DERIVED && !self.saved.contains_key(&name)
    }

    /// `span`, which run `run` says or is said of it, on the name of its clock; one on a name already stays.
    pub fn span(&self, run: RunId, span: ClockSpan) -> ClockSpan {
        if self.is_derived(span.clock) {
            return span;
        }
        ClockSpan { clock: self.name(run, span.clock), ..span }
    }

    /// `span` of run `run` as it is saved, by the key: whoever reads it takes the clock that the run defines. Refused for
    /// a clock of that key which is not the run's.
    pub(crate) fn save_span(&self, run: RunId, span: ClockSpan) -> Result<ClockSpan, StoreError> {
        if self.is_stale(span.clock) {
            return Err(StoreError::Refused(Refused::NoClock { clock: span.clock.into() }));
        }
        if !self.is_derived(span.clock) {
            return Ok(span);
        }
        let key = self.key(span.clock);
        if self.own(run, key).is_some_and(|own| own != span.clock) {
            return Err(StoreError::Refused(Refused::NoClock { clock: ClockRef { key, run: Some(run) } }));
        }
        Ok(ClockSpan { clock: key, ..span })
    }

    /// `record` with each clock it names as it is saved: a range read by the key, as its input defines it, and what the
    /// run covers by its own.
    pub(crate) fn save_record<'a>(&self, record: &'a RunRecordOwned) -> Result<Cow<'a, RunRecordOwned>, StoreError> {
        let ranges = record.inputs.iter().flat_map(|i| i.tracks.iter().filter_map(|t| t.range));
        let clocks = ranges.map(|r| r.clock).chain(record.covers.map(|c| c.clock));
        if !clocks.into_iter().any(|c| self.is_derived(c) || self.is_stale(c)) {
            return Ok(Cow::Borrowed(record));
        }
        let mut record = record.clone();
        for input in &mut record.inputs {
            for range in input.tracks.iter_mut().filter_map(|t| t.range.as_mut()) {
                *range = self.save_span(input.run, *range)?;
            }
        }
        if let Some(covers) = &mut record.covers {
            if self.is_stale(covers.clock) {
                return Err(StoreError::Refused(Refused::NoClock { clock: covers.clock.into() }));
            }
            covers.clock = self.key(covers.clock);
        }
        Ok(Cow::Owned(record))
    }

    /// The keys that runs define as different clocks.
    pub fn conflicts(&self) -> &[Arc<ClockConflict>] {
        &self.conflicts
    }

    /// The clocks that a run no module made defines.
    pub(crate) fn recorded(&self) -> &BTreeSet<ClockKey> {
        &self.recorded
    }

    /// Whether a module made run `run`, as far as it reads.
    pub(crate) fn is_by_module(&self, run: RunId) -> bool {
        self.runs.at.get(&run).is_some_and(|r| r.by_module)
    }

    /// The place of run `run` in the order they came, those that modules made last.
    pub(crate) fn place(&self, run: RunId) -> usize {
        self.runs.at.get(&run).map_or(usize::MAX, |r| r.place)
    }
}

/// What a compact that removes `runs` keeps of their clocks: all, as far as the runs read.
pub(crate) fn removed_clocks(runs: &[RunId], says: &[Arc<RunSays>]) -> Vec<KeptClock> {
    let gone: BTreeSet<RunId> = runs.iter().copied().collect();
    let removed = says.iter().filter(|s| gone.contains(&s.run));
    let kept = |s: &'_ Arc<RunSays>| {
        let (run, by_module) = (s.run, s.by_module);
        let of = |said: &Said| KeptClock::new(run, *said, by_module);
        s.said().iter().map(of).collect::<Vec<_>>()
    };
    removed.flat_map(kept).collect()
}

/// The clocks of run `run`, of definitions `d`, as they are kept for when it is gone.
pub(crate) fn clocks_of(run: RunId, d: &Described) -> impl Iterator<Item = KeptClock> + '_ {
    let by_module = d.by_module();
    d.clocks.values().map(move |c| KeptClock::new(run, (c.key(), c.rate(), c.origin()), by_module))
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod anew;

/// The name number `salt` made for clock `key` of run `run`, or as a stand-in for the key alone.
fn derived_name(key: ClockKey, run: Option<RunId>, salt: u64) -> ClockKey {
    let mut h = DefaultHasher::new();
    (key.0, run, salt).hash(&mut h);
    ClockKey((DERIVED << DERIVED_SHIFT) | (h.finish() >> (u64::BITS - DERIVED_SHIFT)))
}

#[cfg(test)]
mod tests {
    use exact_units::Magnitude;

    use super::*;

    fn run(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: 0 }
    }

    fn says(n: u8, came: u64, by_module: bool, clocks: &[(u64, i8)]) -> RunSays {
        let clocks = clocks
            .iter()
            .map(|&(key, exp)| (ClockKey(key), Some(Rate::new(Magnitude::pow10(exp))), ClockOrigin::Boot));
        RunSays {
            run: run(n),
            by_module,
            elsewhere: false,
            came: Came::With(came),
            clocks: Some(clocks.collect()),
            kept: Vec::new(),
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
    fn every_clock_that_a_run_defines_is_saved_with_a_run() {
        let mut library = says(1, 1, false, &[(7, 9)]);
        library.elsewhere = true;
        let names = ClockNames::of(&[library, says(2, 2, true, &[(7, 9)]), says(3, 3, false, &[(7, 9)])]);
        assert_eq!(names.saved(KEY), ClockRef { key: KEY, run: Some(run(3)) }, "the project's own recording");
        assert_eq!(names.saved(ClockKey(8)), ClockKey(8).into(), "no run defines it");
    }

    #[test]
    fn a_key_alone_means_nothing_while_a_run_before_does_not_read() {
        let mut lost = says(1, 1, false, &[]);
        lost.clocks = None;
        let names = ClockNames::of(&[lost, says(2, 2, false, &[(7, 9)])]);
        assert_eq!(names.resolve(KEY.into()), None);
        assert_eq!(names.name(run(2), KEY), KEY, "the clock that is there keeps its name");
        assert_eq!(names.resolve(names.saved(KEY)), Some(KEY));
        let stand_in = names.stand_in(KEY);
        assert_ne!(stand_in, KEY, "a view does not take it for the clock of that key");
        assert_eq!(names.saved(stand_in), KEY.into(), "and saves it as it was");
        assert_eq!(names.resolve(ClockKey(8).into()), Some(ClockKey(8)), "no run defines it");
    }

    #[test]
    fn a_name_whose_clock_is_no_more_means_nothing() {
        let names = ClockNames::of(&[says(1, 1, false, &[(7, 9)]), says(2, 2, false, &[(7, 6)])]);
        let other = names.name(run(2), KEY);
        let later = ClockNames::of(&[says(1, 1, false, &[(7, 9)])]);
        assert_eq!(later.resolve(other.into()), None);
        assert!(later.is_stale(other) && !names.is_stale(other));
    }

    #[test]
    fn a_name_held_over_a_change_goes_with_its_clock() {
        let alone = ClockNames::of(&[says(2, 2, false, &[(7, 6)])]);
        let both = ClockNames::of(&[says(1, 1, false, &[(7, 9)]), says(2, 2, false, &[(7, 6)])]);
        let other = both.name(run(2), KEY);
        assert_ne!(other, KEY);
        assert_eq!(both.renamed(KEY, &alone), other, "a run before it took the key");
        assert_eq!(alone.renamed(other, &both), KEY, "and left");
        let gone = alone.renamed(KEY, &both);
        assert!(alone.is_stale(gone), "the key is another clock's now: no clock has the name");
        assert_eq!(alone.renamed(gone, &alone), gone);
        assert_eq!(both.renamed(ClockKey(8), &alone), ClockKey(8), "no run defines it");
    }

    /// A file decides what runs say and what was kept of them: a run twice, a key twice, and a kept clock beside another of
    /// its key make names, no panic.
    #[test]
    fn a_run_that_comes_twice_has_its_first_place() {
        let kept = |clocks: &[(u64, i8)]| says(0, 0, false, clocks).said().to_vec();
        let first = RunSays {
            kept: kept(&[(7, 6), (7, 3), (8, 9)]),
            ..says(1, 1, false, &[(7, 9)])
        };
        let again = says(1, 3, false, &[(7, 3), (9, 9)]);
        let names = ClockNames::of(&[again, says(2, 2, false, &[(7, 9), (7, 6)]), first]);
        let of_first = ClockRef { key: KEY, run: Some(run(1)) };
        assert_eq!(names.name(run(1), KEY), KEY, "what the run says itself");
        assert_eq!(
            names.said(of_first).map(|(rate, _)| rate),
            Some(Some(Rate::new(Magnitude::pow10(6)))),
            "the first kept"
        );
        assert_eq!(names.own(run(1), ClockKey(9)), None, "the second place is not read");
        assert_eq!(names.saved(KEY).run, Some(run(2)), "the run that means the clock by the key");
    }

    #[test]
    fn a_module_changes_no_name_of_a_recording() {
        let recordings = [says(1, 1, false, &[(7, 9)]), says(2, 2, false, &[(7, 6)])];
        let before = ClockNames::of(&recordings);
        let other = before.name(run(2), KEY);
        let module = says(3, 0, true, &[(other.0, 3), (7, 6), (7, 3)]);
        let names = ClockNames::of(recordings.iter().chain([&module]));
        assert_eq!((names.name(run(1), KEY), names.name(run(2), KEY)), (KEY, other));
        assert_ne!(names.name(run(3), other), other, "its key is a name given before");
        assert_eq!(names.resolve(other.into()), None, "the key alone is neither");
        assert_eq!(names.saved(names.name(run(3), other)), ClockRef { key: other, run: Some(run(3)) });
    }
}
