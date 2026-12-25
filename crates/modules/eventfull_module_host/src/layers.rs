//! The settings of a group over their layers, field by field: this use over the project over the program over the
//! module's defaults.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use eventfull_module_api::{INITIAL_MAX, misleads};
use serde_json::{Map, Value as Json};
use ww_json::toml_edit::{InlineTable, Item, Table, TableLike, Value as Toml};
use ww_json::{Codec, ErrorKind, JsonError};
use ww_self::{FieldOwned, FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned};

use crate::GroupModel;
use crate::model::{UNSET_TO_NONE, USE_PARENT, memory};

/// The fields of a struct's value, by name.
type Named = [(String, ValueOwned)];

/// The longest text of one layer, in bytes.
const LAYER_MAX: usize = 256 << 10;
/// The most levels of objects and lists in one layer, its own object counted.
const DEPTH_MAX: usize = 32;
/// The most memory the values of one group take while its layers are merged, in bytes.
///
/// A few bytes of a layer can ask for a large default, and each field is within the limit of one decode by itself.
const VALUES_MAX: usize = 16 << 20;
/// The longest text of all groups, in bytes.
const GROUPS_TEXT_MAX: usize = 4 << 20;
/// The most characters of [Dropped::field].
const FIELD_SHOWN_MAX: usize = 256;
/// The most characters of [Dropped::why]: a codec's error lists every variant of an enum.
pub(crate) const WHY_SHOWN_MAX: usize = 512;
/// What a number, a date or a truth value counts for in the length of a TOML layer, in bytes.
const SCALAR_BYTES: usize = 8;

/// Where a field's value is from, the weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// The module's own default.
    Module,
    /// The program's settings.
    Program,
    /// The project.
    Project,
    /// This one use.
    Use,
}

/// The fields one layer sets of a group. A field it does not name comes from the layer below.
#[derive(Debug, Clone, Copy)]
pub struct Layer<'a> {
    /// Which layer.
    pub source: Source,
    /// Its text.
    pub text: LayerText<'a>,
}

/// The text of a layer.
#[derive(Debug, Clone, Copy)]
pub enum LayerText<'a> {
    /// A table of the program's settings file.
    Toml(&'a Table),
    /// A JSON object, in a project or a command.
    Json(&'a str),
}

/// The settings of a group with every layer taken in.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Merged {
    /// The value.
    pub value: ValueOwned,
    /// Its wire bytes, as a request to the module carries them.
    pub bytes: Vec<u8>,
    /// Where each field is from, by its path: `limits.rows`. A field without an entry has the module's default. A
    /// struct of fields set as a whole has an entry itself and one for each of its fields.
    pub from: BTreeMap<String, Source>,
    /// The fields a layer names that did not count.
    pub dropped: Vec<Dropped>,
}

/// A field a layer names that the module does not have, or whose value it does not take. It stays in its text until
/// the person changes the group there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The layer.
    pub source: Source,
    /// The field's path.
    pub field: String,
    /// What is wrong, for the person.
    pub why: String,
}

impl GroupModel {
    /// The settings of the group with `layers` over the module's defaults, given weakest first.
    ///
    /// # Errors
    ///
    /// A layer that is not an object of fields, is too long or nested too deep, layers out of order, or settings that are
    /// longer than [INITIAL_MAX] together. A single wrong field is [Dropped] instead, and so is one that would take the
    /// values past 16 MiB of memory.
    pub fn merge(&self, layers: &[Layer<'_>]) -> Result<Merged, LayerError> {
        for pair in layers.windows(2) {
            if let [below, above] = pair
                && above.source <= below.source
            {
                return Err(LayerError::Order { source: above.source });
            }
        }
        let mut value = self.defaults().clone();
        let mut from = BTreeMap::new();
        let mut dropped = vec![];
        for layer in layers {
            self.take(layer, &mut value, &mut from, &mut dropped)?;
        }
        let (bytes, value) = self.settle_group(&value)?;
        Ok(Merged { value, bytes, from, dropped })
    }

    /// Changes `table`, the group's in the program's settings file, so that it gives `value` over `below`. Comments
    /// and fields that don't change stay as written. Fields the module no longer has are removed. An optional struct that
    /// did not count as written, as one without a field it needs, stays while the setting stays unset.
    ///
    /// # Errors
    ///
    /// A `value` or `below` that is not of the group or longer than [INITIAL_MAX], or a table too long or nested too
    /// deep. `table` is unchanged then.
    pub fn write_toml(&self, table: &mut Table, below: &ValueOwned, value: &ValueOwned) -> Result<(), LayerError> {
        let source = Source::Program;
        measure(source, table)?;
        let (_, below) = self.settle_group(below)?;
        let (_, mut value) = self.settle_group(value)?;
        let mut next = table.clone();
        let mut unread = vec![];
        if let Some(defs) = struct_fields(self, self.ty()) {
            let mut before = below.clone();
            let layer = Layer { source, text: LayerText::Toml(table) };
            self.take(&layer, &mut before, &mut BTreeMap::new(), &mut vec![])?;
            // the codec compares bytes, and would write a field again whose number only has another type
            self.keep_same(self.ty(), &before, &mut value);
            if let (Some(before), Some(value)) = (named(&before), named(&value)) {
                self.hide_unread(&mut next, defs, (before, value), &mut vec![], &mut unread)?;
            }
            self.remove_unknown(&mut next, defs);
        }
        self.codec("settings")
            .write_onto(&mut next, &below, &value, self.ty())
            .map_err(LayerError::encode)?;
        self.check_back(&below, &Layer { source, text: LayerText::Toml(&next) }, &value)?;
        for (path, item) in unread {
            put_back(&mut next, &path, item);
        }
        measure(source, &next)?;
        *table = next;
        Ok(())
    }

    /// The JSON object that gives `value` over `below`: only the fields that differ, in the order of the module.
    /// `None`: there is nothing to write.
    ///
    /// `text` is the object that this one replaces, `None` for a new one. An optional struct in it that did not count, as
    /// one without a field it needs, stays with the same content while the setting stays unset. The other fields that [merge](Self::merge) names
    /// as [Dropped] are left out.
    ///
    /// # Errors
    ///
    /// A `value` or `below` that is not of the group or longer than [INITIAL_MAX], or a `text` or a new object that is no
    /// layer: too long or nested too deep.
    pub fn write_json(&self, text: Option<&str>, below: &ValueOwned, value: &ValueOwned) -> Result<Option<String>, LayerError> {
        let source = Source::Project;
        let (_, below) = self.settle_group(below)?;
        let (_, value) = self.settle_group(value)?;
        let mut written = self.difference(self.ty(), &below, &value)?;
        if let Some(json) = &written {
            let text = json.to_string();
            self.check_back(&below, &Layer { source, text: LayerText::Json(&text) }, &value)?;
        }
        if let Some(text) = text {
            let mut before = below;
            self.take(&Layer { source, text: LayerText::Json(text) }, &mut before, &mut BTreeMap::new(), &mut vec![])?;
            written = self.with_unread(self.ty(), &json_object(source, text)?, (&before, &value), written);
        }
        let Some(json) = written else { return Ok(None) };
        let text = json.to_string();
        // what stays and what is new can be too long together
        json_object(source, &text)?;
        Ok(Some(text))
    }

    /// Takes the fields of `layer` onto `value`.
    fn take(
        &self,
        layer: &Layer<'_>,
        value: &mut ValueOwned,
        from: &mut BTreeMap<String, Source>,
        dropped: &mut Vec<Dropped>,
    ) -> Result<(), LayerError> {
        let source = layer.source;
        let left = VALUES_MAX.saturating_sub(memory(value));
        let mut walk = Walk { model: self, source, left, from, dropped };
        match layer.text {
            LayerText::Toml(table) => {
                measure(source, table)?;
                walk.group(value, table.iter().map(|(name, item)| (name, Node::Toml(item))).collect());
            }
            LayerText::Json(text) => {
                let object = json_object(source, text)?;
                walk.group(value, object.iter().map(|(name, json)| (name.as_str(), Node::Json(json))).collect());
            }
        }
        Ok(())
    }

    /// Refuses a written `layer` that does not give `wanted` over `below`: a value without a text of its own, such as an
    /// option of an option.
    fn check_back(&self, below: &ValueOwned, layer: &Layer<'_>, wanted: &ValueOwned) -> Result<(), LayerError> {
        let mut value = below.clone();
        let mut dropped = vec![];
        self.take(layer, &mut value, &mut BTreeMap::new(), &mut dropped)?;
        if let Some(dropped) = dropped.first() {
            return Err(LayerError::encode(format!("`{}` can't be written: {}", dropped.field, dropped.why)));
        }
        let (_, read) = self.settle_group(&value)?;
        if self.same(self.ty(), &read, wanted) {
            Ok(())
        } else {
            Err(LayerError::encode("the value has no text that gives it back"))
        }
    }

    /// The JSON of what differs between two values of `ty`.
    fn difference(&self, ty: &TypeOwned, below: &ValueOwned, value: &ValueOwned) -> Result<Option<Json>, LayerError> {
        if self.same(ty, below, value) {
            return Ok(None);
        }
        let (Some(defs), Some(old), Some(new)) = (object_fields(self, ty), named(below), named(value)) else {
            return self.codec("settings").to_json(value, ty).map(Some).map_err(LayerError::encode);
        };
        let mut object = Map::new();
        for (name, def) in known_fields(defs) {
            if let (Some(old), Some(new)) = (field_value(old, name), field_value(new, name))
                && let Some(json) = self.difference(&def.ty, old, new)?
            {
                object.insert(name.to_owned(), json);
            }
        }
        Ok(Some(Json::Object(object)))
    }

    /// `written`, the new JSON of a value of `ty`, with the optional structs of `old`, its JSON so far, that did not count
    /// and that stay unset. `values` are the value as `old` gives it and as wanted.
    fn with_unread(
        &self,
        ty: &TypeOwned,
        old: &Map<String, Json>,
        values: (&ValueOwned, &ValueOwned),
        written: Option<Json>,
    ) -> Option<Json> {
        if matches!(values, (ValueOwned::Option(None), ValueOwned::Option(None))) {
            let is_struct = option_of(self, ty).is_some_and(|inner| object_struct(self, inner).is_some());
            return if is_struct { Some(Json::Object(old.clone())) } else { written };
        }
        let (Some(defs), Some(before), Some(wanted)) = (object_fields(self, ty), named(values.0), named(values.1)) else {
            return written;
        };
        let is_new = written.is_none();
        let mut fields = match written {
            None => Map::new(),
            Some(Json::Object(fields)) => fields,
            other => return other,
        };
        // made anew, so that all fields are in the order of the module
        let mut object = Map::new();
        for (name, def) in known_fields(defs) {
            let mut json = fields.remove(name);
            if let (Some(Json::Object(old)), Some(before), Some(wanted)) =
                (old.get(name), field_value(before, name), field_value(wanted, name))
            {
                json = self.with_unread(&def.ty, old, (before, wanted), json);
            }
            if let Some(json) = json {
                object.insert(name.to_owned(), json);
            }
        }
        (!is_new || !object.is_empty()).then_some(Json::Object(object))
    }

    /// Gives each field of `value` that means [the same](Self::same) as in `known` the very value it has there.
    fn keep_same(&self, ty: &TypeOwned, known: &ValueOwned, value: &mut ValueOwned) {
        if self.same(ty, known, value) {
            value.clone_from(known);
        } else if let (Some(defs), Some(known), Some(values)) = (object_fields(self, ty), named(known), named_mut(value)) {
            for (name, def) in known_fields(defs) {
                if let Some(known) = field_value(known, name)
                    && let Some((_, value)) = values.iter_mut().find(|(field, _)| field == name)
                {
                    self.keep_same(&def.ty, known, value);
                }
            }
        }
    }

    /// Whether two values of `ty` mean the same. Their bytes may differ: a quantity carries the type of its number, and
    /// text reads back into the narrowest one. A float that is no number is the same as another one.
    fn same(&self, ty: &TypeOwned, a: &ValueOwned, b: &ValueOwned) -> bool {
        if a == b {
            return true;
        }
        let Ok(ty) = ty.get_in_line(self.bundle()) else { return false };
        match (ty, a, b) {
            (TypeOwned::Box(inner) | TypeOwned::MaxLen { ty: inner, .. }, _, _) => self.same(inner, a, b),
            (TypeOwned::Option { some_ty }, ValueOwned::Option(Some(a)), ValueOwned::Option(Some(b))) => self.same(some_ty, a, b),
            (TypeOwned::Result { ok_ty, .. }, ValueOwned::Result(Ok(a)), ValueOwned::Result(Ok(b))) => self.same(ok_ty, a, b),
            (TypeOwned::Result { err_ty, .. }, ValueOwned::Result(Err(a)), ValueOwned::Result(Err(b))) => self.same(err_ty, a, b),
            (TypeOwned::Vec(item) | TypeOwned::Series(item), ValueOwned::Vec(a), ValueOwned::Vec(b))
            | (TypeOwned::Array { ty: item, .. }, ValueOwned::Array(a), ValueOwned::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| self.same(item, a, b))
            }
            (TypeOwned::Tuple(types), ValueOwned::Tuple(a), ValueOwned::Tuple(b)) => {
                a.len() == b.len() && a.len() == types.len() && types.iter().zip(a.iter().zip(b)).all(|(ty, (a, b))| self.same(ty, a, b))
            }
            (TypeOwned::Struct(item), ValueOwned::Struct { fields: a_fields }, ValueOwned::Struct { fields: b_fields }) => {
                self.same_fields(&item.fields, a_fields, b_fields) || self.same_quantity(ty, a, b)
            }
            (TypeOwned::Enum(item), ValueOwned::Enum { variant, fields: a }, ValueOwned::Enum { variant: b_variant, fields: b }) => {
                let def = item.variants.iter().find(|def| def.ident == *variant);
                variant == b_variant && def.is_some_and(|def| self.same_fields(&def.fields, a, b))
            }
            (_, ValueOwned::Numeric(a), ValueOwned::Numeric(b)) => {
                a.is_float() && b.is_float() && a.to_f64().is_nan() && b.to_f64().is_nan()
            }
            _ => false,
        }
    }

    /// [Self::same] of the fields of a struct or a variant.
    fn same_fields(&self, defs: &FieldsOwned, a: &FieldsValueOwned, b: &FieldsValueOwned) -> bool {
        match (defs, a, b) {
            (FieldsOwned::Named(defs), FieldsValueOwned::Named(a), FieldsValueOwned::Named(b)) => {
                known_fields(defs).all(|(name, def)| match (field_value(a, name), field_value(b, name)) {
                    (Some(a), Some(b)) => self.same(&def.ty, a, b),
                    (a, b) => a.is_none() && b.is_none(),
                })
            }
            (FieldsOwned::Unnamed(defs), FieldsValueOwned::Unnamed(a), FieldsValueOwned::Unnamed(b)) => {
                a.len() == b.len()
                    && a.len() == defs.len()
                    && defs.iter().zip(a.iter().zip(b)).all(|(def, (a, b))| self.same(&def.ty, a, b))
            }
            _ => false,
        }
    }

    /// Whether two values of a struct are the same text, as two of a quantity can be: `5 ms`.
    fn same_quantity(&self, ty: &TypeOwned, a: &ValueOwned, b: &ValueOwned) -> bool {
        let codec = self.codec("settings");
        matches!((codec.to_json(a, ty), codec.to_json(b, ty)), (Ok(Json::String(a)), Ok(Json::String(b))) if a == b)
    }

    /// Puts [UNSET_TO_NONE] in place of each optional struct in `table` that did not count and that stays unset, and
    /// moves what stood there to `unread`. `values` are the fields as the table gives them now and as wanted, `path`
    /// is the way to `table`.
    fn hide_unread(
        &self,
        table: &mut dyn TableLike,
        defs: &[FieldOwned],
        values: (&Named, &Named),
        path: &mut Vec<String>,
        unread: &mut Vec<(Vec<String>, Item)>,
    ) -> Result<(), LayerError> {
        if path.len() > DEPTH_MAX {
            return Err(LayerError::TooDeep { source: Source::Program });
        }
        for (name, def) in known_fields(defs) {
            let (Some(before), Some(wanted)) = (field_value(values.0, name), field_value(values.1, name)) else {
                continue;
            };
            let Some(item) = table.get_mut(name).filter(|item| item.is_table_like() && Node::Toml(item).marker().is_none()) else {
                continue;
            };
            path.push(name.to_owned());
            let is_unset = matches!((before, wanted), (ValueOwned::Option(None), ValueOwned::Option(None)));
            if is_unset && option_of(self, &def.ty).is_some_and(|inner| object_struct(self, inner).is_some()) {
                let mut marker = InlineTable::new();
                marker.insert(UNSET_TO_NONE, true.into());
                unread.push((path.clone(), std::mem::replace(item, Item::Value(Toml::InlineTable(marker)))));
            } else if let (Some(defs), Some(before), Some(wanted)) = (object_fields(self, &def.ty), named(before), named(wanted))
                && let Some(sub) = item.as_table_like_mut()
            {
                self.hide_unread(sub, defs, (before, wanted), path, unread)?;
            }
            path.pop();
        }
        Ok(())
    }

    /// Removes the keys of `table` that are none of `defs`, in the tables of nested structs too.
    fn remove_unknown(&self, table: &mut dyn TableLike, defs: &[FieldOwned]) {
        let known: BTreeSet<&str> = known_fields(defs).map(|(name, _)| name).collect();
        let unknown: Vec<String> = table.iter().map(|(name, _)| name).filter(|name| !known.contains(name)).map(str::to_owned).collect();
        for name in unknown {
            table.remove(&name);
        }
        for (name, def) in known_fields(defs) {
            if let Some(inner) = struct_fields(self, without_option(self, &def.ty))
                && let Some(item) = table.get_mut(name)
                && Node::Toml(item).marker().is_none()
                && let Some(sub) = item.as_table_like_mut()
            {
                self.remove_unknown(sub, inner);
            }
        }
    }

    /// The codec of the group's types, its errors with paths from `root`. A quantity needs its unit: `5` could be
    /// seconds or milliseconds.
    fn codec<'a>(&'a self, root: &'a str) -> Codec<'a> {
        Codec::new(self.bundle()).strict_units().root(root)
    }

    /// [Self::settle] of the whole group, whose bytes a request to the module has room for.
    fn settle_group(&self, value: &ValueOwned) -> Result<(Vec<u8>, ValueOwned), LayerError> {
        let settled = self.settle(value, self.ty()).map_err(LayerError::encode)?;
        if settled.0.len() > INITIAL_MAX {
            return Err(LayerError::ValuesTooLong);
        }
        Ok(settled)
    }

    /// The wire bytes of a value of `ty`, and the value as the module reads it: every field there, those left out with
    /// their defaults.
    fn settle(&self, value: &ValueOwned, ty: &TypeOwned) -> Result<(Vec<u8>, ValueOwned), String> {
        let bytes = value.ser_shrink_wrap_dyn(ty, self.bundle()).map_err(|cause| cause.to_string())?;
        let value = ValueOwned::des_shrink_wrap_dyn(&bytes, ty, self.bundle()).map_err(|cause| cause.to_string())?;
        Ok((bytes, value))
    }
}

/// The fields of `ty` when it is a struct of named fields, boxes looked through.
fn struct_fields<'m>(model: &'m GroupModel, ty: &'m TypeOwned) -> Option<&'m [FieldOwned]> {
    match ty.get_in_line(model.bundle()).ok()? {
        TypeOwned::Box(inner) => struct_fields(model, inner),
        TypeOwned::Struct(item) => match &item.fields {
            FieldsOwned::Named(fields) => Some(fields),
            _ => None,
        },
        _ => None,
    }
}

/// What `ty` is an option of, else `ty`. A box is not looked through: an option in a box is read and written whole.
fn without_option<'m>(model: &'m GroupModel, ty: &'m TypeOwned) -> &'m TypeOwned {
    match ty.get_in_line(model.bundle()) {
        Ok(TypeOwned::Option { some_ty }) => some_ty,
        _ => ty,
    }
}

/// What `ty` is an option of, boxes looked through: a value of it can be unset.
fn option_of<'m>(model: &'m GroupModel, ty: &'m TypeOwned) -> Option<&'m TypeOwned> {
    match ty.get_in_line(model.bundle()).ok()? {
        TypeOwned::Box(inner) => option_of(model, inner),
        TypeOwned::Option { some_ty } => Some(some_ty),
        _ => None,
    }
}

/// The fields of `ty` when it is a struct whose text is an object. A quantity is a struct too, but its text is `5 ms`.
fn object_struct<'m>(model: &'m GroupModel, ty: &'m TypeOwned) -> Option<&'m [FieldOwned]> {
    let defs = struct_fields(model, ty)?;
    match model.codec("settings").from_json(&Json::Object(Map::new()), ty) {
        Ok(_) => Some(defs),
        // an object is right, only not an empty one
        Err(cause) if matches!(cause.kind, ErrorKind::MissingField { .. }) => Some(defs),
        Err(_) => None,
    }
}

/// The fields of `ty` when a layer sets them one by one: it is an [object_struct] or an option of one.
pub(crate) fn object_fields<'m>(model: &'m GroupModel, ty: &'m TypeOwned) -> Option<&'m [FieldOwned]> {
    object_struct(model, without_option(model, ty))
}

/// Sets the item at `path` in `table` again, which [GroupModel::write_toml] took out. The tables on the way are still
/// there: only a struct that has a value before and after is on it.
fn put_back(table: &mut dyn TableLike, path: &[String], item: Item) {
    let Some((name, way)) = path.split_first() else { return };
    let Some(slot) = table.get_mut(name) else { return };
    if way.is_empty() {
        *slot = item;
    } else if let Some(sub) = slot.as_table_like_mut() {
        put_back(sub, way, item);
    }
}

/// The named fields of a struct, or of the struct an option has.
fn named(value: &ValueOwned) -> Option<&Vec<(String, ValueOwned)>> {
    let value = match value {
        ValueOwned::Option(Some(inner)) => inner.as_ref(),
        value => value,
    };
    match value {
        ValueOwned::Struct { fields: FieldsValueOwned::Named(fields) } => Some(fields),
        _ => None,
    }
}

/// [named], to change them.
fn named_mut(value: &mut ValueOwned) -> Option<&mut Vec<(String, ValueOwned)>> {
    let value = match value {
        ValueOwned::Option(Some(inner)) => inner.as_mut(),
        value => value,
    };
    match value {
        ValueOwned::Struct { fields: FieldsValueOwned::Named(fields) } => Some(fields),
        _ => None,
    }
}

/// The value of the field `name`.
fn field_value<'v>(values: &'v [(String, ValueOwned)], name: &str) -> Option<&'v ValueOwned> {
    values.iter().find(|(known, _)| known == name).map(|(_, value)| value)
}

/// The fields a value has, by name: a relocated flag is none.
fn known_fields(defs: &[FieldOwned]) -> impl Iterator<Item = (&str, &FieldOwned)> {
    defs.iter().filter(|def| !def.is_flag()).filter_map(|def| Some((def.ident.as_deref()?, def)))
}

/// What a layer has for a field.
#[derive(Clone, Copy)]
enum Node<'a> {
    /// In a project or a command.
    Json(&'a Json),
    /// In the program's settings file.
    Toml(&'a Item),
}

impl<'a> Node<'a> {
    /// The fields of an object or a table.
    fn members(self) -> Option<Vec<(&'a str, Self)>> {
        match self {
            Self::Json(json) => Some(json.as_object()?.iter().map(|(name, json)| (name.as_str(), Self::Json(json))).collect()),
            Self::Toml(item) => Some(item.as_table_like()?.iter().map(|(name, item)| (name, Self::Toml(item))).collect()),
        }
    }

    /// [UNSET_TO_NONE] or [USE_PARENT] for a table of that one key, set to `true`. JSON has `null` and needs neither.
    fn marker(self) -> Option<&'static str> {
        let Self::Toml(item) = self else { return None };
        let table = item.as_table_like()?;
        let (name, item) = table.iter().next()?;
        if table.len() != 1 || item.as_bool() != Some(true) {
            return None;
        }
        [UNSET_TO_NONE, USE_PARENT].into_iter().find(|marker| *marker == name)
    }

    /// The value of `ty` it is.
    fn decode(self, codec: &Codec<'_>, ty: &TypeOwned) -> Result<ValueOwned, JsonError> {
        match self {
            Self::Json(json) => codec.from_json(json, ty),
            Self::Toml(item) => codec.from_toml(item, ty),
        }
    }
}

/// One layer on its way onto a value. Its depth is bounded by [DEPTH_MAX].
struct Walk<'w> {
    /// The group.
    model: &'w GroupModel,
    /// The layer.
    source: Source,
    /// What the values may still take of [VALUES_MAX].
    left: usize,
    /// See [Merged::from].
    from: &'w mut BTreeMap<String, Source>,
    /// See [Merged::dropped].
    dropped: &'w mut Vec<Dropped>,
}

impl<'w> Walk<'w> {
    /// Takes the members of the layer onto the group's value.
    fn group(&mut self, value: &mut ValueOwned, members: Vec<(&str, Node<'_>)>) {
        let model: &'w GroupModel = self.model;
        if let Some(defs) = struct_fields(model, model.ty())
            && let Some(values) = named_mut(value)
        {
            self.fields(defs, values, members, "");
        }
    }

    /// Takes `members` onto the fields at `path`, each on its own: a wrong one is dropped, the others count.
    fn fields(&mut self, defs: &'w [FieldOwned], values: &mut [(String, ValueOwned)], members: Vec<(&str, Node<'_>)>, path: &str) {
        let known: BTreeMap<&str, (usize, &'w FieldOwned)> =
            known_fields(defs).enumerate().map(|(at, (name, def))| (name, (at, def))).collect();
        for (name, node) in members {
            let path = join(path, name);
            let Some(&(at, def)) = known.get(name) else {
                self.drop_field(&path, "the module has no such setting");
                continue;
            };
            // a value read from bytes has its fields in the order of the struct: the search is for a sparse one
            let is_there = values.get(at).is_some_and(|(found, _)| found == name);
            let at = if is_there {
                Some(at)
            } else {
                values.iter().position(|(found, _)| found == name)
            };
            match at.and_then(|at| values.get_mut(at)) {
                Some((_, value)) => self.field(&def.ty, value, node, &path),
                None => self.drop_field(&path, "the module gave no value of this setting"),
            }
        }
    }

    /// Takes `node` onto the field at `path`.
    fn field(&mut self, ty: &'w TypeOwned, value: &mut ValueOwned, node: Node<'_>, path: &str) {
        let model: &'w GroupModel = self.model;
        if node.marker().is_none()
            && let Some(members) = node.members()
            && let Some(defs) = object_fields(model, ty)
            && let Some(values) = named_mut(value)
        {
            return self.fields(defs, values, members, path);
        }
        let left = self.left;
        // the new value takes the place of this one
        self.left = left.saturating_add(memory(value));
        if let Some(new) = self.fresh(ty, node, path) {
            *value = new;
            self.came_from(ty, value, path);
        } else {
            self.left = left;
        }
    }

    /// The value of `ty` that `node` gives by itself, for a field that has none below. `None`: it gives none, and a wrong
    /// one is noted.
    fn fresh(&mut self, ty: &'w TypeOwned, node: Node<'_>, path: &str) -> Option<ValueOwned> {
        let model: &'w GroupModel = self.model;
        let some_ty = option_of(model, ty);
        match node.marker() {
            Some(USE_PARENT) => return None,
            Some(_) if some_ty.is_some() => return self.keep(ValueOwned::Option(None), path),
            Some(_) => {
                self.drop_field(path, "this setting always has a value, so it can't be unset");
                return None;
            }
            None => {}
        }
        let read = if let Some(members) = node.members()
            && let Some(defs) = object_struct(model, some_ty.unwrap_or(ty))
        {
            let left = self.left;
            let fields = self.fresh_fields(defs, members, path);
            // the struct is counted as a whole, its fields with it
            self.left = left;
            let fields = FieldsValueOwned::Named(fields?);
            let built = ValueOwned::Struct { fields };
            let value = if some_ty.is_some() {
                ValueOwned::Option(Some(Box::new(built)))
            } else {
                built
            };
            model.settle(&value, ty).map(|(_, value)| value)
        } else {
            self.decode(ty, node, path)
        };
        match read {
            Ok(value) => self.keep(value, path),
            Err(why) => {
                self.drop_field(path, &why);
                None
            }
        }
    }

    /// `value` with its memory counted. `None`: there is no room for it, which is noted.
    fn keep(&mut self, value: ValueOwned, path: &str) -> Option<ValueOwned> {
        if let Some(left) = self.left.checked_sub(memory(&value)) {
            self.left = left;
            return Some(value);
        }
        self.drop_field(path, &format!("the settings would take more than {} MiB of memory", VALUES_MAX >> 20));
        None
    }

    /// The fields of a struct at `path` that `members` give, each on its own: a wrong one is dropped, the others count.
    /// `None`: one is missing that has no default, so there is no struct.
    fn fresh_fields(&mut self, defs: &'w [FieldOwned], members: Vec<(&str, Node<'_>)>, path: &str) -> Option<Vec<(String, ValueOwned)>> {
        let known: BTreeMap<&str, &'w FieldOwned> = known_fields(defs).collect();
        let mut values = vec![];
        for (name, node) in members {
            let path = join(path, name);
            if let Some(def) = known.get(name) {
                if let Some(value) = self.fresh(&def.ty, node, &path) {
                    values.push((name.to_owned(), value));
                }
            } else {
                self.drop_field(&path, "the module has no such setting");
            }
        }
        for (name, def) in known_fields(defs) {
            if def.default.is_some() || field_value(&values, name).is_some() {
                continue;
            }
            if option_of(self.model, &def.ty).is_none() {
                self.drop_field(path, &format!("`{name}` is missing or wrong, and it has no default"));
                return None;
            }
            values.push((name.to_owned(), ValueOwned::Option(None)));
        }
        Some(values)
    }

    /// The value of `ty` that `node` is, or what is wrong with it. It is written and read once, so that a value the
    /// wire does not take costs this field only.
    fn decode(&self, ty: &TypeOwned, node: Node<'_>, path: &str) -> Result<ValueOwned, String> {
        let value = node.decode(&self.model.codec(path), ty).map_err(|cause| {
            if cause.path.steps.is_empty() {
                cause.kind.to_string()
            } else {
                cause.to_string()
            }
        })?;
        self.model.settle(&value, ty).map(|(_, value)| value)
    }

    /// Notes that this layer set the whole of `value` at `path`.
    fn came_from(&mut self, ty: &'w TypeOwned, value: &ValueOwned, path: &str) {
        if struct_fields(self.model, without_option(self.model, ty)).is_some() {
            let below = join(path, "");
            self.from.retain(|at, _| !at.starts_with(&below));
        }
        self.note_source(ty, value, path);
    }

    /// Notes this layer for `path` and for every field of a struct there.
    fn note_source(&mut self, ty: &'w TypeOwned, value: &ValueOwned, path: &str) {
        self.from.insert(path.to_owned(), self.source);
        if let Some(defs) = object_fields(self.model, ty)
            && let Some(values) = named(value)
        {
            for (name, def) in known_fields(defs) {
                if let Some(value) = field_value(values, name) {
                    self.note_source(&def.ty, value, &join(path, name));
                }
            }
        }
    }

    /// Leaves the field at `path` out.
    fn drop_field(&mut self, path: &str, why: &str) {
        self.dropped.push(Dropped {
            source: self.source,
            field: shown(path, FIELD_SHOWN_MAX),
            why: shown(why, WHY_SHOWN_MAX),
        });
    }
}

/// The path of the field `name` of the struct at `path`, empty for the group itself.
fn join(path: &str, name: &str) -> String {
    if path.is_empty() {
        name.to_owned()
    } else {
        format!("{path}.{name}")
    }
}

/// `text`, which may hold anything a file has, as one line of at most `max` characters, none of which [misleads].
pub(crate) fn shown(text: &str, max: usize) -> String {
    let mut chars = text.chars().map(|c| if misleads(c) { ' ' } else { c });
    let mut shown: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        shown.push_str("...");
    }
    shown
}

/// The object a JSON layer is, within the limits.
fn json_object(source: Source, text: &str) -> Result<Map<String, Json>, LayerError> {
    if text.len() > LAYER_MAX {
        return Err(LayerError::TooLong { source });
    }
    if json_depth(text) > DEPTH_MAX {
        return Err(LayerError::TooDeep { source });
    }
    match serde_json::from_str(text) {
        Ok(Json::Object(object)) => Ok(object),
        Ok(_) => Err(LayerError::NotFields { source, why: "it is not a JSON object".into() }),
        Err(cause) => Err(LayerError::NotFields { source, why: cause.to_string() }),
    }
}

/// The most objects and lists open at once in a JSON text. Any number for a text that is no JSON.
fn json_depth(text: &str) -> usize {
    let mut depth = 0_usize;
    let mut deepest = 0;
    let mut in_string = false;
    let mut escaped = false;
    for byte in text.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'{' | b'[' if !in_string => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' if !in_string => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Refuses a layer past the limits.
fn measure(source: Source, table: &Table) -> Result<(), LayerError> {
    let mut left = LAYER_MAX;
    measure_table(source, table, 1, &mut left)
}

/// [measure] of a table in the layer. `depth` is its own, `left` the bytes the layer may still have.
fn measure_table(source: Source, table: &dyn TableLike, depth: usize, left: &mut usize) -> Result<(), LayerError> {
    if depth > DEPTH_MAX {
        return Err(LayerError::TooDeep { source });
    }
    for (name, item) in table.iter() {
        spend(source, left, name.len() + 1)?;
        match item {
            Item::None => {}
            Item::Value(value) => measure_value(source, value, depth, left)?,
            Item::Table(table) => measure_table(source, table, depth + 1, left)?,
            Item::ArrayOfTables(tables) => tables.iter().try_for_each(|table| measure_table(source, table, depth + 2, left))?,
        }
    }
    Ok(())
}

/// [measure_table] of a value in a table or list at `depth`.
fn measure_value(source: Source, value: &Toml, depth: usize, left: &mut usize) -> Result<(), LayerError> {
    match value {
        Toml::String(text) => spend(source, left, text.value().len() + 1),
        Toml::Array(_) if depth >= DEPTH_MAX => Err(LayerError::TooDeep { source }),
        Toml::Array(items) => {
            spend(source, left, 1)?;
            items.iter().try_for_each(|item| measure_value(source, item, depth + 1, left))
        }
        Toml::InlineTable(table) => {
            spend(source, left, 1)?;
            measure_table(source, table, depth + 1, left)
        }
        Toml::Integer(_) | Toml::Float(_) | Toml::Boolean(_) | Toml::Datetime(_) => spend(source, left, SCALAR_BYTES),
    }
}

/// Takes `bytes` from what a layer may still have.
fn spend(source: Source, left: &mut usize, bytes: usize) -> Result<(), LayerError> {
    *left = left.checked_sub(bytes).ok_or(LayerError::TooLong { source })?;
    Ok(())
}

/// The groups' settings a project keeps: a JSON object by group id.
///
/// The text of a group whose module is not installed stays as it is, byte for byte, and so do the order of the groups
/// and the spaces between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupTexts {
    /// What stands before the first group: `{`.
    head: String,
    /// The groups in the order of the text.
    groups: Vec<GroupText>,
    /// What stands after the last group: `}`.
    tail: String,
}

/// One group in the text of all.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GroupText {
    /// The group's id.
    id: String,
    /// The id as written, up to the group's own text: `"tech.vhrd.csv": `.
    key: String,
    /// The group's own text.
    text: String,
    /// The spaces before the comma, none in the last group.
    after: String,
}

impl Default for GroupTexts {
    fn default() -> Self {
        Self { head: "{".into(), groups: vec![], tail: "}".into() }
    }
}

impl GroupTexts {
    /// The groups of the JSON object `text`. An empty text has none.
    ///
    /// # Errors
    ///
    /// A text that is not a JSON object of objects, has a group twice, or is too long or nested too deep.
    pub fn parse(text: &str) -> Result<Self, GroupTextsError> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        check_json(text, GROUPS_TEXT_MAX, DEPTH_MAX + 1)?;
        let mut cut = Cut { text, at: 0 };
        cut.space();
        cut.expect(b'{')?;
        let mut texts = Self {
            head: cut.since(0).to_owned(),
            groups: vec![],
            tail: String::new(),
        };
        let mut seen = BTreeSet::new();
        let mut start = cut.at;
        cut.space();
        while cut.peek() == Some(b'"') {
            let id = cut.string()?;
            if !seen.insert(id.clone()) {
                return Err(GroupTextsError {
                    why: format!("the group `{}` is there twice", shown(&id, FIELD_SHOWN_MAX)),
                });
            }
            cut.space();
            cut.expect(b':')?;
            cut.space();
            let key = cut.since(start).to_owned();
            start = cut.at;
            if cut.peek() != Some(b'{') {
                return Err(GroupTextsError {
                    why: format!("the group `{}` is not a JSON object", shown(&id, FIELD_SHOWN_MAX)),
                });
            }
            cut.object()?;
            let text = cut.since(start).to_owned();
            start = cut.at;
            cut.space();
            let is_last = cut.peek() != Some(b',');
            let after = if is_last { String::new() } else { cut.since(start).to_owned() };
            texts.groups.push(GroupText { id, key, text, after });
            if is_last {
                break;
            }
            cut.expect(b',')?;
            start = cut.at;
            cut.space();
        }
        cut.expect(b'}')?;
        cut.space();
        texts.tail = cut.since(start).to_owned();
        Ok(texts)
    }

    /// The text [Self::parse] reads: the same bytes where nothing was set.
    pub fn to_text(&self) -> String {
        let mut text = self.head.clone();
        for (at, group) in self.groups.iter().enumerate() {
            if at > 0 {
                text.push(',');
            }
            text.push_str(&group.key);
            text.push_str(&group.text);
            text.push_str(&group.after);
        }
        text.push_str(&self.tail);
        text
    }

    /// The text of `group`.
    pub fn get(&self, group: &str) -> Option<&str> {
        self.groups.iter().find(|known| known.id == group).map(|known| known.text.as_str())
    }

    /// Sets the text of `group`, or removes it. A new group goes to the end.
    ///
    /// # Errors
    ///
    /// A text that is not a JSON object, which would make the text of every other group unreadable, one too long or
    /// nested too deep, or one that makes the text of all groups too long to read. Nothing is changed then.
    pub fn set(&mut self, group: &str, text: Option<String>) -> Result<(), GroupTextsError> {
        let Some(text) = text else {
            self.groups.retain(|known| known.id != group);
            return Ok(());
        };
        check_json(&text, LAYER_MAX, DEPTH_MAX)?;
        let text = text.trim();
        if !text.starts_with('{') {
            return Err(GroupTextsError {
                why: format!("the group `{}` is not a JSON object", shown(group, FIELD_SHOWN_MAX)),
            });
        }
        let mut next = self.clone();
        if let Some(known) = next.groups.iter_mut().find(|known| known.id == group) {
            text.clone_into(&mut known.text);
        } else {
            let key = format!("{}:", Json::from(group));
            next.groups.push(GroupText {
                id: group.to_owned(),
                key,
                text: text.to_owned(),
                after: String::new(),
            });
        }
        if next.to_text().len() > GROUPS_TEXT_MAX {
            return Err(GroupTextsError {
                why: format!("the settings of all modules would be longer than {} KiB", GROUPS_TEXT_MAX >> 10),
            });
        }
        *self = next;
        Ok(())
    }
}

/// Refuses a text that is no JSON, longer than `max` bytes or with more than `depth` levels.
fn check_json(text: &str, max: usize, depth: usize) -> Result<(), GroupTextsError> {
    if text.len() > max {
        return Err(GroupTextsError { why: format!("the text is longer than {} KiB", max >> 10) });
    }
    if json_depth(text) > depth {
        return Err(GroupTextsError { why: format!("the text is nested deeper than {depth} levels") });
    }
    serde_json::from_str::<Json>(text)
        .map(drop)
        .map_err(|cause| GroupTextsError { why: cause.to_string() })
}

/// A place in a JSON text that [check_json] took, to cut it where its groups begin and end.
struct Cut<'t> {
    /// The whole text.
    text: &'t str,
    /// The place, in bytes.
    at: usize,
}

impl<'t> Cut<'t> {
    /// The byte here.
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// The text from `start` to here.
    fn since(&self, start: usize) -> &'t str {
        self.text.get(start..self.at).unwrap_or_default()
    }

    /// Goes past spaces and line ends.
    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// Goes past `byte`.
    fn expect(&mut self, byte: u8) -> Result<(), GroupTextsError> {
        if self.peek() == Some(byte) {
            self.at += 1;
            Ok(())
        } else {
            Err(GroupTextsError {
                why: format!("expected `{}` at byte {}", char::from(byte), self.at),
            })
        }
    }

    /// Goes past a string and gives what it says.
    fn string(&mut self) -> Result<String, GroupTextsError> {
        let start = self.at;
        self.expect(b'"')?;
        while let Some(byte) = self.peek().filter(|byte| *byte != b'"') {
            self.at += if byte == b'\\' { 2 } else { 1 };
        }
        self.expect(b'"')?;
        serde_json::from_str(self.since(start)).map_err(|cause| GroupTextsError { why: cause.to_string() })
    }

    /// Goes past an object with all it holds.
    fn object(&mut self) -> Result<(), GroupTextsError> {
        let mut open = 0_usize;
        loop {
            match self.peek() {
                Some(b'"') => {
                    self.string()?;
                    continue;
                }
                Some(b'{' | b'[') => open += 1,
                Some(b'}' | b']') => open = open.saturating_sub(1),
                Some(_) => {}
                None => return Err(GroupTextsError { why: "the text ends inside a group".into() }),
            }
            self.at += 1;
            if open == 0 {
                return Ok(());
            }
        }
    }
}

/// Why the layers of a group could not be merged or written.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerError {
    /// A layer is not an object of fields.
    NotFields {
        /// The layer.
        source: Source,
        /// What is wrong.
        why: String,
    },
    /// A layer is longer than 256 KiB.
    TooLong {
        /// The layer.
        source: Source,
    },
    /// A layer has objects or lists more than 32 levels deep.
    TooDeep {
        /// The layer.
        source: Source,
    },
    /// A layer is given after a stronger one, or twice.
    Order {
        /// The layer.
        source: Source,
    },
    /// The settings of all layers together are longer than [INITIAL_MAX], the most that a request to the module carries.
    ValuesTooLong,
    /// The value is not one of the group, with what is wrong.
    Encode(String),
}

impl LayerError {
    /// [Self::Encode] with `why`, which can repeat a value or the names of a module, cut and made harmless.
    fn encode(why: impl fmt::Display) -> Self {
        Self::Encode(shown(&why.to_string(), WHY_SHOWN_MAX))
    }
}

impl fmt::Display for LayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFields { source, why } => write!(f, "the settings of the {source} can't be read: {why}"),
            Self::TooLong { source } => write!(f, "the settings of the {source} are longer than {} KiB", LAYER_MAX >> 10),
            Self::TooDeep { source } => write!(f, "the settings of the {source} are nested deeper than {DEPTH_MAX} levels"),
            Self::Order { source } => write!(f, "the settings of the {source} are out of order"),
            Self::ValuesTooLong => write!(f, "the settings of the group are longer than {} KiB together", INITIAL_MAX >> 10),
            Self::Encode(why) => write!(f, "the settings don't fit their group: {why}"),
        }
    }
}

impl std::error::Error for LayerError {}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Module => "module",
            Self::Program => "program",
            Self::Project => "project",
            Self::Use => "command",
        })
    }
}

/// A text that is not the settings of groups. Nothing of it is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupTextsError {
    /// What is wrong, with its place.
    pub why: String,
}

impl fmt::Display for GroupTextsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the settings of the modules can't be read: {}", self.why)
    }
}

impl std::error::Error for GroupTextsError {}
