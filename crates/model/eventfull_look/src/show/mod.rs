//! An item shown by its [Look], from its bytes and the bundle that defines its type.

mod error;
mod known;
mod number;
mod place;
mod text;

use std::collections::BTreeSet;
use std::sync::Arc;

use shrink_wrap::prelude::*;
use ww_quantity::{DynPrefix, DynQuantity};
use ww_self::{ApiBundleOwned, TypeOwned, ValueOwned, generics, inline};

pub use error::ShowError;

use self::place::Place;
use self::text::{Form, Plain, TEXT_CHARS_MAX, Template, VALUE_CHARS_MAX, capped, has_names, path_of, write_value};
use crate::{Look, LookError, LookFieldOwned, LookOwned, Severity};

/// The most fields of an item that are listed. Those after them are counted.
const FIELDS_MAX: usize = 1024;
/// The levels of structs whose fields are listed one by one. A deeper one is a field on one line.
const DEPTH_MAX: usize = 8;

/// Shows the items of one type: by their look, or field by field where they have none.
///
/// A look that names a field which the type lacks was made for another type. Its texts and its rows are not used then:
/// the items are shown field by field. Its classes and severities still count, by the fields that are there.
///
/// A text has at most 1024 characters, that of a [ShownField] at most 65 536. A longer one is cut and ends in `..`.
/// `:x` and `:b` write the stored whole number of a quantity, without its unit. Characters of an item that could mislead a person, as a
/// change of the direction of writing, are written as escapes.
#[derive(Debug, Clone)]
pub struct Shower {
    bundle: Arc<ApiBundleOwned>,
    ty: TypeOwned,
    /// None where the items are shown field by field.
    texts: Option<Texts>,
    classes: Vec<Rule<u8>>,
    severities: Vec<Rule<Severity>>,
    /// What the look says of fields, each with the path it is listed under.
    fields: Vec<(String, LookFieldOwned)>,
}

/// The texts of a look.
#[derive(Debug, Clone)]
struct Texts {
    line: Template,
    label: Template,
    title: Template,
    like: Template,
    key: Template,
    rows: Vec<(String, Template)>,
}

/// What the items get whose field at `path` is `value`.
#[derive(Debug, Clone)]
struct Rule<T> {
    path: Vec<String>,
    value: String,
    gives: T,
}

impl<T> Rule<T> {
    fn new(field: &str, value: String, gives: T) -> Self {
        Self { path: path_of(field), value, gives }
    }
}

/// An item with all its details.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// What it is. Without a look the name of its type.
    pub title: String,
    /// The kind of item it is among those of its track. Empty where the look does not say.
    pub like: String,
    /// What tells it among the items at the same time. Empty where the look does not say.
    ///
    /// Its numbers are as they are stored, whatever digits are asked for. One of more than 1024 characters is cut and
    /// ends in a hash of the whole.
    pub key: String,
    /// The rows of its details: those of the look, else one for each of [fields](Self::fields). Where not every field is
    /// among these, a last row `..` counts the others.
    pub rows: Vec<ShownRow>,
    /// Each field that is there with its value, those of nested structs by their path. The first 1024 of more.
    pub fields: Vec<ShownField>,
    /// How many fields are there beside [fields](Self::fields), also where the look has rows of its own.
    pub more_fields: usize,
}

/// A row of an item's details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownRow {
    /// Its name.
    pub name: String,
    /// What stands there, numbers with their units.
    pub text: String,
}

/// A field of an item, for the cell of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownField {
    /// Its path, empty for an item that is one value.
    pub path: String,
    /// Its name: that of the look, else its path.
    pub name: String,
    /// Its value.
    pub value: ShownValue,
    /// The unit of a number, without a prefix.
    pub unit: Option<String>,
}

/// The value of a field.
#[derive(Debug, Clone, PartialEq)]
pub enum ShownValue {
    /// A number in the unit of the field.
    Number(f64),
    /// A whole number, exact.
    Integer(i128),
    /// True or false.
    Flag(bool),
    /// A text, the name of a variant, or a value of several parts on one line.
    Text(String),
    /// Bytes.
    Bytes(Vec<u8>),
}

/// The fields met on the way through an item, by their paths.
#[derive(Default)]
struct Leaves<'a> {
    listed: Vec<(String, Leaf<'a>)>,
    /// How many came after [FIELDS_MAX].
    more: usize,
}

impl<'a> Leaves<'a> {
    fn add(&mut self, path: &str, leaf: Leaf<'a>) {
        if self.listed.len() < FIELDS_MAX {
            self.listed.push((path.to_owned(), leaf));
        } else {
            self.more += 1;
        }
    }
}

/// A field met on the way through an item.
enum Leaf<'a> {
    /// The variant of an enum, whose own fields follow.
    Variant(&'a str),
    /// A value.
    Value(Place<'a>),
}

impl Shower {
    /// Shows items of type `ty` of `bundle` by `look`, or field by field without one.
    ///
    /// Neither is trusted: the bundle and the look are checked here.
    ///
    /// # Errors
    ///
    /// A look that fails its check, a bundle that breaks a rule, and a type that the bundle does not define whole.
    pub fn new(bundle: Arc<ApiBundleOwned>, ty: TypeOwned, look: Option<LookOwned>) -> Result<Self, ShowError> {
        if let Some(look) = &look {
            check(look)?;
        }
        let bundle = ready(bundle, &ty)?;
        ty.get_in_line(&bundle).map_err(|cause| ShowError::Type(cause.into()))?;
        if let Some(skipped) = inline::skipped_reached(&ty, &bundle) {
            return Err(ShowError::Undefined(skipped.type_name));
        }
        let mut shower = Self {
            bundle,
            ty,
            texts: None,
            classes: Vec::new(),
            severities: Vec::new(),
            fields: Vec::new(),
        };
        if let Some(look) = look {
            shower.take(look);
        }
        Ok(shower)
    }

    /// Takes a look that passed its check.
    fn take(&mut self, look: LookOwned) {
        let texts = Texts {
            line: Template::new(&look.line),
            label: Template::new(&look.label),
            title: Template::new(&look.title),
            like: Template::new(&look.like),
            key: Template::new(&look.key),
            rows: look.rows.into_iter().map(|row| (row.name, Template::new(&row.text))).collect(),
        };
        self.classes = look.classes.into_iter().map(|of| Rule::new(&of.field, of.value, of.class)).collect();
        self.severities = look.severities.into_iter().map(|of| Rule::new(&of.field, of.value, of.severity)).collect();
        let listed = |told: &LookFieldOwned| known::listed(&self.ty, &path_of(&told.path), &self.bundle);
        self.fields = look.fields.into_iter().map(|told| (listed(&told), told)).collect();
        if self.knows_all(&texts) {
            self.texts = Some(texts);
        }
    }

    /// Whether the type of the items has every field that the look names.
    fn knows_all(&self, texts: &Texts) -> bool {
        let whole = [&texts.line, &texts.label, &texts.title, &texts.like, &texts.key];
        let of_texts = whole.into_iter().chain(texts.rows.iter().map(|(_, text)| text)).flat_map(Template::paths);
        let of_rules = self.classes.iter().map(|rule| rule.path.as_slice());
        let of_rules = of_rules.chain(self.severities.iter().map(|rule| rule.path.as_slice()));
        let told: Vec<_> = self.fields.iter().map(|(_, field)| path_of(&field.path)).collect();
        // each path once: a look may name one field in many texts
        let paths: BTreeSet<&[String]> = of_texts.chain(of_rules).chain(told.iter().map(Vec::as_slice)).collect();
        paths.into_iter().all(|path| known::has(&self.ty, path, &self.bundle))
    }

    /// Adds the item in one line to `out`, numbers to `digits` significant digits. For a lane: nothing else is made.
    ///
    /// # Errors
    ///
    /// Bytes that are no item of the type. `out` stays as it was.
    pub fn line(&self, payload: &[u8], digits: u8, out: &mut String) -> Result<(), ShowError> {
        let value = self.decode(payload)?;
        match &self.texts {
            Some(texts) => texts.line.write(self.item(&value), digits, out),
            None => self.write_fields(&value, (digits, usize::MAX), out),
        }
        Ok(())
    }

    /// Adds the short text of the item to `out`, for where its line does not fit.
    ///
    /// Without a look that is the name of its type and its first field. A look without a label adds nothing.
    ///
    /// # Errors
    ///
    /// Bytes that are no item of the type. `out` stays as it was.
    pub fn label(&self, payload: &[u8], digits: u8, out: &mut String) -> Result<(), ShowError> {
        let value = self.decode(payload)?;
        match &self.texts {
            Some(texts) => texts.label.write(self.item(&value), digits, out),
            None => self.write_fields(&value, (digits, 1), out),
        }
        Ok(())
    }

    /// Adds the kind of item it is among those of its track to `out`: [Shown::like], and nothing else is made.
    ///
    /// Adds nothing where the look does not say, or is not there.
    ///
    /// # Errors
    ///
    /// Bytes that are no item of the type. `out` stays as it was.
    pub fn like(&self, payload: &[u8], digits: u8, out: &mut String) -> Result<(), ShowError> {
        let value = self.decode(payload)?;
        if let Some(texts) = &self.texts {
            texts.like.write(self.item(&value), digits, out);
        }
        Ok(())
    }

    /// The class of the item, by which a lane colours it. 0 where the look names none.
    ///
    /// # Errors
    ///
    /// Bytes that are no item of the type.
    pub fn class(&self, payload: &[u8]) -> Result<u8, ShowError> {
        Ok(self.first(&self.classes, payload)?.unwrap_or(0))
    }

    /// How bad the item is. Only this makes it red.
    ///
    /// # Errors
    ///
    /// Bytes that are no item of the type.
    pub fn severity(&self, payload: &[u8]) -> Result<Severity, ShowError> {
        Ok(self.first(&self.severities, payload)?.unwrap_or(Severity::Normal))
    }

    /// The item with all its details, numbers in its texts to `digits` significant digits.
    ///
    /// # Errors
    ///
    /// Bytes that are no item of the type.
    pub fn show(&self, payload: &[u8], digits: u8) -> Result<Shown, ShowError> {
        let value = self.decode(payload)?;
        let item = self.item(&value);
        let mut leaves = Leaves::default();
        list_fields(item, &mut String::new(), 0, &mut leaves);
        let told = self.texts.as_ref();
        let text = |of: fn(&Texts) -> &Template| told.map(|texts| of(texts).text(item, digits)).unwrap_or_default();
        let rows = match told {
            Some(texts) if !texts.rows.is_empty() => {
                let there = texts.rows.iter().filter(|(_, text)| !text.is_absent(item));
                there.map(|(name, text)| ShownRow { name: name.clone(), text: text.text(item, digits) }).collect()
            }
            _ => {
                let more = (leaves.more > 0).then(|| ShownRow {
                    name: "..".to_owned(),
                    text: format!("{} more fields", leaves.more),
                });
                leaves.listed.iter().map(|(path, leaf)| self.row(path, leaf, digits)).chain(more).collect()
            }
        };
        let more_fields = leaves.more;
        Ok(Shown {
            title: if told.is_some() {
                text(|texts| &texts.title)
            } else {
                self.name(&value)
            },
            like: text(|texts| &texts.like),
            key: told.map(|texts| texts.key.key(item)).unwrap_or_default(),
            rows,
            fields: leaves.listed.into_iter().map(|(path, leaf)| self.field(path, &leaf, digits)).collect(),
            more_fields,
        })
    }

    /// What the field at a path measures, in plain words. None where the look does not say.
    pub fn about(&self, field: &str) -> Option<&str> {
        let (_, told) = self.fields.iter().find(|(listed, told)| told.path == field || listed == field)?;
        (!told.about.is_empty()).then_some(told.about.as_str())
    }

    /// Whether `payload` is an item of the type and nothing more: written anew, the item has the same bytes.
    ///
    /// # Errors
    ///
    /// Bytes that are no item of the type, or that hold more than one.
    pub fn check(&self, payload: &[u8]) -> Result<(), ShowError> {
        let anew = self.decode(payload)?.ser_shrink_wrap_dyn(&self.ty, &self.bundle);
        if anew.map_err(|cause| ShowError::Item(cause.into()))? == payload {
            Ok(())
        } else {
            Err(ShowError::Item("the item written anew has other bytes".into()))
        }
    }

    fn decode(&self, payload: &[u8]) -> Result<ValueOwned, ShowError> {
        match ValueOwned::des_shrink_wrap_dyn(payload, &self.ty, &self.bundle) {
            Ok(ValueOwned::Opaque(opaque)) => Err(ShowError::Undefined(opaque.type_name)),
            Ok(value) => Ok(value),
            Err(cause) => Err(ShowError::Item(cause.into())),
        }
    }

    fn item<'a>(&'a self, value: &'a ValueOwned) -> Place<'a> {
        Place::new(value, Some(&self.ty), &self.bundle)
    }

    /// What the first rule that fits the item gives.
    fn first<T: Copy>(&self, rules: &[Rule<T>], payload: &[u8]) -> Result<Option<T>, ShowError> {
        let value = self.decode(payload)?;
        let item = self.item(&value);
        let fits = |rule: &&Rule<T>| item.at(&rule.path).is_some_and(|at| at.is(&rule.value));
        Ok(rules.iter().find(fits).map(|rule| rule.gives))
    }

    /// The name of the item's variant or type. Empty for a type that has none, as a list.
    fn name(&self, value: &ValueOwned) -> String {
        let name = match (value, self.item(value).ty) {
            (ValueOwned::Enum { variant, .. }, _) => variant,
            (_, Some(TypeOwned::Struct(def))) => &def.ident,
            _ => return String::new(),
        };
        Plain(name).to_string()
    }

    /// Adds the item without a look: `Reading level=0.5 on=true`, its first `most` fields.
    fn write_fields(&self, value: &ValueOwned, (digits, most): (u8, usize), out: &mut String) {
        let item = self.item(value);
        let form = Form::usual(digits);
        let has_fields = matches!(value, ValueOwned::Struct { .. } | ValueOwned::Enum { .. });
        capped(out, TEXT_CHARS_MAX, |w| {
            if !has_fields || item.quantity().is_some() || item.count().is_some() {
                return write_value(w, item, form);
            }
            w.write_str(&self.name(value))?;
            for (name, field) in item.children().into_iter().take(most) {
                w.write_str(" ")?;
                if has_names(value) {
                    write!(w, "{}=", Plain(&name))?;
                }
                write_value(w, field, form.inner())?;
            }
            Ok(())
        });
    }

    /// The name of the field at `path`: that of the look, else the path.
    fn field_name(&self, path: &str) -> String {
        match self.fields.iter().find(|(listed, _)| listed == path) {
            Some((_, told)) => told.name.clone(),
            None if path.is_empty() => "value".to_owned(),
            None => Plain(path).to_string(),
        }
    }

    fn row(&self, path: &str, leaf: &Leaf<'_>, digits: u8) -> ShownRow {
        let mut text = String::new();
        capped(&mut text, TEXT_CHARS_MAX, |w| match leaf {
            Leaf::Variant(name) => write!(w, "{}", Plain(name)),
            Leaf::Value(at) => write_value(w, *at, Form::usual(digits)),
        });
        ShownRow { name: self.field_name(path), text }
    }

    fn field(&self, path: String, leaf: &Leaf<'_>, digits: u8) -> ShownField {
        let (value, unit) = match leaf {
            Leaf::Variant(name) => (ShownValue::Text(Plain(name).to_string()), None),
            Leaf::Value(at) => value_of(*at, digits),
        };
        ShownField { name: self.field_name(&path), path, value, unit }
    }
}

/// Whether the look can be used.
fn check(look: &LookOwned) -> Result<(), LookError> {
    let bytes = look.to_ww_bytes_owned()?;
    Look::from_ww_bytes(&bytes)?.check()
}

/// The bundle checked, with the arguments of the generic types that `ty` uses filled in.
fn ready(bundle: Arc<ApiBundleOwned>, ty: &TypeOwned) -> Result<Arc<ApiBundleOwned>, ShowError> {
    generics::validate(&bundle).map_err(|cause| ShowError::Bundle(cause.into()))?;
    if !known::has_generic_use(ty, &bundle) {
        return Ok(bundle);
    }
    let mut filled = Arc::unwrap_or_clone(bundle);
    generics::instantiate(&mut filled).map_err(|cause| ShowError::Bundle(cause.into()))?;
    generics::validate(&filled).map_err(|cause| ShowError::Bundle(cause.into()))?;
    Ok(Arc::new(filled))
}

/// Adds the fields of `at` that are there to `out`, by their paths under `path`.
fn list_fields<'a>(at: Place<'a>, path: &mut String, depth: usize, out: &mut Leaves<'a>) {
    let Some(at) = at.open() else {
        return;
    };
    let is_one = at.quantity().is_some() || at.count().is_some() || depth >= DEPTH_MAX;
    match at.value {
        ValueOwned::Struct { .. } if !is_one => {}
        ValueOwned::Enum { variant, .. } if !is_one => out.add(path, Leaf::Variant(variant)),
        _ => {
            out.add(path, Leaf::Value(at));
            return;
        }
    }
    let base = path.len();
    for (name, field) in at.children() {
        if base > 0 {
            path.push('.');
        }
        path.push_str(&name);
        list_fields(field, path, depth + 1, out);
        path.truncate(base);
    }
}

/// The value of a field with its unit. One of several parts is a text of all its elements, its numbers to `digits` significant digits.
fn value_of(at: Place<'_>, digits: u8) -> (ShownValue, Option<String>) {
    if let Some(q) = at.quantity() {
        let unit = Plain(&q.symbol()).to_string();
        return (number_of(&q), (!unit.is_empty()).then_some(unit));
    }
    let whole = |whole: Option<i128>, number: f64| whole.map_or(ShownValue::Number(number), ShownValue::Integer);
    if let Some(count) = at.count() {
        return (whole(count.value.to_i128(), count.value.to_f64()), None);
    }
    let value = match at.value {
        ValueOwned::Bool(on) => ShownValue::Flag(*on),
        ValueOwned::Numeric(n) => whole(n.to_i128(), n.to_f64()),
        _ => {
            if let Some(bytes) = at.bytes() {
                ShownValue::Bytes(bytes)
            } else {
                let mut text = String::new();
                capped(&mut text, VALUE_CHARS_MAX, |w| write_value(w, at, Form::usual(digits).in_full()));
                ShownValue::Text(text)
            }
        }
    };
    (value, None)
}

/// The number of a quantity in its unit, exact where whole numbers of the unit itself are stored.
fn number_of(q: &DynQuantity) -> ShownValue {
    let is_exact = q.origin.is_none() && q.prefix == DynPrefix::UNIT;
    match q.value.to_i128() {
        Some(whole) if is_exact => ShownValue::Integer(whole),
        _ => ShownValue::Number(q.to_f64()),
    }
}
