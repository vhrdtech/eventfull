//! The items of joined reads one by one, either way: the run's own and the late ones, by start.

use std::ops::Range;

use super::index::{LateItem, LateIter};
use super::{JoinedReads, times_of};
use crate::error::StoreError;
use crate::read::events::ItemsIter;
use crate::read::{EventItem, ItemTimes, TimesIter};

/// An item as either walk gives it.
pub trait Walked: Sized {
    /// The late item `i` at place `place`.
    #[doc(hidden)]
    fn late(reads: &JoinedReads<'_>, place: u64, i: LateItem) -> Result<Self, StoreError>;
    #[doc(hidden)]
    fn start(&self) -> i64;
    #[doc(hidden)]
    fn ordinal(&mut self) -> &mut u64;
}

impl Walked for ItemTimes {
    fn late(_: &JoinedReads<'_>, place: u64, i: LateItem) -> Result<Self, StoreError> {
        Ok(times_of(place, &i))
    }

    fn start(&self) -> i64 {
        self.start
    }

    fn ordinal(&mut self) -> &mut u64 {
        &mut self.ordinal
    }
}

impl Walked for EventItem {
    fn late(reads: &JoinedReads<'_>, place: u64, i: LateItem) -> Result<Self, StoreError> {
        let late = reads.late.as_ref().expect("a late item is of the late items");
        late.item(place, i)
    }

    fn start(&self) -> i64 {
        self.start
    }

    fn ordinal(&mut self) -> &mut u64 {
        &mut self.ordinal
    }
}

/// The times of joined items in order, see [JoinedReads::iter_times].
pub type JoinedTimes<'r, 'a> = Merged<'r, 'a, TimesIter<'r, 'a>, ItemTimes>;
/// Joined items with their payloads in order, see [JoinedReads::iter_items].
pub type JoinedItems<'r, 'a> = Merged<'r, 'a, ItemsIter<'r, 'a>, EventItem>;

/// The items of a walk over a run with the late ones in place.
pub struct Merged<'r, 'a, I, T> {
    reads: &'r JoinedReads<'a>,
    own: I,
    /// None when the range holds no late item
    late: Option<Late<T>>,
    /// Late items before the front
    before: u64,
    /// An item did not read: the walk ends there, as the run's own does
    is_over: bool,
}

/// The late half of a walk, and the items of the run looked at for it.
struct Late<T> {
    items: LateIter,
    /// Late items before the back
    past: u64,
    front: Option<T>,
    back: Option<T>,
    /// The run's first ordinal from the back on
    after: Option<u64>,
}

impl<'r, 'a, I, T: Walked> Merged<'r, 'a, I, T>
where
    I: DoubleEndedIterator<Item = Result<T, StoreError>>,
{
    pub(super) fn new(reads: &'r JoinedReads<'a>, own: I, late: Range<usize>) -> Self {
        let before = late.start as u64;
        let items = reads.joins().filter(|_| !late.is_empty()).map(|l| l.items.iter(late.clone()));
        let late = items.map(|items| Late {
            items,
            past: late.end as u64,
            front: None,
            back: None,
            after: None,
        });
        Self { reads, own, late, before, is_over: false }
    }

    /// Item `t` of the run with `before` late items before it.
    fn own_item(mut t: T, before: u64) -> T {
        *t.ordinal() += before;
        t
    }

    /// `item`, the last one when it does not read.
    fn given(&mut self, item: Result<T, StoreError>) -> Result<T, StoreError> {
        self.is_over = item.is_err();
        item
    }
}

impl<I, T: Walked> Iterator for Merged<'_, '_, I, T>
where
    I: DoubleEndedIterator<Item = Result<T, StoreError>>,
{
    type Item = Result<T, StoreError>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.is_over {
            return None;
        }
        let Some(late) = &mut self.late else {
            return Some(self.own.next()?.map(|t| Self::own_item(t, self.before)));
        };
        if late.front.is_none() {
            late.front = match self.own.next() {
                Some(Ok(t)) => Some(t),
                Some(Err(e)) => {
                    self.is_over = true;
                    return Some(Err(e));
                }
                None => late.back.take(),
            };
        }
        let next = late.items.peek_front();
        match (&mut late.front, next) {
            (Some(own), Some(l)) if l.start < own.start() => {
                let place = *own.ordinal() + self.before;
                Some(self.give_first(place, l))
            }
            (Some(_), _) => late.front.take().map(|t| Ok(Self::own_item(t, self.before))),
            (None, Some(l)) => {
                let place = match late.after {
                    Some(o) => Ok(o),
                    None => self.reads.own_after(l.start),
                };
                match place {
                    Ok(o) => Some(self.give_first(o + self.before, l)),
                    Err(e) => Some(self.given(Err(e))),
                }
            }
            (None, None) => None,
        }
    }
}

impl<I, T: Walked> Merged<'_, '_, I, T>
where
    I: DoubleEndedIterator<Item = Result<T, StoreError>>,
{
    fn give_first(&mut self, place: u64, l: LateItem) -> Result<T, StoreError> {
        if let Some(late) = &mut self.late {
            late.items.next();
        }
        self.before += 1;
        let item = T::late(self.reads, place, l);
        self.given(item)
    }
}

impl<I, T: Walked> DoubleEndedIterator for Merged<'_, '_, I, T>
where
    I: DoubleEndedIterator<Item = Result<T, StoreError>>,
{
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.is_over {
            return None;
        }
        let Some(late) = &mut self.late else {
            return Some(self.own.next_back()?.map(|t| Self::own_item(t, self.before)));
        };
        if late.back.is_none() {
            late.back = match self.own.next_back() {
                Some(Ok(t)) => Some(t),
                Some(Err(e)) => {
                    self.is_over = true;
                    return Some(Err(e));
                }
                None => late.front.take(),
            };
        }
        let next = late.items.peek_back();
        match (&mut late.back, next) {
            // of equal starts the late one comes last
            (own, Some(l)) if own.as_ref().is_none_or(|o| o.start() <= l.start) => {
                let after = match late.after {
                    Some(o) => o,
                    None => match self.reads.own_after(l.start) {
                        Ok(o) => o,
                        Err(e) => return Some(self.given(Err(e))),
                    },
                };
                late.after = Some(after);
                late.items.next_back();
                late.past -= 1;
                let item = T::late(self.reads, after + late.past, l);
                Some(self.given(item))
            }
            (Some(own), _) => {
                late.after = Some(*own.ordinal());
                let past = late.past;
                late.back.take().map(|t| Ok(Self::own_item(t, past)))
            }
            (None, _) => None,
        }
    }
}
