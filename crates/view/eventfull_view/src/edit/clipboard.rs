//! Copy, cut and paste of user items (TL-167): clips, markers, labels, drawings and comments, each with its children.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{ClockKey, ClockRef, EntryRef, OnOwned, Place, TickSpan, Ticks, UserItemOwned};
use eventfull_store::{ClockNames, StoreError};
use eventfull_time::Tick;

use super::ShownItem;
use crate::{IntentError, ItemChange};

/// User items copied as they were read, parents before their children: what a paste puts again.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Clipboard {
    items: Vec<UserItemOwned>,
}

impl Clipboard {
    /// Items `ids` of `items`, each with its children and theirs; an id not among `items` is left out.
    pub fn of(items: &[ShownItem], ids: &[EntryRef]) -> Self {
        let mut taken: BTreeSet<EntryRef> = BTreeSet::new();
        let mut out = Vec::new();
        let mut next: Vec<EntryRef> = ids.to_vec();
        // a level a round: parents come before their children
        while !next.is_empty() {
            let level: BTreeSet<EntryRef> = next.drain(..).filter(|id| !taken.contains(id)).collect();
            for shown in items.iter().filter(|s| level.contains(&s.item.id)) {
                taken.insert(shown.item.id);
                out.push(shown.item.clone());
            }
            next.extend(
                items
                    .iter()
                    .filter(|s| s.item.parent.is_some_and(|p| level.contains(&p)) && !taken.contains(&s.item.id))
                    .map(|s| s.item.id),
            );
        }
        Self { items: out }
    }

    /// `item` alone, its children left out: what an Alt-drag copies.
    pub(crate) fn one(item: UserItemOwned) -> Self {
        Self { items: vec![item] }
    }

    /// The items copied from a project of clocks `from`, for a paste into another of clocks `here`, and the clocks of them
    /// that it does not know ([ClockNames::taken_item]). An item holds its clocks by names of the project it was read in,
    /// which mean nothing in another.
    ///
    /// # Errors
    ///
    /// As [ClockNames::saved_item].
    pub fn taken(&self, from: &ClockNames, here: &ClockNames) -> Result<(Self, Vec<ClockRef>), StoreError> {
        let (mut items, mut unknown) = (Vec::with_capacity(self.items.len()), Vec::new());
        for item in &self.items {
            let taken = here.taken_item(from.saved_item(item.clone())?, from)?;
            items.push(here.shown_item(taken.item));
            for clock in taken.unknown {
                if !unknown.contains(&clock) {
                    unknown.push(clock);
                }
            }
        }
        Ok((Self { items }, unknown))
    }

    /// The items copied, parents first.
    pub fn items(&self) -> &[UserItemOwned] {
        &self.items
    }

    /// Whether nothing is copied.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The span from the first to the last tick of the copied items' places; none when none is placed.
    ///
    /// # Errors
    ///
    /// [IntentError::Clocks] for places on several clocks.
    pub fn extent(&self) -> Result<Option<(ClockKey, TickSpan)>, IntentError> {
        let mut out: Option<(ClockRef, TickSpan)> = None;
        for a in self.items.iter().flat_map(|i| &i.anchors) {
            let span = match a.place {
                Place::At(t) => TickSpan::new(t, t),
                Place::Span(s) => Some(s),
                Place::Unknown(_) => None,
            };
            let Some(span) = span else { continue };
            out = match out {
                None => Some((a.clock_ref(), span)),
                Some((clock, _)) if clock != a.clock_ref() => return Err(IntentError::Clocks),
                Some((clock, hull)) => Some((clock, hull.hull(span))),
            };
        }
        Ok(out.map(|(clock, span)| (clock.key, span)))
    }

    /// The changes that put a copy of every item `by` ticks later, on the same tracks: new items, a child following
    /// its parent's copy. An item on exact derived items lands on their track, as a move takes it.
    ///
    /// # Errors
    ///
    /// [IntentError::NothingCopied] for an empty clipboard, [IntentError::Clocks] for places on several clocks,
    /// [IntentError::OutOfRange] for a place past the clock's range or of a newer version, [IntentError::TooMany] for
    /// more items than one entry changes.
    pub fn copies(&self, by: Ticks) -> Result<Vec<ItemChange>, IntentError> {
        if self.items.is_empty() {
            return Err(IntentError::NothingCopied);
        }
        self.extent()?;
        if self.items.len() > eventfull_core::EDIT_ITEMS_MAX {
            return Err(IntentError::TooMany);
        }
        let mut ids = BTreeMap::new();
        for (k, item) in self.items.iter().enumerate() {
            ids.insert(item.id, ItemChange::placeholder(u64::try_from(k).ok().ok_or(IntentError::TooMany)?));
        }
        let mut out = Vec::with_capacity(self.items.len());
        for item in &self.items {
            let mut copy = shifted(item, by)?;
            copy.id = *ids.get(&item.id).ok_or(IntentError::TooMany)?;
            copy.parent = item.parent.map(|p| ids.get(&p).copied().unwrap_or(p));
            out.push(ItemChange::New(copy));
        }
        Ok(out)
    }

    /// The changes that paste the copied items with their first tick at `at`, on the same tracks: see
    /// [Clipboard::copies].
    ///
    /// # Errors
    ///
    /// As [Clipboard::copies]; [IntentError::NoAnchor] for items placed nowhere.
    pub fn paste_at(&self, at: Tick) -> Result<Vec<ItemChange>, IntentError> {
        if self.items.is_empty() {
            return Err(IntentError::NothingCopied);
        }
        let (_, extent) = self.extent()?.ok_or(IntentError::NoAnchor)?;
        let by = at.checked_since(extent.start()).ok_or(IntentError::OutOfRange)?;
        self.copies(by)
    }
}

/// The changes that delete items `ids` of `items` with their children: each item whose parent is not among them, as a
/// deleted item takes its children along.
pub fn deletes(items: &[ShownItem], ids: &[EntryRef]) -> Vec<ItemChange> {
    let all: BTreeSet<EntryRef> = Clipboard::of(items, ids).items.iter().map(|i| i.id).collect();
    items
        .iter()
        .filter(|s| all.contains(&s.item.id) && s.item.parent.is_none_or(|p| !all.contains(&p)))
        .map(|s| ItemChange::Delete { read_at: s.version, item: s.item.clone() })
        .collect()
}

/// `item` with every place `by` later; an anchor on exact derived items moved off them onto their track.
fn shifted(item: &UserItemOwned, by: Ticks) -> Result<UserItemOwned, IntentError> {
    let mut out = item.clone();
    let later = |t: Tick| t.checked_add(by).ok_or(IntentError::OutOfRange);
    for a in &mut out.anchors {
        a.place = match a.place {
            Place::At(t) => Place::At(later(t)?),
            Place::Span(s) => Place::Span(TickSpan::new(later(s.start())?, later(s.end())?).ok_or(IntentError::OutOfRange)?),
            Place::Unknown(_) => return Err(IntentError::OutOfRange),
        };
        if by != Ticks(0)
            && let OnOwned::Items { first, .. } = a.on
        {
            a.on = OnOwned::Track(first.track);
        }
    }
    Ok(out)
}
