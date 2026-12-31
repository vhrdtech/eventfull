//! Finding modules, reading their files and what the person allowed (MOD-3).

use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use eventfull_module_api::{
    DeviceKind, DeviceOwned, NeedsOwned, Part, PermissionKindOwned, PermissionOwned, SHAPE_MAX, SettingsGroupOwned, ShapeError, ShapeOwned,
};
use eventfull_module_host::{
    AllowList, Found, Grant, Grants, KeptList, ModuleFile, ModuleFileError, ModuleFolder, PersonsAct, Place, Standing, VoidEntry, find,
    read_module,
};
use eventfull_module_trial::{group, shape};
use exact_units::Bytes;
use proptest::prelude::*;
use shrink_wrap::SerializeShrinkWrapOwned;
use tempfile::TempDir;

use crate::hostile::{Mode, install_hostile};
use crate::support::{TRIAL, install, shape_file};

/// The person's folder at `path`.
fn person(path: &Path) -> ModuleFolder {
    ModuleFolder { path: path.to_owned(), place: Place::Person }
}

/// The modules of one folder.
fn found_in(path: &Path) -> Vec<Found> {
    find(&[person(path)])
}

/// The one module of a folder.
fn only(path: &Path) -> Found {
    let mut found = found_in(path);
    let first = found.pop().expect("a module");
    assert!(found.is_empty(), "one module, not also {found:?}");
    first
}

/// The programs found in a folder.
fn programs(path: &Path) -> Vec<PathBuf> {
    found_in(path).into_iter().map(|found| found.program).collect()
}

/// The bytes of a shape file.
fn bytes_of(shape: &ShapeOwned) -> Vec<u8> {
    shape.to_ww_bytes_owned().expect("the shape's bytes")
}

/// A program of a few bytes and its shape file in `<folder>/<own>`. No system could start it.
fn put(folder: &Path, own: &str, name: &str) -> PathBuf {
    let own = folder.join(own);
    fs::create_dir_all(&own).expect("the module's folder");
    let program = own.join(name);
    fs::write(&program, b"not a program").expect("the program");
    fs::write(shape_file(&program), bytes_of(&shape())).expect("the shape file");
    program
}

/// A folder with one module of [put].
fn one() -> (TempDir, PathBuf) {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let program = put(folder.path(), "trial", "trial");
    (folder, program)
}

/// Why `program` can't be read: the file named and what the system or the host said of it.
fn refused(program: &Path) -> (PathBuf, io::Error) {
    match read_module(program) {
        Err(ModuleFileError::Io { file, cause }) => (file, cause),
        other => panic!("not refused as a file: {other:?}"),
    }
}

#[test]
fn an_installed_module_is_found_with_its_shape() {
    let (folder, program) = install("trial", TRIAL);
    let status = Command::new(&program).arg("--shape").status().expect("it runs");
    assert!(status.success(), "{status}");
    let found = only(folder.path());
    assert_eq!((&found.program, found.place), (&program, Place::Person));
    let module = found.module.expect("a module");
    assert_eq!((&module.program, &module.shape), (&program, &shape()));
}

#[test]
fn a_program_without_a_shape_file_is_listed_as_such() {
    let (folder, program) = install("trial", TRIAL);
    fs::write(program.with_file_name("README.txt"), b"no program").expect("a file beside it");
    let found = only(folder.path());
    assert_eq!(found.program, program);
    assert!(
        matches!(&found.module, Err(ModuleFileError::NoShape { program: named }) if *named == program),
        "{:?}",
        found.module
    );
}

#[test]
fn a_shape_file_without_its_program_is_listed_with_the_error() {
    let (folder, program) = one();
    fs::remove_file(&program).expect("the program removed");
    let found = only(folder.path());
    assert_eq!(found.program, program);
    let (file, cause) = refused(&program);
    assert_eq!((file, cause.kind()), (program, io::ErrorKind::NotFound));
    assert!(matches!(found.module, Err(ModuleFileError::Io { .. })), "{:?}", found.module);
}

#[test]
fn a_cut_shape_file_is_refused() {
    let (_folder, program) = one();
    let whole = bytes_of(&shape());
    for len in [0, whole.len() / 2] {
        let cut: Vec<u8> = whole.iter().copied().take(len).collect();
        fs::write(shape_file(&program), cut).expect("the shape file");
        let read = read_module(&program);
        assert!(
            matches!(&read, Err(ModuleFileError::Shape { file, .. }) if *file == shape_file(&program)),
            "{len} bytes: {read:?}"
        );
    }
}

#[test]
fn a_shape_file_that_is_too_long_is_refused() {
    let (_folder, program) = one();
    let file = shape_file(&program);
    fs::write(&file, vec![0; SHAPE_MAX + 1]).expect("the shape file");
    let read = read_module(&program);
    assert!(matches!(&read, Err(ModuleFileError::TooLong { file: named }) if *named == file), "{read:?}");
}

#[test]
fn a_shape_no_host_takes_is_refused_by_name() {
    let (_folder, program) = one();
    let wrong = ShapeOwned { module: "Not an id".into(), ..shape() };
    fs::write(shape_file(&program), bytes_of(&wrong)).expect("the shape file");
    let read = read_module(&program);
    assert!(matches!(read, Err(ModuleFileError::Shape { cause: ShapeError::Id(Part::Module), .. })), "{read:?}");
}

#[test]
fn a_module_is_new_until_it_is_allowed_and_again_when_forgotten() {
    let (_folder, program) = one();
    let file = read_module(&program).expect("a module");
    let mut list = AllowList::default();
    assert_eq!(list.standing(&file), Standing::New);
    list.allow(PersonsAct::by_the_person(), &file, Grants::default()).expect("it can work without");
    assert_eq!(list.standing(&file), Standing::Allowed(Grants::default()));
    list.forget("tech.vhrd.other");
    assert!(matches!(list.standing(&file), Standing::Allowed(_)), "another module was forgotten");
    list.forget(&file.shape.module);
    assert_eq!(list.standing(&file), Standing::New);
}

#[test]
fn a_changed_program_or_shape_file_must_be_allowed_again() {
    let (_folder, program) = one();
    let mut list = AllowList::default();
    let first = read_module(&program).expect("a module");
    list.allow(PersonsAct::by_the_person(), &first, Grants::default()).expect("it can work without");

    fs::write(&program, b"not a program!").expect("the program");
    let other_program = read_module(&program).expect("a module");
    assert_eq!(list.standing(&other_program), unchanged_asking());
    list.allow(PersonsAct::by_the_person(), &other_program, Grants::default())
        .expect("it can work without");
    assert!(matches!(list.standing(&other_program), Standing::Allowed(_)));

    let newer = ShapeOwned { version: "1.0.1".into(), ..shape() };
    fs::write(shape_file(&program), bytes_of(&newer)).expect("the shape file");
    let other_shape = read_module(&program).expect("a module");
    assert_eq!(list.standing(&other_shape), unchanged_asking());
    list.allow(PersonsAct::by_the_person(), &other_shape, Grants::default())
        .expect("it can work without");
    assert!(matches!(list.standing(&other_shape), Standing::Allowed(_)));
    assert!(matches!(list.standing(&first), Standing::Allowed(_)), "the first bytes stay allowed");
}

#[test]
fn a_copy_elsewhere_has_the_same_hash() {
    let (_folder, program) = one();
    let elsewhere = tempfile::tempdir().expect("a temporary folder");
    let copy = elsewhere.path().join("copy");
    fs::copy(&program, &copy).expect("the program copied");
    fs::copy(shape_file(&program), shape_file(&copy)).expect("the shape file copied");
    let original = read_module(&program).expect("a module");
    assert_eq!(read_module(&copy).expect("a module").hash, original.hash);
}

/// `permissions` as a module asks for them, with texts that must not reach the list.
fn asking(permissions: impl IntoIterator<Item = PermissionKindOwned>) -> ShapeOwned {
    let permissions = permissions.into_iter();
    let permissions = permissions.map(|kind| PermissionOwned { kind, required: false, reason: REASON.into() }).collect();
    ShapeOwned {
        needs: NeedsOwned { permissions, ..NeedsOwned::default() },
        ..shape()
    }
}

/// A sentence of a module.
const REASON: &str = "Trust me, says the module.";

fn memory(bytes: u64) -> PermissionKindOwned {
    PermissionKindOwned::Memory(Bytes::new(bytes))
}

fn files(bytes: u64) -> PermissionKindOwned {
    PermissionKindOwned::TemporaryFiles(Bytes::new(bytes))
}

fn device(kind: DeviceKind) -> PermissionKindOwned {
    PermissionKindOwned::Device(DeviceOwned { kind, label: REASON.into() })
}

fn usb() -> DeviceKind {
    DeviceKind::Usb("0456:b673".parse().expect("a USB id"))
}

fn opener(id: &str) -> PermissionKindOwned {
    PermissionKindOwned::Opener(id.to_owned())
}

/// The openers of the test's app.
const OPENERS: [&str; 2] = ["test.capture", "test.usb"];

/// All a person can grant.
fn everything() -> Grants {
    Grants {
        openers: OPENERS.map(str::to_owned).into(),
        memory: Some(Bytes::new(u64::MAX)),
        temporary_files: Some(Bytes::new(u64::MAX)),
        gpu: true,
        network: true,
        unprotected: true,
    }
}

/// Files of modules with a hash each, their shapes to be changed by a test.
fn modules<const N: usize>() -> [ModuleFile; N] {
    let folder = tempfile::tempdir().expect("a temporary folder");
    std::array::from_fn(|n| {
        let program = put(folder.path(), &n.to_string(), "program");
        fs::write(&program, n.to_string()).expect("the program");
        read_module(&program).expect("a module")
    })
}

/// Allows `file`, by the person of this test.
fn allow(list: &mut AllowList, file: &ModuleFile, grants: Grants) {
    list.allow(PersonsAct::by_the_person(), file, grants).expect("it can work with this");
}

/// What `list` grants to `file`, which it allows.
fn allowed(list: &AllowList, file: &ModuleFile) -> Grants {
    match list.standing(file) {
        Standing::Allowed(grants) => grants,
        other => panic!("not allowed: {other:?}"),
    }
}

/// How a module stands that was allowed with other bytes, asks for nothing more and overlaps no other.
const fn unchanged_asking() -> Standing {
    Standing::Changed { new: Vec::new(), overlapping: Vec::new() }
}

/// An entry of the list's text, with these lines below the first.
fn entry(hash: &str, module: &str, answers: &[&str]) -> String {
    let mut text = format!("{hash}  {module}\n");
    text.extend(answers.iter().map(|answer| format!("  {answer}\n")));
    text
}

#[test]
fn the_allow_list_reads_back_from_its_text() {
    let mut list = AllowList::default();
    assert_eq!(list.to_text(), "");
    assert_eq!(AllowList::parse(""), Ok(KeptList::default()));
    let [mut first, mut second, mut third] = modules();
    first.shape = ShapeOwned { module: "tech.vhrd.b".into(), ..asking([]) };
    second.shape = ShapeOwned {
        module: "tech.vhrd.a".into(),
        ..asking([
            memory(1000),
            files(500),
            PermissionKindOwned::Gpu,
            PermissionKindOwned::Network,
            device(usb()),
            device(DeviceKind::SoundIn),
            opener("test.capture"),
            opener("test.usb"),
        ])
    };
    third.shape = ShapeOwned {
        module: "tech.vhrd.c".into(),
        ..asking([memory(7), PermissionKindOwned::Gpu])
    };
    allow(&mut list, &first, Grants { unprotected: true, ..Grants::default() });
    allow(
        &mut list,
        &second,
        Grants {
            temporary_files: Some(Bytes::new(200)),
            network: true,
            openers: ["test.usb".to_owned()].into(),
            ..Grants::default()
        },
    );
    allow(&mut list, &third, everything());
    let text = list.to_text();
    let expected = [
        entry(
            &second.hash.to_string(),
            "tech.vhrd.a",
            &[
                "memory asked 1000 refused",
                "temporary-files asked 500 granted 200",
                "gpu refused",
                "network granted",
                "usb 0456:b673 refused",
                "sound-in refused",
                "opener test.capture refused",
                "opener test.usb granted",
                "unprotected refused",
            ],
        ),
        entry(&first.hash.to_string(), "tech.vhrd.b", &["unprotected granted"]),
        entry(
            &third.hash.to_string(),
            "tech.vhrd.c",
            &["memory asked 7 granted 7", "gpu granted", "unprotected granted"],
        ),
    ];
    assert_eq!(text, expected.concat());
    assert_eq!(AllowList::parse(&text), Ok(KeptList { list, void: vec![] }));
}

/// What a module may ask for, each kind but the devices once at most.
fn any_asked() -> impl Strategy<Value = Vec<PermissionKindOwned>> {
    let devices = [
        usb(),
        DeviceKind::Serial,
        DeviceKind::Camera,
        DeviceKind::SoundIn,
        DeviceKind::SoundOut,
    ];
    let devices = proptest::collection::vec(proptest::sample::select(devices.to_vec()), 0..3);
    let openers = proptest::sample::subsequence(OPENERS.to_vec(), 0..=2);
    (any::<Option<u64>>(), any::<Option<u64>>(), any::<bool>(), any::<bool>(), devices, openers).prop_map(
        |(most, written, gpu, network, devices, openers)| {
            let mut asked: Vec<_> = most.map(memory).into_iter().chain(written.map(files)).collect();
            asked.extend(gpu.then_some(PermissionKindOwned::Gpu));
            asked.extend(network.then_some(PermissionKindOwned::Network));
            asked.extend(devices.into_iter().map(device));
            asked.extend(openers.into_iter().map(opener));
            asked
        },
    )
}

/// One of few ids, so that modules share one or begin alike.
fn any_id() -> impl Strategy<Value = &'static str> {
    proptest::sample::select(vec!["tech.vhrd.a", "tech.vhrd.mf4", "tech.vhrd"])
}

fn any_grants() -> impl Strategy<Value = Grants> {
    let openers = proptest::sample::subsequence(OPENERS.to_vec(), 0..=2);
    (any::<Option<u64>>(), any::<Option<u64>>(), any::<bool>(), any::<bool>(), openers, any::<bool>()).prop_map(
        |(most, written, gpu, network, openers, unprotected)| Grants {
            memory: most.map(Bytes::new),
            temporary_files: written.map(Bytes::new),
            gpu,
            network,
            openers: openers.into_iter().map(str::to_owned).collect(),
            unprotected,
        },
    )
}

proptest! {
    /// Any list reads back from its text, which has none of the modules' sentences. Cut anywhere, the text allows only
    /// what the whole one does, and with the same grants.
    #[test]
    fn any_allow_list_reads_back_and_a_cut_one_allows_nothing_more(
        entries in proptest::collection::vec((any_id(), any_asked(), any_grants()), 0..=4),
    ) {
        static FILES: LazyLock<[ModuleFile; 4]> = LazyLock::new(modules);
        let mut list = AllowList::default();
        let mut files = vec![];
        for (file, (module, asked, grants)) in FILES.iter().zip(entries) {
            let mut file = file.clone();
            file.shape = ShapeOwned { module: module.into(), ..asking(asked) };
            allow(&mut list, &file, grants);
            files.push(file);
        }
        let text = list.to_text();
        prop_assert!(!text.contains(REASON), "{}", text);
        prop_assert_eq!(AllowList::parse(&text), Ok(KeptList { list: list.clone(), void: vec![] }));
        for (at, _) in text.char_indices() {
            let (cut, _) = text.split_at(at);
            let Ok(read) = AllowList::parse(cut) else {
                prop_assert!(!cut.ends_with('\n') && !cut.is_empty(), "{}", cut);
                continue;
            };
            prop_assert!(cut.ends_with('\n') || cut.is_empty(), "{}", cut);
            for file in &files {
                if let Standing::Allowed(grants) = read.list.standing(file) {
                    prop_assert_eq!(grants, allowed(&list, file), "{}", cut);
                }
            }
        }
    }
}

#[test]
fn a_wrong_first_line_refuses_the_whole_allow_list() {
    let hash = "0123456789abcdef".repeat(4);
    let first = format!("{hash}  tech.vhrd.trial");
    let right = entry(&hash, "tech.vhrd.trial", &["unprotected refused"]);
    assert_eq!(AllowList::parse(&right).expect("a list").list.to_text(), right);
    for wrong in [
        String::new(),
        hash.clone(),
        format!("{hash}  "),
        format!("{hash} tech.vhrd.trial"),
        format!("{hash}   tech.vhrd.trial"),
        format!("{hash}  tech.vhrd.trial "),
        format!("{hash}  trial"),
        format!("{hash}  tech.vhrd.Trial"),
        format!("{hash}0  tech.vhrd.trial"),
        format!("{}  tech.vhrd.trial", hash.to_uppercase()),
        format!("{}  tech.vhrd.trial", "+f".repeat(32)),
        format!(" {first}"),
        "unprotected refused".into(),
    ] {
        let read = AllowList::parse(&format!("{right}{wrong}\n{right}"));
        assert_eq!(read.map_err(|error| error.line), Err(3), "{wrong:?}");
    }
    let headless = AllowList::parse("  unprotected refused\n");
    assert_eq!(headless.map_err(|error| error.line), Err(1));
}

#[test]
fn a_wrong_permission_line_voids_that_entry_only() {
    let hash = "0123456789abcdef".repeat(4);
    let good = entry(&hash, "tech.vhrd.good", &["gpu granted", "unprotected refused"]);
    let last = entry(&hash, "tech.vhrd.last", &["unprotected refused"]);
    for wrong in [
        &[] as &[&str],
        &["gpu granted"],
        &["unprotected"],
        &["unprotected yes"],
        &["unprotected granted "],
        &["unprotected refused", "gpu granted"],
        &["unprotected refused", "unprotected refused"],
        &["", "unprotected refused"],
        &["gpu", "unprotected refused"],
        &[" gpu granted", "unprotected refused"],
        &["gpu granted", "gpu refused", "unprotected refused"],
        &["memory asked 1 refused", "memory asked 2 granted 2", "unprotected refused"],
        &["memory granted 5", "unprotected refused"],
        &["memory asked 100 granted 1000", "unprotected refused"],
        &["memory asked +5 refused", "unprotected refused"],
        &["memory asked 05 refused", "unprotected refused"],
        &["memory asked 5 granted", "unprotected refused"],
        &["memory asked 5 granted 5 5", "unprotected refused"],
        &["memory asked 18446744073709551616 refused", "unprotected refused"],
        &["temporary-files asked 5", "unprotected refused"],
        &["time-travel granted", "unprotected refused"],
        // no grant has a device
        &["serial granted", "unprotected refused"],
        &["usb 456:b673 refused", "unprotected refused"],
        &["usb 0456:B673 refused", "unprotected refused"],
        &["usb refused", "unprotected refused"],
    ] {
        let read = AllowList::parse(&format!("{good}{}{last}", entry(&hash, "tech.vhrd.wrong", wrong))).expect("a list");
        assert_eq!(read.void, [VoidEntry { module: "tech.vhrd.wrong".into(), line: 4 }], "{wrong:?}");
        assert_eq!(read.list.to_text(), format!("void  tech.vhrd.wrong\n{good}{last}"), "{wrong:?}");
    }
}

#[test]
fn an_entry_that_is_there_twice_allows_nothing() {
    let hash = "0123456789abcdef".repeat(4);
    let refused = entry(&hash, "tech.vhrd.trial", &["gpu refused", "unprotected refused"]);
    let granted = entry(&hash, "tech.vhrd.trial", &["gpu granted", "unprotected granted"]);
    for text in [format!("{refused}{granted}"), format!("{granted}{refused}{refused}")] {
        let read = AllowList::parse(&text).expect("a list");
        assert_eq!(read.list.to_text(), "void  tech.vhrd.trial\n", "{text}");
        assert_eq!(read.void.len(), 1, "{:?}", read.void);
    }
}

#[test]
fn an_allow_list_cut_inside_a_line_is_refused() {
    let hash = "0123456789abcdef".repeat(4);
    let a = entry(&hash, "tech.vhrd.a", &["unprotected refused"]);
    let b = entry(
        &hash,
        "tech.vhrd.mf4",
        &["memory asked 1000 granted 1000", "network refused", "unprotected refused"],
    );
    let whole = format!("{a}{b}");
    for (at, _) in whole.char_indices().skip(1) {
        let (cut, _) = whole.split_at(at);
        match AllowList::parse(cut) {
            // `tech.vhrd` is an id too, of another module, and 100 is an amount too
            Err(error) => {
                assert!(!cut.ends_with('\n'), "{cut:?}");
                assert_eq!(error.line, cut.lines().count(), "{cut:?}");
            }
            Ok(read) => {
                assert!(cut.ends_with('\n'), "{cut:?}");
                let left = match cut.len().cmp(&a.len()) {
                    Ordering::Less => "void  tech.vhrd.a\n".to_owned(),
                    Ordering::Equal => a.clone(),
                    Ordering::Greater => format!("void  tech.vhrd.mf4\n{a}"),
                };
                assert_eq!(read.list.to_text(), left, "{cut:?}");
                let void = usize::from(cut.len() != a.len());
                assert_eq!(read.void.len(), void, "{cut:?}");
            }
        }
    }
}

#[test]
fn only_what_the_module_asks_for_is_granted() {
    let [mut file] = modules();
    let mut list = AllowList::default();
    file.shape = asking([]);
    allow(&mut list, &file, everything());
    assert_eq!(allowed(&list, &file), Grants { unprotected: true, ..Grants::default() });

    file.shape = asking([memory(1000), files(500), PermissionKindOwned::Network, opener("test.usb")]);
    allow(&mut list, &file, everything());
    let cut = Grants {
        memory: Some(Bytes::new(1000)),
        temporary_files: Some(Bytes::new(500)),
        gpu: false,
        network: true,
        openers: ["test.usb".to_owned()].into(),
        unprotected: true,
    };
    assert_eq!(allowed(&list, &file), cut);

    allow(&mut list, &file, Grants { memory: Some(Bytes::new(10)), ..Grants::default() });
    assert_eq!(
        allowed(&list, &file),
        Grants { memory: Some(Bytes::new(10)), ..Grants::default() },
        "less stays less"
    );
}

#[test]
fn a_module_is_not_allowed_without_what_it_requires() {
    let [mut file] = modules();
    file.shape = asking([memory(1000), PermissionKindOwned::Gpu]);
    for one in &mut file.shape.needs.permissions {
        one.required = true;
    }
    let mut list = AllowList::default();
    let less = Grants { memory: Some(Bytes::new(999)), gpu: true, ..Grants::default() };
    let error = list.allow(PersonsAct::by_the_person(), &file, less).expect_err("999 bytes are too few");
    assert_eq!(error.missing, [memory(1000)]);
    assert_eq!(list, AllowList::default());
}

#[test]
fn a_permission_is_taken_back_alone_and_from_every_version() {
    let [mut first, mut second, mut other] = modules();
    let kinds = || [memory(1000), files(500), PermissionKindOwned::Gpu, PermissionKindOwned::Network];
    first.shape = asking(kinds());
    second.shape = asking(kinds());
    other.shape = ShapeOwned { module: "tech.vhrd.other".into(), ..asking(kinds()) };
    let mut list = AllowList::default();
    for file in [&first, &second, &other] {
        allow(&mut list, file, everything());
    }
    let mut left = allowed(&list, &first);
    for grant in [Grant::Memory, Grant::TemporaryFiles, Grant::Gpu, Grant::Network, Grant::Unprotected] {
        list.take_back(&first.shape.module, &grant);
        match grant {
            Grant::Memory => left.memory = None,
            Grant::TemporaryFiles => left.temporary_files = None,
            Grant::Gpu => left.gpu = false,
            Grant::Network => left.network = false,
            Grant::Unprotected => left.unprotected = false,
            other => panic!("not tested: {other:?}"),
        }
        assert_eq!(allowed(&list, &first), left, "{grant:?}");
        assert_eq!(allowed(&list, &second), left, "{grant:?}");
    }
    assert_eq!(left, Grants::default());
    assert!(allowed(&list, &other).network, "another module keeps its own");
    list.take_back("tech.vhrd.unknown", &Grant::Gpu);
}

#[test]
fn a_module_without_what_it_requires_any_more_can_not_be_started() {
    let [mut file] = modules();
    file.shape = asking([PermissionKindOwned::Gpu]);
    for one in &mut file.shape.needs.permissions {
        one.required = true;
    }
    let mut list = AllowList::default();
    allow(&mut list, &file, everything());
    list.take_back(&file.shape.module, &Grant::Gpu);
    let lacking = Standing::Lacking { missing: vec![PermissionKindOwned::Gpu] };
    assert_eq!(list.standing(&file), lacking);
    let kept = AllowList::parse(&list.to_text()).expect("a list").list;
    assert_eq!(kept.standing(&file), lacking);
}

#[test]
fn the_other_versions_of_a_module_are_told_and_taken_back() {
    let [first, second, mut other] = modules();
    other.shape = ShapeOwned { module: "tech.vhrd.other".into(), ..other.shape };
    let mut list = AllowList::default();
    assert_eq!(list.others(&first).count(), 0);
    for file in [&first, &second, &other] {
        allow(&mut list, file, everything());
    }
    let mut list = AllowList::parse(&list.to_text()).expect("a list").list;
    assert_eq!(list.others(&second).collect::<Vec<_>>(), [&first.hash], "neither itself nor another module");

    let left = allowed(&list, &second);
    list.forget_others(&second);
    assert_eq!(list.others(&second).count(), 0);
    assert_eq!(allowed(&list, &second), left, "it keeps what it may");
    assert!(matches!(list.standing(&first), Standing::Changed { .. }), "the older one asks again");
    assert!(matches!(list.standing(&other), Standing::Allowed(_)));

    // one that was not allowed itself leaves nothing of the module
    list.forget_others(&first);
    assert_eq!(list.standing(&second), Standing::New);
    let kept = AllowList::parse(&list.to_text()).expect("a list");
    assert_eq!((&kept.list, kept.void.len()), (&list, 0));
}

#[test]
fn a_changed_module_says_what_it_asks_for_beyond_every_allowed_version() {
    let [mut first, mut second, mut newer] = modules();
    first.shape = asking([memory(1000), PermissionKindOwned::Gpu, device(usb())]);
    second.shape = asking([memory(10), files(500)]);
    let mut list = AllowList::default();
    // what was refused was asked for all the same
    allow(&mut list, &first, Grants { unprotected: true, ..Grants::default() });
    allow(&mut list, &second, Grants::default());
    let renamed = PermissionKindOwned::Device(DeviceOwned { kind: usb(), label: "Another name".into() });
    for (asked, new) in [
        (vec![], vec![]),
        (vec![memory(1000), files(500), PermissionKindOwned::Gpu, renamed.clone()], vec![]),
        (vec![memory(999), files(1)], vec![]),
        (vec![memory(1001), files(501)], vec![memory(1001), files(501)]),
        (vec![PermissionKindOwned::Network, PermissionKindOwned::Gpu], vec![PermissionKindOwned::Network]),
        (vec![device(DeviceKind::Serial)], vec![device(DeviceKind::Serial)]),
        // a second radio of the same kind is one more device
        (vec![device(usb()), renamed.clone()], vec![renamed]),
    ] {
        newer.shape = asking(asked);
        assert_eq!(list.standing(&newer), Standing::Changed { new: new.clone(), overlapping: vec![] });
        let kept = AllowList::parse(&list.to_text()).expect("a list").list;
        assert_eq!(
            kept.standing(&newer),
            Standing::Changed { new, overlapping: vec![] },
            "the text keeps what was asked for"
        );
    }
    allow(&mut list, &newer, Grants::default());
    assert!(!allowed(&list, &newer).unprotected, "running unprotected is not carried to other bytes");
    assert!(allowed(&list, &first).unprotected);
}

/// `file` as a module of the id `module`, without settings.
fn named(file: ModuleFile, module: &str) -> ModuleFile {
    with_groups(file, module, &[])
}

/// `file` as a module of the id `module` that declares settings groups of these ids.
fn with_groups(mut file: ModuleFile, module: &str, groups: &[&str]) -> ModuleFile {
    file.shape.module = module.into();
    file.shape.groups = groups.iter().map(|id| SettingsGroupOwned { id: (*id).into(), ..group() }).collect();
    file
}

#[test]
fn a_new_module_whose_id_overlaps_an_allowed_one_is_told_apart() {
    let [mf4, short, new] = modules();
    let mut list = AllowList::default();
    allow(&mut list, &named(mf4, "tech.vhrd.mf4"), Grants::default());
    let of = |id: &str| Standing::Overlapping { allowed: vec![id.into()] };
    for (id, expected) in [
        ("tech.vhrd.mf4.fast", of("tech.vhrd.mf4")),
        ("tech.vhrd", of("tech.vhrd.mf4")),
        ("tech.vhrd.mf", Standing::New),
        ("tech.vhrd.mf44", Standing::New),
        ("tech.vhrd.csv", Standing::New),
        // the id itself: a new version or a stranger
        (
            "tech.vhrd.mf4",
            Standing::Changed {
                new: vec![memory(256 << 20), files(16 << 20)],
                overlapping: vec![],
            },
        ),
    ] {
        let mut list = list.clone();
        if id == "tech.vhrd.mf4" {
            // allowed when it asked for nothing
            let text = list
                .to_text()
                .lines()
                .filter(|line| !line.contains("asked"))
                .fold(String::new(), |text, line| text + line + "\n");
            list = AllowList::parse(&text).expect("a list").list;
        }
        assert_eq!(list.standing(&named(new.clone(), id)), expected, "{id}");
    }
    allow(&mut list, &named(short, "tech.vhrd.mf4.fast.x"), Grants::default());
    let both = vec!["tech.vhrd.mf4".into(), "tech.vhrd.mf4.fast.x".into()];
    assert_eq!(list.standing(&named(new.clone(), "tech.vhrd.mf4.fast")), Standing::Overlapping { allowed: both });
    list.forget("tech.vhrd.mf4");
    list.forget("tech.vhrd.mf4.fast.x");
    assert_eq!(list.standing(&named(new, "tech.vhrd.mf4.fast")), Standing::New);
}

#[test]
fn a_module_that_declares_a_group_of_another_is_told_apart() {
    let [mf4, fast, stranger] = modules();
    let mut list = AllowList::default();
    allow(&mut list, &named(mf4, "tech.vhrd.mf4"), Grants::default());
    let of = || Standing::Overlapping { allowed: vec!["tech.vhrd.mf4".into()] };
    for (group, expected) in [
        ("tech.vhrd.mf4", of()),
        ("tech.vhrd.mf4.compression", of()),
        ("tech.vhrd", of()),
        ("tech.vhrd.mf44", Standing::New),
        ("eventfull.text", Standing::New),
    ] {
        let stranger = with_groups(stranger.clone(), "org.other", &["org.other", group]);
        assert_eq!(list.standing(&stranger), expected, "{group}");
    }

    // a new version of a module already known that now wants the settings of others
    allow(&mut list, &named(fast, "org.other"), Grants { unprotected: true, ..Grants::default() });
    let mut stranger = with_groups(stranger, "org.other", &["org.other", "tech.vhrd.mf4"]);
    stranger.shape.needs = NeedsOwned::default();
    let changed = Standing::Changed { new: vec![], overlapping: vec!["tech.vhrd.mf4".into()] };
    assert_eq!(list.standing(&stranger), changed);
}

#[test]
fn an_id_whose_entry_is_void_stays_known_until_allowed_or_forgotten() {
    let hash = "0123456789abcdef".repeat(4);
    let text = entry(&hash, "tech.vhrd.mf4", &["time-travel granted", "unprotected refused"]);
    let void = "void  tech.vhrd.mf4\n";
    let list = AllowList::parse(&text).expect("a list").list;
    assert_eq!(list.to_text(), void);
    let read = AllowList::parse(void).expect("a list");
    assert_eq!(read.void, [VoidEntry { module: "tech.vhrd.mf4".into(), line: 1 }], "the app still tells of it");
    assert_eq!(read.list, list);

    let [mut mf4, fast] = modules();
    mf4.shape = ShapeOwned {
        module: "tech.vhrd.mf4".into(),
        groups: vec![],
        ..asking([memory(7)])
    };
    let fast = named(fast, "tech.vhrd.mf4.fast");
    let overlapping = Standing::Overlapping { allowed: vec!["tech.vhrd.mf4".into()] };
    assert_eq!(list.standing(&mf4), Standing::Changed { new: vec![memory(7)], overlapping: vec![] });
    assert_eq!(list.standing(&fast), overlapping);

    let mut again = list.clone();
    allow(&mut again, &mf4, Grants::default());
    assert_eq!(allowed(&again, &mf4), Grants::default());
    assert!(!again.to_text().contains("void"), "{}", again.to_text());
    let mut forgotten = list;
    forgotten.forget("tech.vhrd.mf4");
    assert_eq!(forgotten, AllowList::default());
}

#[test]
fn a_void_line_allows_nothing_and_takes_nothing_from_the_other_versions() {
    let hash = "0123456789abcdef".repeat(4);
    let good = entry(&hash, "tech.vhrd.mf4", &["gpu granted", "unprotected refused"]);
    let read = AllowList::parse(&format!("void  tech.vhrd.mf4\n{good}")).expect("a list");
    assert_eq!(read.list.to_text(), good, "the id is known by its other version");
    let below = entry("void", "tech.vhrd.mf4", &["gpu granted", "unprotected granted"]);
    assert_eq!(AllowList::parse(&below).expect("a list").list.to_text(), "void  tech.vhrd.mf4\n");
    for wrong in [
        "void\n",
        "void  \n",
        "void tech.vhrd.mf4\n",
        "void  trial\n",
        "Void  tech.vhrd.mf4\n",
        "void  tech.vhrd",
    ] {
        assert_eq!(AllowList::parse(wrong).map_err(|error| error.line), Err(1), "{wrong:?}");
    }
}

#[test]
fn the_allowed_module_with_the_longest_id_owns_a_group() {
    let [long, short] = modules();
    let (long, short) = (named(long, "tech.vhrd.mf4"), named(short, "tech.vhrd"));
    let mut list = AllowList::default();
    allow(&mut list, &long, Grants::default());
    allow(&mut list, &short, Grants::default());
    for both in [[&long, &short], [&short, &long]] {
        assert_eq!(list.group_owner(both, "tech.vhrd.mf4"), Some(&long));
        assert_eq!(list.group_owner(both, "tech.vhrd.mf4.compression"), Some(&long));
        assert_eq!(list.group_owner(both, "tech.vhrd.other"), Some(&short));
        assert_eq!(list.group_owner(both, "eventfull.text"), None);
    }
}

#[test]
fn a_group_goes_to_no_shorter_id_while_its_module_can_not_be_started() {
    let [mut long, short, changed] = modules();
    long.shape = ShapeOwned {
        module: "tech.vhrd.mf4".into(),
        groups: vec![],
        ..asking([PermissionKindOwned::Gpu])
    };
    for one in &mut long.shape.needs.permissions {
        one.required = true;
    }
    let (short, changed) = (named(short, "tech.vhrd"), named(changed, "tech.vhrd.mf4"));
    let mut list = AllowList::default();
    allow(&mut list, &long, everything());
    allow(&mut list, &short, Grants::default());
    let group = "tech.vhrd.mf4";
    assert_eq!(list.group_owner([&long, &short], group), Some(&long));
    assert_eq!(list.group_owner([&short], group), None, "its file is gone");
    assert_eq!(list.group_owner([&changed, &short], group), None, "its program changed");

    let mut lacking = list.clone();
    lacking.take_back("tech.vhrd.mf4", &Grant::Gpu);
    assert_eq!(lacking.group_owner([&long, &short], group), None, "it lacks what it requires");

    let mut void = AllowList::parse("void  tech.vhrd.mf4\n").expect("a list").list;
    allow(&mut void, &short, Grants::default());
    assert_eq!(void.group_owner([&long, &short], group), None, "its entry is void");

    list.forget("tech.vhrd.mf4");
    assert_eq!(list.group_owner([&long, &short], group), Some(&short), "forgotten, so nobody else has it");
}

#[test]
fn programs_past_the_limit_of_one_folder_are_listed_unread() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let expected: Vec<_> = (0..18).map(|n| (put(folder.path(), "a", &format!("m{n:02}")), n < 16)).collect();
    let other = put(folder.path(), "b", "other");
    let mut found = found_in(folder.path());
    let last = found.pop().expect("the other module");
    assert_eq!((last.program, last.module.is_ok()), (other, true));
    for found in found.iter().skip(16) {
        assert!(
            matches!(&found.module, Err(ModuleFileError::TooMany { program, max: 16 }) if *program == found.program),
            "{found:?}"
        );
    }
    let read: Vec<_> = found.into_iter().map(|found| (found.program, found.module.is_ok())).collect();
    assert_eq!(read, expected);
}

#[test]
fn modules_after_too_many_bytes_are_listed_unread() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let first = put(folder.path(), "a", "first");
    // 64 MiB of shape files that are none, over several folders
    let count = (64 << 20) / SHAPE_MAX;
    for n in 0..count {
        let program = put(folder.path(), &format!("b{n:03}"), "wrong");
        // every other one is too long, which costs as much to read
        fs::write(shape_file(&program), vec![0; SHAPE_MAX + n % 2]).expect("the shape file");
    }
    let last = put(folder.path(), "c", "last");
    let mut found = found_in(folder.path());
    assert_eq!(found.len(), count + 2);
    let skipped = found.pop().expect("the last module");
    assert!(
        matches!(&skipped.module, Err(ModuleFileError::Skipped { program }) if *program == last),
        "{skipped:?}"
    );
    let found = found.into_iter().next().expect("the first module");
    assert_eq!((found.program, found.module.is_ok()), (first, true));
    read_module(&last).expect("alone it is read");
}

#[test]
fn a_missing_or_empty_folder_has_no_modules() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    assert!(found_in(folder.path()).is_empty());
    assert!(found_in(&folder.path().join("missing")).is_empty());
    fs::create_dir(folder.path().join("empty")).expect("a folder");
    fs::write(folder.path().join("README.txt"), b"no module").expect("a file");
    assert!(found_in(folder.path()).is_empty());
}

#[test]
fn a_broken_folder_of_the_person_does_not_hide_the_modules_of_the_app() {
    let (app, program) = one();
    let own = tempfile::tempdir().expect("a temporary folder");
    let broken = own.path().join("modules");
    fs::write(&broken, b"no folder").expect("a file in the place of the folder");
    let of_app = ModuleFolder { path: app.path().to_owned(), place: Place::App };
    for folders in [[person(&broken), of_app.clone()], [of_app, person(&broken)]] {
        let mut found = find(&folders);
        found.sort_by_key(|found| found.place == Place::Person);
        let listed: Vec<_> = found.iter().map(|found| (&found.program, found.place, found.module.is_ok())).collect();
        assert_eq!(listed, [(&program, Place::App, true), (&broken, Place::Person, false)]);
        let error = found.pop().map(|found| found.module);
        assert!(matches!(&error, Some(Err(ModuleFileError::Io { file, .. })) if *file == broken), "{error:?}");
    }
}

#[test]
fn each_shape_file_of_a_folder_names_a_program() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let second = put(folder.path(), "pack", "second.exe");
    let first = put(folder.path(), "pack", "first");
    fs::write(folder.path().join("pack").join("helper.exe"), b"no shape file").expect("a file beside them");
    fs::write(folder.path().join("pack").join(".shape"), b"no name").expect("a file beside them");
    assert_eq!(programs(folder.path()), [first, second]);
}

#[test]
fn modules_are_listed_by_folder_and_then_by_name() {
    let app = tempfile::tempdir().expect("a temporary folder");
    let own = tempfile::tempdir().expect("a temporary folder");
    let mut expected = vec![];
    for (folder, place) in [(&app, Place::App), (&own, Place::Person)] {
        let mut programs: Vec<_> = ["c", "a", "b"].map(|name| (put(folder.path(), name, "program"), place)).into();
        programs.sort_by(|(a, _), (b, _)| a.cmp(b));
        expected.extend(programs);
    }
    let folders = [ModuleFolder { path: app.path().to_owned(), place: Place::App }, person(own.path())];
    let found: Vec<_> = find(&folders).into_iter().map(|found| (found.program, found.place)).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_wrong_module_does_not_hide_the_others() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let wrong = put(folder.path(), "a", "wrong");
    fs::write(shape_file(&wrong), b"").expect("the shape file");
    let right = put(folder.path(), "b", "right");
    let found: Vec<_> = found_in(folder.path()).into_iter().map(|found| (found.program, found.module.is_ok())).collect();
    assert_eq!(found, [(wrong, false), (right, true)]);
}

#[test]
fn too_many_files_beside_a_module_are_an_error_of_that_module() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let own = folder.path().join("a");
    let right = put(folder.path(), "b", "right");
    put(folder.path(), "a", "trial");
    for n in 2..256 {
        fs::write(own.join(format!("{n}.txt")), b"").expect("a file");
    }
    assert_eq!(programs(folder.path()), [own.join("trial"), right.clone()], "256 files are allowed");
    fs::write(own.join("one more"), b"").expect("a file");
    let found = found_in(folder.path());
    assert_eq!(found.iter().map(|found| &found.program).collect::<Vec<_>>(), [&own, &right]);
    let said = match found.into_iter().next().map(|found| found.module) {
        Some(Err(ModuleFileError::Io { file, cause })) if file == own => cause.to_string(),
        other => panic!("not refused: {other:?}"),
    };
    assert!(said.contains("more than 256"), "{said}");
}

#[test]
fn too_many_modules_are_an_error_of_the_folder() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    for n in 0..1024 {
        fs::create_dir(folder.path().join(n.to_string())).expect("a folder");
    }
    assert!(found_in(folder.path()).is_empty());
    fs::create_dir(folder.path().join("one more")).expect("a folder");
    match only(folder.path()).module {
        Err(ModuleFileError::Io { file, cause }) => {
            assert_eq!(file, folder.path());
            assert!(cause.to_string().contains("more than 1024"), "{cause}");
        }
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_file_no_system_can_start_is_still_read() {
    let (folder, _program) = one();
    only(folder.path()).module.expect("read without a start");
}

#[test]
fn nothing_is_started_to_find_and_read_a_module() {
    const MARK: &str = "started.txt";
    let (folder, program) = install_hostile(Mode::Started);
    let here = std::env::current_dir().expect("the test's own folder");
    let own = program.parent().expect("the module's folder");
    let file = only(folder.path()).module.expect("a module");
    assert_eq!(read_module(&program).expect("a module"), file);
    let mut list = AllowList::default();
    list.allow(PersonsAct::by_the_person(), &file, Grants::default()).expect("it can work without");
    assert!(matches!(list.standing(&file), Standing::Allowed(_)));
    for place in [&here, own, folder.path()] {
        assert!(!place.join(MARK).exists(), "it ran in {}", place.display());
    }
    // the same program does leave the mark when it is started
    let work = tempfile::tempdir().expect("a temporary folder");
    Command::new(&program).current_dir(work.path()).stdin(Stdio::null()).output().expect("it runs");
    assert!(work.path().join(MARK).exists(), "the started module leaves its mark");
}

/// Links are refused alike on every system. Windows makes one only with the right to: without it these tests fail.
#[cfg(any(unix, windows))]
mod links {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::{symlink as link_file, symlink as link_folder};
    #[cfg(windows)]
    use std::os::windows::fs::{symlink_dir as link_folder, symlink_file as link_file};
    use std::path::Path;

    use eventfull_module_host::{Found, ModuleFileError};

    use super::{one, only, programs, refused};
    use crate::support::{TRIAL, shape_file};

    #[test]
    fn a_linked_program_or_shape_file_is_refused() {
        for shape_is_link in [true, false] {
            let (_folder, program) = one();
            let link = if shape_is_link { shape_file(&program) } else { program.clone() };
            let target = link.with_file_name("target");
            fs::rename(&link, &target).expect("the file moved");
            link_file(&target, &link).expect("a link in its place");
            let (file, cause) = refused(&program);
            assert_eq!(file, link);
            assert!(cause.to_string().contains("it is a link"), "{cause}");
        }
    }

    #[test]
    fn a_linked_module_is_listed_as_refused_and_a_linked_module_folder_is_read() {
        let (elsewhere, program) = one();
        let folder = tempfile::tempdir().expect("a temporary folder");
        let linked = folder.path().join("trial");
        link_folder(program.parent().expect("its folder"), &linked).expect("a link to the module");
        link_file(&program, folder.path().join("a file")).expect("a link to a file");
        assert_link(only(folder.path()), &linked, "it is a link or");

        let whole = folder.path().join("whole");
        link_folder(elsewhere.path(), &whole).expect("a link to all modules");
        assert_eq!(programs(&whole), [whole.join("trial").join("trial")]);
    }

    #[test]
    fn a_linked_program_without_a_shape_file_is_listed_as_a_link() {
        let elsewhere = tempfile::tempdir().expect("a temporary folder");
        let data = elsewhere.path().join("data.txt");
        fs::write(&data, b"no program").expect("a file");
        for target in [Path::new(TRIAL), elsewhere.path().join("gone.exe").as_path()] {
            let folder = tempfile::tempdir().expect("a temporary folder");
            let own = folder.path().join("trial");
            fs::create_dir(&own).expect("the module's folder");
            let link = own.join("trial.exe");
            link_file(target, &link).expect("a link to the program");
            link_file(&data, own.join("data.txt")).expect("a link to a file that is no program");
            assert_link(only(folder.path()), &link, "it is a link or");
        }
    }

    #[test]
    fn a_module_folder_whose_target_is_gone_is_listed_with_the_error() {
        let (elsewhere, _program) = one();
        let folder = tempfile::tempdir().expect("a temporary folder");
        let link = folder.path().join("modules");
        link_folder(elsewhere.path(), &link).expect("a link to all modules");
        assert_eq!(programs(&link).len(), 1);
        elsewhere.close().expect("the target removed");
        assert_link(only(&link), &link, "target is not there");
    }

    /// `found` is the link `link`, refused with these words.
    fn assert_link(found: Found, link: &Path, words: &str) {
        assert_eq!(found.program, link);
        match found.module {
            Err(ModuleFileError::Io { file, cause }) => {
                assert_eq!(file, link);
                assert!(cause.to_string().contains(words), "{cause}");
            }
            other => panic!("not refused: {other:?}"),
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::fs::{self, File};
    use std::path::Path;
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;

    use eventfull_module_host::{ModuleFileError, read_module};

    use super::{found_in, one, put, refused};
    use crate::support::{HANG_MAX, shape_file};

    /// Puts a pipe nobody writes to in the place of `file`.
    fn pipe_at(file: &Path) {
        fs::remove_file(file).expect("the file removed");
        let status = Command::new("mkfifo").arg(file).status().expect("mkfifo runs");
        assert!(status.success(), "{status}");
    }

    #[test]
    fn a_pipe_in_the_place_of_a_file_is_refused_without_waiting() {
        for shape_is_pipe in [true, false] {
            let (_folder, program) = one();
            let pipe = if shape_is_pipe { shape_file(&program) } else { program.clone() };
            pipe_at(&pipe);
            let (tell, told) = mpsc::channel();
            thread::spawn(move || tell.send(refused(&program)));
            let (file, cause) = told.recv_timeout(HANG_MAX).expect("it does not wait for a writer");
            assert_eq!(file, pipe);
            assert!(cause.to_string().contains("not a plain file"), "{cause}");
        }
    }

    #[test]
    fn a_folder_in_the_place_of_a_program_is_refused() {
        let (_folder, program) = one();
        fs::remove_file(&program).expect("the program removed");
        fs::create_dir(&program).expect("a folder in its place");
        assert_eq!(refused(&program).0, program);
    }

    #[test]
    fn a_program_over_the_limit_is_refused_before_it_is_read() {
        let (_folder, program) = one();
        let file = File::options().write(true).open(&program).expect("the program");
        // only holes: it takes no room on the disk
        file.set_len((1 << 30) + 1).expect("a longer program");
        let (file, cause) = refused(&program);
        assert_eq!(file, program);
        assert!(cause.to_string().contains("1 GiB"), "{cause}");
    }

    #[test]
    fn a_module_the_person_may_not_read_does_not_hide_the_others() {
        use std::os::unix::fs::PermissionsExt;

        let (folder, right) = one();
        let closed = put(folder.path(), "closed", "closed");
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o0)).expect("its rights");
        // root may read all the same: then there is nothing to refuse
        let readable = File::open(&closed).is_ok();
        let found: Vec<_> = found_in(folder.path()).into_iter().map(|found| (found.program, found.module.is_ok())).collect();
        assert_eq!(found, [(closed, readable), (right, true)]);
    }

    #[test]
    fn a_program_beside_a_wrong_shape_file_is_not_read() {
        let (_folder, program) = one();
        fs::write(shape_file(&program), b"").expect("the shape file");
        fs::remove_file(&program).expect("the program removed");
        assert!(matches!(read_module(&program), Err(ModuleFileError::Shape { .. })));
    }
}
