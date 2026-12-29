//! How long the calls that undo a call may get, known before it is applied: a writer refuses an entry too long for its
//! file while nothing is changed yet.

use std::collections::BTreeMap;

use shrink_wrap::prelude::*;

use crate::entry::{CallOwned, DeleteItem, EntryRef, FactRef, ItemEditOwned};
use crate::model::ProjectModel;

/// Bytes of a call that undoes another, or of one change of it, beside the lists and texts it holds: its tag, lengths, ids
/// and ticks.
const FIXED_BYTES: usize = 160;
/// Bytes of one item or path among those a call undoes, beside its value and name: its tag, its lengths and an item's id.
const LISTED_BYTES: usize = 48;
/// Bytes of a track in a list.
const TRACK_BYTES: usize = 16;
/// Bytes of a put in a list.
const FACT_BYTES: usize = 40;
/// Bytes of a stretch of a cut.
const STRETCH_BYTES: usize = 96;

/// The bytes `value` takes in an entry.
fn encoded<T: SerializeShrinkWrapOwned>(value: &T) -> Result<usize, shrink_wrap::Error> {
    Ok(value.to_ww_bytes_owned()?.len())
}

impl ProjectModel {
    /// The most bytes the calls that undo `call` take in its entry, were it applied now
    /// ([Entry::inverse](crate::Entry::inverse)). Nothing is changed, and a call the model would refuse has a number too.
    pub fn undo_bytes_max(&self, call: &CallOwned) -> Result<usize, shrink_wrap::Error> {
        let Some(of) = call.of() else { return self.edit_undo_bytes(call) };
        // a keep joined to its cut is undone by the keep; the other calls name no entry
        let joined = self.keep_joined(of).map_or(0, |k| k.stretches.len().saturating_mul(STRETCH_BYTES));
        self.taking_back(of)
            .iter()
            .try_fold(joined, |sum: usize, c| Ok(sum.saturating_add(self.edit_undo_bytes(c)?)))
    }

    /// [Self::undo_bytes_max] of a call that takes no entry back.
    fn edit_undo_bytes(&self, call: &CallOwned) -> Result<usize, shrink_wrap::Error> {
        let s = &self.state;
        let tracks = |t: &Option<Vec<_>>| t.as_ref().map_or(0, |t| t.len().saturating_mul(TRACK_BYTES));
        let beside = match call {
            CallOwned::Put(p) => p.tracks.len().saturating_mul(TRACK_BYTES),
            CallOwned::Withdraw(w) => {
                let over = s.puts.get(&w.put).or_else(|| s.withheld.get(&w.put)).map_or(0, |p| p.over.len());
                w.tracks.len().saturating_mul(TRACK_BYTES).saturating_add(over.saturating_mul(FACT_BYTES))
            }
            CallOwned::Cut(c) => c.stretches.len().saturating_mul(STRETCH_BYTES),
            CallOwned::Keep(k) => self.cut_again_bytes(k.of, k.stretches.iter().map(|s| s.track)),
            CallOwned::Relink(l) => s.files.get(&l.file).map_or(0, |a| a.path.len()),
            CallOwned::Detach(d) => s.files.get(&d.file).map(encoded).transpose()?.unwrap_or(0),
            CallOwned::SetMirror(m) => m.path.len().saturating_add(s.mirrors.get(&m.path).map_or(0, tracks)),
            CallOwned::EndMirror(m) => m.path.len().saturating_add(s.mirrors.get(&m.path).map_or(0, tracks)),
            CallOwned::Reference(r) => self.reference_bytes(r.project)?,
            CallOwned::Dereference(d) => self.reference_bytes(d.project)?,
            CallOwned::PutItem(item) => self.item_bytes(item.id)?,
            CallOwned::DeleteItem(DeleteItem { id }) => self.tree_bytes(*id)?,
            // deletes of new items
            CallOwned::PutItems(p) => p.items.len().saturating_mul(LISTED_BYTES),
            CallOwned::EditItems(e) => self.item_edits_bytes(&e.edits)?,
            CallOwned::EditPaths(_) => self.path_edits_bytes(call)?,
            CallOwned::ShowPuts(p) => {
                let puts = p.show.len().saturating_add(p.hide.len()).saturating_mul(FACT_BYTES);
                puts.saturating_add(self.item_edits_bytes(&p.items)?).saturating_add(self.path_edits_bytes(call)?)
            }
            _ => 0,
        };
        Ok(beside.saturating_add(FIXED_BYTES))
    }

    /// What cuts away again what a keep of `tracks` takes out of cut `of`: each stretch of a track in as many pieces as the
    /// keeps before leave of it.
    fn cut_again_bytes(&self, of: FactRef, tracks: impl Iterator<Item = crate::TrackId>) -> usize {
        let Some(cut) = self.state.cuts.get(&of) else { return 0 };
        let mut pieces: BTreeMap<crate::TrackId, usize> = BTreeMap::new();
        for kept in cut.keeps.iter().flatten() {
            *pieces.entry(kept.track).or_insert(1) += 1;
        }
        let mut stretches: BTreeMap<crate::TrackId, usize> = BTreeMap::new();
        for s in &cut.stretches {
            *stretches.entry(s.track).or_insert(0) += 1;
        }
        let of_track = |t| {
            let count = stretches.get(&t).copied().unwrap_or(0);
            count.saturating_mul(pieces.get(&t).copied().unwrap_or(1))
        };
        tracks.map(of_track).fold(0, usize::saturating_add).saturating_mul(STRETCH_BYTES)
    }

    fn reference_bytes(&self, project: crate::ProjectId) -> Result<usize, shrink_wrap::Error> {
        self.state.references.get(&project).map_or(Ok(0), |r| encoded(&r.call(project)))
    }

    /// User item `id` as it is now, in a call that puts it back.
    fn item_bytes(&self, id: EntryRef) -> Result<usize, shrink_wrap::Error> {
        let item = self.state.items.get(&id).map(encoded).transpose()?;
        Ok(item.unwrap_or(0).saturating_add(LISTED_BYTES))
    }

    /// User item `id` and its children, which a delete takes along.
    fn tree_bytes(&self, id: EntryRef) -> Result<usize, shrink_wrap::Error> {
        let own = self.item_bytes(id)?;
        self.children(id).try_fold(own, |sum, child| Ok(sum.saturating_add(self.item_bytes(child)?)))
    }

    /// What undoes the edits of paths `call` makes: each puts back the value there now.
    fn path_edits_bytes(&self, call: &CallOwned) -> Result<usize, shrink_wrap::Error> {
        let mut sum = 0usize;
        for path in call.path_edits().iter().filter_map(|e| e.path()) {
            let value = self.state.paths.get(path).map(encoded).transpose()?.unwrap_or(0);
            sum = sum.saturating_add(path.len()).saturating_add(value).saturating_add(LISTED_BYTES);
        }
        Ok(sum)
    }

    /// What undoes `edits`: each puts back the item as the edit before it left it, each delete the children too.
    fn item_edits_bytes(&self, edits: &[ItemEditOwned]) -> Result<usize, shrink_wrap::Error> {
        // the items and the children the call itself put so far: a later edit of it puts those back
        let mut put: BTreeMap<EntryRef, usize> = BTreeMap::new();
        let mut children: BTreeMap<EntryRef, usize> = BTreeMap::new();
        let mut sum = 0usize;
        for edit in edits {
            let undone = match edit {
                ItemEditOwned::Put(item) => {
                    let bytes = encoded(item)?.saturating_add(LISTED_BYTES);
                    if let Some(parent) = item.parent {
                        let of_parent = children.entry(parent).or_insert(0);
                        *of_parent = of_parent.saturating_add(bytes);
                    }
                    match put.insert(item.id, bytes) {
                        Some(before) => before,
                        None => self.item_bytes(item.id)?,
                    }
                }
                ItemEditOwned::Delete(DeleteItem { id }) => {
                    let made = put.get(id).copied().unwrap_or(0).saturating_add(children.get(id).copied().unwrap_or(0));
                    self.tree_bytes(*id)?.saturating_add(made)
                }
                ItemEditOwned::Unknown(_) => 0,
            };
            sum = sum.saturating_add(undone);
        }
        Ok(sum)
    }
}
