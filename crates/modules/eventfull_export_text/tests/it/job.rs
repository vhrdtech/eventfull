//! What an export leaves on the disk when it ends well, is stopped or fails.

use core::ops::ControlFlow;
use std::cell::RefCell;
use std::error::Error as _;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use eventfull_export_host::{Cell, Done, ExportError, Exporter, Pace, Progress, Source, SourceError, to_file};
use eventfull_export_module::api::{DataOwned, Kind, TrackOwned};
use eventfull_export_testkit::{Table, column, every_kind, on};
use futures_lite::future::block_on;
use wire_weaver::CallContext;

use crate::{csv, module};

/// The names in `folder`.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// A table of `rows` numbers.
fn numbers(rows: i128) -> Table<'static> {
    let columns = vec![column("N", "", Kind::Int { min: 0, max: rows })];
    Table::new(columns, (0..rows).map(|n| vec![Cell::Int(n)]).collect())
}

fn export<'a>(source: impl Source + 'a, path: &Path, pace: Pace<'_>) -> Result<Done, ExportError> {
    let (module, cx) = (module(), CallContext::local());
    let target = [path.to_owned()];
    let exporter = Exporter::new(&module, &cx).replacing(&target);
    block_on(exporter.export(&csv(), &mut [Box::new(source)], &target, pace))
}

#[test]
fn a_finished_export_takes_the_place_of_the_old_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("n.csv");
    std::fs::write(&path, "old").unwrap();
    let told = RefCell::new(Vec::new());
    let done = export(numbers(5), &path, &|p: Progress| {
        told.borrow_mut().push(p);
        ControlFlow::Continue(())
    });
    assert_eq!(done.unwrap(), Done { rows: 5, losses: vec![] });
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "N\n0\n1\n2\n3\n4\n");
    assert_eq!(names(folder.path()), ["n.csv"]);
    let told = told.into_inner();
    assert!(told.is_sorted_by_key(|p| p.rows) && told.iter().all(|p| p.total == Some(5)));
    assert_eq!(told.last().unwrap().rows, 5);
}

#[test]
fn a_file_that_may_not_be_replaced_ends_the_export() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("n.csv");
    let (module, cx) = (module(), CallContext::local());
    let export = |pace: Pace<'_>| {
        let mut sources: [Box<dyn Source>; 1] = [Box::new(numbers(5))];
        block_on(Exporter::new(&module, &cx).export(&csv(), &mut sources, core::slice::from_ref(&path), pace))
    };
    // it comes while the export runs, after the first look
    let ended = export(&|p: Progress| {
        if p.rows == 5 && !path.exists() {
            std::fs::write(&path, "another").unwrap();
        }
        ControlFlow::Continue(())
    });
    assert!(matches!(&ended, Err(ExportError::Exists(there)) if *there == path), "{ended:?}");
    let asked = RefCell::new(0);
    let ended = export(&|_| {
        *asked.borrow_mut() += 1;
        ControlFlow::Continue(())
    });
    assert!(matches!(ended, Err(ExportError::Exists(_))), "{ended:?}");
    assert_eq!(asked.into_inner(), 0, "one that is there before is seen before anything starts");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "another");
    assert_eq!(names(folder.path()), ["n.csv"]);
}

#[test]
fn files_from_outside_are_marked_on_windows() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("n.csv");
    let (module, cx) = (module(), CallContext::local());
    let mark = || std::fs::read_to_string(folder.path().join("n.csv:Zone.Identifier")).ok();
    let export = |exporter: Exporter<'_>| {
        let mut sources: [Box<dyn Source>; 1] = [Box::new(numbers(5))];
        let target = core::slice::from_ref(&path);
        block_on(exporter.replacing(target).export(&csv(), &mut sources, target, &on)).unwrap();
        assert_eq!(names(folder.path()), ["n.csv"]);
    };
    export(Exporter::new(&module, &cx));
    assert_eq!(mark(), None, "one of the app's own");
    export(Exporter::new(&module, &cx).from_outside());
    let outside = cfg!(windows).then(|| "[ZoneTransfer]\r\nZoneId=3\r\n".to_owned());
    assert_eq!(mark(), outside, "it stays when the file takes its place");
}

#[test]
fn a_stopped_export_leaves_no_file_and_keeps_the_old_one() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("n.csv");
    std::fs::write(&path, "old").unwrap();
    for stop_at in [0, 2, 1000] {
        let stop = |p: Progress| {
            if p.rows >= stop_at {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let ended = export(numbers(1000), &path, &stop);
        assert!(matches!(ended, Err(ExportError::Stopped)), "{ended:?}");
        assert_eq!(names(folder.path()), ["n.csv"], "stopped at row {stop_at}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
    }
}

#[test]
fn a_source_that_fails_is_told_with_its_cause() {
    struct Broken(TrackOwned);
    impl Source for Broken {
        fn track(&self) -> &TrackOwned {
            &self.0
        }
        fn next(&mut self) -> Result<Option<DataOwned>, SourceError> {
            Err("the page is damaged".into())
        }
    }
    let folder = tempfile::tempdir().unwrap();
    let error = export(Broken(every_kind().track), &folder.path().join("x.csv"), &on).unwrap_err();
    assert_eq!(error.to_string(), "the data was not read: the page is damaged");
    assert_eq!(error.source().unwrap().to_string(), "the page is damaged");
    assert_eq!(names(folder.path()), Vec::<String>::new());
}

/// An output with room for so many bytes.
struct Full(usize);

impl Write for Full {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_sub(bytes.len()).ok_or(std::io::ErrorKind::StorageFull)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Full {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Ok(0)
    }
}

#[test]
fn a_full_disk_is_told_and_the_module_is_free_again() {
    let (module, cx) = (module(), CallContext::local());
    // more exports than the module writes at once: each that failed must have been cancelled
    for _ in 0..=eventfull_export_module::JOBS_MAX {
        let mut sources: [Box<dyn Source>; 1] = [Box::new(numbers(1000))];
        let ended = block_on(Exporter::new(&module, &cx).export_to(&csv(), &mut sources, vec![Box::new(Full(100))], &on));
        let error = ended.unwrap_err();
        let ExportError::Write(cause) = &error else { panic!("{error:?}") };
        assert_eq!(cause.kind(), std::io::ErrorKind::StorageFull);
    }
}

#[test]
fn a_file_that_cannot_be_written_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let missing = folder.path().join("no-such-folder").join("n.csv");
    let error = export(numbers(1), &missing, &on).unwrap_err();
    assert!(
        error.to_string().contains("no-such-folder") && error.to_string().contains("was not created"),
        "{error}"
    );
    let error = export(numbers(1), Path::new("/"), &on).unwrap_err();
    assert!(matches!(error, ExportError::NoFileName(_)), "{error:?}");
    // A folder stands where the file should: the rename fails and the part goes.
    let taken = folder.path().join("taken");
    std::fs::create_dir_all(taken.join("inside")).unwrap();
    let error = export(numbers(1), &taken, &on).unwrap_err();
    assert!(error.to_string().contains("was not put in place"), "{error}");
    assert_eq!(names(folder.path()), ["taken"]);
}

#[test]
fn the_first_rows_are_previewed_with_their_own_count() {
    let (module, cx) = (module(), CallContext::local());
    let preview = |rows| {
        let mut sources: [Box<dyn Source>; 1] = [Box::new(numbers(1000))];
        String::from_utf8(block_on(Exporter::new(&module, &cx).preview(&csv(), &mut sources, rows, &on)).unwrap()).unwrap()
    };
    assert_eq!(preview(3), "N\n0\n1\n2\n", "three of the rows, which come two a block");
    assert_eq!(preview(0), "N\n");
}

#[test]
fn a_file_no_module_makes_goes_through_the_same_door() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("tone.raw");
    let write = |bytes: &'static [u8]| {
        to_file(&path, &on, move |mut out| {
            out.write_all(bytes)?;
            out.seek(SeekFrom::Start(0))?;
            out.write_all(b"R")?;
            Ok(out.flush()?)
        })
    };
    write(b"raw").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"Raw", "a header is filled in at the end");
}
