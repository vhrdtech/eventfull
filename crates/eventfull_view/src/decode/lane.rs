//! A track's decoder over its reads: labels for an event lane's `look`, colour categories and tooltips by ordinal.

use std::ops::Range;

use eventfull_store::{EventReads, StoreError};

use super::TrackDecoder;
use super::tooltip::Tooltip;
use crate::texts::Texts;

/// Items a group's tooltip lists; the rest are counted.
pub const TOOLTIP_ITEMS_MAX: usize = 16;

/// A track's [TrackDecoder] over its [EventReads], reading each payload in place by ordinal.
pub struct LaneDecoder<'r, 'a> {
    decoder: &'r TrackDecoder,
    reads: &'r EventReads<'a>,
}

impl<'r, 'a> LaneDecoder<'r, 'a> {
    /// `decoder` over the items of `reads`.
    pub fn new(decoder: &'r TrackDecoder, reads: &'r EventReads<'a>) -> Self {
        Self { decoder, reads }
    }

    /// Lists the labels of item `ordinal` into `out`, longest first: the shape of
    /// [EventLaneInput::look](crate::events::EventLaneInput::look). An item no chunk has, or one that fails to read,
    /// gets no label.
    pub fn look(&self, ordinal: u64, flags: u32, out: &mut Texts) {
        // a failed read leaves the item unlabelled; the lane's reads report the damage
        let _unlabelled = self.reads.with_payload(ordinal, |p| self.decoder.labels(p, flags, out));
    }

    /// The colour category of item `ordinal` (TL-40); None when the decoder gives none or no chunk has the item.
    pub fn category(&self, ordinal: u64) -> Result<Option<u8>, StoreError> {
        let Some(t) = self.reads.times(ordinal)? else {
            return Ok(None);
        };
        Ok(self.reads.with_payload(ordinal, |p| self.decoder.category(p, t.flags))?.flatten())
    }

    /// Fills `out` with the tooltip of the items `ordinals`, a lone item's or a group's: the first
    /// [TOOLTIP_ITEMS_MAX] items each with its lines, the rest counted ([Tooltip::more]). Items no chunk has are
    /// left out.
    pub fn tooltip(&self, ordinals: Range<u64>, out: &mut Tooltip) -> Result<(), StoreError> {
        out.clear();
        let listed = ordinals.start..ordinals.end.min(ordinals.start.saturating_add(TOOLTIP_ITEMS_MAX as u64));
        for ordinal in listed.clone() {
            let Some(t) = self.reads.times(ordinal)? else {
                continue;
            };
            out.item(ordinal);
            self.reads.with_payload(ordinal, |p| self.decoder.tooltip(p, t.flags, out))?;
        }
        out.set_more(ordinals.end.saturating_sub(listed.end));
        Ok(())
    }
}
