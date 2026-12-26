//! A value on one line, and the texts of a look with the fields of an item in them.

use std::fmt::{self, Display, Write};

use eventfull_module_api::misleads;
use exact_units::format::DASH;
use ww_self::{FieldsValueOwned, ValueOwned};

use super::number::{write_number, write_quantity};
use super::place::Place;
use crate::{TextPart, parts};

/// The most characters of one text of an item. The rest is cut, and `..` stands for it.
pub(super) const TEXT_CHARS_MAX: usize = 1024;
/// The most elements of a list, and bytes of a run of them, in a text. Their count follows where there are more.
const ELEMENTS_MAX: usize = 64;

/// The most characters of the text of one value, for a cell. The rest is cut, and `..` stands for it.
pub(super) const VALUE_CHARS_MAX: usize = 65_536;

/// How a text asks for the numbers in a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum How {
    /// In the digits of the person.
    Usual,
    /// `:x`, for whole numbers and bytes.
    Hex,
    /// `:b`, for whole numbers and bytes.
    Binary,
    /// `:2`, this many decimals.
    Places(u8),
    /// Every digit of the number as it is stored: for a key, which is compared and not read.
    Stored,
}

impl How {
    /// As it stands after the colon. [Look::check](crate::Look::check) has let no other through.
    fn of(format: &str) -> Self {
        match format {
            "x" => Self::Hex,
            "b" => Self::Binary,
            digit => digit.parse().map_or(Self::Usual, Self::Places),
        }
    }
}

/// How values are written.
#[derive(Clone, Copy)]
pub(super) struct Form {
    how: How,
    digits: u8,
    /// Within another value: a text has quotes there.
    is_inner: bool,
    elements_max: usize,
}

impl Form {
    /// Numbers to `digits` significant digits, long lists cut.
    pub(super) fn usual(digits: u8) -> Self {
        Self {
            how: How::Usual,
            digits,
            is_inner: false,
            elements_max: ELEMENTS_MAX,
        }
    }

    /// The value as a key has it: the same whatever the person has set, and another for each other value.
    fn key() -> Self {
        Self { how: How::Stored, ..Self::usual(1) }.in_full()
    }

    /// Every element of a list.
    pub(super) fn in_full(self) -> Self {
        Self { elements_max: usize::MAX, ..self }
    }

    pub(super) fn inner(self) -> Self {
        Self { is_inner: true, ..self }
    }
}

/// A text of an item or its type, with the characters that could mislead a person written as escapes.
pub(super) struct Plain<'a>(pub(super) &'a str);

impl Display for Plain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.chars().try_for_each(|c| {
            if misleads(c) {
                write!(f, "{}", c.escape_default())
            } else {
                f.write_char(c)
            }
        })
    }
}

/// Adds to a text up to a number of characters.
struct Capped<'a> {
    out: &'a mut String,
    left: usize,
    cut: bool,
}

impl Write for Capped<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.cut {
            return Err(fmt::Error);
        }
        let Some((at, _)) = text.char_indices().nth(self.left) else {
            self.left -= text.chars().count();
            self.out.push_str(text);
            return Ok(());
        };
        self.out.push_str(text.get(..at).unwrap_or_default());
        self.out.push_str("..");
        self.cut = true;
        Err(fmt::Error)
    }
}

/// Adds what `write` writes to `out`, at most `chars_max` characters of it.
pub(super) fn capped(out: &mut String, chars_max: usize, write: impl FnOnce(&mut dyn Write) -> fmt::Result) {
    let mut w = Capped { out, left: chars_max, cut: false };
    // the one error is that of the cut, which has been written
    if write(&mut w).is_err() {
        debug_assert!(w.cut, "a string takes every write");
    }
}

/// A key: up to [TEXT_CHARS_MAX] characters of a text, and a hash of the whole of a longer one.
struct Key {
    text: String,
    left: usize,
    /// FNV-1a, which no version of a program changes
    hash: u64,
    cut: bool,
}

impl Key {
    fn new() -> Self {
        Self {
            text: String::new(),
            left: TEXT_CHARS_MAX,
            hash: 0xcbf2_9ce4_8422_2325,
            cut: false,
        }
    }

    fn finish(self) -> String {
        if self.cut {
            format!("{}..{:016x}", self.text, self.hash)
        } else {
            self.text
        }
    }
}

impl Write for Key {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            self.hash = (self.hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        match text.char_indices().nth(self.left) {
            Some((at, _)) => {
                self.text.push_str(text.get(..at).unwrap_or_default());
                self.left = 0;
                self.cut = true;
            }
            None => {
                self.left -= text.chars().count();
                self.text.push_str(text);
            }
        }
        Ok(())
    }
}

/// A piece of a text of a look.
#[derive(Debug, Clone)]
enum Piece {
    Text(String),
    Field { path: Vec<String>, how: How },
}

/// A text of a look, read once.
#[derive(Debug, Clone, Default)]
pub(super) struct Template(Vec<Piece>);

/// The names in the path of a field.
pub(super) fn path_of(path: &str) -> Vec<String> {
    path.split('.').map(str::to_owned).collect()
}

impl Template {
    /// Reads `text`, which [Look::check](crate::Look::check) found right: each of its parts is one.
    pub(super) fn new(text: &str) -> Self {
        let piece = |part: TextPart<'_>| match part {
            TextPart::Text(text) => Piece::Text(text.to_owned()),
            TextPart::Field { path, format } => Piece::Field { path: path_of(path), how: How::of(format) },
        };
        Self(parts(text).flatten().map(piece).collect())
    }

    /// The paths of its fields.
    pub(super) fn paths(&self) -> impl Iterator<Item = &[String]> {
        self.0.iter().filter_map(|piece| match piece {
            Piece::Text(_) => None,
            Piece::Field { path, .. } => Some(path.as_slice()),
        })
    }

    /// Whether it has one field and `item` lacks it.
    pub(super) fn is_absent(&self, item: Place<'_>) -> bool {
        let mut paths = self.paths();
        matches!((paths.next(), paths.next()), (Some(path), None) if item.at(path).is_none())
    }

    /// Adds the text with the fields of `item` to `out`.
    pub(super) fn write(&self, item: Place<'_>, digits: u8, out: &mut String) {
        capped(out, TEXT_CHARS_MAX, |w| self.write_as(w, item, Form::usual(digits)));
    }

    /// Writes the text with the fields of `item`, in the form `usual` where the text asks for no other.
    fn write_as(&self, w: &mut dyn Write, item: Place<'_>, usual: Form) -> fmt::Result {
        self.0.iter().try_for_each(|piece| match piece {
            Piece::Text(text) => w.write_str(text),
            Piece::Field { path, how } => match item.at(path) {
                Some(at) if *how == How::Usual => write_value(w, at, usual),
                Some(at) => write_value(w, at, Form { how: *how, ..usual }),
                None => w.write_char(DASH),
            },
        })
    }

    /// The text as the key of `item`: with every digit, and whole or with a hash of the whole.
    pub(super) fn key(&self, item: Place<'_>) -> String {
        let mut key = Key::new();
        let written = self.write_as(&mut key, item, Form::key());
        debug_assert!(written.is_ok(), "a key takes every write");
        key.finish()
    }

    /// The text with the fields of `item`.
    pub(super) fn text(&self, item: Place<'_>, digits: u8) -> String {
        let mut out = String::new();
        self.write(item, digits, &mut out);
        out
    }
}

/// Writes `at` on one line: a number with its unit, bytes in hex, `{a=1 b=2}`, `[1, 2]`, a dash where it is absent.
pub(super) fn write_value(w: &mut dyn Write, at: Place<'_>, form: Form) -> fmt::Result {
    let Some(at) = at.open() else {
        return w.write_char(DASH);
    };
    if let Some(q) = at.quantity() {
        return write_quantity(w, &q, form.how, form.digits);
    }
    if let Some(count) = at.count() {
        return write_number(w, (count.value.to_i128(), count.value.to_f64()), form.how, form.digits);
    }
    if let Some(bytes) = at.bytes() {
        return write_bytes(w, &bytes, form);
    }
    match at.value {
        ValueOwned::Vec(_) | ValueOwned::Array(_) => write_list(w, at, ("[", "]"), form),
        ValueOwned::Tuple(_) => write_list(w, at, ("(", ")"), form),
        ValueOwned::Struct { .. } => write_fields(w, at, form),
        ValueOwned::Enum { variant, fields } => {
            write!(w, "{}", Plain(variant))?;
            if matches!(fields, FieldsValueOwned::Unit) {
                Ok(())
            } else {
                write_fields(w, at, form)
            }
        }
        ValueOwned::Result(_) => {
            w.write_str("Err(")?;
            at.failure().map_or(Ok(()), |error| write_value(w, error, form.inner()))?;
            w.write_str(")")
        }
        ValueOwned::EnumSet(mask) => write_set(w, at, *mask, form),
        value => write_leaf(w, value, form),
    }
}

/// Writes a value that holds no other.
fn write_leaf(w: &mut dyn Write, value: &ValueOwned, form: Form) -> fmt::Result {
    let number = |w: &mut dyn Write, number| write_number(w, number, form.how, form.digits);
    match value {
        ValueOwned::Bool(on) => write!(w, "{on}"),
        ValueOwned::Numeric(n) => number(w, (n.to_i128(), n.to_f64())),
        ValueOwned::String(text) if form.is_inner => write!(w, "\"{}\"", Plain(text)),
        ValueOwned::String(text) => write!(w, "{}", Plain(text)),
        ValueOwned::Char(c) => {
            let quote = if form.is_inner { "'" } else { "" };
            write!(w, "{quote}{}{quote}", Plain(c.encode_utf8(&mut [0; 4])))
        }
        ValueOwned::Range(range) => {
            number(w, (range.start.to_i128(), range.start.to_f64()))?;
            w.write_str("..")?;
            number(w, (range.end.to_i128(), range.end.to_f64()))
        }
        ValueOwned::RangeInclusive(range) => {
            number(w, (range.start().to_i128(), range.start().to_f64()))?;
            w.write_str("..=")?;
            number(w, (range.end().to_i128(), range.end().to_f64()))
        }
        ValueOwned::Opaque(opaque) => {
            write!(w, "{} ", Plain(&opaque.type_name))?;
            write_bytes(w, &opaque.bytes, form)
        }
        // the values that hold others, which write_value has written
        _ => w.write_char(DASH),
    }
}

/// Writes bytes in hex, or in binary where that is asked for: `01 A0 FF`.
fn write_bytes(w: &mut dyn Write, bytes: &[u8], form: Form) -> fmt::Result {
    for (k, byte) in bytes.iter().take(form.elements_max).enumerate() {
        let space = if k > 0 { " " } else { "" };
        match form.how {
            How::Binary => write!(w, "{space}{byte:08b}")?,
            _ => write!(w, "{space}{byte:02X}")?,
        }
    }
    if bytes.len() > form.elements_max {
        write!(w, " .. {} B", bytes.len())
    } else {
        Ok(())
    }
}

fn write_list(w: &mut dyn Write, at: Place<'_>, (start, end): (&str, &str), form: Form) -> fmt::Result {
    w.write_str(start)?;
    for (k, element) in at.element_places(form.elements_max).enumerate() {
        w.write_str(if k > 0 { ", " } else { "" })?;
        write_value(w, element, form.inner())?;
    }
    let count = at.elements().map_or(0, <[_]>::len);
    if count > form.elements_max {
        write!(w, ", .. {count} items")?;
    }
    w.write_str(end)
}

/// Writes the fields of a struct or a variant: `{a=1 b=2}`, `(1, 2)` where they have no names.
fn write_fields(w: &mut dyn Write, at: Place<'_>, form: Form) -> fmt::Result {
    let is_named = has_names(at.value);
    let (start, between, end) = if is_named { ("{", " ", "}") } else { ("(", ", ", ")") };
    w.write_str(start)?;
    for (k, (name, field)) in at.children().into_iter().enumerate() {
        w.write_str(if k > 0 { between } else { "" })?;
        if is_named {
            write!(w, "{}=", Plain(&name))?;
        }
        write_value(w, field, form.inner())?;
    }
    w.write_str(end)
}

/// Whether the fields of a struct or a variant have names.
pub(super) fn has_names(value: &ValueOwned) -> bool {
    let (ValueOwned::Struct { fields } | ValueOwned::Enum { fields, .. }) = value else {
        return false;
    };
    matches!(fields, FieldsValueOwned::Named(_))
}

/// Writes the variants in a set: `[Shift, Ctrl]`. In hex or binary its mask.
fn write_set(w: &mut dyn Write, at: Place<'_>, mask: u32, form: Form) -> fmt::Result {
    match (form.how, at.set_names()) {
        (How::Hex, _) => write!(w, "{mask:X}"),
        (How::Binary, _) | (_, None) => write!(w, "{mask:b}"),
        (_, Some(names)) => write!(w, "[{}]", Plain(&names.join(", "))),
    }
}
