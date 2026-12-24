//! The settings of a group over their layers, field by field: this use over the project over the program over the
//! module's defaults.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde_json::{Map, Value as Json};
use ww_json::toml_edit::{Item, Table, TableLike, Value as Toml};
use ww_json::{Codec, JsonError};
use ww_self::{FieldOwned, FieldsOwned, FieldsValueOwned, TypeOwned, ValueOwned};

use crate::GroupModel;
use crate::model::{UNSET_TO_NONE, USE_PARENT};

/// The longest text of one layer, in bytes.
const LAYER_MAX: usize = 256 << 10;
/// The most levels of objects and lists in one layer, its own object counted.
const DEPTH_MAX: usize = 32;
/// The longest text of all groups, in bytes.
const GROUPS_TEXT_MAX: usize = 4 << 20;
/// The most characters of [Dropped::field].
const FIELD_SHOWN_MAX: usize = 256;
/// The most characters of [Dropped::why]: a codec's error lists every variant of an enum.
const WHY_SHOWN_MAX: usize = 512;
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
    /// A layer that is not an object of fields, is too long or nested too deep, or layers out of order. A single wrong
    /// field is [Dropped] instead.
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
        let (bytes, value) = self.settle(&value, self.ty()).map_err(LayerError::Encode)?;
        Ok(Merged { value, bytes, from, dropped })
    }

    /// Changes `table`, the group's in the program's settings file, so that it gives `value` over `below`. Comments
    /// and fields that don't change stay as written. Fields the module no longer has are removed.
    ///
    /// # Errors
    ///
    /// A `value` or `below` that is not of the group, or a table too long or nested too deep. `table` is unchanged then.
    pub fn write_toml(&self, table: &mut Table, below: &ValueOwned, value: &ValueOwned) -> Result<(), LayerError> {
        let source = Source::Program;
        measure(source, table)?;
        let (_, below) = self.settle(below, self.ty()).map_err(LayerError::Encode)?;
        let (bytes, value) = self.settle(value, self.ty()).map_err(LayerError::Encode)?;
        let mut next = table.clone();
        if let Some(defs) = struct_fields(self, self.ty()) {
            self.remove_unknown(&mut next, defs);
        }
        self.codec("settings")
            .write_onto(&mut next, &below, &value, self.ty())
            .map_err(|cause| LayerError::Encode(cause.to_string()))?;
        self.check_back(&below, &Layer { source, text: LayerText::Toml(&next) }, &bytes)?;
        *table = next;
        Ok(())
    }

    /// The JSON object that gives `value` over `below`: only the fields that differ, in the order of the module.
    /// `None`: none does.
    ///
    /// # Errors
    ///
    /// A `value` or `below` that is not of the group, or a value whose text would be too long or nested too deep.
    pub fn write_json(&self, below: &ValueOwned, value: &ValueOwned) -> Result<Option<String>, LayerError> {
        let (_, below) = self.settle(below, self.ty()).map_err(LayerError::Encode)?;
        let (bytes, value) = self.settle(value, self.ty()).map_err(LayerError::Encode)?;
        let Some(json) = self.difference(self.ty(), &below, &value)? else {
            return Ok(None);
        };
        let text = json.to_string();
        self.check_back(&below, &Layer { source: Source::Project, text: LayerText::Json(&text) }, &bytes)?;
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
        let mut walk = Walk { model: self, source, from, dropped };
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

    /// Refuses a written `layer` that does not give the value of `bytes` over `below`: a value without a text of its
    /// own, such as an option of an option.
    fn check_back(&self, below: &ValueOwned, layer: &Layer<'_>, bytes: &[u8]) -> Result<(), LayerError> {
        let mut value = below.clone();
        let mut dropped = vec![];
        self.take(layer, &mut value, &mut BTreeMap::new(), &mut dropped)?;
        if let Some(dropped) = dropped.first() {
            return Err(LayerError::Encode(format!("`{}` can't be written: {}", dropped.field, dropped.why)));
        }
        let (read, _) = self.settle(&value, self.ty()).map_err(LayerError::Encode)?;
        if read == bytes {
            Ok(())
        } else {
            Err(LayerError::Encode("the value has no text that gives it back".into()))
        }
    }

    /// The JSON of what differs between two values of `ty`.
    fn difference(&self, ty: &TypeOwned, below: &ValueOwned, value: &ValueOwned) -> Result<Option<Json>, LayerError> {
        let encoded = |value: &ValueOwned| self.settle(value, ty).map(|(bytes, _)| bytes).map_err(LayerError::Encode);
        // the bytes, not the values: a float that is no number differs from itself
        if encoded(below)? == encoded(value)? {
            return Ok(None);
        }
        let both = nested_fields(self, ty, below).zip(nested_fields(self, ty, value));
        let (Some((defs, _)), Some(old), Some(new)) = (both, named(below), named(value)) else {
            return self
                .codec("settings")
                .to_json(value, ty)
                .map(Some)
                .map_err(|cause| LayerError::Encode(cause.to_string()));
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

/// What `ty` is an option of, else `ty`.
fn without_option<'m>(model: &'m GroupModel, ty: &'m TypeOwned) -> &'m TypeOwned {
    match ty.get_in_line(model.bundle()) {
        Ok(TypeOwned::Option { some_ty }) => some_ty,
        _ => ty,
    }
}

/// The fields of `value`, a value of `ty`, when a layer sets them one by one: it is a struct or an option that has one,
/// and its text is an object. A quantity is a struct too, but its text is `5 ms`.
pub(crate) fn nested_fields<'m>(model: &'m GroupModel, ty: &'m TypeOwned, value: &ValueOwned) -> Option<&'m [FieldOwned]> {
    let defs = struct_fields(model, without_option(model, ty))?;
    named(value)?;
    let is_object = model.codec("settings").to_json(value, ty).is_ok_and(|json| json.is_object());
    is_object.then_some(defs)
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
        match node.marker() {
            Some(USE_PARENT) => return,
            Some(_) => {
                if matches!(ty.get_in_line(self.model.bundle()), Ok(TypeOwned::Option { .. })) {
                    *value = ValueOwned::Option(None);
                    self.came_from(ty, value, path);
                } else {
                    self.drop_field(path, "this setting always has a value, so it can't be unset");
                }
                return;
            }
            None => {}
        }
        if let Some(members) = node.members()
            && let Some(defs) = nested_fields(self.model, ty, value)
            && let Some(values) = named_mut(value)
        {
            return self.fields(defs, values, members, path);
        }
        match self.decode(ty, node, path) {
            Ok(new) => {
                *value = new;
                self.came_from(ty, value, path);
            }
            Err(why) => self.drop_field(path, &why),
        }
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
        if let Some(defs) = nested_fields(self.model, ty, value)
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

/// `text`, which may hold anything a file has, as one line of at most `max` characters that can't steer a terminal or
/// turn the direction of the text around it.
fn shown(text: &str, max: usize) -> String {
    let is_steering = |c: char| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let mut chars = text.chars().map(|c| if is_steering(c) { ' ' } else { c });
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
    /// A text that is not a JSON object, which would make the text of every other group unreadable, or one too long or
    /// nested too deep. Nothing is changed then.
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
        if let Some(known) = self.groups.iter_mut().find(|known| known.id == group) {
            text.clone_into(&mut known.text);
        } else {
            let key = format!("{}:", Json::from(group));
            self.groups.push(GroupText {
                id: group.to_owned(),
                key,
                text: text.to_owned(),
                after: String::new(),
            });
        }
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
    /// The value is not one of the group, with what is wrong.
    Encode(String),
}

impl fmt::Display for LayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFields { source, why } => write!(f, "the settings of the {source} can't be read: {why}"),
            Self::TooLong { source } => write!(f, "the settings of the {source} are longer than {} KiB", LAYER_MAX >> 10),
            Self::TooDeep { source } => write!(f, "the settings of the {source} are nested deeper than {DEPTH_MAX} levels"),
            Self::Order { source } => write!(f, "the settings of the {source} are out of order"),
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
