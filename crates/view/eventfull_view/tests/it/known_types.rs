//! The types a program knows by itself, for those a file only names (TL-358).

use std::collections::BTreeMap;

use eventfull_view::decode::{DecoderKind, Decoders};
use eventfull_view::inspect::type_tree::{FoundIn, SavedType, TypeError};
use eventfull_view::known_types::KnownTypes;
use ww_self::{TypeLocationOwned, TypeOwned};
use ww_tape::{ItemsOwned, TypeRefOwned};
use ww_version::{FullVersionOwned, VersionOwned, WireVersion};

static SNAPSHOTS: ww_snapshots::Set = ww_api::snapshot_set!();

fn known() -> KnownTypes {
    KnownTypes::new("Bench", &SNAPSHOTS)
}

/// The version of exact_units this program was built with, the newest it knows.
fn built_with() -> String {
    let known = SNAPSHOTS.versions().filter(|krate| krate.crate_id == "exact_units").map(|krate| krate.version);
    let numbers = known.map(|v| (v.major.0, v.minor.0, v.patch.0)).max();
    let (major, minor, patch) = numbers.expect("built with exact_units");
    format!("{major}.{minor}.{patch}")
}

/// A type of exact_units `version`, named with a bundle no file here holds.
fn unit(path: &str, version: (u32, u32, u32)) -> TypeRefOwned {
    TypeRefOwned {
        bundle: b"no such!".to_vec(),
        krate: FullVersionOwned::new("exact_units".into(), VersionOwned::new(version.0, version.1, version.2)),
        path: path.into(),
        wire: None,
    }
}

/// The name of the type `ty` as the program knows it, and where it was found.
fn read(ty: &TypeRefOwned) -> (String, FoundIn) {
    let saved = SavedType::read(ty, &BTreeMap::new(), &known()).expect("known");
    let record = saved.record(saved.entry().expect("an entry")).expect("its entry");
    (record.name, saved.found())
}

/// A struct with fields of a crate that states a wire version, as a file of the crate's own version names it.
fn with_wire() -> (TypeRefOwned, WireVersion) {
    let found = SNAPSHOTS.versions().find_map(|krate| {
        let bundle = SNAPSHOTS.get(&krate)?;
        let wire = bundle.crate_wire(0).filter(|w| w.revision.0 > 0)?;
        let path = bundle.types.iter().find_map(|kept| match kept {
            TypeLocationOwned::InLine { ty: TypeOwned::Struct(s), .. } if s.crate_idx.0 == 0 && s.generics.is_empty() => {
                Some(s.qualified_name())
            }
            _ => None,
        })?;
        Some((TypeRefOwned { bundle: b"no such!".to_vec(), krate, path, wire: Some(wire) }, wire))
    });
    found.expect("a snapshot with a wire version")
}

#[test]
fn a_type_named_only_is_read_from_the_program() {
    assert_eq!(read(&unit("units::Decibel", (0, 2, 0))), ("units::Decibel".into(), FoundIn::Known(None)));
}

#[test]
fn a_unit_named_by_its_symbol_is_the_plain_unit() {
    assert_eq!(read(&unit("dB", (0, 1, 0))).0, "units::Decibel");
    assert_eq!(read(&unit("Hz", (0, 1, 0))).0, "units::Hertz");
}

#[test]
fn the_files_own_definition_leads() {
    let ty = unit("units::Decibel", (0, 2, 0));
    let own = SNAPSHOTS.get(&ty.krate).expect("in the set");
    let bytes = ww_self::snapshot::encode(own).expect("encodes");
    let in_file = BTreeMap::from([(ty.bundle.clone(), bytes.into())]);
    let saved = SavedType::read(&ty, &in_file, &known()).expect("reads");
    assert!(matches!(saved.found(), FoundIn::Project(_)));

    let broken = BTreeMap::from([(ty.bundle.clone(), vec![1, 2, 3].into())]);
    let refused = SavedType::read(&ty, &broken, &known());
    assert!(matches!(refused, Err(TypeError::Bundle(_))), "damage in the file is not covered up");
}

#[test]
fn a_version_that_may_differ_is_said_and_not_shown() {
    let refused = |ty: &TypeRefOwned| SavedType::read(ty, &BTreeMap::new(), &known()).expect_err("refused");
    let later = refused(&unit("units::Decibel", (9, 1, 0)));
    let TypeError::Differs(d) = &later else { panic!("{later:?}") };
    assert_eq!((d.file.to_string(), d.known.to_string()), ("9.1.0".into(), built_with()));
    assert_eq!(
        later.to_string(),
        format!(
            "the file names exact_units 9.1.0 without a definition, and Bench knows {}, which may differ",
            built_with()
        )
    );

    let (mut ty, wire) = with_wire();
    ty.wire = Some(WireVersion::new(wire.line.0 + 1, 0));
    assert!(matches!(refused(&ty), TypeError::Differs(d) if d.file.wire == ty.wire));
}

#[test]
fn a_type_of_no_known_crate_or_name_is_not_known() {
    let mut other = unit("units::Decibel", (0, 2, 0));
    other.krate.crate_id = "parrots".into();
    for ty in [other, unit("units::Parrot", (0, 2, 0))] {
        assert!(matches!(SavedType::read(&ty, &BTreeMap::new(), &known()), Err(TypeError::NoBundle)), "{}", ty.path);
    }
}

#[test]
fn an_earlier_wire_revision_is_read_by_the_programs_later_one() {
    let (mut ty, wire) = with_wire();
    ty.wire = Some(WireVersion::new(wire.line.0, wire.revision.0 - 1));
    assert!(matches!(read(&ty).1, FoundIn::Known(Some(_))));
}

#[test]
fn a_lane_reads_the_fields_of_a_type_the_program_knows() {
    let items = ItemsOwned::ShrinkWrap(with_wire().0);
    let mut decoders = Decoders::default();
    assert_eq!(decoders.for_track(&items).kind(), DecoderKind::Bytes);
    decoders.set_known_types(known());
    assert_eq!(decoders.for_track(&items).kind(), DecoderKind::Fields);
}
