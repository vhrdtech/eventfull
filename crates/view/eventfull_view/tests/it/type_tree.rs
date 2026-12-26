//! An item type read out of its bundle: its structure, and its entry as kept (TL-328).

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_view::inspect::type_tree::{
    Bits, EntryNo, FieldAt, FoundIn, KEPT_TYPES_MAX, PartRole, Place, RECORD_ROWS_MAX, RECORD_TEXT_BYTES_MAX, Record, RecordField,
    RecordKind, SavedType, Shape, Size, TREE_DEPTH_MAX, TREE_NODES_MAX, TREE_TEXT_BYTES_MAX, TreeField, TypeError, TypeNode, TypeTree,
};
use eventfull_view::known_types::KnownTypes;
use exact_units::Bytes;
use shrink_wrap::prelude::*;
use shrink_wrap::{ElementSize, UNib32};
use ww_numeric::{NumericAnyTypeOwned, NumericBaseType, NumericValue};
use ww_self::signature::no_resolve;
use ww_self::{
    ApiBundleOwned, ApiLevelOwned, FieldOwned, FieldsOwned, GenericArgOwned, GenericParamKindOwned, GenericParamOwned, ItemEnumOwned,
    ItemStructOwned, Length, Repr, TypeLocationOwned, TypeOwned, ValueOwned, VariantOwned,
};
use ww_tape::TypeRefOwned;
use ww_version::{FullVersionOwned, VersionOwned, WireVersion};

const HASH: [u8; 8] = *b"trees001";

/// The wire version `eventfull_core`'s bundle was saved at: behind its `VERSION` while a change waits for a release.
fn saved_wire() -> WireVersion {
    let bundle = ww_self::snapshot::decode(eventfull_core::SNAPSHOT_BUNDLE).expect("this build's own");
    bundle.crate_wire(0).expect("it states one")
}

fn krate(name: &str) -> FullVersionOwned {
    FullVersionOwned::new(name.into(), VersionOwned::new(0, 1, 0))
}

fn num(base: NumericBaseType) -> TypeOwned {
    TypeOwned::NumericAny(NumericAnyTypeOwned::Base(base))
}

fn at(index: u32) -> TypeOwned {
    TypeOwned::OutOfLine { type_idx: UNib32(index) }
}

fn option(ty: TypeOwned) -> TypeOwned {
    TypeOwned::Option { some_ty: ty.into() }
}

fn field(name: &str, ty: TypeOwned) -> FieldOwned {
    FieldOwned {
        ident: Some(name.into()),
        default: None,
        since: None,
        ty,
        docs: vec![],
        slot: None,
        series_opaque: false,
    }
}

fn structure(name: &str, fields: Vec<FieldOwned>) -> ItemStructOwned {
    ItemStructOwned {
        instance_of: None,
        size: ElementSize::Unsized,
        crate_idx: UNib32(0),
        docs: vec![format!("What {name} is.")],
        ident: name.into(),
        path: None,
        generics: vec![],
        fields: FieldsOwned::Named(fields),
        sparse: false,
        extra: None,
    }
}

fn variant(name: &str, discriminant: u32, fields: FieldsOwned) -> VariantOwned {
    VariantOwned {
        docs: vec![],
        ident: name.into(),
        fields,
        discriminant: UNib32(discriminant),
        since: None,
    }
}

fn enumeration(name: &str, variants: Vec<VariantOwned>) -> TypeOwned {
    TypeOwned::Enum(ItemEnumOwned {
        instance_of: None,
        future_version: None,
        size: ElementSize::Unsized,
        repr: Repr::UNib32,
        crate_idx: UNib32(0),
        docs: vec![],
        ident: name.into(),
        path: None,
        generics: vec![],
        variants,
    })
}

/// A bundle of `types`; entry `skipped` and later ones are of exact_units, by name and signature.
fn bundle(types: Vec<TypeOwned>, skipped: &[&str]) -> Vec<u8> {
    let defined = types.into_iter().map(|ty| TypeLocationOwned::InLine { ty, crate_idx: UNib32(0) });
    let named = skipped.iter().map(|name| TypeLocationOwned::SkippedFullVersion {
        crate_idx: UNib32(1),
        type_name: (*name).into(),
        signature: vec![0xf4, 0x5d],
    });
    let bundle = ApiBundleOwned {
        magic: ww_self::MAGIC,
        ww_self_version: ww_self::VERSION,
        root: ApiLevelOwned {
            docs: vec![],
            crate_idx: UNib32(0),
            trait_name: "T".into(),
            compact_id: None,
            meta: None,
            items: vec![],
        },
        types: defined.chain(named).collect(),
        traits: vec![],
        ext_crates: vec![krate("trees"), krate("exact_units")],
        root_omitted: None,
        wire: None,
        ext_wire: None,
        settings: None,
        moved_types: None,
        detail: None,
        short_name: None,
        bus: None,
    };
    ww_self::snapshot::encode(&bundle).expect("encodes")
}

fn type_ref(path: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: HASH.to_vec(),
        krate: krate("trees"),
        path: path.into(),
        wire: Some(WireVersion::new(1, 0)),
    }
}

fn in_project(bytes: Vec<u8>) -> BTreeMap<Vec<u8>, Arc<[u8]>> {
    BTreeMap::from([(HASH.to_vec(), bytes.into())])
}

/// The type `path` of a project holding a bundle of `types`.
fn saved(path: &str, types: Vec<TypeOwned>, skipped: &[&str]) -> SavedType {
    SavedType::read(&type_ref(path), &in_project(bundle(types, skipped)), &KnownTypes::default()).expect("reads")
}

fn tree(saved: &SavedType) -> TypeTree {
    saved.structure(&no_resolve).expect("a tree")
}

fn fields(node: &TypeNode) -> &[TreeField] {
    let Shape::Struct { fields } = &node.shape else {
        panic!("no struct: {node:?}")
    };
    fields
}

fn bits(n: u64) -> Size {
    Size::Fixed(Bits::new(n))
}

fn place(start: u64, len: u64) -> Place {
    Place { start: Bits::new(start), len: Bits::new(len) }
}

fn record_fields(record: &Record) -> &[RecordField] {
    let RecordKind::Struct { fields, .. } = &record.kind else {
        panic!("no struct: {record:?}")
    };
    fields
}

fn burst() -> SavedType {
    SavedType::read(&eventfull_core::type_ref_owned("Burst"), &BTreeMap::new(), &KnownTypes::default()).expect("eventfull's own")
}

#[test]
fn a_burst_has_units_and_places() {
    let burst = burst();
    assert!(matches!(burst.found(), FoundIn::Known(None)), "the project does not hold it");
    let tree = tree(&burst);
    assert_eq!(tree.root.name, "Burst");
    assert_eq!(
        tree.root.owner.as_ref().map(|o| (o.krate.crate_id.as_str(), o.wire)),
        Some(("eventfull_core", Some(saved_wire())))
    );
    assert!(tree.root.docs.concat().len() > 10, "{:?}", tree.root.docs);
    let seen: Vec<_> = fields(&tree.root).iter().map(|f| (f.name.as_str(), f.ty.shape.clone(), f.place)).collect();
    let number = |unit: Option<&str>| Shape::Quantity { unit: unit.map(Into::into), stored: "f32".into() };
    let energy = seen.iter().find(|f| f.0 == "energy").expect("energy");
    assert_eq!(energy.1, number(Some("s")), "a ratio times a second");
    assert!(seen.iter().any(|f| f.1 == number(Some("Hz"))));
    assert!(seen.iter().any(|f| f.1 == number(None)), "a ratio has no unit");
    assert_eq!(seen.first().and_then(|f| f.2), Some(place(0, 32)));
    assert_eq!(
        seen.last().map(|f| (&f.1, f.2)),
        Some((&Shape::Plain, Some(place(160, 1)))),
        "a bool after five numbers"
    );
    assert_eq!(tree.item.bytes(), Some(Bytes::new(21)));
    assert!(!tree.cut);
}

#[test]
fn a_burst_is_kept_with_the_numbers_it_names() {
    let burst = burst();
    let record = burst.record(burst.entry().expect("an entry")).expect("its entry");
    assert_eq!((record.name.as_str(), record.krate), ("Burst", 0));
    assert!(matches!(
        record.kind,
        RecordKind::Struct {
            size: ElementSize::Unsized,
            sparse: false,
            transparent: false,
            ..
        }
    ));
    let energy = record_fields(&record).iter().find(|f| f.name.as_deref() == Some("energy")).expect("energy");
    let no = |name: &str| record.names.iter().find(|n| n.name.as_deref() == Some(name)).map(|n| n.no.0).expect("named");
    let (fixed, times, ratio, second) = (no("Fixed"), no("units::Times"), no("units::Ratio"), no("units::Second"));
    let (one, unbounded) = (no("prefix::One"), no("Unbounded"));
    assert_eq!(
        energy.kept.to_string(),
        format!("Instance {fixed} ⟨{times}⟨{ratio}, {second}⟩, {one}, F32, {unbounded}⟩")
    );
    assert_eq!(energy.reads_as, "Fixed<units::Times<units::Ratio, units::Second>, prefix::One, f32, Unbounded>");

    let around = burst.around();
    let second = record.names.iter().find(|n| n.no.0 == second).expect("named");
    let krate = around.crates.get(second.krate.expect("a crate") as usize).expect("listed");
    assert_eq!(krate.krate.crate_id, "exact_units");
    assert!(second.signature.as_ref().is_some_and(|s| !s.is_empty()), "kept by name and signature");
    let entry = burst.record(second.no).expect("a number leads to its entry");
    assert_eq!(entry.kind, RecordKind::NameOnly { signature: second.signature.clone().expect("above") });
    assert_eq!(around.crates.first().and_then(|c| c.wire), Some(saved_wire()));
    assert!(around.types.get() > 100);

    let index = record_fields(&record).iter().position(|f| f.name.as_deref() == Some("energy")).expect("above");
    let text = burst.field_text(burst.entry().expect("an entry"), FieldAt::Struct(index)).expect("its text");
    assert!(text.text.contains("ident: Some(") && text.text.contains("\"energy\"") && !text.cut, "{}", text.text);
    assert!(
        burst
            .entry_text(burst.entry().expect("an entry"))
            .is_some_and(|whole| whole.text.contains("\"Burst\"") && whole.text.len() > text.text.len())
    );
}

#[test]
fn nested_structs_have_places_in_the_item() {
    let inner = structure("Inner", vec![field("flag", TypeOwned::Bool), field("wide", num(NumericBaseType::U16))]);
    let outer = structure(
        "Outer",
        vec![
            field("first", TypeOwned::Bool),
            field("inner", at(1)),
            field("text", TypeOwned::String),
            field("last", TypeOwned::Bool),
        ],
    );
    let tree = tree(&saved("Outer", vec![TypeOwned::Struct(outer), TypeOwned::Struct(inner)], &[]));
    let [first, inner, text, last] = fields(&tree.root) else {
        panic!("four fields")
    };
    assert_eq!(
        (first.place, inner.place),
        (Some(place(0, 1)), Some(place(8, 24))),
        "an evolvable struct starts a byte"
    );
    assert_eq!(inner.ty.docs, ["What Inner is."]);
    let places: Vec<_> = fields(&inner.ty).iter().map(|f| f.place).collect();
    assert_eq!(places, [Some(place(8, 1)), Some(place(16, 16))], "from the item's start");
    assert_eq!((text.place, last.place), (None, None), "a text is as long as it is");
    assert_eq!((inner.ty.size, text.ty.size, tree.item), (bits(24), Size::Varies, Size::Varies));
}

/// Nested evolvable structs keep their lengths at the back, in nibbles: the size is what the writer makes.
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Deep {
    pub a: bool,
    pub b: Low,
    pub c: Low,
    pub d: bool,
}

/// See [Deep].
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Low {
    pub flag: bool,
    pub wide: u64,
}

#[test]
fn a_size_is_what_the_writer_makes() {
    let low = structure("Low", vec![field("flag", TypeOwned::Bool), field("wide", num(NumericBaseType::U64))]);
    let deep = structure(
        "Deep",
        vec![
            field("a", TypeOwned::Bool),
            field("b", at(1)),
            field("c", at(1)),
            field("d", TypeOwned::Bool),
        ],
    );
    let tree = tree(&saved("Deep", vec![TypeOwned::Struct(deep), TypeOwned::Struct(low)], &[]));
    let value = Low { flag: true, wide: 7 };
    let written = Deep { a: true, b: value.clone(), c: value, d: true }.to_ww_bytes_owned().expect("writes");
    assert_eq!(tree.item.bytes(), Some(Bytes::new(written.len() as u64)));
    assert_eq!(fields(&tree.root).last().and_then(|f| f.place), Some(place(8 + 2 * 9 * 8, 1)));
}

#[test]
fn an_enum_shows_its_variants() {
    let one = |ty| FieldsOwned::Unnamed(vec![FieldOwned { ident: None, ..field("", ty) }]);
    let id = |wide| {
        let mut remote = variant("Remote", 9, FieldsOwned::Named(vec![field("len", num(NumericBaseType::U8))]));
        remote.since = Some(WireVersion::new(1, 2));
        remote.docs = vec!["Asks for a frame.".into()];
        enumeration("Id", vec![variant("Standard", 0, one(num(wide))), remote])
    };
    let differ = saved("Id", vec![id(NumericBaseType::U16)], &[]);
    let of_differ = tree(&differ);
    let Shape::Enum { variants } = &of_differ.root.shape else {
        panic!("no enum")
    };
    let [standard, remote] = variants.as_slice() else {
        panic!("two variants")
    };
    assert_eq!((standard.name.as_str(), standard.discriminant, remote.discriminant), ("Standard", 0, 9));
    assert_eq!(
        standard.fields.first().map(|f| (f.name.as_str(), f.place)),
        Some(("0", Some(place(8, 16)))),
        "after its nibble"
    );
    assert_eq!(
        (remote.since, remote.docs.as_slice()),
        (Some(WireVersion::new(1, 2)), &["Asks for a frame.".to_owned()][..])
    );
    assert_eq!(of_differ.item, Size::Varies, "the variants differ in length");
    assert_eq!(
        tree(&saved("Id", vec![id(NumericBaseType::U8)], &[])).item.bytes(),
        Some(Bytes::new(2)),
        "both take two bytes"
    );

    let record = differ.record(differ.entry().expect("an entry")).expect("its entry");
    let RecordKind::Enum { repr, variants, .. } = &record.kind else {
        panic!("no enum")
    };
    assert_eq!(*repr, Repr::UNib32);
    let kept: Vec<_> = variants.iter().flat_map(|v| &v.fields).map(|f| (f.name.clone(), f.kept.to_string())).collect();
    assert_eq!(kept, [(None, "U16".to_owned()), (Some("len".to_owned()), "U8".to_owned())]);
    let text = differ
        .field_text(differ.entry().expect("an entry"), FieldAt::Variant { variant: 1, field: 0 })
        .expect("its text");
    assert!(text.text.contains("\"len\""));
    assert!(
        differ.field_text(differ.entry().expect("an entry"), FieldAt::Struct(0)).is_none(),
        "an enum has no fields of its own"
    );
}

#[test]
fn an_optional_field_says_what_it_holds_and_since_when() {
    let mut gap = field("gap", option(num(NumericBaseType::U32)));
    gap.since = Some(WireVersion::new(1, 3));
    gap.default = Some(ValueOwned::Option(None));
    gap.docs = vec!["Time to the one before.".into()];
    let flag = field("held", TypeOwned::Flag);
    let held = field("held", option(num(NumericBaseType::U8)));
    let saved = saved(
        "Item",
        vec![TypeOwned::Struct(structure(
            "Item",
            vec![field("on", TypeOwned::Bool), flag, held, gap],
        ))],
        &[],
    );
    let tree = tree(&saved);
    let [_, flag, held, gap] = fields(&tree.root) else {
        panic!("four fields")
    };
    assert_eq!(flag.place, Some(place(1, 1)), "the presence bit moved to the front");
    assert_eq!((held.place, held.ty.size, gap.place), (None, Size::Varies, None));
    let Shape::Holds(parts) = &gap.ty.shape else {
        panic!("no option: {gap:?}")
    };
    let [(PartRole::Some, inner)] = parts.as_slice() else {
        panic!("one part")
    };
    assert_eq!((inner.name.as_str(), inner.size, gap.ty.name.as_str()), ("u32", bits(32), "Option<u32>"));
    assert_eq!((gap.since, gap.default.as_deref()), (Some(WireVersion::new(1, 3)), Some("None")));
    assert_eq!(gap.docs, ["Time to the one before."]);

    let record = saved.record(saved.entry().expect("an entry")).expect("its entry");
    let kept = record_fields(&record).last().expect("gap");
    assert_eq!(
        (kept.kept.to_string().as_str(), kept.reads_as.as_str(), kept.since),
        ("Option⟨U32⟩", "Option<u32>", gap.since)
    );
    assert!(kept.default.is_some());
}

#[test]
fn a_presence_bit_is_before_what_it_tells_of() {
    let mut bit = structure("Bit", vec![field("a", TypeOwned::Bool)]);
    bit.size = ElementSize::SelfDescribing;
    // where `a` lies in an item of a bool and `fields`
    let place_of_a = |more: Vec<FieldOwned>| {
        let fields_of_item = [vec![field("on", TypeOwned::Bool)], more].concat();
        let types = vec![TypeOwned::Struct(structure("Item", fields_of_item)), TypeOwned::Struct(bit.clone())];
        let tree = tree(&saved("Item", types, &[]));
        let mut node = &fields(&tree.root).last().expect("a field").ty;
        while let Shape::Holds(parts) = &node.shape {
            node = &parts.last().expect("a part").1;
        }
        fields(node).first().and_then(|f| f.place)
    };
    assert_eq!(place_of_a(vec![field("x", option(at(1)))]), Some(place(2, 1)));
    assert_eq!(
        place_of_a(vec![field("x", TypeOwned::Flag), field("x", option(at(1)))]),
        Some(place(2, 1)),
        "written once"
    );
    assert_eq!(place_of_a(vec![field("x", option(option(at(1))))]), Some(place(3, 1)), "one for each option");
    let pair = TypeOwned::Tuple(vec![TypeOwned::Bool, option(at(1))]);
    assert_eq!(place_of_a(vec![field("x", pair)]), Some(place(3, 1)), "in a tuple too");
}

#[test]
fn a_generic_type_is_shown_with_its_arguments() {
    let mut timed = structure(
        "Timed",
        vec![
            field("value", TypeOwned::Param(UNib32(0))),
            field(
                "raw",
                TypeOwned::Array {
                    len: Length::Param(UNib32(1)),
                    ty: num(NumericBaseType::U8).into(),
                },
            ),
        ],
    );
    timed.generics = vec![
        GenericParamOwned { ident: "T".into(), kind: GenericParamKindOwned::Type },
        GenericParamOwned {
            ident: "N".into(),
            kind: GenericParamKindOwned::Const { ty: num(NumericBaseType::U32) },
        },
    ];
    let instance = TypeOwned::Instance {
        type_idx: UNib32(1),
        args: vec![
            GenericArgOwned::Type(num(NumericBaseType::U16)),
            GenericArgOwned::Const(ValueOwned::Numeric(NumericValue::U32(3))),
        ],
    };
    let bytes = bundle(
        vec![
            TypeOwned::Struct(structure("Item", vec![field("timed", instance)])),
            TypeOwned::Struct(timed),
        ],
        &[],
    );
    let saved = SavedType::read(&type_ref("Item"), &in_project(bytes.clone()), &KnownTypes::default()).expect("reads");
    let tree = tree(&saved);
    let timed = &fields(&tree.root).first().expect("one field").ty;
    assert_eq!((timed.name.as_str(), timed.size), ("Timed<u16, 3>", bits(5 * 8)));
    let inside: Vec<_> = fields(timed).iter().map(|f| (f.ty.name.as_str(), f.place)).collect();
    assert_eq!(inside, [("u16", Some(place(0, 16))), ("[u8; 3]", Some(place(16, 24)))]);

    let mut stored = ww_self::snapshot::decode(&bytes).expect("a bundle");
    ww_self::generics::prepare(&mut stored).expect("its generic type resolves");
    let stored = in_project(ww_self::snapshot::encode(&stored).expect("encodes"));
    let stored = SavedType::read(&type_ref("Item"), &stored, &KnownTypes::default()).expect("reads");
    assert_eq!(
        format!("{:?}", self::tree(&stored).root),
        format!("{:?}", tree.root),
        "stored with its instances, it is the same"
    );

    let entry = saved.record(EntryNo(1)).expect("the generic definition");
    let RecordKind::Struct { generics, .. } = &entry.kind else {
        panic!("no struct")
    };
    assert_eq!(generics, &["T", "N"]);
    let kept: Vec<_> = record_fields(&entry).iter().map(|f| (f.kept.to_string(), f.reads_as.as_str())).collect();
    assert_eq!(kept, [("Param 0".to_owned(), "T"), ("Array⟨U8, N⟩".to_owned(), "[u8; N]")]);
}

#[test]
fn a_recursive_type_ends_where_it_repeats() {
    let node = structure(
        "Node",
        vec![
            field("value", num(NumericBaseType::U8)),
            field("next", option(TypeOwned::Box(at(0).into()))),
        ],
    );
    let saved = saved("Node", vec![TypeOwned::Struct(node)], &[]);
    let tree = tree(&saved);
    let Shape::Holds(some) = &fields(&tree.root).last().expect("next").ty.shape else {
        panic!("no option")
    };
    let Some((PartRole::Some, TypeNode { shape: Shape::Holds(boxed), .. })) = some.first() else {
        panic!("no box: {some:?}")
    };
    let Some((PartRole::Boxed, again)) = boxed.first() else {
        panic!("an empty box")
    };
    assert_eq!((again.name.as_str(), &again.shape), ("Node", &Shape::Recursive));
    assert!(!tree.cut, "nothing is missing");
    let record = saved.record(saved.entry().expect("an entry")).expect("its entry");
    assert_eq!(record.names.iter().map(|n| n.no).collect::<Vec<_>>(), [saved.entry().expect("an entry")]);
}

#[test]
fn a_type_that_only_a_name_is_kept_of_keeps_its_place() {
    let args = |unit: u32, scale: u32| {
        let args = [at(unit), at(scale), num(NumericBaseType::I32), at(5)];
        TypeOwned::Instance {
            type_idx: UNib32(1),
            args: args.into_iter().map(GenericArgOwned::Type).collect(),
        }
    };
    let item = structure(
        "Item",
        vec![
            field("t", args(2, 3)),
            field("own", args(4, 3)),
            field("lost", at(4)),
            field("after", TypeOwned::Bool),
        ],
    );
    let skipped = ["Fixed", "units::Second", "prefix::Milli", "units::Parrot", "Unbounded"];
    let tree = tree(&saved("Item", vec![TypeOwned::Struct(item)], &skipped));
    let [t, own, lost, after] = fields(&tree.root) else {
        panic!("four fields")
    };
    assert_eq!(t.ty.shape, Shape::Quantity { unit: Some("ms".into()), stored: "i32".into() });
    assert_eq!(
        own.ty.shape,
        Shape::Quantity { unit: None, stored: "i32".into() },
        "a unit no one knows is not made up"
    );
    assert_eq!((t.place, own.place), (Some(place(0, 32)), Some(place(32, 32))));
    assert_eq!(
        (&lost.ty.shape, lost.ty.size, lost.ty.name.as_str()),
        (&Shape::NameOnly, Size::Unknown, "units::Parrot")
    );
    assert_eq!(lost.ty.owner.as_ref().map(|o| o.krate.crate_id.as_str()), Some("exact_units"));
    assert_eq!((after.place, tree.item), (None, Size::Unknown));
}

/// The type of a project's entry, which has a time of another crate and a field newer than the type.
fn entry_at(wire: WireVersion) -> SavedType {
    let mut ty = eventfull_core::type_ref_owned("Entry");
    ty.bundle = HASH.to_vec();
    ty.wire = Some(wire);
    SavedType::read(&ty, &BTreeMap::new(), &KnownTypes::default()).expect("its wire line is read")
}

#[test]
fn a_bundle_at_hand_gives_the_fields_of_a_type_kept_by_name() {
    let entry = entry_at(saved_wire());
    let wall = |tree: &TypeTree| fields(&tree.root).iter().find(|f| f.name == "wall").expect("wall").ty.clone();
    let alone = tree(&entry);
    assert!(!alone.filled, "nothing to fill it from");
    let alone = wall(&alone);
    assert_eq!((alone.name.as_str(), &alone.shape), ("Tick", &Shape::NameOnly));

    let view = ww_self::snapshot::decode(eventfull_view::SOURCE_BUNDLE).expect("this crate's own");
    let known = entry.structure(&|_krate| Some(&view)).expect("a tree");
    assert!(known.filled, "a part is from the other bundle");
    let known = wall(&known);
    assert!(matches!(&known.shape, Shape::Struct { fields } if !fields.is_empty()), "{known:?}");
    assert_eq!(known.owner.as_ref().map(|o| o.krate.crate_id.as_str()), Some("eventfull_time"));
}

#[test]
fn a_field_newer_than_the_file_may_be_missing_from_it() {
    let place = |wire| {
        let of = tree(&entry_at(wire));
        fields(&of.root).iter().find(|f| f.name == "place").map(|f| (f.since, f.held)).expect("place")
    };
    let since = Some(WireVersion::new(4, 6));
    assert_eq!(place(WireVersion::new(4, 5)), (since, false));
    assert_eq!(place(WireVersion::new(4, 6)), (since, true));
}

#[test]
fn a_type_without_a_bundle_is_refused_by_name() {
    let refused = |ty: &TypeRefOwned, bundles: BTreeMap<Vec<u8>, Arc<[u8]>>| {
        SavedType::read(ty, &bundles, &KnownTypes::default()).expect_err("refused")
    };
    assert!(matches!(refused(&type_ref("Item"), BTreeMap::new()), TypeError::NoBundle));
    assert!(matches!(refused(&type_ref("Item"), in_project(vec![1, 2, 3])), TypeError::Bundle(_)));
    let other = in_project(bundle(vec![TypeOwned::Struct(structure("Other", vec![]))], &[]));
    assert!(matches!(refused(&type_ref("Item"), other), TypeError::NoType));
}

#[test]
fn an_earlier_builds_type_is_read_by_the_later_definition() {
    let mut earlier = eventfull_core::type_ref_owned("Burst");
    earlier.bundle = HASH.to_vec();
    earlier.wire = Some(saved_wire());
    let saved = SavedType::read(&earlier, &BTreeMap::new(), &KnownTypes::default()).expect("its wire line is read");
    assert!(matches!(saved.found(), FoundIn::Known(Some(_))));
    assert!(fields(&tree(&saved).root).iter().all(|f| f.held));
    earlier.wire = None;
    assert!(matches!(
        SavedType::read(&earlier, &BTreeMap::new(), &KnownTypes::default()),
        Err(TypeError::Differs(_))
    ));
}

#[test]
fn a_bundle_in_the_project_says_its_size() {
    let bytes = bundle(vec![TypeOwned::Struct(structure("Item", vec![]))], &[]);
    let len = Bytes::new(bytes.len() as u64);
    let saved = SavedType::read(&type_ref("Item"), &in_project(bytes), &KnownTypes::default()).expect("reads");
    assert_eq!(saved.found(), FoundIn::Project(len));
    assert_eq!(tree(&saved).item.bytes(), Some(Bytes::new(0)));
}

/// How many nodes `node` has, and how deep it goes.
fn extent(node: &TypeNode) -> (u32, u32) {
    let inside: Vec<&TypeNode> = match &node.shape {
        Shape::Struct { fields } => fields.iter().map(|f| &f.ty).collect(),
        Shape::Enum { variants } => variants.iter().flat_map(|v| &v.fields).map(|f| &f.ty).collect(),
        Shape::Holds(parts) => parts.iter().map(|(_, node)| node).collect(),
        _ => vec![],
    };
    inside.into_iter().map(extent).fold((1, 1), |(count, depth), (n, d)| (count + n, depth.max(d + 1)))
}

#[test]
fn a_tree_that_doubles_at_every_level_is_cut() {
    let level = |i: u32| TypeOwned::Struct(structure(&format!("L{i}"), vec![field("a", at(i + 1)), field("b", at(i + 1))]));
    let mut types: Vec<_> = (0..30).map(level).collect();
    types.push(TypeOwned::Struct(structure("End", vec![])));
    let tree = tree(&saved("L0", types, &[]));
    let (count, _) = extent(&tree.root);
    assert!(tree.cut && count <= 2 * TREE_NODES_MAX, "{count} nodes");
    assert_eq!(tree.item, Size::Unknown, "too large to lay out");
}

#[test]
fn a_tree_that_goes_deep_is_cut() {
    let level = |i: u32| TypeOwned::Struct(structure(&format!("L{i}"), vec![field("a", at(i + 1))]));
    let mut types: Vec<_> = (0..40).map(level).collect();
    types.push(TypeOwned::Struct(structure("End", vec![])));
    let tree = tree(&saved("L0", types, &[]));
    let (_, depth) = extent(&tree.root);
    assert!(tree.cut && depth <= TREE_DEPTH_MAX + 2, "{depth} deep");
}

fn array(ty: TypeOwned, len: u32) -> TypeOwned {
    TypeOwned::Array { len: Length::Fixed(UNib32(len)), ty: ty.into() }
}

#[test]
fn a_huge_array_is_laid_out_and_one_past_any_file_is_not() {
    let max = u64::from(u32::MAX);
    let small = structure("Small", vec![field("a", TypeOwned::Bool)]);
    let cube = array(array(num(NumericBaseType::U16), u32::MAX), u32::MAX);
    let item = structure(
        "Item",
        vec![
            field("plain", array(num(NumericBaseType::U16), u32::MAX)),
            field("own", array(at(1), u32::MAX)),
            field("cube", cube),
        ],
    );
    let tree = tree(&saved("Item", vec![TypeOwned::Struct(item), TypeOwned::Struct(small)], &[]));
    let sizes: Vec<_> = fields(&tree.root).iter().map(|f| f.ty.size).collect();
    assert_eq!(
        sizes,
        [bits(16 * max), bits((8 + 4) * max), Size::Unknown],
        "each evolvable element has its byte and its length"
    );
}

/// Elements of 12 bits that start with a whole byte: every other one starts in the middle of a byte.
#[derive_shrink_wrap(owned, final_structure, derive(Debug, Clone, Copy, PartialEq))]
pub struct Uneven {
    pub byte: u8,
    pub low: Nibble,
}

/// See [Uneven].
#[derive_shrink_wrap(owned, derive(Debug, Clone, PartialEq))]
pub struct Row {
    pub on: bool,
    pub all: [Uneven; 5],
    pub last: bool,
}

#[test]
fn an_array_leaves_the_gaps_the_writer_leaves() {
    let mut uneven = structure("Uneven", vec![field("byte", num(NumericBaseType::U8)), field("low", num(NumericBaseType::Nibble))]);
    uneven.size = ElementSize::UnsizedFinalStructure;
    let row = structure(
        "Row",
        vec![
            field("on", TypeOwned::Bool),
            field("all", array(at(1), 5)),
            field("last", TypeOwned::Bool),
        ],
    );
    let tree = tree(&saved("Row", vec![TypeOwned::Struct(row), TypeOwned::Struct(uneven)], &[]));
    let one = Uneven { byte: 1, low: Nibble::new(2).expect("four bits") };
    let written = Row { on: true, all: [one; 5], last: true }.to_ww_bytes_owned().expect("writes");
    assert_eq!(tree.item.bytes(), Some(Bytes::new(written.len() as u64)));
    let places: Vec<_> = fields(&tree.root).iter().map(|f| f.place).collect();
    assert_eq!(places, [Some(place(0, 1)), Some(place(8, 4 * 16 + 12)), Some(place(84, 1))]);
}

#[test]
fn a_struct_inside_itself_has_no_size() {
    let endless = structure("Endless", vec![field("again", TypeOwned::Box(at(0).into()))]);
    assert_eq!(tree(&saved("Endless", vec![TypeOwned::Struct(endless)], &[])).item, Size::Unknown);
}

#[test]
fn docs_repeated_past_the_limit_are_cut() {
    let mut told = structure("Told", vec![]);
    told.docs = vec!["d".repeat(TREE_TEXT_BYTES_MAX / 4)];
    let item = structure("Item", (0..8).map(|i| field(&format!("f{i}"), at(1))).collect());
    let tree = tree(&saved("Item", vec![TypeOwned::Struct(item), TypeOwned::Struct(told)], &[]));
    let docs = |node: &TypeNode| node.docs.iter().map(String::len).sum::<usize>();
    let copied: usize = fields(&tree.root).iter().map(|f| docs(&f.ty)).sum();
    assert!(tree.cut && copied <= TREE_TEXT_BYTES_MAX, "{copied} bytes");
    assert_eq!(fields(&tree.root).len(), 8, "every field is there");
}

#[test]
fn an_enum_of_a_million_names_is_cut() {
    let of = (0..1_000_000).map(|i| variant("V", i, FieldsOwned::Unit)).collect();
    let item = structure("Item", (0..64).map(|i| field(&format!("f{i}"), at(1))).collect());
    let tree = tree(&saved("Item", vec![TypeOwned::Struct(item), enumeration("Many", of)], &[]));
    let Some(Shape::Enum { variants }) = fields(&tree.root).first().map(|f| &f.ty.shape) else {
        panic!("no enum")
    };
    assert!(tree.cut && variants.len() <= TREE_NODES_MAX as usize);
    assert_eq!(tree.item, Size::Varies, "the numbers of the variants differ in length");
}

#[test]
fn a_huge_record_is_cut() {
    let many = (0..RECORD_ROWS_MAX + 10)
        .map(|i| field(&format!("a_field_with_a_long_name_to_fill_the_text_{i:0200}"), TypeOwned::Bool))
        .collect();
    let of_many = saved("Many", vec![TypeOwned::Struct(structure("Many", many))], &[]);
    let record = of_many.record(of_many.entry().expect("an entry")).expect("its entry");
    assert!(record.cut);
    assert_eq!(record_fields(&record).len(), RECORD_ROWS_MAX);
    let text = of_many.entry_text(of_many.entry().expect("an entry")).expect("its text");
    assert_eq!((text.cut, text.text.len()), (true, RECORD_TEXT_BYTES_MAX));

    let wide = TypeOwned::Tuple(vec![TypeOwned::Bool; KEPT_TYPES_MAX + 10]);
    let of_wide = saved("Wide", vec![TypeOwned::Struct(structure("Wide", vec![field("all", wide)]))], &[]);
    let record = of_wide.record(of_wide.entry().expect("an entry")).expect("its entry");
    let kept = &record_fields(&record).first().expect("all").kept;
    assert!(record.cut && kept.cut && kept.to_string().ends_with(".."));
    assert!(of_wide.record(EntryNo(99)).is_none());
}
