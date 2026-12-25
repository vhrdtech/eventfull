//! The runs' describe items the project's mux holds for later pieces (CORE-205).
//!
//! A cut puts them again in each piece that carries a track of their run, so a piece reads alone and a project that
//! drops its oldest pieces keeps the record of a run ended in them. The mux holds
//! [HELD_ITEMS_MAX](ww_tape_mux::HELD_ITEMS_MAX) items, and a project kept open ends any number of runs: the items of
//! ended runs stay held only while there is room, those ended first let go for a new one. The mux refuses an item only
//! when the runs being written fill it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use eventfull_core::RunId;
use eventfull_time::Clock;
use ww_tape::{ClockNum, ItemHash, OwnerId, TypedItem};
use ww_tape_mux::{CallError, ItemCarry, MuxError, TapeMux};

use crate::error::StoreError;
use crate::sink::RunTapes;

/// The clocks of a run that the mux holds and the maps between them, written or not: a clock is written with the first
/// track that leads to it, which may be one of a later session.
#[derive(Debug, Clone, Default)]
pub(super) struct HeldClocks {
    pub clocks: BTreeMap<ClockNum, Clock>,
    /// From which clock to which
    pub maps: BTreeSet<(ClockNum, ClockNum)>,
}

impl HeldClocks {
    /// The clocks that the definitions of tracks on the clocks `on` are written with: those, and all that maps lead to
    /// from there.
    pub(super) fn written_with(&self, on: impl IntoIterator<Item = ClockNum>) -> BTreeSet<ClockNum> {
        let mut written: BTreeSet<ClockNum> = on.into_iter().collect();
        let mut more = true;
        while more {
            more = false;
            for (from, to) in &self.maps {
                more |= written.contains(from) && written.insert(*to);
            }
        }
        written
    }
}

/// Which of the items the mux holds a run being written needs. Runs with equal items share one in the mux.
#[derive(Default)]
pub(super) struct HeldItems {
    /// The clocks of ended runs that hold one no track of theirs leads to: the mux writes it with a track of a later
    /// session
    clocks: BTreeMap<RunId, HeldClocks>,
    /// How many runs being written hold each item
    live: BTreeMap<ItemHash, usize>,
    /// Items of ended runs only, those ended first at the front
    ended: VecDeque<ItemHash>,
}

impl HeldItems {
    /// Put `item` for the run being written that is `owner`, letting go of ended runs' items while the mux has no
    /// room for it.
    pub(super) fn put(&mut self, mux: &TapeMux<RunTapes>, item: &TypedItem<'_>, owner: OwnerId) -> Result<ItemHash, StoreError> {
        loop {
            let full = match mux.put_item(item, ItemCarry::Owner(owner)) {
                Ok(hash) => {
                    self.ended.retain(|h| *h != hash);
                    *self.live.entry(hash).or_default() += 1;
                    return Ok(hash);
                }
                Err(e @ MuxError::Call(CallError::HeldItems { .. })) => e,
                Err(e) => return Err(StoreError::Mux(e)),
            };
            let Some(oldest) = self.ended.pop_front() else {
                return Err(StoreError::Mux(full));
            };
            mux.release_item(oldest).map_err(StoreError::Mux)?;
        }
    }

    /// A run being written replaced its item `hash`: later pieces don't get it, unless another run being written
    /// holds it.
    pub(super) fn replaced(&mut self, mux: &TapeMux<RunTapes>, hash: ItemHash) -> Result<(), StoreError> {
        if self.let_go(hash) {
            mux.release_item(hash).map_err(StoreError::Mux)?;
        }
        Ok(())
    }

    /// A run that held `items` is written no more: the mux holds them until it needs their room.
    pub(super) fn run_ended(&mut self, items: impl Iterator<Item = ItemHash>) {
        for hash in items {
            if self.let_go(hash) {
                self.ended.push_back(hash);
            }
        }
    }

    /// Run `run` ended, `clocks` its clocks that the mux holds when some of them are not in the file.
    pub(super) fn clocks_ended(&mut self, run: RunId, clocks: Option<HeldClocks>) {
        match clocks {
            Some(clocks) => _ = self.clocks.insert(run, clocks),
            None => _ = self.clocks.remove(&run),
        }
    }

    /// The clocks of run `run`, taken again, that the mux holds from a session before when some were not in the file.
    pub(super) fn clocks_of(&self, run: RunId) -> HeldClocks {
        self.clocks.get(&run).cloned().unwrap_or_default()
    }

    /// The project's mux was made anew and holds no item and no unwritten clock of a run ended before.
    pub(super) fn mux_renewed(&mut self) {
        self.clocks.clear();
        self.ended.clear();
    }

    /// One run being written less holds `hash`; whether none does now.
    fn let_go(&mut self, hash: ItemHash) -> bool {
        let Some(runs) = self.live.get_mut(&hash) else { return false };
        *runs -= 1;
        let last = *runs == 0;
        if last {
            self.live.remove(&hash);
        }
        last
    }
}
