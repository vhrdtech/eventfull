//! The fields fallback (W1): a payload decoded from its type's API bundle by `ww_self` into a value tree, shown by
//! field name.

use std::fmt::{self, Display as _, Write as _};
use std::sync::Arc;

use ww_self::{ApiBundleOwned, FieldsValueOwned, NumericBaseType, TypeOwned, ValueOwned};

use super::fallback::{Hex, LABEL_CHARS_MAX};
use super::packet::Packet;
use super::tooltip::Tooltip;
use crate::digits::StackText;
use crate::series::LaneDigits;
use crate::texts::Texts;

/// Lines of fields in a tooltip; more are counted in a last line.
pub(super) const TOOLTIP_FIELDS_MAX: usize = 32;
/// Characters of one field's value in a tooltip.
const VALUE_CHARS_MAX: usize = 120;
/// Elements of a sequence shown before `..`.
const ELEMENTS_MAX: usize = 8;
/// Levels of nesting a tooltip names fields through; deeper values are shown in one line.
const DEPTH_MAX: usize = 6;

/// A type of an API bundle, its payloads decoded by field name.
#[derive(Clone)]
pub(super) struct Fields {
    bundle: Arc<ApiBundleOwned>,
    ty: TypeOwned,
    path: String,
}

impl Fields {
    pub(super) fn new(bundle: Arc<ApiBundleOwned>, ty: TypeOwned, path: &str) -> Self {
        Self { bundle, ty, path: path.to_owned() }
    }

    /// The type's name: the last segment of its path.
    fn name(&self) -> &str {
        self.path.rsplit("::").next().unwrap_or(&self.path)
    }

    fn decode(&self, payload: &[u8]) -> Option<ValueOwned> {
        match ValueOwned::des_shrink_wrap_dyn(payload, &self.ty, &self.bundle) {
            Ok(ValueOwned::Opaque(_)) | Err(_) => None,
            Ok(v) => Some(v),
        }
    }

    /// Lists the labels of `payload`: the name with every field, with the first field, the name alone; floats to `digits`
    /// significant digits. False when it does not decode.
    pub(super) fn labels(&self, payload: &[u8], digits: u8, out: &mut Texts) -> bool {
        let Some(v) = self.decode(payload) else {
            return false;
        };
        let (head, fields) = match &v {
            ValueOwned::Struct { fields } => (self.name(), Some(fields)),
            ValueOwned::Enum { variant, fields } => (variant.as_str(), Some(fields)),
            _ => (self.name(), None),
        };
        let count = match fields {
            Some(FieldsValueOwned::Named(f)) => f.len(),
            Some(FieldsValueOwned::Unnamed(f)) => f.len(),
            Some(FieldsValueOwned::Unit) => 0,
            None => 1,
        };
        if count > 0 {
            out.list_fmt(format_args!("{}", Capped(LABEL_CHARS_MAX, Labelled { head, value: &v, first_only: false, digits })));
        }
        if count > 1 {
            out.list_fmt(format_args!("{}", Capped(LABEL_CHARS_MAX, Labelled { head, value: &v, first_only: true, digits })));
        }
        out.list_str(head);
        true
    }

    /// Fills `out` with `payload` as a packet: the type's or variant's name, each top-level field by name with its
    /// value on one line, floats to `digits` significant digits, the payload's length. False when it does not decode.
    pub(super) fn packet(&self, payload: &[u8], digits: u8, out: &mut Packet) -> bool {
        let Some(v) = self.decode(payload) else {
            return false;
        };
        let (head, fields) = match &v {
            ValueOwned::Struct { fields } => (self.name(), Some(fields)),
            ValueOwned::Enum { variant, fields } => (variant.as_str(), Some(fields)),
            _ => (self.name(), None),
        };
        out.set_name(format_args!("{head}"));
        out.set_len(u32::try_from(payload.len()).unwrap_or(u32::MAX));
        match fields {
            Some(FieldsValueOwned::Named(f)) => {
                for (name, x) in f {
                    out.field(name, format_args!("{}", Capped(VALUE_CHARS_MAX, Compact(x, digits))), "");
                }
            }
            Some(FieldsValueOwned::Unnamed(f)) => {
                for (k, x) in f.iter().enumerate() {
                    out.field(&k.to_string(), format_args!("{}", Capped(VALUE_CHARS_MAX, Compact(x, digits))), "");
                }
            }
            Some(FieldsValueOwned::Unit) => {}
            None => {
                out.field("value", format_args!("{}", Capped(VALUE_CHARS_MAX, Compact(&v, digits))), "");
            }
        }
        true
    }

    /// Adds the tooltip of `payload`: its type as the title, then each field by its dotted name, floats to `digits`
    /// significant digits. False when it does not decode.
    pub(super) fn tooltip(&self, payload: &[u8], digits: u8, out: &mut Tooltip) -> bool {
        let Some(v) = self.decode(payload) else {
            return false;
        };
        out.title(format_args!("{}", self.path), crate::card::Mark::None);
        let mut walk = Walk { out, name: String::new(), lines: 0, skipped: 0, digits };
        walk.value(&v, 0);
        if walk.skipped > 0 {
            let n = walk.skipped;
            walk.out.line("..", format_args!("{n} more fields"));
        }
        true
    }
}

/// A value's fields as tooltip lines by dotted name.
struct Walk<'o> {
    out: &'o mut Tooltip,
    name: String,
    lines: usize,
    skipped: usize,
    /// Significant digits of a float.
    digits: u8,
}

impl Walk<'_> {
    fn value(&mut self, v: &ValueOwned, depth: usize) {
        match v {
            ValueOwned::Struct { fields } if depth < DEPTH_MAX => self.fields(fields, depth),
            ValueOwned::Enum { variant, fields } if depth < DEPTH_MAX => {
                self.leaf(format_args!("{variant}"));
                self.fields(fields, depth);
            }
            ValueOwned::Option(Some(inner)) if depth < DEPTH_MAX => self.value(inner, depth),
            _ => self.leaf(format_args!("{}", Capped(VALUE_CHARS_MAX, Compact(v, self.digits)))),
        }
    }

    fn fields(&mut self, fields: &FieldsValueOwned, depth: usize) {
        let base = self.name.len();
        match fields {
            FieldsValueOwned::Named(f) => {
                for (name, v) in f {
                    self.enter(base, format_args!("{name}"));
                    self.value(v, depth + 1);
                }
            }
            FieldsValueOwned::Unnamed(f) => {
                for (k, v) in f.iter().enumerate() {
                    self.enter(base, format_args!("{k}"));
                    self.value(v, depth + 1);
                }
            }
            FieldsValueOwned::Unit => {}
        }
        self.name.truncate(base);
    }

    fn enter(&mut self, base: usize, part: fmt::Arguments<'_>) {
        self.name.truncate(base);
        if base > 0 {
            self.name.push('.');
        }
        // a String takes every write
        let _infallible = self.name.write_fmt(part);
    }

    fn leaf(&mut self, value: fmt::Arguments<'_>) {
        if self.lines >= TOOLTIP_FIELDS_MAX {
            self.skipped += 1;
            return;
        }
        self.lines += 1;
        let name = if self.name.is_empty() { "value" } else { self.name.as_str() };
        self.out.line(name, value);
    }
}

/// `head` and a value's fields, `name=value` with spaces between, or its first field only; floats to `digits`
/// significant digits.
struct Labelled<'v> {
    head: &'v str,
    value: &'v ValueOwned,
    first_only: bool,
    digits: u8,
}

impl fmt::Display for Labelled<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.head)?;
        let take = if self.first_only { 1 } else { usize::MAX };
        match self.value {
            ValueOwned::Struct { fields } | ValueOwned::Enum { fields, .. } => match fields {
                FieldsValueOwned::Named(v) => v.iter().take(take).try_for_each(|(n, v)| write!(f, " {n}={}", Compact(v, self.digits))),
                FieldsValueOwned::Unnamed(v) => v.iter().take(take).try_for_each(|v| write!(f, " {}", Compact(v, self.digits))),
                FieldsValueOwned::Unit => Ok(()),
            },
            v => write!(f, " {}", Compact(v, self.digits)),
        }
    }
}

/// A value on one line: numbers, quoted strings, `{a=1 b=2}`, `[1, 2, ..]`; floats to `.1` significant digits.
struct Compact<'v>(&'v ValueOwned, u8);

impl fmt::Display for Compact<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            ValueOwned::Bool(b) => write!(f, "{b}"),
            ValueOwned::Numeric(n) => write!(f, "{}", Number { int: n.to_i128(), float: n.to_f64(), digits: self.1 }),
            ValueOwned::String(s) => write!(f, "{s:?}"),
            ValueOwned::Vec(v) | ValueOwned::Array(v) => Sequence(v, self.1).fmt(f),
            ValueOwned::Tuple(v) => {
                f.write_str("(")?;
                list(f, v, self.1)?;
                f.write_str(")")
            }
            ValueOwned::Struct { fields } => Braced(fields, self.1).fmt(f),
            ValueOwned::Enum { variant, fields } => {
                f.write_str(variant)?;
                match fields {
                    FieldsValueOwned::Unit => Ok(()),
                    fields => Braced(fields, self.1).fmt(f),
                }
            }
            ValueOwned::Option(None) => f.write_str("-"),
            ValueOwned::Option(Some(v)) | ValueOwned::Result(Ok(v)) => Compact(v, self.1).fmt(f),
            ValueOwned::Result(Err(e)) => write!(f, "Err({})", Compact(e, self.1)),
            ValueOwned::Range(r) => write!(
                f,
                "{}..{}",
                Number { int: r.start.to_i128(), float: r.start.to_f64(), digits: self.1 },
                Number { int: r.end.to_i128(), float: r.end.to_f64(), digits: self.1 }
            ),
            ValueOwned::RangeInclusive(r) => write!(
                f,
                "{}..={}",
                Number {
                    int: r.start().to_i128(),
                    float: r.start().to_f64(),
                    digits: self.1
                },
                Number { int: r.end().to_i128(), float: r.end().to_f64(), digits: self.1 }
            ),
            ValueOwned::Opaque(o) => write!(f, "<{}: {}>", o.type_name, Hex::new(&o.bytes, ELEMENTS_MAX)),
        }
    }
}

/// A sequence: bytes in hex, else `[a, b, ..]`; floats to `.1` significant digits.
struct Sequence<'v>(&'v [ValueOwned], u8);

impl fmt::Display for Sequence<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let byte = |v: &ValueOwned| match v {
            ValueOwned::Numeric(n) if n.ty() == NumericBaseType::U8 => n.to_i128(),
            _ => None,
        };
        if !self.0.is_empty() && self.0.iter().all(|v| byte(v).is_some()) {
            f.write_str("[")?;
            for (i, b) in self.0.iter().filter_map(byte).take(ELEMENTS_MAX).enumerate() {
                write!(f, "{}{b:02X}", if i > 0 { " " } else { "" })?;
            }
            if self.0.len() > ELEMENTS_MAX {
                write!(f, " .. {} B", self.0.len())?;
            }
            return f.write_str("]");
        }
        f.write_str("[")?;
        list(f, self.0, self.1)?;
        f.write_str("]")
    }
}

fn list(f: &mut fmt::Formatter<'_>, v: &[ValueOwned], digits: u8) -> fmt::Result {
    for (i, x) in v.iter().take(ELEMENTS_MAX).enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        Compact(x, digits).fmt(f)?;
    }
    if v.len() > ELEMENTS_MAX {
        write!(f, ", .. {} items", v.len())?;
    }
    Ok(())
}

/// A struct's or variant's fields in braces; floats to `.1` significant digits.
struct Braced<'v>(&'v FieldsValueOwned, u8);

impl fmt::Display for Braced<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            FieldsValueOwned::Named(v) => {
                f.write_str("{")?;
                for (i, (n, x)) in v.iter().enumerate() {
                    write!(f, "{}{n}={}", if i > 0 { " " } else { "" }, Compact(x, self.1))?;
                }
                f.write_str("}")
            }
            FieldsValueOwned::Unnamed(v) => {
                f.write_str("(")?;
                list(f, v, self.1)?;
                f.write_str(")")
            }
            FieldsValueOwned::Unit => Ok(()),
        }
    }
}

/// A number: integers exact, floats to `digits` significant digits with trailing zeros dropped ([LaneDigits::of_value]):
/// "0.561", "1", "561e−9".
struct Number {
    int: Option<i128>,
    float: f64,
    digits: u8,
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(i) = self.int {
            return write!(f, "{i}");
        }
        let x = self.float;
        let mut t = StackText::<64>::new();
        write!(t, "{}", LaneDigits::of_value(x, self.digits, "").value_shown(x, ""))?;
        let text = t.as_str();
        let (digits, power) = text.split_at(text.find('e').unwrap_or(text.len()));
        let digits = if digits.contains('.') {
            digits.trim_end_matches('0').trim_end_matches('.')
        } else {
            digits
        };
        write!(f, "{digits}{power}")
    }
}

/// What `.1` formats, cut to `.0` characters, ending in `..` when cut.
struct Capped<T>(usize, T);

impl<T: fmt::Display> fmt::Display for Capped<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut w = CapWriter { f, left: self.0, cut: false };
        // a cut ends the writes with an error the cap made, not the formatter
        let written = write!(w, "{}", self.1);
        if w.cut {
            return w.f.write_str("..");
        }
        written
    }
}

struct CapWriter<'a, 'b> {
    f: &'a mut fmt::Formatter<'b>,
    left: usize,
    cut: bool,
}

impl fmt::Write for CapWriter<'_, '_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.cut {
            return Err(fmt::Error);
        }
        match s.char_indices().nth(self.left) {
            None => {
                self.left -= s.chars().count();
                self.f.write_str(s)
            }
            Some((at, _)) => {
                self.f.write_str(s.get(..at).unwrap_or_default())?;
                self.cut = true;
                Err(fmt::Error)
            }
        }
    }
}
