//! Items shown by the look that their run keeps of them (MOD-21), so a file alone is enough: no code of the module that
//! made them runs.

use std::sync::Arc;

use eventfull_field::find_stored;
use eventfull_look::{
    FLAG_ERROR, FLAG_WARNING, LookFieldOwned, LookOwned, ROWS_MAX, RunLookOwned, Shower, Shown, ShownField, ShownValue, is_run_look,
};
use eventfull_store::describe::Described;
use ww_self::{ApiBundleOwned, TypeOwned};
use ww_tape::{TrackKey, TypeRefOwned};

use super::fallback::{self, Hex};
use super::fields::{Fields, Noted};
use super::{Cells, Decoder, NumberField, Packet, Tooltip, WHOLE_CHARS_MAX};
use crate::card::Mark;
use crate::events::{FlagMasks, FlagTable, Severity};
use crate::series::Digits;
use crate::texts::Texts;

#[cfg(test)]
mod tests;

/// Characters of a text and bytes of a field in a cell. The whole value stands beside it.
const CELL_CHARS_MAX: usize = 120;
const CELL_BYTES_MAX: usize = 32;

/// The bits of [FLAG_ERROR] and [FLAG_WARNING].
const ERROR_BIT: u8 = 0;
const WARNING_BIT: u8 = 1;

/// The looks that a run keeps, for one of its tracks.
#[derive(Clone, Copy)]
pub(super) struct RunLooks<'a> {
    described: &'a Described,
    /// None where only the type of the items is known.
    track: Option<TrackKey>,
}

impl<'a> RunLooks<'a> {
    /// The looks among the definitions `described` of a run, for its track with the key `track`.
    pub(super) fn new(described: &'a Described, track: Option<TrackKey>) -> Self {
        Self { described, track }
    }

    /// What the bits in the flags of the track's items mean, which `look` is of. None where it says of no item how bad it is,
    /// and where only the type of the items is known: another track of the type may have flags of its own.
    pub(super) fn flags(self, look: &LookOwned) -> Option<Arc<FlagTable>> {
        const {
            assert!(FLAG_ERROR == 1 << ERROR_BIT, "the bit of an error");
            assert!(FLAG_WARNING == 1 << WARNING_BIT, "the bit of a warning");
        }
        if self.track.is_none() || look.severities.is_empty() {
            return None;
        }
        let masks = FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING };
        // a look tells how bad an item is, not what is wrong with it, so the bits have no names
        FlagTable::named(&[(ERROR_BIT, ""), (WARNING_BIT, "")], masks).ok().map(Arc::new)
    }

    /// The look of the track's items: that of the output the track is of, or of the first output of the type where only the
    /// type is known. None where the run keeps none of them that can be used.
    pub(super) fn look(self, ty: &TypeRefOwned) -> Option<LookOwned> {
        let items = self.described.items.iter();
        let items = items.filter(|item| is_run_look(&item.ty.krate.crate_id, &item.ty.path, item.ty.wire));
        // a file may hold anything: what does not read or pass its check is no look
        let looks: Vec<RunLookOwned> = items.filter_map(|item| RunLookOwned::read(&item.value).ok()).collect();
        RunLookOwned::of_track(&looks, self.track.map(TrackKey::get), (&ty.bundle, &ty.krate, &ty.path)).cloned()
    }
}

/// The decoder of items of type `ty` shown by `look`. `bundle` is the one that their track names. None where it does not
/// define the type.
pub(super) fn decoder(
    look: LookOwned,
    ty: &TypeRefOwned,
    bundle: impl FnOnce() -> Option<Arc<ApiBundleOwned>>,
) -> Option<Arc<dyn Decoder>> {
    let bundle = bundle()?;
    let idx = find_stored(&bundle, &ty.krate, &ty.path)?;
    let decoder = LookDecoder::new(bundle, TypeOwned::OutOfLine { type_idx: shrink_wrap::UNib32(idx) }, &ty.path, look)?;
    Some(Arc::new(decoder))
}

/// Shows items by a look. A payload that is no item of the type is shown as text or hex, as one without a look.
struct LookDecoder {
    shower: Shower,
    /// The numbers and the packet of an item, which a look says nothing of.
    fields: Fields,
    /// What the look says of the fields.
    told: Vec<LookFieldOwned>,
    /// The path of the type, the title of an item whose look has none.
    path: String,
}

impl LookDecoder {
    fn new(bundle: Arc<ApiBundleOwned>, ty: TypeOwned, path: &str, look: LookOwned) -> Option<Self> {
        let told = look.fields.clone();
        let fields = Fields::new(Arc::clone(&bundle), ty.clone(), path, None);
        // a type that the bundle does not define whole is left to the fields, which show what there is
        let shower = Shower::new(bundle, ty, Some(look)).ok()?;
        Some(Self { shower, fields, told, path: path.to_owned() })
    }

    /// The item with its details, numbers to `digits` significant digits. None for a payload that is no item.
    fn shown(&self, payload: &[u8], digits: u8) -> Option<Shown> {
        self.shower.show(payload, digits).ok()
    }
}

impl Decoder for LookDecoder {
    fn labels(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Texts) {
        let (mut line, mut label) = (String::new(), String::new());
        let written = self
            .shower
            .line(payload, digits, &mut line)
            .and_then(|()| self.shower.label(payload, digits, &mut label));
        if written.is_err() {
            return fallback::labels(payload, out);
        }
        if !line.is_empty() {
            out.list_str(&line);
        }
        if !label.is_empty() && label != line {
            out.list_str(&label);
        }
    }

    /// Class 0 is none. Class 1 has the first colour.
    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        self.shower.class(payload).ok()?.checked_sub(1)
    }

    fn tooltip(&self, payload: &[u8], flags: u32, digits: u8, out: &mut Tooltip) {
        let Some(shown) = self.shown(payload, digits) else {
            return fallback::tooltip(payload, out);
        };
        let title = if shown.title.is_empty() { &self.path } else { &shown.title };
        out.title(format_args!("{title}"), self.category(payload, flags).map_or(Mark::None, Mark::Category));
        for row in shown.rows.iter().take(ROWS_MAX) {
            out.line(&row.name, format_args!("{}", row.text));
        }
        // never of a look's own rows, which are no more than that: here each field is a row
        if shown.rows.len() > ROWS_MAX {
            let more = shown.fields.len().saturating_sub(ROWS_MAX).saturating_add(shown.more_fields);
            out.line("..", format_args!("{more} more fields"));
        }
    }

    fn cells(&self, payload: &[u8], _flags: u32, out: &mut Cells) -> bool {
        let Some(shown) = self.shown(payload, Digits::DEFAULT.readout()) else {
            return false;
        };
        for field in &shown.fields {
            cell(field, out);
        }
        true
    }

    fn about(&self, name: &str) -> Option<&str> {
        let told = self.told.iter().find(|told| told.name == name)?;
        self.shower.about(&told.path)
    }

    fn packet(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Packet) -> bool {
        self.fields.packet(payload, digits, out)
    }

    /// What its look calls alike. The look's key is none of [Self::key]: that gives each key a row of its own in a lane.
    fn item_kind(&self, payload: &[u8], _flags: u32, out: &mut String) -> bool {
        let before = out.len();
        self.shower.like(payload, Digits::DEFAULT.get(), out).is_ok() && out.len() > before
    }

    fn severity(&self, payload: &[u8], _flags: u32) -> Severity {
        match self.shower.severity(payload) {
            Ok(eventfull_look::Severity::Error) => Severity::Error,
            Ok(eventfull_look::Severity::Warning) => Severity::Warning,
            Ok(eventfull_look::Severity::Normal | eventfull_look::Severity::Unknown(_)) | Err(_) => Severity::Normal,
        }
    }

    fn numbers(&self, payload: &[u8], _flags: u32, out: &mut Vec<NumberField>) {
        self.fields.numbers(payload, out);
    }

    fn number(&self, payload: &[u8], _flags: u32, path: &str) -> Option<f64> {
        self.fields.number(payload, path)
    }
}

/// Adds `field` to `out`.
fn cell(field: &ShownField, out: &mut Cells) {
    let (name, unit) = (field.name.as_str(), field.unit.as_deref().unwrap_or_default());
    match &field.value {
        ShownValue::Number(x) => out.number(name, *x, unit),
        ShownValue::Integer(whole) => match i64::try_from(*whole) {
            Ok(i) if unit.is_empty() => out.int(name, i),
            _ => integer(name, *whole, unit, out),
        },
        ShownValue::Flag(on) => out.flag(name, *on),
        ShownValue::Text(text) => {
            let cut = std::cell::Cell::new(false);
            out.text(name, format_args!("{}", Noted(CELL_CHARS_MAX, text, &cut)));
            out.in_full(format_args!("{text}"));
        }
        ShownValue::Bytes(bytes) => {
            out.text(name, format_args!("{}", Hex::new(bytes, CELL_BYTES_MAX)));
            // cut where it is written, so no more is written than is kept
            out.in_full(format_args!("{}", Hex::new(bytes, WHOLE_CHARS_MAX)));
        }
    }
}

/// Adds a whole number with a unit, or past `i64`: a number to sort by, with its digits in full where it rounds them.
fn integer(name: &str, whole: i128, unit: &str, out: &mut Cells) {
    out.number(name, whole as f64, unit);
    // the whole numbers an f64 holds exactly
    if whole.unsigned_abs() > 1 << f64::MANTISSA_DIGITS {
        out.in_full(format_args!("{whole}"));
    }
}
