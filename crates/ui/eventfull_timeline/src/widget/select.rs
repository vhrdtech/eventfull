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
use eventfull_time::{Tick, TickSpan};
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

    /// A click at `tick` on the lane `hit` names selects as the table in this module says; `before` is the cursor before
    /// the click, where a Shift-click without a range starts one.
    pub(super) fn select_click(
        &mut self,
        ui: &Ui,
        view: &mut ViewState,
        (a, hit): (&Arrangement, &Hit),
        (tick, before): (Tick, Option<Tick>),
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
            None if mods.shift => current.extended_to(tick, before.unwrap_or(tick), s.tracks().iter().map(|l| tracks.track_of(*l).track)),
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

    /// The selection after a click on the items `under` names, Shift or Ctrl held as `(shift, add)`.
    fn items_click(&mut self, (shift, add): (bool, bool), current: &Selection, under: &HoverAsk) -> Selection {
        let Some(run) = self.shown.tracks.get(under.track).map(|f| f.run) else {
            return current.clone();
        };
        let track = under.track.track;
        let item = |ordinal| ItemRef { run, track, ordinal };
        let clicked = under.ordinals.clone().map(item);
        let first = item(under.ordinals.start);
        if add {
            self.anchor_item = Some(first);
            let all = clicked.clone().all(|i| current.items().binary_search(&i).is_ok());
            if !all {
                return current.with_items(clicked);
            }
            let mut out = current.clone();
            out.retain(|i| !(i.run == run && i.track == track && under.ordinals.contains(&i.ordinal)));
            return out;
        }
        if shift {
            let anchor = *self.anchor_item.get_or_insert(first);
            let reach = (anchor.run == run && anchor.track == track)
                .then(|| anchor.ordinal.min(under.ordinals.start)..(anchor.ordinal + 1).max(under.ordinals.end))
                .filter(|r| usize::try_from(r.end - r.start).is_ok_and(|n| n <= SELECTION_ITEMS_MAX));
            return current.with_items(reach.unwrap_or(under.ordinals.clone()).map(item));
        }
        self.anchor_item = Some(first);
        Selection::new(clicked, None)
    }
}
