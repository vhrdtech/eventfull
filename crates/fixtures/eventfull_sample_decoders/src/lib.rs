//! Decoders of the tracks `eventfull_samples` writes, for `eventfull_view`'s decoders by item type (TL-90).
//!
//! [CanFrames] reads `can0.frames` as the samples write it: labels longest first, a colour category by id, tooltip
//! lines, and each frame as a packet (E14) with its message's name and signals, their units, bit ranges and raw
//! values, and the data bytes shown raw. Signal values take the lane's digits, at most their own decimals. [decoders] registers it under [can_type]; a lane picks it by
//! [Decoders::for_type].
//!
//! `SampleStore::with_packets`' `can1.frames` names [can_type], so a timeline given [decoders] decodes it; a run of
//! `can::run` names no type, and a host lays its lane out with [can] itself.
//!
//! [Pieces] reads `layout.piece`: each item named by its piece, the piece its key, so a lane gives each piece a row
//! (TL-199). [piece_rows] walks a run of them into rows, [piece_label] names an item for a lane's `look`.
//!
//! [callsites::Callsites] names a run's marks from the run's own callsites, a decoder made per run (TL-90).
//!
//! [video::SampleVideo] is the host's side of video (TL-38): generated frames as a frame source.

pub mod callsites;
pub mod video;

use std::fmt;
use std::sync::Arc;

use eventfull_datagen::can::Fault;
use eventfull_samples::can::{DATA_FROM, Signal, frame_of, message, write_labels};
use eventfull_samples::{EventsRun, pieces};
use eventfull_store::{JoinedReads, StoreError};
use eventfull_view::Texts;
use eventfull_view::card::Mark;
use eventfull_view::decode::{Decoder, Decoders, Direction, ItemType, Packet, Tooltip, TrackDecoder};
use eventfull_view::events::Severity;
use eventfull_view::events::{EventLayers, KeyOf, Keyed, RowIndex};
use eventfull_view::series::LaneDigits;

/// The item type the CAN samples' frames are registered under: the type `SampleStore::with_packets`' `can1.frames`
/// names.
pub fn can_type() -> ItemType {
    ItemType::from(&eventfull_samples::store::frame_type())
}

/// The item type of `layout.piece` of `SampleStore::with_pieces` (TL-199).
pub fn piece_type() -> ItemType {
    ItemType::from(&eventfull_samples::store::piece_type())
}

/// The decoders of the samples' tracks, each under its type.
pub fn decoders() -> Decoders {
    let mut d = Decoders::default();
    d.register(can_type(), Arc::new(CanFrames));
    d.register(piece_type(), Arc::new(Pieces));
    d.register_per_run(callsites::mark_type(), Arc::new(callsites::Callsites));
    d
}

/// The rows of `run`, a run of `eventfull_samples::pieces`, walked to its end: a row per piece where `keyed`, else
/// packed (TL-199).
pub fn piece_rows(run: &EventsRun, keyed: bool) -> Result<RowIndex, StoreError> {
    let reads = run.reads()?;
    let key = |o: u64, _: u32, out: &mut String| -> Result<Keyed, StoreError> {
        let has = reads.with_payload(o, |p| pieces::key_of(p).map(|k| out.push_str(k)).is_some())?;
        Ok(Keyed::from(has.unwrap_or(false)))
    };
    let mut ix = RowIndex::default();
    ix.set_budget(u64::MAX);
    ix.want();
    ix.walk(EventLayers::One(&reads), keyed.then_some(&key as KeyOf<'_>))?;
    Ok(ix)
}

/// Names item `o` of `reads`, a track of `eventfull_samples::pieces`, by its piece; an item whose payload does not
/// read is left without a name.
pub fn piece_label(reads: &JoinedReads<'_>, o: u64, out: &mut Texts) {
    if let Ok(Some(Some(k))) = reads.with_payload(o, |p| pieces::key_of(p).map(str::to_owned)) {
        out.list_str(&k);
    }
}

/// `layout.piece` as `eventfull_samples::pieces` writes it (TL-199): each item named by its piece, a row per piece.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pieces;

impl Decoder for Pieces {
    fn labels(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Texts) {
        if let Some(k) = eventfull_samples::pieces::key_of(payload) {
            out.list_str(k);
        }
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Tooltip) {
        let Some(k) = eventfull_samples::pieces::key_of(payload) else {
            return;
        };
        out.title(format_args!("{k}"), Mark::None);
    }

    fn keyed(&self) -> bool {
        true
    }

    fn key(&self, payload: &[u8], _flags: u32, out: &mut String) -> bool {
        let Some(k) = eventfull_samples::pieces::key_of(payload) else {
            return false;
        };
        out.push_str(k);
        true
    }
}

/// The decoder of a CAN samples track.
pub fn can() -> TrackDecoder {
    decoders().for_type(Some(&can_type()))
}

/// `can0.frames` as `eventfull_samples::can` writes it.
#[derive(Debug, Clone, Copy, Default)]
pub struct CanFrames;

impl Decoder for CanFrames {
    fn labels(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut Texts) {
        write_labels(payload, |a| out.list_fmt(a));
    }

    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        frame_of(payload).map(|f| eventfull_samples::can::category(f.id))
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Tooltip) {
        let Some(f) = frame_of(payload) else { return };
        let mark = Mark::Category(eventfull_samples::can::category(f.id));
        let m = message(f.id);
        match m {
            Some(m) => out.title(format_args!("{}", m.name), mark),
            None => out.title(format_args!("frame 0x{:03X}", f.id), mark),
        }
        out.heading("Frame");
        let id = out.row("id", format_args!("0x{:03X}", f.id)).mark(mark);
        if m.is_none() {
            id.in_title();
        }
        out.row("data", format_args!("{}", f.data.len())).unit("bytes").key();
        let Some(m) = m else { return };
        out.heading("Signals");
        for s in m.signals.iter().filter(|s| s.raw(f.data).is_some()) {
            out.row(s.name, format_args!("{}", Value(s, f.data, digits))).unit(s.unit).main();
        }
    }

    fn severity(&self, payload: &[u8], _flags: u32) -> Severity {
        match frame_of(payload).map(|f| f.fault) {
            Some(Fault::Crc { .. } | Fault::Form) => Severity::Error,
            Some(Fault::Warning) => Severity::Warning,
            Some(Fault::None) | None => Severity::Normal,
        }
    }

    fn item_kind(&self, payload: &[u8], _flags: u32, out: &mut String) -> bool {
        use fmt::Write as _;
        frame_of(payload).is_some_and(|f| write!(out, "0x{:03X}", f.id).is_ok())
    }

    fn packets(&self) -> bool {
        true
    }

    fn packet(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Packet) -> bool {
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
            out.field(s.name, format_args!("{}", Value(s, f.data, digits)), s.unit)
                .bits(s.bit_range())
                .raw(format_args!("{}", Raw(s, f.data)));
        }
        true
    }
}

/// A signal's value in its data to `.2` significant digits, a lane's (TL-45), with at most the signal's own decimals,
/// written without allocating: `81.5`, `52.3`, `8.0`; `-` where the data is too short.
struct Value<'a>(&'a Signal, &'a [u8], u8);

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(v) = self.0.value(self.1) else { return f.write_str("-") };
        // a finer decimal than the signal's scale gives would be noise of its float
        let step = 10f64.powi(-i32::try_from(self.0.decimals).unwrap_or(i32::MAX));
        write!(f, "{}", LaneDigits::of_value_to(v, self.2, step, "").value_shown(v, ""))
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
    use eventfull_view::series::Digits;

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

    /// TL-45: a signal's value takes the lane's digits, its readout's in a packet, never past the signal's decimals.
    #[test]
    fn signals_follow_the_lanes_digits() {
        let payload = [0x23, 0x01, 0, 0, 0xA3, 0x6F, 0x14, 0xDE, 0x7F, 0x04, 0x00, 0x02];
        let v = |d: Option<Digits>| {
            let mut p = Packet::default();
            d.map_or_else(can, |d| can().with_digits(d)).packet(&payload, 0, &mut p);
            p.fields().nth(1).map(|f| (f.name.to_owned(), f.value.to_owned())).expect("v")
        };
        assert_eq!(v(None), ("v".to_owned(), "52.31".to_owned()), "3 digits, the readout 4");
        assert_eq!(v(Digits::new(2)), ("v".to_owned(), "52.3".to_owned()));
        assert_eq!(v(Digits::new(1)), ("v".to_owned(), "52".to_owned()));
        assert_eq!(v(Digits::new(9)), ("v".to_owned(), "52.31".to_owned()), "never past the signal's 0.01 V");
        let mut p = Packet::default();
        can().packet(&[0x23, 0x01, 0, 0, 0x10], 0, &mut p);
        assert_eq!(p.fields().next().map(|f| (f.name, f.value)), Some(("soc", "8.0")), "its own decimal kept");
    }
}
