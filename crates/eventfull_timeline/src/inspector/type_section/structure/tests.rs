use super::*;
use eventfull_view::inspect::type_tree::Bits;

fn node(name: &str, shape: Shape) -> TypeNode {
    TypeNode {
        name: name.to_owned(),
        owner: None,
        docs: Vec::new(),
        size: Size::Varies,
        shape,
    }
}

fn field(name: &str, ty: TypeNode) -> TreeField {
    TreeField {
        name: name.to_owned(),
        docs: Vec::new(),
        since: None,
        default: None,
        place: None,
        held: true,
        ty,
    }
}

fn volts() -> TypeNode {
    node("Fixed<Volt>", Shape::Quantity { unit: Some("V".to_owned()), stored: "i16".to_owned() })
}

/// A message: a level that may be absent, and a list of a struct with a mode of two variants.
fn message() -> TypeNode {
    let on = TreeVariant {
        name: "On".to_owned(),
        discriminant: 4,
        docs: vec!["Runs.".to_owned()],
        since: None,
        fields: vec![field("at", volts())],
    };
    let off = TreeVariant {
        name: "Off".to_owned(),
        discriminant: 7,
        fields: Vec::new(),
        ..on.clone()
    };
    let mode = node("Mode", Shape::Enum { variants: vec![on, off] });
    let inner = node("Inner", Shape::Struct { fields: vec![field("mode", mode)] });
    let level = node("Option<Fixed<Volt>>", Shape::Holds(vec![(PartRole::Some, volts())]));
    let list = node("Vec<Inner>", Shape::Holds(vec![(PartRole::Element, inner)]));
    let list = TreeField {
        held: false,
        default: Some("[]".to_owned()),
        ..field("list", list)
    };
    node("Message", Shape::Struct { fields: vec![field("level", level), list] })
}

fn texts(rows: &[Row]) -> Vec<Vec<String>> {
    rows.iter().map(|r| r.cells.iter().map(Cell::text).collect()).collect()
}

/// A field with parts opens level by level; one that only holds a number has its unit and nothing to open.
#[test]
fn rows_open_level_by_level() {
    let root = message();
    let mut open = BTreeSet::new();
    let (rows, ats) = rows_of(&root, &open);
    assert_eq!(ats.iter().map(|at| at.path.clone()).collect::<Vec<_>>(), [vec![0], vec![1]]);
    let roles: Vec<_> = rows.iter().map(|r| r.role).collect();
    assert_eq!(
        roles,
        [RowRole::Plain, RowRole::Fold { open: false }],
        "an option of a number has nothing more to say"
    );
    assert_eq!(texts(&rows).first().expect("a row"), &["level", "Option<Fixed<Volt>>", "V", ""]);
    let mut path = vec![1];
    for _ in 0..4 {
        open.insert(path.clone());
        path.push(0);
    }
    let (rows, ats) = rows_of(&root, &open);
    let names: Vec<_> = rows.iter().map(|r| (r.cells.first().map(Cell::text).unwrap_or_default(), r.depth)).collect();
    let named = [
        ("level", 0),
        ("list", 0),
        ("each element", 1),
        ("mode", 2),
        ("On", 3),
        ("at", 4),
        ("Off", 3),
    ];
    assert_eq!(names, named.map(|(n, d)| (n.to_owned(), d)));
    assert_eq!(texts(&rows).get(4).expect("the variant"), &["On", "= 4", "–", "Runs."]);
    assert_eq!(ats.last().map(|at| &at.path), Some(&vec![1, 0, 0, 1]));
}

/// The path each row's values are counted by, all rows of `root` open.
fn counted(root: &TypeNode) -> Vec<(String, Option<String>)> {
    let mut open = BTreeSet::new();
    loop {
        let (rows, ats) = rows_of(root, &open);
        let before = open.len();
        open.extend(ats.iter().map(|at| at.path.clone()));
        if open.len() == before {
            let names = rows.iter().map(|r| r.cells.first().map(Cell::text).unwrap_or_default());
            return names.zip(ats.into_iter().map(|at| at.counted)).collect();
        }
    }
}

/// A row finds its values by the path they are counted by: through options and variants, never into a list.
#[test]
fn a_row_has_the_path_its_values_are_counted_by() {
    let variant = |name: &str, fields| TreeVariant {
        name: name.to_owned(),
        discriminant: 0,
        docs: Vec::new(),
        since: None,
        fields,
    };
    let id = node(
        "Id",
        Shape::Enum {
            variants: vec![
                variant("Standard", vec![field("0", volts())]),
                variant("Pair", vec![field("low", volts())]),
            ],
        },
    );
    let maybe = node("Option<Id>", Shape::Holds(vec![(PartRole::Some, id)]));
    let root = node("Frame", Shape::Struct { fields: vec![field("id", maybe)] });
    let named = [
        ("id", "id"),
        ("its value", "id"),
        ("Standard", "id.Standard"),
        ("0", "id.Standard"),
        ("Pair", "id.Pair"),
        ("low", "id.Pair.low"),
    ];
    assert_eq!(counted(&root), named.map(|(name, path)| (name.to_owned(), Some(path.to_owned()))));

    let of_the_list = counted(&message());
    let (outside, inside) = of_the_list.split_at(2);
    assert_eq!(outside.iter().map(|(_, path)| path.as_deref()).collect::<Vec<_>>(), [Some("level"), Some("list")]);
    assert!(!inside.is_empty() && inside.iter().all(|(_, path)| path.is_none()), "{inside:?}");
}

/// What the file may lack, and its default, are said after a field's text.
#[test]
fn a_field_the_file_may_lack_says_so() {
    let rows = rows_of(&message(), &BTreeSet::new()).0;
    let texts = texts(&rows);
    let about = texts.last().and_then(|r| r.last()).expect("the list's text");
    assert_eq!(about, "[] where an item lacks it. The items of this file may lack it.");
}

/// An option or a list of a type without parts here has nothing to open, so its own row says why.
#[test]
fn a_type_held_without_its_parts_says_why() {
    let held = |shape| {
        node(
            "Option<Vec<T>>",
            Shape::Holds(vec![(PartRole::Some, node("Vec<T>", Shape::Holds(vec![(PartRole::Element, node("T", shape))])))]),
        )
    };
    let fields = [Shape::Recursive, Shape::NameOnly, Shape::Cut, Shape::Plain].map(|shape| field("f", held(shape)));
    let root = node("Row", Shape::Struct { fields: fields.to_vec() });
    let (rows, _) = rows_of(&root, &BTreeSet::new());
    assert!(rows.iter().all(|r| r.role == RowRole::Plain));
    let about: Vec<String> = texts(&rows).into_iter().filter_map(|mut r| r.pop()).collect();
    let said = [
        "The type it lies in: its parts are shown there.",
        "The file keeps its name alone, not its parts.",
        "Its parts are left out here.",
        "",
    ];
    assert_eq!(about, said);
}

/// A type that is one number is one row.
#[test]
fn a_type_without_fields_is_one_row() {
    let (rows, _) = rows_of(&volts(), &BTreeSet::new());
    assert_eq!(texts(&rows), [["its value", "i16", "V", ""]]);
}

#[test]
fn docs_are_joined_into_paragraphs() {
    let docs = ["One", " [two](a::b).", "", "`Three`."].map(ToOwned::to_owned);
    assert_eq!(paragraph(&docs), "One two.\nThree.");
}

#[test]
fn a_place_is_said_in_bytes_or_bits() {
    let at = |start, len| place_text(Place { start: Bits::new(start), len: Bits::new(len) });
    assert_eq!(at(32, 32), "bytes 4 to 7");
    assert_eq!(at(8, 8), "byte 1");
    assert_eq!(at(163, 1), "bit 3 of byte 20");
    assert_eq!(at(4, 8), "bit 4 of byte 0 to bit 3 of byte 1");
}

/// A type may be cut for its texts alone, so the line names each limit and does not say the parts shown reach theirs.
#[test]
fn a_type_cut_short_names_every_limit() {
    let text = cut_text();
    for limit in [
        "at most",
        &group_digits(TREE_NODES_MAX.into()),
        "32 deep",
        &group_digits(TREE_TEXT_BYTES_MAX as u64),
    ] {
        assert!(text.contains(limit), "{limit:?} in {text:?}");
    }
}

/// A track whose items are all damaged holds items, so it is not said to be empty.
#[test]
fn only_a_track_without_items_is_said_to_be_empty() {
    let of = |step, text: &str| nothing(&ProgressShown { step, share: 1.0, text: text.to_owned() });
    assert!(of(Step::Done, "").is_some_and(|t| t.starts_with("The track is empty")));
    assert!(of(Step::Following, "").is_some_and(|t| t.starts_with("Nothing is written yet")));
    assert_eq!(of(Step::Done, "40 items"), None);
    assert_eq!(of(Step::Following, "40 items"), None);
}

/// The numbers over an item of any size stand clear of each other.
#[test]
fn the_byte_numbers_do_not_touch() {
    assert_eq!(number_step(42.0, 7.0), 1, "every byte of a small item has its number");
    // a strip of 900 points: the item's bytes, and how wide its last number is
    for (bytes, widest) in [(21.0, 14.0), (900.0, 21.0), (5_000.0, 30.0), (70_000.0, 40.0), (4.0e9, 80.0)] {
        let byte_px: f32 = 900.0 / bytes;
        let step = number_step(byte_px.min(BYTE_MAX_PX), widest);
        assert!(step as f32 * byte_px.min(BYTE_MAX_PX) > widest, "{bytes} bytes: a number every {step}");
    }
}
