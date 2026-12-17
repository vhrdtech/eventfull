//! The decoder of `eventfull_core`'s analysis items (AX-21): a bursts track's [Burst]s, registered in every
//! [Decoders](super::Decoders) by default.
//!
//! A burst reads as its peak and energy to the lane's digits, `peak 0.42 energy 1.3e−3`, and lists its numbers for a
//! histogram or a table (AX-2). A payload that does not decode shows no label, and says so in its tooltip.

use eventfull_core::{BURST_PATH, Burst};
use shrink_wrap::prelude::*;

use super::{Decoder, ItemType, NumberField, Tooltip, float};
use crate::card::Mark;
use crate::texts::Texts;

/// The item type of a bursts track.
pub fn burst_type() -> ItemType {
    ItemType::new(eventfull_core::crate_version().crate_id, BURST_PATH)
}

/// A burst's numbers: path, unit symbol and value. Its values are at full scale 1 (`FS`).
fn numbers(b: &Burst) -> [(&'static str, &'static str, f64); 5] {
    [
        ("peak", "FS", f64::from(b.peak.get())),
        ("rise", "s", f64::from(b.rise.get())),
        ("energy", "FS\u{b2}\u{b7}s", f64::from(b.energy.get())),
        ("centroid", "Hz", f64::from(b.centroid.get())),
        ("ratio", "", f64::from(b.ratio.get())),
    ]
}

/// The decoder of a bursts track's items.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BurstDecoder;

impl Decoder for BurstDecoder {
    fn labels(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Texts) {
        let Ok(b) = Burst::from_ww_bytes(payload) else { return };
        let (peak, energy) = (f64::from(b.peak.get()), f64::from(b.energy.get()));
        out.list_fmt(format_args!("peak {} energy {}", float(peak, digits), float(energy, digits)));
        out.list_fmt(format_args!("peak {}", float(peak, digits)));
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Tooltip) {
        let b = match Burst::from_ww_bytes(payload) {
            Ok(b) => b,
            Err(e) => return out.line("burst", format_args!("does not decode: {e:?}")),
        };
        out.title(format_args!("{}", if b.cut { "Burst, cut" } else { "Burst" }), Mark::None);
        for (name, unit, x) in numbers(&b) {
            out.row(name, format_args!("{}", float(x, digits.saturating_add(1)))).unit(unit);
        }
    }

    fn numbers(&self, payload: &[u8], _flags: u32, out: &mut Vec<NumberField>) {
        if let Ok(b) = Burst::from_ww_bytes(payload) {
            out.extend(numbers(&b).iter().map(|&(path, unit, _)| NumberField::with_unit(path, unit)));
        }
    }

    fn number(&self, payload: &[u8], _flags: u32, path: &str) -> Option<f64> {
        let b = Burst::from_ww_bytes(payload).ok()?;
        numbers(&b).iter().find(|(p, ..)| *p == path).map(|&(.., x)| x)
    }
}
