use eventfull_module_api::{
    ARGUMENTS_MAX, CALL_CONTRACT, ColumnOwned, ENTRY_COLUMNS_MAX, Effect, Element, EntryOwned, FIT_TYPES_MAX, FITS_MAX, FitsOwned,
    HELP_MAX, ID_MAX, ItemTypeOwned, LABEL_MAX, MENU_ENTRIES_MAX, NAME_MAX, Needs, NeedsOwned, PLACES_MAX, Part, PlaceOwned, RunsOwned,
    Served, ServedOwned, SettingsGroup, SettingsGroupOwned, Shape, ShapeError, ShapeOwned, VERSION,
};
use shrink_wrap::prelude::*;
use ww_version::{FullVersionOwned, VersionOwned};

/// The shape as it was before it had menu entries.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq))]
struct OldShape<'i> {
    module: &'i str,
    label: &'i str,
    version: &'i str,
    licence: &'i str,
    serves: RefVec<'i, Served<'i>>,
    groups: RefVec<'i, SettingsGroup<'i>>,
    needs: Needs<'i>,
}

fn old() -> OldShapeOwned {
    OldShapeOwned {
        module: "tech.vhrd.smooth".into(),
        label: "Smoothing".into(),
        version: "1.0.0".into(),
        licence: "MIT".into(),
        serves: vec![ServedOwned {
            contract: FullVersionOwned {
                crate_id: "eventfull_step_api".into(),
                version: VersionOwned::new(0, 1, 0),
            },
            wire: VERSION,
            about: vec![1, 2, 3],
        }],
        groups: vec![],
        needs: NeedsOwned::default(),
    }
}

fn entry(id: &str) -> EntryOwned {
    EntryOwned {
        id: id.into(),
        label: "Smooth".into(),
        help: "Averages the rows around each row.".into(),
        places: vec![PlaceOwned::Modules],
        group: 0,
        runs: RunsOwned::Work { contract: "eventfull_step_api".into(), name: "mean".into() },
    }
}

fn shape(entries: Vec<EntryOwned>) -> ShapeOwned {
    let OldShapeOwned { module, label, version, licence, serves, groups, needs } = old();
    ShapeOwned { module, label, version, licence, serves, groups, needs, entries }
}

/// The same module, which also serves the contract of calls.
fn with_calls(entries: Vec<EntryOwned>) -> Vec<u8> {
    let mut shape = shape(entries);
    let mut calls = shape.serves[0].clone();
    calls.contract.crate_id = CALL_CONTRACT.into();
    shape.serves.push(calls);
    shape.to_ww_bytes_owned().expect("encodes")
}

fn bytes(entries: Vec<EntryOwned>) -> Vec<u8> {
    shape(entries).to_ww_bytes_owned().expect("encodes")
}

/// Whether a shape is taken whose one entry is the good one after `change`.
fn read(change: impl FnOnce(&mut EntryOwned)) -> Result<(), ShapeError> {
    let mut changed = entry("mean");
    change(&mut changed);
    Shape::read(&bytes(vec![changed])).map(drop)
}

fn item(path: &str) -> ItemTypeOwned {
    ItemTypeOwned { crate_id: "bus_items".into(), path: path.into(), wire: VERSION }
}

fn column(name: &str, unit: &str) -> ColumnOwned {
    ColumnOwned { name: name.into(), unit: unit.into() }
}

fn host(command: &str, arguments: Vec<u8>) -> RunsOwned {
    RunsOwned::Host { command: command.into(), arguments, takes_clicked: true }
}

const fn too_long(part: Part, len: usize, max: usize) -> Result<(), ShapeError> {
    Err(ShapeError::TooLong { part, len, max })
}

#[test]
fn an_older_shape_reads_without_entries() {
    let bytes = old().to_ww_bytes_owned().expect("encodes");
    assert!(Shape::read(&bytes).expect("reads").entries.is_empty());
    assert_eq!(ShapeOwned::from_ww_bytes_owned(&bytes).expect("decodes"), shape(vec![]));
}

#[test]
fn an_older_host_reads_a_shape_with_entries() {
    for entries in [vec![], vec![entry("mean")], vec![entry("mean"), entry("median")]] {
        let read = OldShapeOwned::from_ww_bytes_owned(&bytes(entries)).expect("decodes");
        assert_eq!(read, old());
    }
}

#[test]
fn every_kind_of_entry_reads_back_whole() {
    let mut whole = entry("mean");
    whole.group = 255;
    whole.places = vec![
        PlaceOwned::Modules,
        PlaceOwned::Lane {
            fits: vec![
                FitsOwned::Events { types: vec![item("can::Frame")] },
                FitsOwned::Series { elements: vec![Element::ComplexF32, Element::Bool] },
            ],
        },
        PlaceOwned::Selection { fits: vec![] },
        PlaceOwned::Table {
            columns: vec![column("load current", "mA"), column("sample", "")],
        },
        PlaceOwned::Device { api: "radio_api".into(), wire: VERSION },
    ];
    let runs = [
        RunsOwned::Panel { id: "state".into() },
        host("table.open-beside", vec![0, 255]),
        RunsOwned::Call { name: "reset_all".into(), effect: Effect::Destructive },
    ];
    let more = runs.into_iter().enumerate().map(|(n, runs)| EntryOwned { runs, ..entry(&format!("more-{n}")) });
    let entries: Vec<_> = [whole].into_iter().chain(more).collect();
    let bytes = with_calls(entries.clone());
    assert_eq!(Shape::read(&bytes).expect("reads").entries.len(), 4);
    assert_eq!(ShapeOwned::from_ww_bytes_owned(&bytes).expect("decodes").entries, entries);
}

#[test]
fn kinds_of_a_newer_version_are_kept() {
    let newer = EntryOwned {
        places: vec![
            PlaceOwned::Newer(77),
            PlaceOwned::Lane {
                fits: vec![FitsOwned::Newer(77), FitsOwned::Series { elements: vec![Element::Newer(77)] }],
            },
        ],
        runs: RunsOwned::Newer(77),
        ..entry("later")
    };
    let entries = vec![newer, entry("mean")];
    let bytes = bytes(entries.clone());
    Shape::read(&bytes).expect("reads");
    assert_eq!(ShapeOwned::from_ww_bytes_owned(&bytes).expect("decodes").entries, entries);
}

#[test]
fn entries_at_their_limits_are_taken() {
    let mut full = entry("full");
    full.label = "x".repeat(LABEL_MAX);
    full.help = "x".repeat(HELP_MAX);
    let types = FitsOwned::Events { types: vec![item(&"p".repeat(NAME_MAX)); FIT_TYPES_MAX] };
    let columns = vec![column(&"n".repeat(NAME_MAX), &"u".repeat(NAME_MAX)); ENTRY_COLUMNS_MAX];
    full.places = vec![PlaceOwned::Modules; PLACES_MAX - 2];
    full.places.push(PlaceOwned::Lane { fits: vec![types; FITS_MAX] });
    full.places.push(PlaceOwned::Table { columns });
    full.runs = host(&"c".repeat(ID_MAX), vec![7; ARGUMENTS_MAX]);
    let others = (1..MENU_ENTRIES_MAX).map(|n| entry(&format!("e{n}")));
    Shape::read(&bytes([full].into_iter().chain(others).collect())).expect("reads");
}

#[test]
fn what_is_too_long_in_an_entry_is_named() {
    let many = Shape::read(&bytes(vec![entry("a"); MENU_ENTRIES_MAX + 1])).map(drop);
    assert_eq!(many, too_long(Part::Entries, MENU_ENTRIES_MAX + 1, MENU_ENTRIES_MAX));
    assert_eq!(read(|e| e.id = "a".repeat(ID_MAX + 1)), too_long(Part::EntryId, ID_MAX + 1, ID_MAX));
    assert_eq!(read(|e| e.label = "x".repeat(LABEL_MAX + 1)), too_long(Part::EntryLabel, LABEL_MAX + 1, LABEL_MAX));
    assert_eq!(read(|e| e.help = "x".repeat(HELP_MAX + 1)), too_long(Part::Help, HELP_MAX + 1, HELP_MAX));
    assert_eq!(
        read(|e| e.places = vec![PlaceOwned::Modules; PLACES_MAX + 1]),
        too_long(Part::Places, PLACES_MAX + 1, PLACES_MAX)
    );
    assert_eq!(
        read(|e| e.runs = host("open", vec![0; ARGUMENTS_MAX + 1])),
        too_long(Part::Arguments, ARGUMENTS_MAX + 1, ARGUMENTS_MAX)
    );
    assert_eq!(
        read(|e| e.runs = host(&"c".repeat(ID_MAX + 1), vec![])),
        too_long(Part::Command, ID_MAX + 1, ID_MAX)
    );
    let place = |place| read(|e| e.places = vec![place]);
    let every = FitsOwned::Series { elements: vec![] };
    assert_eq!(
        place(PlaceOwned::Selection { fits: vec![every; FITS_MAX + 1] }),
        too_long(Part::Fits, FITS_MAX + 1, FITS_MAX)
    );
    let elements = FitsOwned::Series { elements: vec![Element::U8; FIT_TYPES_MAX + 1] };
    assert_eq!(
        place(PlaceOwned::Lane { fits: vec![elements] }),
        too_long(Part::Fits, FIT_TYPES_MAX + 1, FIT_TYPES_MAX)
    );
    let types = FitsOwned::Events { types: vec![item("Frame"); FIT_TYPES_MAX + 1] };
    assert_eq!(
        place(PlaceOwned::Lane { fits: vec![types] }),
        too_long(Part::ItemType, FIT_TYPES_MAX + 1, FIT_TYPES_MAX)
    );
    assert_eq!(
        place(PlaceOwned::Table { columns: vec![column("a", ""); ENTRY_COLUMNS_MAX + 1] }),
        too_long(Part::Columns, ENTRY_COLUMNS_MAX + 1, ENTRY_COLUMNS_MAX)
    );
    assert_eq!(
        place(PlaceOwned::Table { columns: vec![column("a", &"u".repeat(NAME_MAX + 1))] }),
        too_long(Part::Columns, NAME_MAX + 1, NAME_MAX)
    );
}

#[test]
fn ids_and_texts_of_an_entry_that_could_mislead_are_refused() {
    assert_eq!(read(|e| e.id = "tech.vhrd".into()), Err(ShapeError::Id(Part::EntryId)));
    assert_eq!(read(|e| e.label = "Save\nyour work".into()), Err(ShapeError::Text(Part::EntryLabel)));
    assert_eq!(read(|e| e.help = "safe\u{202e}".into()), Err(ShapeError::Text(Part::Help)));
    assert_eq!(read(|e| e.help = " ".into()), Err(ShapeError::Empty(Part::Help)));
    assert_eq!(read(|e| e.places.clear()), Err(ShapeError::Empty(Part::Places)));
    for bad in ["", ".", "a..b", "a.", "../open", "open file", "open;rm", "Open"] {
        assert_eq!(read(|e| e.runs = host(bad, vec![])), Err(ShapeError::Id(Part::Command)), "{bad}");
    }
    let runs = |runs| read(|e| e.runs = runs);
    assert_eq!(runs(RunsOwned::Panel { id: "a/b".into() }), Err(ShapeError::Id(Part::Panel)));
    let call = RunsOwned::Call { name: "a b".into(), effect: Effect::Read };
    assert_eq!(runs(call), Err(ShapeError::Id(Part::Call)));
    let place = |place| read(|e| e.places = vec![place]);
    let api = PlaceOwned::Device { api: "Radio".into(), wire: VERSION };
    assert_eq!(place(api), Err(ShapeError::Id(Part::DeviceApi)));
    let types = FitsOwned::Events { types: vec![item("can\u{200b}::Frame")] };
    assert_eq!(place(PlaceOwned::Lane { fits: vec![types] }), Err(ShapeError::Text(Part::ItemType)));
    assert_eq!(
        place(PlaceOwned::Table { columns: vec![column("a", "m\u{1b}A")] }),
        Err(ShapeError::Text(Part::Columns))
    );
}

#[test]
fn an_entry_is_there_once_and_starts_only_works_the_module_serves() {
    let twice = Shape::read(&bytes(vec![entry("a"), entry("b"), entry("a")])).map(drop);
    assert_eq!(twice, Err(ShapeError::Twice(Part::EntryId)));
    let other = RunsOwned::Work { contract: "eventfull_export_api".into(), name: "csv".into() };
    assert_eq!(read(|e| e.runs = other), Err(ShapeError::NotServed(Part::Work)));
}

#[test]
fn an_entry_calls_only_a_module_that_serves_calls() {
    let call = EntryOwned {
        runs: RunsOwned::Call { name: "reset".into(), effect: Effect::Read },
        ..entry("reset")
    };
    let refused = Shape::read(&bytes(vec![call.clone()])).map(drop);
    assert_eq!(refused, Err(ShapeError::NotServed(Part::Call)));
    Shape::read(&with_calls(vec![call])).expect("reads");
}

/// Broken bytes may still be a shape; then every text of an entry is one to show.
#[test]
fn broken_bytes_of_entries_never_panic() {
    let good = bytes(vec![entry("a"), EntryOwned { runs: host("open", vec![1, 2]), ..entry("b") }]);
    for at in 0..good.len() {
        for flip in [0x01, 0x10, 0x80, 0xff] {
            let mut bad = good.clone();
            bad[at] ^= flip;
            if let Ok(shape) = Shape::read(&bad) {
                for entry in shape.entries.iter() {
                    let entry = entry.expect("checked before");
                    assert!(entry.label.len() <= LABEL_MAX && entry.help.len() <= HELP_MAX, "{entry:?}");
                }
            }
        }
        drop(Shape::read(&good[..at]));
    }
}
