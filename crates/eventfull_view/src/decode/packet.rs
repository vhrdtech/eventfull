//! An item read as a packet (E14): direction, id, length, message name, fields with units and bit ranges, and the
//! bytes shown raw; what a packet row and its inspector card show.

use std::fmt;
use std::ops::Range;

use crate::texts::{Text, Texts};

/// Fields a packet keeps; a decoder's later ones are counted, not kept.
pub const PACKET_FIELDS_MAX: usize = 64;

/// Which way a packet went, from the capture's side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Sent by the side capturing.
    Tx,
    /// Received.
    Rx,
}

/// One decoded field of a [Packet].
#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    name: Text,
    value: Text,
    unit: Text,
    bits: Option<Range<u32>>,
    raw: Text,
}

/// An item as a packet, filled by a [Decoder::packet](super::Decoder::packet) and kept across items: [Packet::clear]
/// keeps the room, so a warm frame allocates nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Packet {
    texts: Texts,
    direction: Option<Direction>,
    id: Text,
    name: Text,
    note: Text,
    len: Option<u32>,
    fields: Vec<Field>,
    dropped: usize,
    data: Option<Range<usize>>,
}

/// A field of a [Packet], read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PacketField<'a> {
    /// Its name: `soc`.
    pub name: &'a str,
    /// Its value as text: `81.5`.
    pub value: &'a str,
    /// Its unit: `%`; empty for none.
    pub unit: &'a str,
    /// The payload bits it takes, from the first byte's lowest bit; None when the decoder gives none.
    pub bits: Option<Range<u32>>,
    /// Its raw value and scale: `0xA3 × 0.5`; empty for none.
    pub raw: &'a str,
}

/// The field a decoder just added, for its bit range and raw value.
pub struct FieldMut<'p> {
    packet: &'p mut Packet,
}

impl FieldMut<'_> {
    /// The payload bits it takes, from the first byte's lowest bit (WireWeaver's bit order).
    pub fn bits(self, bits: Range<u32>) -> Self {
        if let Some(f) = self.packet.fields.last_mut() {
            f.bits = Some(bits);
        }
        self
    }

    /// Its raw value and scale, as `raw` formats it: `0xA3 × 0.5`.
    pub fn raw(self, raw: fmt::Arguments<'_>) -> Self {
        let t = self.packet.texts.push_fmt(raw);
        if let Some(f) = self.packet.fields.last_mut() {
            f.raw = t;
        }
        self
    }
}

impl Packet {
    /// Empties it for the next item, keeping its room.
    pub fn clear(&mut self) {
        self.texts.clear();
        self.direction = None;
        self.id = Text::EMPTY;
        self.name = Text::EMPTY;
        self.note = Text::EMPTY;
        self.len = None;
        self.fields.clear();
        self.dropped = 0;
        self.data = None;
    }

    /// Sets which way it went.
    pub fn set_direction(&mut self, d: Direction) {
        self.direction = Some(d);
    }

    /// Sets its id as `id` formats it: `0x123`, `0x48 R`. Groups count their items by it.
    pub fn set_id(&mut self, id: fmt::Arguments<'_>) {
        self.id = self.texts.push_fmt(id);
    }

    /// Sets its message name: `BMS_Status`.
    pub fn set_name(&mut self, name: fmt::Arguments<'_>) {
        self.name = self.texts.push_fmt(name);
    }

    /// Sets a short note shown in place of fields: `CRC error`, `NACK`.
    pub fn set_note(&mut self, note: fmt::Arguments<'_>) {
        self.note = self.texts.push_fmt(note);
    }

    /// Sets its length in bytes, as its protocol counts it; unset shows the payload's.
    pub fn set_len(&mut self, len: u32) {
        self.len = Some(len);
    }

    /// Shows the payload's bytes `data` raw, not the whole payload: the data bytes after a header the fields name.
    pub fn set_data(&mut self, data: Range<usize>) {
        self.data = Some(data);
    }

    /// Adds a field: `name`, its value as `value` formats it, and its unit (empty for none). Past
    /// [PACKET_FIELDS_MAX] fields it is counted, not kept, and the returned field takes nothing.
    pub fn field(&mut self, name: &str, value: fmt::Arguments<'_>, unit: &str) -> FieldMut<'_> {
        if self.fields.len() >= PACKET_FIELDS_MAX {
            self.dropped += 1;
            return FieldMut { packet: self };
        }
        let name = self.texts.push(name);
        let value = self.texts.push_fmt(value);
        let unit = self.texts.push(unit);
        self.fields.push(Field { name, value, unit, bits: None, raw: Text::EMPTY });
        FieldMut { packet: self }
    }

    /// Which way it went, when known.
    pub fn direction(&self) -> Option<Direction> {
        self.direction
    }

    /// Its id; empty when the decoder gives none.
    pub fn id(&self) -> &str {
        self.texts.get(self.id)
    }

    /// Its message name; empty when none.
    pub fn name(&self) -> &str {
        self.texts.get(self.name)
    }

    /// Its note; empty when none.
    pub fn note(&self) -> &str {
        self.texts.get(self.note)
    }

    /// Its length in bytes, as set; None shows the bytes [Self::data] picks.
    pub fn len(&self) -> Option<u32> {
        self.len
    }

    /// The bytes of `payload` shown raw: the data range set, held to the payload, else all of it.
    pub fn data<'p>(&self, payload: &'p [u8]) -> &'p [u8] {
        match &self.data {
            Some(r) => payload.get(r.start.min(payload.len())..r.end.min(payload.len())).unwrap_or_default(),
            None => payload,
        }
    }

    /// Its fields, in the order added.
    pub fn fields(&self) -> impl ExactSizeIterator<Item = PacketField<'_>> + '_ {
        self.fields.iter().map(|f| PacketField {
            name: self.texts.get(f.name),
            value: self.texts.get(f.value),
            unit: self.texts.get(f.unit),
            bits: f.bits.clone(),
            raw: self.texts.get(f.raw),
        })
    }

    /// Fields past [PACKET_FIELDS_MAX], counted and not kept.
    pub fn fields_dropped(&self) -> usize {
        self.dropped
    }

    /// Whether the decoder set nothing.
    pub fn is_empty(&self) -> bool {
        self.direction.is_none()
            && self.id.is_empty()
            && self.name.is_empty()
            && self.note.is_empty()
            && self.len.is_none()
            && self.fields.is_empty()
    }
}
