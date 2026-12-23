//! The type as a tree: what each part is, its unit, size and place.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_field::StoredAt;
use exact_units::Prefix;
use shrink_wrap::UNib32;
use ww_quantity::{DynPrefix, DynUnit};
use ww_self::{ApiBundleOwned, FieldOwned, ItemEnumOwned, ItemStructOwned, TypeOwned, ValueOwned};
use ww_version::{FullVersionOwned, WireVersion};

use super::layout::{Bits, Layout, Loose, Pos, Size, fields_of, has_flag_before, type_args};
use super::record::{EntryNo, debug_text};
use super::{NAME_BYTES_MAX, name_of};

/// The most nodes of one tree.
pub const TREE_NODES_MAX: u32 = 4096;
/// The deepest nesting of one tree.
pub const TREE_DEPTH_MAX: u32 = 32;
/// The most bytes of docs and names in one tree: a type used in many fields repeats its docs in each.
pub const TREE_TEXT_BYTES_MAX: usize = 1 << 20;

/// The crate whose types are read by name where the file keeps no definition of them.
const UNITS_CRATE: &str = "exact_units";

/// An item type as a tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeTree {
    /// The item type itself.
    pub root: TypeNode,
    /// The size of one item in its track, before compression: whole bytes where it is fixed.
    pub item: Size,
    /// Whether a limit left something out: parts, docs or names.
    pub cut: bool,
}

/// A type in its place in the tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeNode {
    /// Its name as written: `Burst`, `Option<u32>`.
    pub name: String,
    /// The crate defining it; None for a built-in type.
    pub owner: Option<Arc<Owner>>,
    /// The docs of its definition, a line each.
    pub docs: Vec<String>,
    /// The size of a value by itself, without the length an outer value keeps for it.
    pub size: Size,
    /// What it is made of.
    pub shape: Shape,
}

/// The crate of a definition.
#[derive(Debug, Clone, PartialEq)]
pub struct Owner {
    /// Its name and package version.
    pub krate: FullVersionOwned,
    /// The wire version of its types, where it states one.
    pub wire: Option<WireVersion>,
}

/// What a type is made of.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A number, text, a bool: nothing inside.
    Plain,
    /// A number with a unit.
    Quantity {
        /// The unit's symbol with its prefix, `ms`. None for a plain ratio, and for a unit that is only a name.
        unit: Option<String>,
        /// The number it is stored as, `f32`.
        stored: String,
    },
    /// A struct.
    Struct {
        /// Its fields in order.
        fields: Vec<TreeField>,
    },
    /// An enum.
    Enum {
        /// Its variants in order.
        variants: Vec<TreeVariant>,
    },
    /// Built-in type around others: an option, a list, a tuple.
    Holds(Vec<(PartRole, TypeNode)>),
    /// A type this node is already inside of: its parts are shown there.
    Recursive,
    /// The definition is not at hand, only its name.
    NameOnly,
    /// Left out: the tree is at [TREE_DEPTH_MAX] or [TREE_NODES_MAX].
    Cut,
}

/// What a type inside a built-in one is to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartRole {
    /// The value of an option that has one.
    Some,
    /// The value of a result that went well.
    Ok,
    /// The error of a result.
    Err,
    /// Each element of a list, an array or a set.
    Element,
    /// The one value a box holds.
    Boxed,
    /// A tuple's part, counted from 0.
    Part(u32),
}

/// A field of a struct or a variant.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeField {
    /// Its name; its number from 0 where it has none.
    pub name: String,
    /// Its docs, a line each.
    pub docs: Vec<String>,
    /// The wire version it exists since, where the definition says it.
    pub since: Option<WireVersion>,
    /// What it is when an item lacks it, as a Rust expression.
    pub default: Option<String>,
    /// Where it lies in an item; None after a part whose length depends on the value.
    pub place: Option<Place>,
    /// Whether the file surely holds it: a later definition may name fields the items lack.
    pub held: bool,
    /// Its type.
    pub ty: TypeNode,
}

/// A variant of an enum.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeVariant {
    /// Its name.
    pub name: String,
    /// The number that tells it from the others.
    pub discriminant: u32,
    /// Its docs, a line each.
    pub docs: Vec<String>,
    /// The wire version it exists since, where the definition says it.
    pub since: Option<WireVersion>,
    /// Its fields in order.
    pub fields: Vec<TreeField>,
}

/// Where a field lies in an item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// Its first bit, from the item's first.
    pub start: Bits,
    /// Its length.
    pub len: Bits,
}

/// Where a node starts.
#[derive(Debug, Clone, Copy)]
struct At {
    /// The first bit of the value that `pos` counts in, from the item's first.
    base: u64,
    pos: Pos,
    /// Whether the presence bit of an option or a result here is a field of its own, written before.
    flagged: bool,
}

impl At {
    /// Where the value of an option or a result here starts, its presence bit written.
    fn after_flag(self) -> Self {
        let front = self.pos.front + u64::from(!self.flagged);
        Self { pos: Pos { front, ..self.pos }, flagged: false, ..self }
    }
}

/// The type at `entry` of `bundle`, a prepared one.
pub(super) fn tree(bundle: &ApiBundleOwned, entry: EntryNo, stored: Option<StoredAt>) -> TypeTree {
    let mut builder = Builder {
        bundle,
        layout: Layout::new(bundle, stored),
        owners: BTreeMap::new(),
        inside: vec![],
        nodes_left: TREE_NODES_MAX,
        text_left: TREE_TEXT_BYTES_MAX,
        cut: false,
    };
    let ty = TypeOwned::OutOfLine { type_idx: UNib32(entry.0) };
    let item = builder.layout.item_size(&ty);
    let root = builder.node(&ty, Some(At { base: 0, pos: Pos::default(), flagged: false }), 0);
    TypeTree { root, item, cut: builder.cut }
}

struct Builder<'a> {
    bundle: &'a ApiBundleOwned,
    layout: Layout<'a>,
    /// The crates met so far by their number, each copied once.
    owners: BTreeMap<u32, Arc<Owner>>,
    /// The entries the node being built is inside of.
    inside: Vec<UNib32>,
    nodes_left: u32,
    text_left: usize,
    cut: bool,
}

impl Builder<'_> {
    fn node(&mut self, ty: &TypeOwned, at: Option<At>, depth: u32) -> TypeNode {
        let mut node = TypeNode {
            name: name_of(ty, self.bundle, &[]),
            owner: None,
            docs: vec![],
            size: Size::Unknown,
            shape: Shape::Cut,
        };
        node.name = self.text(&node.name);
        let Some(left) = self.nodes_left.checked_sub(1).filter(|_left| depth <= TREE_DEPTH_MAX) else {
            self.cut = true;
            return node;
        };
        self.nodes_left = left;
        node.size = self.layout.size(ty);
        node.shape = match ty {
            TypeOwned::OutOfLine { type_idx } => return self.defined(node, ty, *type_idx, at, depth),
            TypeOwned::Instance { type_idx, .. } => {
                node.owner = self.owner_of_skipped(*type_idx);
                quantity(ty, self.bundle).unwrap_or(Shape::NameOnly)
            }
            _ => self.built_in(ty, at, depth),
        };
        node
    }

    /// The node of entry `no`, which `ty` names.
    fn defined(&mut self, mut node: TypeNode, ty: &TypeOwned, no: UNib32, at: Option<At>, depth: u32) -> TypeNode {
        // an entry kept by its name alone is no definition
        let Ok((def, _)) = self.bundle.get_ty(no.0) else {
            node.owner = self.owner_of_skipped(no);
            node.shape = Shape::NameOnly;
            return node;
        };
        let (crate_idx, docs) = match def {
            TypeOwned::Struct(def) => (def.crate_idx, &def.docs),
            TypeOwned::Enum(def) => (def.crate_idx, &def.docs),
            _ => return node,
        };
        node.owner = self.owner(crate_idx);
        if self.inside.contains(&no) {
            node.shape = Shape::Recursive;
            return node;
        }
        node.docs = self.lines(docs);
        if let Some(shape) = quantity(ty, self.bundle) {
            node.shape = shape;
            return node;
        }
        let at = at.and_then(|at| self.opened(ty, at));
        self.inside.push(no);
        node.shape = match def {
            TypeOwned::Struct(def) => Shape::Struct { fields: self.struct_fields(def, at, depth) },
            TypeOwned::Enum(def) => Shape::Enum { variants: self.variants(def, at, depth) },
            _ => Shape::NameOnly,
        };
        self.inside.pop();
        node
    }

    /// Where the first part of a value of `ty` at `at` starts: an evolvable one inside another has its own bytes.
    fn opened(&self, ty: &TypeOwned, at: At) -> Option<At> {
        Some(if self.layout.is_unsized(ty, 0).ok()? {
            At {
                base: at.base + at.pos.front.next_multiple_of(8),
                pos: Pos::default(),
                flagged: false,
            }
        } else {
            at
        })
    }

    fn struct_fields(&mut self, def: &ItemStructOwned, at: Option<At>, depth: u32) -> Vec<TreeField> {
        // the slots of a sparse struct lie in its list, not one after the other
        let at = at.filter(|_at| !def.sparse);
        self.fields(fields_of(&def.fields), at, def.crate_idx, depth)
    }

    fn variants(&mut self, def: &ItemEnumOwned, at: Option<At>, depth: u32) -> Vec<TreeVariant> {
        let mut variants = Vec::new();
        for variant in &def.variants {
            // a variant without fields is a node too: a hostile enum has a million of them
            let Some(left) = self.nodes_left.checked_sub(1) else {
                self.cut = true;
                break;
            };
            self.nodes_left = left;
            let at = at.map(|at| At {
                pos: self.layout.discriminant(at.pos, def, variant.discriminant),
                ..at
            });
            variants.push(TreeVariant {
                name: self.text(&variant.ident),
                discriminant: variant.discriminant.0,
                docs: self.lines(&variant.docs),
                since: variant.since,
                fields: self.fields(fields_of(&variant.fields), at, def.crate_idx, depth),
            });
        }
        variants
    }

    fn fields(&mut self, of: &[FieldOwned], mut at: Option<At>, owner: UNib32, depth: u32) -> Vec<TreeField> {
        let mut fields = Vec::new();
        for (index, field) in of.iter().enumerate() {
            if self.nodes_left == 0 {
                self.cut = true;
                break;
            }
            let start = at;
            self.layout.first = None;
            let end = at.map(|at| self.layout.field(at.pos, of, index, owner, depth));
            let place = match (start, end) {
                (Some(start), Some(Ok(end))) => {
                    let first = self.layout.first.unwrap_or(start.pos.front);
                    Some(Place {
                        start: Bits::new(start.base + first),
                        len: Bits::new(end.front - first),
                    })
                }
                _ => None,
            };
            at = start.zip(end.and_then(Result::<Pos, Loose>::ok)).map(|(start, pos)| At { pos, ..start });
            let inner = start.map(|start| At { flagged: has_flag_before(of, index), ..start });
            fields.push(TreeField {
                name: field.ident.as_ref().map_or_else(|| index.to_string(), |name| self.text(name)),
                docs: self.lines(&field.docs),
                since: field.since,
                default: field.default.as_ref().map(|value| self.default(value, &field.ty)),
                place,
                held: self.layout.holds(owner, field),
                ty: self.node(&field.ty, inner, depth + 1),
            });
        }
        fields
    }

    /// `value` as a Rust expression, or as kept where it is none, or too long to write in every place it stands.
    fn default(&mut self, value: &ValueOwned, ty: &TypeOwned) -> String {
        let kept = debug_text(value, NAME_BYTES_MAX);
        self.cut |= kept.cut;
        let expression = if kept.cut {
            None
        } else {
            ww_quantity::expr::to_expr(value, ty, self.bundle).ok()
        };
        self.text(&expression.unwrap_or(kept.text))
    }

    fn built_in(&mut self, ty: &TypeOwned, at: Option<At>, depth: u32) -> Shape {
        let deeper = depth + 1;
        let parts = match ty {
            TypeOwned::Option { some_ty } => vec![(PartRole::Some, self.node(some_ty, at.map(At::after_flag), deeper))],
            TypeOwned::Result { ok_ty, err_ty } => {
                let at = at.map(At::after_flag);
                vec![
                    (PartRole::Ok, self.node(ok_ty, at, deeper)),
                    (PartRole::Err, self.node(err_ty, at, deeper)),
                ]
            }
            // an element has as many places as the list is long
            TypeOwned::Vec(inner) | TypeOwned::Series(inner) | TypeOwned::EnumSet(inner) | TypeOwned::Array { ty: inner, .. } => {
                vec![(PartRole::Element, self.node(inner, None, deeper))]
            }
            // the bound is in its name; the text or list is what it is
            TypeOwned::MaxLen { ty: inner, .. } => return self.built_in(inner, at, depth),
            TypeOwned::Box(inner) => {
                let at = at.and_then(|at| self.opened(ty, at));
                vec![(PartRole::Boxed, self.node(inner, at, deeper))]
            }
            TypeOwned::Tuple(types) => self.tuple(types, at, deeper),
            _ => return Shape::Plain,
        };
        Shape::Holds(parts)
    }

    fn tuple(&mut self, types: &[TypeOwned], mut at: Option<At>, depth: u32) -> Vec<(PartRole, TypeNode)> {
        let mut parts = Vec::new();
        for (part, ty) in (0..).zip(types) {
            if self.nodes_left == 0 {
                self.cut = true;
                break;
            }
            parts.push((PartRole::Part(part), self.node(ty, at, depth)));
            at = at.and_then(|at| Some(At { pos: self.layout.value(at.pos, ty, depth).ok()?, ..at }));
        }
        parts
    }

    fn owner(&mut self, crate_idx: UNib32) -> Option<Arc<Owner>> {
        if let Some(owner) = self.owners.get(&crate_idx.0) {
            return Some(owner.clone());
        }
        let krate = self.bundle.crate_version(crate_idx.0).ok()?.clone();
        let owner = Arc::new(Owner { krate, wire: self.bundle.crate_wire(crate_idx.0) });
        self.owners.insert(crate_idx.0, owner.clone());
        Some(owner)
    }

    fn owner_of_skipped(&mut self, no: UNib32) -> Option<Arc<Owner>> {
        match self.bundle.types.get(no.0 as usize)? {
            ww_self::TypeLocationOwned::SkippedFullVersion { crate_idx, .. } | ww_self::TypeLocationOwned::InLine { crate_idx, .. } => {
                self.owner(*crate_idx)
            }
        }
    }

    fn lines(&mut self, lines: &[String]) -> Vec<String> {
        let mut kept = Vec::new();
        for line in lines {
            if self.text_left == 0 {
                self.cut = true;
                break;
            }
            kept.push(self.text(line));
        }
        kept
    }

    /// `text` as far as the tree has room for it.
    fn text(&mut self, text: &str) -> String {
        let end = text.floor_char_boundary(self.text_left);
        self.cut |= end < text.len();
        // a line costs its place too, empty ones included
        self.text_left = self.text_left.saturating_sub(end + 1);
        text.get(..end).unwrap_or_default().to_owned()
    }
}

/// `ty` as a number with a unit.
fn quantity(ty: &TypeOwned, bundle: &ApiBundleOwned) -> Option<Shape> {
    if let Some(fixed) = ww_quantity::fixed_of(ty, bundle) {
        let unit = match fixed.unit {
            DynUnit::Unknown { name, .. } => named_unit(&name),
            unit => Some(unit),
        };
        return Some(Shape::Quantity {
            unit: unit.and_then(|unit| symbol(&fixed.prefix, unit)),
            stored: fixed.storage.name(),
        });
    }
    let wrapper = wrapper_by_name(ty, bundle)?;
    let unit = wrapper.unit.and_then(|(unit, scale)| {
        let unit = named_unit(&name_of(unit, bundle, &[]))?;
        symbol(&named_prefix(&name_of(scale, bundle, &[]))?, unit)
    });
    Some(Shape::Quantity { unit, stored: name_of(wrapper.storage, bundle, &[]) })
}

/// The symbol of `unit` with its prefix; None for a plain ratio.
fn symbol(prefix: &DynPrefix, unit: DynUnit) -> Option<String> {
    let symbol = format!("{}{}", prefix.symbol(), without_ratios(unit).symbol());
    (!symbol.is_empty()).then_some(symbol)
}

/// `unit` without the factors that have no symbol: a ratio times a second is a second.
fn without_ratios(unit: DynUnit) -> DynUnit {
    match unit {
        DynUnit::Times(a, b) => {
            let (a, b) = (without_ratios(*a), without_ratios(*b));
            match (a.symbol().is_empty(), b.symbol().is_empty()) {
                (true, _) => b,
                (_, true) => a,
                _ => DynUnit::Times(a.into(), b.into()),
            }
        }
        DynUnit::Per(a, b) => {
            let (a, b) = (without_ratios(*a), without_ratios(*b));
            if b.symbol().is_empty() {
                a
            } else {
                DynUnit::Per(a.into(), b.into())
            }
        }
        unit => unit,
    }
}

/// A type of `exact_units` told by its name.
pub(super) struct Wrapper<'t> {
    /// The unit and its scale.
    unit: Option<(&'t TypeOwned, &'t TypeOwned)>,
    /// The number stored.
    pub storage: &'t TypeOwned,
}

/// `ty` as a number of `exact_units` whose definition the file keeps by name alone, as every file of a crate that uses
/// it does. Each is stored as its number.
pub(super) fn wrapper_by_name<'t>(ty: &'t TypeOwned, bundle: &ApiBundleOwned) -> Option<Wrapper<'t>> {
    let TypeOwned::Instance { type_idx, args } = ty else { return None };
    let ww_self::TypeLocationOwned::SkippedFullVersion { crate_idx, type_name, .. } = bundle.types.get(type_idx.0 as usize)? else {
        return None;
    };
    if bundle.crate_name(crate_idx.0).ok()? != UNITS_CRATE {
        return None;
    }
    let mut args = type_args(args);
    let first = args.next()?;
    match type_name.as_str() {
        "Fixed" => {
            let scale = args.next()?;
            Some(Wrapper { unit: Some((first, scale)), storage: args.next()? })
        }
        "Index" | "IndexFrom1" | "Seq" => Some(Wrapper { unit: None, storage: args.next()? }),
        _ => None,
    }
}

/// The unit a marker's name says: `units::Times<units::Ratio, units::Second>`.
fn named_unit(name: &str) -> Option<DynUnit> {
    DynUnit::from_name(&name.replace("units::", "")).ok()
}

/// The prefix a scale's name says: `prefix::Milli`; `prefix::One` is none.
fn named_prefix(name: &str) -> Option<DynPrefix> {
    match name.strip_prefix("prefix::").unwrap_or(name) {
        "One" => Some(DynPrefix::UNIT),
        name => Prefix::ALL.into_iter().find(|prefix| prefix.name() == name).map(DynPrefix::Si),
    }
}
