//! What an entry names of clocks, between the names of this memory and what is saved.

use std::collections::BTreeSet;

use eventfull_core::{
    AnchorOwned, CallOwned, ClipOwned, ClockRef, EditItemsOwned, ItemEditOwned, KeptClock, OnOwned, ProjectModel, ProjectState, RunId,
    ShowPutsOwned, UserItemOwned,
};
use eventfull_time::{ClockKey, MapSegment, Tick};
use shrink_wrap::prelude::*;

#[cfg(doc)]
use super::IdleClocks;
use super::{ClockNames, derived_name};
use crate::{Refused, StoreError};

impl ClockNames {
    /// The name of the clock that `anchor`, as it is saved, counts. One on items that names no run counts the clock of
    /// the items' run. None as [Self::resolve] gives it.
    pub fn of_anchor(&self, anchor: &AnchorOwned) -> Option<ClockKey> {
        let OnOwned::Items { first, .. } = &anchor.on else {
            return self.resolve(anchor.clock_ref());
        };
        if anchor.run.is_some() {
            return self.resolve(anchor.clock_ref());
        }
        match self.own(first.run, anchor.clock) {
            None if self.runs.unread.contains(&first.run) => None,
            None => self.resolve(anchor.clock_ref()),
            name => name,
        }
    }

    /// `item`, as it is saved, with each clock it names by its name, for a view to compare with the clocks it shows.
    /// [Store::call](crate::Store::call) takes the item so.
    ///
    /// A clock that [Self::resolve] does not find keeps its key and its run, or gets a name that no clock has where it
    /// was saved without one. Compare [clock_ref](AnchorOwned::clock_ref), not the key alone.
    pub fn shown_item(&self, mut item: UserItemOwned) -> UserItemOwned {
        for a in &mut item.anchors {
            let of_items = match &a.on {
                OnOwned::Items { first, .. } if self.runs.unread.contains(&first.run) => Some(first.run),
                _ => None,
            };
            match self.of_anchor(a) {
                Some(name) => (a.clock, a.run) = (name, None),
                None if a.run.is_none() && of_items.is_some() => a.run = of_items,
                None if a.run.is_none() => a.clock = self.stand_in(a.clock),
                None => {}
            }
        }
        if !eventfull_core::is_clip(&item.payload.ty) {
            return item;
        }
        let Ok(mut clip) = ClipOwned::from_ww_bytes_owned(&item.payload.value) else {
            return item;
        };
        let mut changed = false;
        for s in &mut clip.sources {
            let before = s.clock_ref();
            let shown = self.shown(before);
            (s.clock, s.run) = (shown.key, shown.run);
            changed |= shown != before;
        }
        // a clip that does not encode stays as it is saved
        if changed && let Ok(value) = clip.to_ww_bytes_owned() {
            item.payload.value = value;
        }
        item
    }

    /// `clock`, as it is saved, for a view to compare with the clocks it shows: its name with no run. One that
    /// [Self::resolve] does not find keeps its run, or gets a name that no clock has where it was saved without one, so it
    /// is never taken for the clock of its key. [Self::saved] is the other way.
    pub fn shown(&self, clock: ClockRef) -> ClockRef {
        match self.resolve(clock) {
            Some(name) => name.into(),
            None if clock.run.is_none() => self.stand_in(clock.key).into(),
            None => clock,
        }
    }

    /// What a view gets for key `key` saved alone while that means no clock.
    pub(super) fn stand_in(&self, key: ClockKey) -> ClockKey {
        self.unknown.get(&key).copied().unwrap_or(key)
    }

    /// The name here of the clock that went by `clock` in `before`, the names a view had: names change as runs come and go,
    /// and a name kept past that may be another clock's. A clock that is no more gets a name that no clock has.
    pub fn renamed(&self, clock: ClockKey, before: &Self) -> ClockKey {
        if before.is_stale(clock) {
            return clock;
        }
        let was = before.saved(clock);
        if before.unsaved.contains(&clock) {
            // the run and the key mean another clock as saved: this one is what the run defines
            return was.run.and_then(|run| self.own(run, was.key)).unwrap_or(clock);
        }
        let gone = || match was.run {
            None => self.stand_in(was.key),
            run => {
                let mut salt = 0;
                loop {
                    let name = derived_name(was.key, run, salt);
                    if !self.saved.contains_key(&name) {
                        break name;
                    }
                    salt += 1;
                }
            }
        };
        self.resolve(was).unwrap_or_else(gone)
    }

    /// `anchor` with its clock as it is saved: what goes to another process, which has names of its own. One on a clock
    /// that is no more stays as it is.
    pub fn saved_anchor(&self, anchor: AnchorOwned) -> AnchorOwned {
        let mut saved = anchor.clone();
        match self.save_anchor(&mut saved, &[]) {
            Ok(()) => saved,
            Err(_) => anchor,
        }
    }

    /// `item` with each clock it names as it is saved, as [Self::saved_anchor]; the other way of [Self::shown_item].
    ///
    /// # Errors
    ///
    /// [StoreError::Encode] for a clip that does not encode, [Refused::NoClock] for a name whose clock is no more,
    /// [Refused::ClockDefinedAgain] as [Store::call](crate::Store::call) gives it.
    pub fn saved_item(&self, mut item: UserItemOwned) -> Result<UserItemOwned, StoreError> {
        self.save_item(&mut item, None)?;
        Ok(item)
    }

    /// How clock `clock`, a name, is saved in an entry that named the clocks `before`: as there where one of them is it, so
    /// an edit of something else changes nothing. Refused for a name that no clock has any more.
    fn save(&self, clock: ClockKey, before: impl IntoIterator<Item = ClockRef>) -> Result<ClockRef, StoreError> {
        if self.is_stale(clock) {
            return Err(StoreError::Refused(Refused::NoClock { clock: clock.into() }));
        }
        if self.unsaved.contains(&clock) {
            return Err(StoreError::Refused(Refused::ClockDefinedAgain { clock: self.saved(clock) }));
        }
        let same = |r: &ClockRef| r.run.is_some() && self.resolve(*r) == Some(clock);
        let saved = before.into_iter().find(same).unwrap_or_else(|| self.saved(clock));
        match self.idle.get(&saved.key).map(Vec::as_slice) {
            Some([one]) if saved.run.is_none() => Ok(ClockRef { run: Some(one.run), ..saved }),
            // two runs closed here defined the key differently: which of them is meant is not known
            Some([_, ..]) if saved.run.is_none() => Err(StoreError::Refused(Refused::NoClock { clock: saved })),
            _ => Ok(saved),
        }
    }

    /// [Self::resolve] of a clock about to be saved, one that only a run closed here defined among them ([IdleClocks]).
    pub(crate) fn means(&self, clock: ClockRef) -> Option<ClockKey> {
        self.resolve(clock).or_else(|| self.to_keep(clock).map(|c| c.key))
    }

    /// `anchor` with its clock as it is saved. One that the item had among `before`, as saved, stays as it is.
    fn save_anchor(&self, anchor: &mut AnchorOwned, before: &[AnchorOwned]) -> Result<(), StoreError> {
        if anchor.run.is_some() || before.contains(anchor) {
            return Ok(());
        }
        let clock = self.save(anchor.clock, before.iter().map(AnchorOwned::clock_ref))?;
        // what names items goes with their run, whichever other run defines the clock too
        let of_items = match &anchor.on {
            OnOwned::Items { first, .. } => {
                let of_run = |run: &RunId| self.resolve(ClockRef { key: clock.key, run: Some(*run) });
                Some(first.run).filter(|run| of_run(run) == Some(anchor.clock))
            }
            _ => None,
        };
        (anchor.clock, anchor.run) = (clock.key, of_items.or(clock.run));
        Ok(())
    }

    /// `item`, which takes the place of `before`, with each clock it names by key and run.
    fn save_item(&self, item: &mut UserItemOwned, before: Option<&UserItemOwned>) -> Result<(), StoreError> {
        let anchors = before.map_or(&[][..], |b| &b.anchors);
        item.anchors.iter_mut().try_for_each(|a| self.save_anchor(a, anchors))?;
        if !eventfull_core::is_clip(&item.payload.ty) || before.is_some_and(|b| b.payload == item.payload) {
            return Ok(());
        }
        // a clip that does not decode is the project's to refuse
        let Ok(mut clip) = ClipOwned::from_ww_bytes_owned(&item.payload.value) else {
            return Ok(());
        };
        let before = before.and_then(|b| b.clip()?.ok()).map(|c| c.sources).unwrap_or_default();
        let mut changed = false;
        for s in &mut clip.sources {
            if s.run.is_some() || before.contains(s) {
                continue;
            }
            let clock = self.save(s.clock, before.iter().map(|b| b.clock_ref()))?;
            changed |= clock != s.clock_ref();
            (s.clock, s.run) = (clock.key, clock.run);
        }
        if changed {
            item.payload.value = clip.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        }
        Ok(())
    }

    /// The clocks of a manual segment from `from` to `to`, as they are saved. The segments of one pair of clocks are under
    /// one pair of names: `like` picks among those of `state` that mean the clocks, as an older segment may name another
    /// run, or none.
    fn save_pair(
        &self,
        state: &ProjectState,
        (from, to): (ClockRef, ClockRef),
        like: impl Fn(&MapSegment) -> bool,
    ) -> Result<(ClockRef, ClockRef), StoreError> {
        let save = |c: ClockRef| if c.run.is_some() { Ok(c) } else { self.save(c.key, []) };
        let (from, to) = (save(from)?, save(to)?);
        let of = |(from, to): (ClockRef, ClockRef)| Some((self.means(from)?, self.means(to)?));
        let Some(clocks) = of((from, to)) else { return Ok((from, to)) };
        let held: Vec<_> = state.manual_pairs().filter(|pair| of(*pair) == Some(clocks)).collect();
        let liked = held.iter().find(|(from, to)| state.manual_segments(*from, *to).iter().any(&like));
        Ok(liked.or(held.first()).copied().unwrap_or((from, to)))
    }

    /// The clocks that `call`, as it is saved, names by a run and no entry of `model` kept: its own entry keeps them, for
    /// when the run is gone. None for one that is not known here.
    pub(crate) fn clocks_to_keep(&self, call: &CallOwned, model: &ProjectModel) -> Vec<KeptClock> {
        let mut out: Vec<KeptClock> = Vec::new();
        let mut seen = BTreeSet::new();
        for clock in call.clocks_of_runs() {
            let ClockRef { key, run: Some(run) } = clock else { continue };
            let kept = model.state.kept.get(&run).is_some_and(|k| k.clock(key).is_some());
            if kept || !seen.insert((run, key)) {
                continue;
            }
            out.extend(self.to_keep(clock));
        }
        out
    }

    /// What to keep beside `clock`, as it is saved, for a reader that does not have its run: what the clock is. None for one
    /// that names no run or is not known here.
    pub fn to_keep(&self, clock: ClockRef) -> Option<KeptClock> {
        let run = clock.run?;
        let Some((rate, origin)) = self.said(clock) else {
            let idle = self.idle.get(&clock.key)?;
            return idle.iter().find(|c| c.run == run).copied();
        };
        Some(KeptClock::new(run, (clock.key, rate, origin), self.is_by_module(run)))
    }

    /// The name of the clock here that is `kept` by its key, rate and origin, never by the key alone. A recording's clock
    /// is only one that a recording here has too: a module's run chooses what it says of its clocks.
    pub fn alike(&self, kept: &KeptClock) -> Option<ClockKey> {
        let alike = |c: &&super::ClockSaid| (c.rate, c.origin) == (kept.time_rate(), kept.origin);
        let name = self.keys.get(&kept.key)?.clocks.iter().find(alike)?.name;
        (!self.unsaved.contains(&name) && (kept.by_module || self.recorded.contains(&name))).then_some(name)
    }

    /// `call`, about to be made on `model`, with every clock in it as it is saved: a name of this memory never reaches a
    /// file.
    pub(crate) fn save_call(&self, call: &mut CallOwned, model: &ProjectModel) -> Result<(), StoreError> {
        let before = |item: &UserItemOwned| model.state.items.get(&item.id);
        match call {
            CallOwned::PutItem(item) => {
                let before = before(item);
                self.save_item(item, before)?;
            }
            CallOwned::PutItems(p) => p.items.iter_mut().try_for_each(|n| self.save_item(&mut n.item, None))?,
            CallOwned::EditItems(EditItemsOwned { edits: items }) | CallOwned::ShowPuts(ShowPutsOwned { items, .. }) => {
                for edit in items {
                    if let ItemEditOwned::Put(item) = edit {
                        let before = before(item);
                        self.save_item(item, before)?;
                    }
                }
            }
            CallOwned::PutMapSegment(p) => {
                let new = p.segment;
                let lies = |held: &MapSegment| held.a1().is_none_or(|e| new.a0() < e) && new.a1().is_none_or(|e| held.a0() < e);
                let (from, to) = self.save_pair(&model.state, p.clocks(), lies)?;
                (p.from, p.from_run, p.to, p.to_run) = (from.key, from.run, to.key, to.run);
            }
            CallOwned::DropMapSegment(d) => {
                let a0: Tick = d.a0;
                let (from, to) = self.save_pair(&model.state, d.clocks(), |held| held.a0() == a0)?;
                (d.from, d.from_run, d.to, d.to_run) = (from.key, from.run, to.key, to.run);
            }
            // these name the run whose clock they count
            CallOwned::Put(p) => p.range = p.range.map(|r| self.save_span(p.run, r)).transpose()?,
            CallOwned::Pin(p) => p.range = p.range.map(|r| self.save_span(p.run, r)).transpose()?,
            _ => {}
        }
        Ok(())
    }
}

/// Whether `call` may hold a clock, which [ClockNames::save_call] writes as it is saved: no other call needs the names.
pub(super) fn holds_clock(call: &CallOwned) -> bool {
    match call {
        CallOwned::PutItem(_)
        | CallOwned::PutItems(_)
        | CallOwned::EditItems(_)
        | CallOwned::PutMapSegment(_)
        | CallOwned::DropMapSegment(_) => true,
        CallOwned::ShowPuts(s) => !s.items.is_empty(),
        CallOwned::Put(p) => p.range.is_some(),
        CallOwned::Pin(p) => p.range.is_some(),
        _ => false,
    }
}

/// Every place of `item` that names a clock, given to `with` with the run of the items it is on; a clip that does not
/// decode has none.
///
/// # Errors
///
/// [StoreError::Encode] for a clip that does not encode.
pub(super) fn each_clock(item: &mut UserItemOwned, mut with: impl FnMut(ClockRef, Option<RunId>) -> ClockRef) -> Result<(), StoreError> {
    for a in &mut item.anchors {
        let of_items = match &a.on {
            OnOwned::Items { first, .. } => Some(first.run),
            _ => None,
        };
        let c = with(a.clock_ref(), of_items);
        (a.clock, a.run) = (c.key, c.run);
    }
    if let Some(Ok(mut clip)) = item.clip() {
        for s in &mut clip.sources {
            let c = with(s.clock_ref(), None);
            (s.clock, s.run) = (c.key, c.run);
        }
        item.payload.value = clip.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    }
    Ok(())
}
