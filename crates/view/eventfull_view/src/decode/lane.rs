//! A track's decoder over its reads: labels for an event lane's `look`, colour categories and tooltips by ordinal.

use std::cell::RefCell;
use std::ops::Range;

use eventfull_show_api::{BATCH_BYTES_MAX, ITEMS_MAX};
use eventfull_store::StoreError;
use eventfull_time::Tick;

use crate::events::{EventLayers, Keyed, Severity};

use super::LayerDecoders;
use super::group::{GROUP_BYTES_MAX, GROUP_ITEMS_MAX, Group, GroupItems};
use super::looks::{ItemLooks, Look};
use super::tooltip::Tooltip;
use crate::texts::Texts;

/// Items a group's tooltip lists; the rest are counted.
pub const TOOLTIP_ITEMS_MAX: usize = 16;

/// Items before an item that [LaneDecoder::tooltip] looks through for the last one of its kind.
pub const LAST_OF_KIND_ITEMS_MAX: u64 = 4096;

/// Payload bytes it reads for that, past which it stops: a few seconds of video.
pub const LAST_OF_KIND_BYTES_MAX: usize = 4 << 20;

/// A track's decoders over its [EventReads](eventfull_store::EventReads), or its layers', reading payloads in place.
///
/// Each payload is read by the lane's ordinal over layers ([EventLayers]). Each layer's items decode by its run's
/// decoder where [LayerDecoders] gives one per layer (TL-90).
///
/// With [ItemLooks] it reads each sealed item's payload once for its labels, category and shown place, and keeps them
/// for the lane's next layouts (`decode/looks.rs`).
pub struct LaneDecoder<'r, 'a> {
    decoders: LayerDecoders<'r>,
    reads: EventLayers<'r, 'a>,
    looks: Option<&'r RefCell<ItemLooks>>,
}

impl<'r, 'a> LaneDecoder<'r, 'a> {
    /// `decoders` over the items of `reads`: one run's reads, or a track's layers. One
    /// [TrackDecoder](super::TrackDecoder) decodes every layer's items; a slice of them, a decoder per layer.
    pub fn new(decoders: impl Into<LayerDecoders<'r>>, reads: impl Into<EventLayers<'r, 'a>>) -> Self {
        Self { decoders: decoders.into(), reads: reads.into(), looks: None }
    }

    /// The decoder keeping its items' looks in `looks`, the lane's from one layout to the next: emptied by its owner
    /// when a layer's run changes.
    #[must_use]
    pub fn with_looks(mut self, looks: &'r RefCell<ItemLooks>) -> Self {
        self.looks = Some(looks);
        self
    }

    /// What `f` makes of the look of item `ordinal`, kept or read now; None for an item without a kept place
    /// (open, or no looks), one whose decoder still waits for an answer, or one that fails to read.
    fn kept_look<R>(&self, ordinal: u64, flags: Option<u32>, f: impl FnOnce(Look, &Texts) -> R) -> Option<R> {
        let looks = self.looks?;
        let key = self.reads.sealed_at(ordinal)?;
        let mut looks = looks.borrow_mut();
        let (look, texts) = looks.get_or_fill(key, |texts| {
            let flags = match flags {
                Some(f) => f,
                None => self.reads.times(ordinal).ok()??.flags,
            };
            self.reads
                .with_layer_payload(ordinal, |layer, p| {
                    let d = self.decoders.of(layer);
                    if !d.ready(p, flags) {
                        return None;
                    }
                    d.labels(p, flags, texts);
                    Some((d.category(p, flags), d.shown_at(p, flags)))
                })
                .ok()?
                .flatten()
        })?;
        Some(f(look, texts))
    }

    /// Lists the labels of item `ordinal` into `out`, longest first: the shape of
    /// [EventLaneInput::look](crate::events::EventLaneInput::look). An item no chunk has, or one that fails to read,
    /// gets no label.
    pub fn look(&self, ordinal: u64, flags: u32, out: &mut Texts) {
        let kept = self.kept_look(ordinal, Some(flags), |look, texts| {
            for s in texts.list(look.labels) {
                out.list_str(s);
            }
        });
        if kept.is_none() {
            // a failed read leaves the item unlabelled; the lane's reads report the damage
            let _unlabelled = self.reads.with_layer_payload(ordinal, |layer, p| self.decoders.of(layer).labels(p, flags, out));
        }
    }

    /// The colour category of item `ordinal` (TL-40); None when the decoder gives none or no chunk has the item.
    pub fn category(&self, ordinal: u64) -> Result<Option<u8>, StoreError> {
        if let Some(c) = self.kept_look(ordinal, None, |look, _| look.category) {
            return Ok(c);
        }
        let Some(t) = self.reads.times(ordinal)? else {
            return Ok(None);
        };
        Ok(self
            .reads
            .with_layer_payload(ordinal, |layer, p| self.decoders.of(layer).category(p, t.flags))?
            .flatten())
    }

    /// How bad item `ordinal` is by its payload, where its decoder has a lane draw that
    /// ([Decoder::marks_severity](super::Decoder::marks_severity)); normal where it does not, or the item does not read.
    pub fn severity(&self, ordinal: u64) -> Severity {
        let Ok(Some(t)) = self.reads.times(ordinal) else {
            return Severity::Normal;
        };
        let read = self.reads.with_layer_payload(ordinal, |layer, p| {
            let d = self.decoders.of(layer);
            if d.marks_severity() {
                d.severity(p, t.flags)
            } else {
                Severity::Normal
            }
        });
        read.ok().flatten().unwrap_or(Severity::Normal)
    }

    /// Whether an item may show elsewhere than its start ([Decoder::moves](super::Decoder::moves)).
    pub fn moves(&self) -> bool {
        self.decoders.moves()
    }

    /// Where item `ordinal` shows when that is not its start: the shape of
    /// [EventLaneInput::shown_at](crate::events::EventLaneInput::shown_at). None for an item no chunk has, one that
    /// fails to read, or one its decoder draws at its start.
    pub fn shown_at(&self, ordinal: u64) -> Option<Tick> {
        if let Some(at) = self.kept_look(ordinal, None, |look, _| look.shown_at) {
            return at;
        }
        let flags = self.reads.times(ordinal).ok().flatten()?.flags;
        self.reads
            .with_layer_payload(ordinal, |layer, p| self.decoders.of(layer).shown_at(p, flags))
            .ok()
            .flatten()
            .flatten()
    }

    /// Whether its items carry keys ([Decoder::keyed](super::Decoder::keyed)): a lane's rows go by key (TL-199).
    pub fn keyed(&self) -> bool {
        self.decoders.keyed()
    }

    /// Writes the key of item `ordinal`, its flags `flags`, into `out`, cleared: the shape of
    /// [KeyOf](crate::events::KeyOf). [Keyed::No] for an item without one, or one no chunk has. [Keyed::Later] while the
    /// decoder waits for an answer; it is asked for the items after it too, which a walk comes to next.
    ///
    /// # Errors
    ///
    /// The store failed to read the item.
    pub fn key(&self, ordinal: u64, flags: u32, out: &mut String) -> Result<Keyed, StoreError> {
        out.clear();
        let keyed = self.reads.with_layer_payload(ordinal, |layer, p| {
            let d = self.decoders.of(layer);
            if d.ready(p, flags) {
                Keyed::from(d.key(p, flags, out))
            } else {
                Keyed::Later
            }
        })?;
        if keyed == Some(Keyed::Later) {
            self.ask_ahead(ordinal.saturating_add(1))?;
        }
        Ok(keyed.unwrap_or(Keyed::No))
    }

    /// Has the decoder ask for the lane's first item: it tells whether its items name rows, also where the lane draws none
    /// of them alone.
    pub fn ask_first(&self) {
        let Some(ordinal) = self.reads.first_ordinal() else { return };
        let Ok(Some(t)) = self.reads.times(ordinal) else { return };
        // an item that does not read is shown as such by the lane
        let _ready = self.reads.with_layer_payload(ordinal, |layer, p| self.decoders.of(layer).ready(p, t.flags));
    }

    /// Has the decoder ask for the items from `ordinal` on, as many as one batch holds.
    fn ask_ahead(&self, ordinal: u64) -> Result<(), StoreError> {
        for next in (ordinal..self.reads.end_ordinal()).take(ITEMS_MAX) {
            let Some(t) = self.reads.times(next)? else { continue };
            self.reads.with_layer_payload(next, |layer, p| self.decoders.of(layer).ready(p, t.flags))?;
        }
        Ok(())
    }

    /// Fills `out` with the tooltip of the items `ordinals`, a lone item's or a group's: those [listed_near] item
    /// `near`, each with its lines, the rest counted ([Tooltip::more]). Items no chunk has are left out. A lone item
    /// has the last one of its kind too ([TooltipItem::last](super::TooltipItem::last)).
    pub fn tooltip(&self, ordinals: Range<u64>, near: u64, out: &mut Tooltip) -> Result<(), StoreError> {
        out.clear();
        let listed = listed_near(&ordinals, near);
        for ordinal in listed.clone() {
            let Some(t) = self.reads.times(ordinal)? else {
                continue;
            };
            out.item(ordinal);
            self.reads
                .with_layer_payload(ordinal, |layer, p| self.decoders.of(layer).tooltip(p, t.flags, out))?;
        }
        out.set_more((ordinals.end - ordinals.start).saturating_sub(listed.end - listed.start));
        if ordinals.end - ordinals.start == 1
            && let Some((kind, at)) = self.last_of_kind(ordinals.start)?
        {
            out.set_last(&kind, at);
        }
        Ok(())
    }

    /// The kind of item `ordinal` and where the last item of that kind before it shows, none that shows after it: a
    /// picture stored before the ones it is predicted from is no last one. None for an item without a kind, and where
    /// [LAST_OF_KIND_ITEMS_MAX] items or [LAST_OF_KIND_BYTES_MAX] bytes back hold none.
    fn last_of_kind(&self, ordinal: u64) -> Result<Option<(String, Tick)>, StoreError> {
        let (mut kind, mut other) = (String::new(), String::new());
        if self.item_kind(ordinal, &mut kind)?.is_none_or(|(named, _)| !named) {
            return Ok(None);
        }
        let Some(shown) = self.shows(ordinal)? else { return Ok(None) };
        let first = self.reads.first_ordinal().unwrap_or(ordinal);
        let mut bytes_left = LAST_OF_KIND_BYTES_MAX;
        for o in (first.max(ordinal.saturating_sub(LAST_OF_KIND_ITEMS_MAX))..ordinal).rev() {
            let Some((named, bytes)) = self.item_kind(o, &mut other)? else {
                continue;
            };
            if named
                && other == kind
                && let Some(at) = self.shows(o)?.filter(|&at| at <= shown)
            {
                return Ok(Some((kind, at)));
            }
            bytes_left = bytes_left.saturating_sub(bytes);
            if bytes_left == 0 {
                break;
            }
        }
        Ok(None)
    }

    /// Writes the kind of item `ordinal` into `out`, cleared: whether it has one, and its payload's bytes. None for an
    /// item no chunk has.
    fn item_kind(&self, ordinal: u64, out: &mut String) -> Result<Option<(bool, usize)>, StoreError> {
        out.clear();
        let Some(t) = self.reads.times(ordinal)? else { return Ok(None) };
        self.reads
            .with_layer_payload(ordinal, |layer, p| (self.decoders.of(layer).item_kind(p, t.flags, out), p.len()))
    }

    /// Fills `out` with what the items `ordinals` are in all (TL-55): their count, span and rate from the stored
    /// summaries, their kinds, gaps and levels from the first [GROUP_ITEMS_MAX] of them or [GROUP_BYTES_MAX] bytes
    /// ([Group::complete]).
    pub fn group(&self, ordinals: &Range<u64>, out: &mut Group) {
        out.begin(ordinals.end.saturating_sub(ordinals.start));
        // a summary that does not read leaves the time and the rate out; the lane's reads report the damage
        if let Ok(Some(s)) = self.reads.node(ordinals) {
            out.summed(&s);
        }
        let (moves, mut bytes_left) = (self.moves(), GROUP_BYTES_MAX);
        for o in ordinals.start..ordinals.end.min(ordinals.start.saturating_add(GROUP_ITEMS_MAX)) {
            // an item that does not read is one not counted
            let Ok(Some(t)) = self.reads.times(o) else { continue };
            let at = if moves { self.shown_at(o) } else { None };
            let read = self.reads.with_layer_payload(o, |layer, p| {
                let d = self.decoders.of(layer);
                out.waits |= !d.ready(p, t.flags);
                let named = d.item_kind(p, t.flags, out.kind_buffer());
                out.count(named, (d.severity(p, t.flags), d.category(p, t.flags)));
                if let Some(level) = d.level(p, t.flags) {
                    out.level(o, level);
                }
                p.len()
            });
            let Ok(Some(bytes)) = read else { continue };
            out.placed(at.map_or(t.start, |at| at.0), t.end.saturating_sub(t.start));
            bytes_left = bytes_left.saturating_sub(bytes);
            if bytes_left == 0 {
                break;
            }
        }
        out.finish(moves);
        let mut tip = Tooltip::default();
        for level in out.levels.iter_mut().flatten() {
            // a level whose item does not read again has no text: its row is left out
            let Ok(Some(t)) = self.reads.times(level.ordinal) else { continue };
            tip.clear();
            tip.item(level.ordinal);
            let written = self
                .reads
                .with_layer_payload(level.ordinal, |layer, p| self.decoders.of(layer).tooltip(p, t.flags, &mut tip));
            if let (Ok(Some(())), Some(key)) = (written, tip.items().next().and_then(|i| i.quick().key)) {
                level.value.push_str(key.value);
                level.unit.push_str(key.unit);
            }
        }
    }

    /// Adds to `out`, filled by [Self::group] of the same `ordinals`, what the decoder says of the items together (TL-375):
    /// from the first of them, as many as one batch holds. Items of several layers are summed up by the first one's decoder.
    pub fn summary(&self, ordinals: &Range<u64>, out: &mut Group) {
        out.summary.clear();
        let decoder = self.reads.with_layer_payload(ordinals.start, |layer, _| self.decoders.of(layer));
        let Ok(Some(decoder)) = decoder else { return };
        if !decoder.summarises() {
            return;
        }
        let count = ordinals.end.saturating_sub(ordinals.start);
        let (mut group, mut bytes) = (GroupItems { count, first: Vec::new() }, 0_usize);
        for o in ordinals.clone().take(ITEMS_MAX) {
            // an item that does not read is left out, as it is of the kinds
            let Ok(Some(t)) = self.reads.times(o) else { continue };
            let Ok(Some(payload)) = self.reads.with_layer_payload(o, |_, p| p.to_vec()) else {
                continue;
            };
            bytes = bytes.saturating_add(payload.len());
            if bytes > BATCH_BYTES_MAX {
                break;
            }
            group.first.push((t.flags, payload));
        }
        out.waits |= !decoder.summary(group, &mut out.summary);
    }

    /// Where item `ordinal` shows: its own place, else its start.
    fn shows(&self, ordinal: u64) -> Result<Option<Tick>, StoreError> {
        let moved = if self.moves() { self.shown_at(ordinal) } else { None };
        Ok(match moved {
            Some(at) => Some(at),
            None => self.reads.start(ordinal)?.map(Tick),
        })
    }
}

/// Which of a group's items `ordinals` a tooltip lists: [TOOLTIP_ITEMS_MAX] at most, item `near` in their middle, or
/// as near to it as the group's ends let it be (TL-219).
pub fn listed_near(ordinals: &Range<u64>, near: u64) -> Range<u64> {
    let max = TOOLTIP_ITEMS_MAX as u64;
    let last_start = ordinals.end.saturating_sub(max).max(ordinals.start);
    let start = near.saturating_sub(max / 2).clamp(ordinals.start, last_start);
    start..ordinals.end.min(start.saturating_add(max)).max(start)
}
