//! The decoder of a track shown by a host: its answers where they are there, else the plain fields.

use std::hash::BuildHasher as _;
use std::sync::Arc;

use eventfull_show_api::{BatchItemOwned, BatchOwned, Colour, GroupBatchOwned, ITEM_BYTES_MAX, ShownItemOwned};
use eventfull_time::Tick;

use super::{Shared, ShownType, Wanted};
use crate::card::Mark;
use crate::decode::{Cells, Decoder, GroupItems, NumberField, Packet, SummaryRow, Tooltip, TrackDecoder, float};
use crate::events::Severity;
use crate::series::Digits;
use crate::texts::Texts;

/// Summaries of groups kept, the newest ones.
pub const SUMMARY_KEPT_MAX: usize = 32;

/// See the module docs.
pub(super) struct ShownDecoder {
    shared: Arc<Shared>,
    of: Arc<ShownType>,
    /// The type as a part of the keys that answers are kept by.
    type_id: u64,
    /// The lane's: an answer holds texts written to them.
    digits: Digits,
    /// What shows the items otherwise, to the same digits.
    plain: TrackDecoder,
}

/// What there is for an item.
enum Found {
    Shown(Arc<ShownItemOwned>),
    /// The host is asked, or will be.
    Later,
    /// The item keeps its plain fields: it is too large, or the host failed.
    Plain,
}

impl ShownDecoder {
    pub(super) fn new(shared: Arc<Shared>, (of, type_id): (Arc<ShownType>, u64), digits: Digits) -> Self {
        let plain = of.plain.clone().with_digits(digits);
        Self { shared, of, type_id, digits, plain }
    }

    /// The answer for an item. Without one the host is asked, unless it is already.
    fn find(&self, payload: &[u8], flags: u32) -> Found {
        if payload.len() > ITEM_BYTES_MAX {
            return Found::Plain;
        }
        let digits = self.digits.get();
        let key = self.shared.hasher.hash_one((self.type_id, digits, flags, payload));
        {
            let mut kept = self.shared.kept();
            if kept.has_failed() {
                return Found::Plain;
            }
            if let Some(shown) = kept.item(key) {
                return Found::Shown(shown);
            }
            if kept.waits(key) || !kept.has_room(payload.len()) {
                return Found::Later;
            }
            let item = BatchItemOwned { flags, payload: payload.to_vec() };
            kept.want(Wanted { key, of: Arc::clone(&self.of), digits, item });
        }
        self.shared.go_on();
        // a host built in has answered by now
        let mut kept = self.shared.kept();
        match kept.item(key) {
            Some(shown) => Found::Shown(shown),
            None if kept.has_failed() => Found::Plain,
            None => Found::Later,
        }
    }

    fn shown(&self, payload: &[u8], flags: u32) -> Option<Arc<ShownItemOwned>> {
        match self.find(payload, flags) {
            Found::Shown(shown) => Some(shown),
            Found::Later | Found::Plain => None,
        }
    }
}

impl Decoder for ShownDecoder {
    fn at_digits(&self, digits: Digits) -> Option<Arc<dyn Decoder>> {
        Some(Arc::new(Self::new(Arc::clone(&self.shared), (Arc::clone(&self.of), self.type_id), digits)))
    }

    fn ready(&self, payload: &[u8], flags: u32) -> bool {
        !matches!(self.find(payload, flags), Found::Later)
    }

    fn fault(&self) -> Option<Arc<str>> {
        self.shared.kept().fault()
    }

    fn labels(&self, payload: &[u8], flags: u32, _digits: u8, out: &mut Texts) {
        let Some(shown) = self.shown(payload, flags) else {
            return self.plain.labels(payload, flags, out);
        };
        for text in [&shown.label, &shown.short] {
            if !text.is_empty() {
                out.list_str(text);
            }
        }
    }

    fn category(&self, payload: &[u8], flags: u32) -> Option<u8> {
        match self.shown(payload, flags) {
            Some(shown) => shown.colour.and_then(Colour::category),
            None => self.plain.category(payload, flags),
        }
    }

    fn tooltip(&self, payload: &[u8], flags: u32, digits: u8, out: &mut Tooltip) {
        let Some(shown) = self.shown(payload, flags) else {
            return self.plain.tooltip(payload, flags, out);
        };
        let mark = shown.colour.and_then(Colour::category).map_or(Mark::None, Mark::Category);
        out.title(format_args!("{}", shown.label), mark);
        if let Some(value) = &shown.value {
            let row = out.row("value", format_args!("{}", float(value.number, digits)));
            let row = if value.unit.is_empty() { row } else { row.unit(&value.unit) };
            row.key();
        }
        for detail in &shown.details {
            let row = out.row(&detail.name, format_args!("{}", detail.value));
            if !detail.unit.is_empty() {
                row.unit(&detail.unit);
            }
        }
    }

    /// The item's own fields: a table sorts by them, whatever a lane shows.
    fn cells(&self, payload: &[u8], flags: u32, out: &mut Cells) -> bool {
        self.plain.cells(payload, flags, out);
        true
    }

    fn about(&self, name: &str) -> Option<&str> {
        self.plain.about(name)
    }

    fn packet(&self, payload: &[u8], flags: u32, _digits: u8, out: &mut Packet) -> bool {
        self.plain.packet(payload, flags, out);
        if let Some(shown) = self.shown(payload, flags) {
            out.set_name(format_args!("{}", shown.label));
        }
        true
    }

    fn moves(&self) -> bool {
        self.plain.moves()
    }

    fn shown_at(&self, payload: &[u8], flags: u32) -> Option<Tick> {
        self.plain.shown_at(payload, flags)
    }

    fn keyed(&self) -> bool {
        self.shared.kept().has_rows() || self.plain.keyed()
    }

    fn key(&self, payload: &[u8], flags: u32, out: &mut String) -> bool {
        match self.shown(payload, flags) {
            Some(shown) => shown.row.as_ref().inspect(|row| out.push_str(row)).is_some(),
            None => self.plain.key(payload, flags, out),
        }
    }

    /// The short label, which like items share, else the row.
    fn item_kind(&self, payload: &[u8], flags: u32, out: &mut String) -> bool {
        let Some(shown) = self.shown(payload, flags) else {
            return self.plain.item_kind(payload, flags, out);
        };
        let kind = Some(&shown.short).filter(|short| !short.is_empty()).or(shown.row.as_ref());
        kind.inspect(|kind| out.push_str(kind)).is_some()
    }

    fn severity(&self, payload: &[u8], flags: u32) -> Severity {
        match self.shown(payload, flags) {
            Some(shown) => match shown.severity {
                eventfull_show_api::Severity::Error => Severity::Error,
                eventfull_show_api::Severity::Warning => Severity::Warning,
                eventfull_show_api::Severity::Normal | eventfull_show_api::Severity::Unknown(_) => Severity::Normal,
            },
            None => self.plain.severity(payload, flags),
        }
    }

    fn marks_severity(&self) -> bool {
        true
    }

    fn level(&self, payload: &[u8], flags: u32) -> Option<f64> {
        match self.shown(payload, flags) {
            Some(shown) => shown.value.as_ref().map(|value| value.number),
            None => self.plain.level(payload, flags),
        }
    }

    fn numbers(&self, payload: &[u8], flags: u32, out: &mut Vec<NumberField>) {
        out.extend(self.plain.numbers(payload, flags));
    }

    fn number(&self, payload: &[u8], flags: u32, path: &str) -> Option<f64> {
        self.plain.number(payload, flags, path)
    }

    fn summarises(&self) -> bool {
        !self.shared.kept().has_failed()
    }

    fn summary(&self, group: GroupItems, out: &mut Vec<SummaryRow>) -> bool {
        let digits = self.digits.get();
        let key = self.shared.hasher.hash_one((self.type_id, digits, group.count, &group.first));
        let find = |out: &mut Vec<SummaryRow>| {
            let kept = self.shared.kept();
            let found = kept.summary(key);
            if let Some(summary) = &found {
                out.extend(summary.rows.iter().map(|row| SummaryRow {
                    name: row.name.clone(),
                    value: row.value.clone(),
                    unit: row.unit.clone(),
                }));
            }
            found.is_some() || kept.has_failed()
        };
        if find(out) {
            return true;
        }
        let items = group.first.into_iter().map(|(flags, payload)| BatchItemOwned { flags, payload });
        let first = BatchOwned { ty: self.of.ty.clone(), digits, items: items.collect() };
        let batch = GroupBatchOwned { count: group.count, first };
        self.shared.kept().want_summary(key, Arc::clone(&self.of), batch);
        self.shared.go_on();
        find(out)
    }
}
