//! The puts that show tracks, with an index by track and each track's layers in order, kept from entry to entry.
//!
//! A track's order is made when it is first asked for. A new put over the track's tops goes on top of it: nothing else
//! moves. Any other change of the track's puts lets its order go.

use std::borrow::Cow;
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;
use std::sync::{Arc, OnceLock};
use std::vec::Vec;

use crate::entry::FactRef;
use crate::ids::{RunId, TrackId};
use crate::model::{PutState, facts_of};

/// How often the puts and pins of one model had changed at some moment.
///
/// It says nothing of another model, be it a copy or one made of the same state: each counts its own changes.
#[derive(Debug, Clone)]
pub struct PutsRevision {
    of: Arc<()>,
    count: u64,
}

/// The puts showing at least one track, by entry, read as a map of them.
#[derive(Debug, Default)]
pub struct Puts {
    /// Which puts these are: what their revisions are told apart by
    id: Arc<()>,
    puts: BTreeMap<FactRef, PutState>,
    /// What is kept of each track that some put shows.
    on: BTreeMap<TrackId, OnTrack>,
    /// How often a put or a pin changed.
    revision: u64,
    /// The revision at which a track last lost its place in [Self::on], or all orders went.
    let_go: u64,
}

/// What is kept of one track. Most tracks are of one run and have one put, which needs no order kept.
#[derive(Debug, Clone)]
enum OnTrack {
    /// Shared by the tracks the put shows alone
    One(Arc<OnePut>),
    Many(Box<ManyPuts>),
}

/// The put of a track with one.
#[derive(Debug)]
struct OnePut {
    at: FactRef,
    /// The revision of its last change.
    changed: u64,
}

/// The puts of a track with several.
#[derive(Debug, Clone)]
struct ManyPuts {
    /// Ascending, each once.
    puts: Vec<FactRef>,
    order: OnceLock<Order>,
    /// The revision of its last change that is no new put on top.
    changed: u64,
}

impl OnTrack {
    fn one(at: FactRef, changed: u64) -> Self {
        Self::One(Arc::new(OnePut { at, changed }))
    }

    fn all(&self) -> &[FactRef] {
        match self {
            Self::One(one) => core::slice::from_ref(&one.at),
            Self::Many(many) => &many.puts,
        }
    }

    fn changed(&self) -> u64 {
        match self {
            Self::One(one) => one.changed,
            Self::Many(many) => many.changed,
        }
    }

    /// Let the order go.
    fn let_go(&mut self) {
        if let Self::Many(many) = self {
            many.order.take();
        }
    }

    /// It changed at `revision`, and its order goes.
    fn change(&mut self, revision: u64) {
        self.let_go();
        match self {
            Self::One(one) => *self = Self::one(one.at, revision),
            Self::Many(many) => many.changed = revision,
        }
    }

    /// Add put `at`, the order as it was; None where it is the only one already.
    fn add(&mut self, at: FactRef) -> Option<&mut ManyPuts> {
        if let Self::One(one) = self {
            if one.at == at {
                return None;
            }
            let order = OnceLock::from(Order::new([(one.at, false)]));
            *self = Self::Many(Box::new(ManyPuts { puts: Vec::from([one.at]), order, changed: one.changed }));
        }
        let Self::Many(many) = self else { return None };
        if let Err(place) = many.puts.binary_search(&at) {
            many.puts.insert(place, at);
        }
        Some(many)
    }
}

/// A put shown on a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shown {
    pub at: FactRef,
    /// Another shown put neither reaches it nor is reached by it.
    pub concurrent: bool,
    /// The revision at which it came on top; 0 for one there when the order was made.
    came: u64,
}

/// The puts a track shows, oldest first, those an unranged put hides left out.
#[derive(Debug, Clone, Default)]
pub(super) struct Order {
    shown: Vec<Shown>,
    /// The concurrent ones of [Self::shown].
    concurrent: Vec<FactRef>,
}

impl Order {
    pub(super) fn new(shown: impl IntoIterator<Item = (FactRef, bool)>) -> Self {
        let shown: Vec<Shown> = shown.into_iter().map(|(at, concurrent)| Shown { at, concurrent, came: 0 }).collect();
        let concurrent = shown.iter().filter(|s| s.concurrent).map(|s| s.at).collect();
        Self { shown, concurrent }
    }

    pub(super) fn shown(&self) -> &[Shown] {
        &self.shown
    }

    /// The newest put and those concurrent with another, oldest first: a put over all of them reaches every put of the track.
    pub(super) fn tops(&self) -> impl Iterator<Item = FactRef> + '_ {
        let last = self.shown.last().filter(|s| !s.concurrent).map(|s| s.at);
        self.concurrent.iter().copied().chain(last)
    }

    /// Put `at` on top where it goes `over` every top; whether it did.
    fn goes_on(&mut self, (at, is_unranged): (FactRef, bool), over: &BTreeSet<FactRef>, came: u64) -> bool {
        if !self.tops().all(|top| over.contains(&top)) {
            return false;
        }
        if is_unranged {
            // it reaches every other put, so it hides them all
            self.shown.clear();
            self.concurrent.clear();
        }
        self.shown.push(Shown { at, concurrent: false, came });
        true
    }
}

/// A copy goes its own way, so it is told apart from the puts it is of.
impl Clone for Puts {
    fn clone(&self) -> Self {
        let Self { id: _, puts, on, revision, let_go } = self;
        Self {
            id: Arc::default(),
            puts: puts.clone(),
            on: on.clone(),
            revision: *revision,
            let_go: *let_go,
        }
    }
}

impl Puts {
    /// Count a change of a put or a pin.
    fn next(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    /// How often a put or a pin changed.
    pub(super) fn revision(&self) -> PutsRevision {
        PutsRevision { of: Arc::clone(&self.id), count: self.revision }
    }

    /// The tracks that some put shows.
    pub(super) fn tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.on.keys().copied()
    }

    /// The puts that show `track`.
    pub(super) fn on(&self, track: TrackId) -> impl Iterator<Item = (FactRef, &PutState)> + '_ {
        let puts = self.on.get(&track).into_iter().flat_map(OnTrack::all);
        puts.filter_map(|at| Some((*at, self.puts.get(at)?)))
    }

    /// The order of `track`'s puts, by `make` when none is kept; None for a track no put shows.
    pub(super) fn order(&self, track: TrackId, make: impl FnOnce() -> Order) -> Option<Cow<'_, Order>> {
        self.on.get(&track).map(|on| match on {
            OnTrack::One(one) => Cow::Owned(Order::new([(one.at, false)])),
            OnTrack::Many(many) => Cow::Borrowed(many.order.get_or_init(make)),
        })
    }

    /// The puts that came on top of `track`'s after `since`, oldest first; None when anything else about them changed, or `since` is of
    /// other puts.
    pub(super) fn came_on_top(&self, track: TrackId, since: &PutsRevision) -> Option<&[Shown]> {
        if !Arc::ptr_eq(&self.id, &since.of) {
            return None;
        }
        let revision = since.count;
        let on = self.on.get(&track)?;
        if self.let_go > revision || on.changed() > revision {
            return None;
        }
        let OnTrack::Many(many) = on else {
            return Some(&[]);
        };
        let Some(order) = many.order.get() else {
            // nothing of it changed since, and nobody asked
            return Some(&[]);
        };
        let shown = order.shown();
        shown.get(shown.partition_point(|s| s.came <= revision)..)
    }

    /// The new put `at` shows its tracks. No put goes over it yet.
    pub(crate) fn add(&mut self, at: FactRef, put: PutState) {
        let came = self.next();
        let over: BTreeSet<FactRef> = put.over.iter().copied().collect();
        let one = OnTrack::one(at, came);
        for track in &put.tracks {
            let Some(on) = self.on.get_mut(track) else {
                self.on.insert(*track, one.clone());
                continue;
            };
            let Some(many) = on.add(at) else { continue };
            let goes_on = many.order.get_mut().is_some_and(|order| order.goes_on((at, put.range.is_none()), &over, came));
            // an unranged put takes the others away
            if !goes_on || put.range.is_none() {
                many.changed = came;
            }
            if !goes_on {
                many.order.take();
            }
        }
        self.puts.insert(at, put);
    }

    /// Put `at` shows `put`'s tracks, those it showed before included.
    pub(crate) fn show(&mut self, at: FactRef, put: PutState) {
        let revision = self.next();
        let one = OnTrack::one(at, revision);
        for track in &put.tracks {
            let on = self.on.entry(*track).or_insert_with(|| one.clone());
            match on.add(at) {
                Some(_) => on.change(revision),
                None => *on = one.clone(),
            }
        }
        match self.puts.get_mut(&at) {
            Some(shown) => shown.tracks.extend(put.tracks),
            None => _ = self.puts.insert(at, put),
        }
    }

    /// Put `at` shows `tracks` no more; it goes when it shows none.
    pub(crate) fn take_tracks(&mut self, at: FactRef, tracks: &[TrackId]) {
        let Some(put) = self.puts.get_mut(&at) else { return };
        for track in tracks {
            put.tracks.remove(track);
        }
        if put.tracks.is_empty() {
            self.puts.remove(&at);
        }
        for track in tracks {
            self.left(*track, at);
        }
    }

    /// Take put `at` away.
    pub(crate) fn remove(&mut self, at: FactRef) -> Option<PutState> {
        let put = self.puts.remove(&at)?;
        for track in &put.tracks {
            self.left(*track, at);
        }
        Some(put)
    }

    /// Take the puts of `runs` away, and every order: what other puts reached through them is gone.
    pub(crate) fn prune(&mut self, runs: &BTreeSet<RunId>) {
        let gone: Vec<FactRef> = runs.iter().flat_map(|run| self.puts.range(facts_of(*run))).map(|(at, _)| *at).collect();
        for at in gone {
            self.remove(at);
        }
        self.let_go = self.next();
        for on in self.on.values_mut() {
            on.let_go();
        }
    }

    /// What shows on `track` changed otherwise than by a new put: a pin, or whose data a run of it is.
    pub(crate) fn change(&mut self, track: TrackId) {
        let revision = self.next();
        if let Some(on) = self.on.get_mut(&track) {
            on.change(revision);
        }
    }

    fn left(&mut self, track: TrackId, at: FactRef) {
        let changed = self.next();
        let Some(on) = self.on.get_mut(&track) else { return };
        let puts: Vec<FactRef> = on.all().iter().copied().filter(|p| *p != at).collect();
        *on = match puts.as_slice() {
            [] => {
                self.on.remove(&track);
                return;
            }
            [one] => OnTrack::one(*one, changed),
            _ => OnTrack::Many(Box::new(ManyPuts { puts, order: OnceLock::new(), changed })),
        };
    }
}

impl Deref for Puts {
    type Target = BTreeMap<FactRef, PutState>;

    fn deref(&self) -> &Self::Target {
        &self.puts
    }
}

/// Two are equal when their puts are: what is kept of them follows from those.
impl PartialEq for Puts {
    fn eq(&self, other: &Self) -> bool {
        self.puts == other.puts
    }
}

impl IntoIterator for Puts {
    type Item = (FactRef, PutState);
    type IntoIter = std::collections::btree_map::IntoIter<FactRef, PutState>;

    fn into_iter(self) -> Self::IntoIter {
        self.puts.into_iter()
    }
}

impl<'p> IntoIterator for &'p Puts {
    type Item = (&'p FactRef, &'p PutState);
    type IntoIter = std::collections::btree_map::Iter<'p, FactRef, PutState>;

    fn into_iter(self) -> Self::IntoIter {
        self.puts.iter()
    }
}
