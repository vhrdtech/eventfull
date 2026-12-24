//! Finding modules, reading their files and what the person allowed (MOD-3).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use eventfull_module_api::{Part, SHAPE_MAX, ShapeError, ShapeOwned};
use eventfull_module_host::{AllowList, Found, Grants, ModuleFileError, ModuleFolder, PersonsAct, Place, Standing, find, read_module};
use eventfull_module_trial::shape;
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
    list.allow(&PersonsAct::by_the_person(), &file, Grants::default()).expect("it can work without");
    match list.standing(&file) {
        Standing::Allowed(allowed) => assert_eq!(allowed.file(), &file),
        other => panic!("not allowed: {other:?}"),
    }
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
    list.allow(&PersonsAct::by_the_person(), &first, Grants::default()).expect("it can work without");

    fs::write(&program, b"not a program!").expect("the program");
    let other_program = read_module(&program).expect("a module");
    assert_eq!(list.standing(&other_program), Standing::Changed { new: Vec::new() });
    list.allow(&PersonsAct::by_the_person(), &other_program, Grants::default())
        .expect("it can work without");
    assert!(matches!(list.standing(&other_program), Standing::Allowed(_)));

    let newer = ShapeOwned { version: "1.0.1".into(), ..shape() };
    fs::write(shape_file(&program), bytes_of(&newer)).expect("the shape file");
    let other_shape = read_module(&program).expect("a module");
    assert_eq!(list.standing(&other_shape), Standing::Changed { new: Vec::new() });
    list.allow(&PersonsAct::by_the_person(), &other_shape, Grants::default())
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

#[test]
#[ignore = "MOD-9: the text has no permissions yet"]
fn the_allow_list_reads_back_from_its_text() {
    let folder = tempfile::tempdir().expect("a temporary folder");
    let mut list = AllowList::default();
    assert_eq!(list.to_text(), "");
    assert_eq!(AllowList::parse(""), Ok(list.clone()));
    for (own, module, content) in [("a", "tech.vhrd.b", "1"), ("b", "tech.vhrd.a", "2"), ("c", "tech.vhrd.b", "3")] {
        let program = put(folder.path(), own, "program");
        fs::write(&program, content).expect("the program");
        fs::write(shape_file(&program), bytes_of(&ShapeOwned { module: module.into(), ..shape() })).expect("the shape file");
        list.allow(&PersonsAct::by_the_person(), &read_module(&program).expect("a module"), Grants::default())
            .expect("it can work without");
    }
    let text = list.to_text();
    let ids: Vec<_> = text.lines().filter_map(|line| line.split_once("  ")).map(|(_, id)| id).collect();
    assert_eq!(ids, ["tech.vhrd.a", "tech.vhrd.b", "tech.vhrd.b"], "{text}");
    assert_eq!(AllowList::parse(&text), Ok(list));
}

#[test]
fn a_wrong_line_refuses_the_whole_allow_list() {
    let hash = "0123456789abcdef".repeat(4);
    let right = format!("{hash}  tech.vhrd.trial");
    let line = format!("{right}\n");
    assert_eq!(AllowList::parse(&line).expect("a list").to_text(), line);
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
        format!(" {right}"),
    ] {
        let read = AllowList::parse(&format!("{right}\n{wrong}\n{right}\n"));
        assert_eq!(read.map_err(|error| error.line), Err(2), "{wrong:?}");
    }
}

#[test]
fn an_allow_list_cut_inside_a_line_is_refused() {
    let hash = "0123456789abcdef".repeat(4);
    let whole = format!("{hash}  tech.vhrd.a\n{hash}  tech.vhrd.mf4\n");
    for (at, _) in whole.char_indices().skip(1) {
        let (cut, _) = whole.split_at(at);
        let line = cut.lines().count();
        let read = AllowList::parse(cut).map(|list| list.to_text()).map_err(|error| error.line);
        // `tech.vhrd` is an id too, of another module
        let expected = if cut.ends_with('\n') { Ok(cut.to_owned()) } else { Err(line) };
        assert_eq!(read, expected, "{cut:?}");
    }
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
    list.allow(&PersonsAct::by_the_person(), &file, Grants::default()).expect("it can work without");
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
