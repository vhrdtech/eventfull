//! Items of one project taken into another without the runs whose clocks they name.

use eventfull_core::{ClockRef, UserItemOwned};

use super::ClockNames;
use super::save::each_clock;
use crate::StoreError;

/// An item as [ClockNames::taken_item] gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct TakenItem {
    /// The item as this project saves it, for [Store::call](crate::Store::call).
    pub item: UserItemOwned,
    /// The clocks of it that this project does not know, each once: what the item says on them is on no clock here.
    pub unknown: Vec<ClockRef>,
}

impl ClockNames {
    /// `item`, as another project of clocks `from` saves it, for the project of these names. An app that copies items from
    /// project to project calls this for each: a clock is saved with a run that defines it, which this project may not have.
    ///
    /// A clock whose run is here too stays as it is. Any other is saved with a run of this project that defines the same key
    /// at the same rate and origin. Where there is none, it stays on the run of the other project and is listed as
    /// [unknown](TakenItem::unknown): the key alone would mean another clock here, now or with a later recording.
    ///
    /// # Errors
    ///
    /// [StoreError::Encode] for a clip that does not encode.
    pub fn taken_item(&self, mut item: UserItemOwned, from: &Self) -> Result<TakenItem, StoreError> {
        let mut unknown = Vec::new();
        each_clock(&mut item, |clock, of_items| {
            // one that an older build saved on items without a run is the clock of the items' run
            let of_items = of_items.filter(|run| clock.run.is_none() && from.own(*run, clock.key).is_some());
            let clock = ClockRef { run: clock.run.or(of_items), ..clock };
            if clock.run.is_some_and(|run| self.own(run, clock.key).is_some()) {
                return clock;
            }
            let Some((rate, origin)) = from.said(clock) else {
                // a clock that no run defines is the same everywhere; one that was not known there is not known here
                if self.resolve(clock).is_none() && !unknown.contains(&clock) {
                    unknown.push(clock);
                }
                return clock;
            };
            let here = self
                .keys
                .get(&clock.key)
                .and_then(|k| k.clocks.iter().find(|c| (c.rate, c.origin) == (rate, origin)));
            if let Some(here) = here {
                return self.saved(here.name);
            }
            let there = if clock.run.is_some() {
                clock
            } else {
                from.resolve(clock).map_or(clock, |name| from.saved(name))
            };
            if !unknown.contains(&there) {
                unknown.push(there);
            }
            there
        })?;
        Ok(TakenItem { item, unknown })
    }
}
