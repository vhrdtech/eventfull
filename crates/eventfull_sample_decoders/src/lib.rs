//! Decoders of the tracks `eventfull_samples` writes, for `eventfull_view`'s decoders by item type (TL-90).
//!
//! [CanFrames] reads `can0.frames` as the samples write it: labels longest first, a colour category by id, tooltip
//! lines, and each frame as a packet (E14) with its message's name and signals, their units, bit ranges and raw
//! values, and the data bytes shown raw. [decoders] registers it under [can_type]; a lane picks it by
//! [Decoders::for_type].
//!
//! `SampleStore::with_packets`' `can1.frames` names [can_type], so a timeline given [decoders] decodes it; a run of
//! `can::run` names no type, and a host lays its lane out with [can] itself.
//!
//! [video::SampleVideo] is the host's side of video (TL-38): generated frames as a frame source.

pub mod video;

use std::fmt;
use std::sync::Arc;

use eventfull_datagen::can::Fault;
use eventfull_samples::can::{DATA_FROM, Signal, frame_of, message, write_labels};
use eventfull_view::Texts;
use eventfull_view::card::Mark;
use eventfull_view::decode::{Decoder, Decoders, Direction, ItemType, Packet, Tooltip, TrackDecoder};

/// The item type the CAN samples' frames are registered under: the type `SampleStore::with_packets`' `can1.frames`
/// names.
pub fn can_type() -> ItemType {
    ItemType::from(&eventfull_samples::store::frame_type())
}

/// The decoders of the samples' tracks, each under its type.
pub fn decoders() -> Decoders {
    let mut d = Decoders::default();
    d.register(can_type(), Arc::new(CanFrames));
    d
}

/// The decoder of a CAN samples track.
pub fn can() -> TrackDecoder {
    decoders().for_type(Some(&can_type()))
}

/// `can0.frames` as `eventfull_samples::can` writes it.
#[derive(Debug, Clone, Copy, Default)]
pub struct CanFrames;

impl Decoder for CanFrames {
    fn labels(&self, payload: &[u8], _flags: u32, out: &mut Texts) {
        write_labels(payload, |a| out.list_fmt(a));
    }

    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        frame_of(payload).map(|f| eventfull_samples::can::category(f.id))
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, out: &mut Tooltip) {
        let Some(f) = frame_of(payload) else { return };
        let mark = Mark::Category(eventfull_samples::can::category(f.id));
        let m = message(f.id);
        match m {
            Some(m) => out.title(format_args!("{}", m.name), mark),
            None => out.title(format_args!("frame 0x{:03X}", f.id), mark),
        }
        out.heading("Frame");
        out.row("id", format_args!("0x{:03X}", f.id)).mark(mark);
        out.row("data", format_args!("{}", f.data.len())).unit("bytes");
        let Some(m) = m else { return };
        out.heading("Signals");
        for s in m.signals.iter().filter(|s| s.raw(f.data).is_some()) {
            out.row(s.name, format_args!("{}", Value(s, f.data))).unit(s.unit);
        }
    }

    fn packets(&self) -> bool {
        true
    }

    fn packet(&self, payload: &[u8], _flags: u32, out: &mut Packet) -> bool {
        let Some(f) = frame_of(payload) else { return false };
        out.set_id(format_args!("0x{:03X}", f.id));
        out.set_data(DATA_FROM..payload.len());
        match f.fault {
            Fault::Crc { stuff_bit } => out.set_note(format_args!("CRC error, stuff bit {stuff_bit}")),
            Fault::Form => out.set_note(format_args!("form error")),
            Fault::None | Fault::Warning => {}
        }
        let Some(m) = message(f.id) else { return true };
        out.set_name(format_args!("{}", m.name));
        out.set_direction(if m.tx { Direction::Tx } else { Direction::Rx });
        for s in m.signals.iter().filter(|s| s.raw(f.data).is_some()) {
            out.field(s.name, format_args!("{}", Value(s, f.data)), s.unit)
                .bits(s.bit_range())
                .raw(format_args!("{}", Raw(s, f.data)));
        }
        true
    }
}

/// A signal's value in its data, written without allocating.
struct Value<'a>(&'a Signal, &'a [u8]);

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write_value(self.1, f)
    }
}

/// A signal's raw value and scale, written without allocating.
struct Raw<'a>(&'a Signal, &'a [u8]);

impl fmt::Display for Raw<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write_raw(self.1, f)
    }
}

#[cfg(test)]
mod tests {
    use eventfull_view::decode::Packet;

    use super::can;

    /// A BMS_Status frame reads as its message: id, name, five signals with units and bits, the data shown raw.
    #[test]
    fn a_frame_reads_as_its_message() {
        let payload = [0x23, 0x01, 0, 0, 0xA3, 0x6F, 0x14, 0xDE, 0x7F, 0x04, 0x00, 0x02];
        let mut p = Packet::default();
        can().packet(&payload, 0, &mut p);
        assert_eq!((p.id(), p.name(), p.fields().len()), ("0x123", "BMS_Status", 5));
        let soc = p.fields().next().expect("soc");
        assert_eq!(
            (soc.name, soc.value, soc.unit, soc.bits, soc.raw),
            ("soc", "81.5", "%", Some(0..8), "0xA3 \u{d7} 0.5")
        );
        assert_eq!(p.data(&payload), &payload[4..]);
    }
}
