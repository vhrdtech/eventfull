//! The inspector card of a selected row (frame v02): its header, its fields in full, and the payload's bit layout as
//! WireWeaver draws it, fields coloured over the bits and bytes in hex under them; a payload without bit ranges, or
//! too long for the diagram, in hex lines of 16 bytes with their offsets.
//!
//! The card lies under its row, over the rows below it (S9: time stays proportional), or over the row when there is
//! no room under it. Its parts are laid out along and across the lane, as the rows are.

use crate::events::EventLayers;
use eventfull_time::Rounding;

use super::text::{self, HexLine};
use super::{PacketLaneInput, ROW_PX};
use crate::decode::{Direction, Packet, TrackDecoder};
use crate::events::EventLaneError;
use crate::texts::{Text, Texts};

/// Between the row and its card, along, in points.
pub const CARD_GAP_PX: f64 = 4.0;
/// The card's inset from the column's sides, in points.
pub const CARD_INSET_PX: f64 = 8.0;
/// Inside the card's edges, in points.
pub const CARD_PAD_PX: f64 = 10.0;
/// The header's line along, in points.
pub const HEADER_PX: f64 = 28.0;
/// One field's line along, in points.
pub const FIELD_LINE_PX: f64 = 17.0;
/// One row of the bit diagram along: field names, the cells, the bytes under them, in points.
pub const BIT_ROW_PX: f64 = 46.0;
/// A bit's cell along, in points.
pub const CELL_ALONG_PX: f64 = 14.0;
/// A bit's cell across at most, in points.
pub const CELL_MAX_PX: f64 = 12.0;
/// The diagram's bits a row in a card wider than [WIDE_CARD_PX]; half as many in a narrower one.
pub const BITS_WIDE: usize = 64;
/// A card at least this wide takes [BITS_WIDE] bits a row, in points.
pub const WIDE_CARD_PX: f64 = 560.0;
/// Bytes the bit diagram draws at most; a longer payload is shown in hex lines.
pub const DIAGRAM_BYTES_MAX: usize = 16;
/// Bytes a hex line shows.
pub const HEX_LINE_BYTES: usize = 16;
/// Hex lines a card shows; the rest of the payload is counted.
pub const HEX_LINES_MAX: usize = 16;
/// One hex line along, in points.
pub const HEX_LINE_PX: f64 = 18.0;
/// Room for a hex line's offset across, in points.
pub const OFFSET_PX: f64 = 36.0;
/// Between the columns of the field table across, in points.
pub const COLUMN_GAP_PX: f64 = 12.0;
/// A field's colour swatch across, in points.
pub const SWATCH_PX: f64 = 6.0;

/// One field of the card's table, its texts at the card's [Card::columns].
#[derive(Debug, Clone, PartialEq)]
pub struct CardField {
    /// The middle of its line along.
    pub line: f64,
    /// Its colour, by its place among the fields with bits; None for a field without bits.
    pub colour: Option<u8>,
    /// Its name.
    pub name: Text,
    /// Its value.
    pub value: Text,
    /// Its unit.
    pub unit: Text,
    /// Its bits, `0–7`.
    pub bits: Text,
    /// Its raw value and scale.
    pub raw: Text,
}

/// One bit of the diagram: a cell, coloured by the field over it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BitCell {
    /// Along, from and to.
    pub along: (f64, f64),
    /// Across, from and to.
    pub across: (f64, f64),
    /// The colour of the field it belongs to; None for a bit no field takes.
    pub colour: Option<u8>,
    /// Its value.
    pub one: bool,
}

/// A text placed in the card: its line's middle along and where it starts across.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Placed {
    /// The middle of its line along.
    pub line: f64,
    /// Where it starts across.
    pub across: f64,
    /// The text.
    pub text: Text,
    /// Its colour, by field; None for ink.
    pub colour: Option<u8>,
}

/// The inspector card of a selected row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Card {
    /// The item it shows.
    pub ordinal: u64,
    /// Where it lies along, from and to.
    pub along: (f64, f64),
    /// Where it lies across, from and to.
    pub across: (f64, f64),
    /// Its header: id, name, length, direction, exact time, on the first line.
    pub header: Placed,
    /// Where the field table's columns start across: name, value, unit, bits, raw; a swatch before the name.
    pub columns: [f64; 5],
    /// The middle of the field table's head line along; None without fields.
    pub table_line: Option<f64>,
    /// The fields, one a line.
    pub fields: Vec<CardField>,
    /// The bit diagram's cells.
    pub cells: Vec<BitCell>,
    /// Where each byte of the diagram starts: a rule across its first bit, from and to along, at the across given.
    pub byte_rules: Vec<(f64, (f64, f64))>,
    /// The diagram's texts: field names over their bits, each byte's hex under it, each cell's bit.
    pub labels: Vec<Placed>,
    /// The bits' values, a text each, centred in their cells ([Self::cells], same order).
    pub bit_texts: Vec<Text>,
    /// The payload as hex lines: offset, then bytes.
    pub hex: Vec<(Placed, Placed)>,
    /// What the card leaves out: fields past the decoder's limit, bytes past the hex lines; empty for nothing.
    pub more: Option<Placed>,
}

impl Card {
    pub(super) fn clear(&mut self) {
        self.fields.clear();
        self.cells.clear();
        self.byte_rules.clear();
        self.labels.clear();
        self.bit_texts.clear();
        self.hex.clear();
        self.more = None;
        self.table_line = None;
    }
}

/// Lays out into `card` the card of item `ordinal`, whose row's first and last lines are at `lines`, in a lane `len`
/// long; false when the item does not read.
pub(super) fn layout(
    reads: EventLayers<'_, '_>,
    decoder: &TrackDecoder,
    (input, len): (&PacketLaneInput<'_>, f64),
    (ordinal, (first, last)): (u64, (f64, f64)),
    (texts, packet, card): (&mut Texts, &mut Packet, &mut Card),
) -> Result<bool, EventLaneError> {
    card.clear();
    card.ordinal = ordinal;
    let Some(t) = reads.times(ordinal)? else { return Ok(false) };
    let w = input.width;
    let across = (CARD_INSET_PX, (input.across_px - CARD_INSET_PX).max(CARD_INSET_PX + 1.0));
    card.across = across;
    let x0 = across.0 + CARD_PAD_PX;
    let inner = across.1 - across.0 - 2.0 * CARD_PAD_PX;
    let at = input.clock.display(eventfull_time::Tick(t.start), Rounding::NearestEven);
    let read = reads.with_payload(ordinal, |p| {
        decoder.packet(p, t.flags, packet);
        let data = packet.data(p);
        let mut y = HEADER_PX;
        // header, from the card's top
        let len_b = packet.len().map_or(data.len(), |n| usize::try_from(n).unwrap_or(usize::MAX));
        let dir = match packet.direction() {
            Some(Direction::Tx) => " \u{b7} tx",
            Some(Direction::Rx) => " \u{b7} rx",
            None => "",
        };
        let head = texts.push_fmt(format_args!(
            "{}{}{}{}{} \u{b7} {len_b} B{dir} \u{b7} {}",
            packet.id(),
            if packet.id().is_empty() { "" } else { " " },
            packet.name(),
            if packet.note().is_empty() { "" } else { " " },
            packet.note(),
            Shown(at.as_ref())
        ));
        card.header = Placed {
            line: HEADER_PX / 2.0 + 2.0,
            across: x0,
            text: text::fit(texts, head, inner, w),
            colour: None,
        };
        y = table(card, packet, (x0, y), (texts, w));
        let with_bits = packet.fields().any(|f| f.bits.is_some());
        if with_bits && !data.is_empty() && data.len() <= DIAGRAM_BYTES_MAX {
            y = diagram(card, (packet, data), (x0, inner, y + 22.0), texts);
        } else if !data.is_empty() {
            y = hex(card, data, (x0, inner, y + 6.0), (texts, w));
        }
        y + CARD_PAD_PX
    })?;
    let Some(height) = read else { return Ok(false) };
    // under the row, over the rows below; over the row when there is no room under it
    let below = last + ROW_PX / 2.0 + CARD_GAP_PX;
    let above = first - ROW_PX / 2.0 - CARD_GAP_PX - height;
    let top = if below + height > len && above >= 0.0 { above } else { below };
    card.along = (top, top + height);
    shift(card, top);
    Ok(true)
}

/// The field table of `packet` from `y` along: a head line, then a line a field, then what was not kept; answers
/// where it ends along.
fn table(card: &mut Card, packet: &Packet, (x0, mut y): (f64, f64), (texts, w): (&mut Texts, &dyn Fn(&str) -> f64)) -> f64 {
    // the field table: a head line, then one line a field
    let fields = packet.fields().len();
    if fields > 0 {
        let names = ["field", "value", "unit", "bits", "raw \u{b7} scale"];
        let mut widths = names.map(w);
        let mut colour = 0u8;
        for f in packet.fields() {
            let bits = texts.push_fmt(format_args!("{}", Bits(f.bits.clone())));
            let row = CardField {
                line: 0.0,
                colour: f.bits.as_ref().map(|_| {
                    colour = colour.wrapping_add(1);
                    colour - 1
                }),
                name: texts.push(f.name),
                value: texts.push(f.value),
                unit: texts.push(f.unit),
                bits,
                raw: texts.push(f.raw),
            };
            for (k, t) in [row.name, row.value, row.unit, row.bits, row.raw].into_iter().enumerate() {
                if let Some(m) = widths.get_mut(k) {
                    *m = m.max(w(texts.get(t)));
                }
            }
            card.fields.push(row);
        }
        let mut cx = x0 + SWATCH_PX + 4.0;
        for (k, c) in card.columns.iter_mut().enumerate() {
            *c = cx;
            cx += widths.get(k).copied().unwrap_or(0.0) + COLUMN_GAP_PX;
        }
        card.table_line = Some(y + FIELD_LINE_PX / 2.0);
        for f in &mut card.fields {
            y += FIELD_LINE_PX;
            f.line = y + FIELD_LINE_PX / 2.0;
        }
        y += FIELD_LINE_PX;
    }
    if packet.fields_dropped() > 0 {
        let more = texts.push_fmt(format_args!("+{} fields not kept", packet.fields_dropped()));
        card.more = Some(Placed {
            line: y + FIELD_LINE_PX / 2.0,
            across: x0,
            text: more,
            colour: None,
        });
        y += FIELD_LINE_PX;
    }
    y
}

/// Moves every along of `card`, laid out from its top at 0, to start at `top`.
fn shift(card: &mut Card, top: f64) {
    card.header.line += top;
    if let Some(l) = &mut card.table_line {
        *l += top;
    }
    for f in &mut card.fields {
        f.line += top;
    }
    for c in &mut card.cells {
        c.along = (c.along.0 + top, c.along.1 + top);
    }
    for (_, a) in &mut card.byte_rules {
        *a = (a.0 + top, a.1 + top);
    }
    for l in &mut card.labels {
        l.line += top;
    }
    for (o, b) in &mut card.hex {
        o.line += top;
        b.line += top;
    }
    if let Some(m) = &mut card.more {
        m.line += top;
    }
}

/// The bit diagram of `data`, its rows from `y` along: per row a line of field names, the cells, each byte's hex under
/// its first bit. Answers where it ends along.
fn diagram(card: &mut Card, (packet, data): (&Packet, &[u8]), (x0, inner, y): (f64, f64, f64), texts: &mut Texts) -> f64 {
    let bits = data.len() * 8;
    let per_row = if inner + 2.0 * CARD_PAD_PX >= WIDE_CARD_PX {
        BITS_WIDE
    } else {
        BITS_WIDE / 2
    }
    .min(bits);
    #[expect(clippy::cast_precision_loss, reason = "a few dozen cells")]
    let cell = (inner / per_row.max(1) as f64).floor().min(CELL_MAX_PX);
    let colour_of = |bit: usize| {
        let mut colour = 0u8;
        for f in packet.fields() {
            let Some(b) = f.bits else { continue };
            if (b.start as usize..b.end as usize).contains(&bit) {
                return Some(colour);
            }
            colour = colour.wrapping_add(1);
        }
        None
    };
    let rows = bits.div_ceil(per_row.max(1));
    for row in 0..rows {
        #[expect(clippy::cast_precision_loss, reason = "a few rows")]
        let ry = y + row as f64 * BIT_ROW_PX;
        let first = row * per_row;
        for bit in first..(first + per_row).min(bits) {
            #[expect(clippy::cast_precision_loss, reason = "a few dozen cells")]
            let bx = x0 + (bit - first) as f64 * cell;
            let one = data.get(bit / 8).is_some_and(|b| (b >> (bit % 8)) & 1 == 1);
            card.cells.push(BitCell {
                along: (ry, ry + CELL_ALONG_PX),
                across: (bx, bx + cell - 1.0),
                colour: colour_of(bit),
                one,
            });
            card.bit_texts.push(texts.push(if one { "1" } else { "0" }));
            if bit % 8 == 0 {
                card.byte_rules.push((bx - 0.5, (ry - 4.0, ry + CELL_ALONG_PX + 4.0)));
                let byte = data.get(bit / 8).copied().unwrap_or(0);
                let t = texts.push_fmt(format_args!("{byte:02X}"));
                card.labels.push(Placed {
                    line: ry + CELL_ALONG_PX + 9.0,
                    across: bx + 1.0,
                    text: t,
                    colour: None,
                });
            }
        }
        // each field's name over its first bit in this row
        let mut colour = 0u8;
        for f in packet.fields() {
            let Some(b) = f.bits else { continue };
            let (a, z) = ((b.start as usize).max(first), (b.end as usize).min(first + per_row));
            if z > a {
                #[expect(clippy::cast_precision_loss, reason = "a few dozen cells")]
                let fx = x0 + (a - first) as f64 * cell;
                let t = texts.push(f.name);
                card.labels.push(Placed { line: ry - 8.0, across: fx + 1.0, text: t, colour: Some(colour) });
            }
            colour = colour.wrapping_add(1);
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "a few rows")]
    let end = y + rows as f64 * BIT_ROW_PX - 10.0;
    end
}

/// `data` as hex lines of [HEX_LINE_BYTES] with their offsets from `y` along, at most [HEX_LINES_MAX]; answers where
/// they end along.
fn hex(card: &mut Card, data: &[u8], (x0, inner, y): (f64, f64, f64), (texts, w): (&mut Texts, &dyn Fn(&str) -> f64)) -> f64 {
    let mut yy = y;
    for (k, chunk) in data.chunks(HEX_LINE_BYTES).take(HEX_LINES_MAX).enumerate() {
        let line = yy + HEX_LINE_PX / 2.0;
        let offset = texts.push_fmt(format_args!("{:04X}", k * HEX_LINE_BYTES));
        let bytes = texts.push_fmt(format_args!("{}", HexLine(chunk)));
        let bytes = text::fit(texts, bytes, inner - OFFSET_PX, w);
        card.hex.push((
            Placed { line, across: x0, text: offset, colour: None },
            Placed { line, across: x0 + OFFSET_PX, text: bytes, colour: None },
        ));
        yy += HEX_LINE_PX;
    }
    let shown = HEX_LINE_BYTES * HEX_LINES_MAX;
    if data.len() > shown {
        let more = texts.push_fmt(format_args!("{} +{} B", text::ELLIPSIS, data.len() - shown));
        card.more = Some(Placed {
            line: yy + HEX_LINE_PX / 2.0,
            across: x0,
            text: more,
            colour: None,
        });
        yy += HEX_LINE_PX;
    }
    yy
}

/// A bit range `0–7` (the last bit inclusive), empty for none.
struct Bits(Option<std::ops::Range<u32>>);

impl std::fmt::Display for Bits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(b) if b.end > b.start + 1 => write!(f, "{}\u{2013}{}", b.start, b.end - 1),
            Some(b) => write!(f, "{}", b.start),
            None => Ok(()),
        }
    }
}

/// A time, or `?` where the clock cannot show it.
struct Shown<'a, T>(Option<&'a T>);

impl<T: std::fmt::Display> std::fmt::Display for Shown<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(t) => write!(f, "{t}"),
            None => f.write_str("?"),
        }
    }
}
