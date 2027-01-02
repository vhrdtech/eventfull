//! Clicks on a lane select its items, and the selection turns from items into a range and back (IX-2).
//!
//! | Click | On a mark or a packet row | On a lane between marks |
//! |---|---|---|
//! | Plain | selects its items, alone | lets go of the selection |
//! | Shift | adds the items from the last one clicked on its track to these | moves the near end of the range there, adding the lane |
//! | Ctrl (Cmd on a Mac) | adds its items, or takes them out when all were selected | nothing |
//!
//! A mark of more than [SELECTION_ITEMS_MAX] items selects its span on its track instead.

use egui::Ui;
use eventfull_core::ItemRef;
use eventfull_time::{Moment, TickSpan};
use eventfull_view::arrange::{Arrangement, Hit};
use eventfull_view::{SELECTION_ITEMS_MAX, Selection, SelectionError, ViewState};

use super::Timeline;
use super::convert::{ConvertAsk, ConvertTo};
use super::hovered::HoverAsk;
use crate::lane::layout::LaneBody;

impl Timeline {
    /// Turns the view's selected items into one range over their tracks, once the layout has read their spans: a later
    /// frame's [TimelineResponse::converted](super::TimelineResponse::converted) says how it went.
    pub fn selection_to_range(&mut self, view: &ViewState) {
        self.request.convert = Some(ConvertAsk { from: view.selection().clone(), to: ConvertTo::Range });
    }

    /// Turns the view's selected range into the items starting in it on the tracks it covers, at most
    /// [SELECTION_ITEMS_MAX], once the layout has read them: a later frame's
    /// [TimelineResponse::converted](super::TimelineResponse::converted) says how it went.
    pub fn selection_to_items(&mut self, view: &ViewState) {
        self.request.convert = Some(ConvertAsk { from: view.selection().clone(), to: ConvertTo::Items });
    }

    /// The conversion the layout finished, made the view's selection while that is still the one it began from.
    pub(super) fn take_converted(&mut self, view: &mut ViewState) -> Option<Result<(), SelectionError>> {
        let ask = self.request.convert.as_ref()?;
        let done = self.shown.converted.as_ref().filter(|d| d.ask == *ask)?;
        let result = if *view.selection() == ask.from {
            done.result.clone().map(|s| view.select(s))
        } else {
            // the selection changed meanwhile: the answer is about one no longer shown
            Ok(())
        };
        self.request.convert = None;
        Some(result)
    }

    /// A click at `at` on the lane `hit` names selects as the table in this module says; `before` is the cursor before
    /// the click, where a Shift-click without a range starts one.
    pub(super) fn select_click(
        &mut self,
        ui: &Ui,
        view: &mut ViewState,
        (a, hit): (&Arrangement, &Hit),
        (at, before): (Moment, Option<Moment>),
    ) {
        let Hit::Lane { slot, .. } = *hit else { return };
        let Some(s) = a.slots.get(slot) else { return };
        let mods = ui.input(|i| i.modifiers);
        let current = view.selection();
        let tracks = &self.shown.tracks;
        let next = match self.under(a, hit) {
            Some(under) => match self.mark_span(&under) {
                Some(span) if mods.shift => current.extended_to(span.end(), span.start(), [under.track.track]),
                Some(span) => Selection::range_on(span, [under.track.track]),
                None => self.items_click((mods.shift, mods.command), current, &under),
            },
            None if mods.shift => {
                current.extended_to_moment(at, before.unwrap_or(at), s.tracks().iter().map(|l| tracks.track_of(*l).track))
            }
            None if mods.command => return,
            None => {
                self.anchor_item = None;
                Selection::default()
            }
        };
        if *view.selection() != next {
            view.select(next);
        }
    }

    /// The span of the mark `under` names when it holds more items than a selection does.
    fn mark_span(&self, under: &HoverAsk) -> Option<TickSpan> {
        let n = under.ordinals.end - under.ordinals.start;
        if usize::try_from(n).is_ok_and(|n| n <= SELECTION_ITEMS_MAX) {
            return None;
        }
        let Some(LaneBody::Events(lane)) = self.shown.lanes.get(&under.track) else {
            return None;
        };
        let m = lane.marks.iter().find(|m| m.ordinals == under.ordinals)?;
        TickSpan::new(m.start, m.end.max(m.start))
    }

    /// Whether the mark `under` names shows one late item that may be any of its ordinals: the times around it are on another
    /// PC still.
    fn is_unplaced(&self, under: &HoverAsk) -> bool {
        let lane = self.shown.lanes.get(&under.track).and_then(crate::lane::refine::events_of);
        let mark = lane.and_then(|lane| lane.marks.iter().find(|m| m.ordinals == under.ordinals));
        under.lone().is_none() && mark.is_some_and(|m| m.count == 1)
    }

    /// The selection after a click on the items `under` names, Shift or Ctrl held as `(shift, add)`: each by the run that
    /// holds it.
    fn items_click(&mut self, (shift, add): (bool, bool), current: &Selection, under: &HoverAsk) -> Selection {
        let by = (&self.request, &*self.shown.tracks);
        let lane = under.track;
        let (clicked, first) = if self.is_unplaced(under) {
            let late = self.list_layout.unplaced(&self.store, by, (lane, &under.ordinals));
            (late.into_iter().collect(), late)
        } else {
            let first = self.list_layout.named_at(&self.store, by, (lane, under.ordinals.start));
            (self.list_layout.named(&self.store, by, (lane, &under.ordinals)), first)
        };
        let Some(first) = first else {
            return current.clone();
        };
        if add {
            self.anchor_item = Some(first);
            let all = clicked.iter().all(|i| current.items().binary_search(i).is_ok());
            if !all {
                return current.with_items(clicked);
            }
            let gone: std::collections::BTreeSet<ItemRef> = clicked.into_iter().collect();
            let mut out = current.clone();
            out.retain(|i| !gone.contains(i));
            return out;
        }
        if shift {
            let anchor = *self.anchor_item.get_or_insert(first);
            let reach = self
                .list_layout
                .ordinal_of(&self.store, by, lane, &anchor)
                .map(|o| o.min(under.ordinals.start)..(o + 1).max(under.ordinals.end))
                .filter(|r| usize::try_from(r.end - r.start).is_ok_and(|n| n <= SELECTION_ITEMS_MAX));
            let items = match reach {
                Some(r) => self.list_layout.named(&self.store, by, (lane, &r)),
                None => clicked,
            };
            return current.with_items(items);
        }
        self.anchor_item = Some(first);
        Selection::new(clicked, None)
    }
}
