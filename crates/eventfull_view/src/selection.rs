//! What a view has selected: items and a range on the reference clock (IX-2).

use std::sync::Arc;

use eventfull_core::ItemRef;
use eventfull_time::TickSpan;

/// Selected items and a selected range on the reference clock.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selection {
    /// Shared, so views and the context copy a selection without copying its items.
    items: Arc<[ItemRef]>,
    range: Option<TickSpan>,
}

impl Selection {
    /// A selection of `items`, kept sorted and unique, and `range`.
    pub fn new(items: impl IntoIterator<Item = ItemRef>, range: Option<TickSpan>) -> Self {
        let mut items: Vec<ItemRef> = items.into_iter().collect();
        items.sort_unstable();
        items.dedup();
        Self { items: items.into(), range }
    }

    /// One item.
    pub fn item(item: ItemRef) -> Self {
        Self { items: Arc::new([item]), range: None }
    }

    /// A range alone.
    pub fn range_only(range: TickSpan) -> Self {
        Self { items: Arc::new([]), range: Some(range) }
    }

    /// The selected items, sorted.
    pub fn items(&self) -> &[ItemRef] {
        &self.items
    }

    /// The selected range.
    pub fn range(&self) -> Option<TickSpan> {
        self.range
    }

    /// Keeps the items `keep` accepts; the range stays. True when an item went.
    ///
    /// The host calls it (through [ViewState::retain_items] or [ViewContext::retain_items]) after the store dropped
    /// items from memory, so no selection names an item that is gone.
    pub fn retain(&mut self, mut keep: impl FnMut(&ItemRef) -> bool) -> bool {
        if self.items.iter().all(&mut keep) {
            return false;
        }
        let kept: Vec<ItemRef> = self.items.iter().copied().filter(&mut keep).collect();
        self.items = kept.into();
        true
    }

    /// Whether nothing is selected.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.range.is_none()
    }
}
