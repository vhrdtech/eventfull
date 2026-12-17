//! The decoder of `eventfull_core`'s [Burst] (AX-21), a bursts track's item, registered in every
//! [Decoders](super::Decoders) by default: its quantities are exact_units' `Fixed`, which the crate's bundle leaves
//! opaque, so the fields fallback cannot read them.
//!
//! A burst reads as its peak and centroid, `peak 0.512 2.50 kHz`, a cut one marked; its cells are its six fields in
//! their units, for an instance table (AX-1), and its numbers the five quantities, for a histogram (AX-2).

use eventfull_core::{BURST_PATH, Burst};
use shrink_wrap::prelude::*;

use super::{Cells, Decoder, ItemType, NumberField, Tooltip};
use crate::series::LaneDigits;
use crate::texts::Texts;

/// The item type of a bursts track.
pub fn burst_type() -> ItemType {
    ItemType::new(eventfull_core::crate_version().crate_id, BURST_PATH)
}

/// The decoder of a bursts track's items.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BurstDecoder;

/// A burst's fields: name, value, unit; energy is the square at full scale 1 times seconds, written in seconds.
fn fields(b: &Burst) -> [(&'static str, f64, &'static str); 5] {
    [
        ("peak", f64::from(b.peak.get()), ""),
        ("rise", f64::from(b.rise.get()), "s"),
        ("energy", f64::from(b.energy.get()), "s"),
        ("centroid", f64::from(b.centroid.get()), "Hz"),
        ("ratio", f64::from(b.ratio.get()), ""),
    ]
}

/// `x` in `unit` to `digits` significant digits.
fn value(x: f64, digits: u8, unit: &str) -> impl std::fmt::Display + '_ {
    LaneDigits::of_value(x, digits, unit).value_shown(x, unit)
}

impl Decoder for BurstDecoder {
    fn labels(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Texts) {
        let Ok(b) = Burst::from_ww_bytes(payload) else { return };
        let peak = value(f64::from(b.peak.get()), digits, "");
        let centroid = value(f64::from(b.centroid.get()), digits, "Hz");
        let cut = if b.cut { " cut" } else { "" };
        out.list_fmt(format_args!("peak {peak} {centroid}{cut}"));
        out.list_fmt(format_args!("{peak}"));
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Tooltip) {
        let b = match Burst::from_ww_bytes(payload) {
            Ok(b) => b,
            Err(e) => return out.line("burst", format_args!("does not decode: {e:?}")),
        };
        out.title(format_args!("{}", if b.cut { "burst, cut" } else { "burst" }), crate::card::Mark::None);
        for (name, x, unit) in fields(&b) {
            out.line(name, format_args!("{}", value(x, digits, unit)));
        }
        out.line("cut", format_args!("{}", if b.cut { "yes" } else { "no" }));
    }

    fn cells(&self, payload: &[u8], _flags: u32, out: &mut Cells) -> bool {
        let Ok(b) = Burst::from_ww_bytes(payload) else { return false };
        for (name, x, unit) in fields(&b) {
            out.number(name, x, unit);
        }
        out.flag("cut", b.cut);
        true
    }

    fn numbers(&self, payload: &[u8], _flags: u32, out: &mut Vec<NumberField>) {
        if let Ok(b) = Burst::from_ww_bytes(payload) {
            out.extend(fields(&b).iter().map(|&(name, _, unit)| NumberField::with_unit(name, unit)));
        }
    }

    fn number(&self, payload: &[u8], _flags: u32, path: &str) -> Option<f64> {
        let b = Burst::from_ww_bytes(payload).ok()?;
        fields(&b).iter().find(|(name, ..)| *name == path).map(|&(_, x, _)| x)
    }
}
