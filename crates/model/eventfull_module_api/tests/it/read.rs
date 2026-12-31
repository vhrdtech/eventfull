use eventfull_module_api::{
    ABOUT_MAX, DeviceKind, DeviceOwned, GROUPS_MAX, ID_MAX, INITIAL_MAX, LABEL_MAX, MODEL_MAX, NeedsOwned, PERMISSIONS_MAX, Part,
    PermissionKindOwned, PermissionOwned, SERVES_MAX, SHAPE_MAX, ServedOwned, SettingsGroupOwned, Shape, ShapeError, ShapeOwned, VERSION,
    is_id, misleads, one_line,
};
use exact_units::{Bytes, Count};
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};
use ww_usb_id::UsbId;
use ww_version::{FullVersionOwned, VersionOwned};

fn served(id: &str) -> ServedOwned {
    let version = VersionOwned::new(0, 1, 0);
    ServedOwned {
        contract: FullVersionOwned { crate_id: id.into(), version },
        wire: VERSION,
        about: vec![1, 2, 3],
    }
}

fn group(id: &str) -> SettingsGroupOwned {
    SettingsGroupOwned {
        id: id.into(),
        label: "File".into(),
        model: vec![4; 300],
        initial: vec![5, 6],
    }
}

fn permission(kind: PermissionKindOwned) -> PermissionOwned {
    PermissionOwned { kind, required: false, reason: "Receives the signal.".into() }
}

fn device(label: &str) -> PermissionOwned {
    let kind = DeviceKind::Usb(UsbId { vid: 0x0456, pid: 0xb673 });
    permission(PermissionKindOwned::Device(DeviceOwned { kind, label: label.into() }))
}

fn shape() -> ShapeOwned {
    ShapeOwned {
        module: "tech.vhrd.mf4".into(),
        label: "MF4 measurement files".into(),
        version: "1.2.0".into(),
        licence: "MIT OR Apache-2.0".into(),
        serves: vec![served("eventfull_export_api"), served("eventfull_pipeline_api")],
        groups: vec![group("tech.vhrd.mf4"), group("eventfull.text")],
        needs: NeedsOwned {
            threads: Some(Count::new(4)),
            permissions: vec![
                permission(PermissionKindOwned::Memory(Bytes::new(512 << 20))),
                permission(PermissionKindOwned::Gpu),
                permission(PermissionKindOwned::Network),
                device("ADALM-Pluto radio"),
            ],
        },
        entries: vec![],
    }
}

fn bytes(shape: &ShapeOwned) -> Vec<u8> {
    shape.to_ww_bytes_owned().expect("encodes")
}

/// The error of the good shape after `change`.
fn refused(change: impl FnOnce(&mut ShapeOwned)) -> ShapeError {
    let mut changed = shape();
    change(&mut changed);
    Shape::read(&bytes(&changed)).expect_err("refused")
}

#[test]
fn a_good_shape_reads_back_whole() {
    let bytes = bytes(&shape());
    let read = Shape::read(&bytes).expect("reads");
    assert_eq!(read.module, "tech.vhrd.mf4");
    let first = read.serves.iter().next().expect("one contract").expect("decodes");
    assert_eq!(
        (first.contract.crate_id, first.wire, first.about.as_slice()),
        ("eventfull_export_api", VERSION, &[1_u8, 2, 3][..])
    );
    assert_eq!(ShapeOwned::from_ww_bytes_owned(&bytes).expect("decodes"), shape());
}

#[test]
fn a_shape_at_its_limits_is_taken() {
    let mut full = shape();
    full.label = "x".repeat(LABEL_MAX);
    full.serves = (0..SERVES_MAX).map(|n| served(&format!("contract_{n}"))).collect();
    full.groups = (0..GROUPS_MAX).map(|n| group(&format!("tech.vhrd.mf4.g{n}"))).collect();
    full.needs.permissions = (0..PERMISSIONS_MAX).map(|n| device(&format!("Radio {n}"))).collect();
    Shape::read(&bytes(&full)).expect("reads");
}

#[test]
fn what_is_too_long_is_named() {
    let too_long = |part, len, max| ShapeError::TooLong { part, len, max };
    assert_eq!(refused(|s| s.label = "x".repeat(LABEL_MAX + 1)), too_long(Part::Label, LABEL_MAX + 1, LABEL_MAX));
    assert_eq!(refused(|s| s.module = "a.".repeat(ID_MAX)), too_long(Part::Module, 2 * ID_MAX, ID_MAX));
    assert_eq!(
        refused(|s| s.serves = vec![served("a"); SERVES_MAX + 1]),
        too_long(Part::Serves, SERVES_MAX + 1, SERVES_MAX)
    );
    assert_eq!(
        refused(|s| s.groups = vec![group("a.b"); GROUPS_MAX + 1]),
        too_long(Part::Groups, GROUPS_MAX + 1, GROUPS_MAX)
    );
    assert_eq!(
        refused(|s| s.needs.permissions = vec![device("a"); PERMISSIONS_MAX + 1]),
        too_long(Part::Permissions, PERMISSIONS_MAX + 1, PERMISSIONS_MAX)
    );
    assert_eq!(
        refused(|s| s.serves[0].about = vec![0; ABOUT_MAX + 1]),
        too_long(Part::About, ABOUT_MAX + 1, ABOUT_MAX)
    );
    assert_eq!(
        refused(|s| s.groups[1].model = vec![0; MODEL_MAX + 1]),
        too_long(Part::Model, MODEL_MAX + 1, MODEL_MAX)
    );
    assert_eq!(
        refused(|s| s.groups[1].initial = vec![0; INITIAL_MAX + 1]),
        too_long(Part::Initial, INITIAL_MAX + 1, INITIAL_MAX)
    );
    assert_eq!(
        Shape::read(&vec![0; SHAPE_MAX + 1]).expect_err("refused"),
        too_long(Part::Shape, SHAPE_MAX + 1, SHAPE_MAX)
    );
}

#[test]
fn ids_and_texts_that_could_mislead_are_refused() {
    assert_eq!(refused(|s| s.module = "../../bin".into()), ShapeError::Id(Part::Module));
    assert_eq!(refused(|s| s.serves[1].contract.crate_id = "Export Api".into()), ShapeError::Id(Part::Contract));
    assert_eq!(refused(|s| s.groups[0].id = "mf4".into()), ShapeError::Id(Part::GroupId));
    assert_eq!(refused(|s| s.label = " ".into()), ShapeError::Empty(Part::Label));
    assert_eq!(refused(|s| s.label = "Trusted\nby you".into()), ShapeError::Text(Part::Label));
    assert_eq!(refused(|s| s.licence = "MIT\u{202e}".into()), ShapeError::Text(Part::Licence));
    assert_eq!(refused(|s| s.needs.permissions[0].reason = "a\u{200b}b".into()), ShapeError::Text(Part::Reason));
    assert_eq!(
        refused(|s| s.serves[0].contract.version.pre = Some("\u{1b}[2J".into())),
        ShapeError::Text(Part::Contract)
    );
}

#[test]
fn doubles_and_a_module_without_a_contract_are_refused() {
    assert_eq!(refused(|s| s.serves[1] = s.serves[0].clone()), ShapeError::Twice(Part::Contract));
    assert_eq!(refused(|s| s.groups[1] = s.groups[0].clone()), ShapeError::Twice(Part::GroupId));
    assert_eq!(refused(|s| s.serves.clear()), ShapeError::ServesNothing);
}

/// Broken bytes may still be a shape, as those of an older one are; then it keeps the limits.
fn read_within_limits(bytes: &[u8]) {
    if let Ok(read) = Shape::read(bytes) {
        assert!(is_id(read.module) && read.label.len() <= LABEL_MAX && read.serves.len() <= SERVES_MAX);
    }
}

#[test]
fn broken_bytes_never_panic() {
    let good = bytes(&shape());
    for cut in 0..good.len() {
        read_within_limits(&good[..cut]);
    }
    for at in 0..good.len() {
        for flip in [0x01, 0x80, 0xff] {
            let mut bad = good.clone();
            bad[at] ^= flip;
            read_within_limits(&bad);
        }
    }
    assert!(matches!(Shape::read(&[]), Err(ShapeError::Malformed(_))));
}

#[test]
fn a_permission_is_asked_once_and_known() {
    for once in [
        PermissionKindOwned::Memory(Bytes::new(1)),
        PermissionKindOwned::Gpu,
        PermissionKindOwned::Network,
        PermissionKindOwned::Opener("test.capture".to_owned()),
    ] {
        let mut one = shape();
        one.needs.permissions = vec![permission(once.clone())];
        Shape::read(&bytes(&one)).expect("once");
        let twice = refused(|s| s.needs.permissions = vec![permission(once.clone()), permission(once)]);
        assert_eq!(twice, ShapeError::Twice(Part::Permissions));
    }
    let mut two = shape();
    two.needs.permissions.push(device("a second radio"));
    Shape::read(&bytes(&two)).expect("devices may repeat");
    let opener = |id: &str| permission(PermissionKindOwned::Opener(id.to_owned()));
    two.needs.permissions = vec![opener("test.capture"), opener("test.usb")];
    Shape::read(&bytes(&two)).expect("several openers");
    let no_id = refused(|s| s.needs.permissions.push(opener("../capture")));
    assert_eq!(no_id, ShapeError::Id(Part::Opener));
}

#[test]
fn an_id_is_ascii_and_has_no_other_characters() {
    for c in '\0'..=char::MAX {
        let is_letter = c.is_ascii_lowercase();
        assert_eq!(is_id(&format!("tech.{c}")), is_letter, "{c:?} first");
        let is_inside = is_letter || c.is_ascii_digit() || matches!(c, '-' | '_');
        assert_eq!(is_id(&format!("tech.a{c}")), is_inside, "{c:?} inside");
    }
}

#[test]
fn a_text_is_cut_to_one_line_at_a_whole_character() {
    assert_eq!(one_line("é".repeat(8), 8), "é".repeat(4), "no more than the limit");
    assert_eq!(one_line(format!("a{}", "é".repeat(8)), 8).len(), 7, "no half character");
    assert_eq!(one_line(" no\r\n\tdisk \u{202e}left\u{200b} ".into(), 100), "no disk left");
}

#[test]
fn a_character_that_shows_as_nothing_or_turns_a_text_misleads() {
    for c in [
        '\n',
        '\u{1b}',
        '\u{7f}',
        '\u{9b}',
        '\u{ad}',
        '\u{34f}',
        '\u{61c}',
        '\u{115f}',
        '\u{1160}',
        '\u{17b4}',
        '\u{180b}',
        '\u{180e}',
        '\u{200b}',
        '\u{200d}',
        '\u{200f}',
        '\u{2028}',
        '\u{2029}',
        '\u{202e}',
        '\u{2060}',
        '\u{2066}',
        '\u{2069}',
        '\u{2800}',
        '\u{3164}',
        '\u{fe00}',
        '\u{fe0f}',
        '\u{feff}',
        '\u{ffa0}',
        '\u{fff9}',
        '\u{fffc}',
        '\u{1d159}',
        '\u{1d173}',
        '\u{e0001}',
        '\u{e0041}',
        '\u{e007f}',
        '\u{e0100}',
        '\u{e01ef}',
    ] {
        assert!(misleads(c), "{c:?}");
        assert_eq!(refused(|s| s.label = format!("MF4{c}")), ShapeError::Text(Part::Label), "{c:?}");
    }
    // what stands for a character that was taken out is one to show
    for c in [' ', 'a', 'é', 'Ж', 'ع', 'ש', 'अ', '日', '한', '\u{fffd}', '🙂'] {
        assert!(!misleads(c), "{c:?}");
    }
}

/// Letters that look like other letters are not refused: a label of Cyrillic letters that look like "Export files" reads back whole. The
/// filter removes characters that hide or turn text, never confusable letters, so the trust shown to the person is the ASCII module
/// id, never the label. A reader that ever started to refuse scripts would break here and have to choose it on purpose.
#[test]
fn a_label_of_look_alike_letters_is_taken_so_trust_rests_on_the_id() {
    // "Ехрогt fілеѕ": Cyrillic Е х р о г, і л е ѕ among Latin, every one a letter and none misleading.
    let fake = "\u{415}\u{445}\u{440}\u{43e}\u{433}t f\u{456}\u{43b}\u{435}\u{455}";
    assert!(fake.chars().all(|c| !misleads(c)), "{fake:?}");
    let mut shape = shape();
    shape.module = "org.evil.lookalike".into();
    shape.label = fake.into();
    let encoded = bytes(&shape);
    let read = Shape::read(&encoded).expect("a look-alike label is taken");
    assert_eq!(read.label, fake, "the label is kept as written");
    assert!(is_id(read.module), "the id the person is shown stays an ascii id");
}
