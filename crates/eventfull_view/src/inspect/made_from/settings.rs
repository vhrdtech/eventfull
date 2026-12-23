//! What a producer was set to, by the type its run's file saves (CORE-216).

use eventfull_core::RunRecordOwned;
use eventfull_store::Described;
use ww_tape::{ItemsOwned, TypeRefOwned};
use ww_version::WireVersion;

use crate::decode::{DecoderKind, Decoders, Tooltip};
use crate::inspect::type_tree::{SavedType, Shape, TreeField, TypeError, TypeNode};
use crate::inspect::words::plain_words;

/// What a producer was set to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settings {
    /// The run saves none.
    None,
    /// The run saves some that do not read: most often it saves no type to read them by.
    Unknown {
        /// The type's name, as the run gives it.
        name: String,
        /// Why they do not read.
        why: String,
        /// Whether the project holds the type all the same.
        typed: bool,
    },
    /// They read.
    Read {
        /// The type's name.
        name: String,
        /// The wire version they were written in.
        wire: Option<WireVersion>,
        /// Its fields in order.
        rows: Vec<SettingRow>,
    },
}

/// One field of a producer's settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SettingRow {
    /// Its name, after those of the fields it is in: `level.on`.
    pub name: String,
    /// Its value; empty for a field that only holds the ones after it.
    pub value: String,
    /// The value's unit; empty for none.
    pub unit: String,
    /// What it is for, from the docs of its definition; empty where it has none.
    pub doc: String,
}

impl Settings {
    /// The settings of `record`, by the types in `described`.
    pub(super) fn read(record: &RunRecordOwned, described: &Described, decoders: &Decoders) -> Self {
        let Some(settings) = &record.settings else { return Self::None };
        let ty = &settings.ty;
        let name = type_name(ty);
        let known = decoders.known_types();
        let saved = match SavedType::read(ty, &described.bundles, known) {
            Ok(saved) => saved,
            Err(e) => {
                let typed = !matches!(e, TypeError::NoBundle);
                return Self::Unknown { name, why: e.to_string(), typed };
            }
        };
        let decoder = decoders.for_described_track(&ItemsOwned::ShrinkWrap(ty.clone()), described);
        if decoder.kind() == DecoderKind::Bytes {
            let why = "this build does not read it".to_owned();
            return Self::Unknown { name, why, typed: true };
        }
        // without its structure the values still read, their texts stay out
        let tree = saved.structure(&|version| known.resolve(version)).ok();
        let mut values = Tooltip::default();
        values.item(0);
        if !decoder.all_fields(&settings.value, 0, &mut values) {
            let why = "the value is not one of the type".to_owned();
            return Self::Unknown { name, why, typed: true };
        }
        let mut rows: Vec<SettingRow> = Vec::new();
        for row in values.items().flat_map(|i| i.rows().collect::<Vec<_>>()) {
            if let Some(tree) = &tree {
                holders(&tree.root, row.name, &mut rows);
            }
            rows.push(SettingRow {
                name: row.name.to_owned(),
                value: row.value.to_owned(),
                unit: row.unit.to_owned(),
                doc: tree.as_ref().map(|t| doc_of(&t.root, row.name)).unwrap_or_default(),
            });
        }
        Self::Read { name, wire: ty.wire, rows }
    }
}

/// Adds a row for each field `path` lies in that has a text of its own and no row yet.
fn holders(root: &TypeNode, path: &str, rows: &mut Vec<SettingRow>) {
    for (at, _) in path.match_indices('.') {
        let Some(holder) = path.get(..at) else { continue };
        if rows.iter().any(|r| r.name == holder) {
            continue;
        }
        let doc = doc_of(root, holder);
        if !doc.is_empty() {
            rows.push(SettingRow { name: holder.to_owned(), doc, ..SettingRow::default() });
        }
    }
}

/// The first paragraph of the docs of the field at `path` in `root`, in plain words; empty where it has none.
fn doc_of(root: &TypeNode, path: &str) -> String {
    let mut node = root;
    let mut docs: &[String] = &[];
    for name in path.split('.') {
        let Some(field) = field_of(node, name) else { return String::new() };
        (node, docs) = (&field.ty, &field.docs);
    }
    let first: Vec<&str> = docs.iter().map(|l| l.trim()).take_while(|l| !l.is_empty()).collect();
    plain_words(&first.join(" "))
}

/// Field `name` of a value of `node`: of a struct, of any variant of an enum, or of the one value it holds.
fn field_of<'t>(node: &'t TypeNode, name: &str) -> Option<&'t TreeField> {
    match &node.shape {
        Shape::Struct { fields } => fields.iter().find(|f| f.name == name),
        Shape::Enum { variants } => variants.iter().flat_map(|v| &v.fields).find(|f| f.name == name),
        // the tree ends at its own limit of depth
        Shape::Holds(parts) => parts.iter().find_map(|(_, part)| field_of(part, name)),
        Shape::Plain | Shape::Quantity { .. } | Shape::Recursive | Shape::NameOnly | Shape::Cut => None,
    }
}

/// A type's crate and name: `eventfull_bursts::Settings`.
fn type_name(ty: &TypeRefOwned) -> String {
    format!("{}::{}", ty.krate.crate_id, ty.path)
}
