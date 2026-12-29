//! Puts withheld, and the call that shows and hides them with the items and paths that go with them (CORE-259).
//!
//! A withheld put is kept beside the shown ones ([ProjectState::withheld](crate::ProjectState::withheld)), so whoever asks
//! what is shown never meets one.

use std::collections::BTreeSet;
use std::vec::Vec;

use crate::entry::{CallOwned, EntryRef, FactRef, ItemEditOwned, SHOW_PUTS_MAX, ShowPutsOwned};
use crate::ids::RunId;
use crate::model::{Applied, ProjectModel, facts_of};
use crate::project::{Limit, Missing, PutsRefusal, Refusal, UserRefusal};
use crate::slots::PutHold;

/// The refusal of a call for a put it names.
fn refused(why: PutsRefusal) -> Refusal {
    Refusal::User(UserRefusal::Puts(why))
}

impl CallOwned {
    /// The edits of user items this call makes in order, each new item with the id of its place among them; none for
    /// another call.
    pub fn item_edits(&self) -> &[ItemEditOwned] {
        match self {
            Self::EditItems(e) => &e.edits,
            Self::ShowPuts(s) => &s.items,
            _ => &[],
        }
    }

    /// Whether the call records a withheld put, or shows or hides puts: a reader before them would show what is not shown.
    pub(crate) fn is_of_withheld(&self) -> bool {
        match self {
            Self::Put(p) => p.withheld,
            Self::ShowPuts(_) => true,
            _ => false,
        }
    }
}

impl ProjectModel {
    /// Whether an entry ever showed run `run`: by a put that was not withheld, or by a [ShowPuts](crate::ShowPuts) that
    /// names a put of it. Whether that entry is still in force does not matter: an undone import needs its runs for the redo.
    ///
    /// A closed run of an import for which this is false is what one that was cut off left behind.
    pub fn was_ever_shown(&self, run: RunId) -> bool {
        self.made.range(facts_of(run)).any(|(at, _)| !self.prepared.contains(at))
    }

    /// Why put `at` is held back; none for one that is not.
    pub(crate) fn hold_of(&self, at: FactRef) -> Option<PutHold> {
        if self.prepared.contains(&at) {
            Some(PutHold::Prepared)
        } else {
            self.state.withheld.contains_key(&at).then_some(PutHold::Hidden)
        }
    }

    /// Puts shown and hidden, items and paths changed by the entry at `at`, all or none. The same with `show` and `hide`
    /// swapped and the paths put back undoes it, then the inverses of the item edits, the last edit's first.
    pub(crate) fn show_puts(&mut self, at: EntryRef, s: &ShowPutsOwned) -> Applied {
        self.check_puts(s)?;
        // the puts are checked and moving them can't fail, so they go last: nothing of them is ever taken back here
        let items = self.edit_items(at, &s.items)?;
        let paths = match self.edit_paths(&s.paths) {
            Ok(undo) => undo,
            Err(r) => {
                self.roll_back(at, &items);
                return Err(r);
            }
        };
        for put in &s.hide {
            let state = self.state.puts.remove(put).expect("a put to hide was checked to be shown");
            self.state.withheld.insert(*put, state);
        }
        for put in &s.show {
            let state = self.state.withheld.remove(put).expect("a put to show was checked to be withheld");
            self.state.puts.insert(*put, state);
            self.prepared.remove(put);
        }
        let mut undo = Vec::with_capacity(items.len() + 1);
        if !(s.show.is_empty() && s.hide.is_empty() && paths.is_empty()) {
            undo.push(CallOwned::ShowPuts(ShowPutsOwned {
                show: s.hide.clone(),
                hide: s.show.clone(),
                items: Vec::new(),
                paths,
            }));
        }
        undo.extend(items);
        Ok(undo)
    }

    /// Refused for a put `s` can't show or hide.
    fn check_puts(&self, s: &ShowPutsOwned) -> Result<(), Refusal> {
        if s.show.len() > SHOW_PUTS_MAX || s.hide.len() > SHOW_PUTS_MAX {
            return Err(Refusal::User(UserRefusal::OverLimit(Limit::ShowPuts)));
        }
        let mut seen = BTreeSet::new();
        if let Some(&put) = s.hide.iter().chain(&s.show).find(|put| !seen.insert(**put)) {
            return Err(refused(PutsRefusal::Twice { put }));
        }
        let made = |put: FactRef| {
            let known = self.made.contains_key(&put);
            known.then_some(()).ok_or_else(|| Refusal::Missing(self.missing_entry(EntryRef::Fact(put))))
        };
        for &put in &s.hide {
            made(put)?;
            if !self.state.puts.contains_key(&put) {
                return Err(refused(PutsRefusal::NotShown { put }));
            }
        }
        for &put in &s.show {
            made(put)?;
            let state = self.state.withheld.get(&put).ok_or(refused(PutsRefusal::NotWithheld { put }))?;
            if self.state.runs.get(&put.run).is_some_and(|r| r.hidden) {
                return Err(Refusal::Hidden { run: put.run });
            }
            if let Some(project) = state.from.filter(|p| !self.needs(*p)) {
                return Err(Refusal::Missing(Missing::Reference(project)));
            }
        }
        Ok(())
    }
}
