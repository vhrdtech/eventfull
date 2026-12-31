use eventfull_export_api::{
    CONTRACT, FORMATS_MAX, FormatInfoOwned, FormatPart, Formats, FormatsError, FormatsOwned, IntType, Preview, ShapeKind, Takes, VERSION,
    is_extension, is_format_id, is_suffix, opens_as_program,
};
use eventfull_module_api::{NeedsOwned, ServedOwned, SettingsGroupOwned, Shape, ShapeOwned};
use shrink_wrap::SerializeShrinkWrapOwned;
use ww_version::{FullVersionOwned, VersionOwned, WireVersion};

fn format(id: &str) -> FormatInfoOwned {
    FormatInfoOwned {
        id: id.into(),
        label: "Level changes".into(),
        about: "One line per change.".into(),
        extensions: vec!["txt".into()],
        media_type: "text/plain".into(),
        takes: vec![Takes { shape: ShapeKind::Levels, tracks_max: 1 }],
        preview: Preview::Text,
        settings: vec!["eventfull.text".into()],
    }
}

fn bytes(formats: Vec<FormatInfoOwned>) -> Vec<u8> {
    FormatsOwned { formats }.to_ww_bytes_owned().expect("encodes")
}

fn refused(change: impl FnOnce(&mut FormatInfoOwned)) -> FormatsError {
    let mut changed = format("levels");
    change(&mut changed);
    Formats::read(&bytes(vec![format("first"), changed])).expect_err("refused")
}

fn shape(about: Vec<u8>, wire: WireVersion, group: &str) -> Vec<u8> {
    let contract = FullVersionOwned {
        crate_id: CONTRACT.id.into(),
        version: VersionOwned::new(0, 1, 0),
    };
    let shape = ShapeOwned {
        module: "tech.vhrd.levels".into(),
        label: "Level changes".into(),
        version: "1.0.0".into(),
        licence: "MIT".into(),
        serves: vec![ServedOwned { contract, wire, about }],
        groups: vec![SettingsGroupOwned {
            id: group.into(),
            label: "Text".into(),
            model: vec![1],
            initial: vec![2],
        }],
        needs: NeedsOwned::default(),
        entries: vec![],
    };
    shape.to_ww_bytes_owned().expect("encodes")
}

#[test]
fn good_formats_are_read() {
    let bytes = bytes(vec![format("levels"), format("levels-2")]);
    let formats = Formats::read(&bytes).expect("good");
    let ids: Vec<_> = formats.formats.iter().map(|f| f.expect("decodes").id).collect();
    assert_eq!(ids, ["levels", "levels-2"]);
}

#[test]
fn every_part_is_checked() {
    let part = |part| FormatsError::Format { at: 1, part };
    assert_eq!(refused(|f| f.id = "Levels".into()), part(FormatPart::Id));
    assert_eq!(refused(|f| f.id = "first".into()), FormatsError::Twice { at: 1 });
    assert_eq!(refused(|f| f.label = " ".into()), part(FormatPart::Label));
    assert_eq!(refused(|f| f.label = "a\u{202e}b".into()), part(FormatPart::Label));
    assert_eq!(refused(|f| f.about = "x".repeat(301)), part(FormatPart::About));
    assert_eq!(refused(|f| f.media_type = "text".into()), part(FormatPart::MediaType));
    assert_eq!(refused(|f| f.takes.clear()), part(FormatPart::Takes));
    assert_eq!(refused(|f| f.takes.extend(f.takes.clone())), part(FormatPart::Takes));
    assert_eq!(
        refused(|f| f.takes = vec![Takes { shape: ShapeKind::Levels, tracks_max: 0 }]),
        part(FormatPart::Takes)
    );
    assert_eq!(refused(|f| f.settings.push("eventfull.text".into())), part(FormatPart::Settings));
    assert_eq!(refused(|f| f.settings.push("text".into())), part(FormatPart::Settings));
    assert_eq!(refused(|f| f.label.clear()).to_string(), "the label of format 2 cannot be used");
}

#[test]
fn every_extension_is_checked() {
    let extensions = FormatsError::Format { at: 1, part: FormatPart::Extensions };
    assert_eq!(refused(|f| f.extensions.clear()), extensions);
    assert_eq!(refused(|f| f.extensions = vec!["../txt".into()]), extensions);
    for bad in ["-meta", "meta-", "a--b", "sigmf-"] {
        assert_eq!(refused(|f| f.extensions = vec![bad.into()]), extensions, "{bad}");
    }
    for program in ["exe", "LNK", "txt.html", "desktop"] {
        assert_eq!(refused(|f| f.extensions.push(program.into())), extensions, "{program}");
    }
}

#[test]
fn only_the_last_part_of_an_extension_opens_as_a_program() {
    for program in ["exe", "Bat", "ps1", "tar.sh", "csv.JS"] {
        assert!(is_extension(program) && opens_as_program(program), "{program}");
    }
    // disk images, and the older documents, which may hold macros
    for program in ["iso", "img", "vhd", "VHDX", "doc", "xls", "xlsb", "ppt", "mdb", "accdb"] {
        assert!(opens_as_program(program), "{program}");
    }
    for program in [
        "xll", "xla", "xlt", "xlm", "dot", "pps", "accde", "mda", "wsb", "osd", "msu", "ps1xml", "mjs",
    ] {
        assert!(opens_as_program(program), "{program}");
    }
    for data in ["csv", "exe.csv", "tar.gz", "xlsx", "mf4", "txt", ""] {
        assert!(!opens_as_program(data), "{data}");
    }
}

#[test]
fn the_number_of_formats_is_bounded() {
    assert_eq!(Formats::read(&bytes(vec![])), Err(FormatsError::Number { len: 0 }));
    let many: Vec<_> = (0..=FORMATS_MAX).map(|n| format(&format!("f{n}"))).collect();
    assert_eq!(Formats::read(&bytes(many)), Err(FormatsError::Number { len: FORMATS_MAX + 1 }));
}

#[test]
fn a_shape_gives_its_formats() {
    let about = bytes(vec![format("levels")]);
    let good = shape(about.clone(), VERSION, "eventfull.text");
    let good = Shape::read(&good).expect("a shape");
    assert_eq!(Formats::of(&good).expect("formats").formats.len(), 1);

    let other_line = shape(about.clone(), VERSION.next_line(), "eventfull.text");
    assert_eq!(Formats::of(&Shape::read(&other_line).expect("a shape")), Err(FormatsError::NotServed));

    let no_group = shape(about, VERSION, "eventfull.csv");
    let missing = FormatsError::Format { at: 0, part: FormatPart::Settings };
    assert_eq!(Formats::of(&Shape::read(&no_group).expect("a shape")), Err(missing));
}

#[test]
fn broken_bytes_never_panic() {
    let good = bytes(vec![format("levels"), format("levels-2")]);
    for len in 0..good.len() {
        assert!(Formats::read(good.get(..len).expect("in range")).is_err(), "cut at {len}");
    }
    for at in 0..good.len() {
        for bit in 0..8 {
            let mut flipped = good.clone();
            *flipped.get_mut(at).expect("in range") ^= 1 << bit;
            drop(Formats::read(&flipped));
        }
    }
}

#[test]
fn a_part_of_a_file_name_cannot_leave_the_folder() {
    for good in ["mf4", "tar.gz", "7z", "TSV"] {
        assert!(is_extension(good), "{good}");
    }
    for bad in ["", ".", ".txt", "txt.", "a..b", "a/b", "a\\b", "a b", "a\n", "a:b", "ü"] {
        assert!(!is_extension(bad), "{bad}");
    }
    assert!(is_suffix("") && is_suffix("_parameters") && is_suffix("-2"));
    for bad in ["/x", "..", ".x", "a.b", " x", "x\0", "\u{202e}"] {
        assert!(!is_suffix(bad), "{bad:?}");
    }
    assert!(is_format_id("candump-2") && !is_format_id("2") && !is_format_id("a.b") && !is_format_id(""));
}

#[test]
fn whole_numbers_travel_in_the_narrowest_type() {
    assert_eq!(IntType::of(0, 1), IntType::U8);
    assert_eq!(IntType::of(-1, 1), IntType::I8);
    assert_eq!(IntType::of(-1, 128), IntType::I16);
    assert_eq!(IntType::of(0, 0x1_0000), IntType::U32);
    assert_eq!(IntType::of(i128::from(i64::MIN), 0), IntType::I64);
    assert_eq!(IntType::of(0, i128::from(u64::MAX)), IntType::U64);
    assert_eq!(IntType::of(-1, i128::from(u64::MAX)), IntType::I128);
    assert_eq!(IntType::of(i128::MIN, i128::MAX), IntType::I128);
}
