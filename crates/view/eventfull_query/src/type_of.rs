//! The type of a track's items, as a tree and as the file records it.

use eventfull_view::inspect::type_tree::{EntryNo, FoundIn, PartRole, SavedType, Shape, TreeField, TypeNode};
use serde::{Deserialize, Serialize};
use ww_tape::{ItemsOwned, TypeRefOwned};

use crate::error::QueryError;
use crate::names::TrackName;
use crate::source::View;
use crate::text;

/// The most rows of a tree.
const ROWS_MAX: usize = 500;

/// Which type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TypeArgs {
    /// The track.
    pub track: String,
    /// The run that defines it.
    pub run: Option<String>,
    /// The entry of the recorded type to give as it is kept.
    pub record: Option<u32>,
}

/// The answer to the question `type`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TypeAnswer {
    /// The track.
    pub track: TrackName,
    /// The type's name, or what the items are where they have none.
    pub name: String,
    /// The crate that defines it, with its version.
    pub krate: Option<String>,
    /// The wire version its items are written in.
    pub wire: Option<String>,
    /// Where its definition was found: `file` or `program`; none where it has none.
    pub found: Option<&'static str>,
    /// Its fields and variants, those inside another after it.
    pub rows: Vec<TypeRow>,
    /// Whether the tree is cut at its limit.
    pub cut: bool,
    /// The number of its own entry in the recorded type.
    pub entry: Option<u32>,
    /// The entry asked for, as the file keeps it.
    pub record: Option<String>,
}

/// A field, a variant or a part of a type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TypeRow {
    /// How deep it is, 0 for the type itself.
    pub depth: u32,
    /// The field's or variant's name; empty for the type itself.
    pub name: String,
    /// Its type, or `variant 3`.
    pub ty: String,
    /// Bytes it takes; none where that varies or is not known.
    pub bytes: Option<u64>,
    /// Its unit; empty for none.
    pub unit: String,
    /// The wire version that added it; empty for one of the first.
    pub since: String,
    /// What it is for, from its definition.
    pub about: String,
}

fn type_ref(items: &ItemsOwned) -> Option<&TypeRefOwned> {
    match items {
        ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } | ItemsOwned::Numbers { unit: Some(t), .. } => Some(t),
        _ => None,
    }
}

pub(crate) fn answer(view: &View<'_>, args: &TypeArgs) -> Result<TypeAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let ty = type_ref(&chosen.def.items);
    let mut out = TypeAnswer {
        name: text::name(&eventfull_view::inspect::words::item_type_name(&chosen.def)),
        krate: ty.map(|t| {
            let v = &t.krate.version;
            text::name(&format!("{} {}.{}.{}", t.krate.crate_id, v.major.0, v.minor.0, v.patch.0))
        }),
        wire: ty.and_then(|t| t.wire).map(|w| w.to_string()),
        found: None,
        rows: Vec::new(),
        cut: false,
        entry: None,
        record: None,
        track: chosen.name.clone(),
    };
    let known = view.decoders().known_types();
    let saved = SavedType::of_items(&chosen.def.items, &chosen.described.bundles, known);
    let saved = saved.map_err(|e| QueryError::Nothing(text::line(&format!("the type does not read: {e}"))));
    let Some(saved) = saved? else {
        return match args.record {
            Some(_) => Err(QueryError::Nothing("the items have no recorded type".to_owned())),
            None => Ok(out),
        };
    };
    out.found = Some(match saved.found() {
        FoundIn::Project(_) => "file",
        FoundIn::Known(_) => "program",
    });
    out.entry = saved.entry().map(|no| no.0);
    if let Some(no) = args.record {
        let kept = saved.entry_text(EntryNo(no));
        let kept = kept.ok_or_else(|| QueryError::Argument {
            name: "record",
            why: format!("the recorded type has no entry {no}"),
        })?;
        out.record = Some(text::lines(&kept.text));
        out.cut = kept.cut;
        return Ok(out);
    }
    let tree = saved.structure(&|version| known.resolve(version));
    let tree = tree.map_err(|e| QueryError::Nothing(text::line(&format!("the type does not read: {e}"))))?;
    let mut rows = Tree { rows: Vec::new(), cut: tree.cut };
    rows.node((0, ""), &tree.root, (&[], ""));
    (out.rows, out.cut) = (rows.rows, rows.cut);
    Ok(out)
}

struct Tree {
    rows: Vec<TypeRow>,
    cut: bool,
}

impl Tree {
    fn push(&mut self, row: TypeRow) -> bool {
        self.cut |= self.rows.len() >= ROWS_MAX;
        if !self.cut {
            self.rows.push(row);
        }
        !self.cut
    }

    /// `node` as the field `name` at `depth`, with the field's docs and since.
    fn node(&mut self, (depth, name): (u32, &str), node: &TypeNode, (docs, since): (&[String], &str)) {
        let unit = match &node.shape {
            Shape::Quantity { unit, .. } => unit.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let docs = if docs.is_empty() { &node.docs } else { docs };
        let row = TypeRow {
            depth,
            name: text::name(name),
            ty: text::name(&node.name),
            bytes: node.size.bytes().map(|b| b.get()),
            unit: text::name(&unit),
            since: since.to_owned(),
            about: text::line(docs.join(" ").trim()),
        };
        if !self.push(row) {
            return;
        }
        match &node.shape {
            Shape::Struct { fields } => self.fields(depth + 1, fields),
            Shape::Enum { variants } => {
                for v in variants {
                    let row = TypeRow {
                        depth: depth + 1,
                        name: text::name(&v.name),
                        ty: format!("variant {}", v.discriminant),
                        bytes: None,
                        unit: String::new(),
                        since: v.since.map(|w| w.to_string()).unwrap_or_default(),
                        about: text::line(v.docs.join(" ").trim()),
                    };
                    if !self.push(row) {
                        return;
                    }
                    self.fields(depth + 2, &v.fields);
                }
            }
            Shape::Holds(parts) => {
                for (role, part) in parts {
                    self.node((depth + 1, &role_name(*role)), part, (&[], ""));
                }
            }
            _ => {}
        }
    }

    fn fields(&mut self, depth: u32, fields: &[TreeField]) {
        for f in fields {
            let since = f.since.map(|w| w.to_string()).unwrap_or_default();
            self.node((depth, &f.name), &f.ty, (&f.docs, &since));
        }
    }
}

fn role_name(role: PartRole) -> String {
    match role {
        PartRole::Some => "Some".to_owned(),
        PartRole::Ok => "Ok".to_owned(),
        PartRole::Err => "Err".to_owned(),
        PartRole::Element => "each".to_owned(),
        PartRole::Boxed => "boxed".to_owned(),
        PartRole::Part(n) => n.to_string(),
    }
}
