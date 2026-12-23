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

/// The unit of a burst's energy: the square of full scale, times seconds. Full scale is a plain 1, so by dimension it
/// is a second; the symbol says it is no duration.
pub const BURST_ENERGY_UNIT: &str = "FS²·s";

/// The name of a burst's peak, its key value on a card.
const PEAK: &str = "peak";

/// The fields a card shows first.
const MAIN: [&str; 3] = ["rise", "centroid", "ratio"];

/// What the field `name` of a [Burst] measures, in plain words with its unit; None for a name that is none of its
/// fields.
pub fn burst_about(name: &str) -> Option<&'static str> {
    Some(match name {
        PEAK => {
            "How strong the burst gets: its largest sample, ignoring the sign, as a share of full scale (FS). \
             1 is full scale, 0.5 is half of it (−6 dBFS). No unit."
        }
        "rise" => "How fast the burst builds up: the time from its start to its largest sample, in seconds (ms, µs).",
        "energy" => {
            "How much signal the whole burst holds, strength and length together: the square of the signal added up \
             over the burst, which is its mean square times its duration. In FS²·s (full scale squared times seconds): \
             1 FS²·s is a full-scale square wave lasting 1 s. It is not a duration, and not joules."
        }
        "centroid" => {
            "Where the burst's frequencies are centred: the mean frequency of its spectrum, weighted by power, in hertz. \
             Low for a dull thud, high for a sharp click."
        }
        "ratio" => {
            "How far the burst stands out of the background: the highest its short-term power gets over the long-term \
             average power. 10 is ten times the background (10 dB), 100 is 20 dB. No unit; 0 where it was not measured."
        }
        "cut" => {
            "Whether the burst's end is missing: yes where it reached the longest burst allowed, or where the recording \
             ends or has a break. Its duration and energy are then too small."
        }
        _ => return None,
    })
}

/// A burst's fields: name, value, unit.
fn fields(b: &Burst) -> [(&'static str, f64, &'static str); 5] {
    [
        (PEAK, f64::from(b.peak.get()), ""),
        ("rise", f64::from(b.rise.get()), "s"),
        ("energy", f64::from(b.energy.get()), BURST_ENERGY_UNIT),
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
            let row = out.row(name, format_args!("{}", value(x, digits, unit)));
            if name == PEAK {
                row.key();
            } else if MAIN.contains(&name) {
                row.main();
            }
        }
        out.row("cut", format_args!("{}", if b.cut { "yes" } else { "no" })).in_title();
    }

    fn item_kind(&self, _payload: &[u8], _flags: u32, out: &mut String) -> bool {
        out.push_str("burst");
        true
    }

    fn level(&self, payload: &[u8], _flags: u32) -> Option<f64> {
        Burst::from_ww_bytes(payload).ok().map(|b| f64::from(b.peak.get()))
    }

    fn cells(&self, payload: &[u8], _flags: u32, out: &mut Cells) -> bool {
        let Ok(b) = Burst::from_ww_bytes(payload) else { return false };
        for (name, x, unit) in fields(&b) {
            out.number(name, x, unit);
        }
        out.flag("cut", b.cut);
        true
    }

    fn about(&self, name: &str) -> Option<&str> {
        burst_about(name)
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
