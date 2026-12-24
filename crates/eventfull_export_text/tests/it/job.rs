//! What an export leaves on the disk when it ends well, is stopped or fails.

use core::ops::ControlFlow;
use std::error::Error as _;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;

use eventfull_export_host::{ExportError, Head, Kind, Options, Progress, Rows, Source, SourceError, Value, export, export_to, to_file};
use eventfull_export_text::Csv;

use eventfull_export_testkit::{Table, column, every_kind, on};

/// The names in `folder`.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// A table of `rows` numbers.
fn numbers(rows: i128) -> Table {
    let head = Head::new("Numbers", vec![column("N", "", Kind::Int { min: 0, max: rows })]).unwrap();
    Table::new(head, (0..rows).map(|n| vec![Value::Int(n)]).collect())
}

#[test]
fn a_finished_export_takes_the_place_of_the_old_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("n.csv");
    std::fs::write(&path, "old").unwrap();
    let told = Mutex::new(Vec::new());
    let done = export(&mut numbers(5), &Csv, Options::default(), &path, &|p: Progress| {
        told.lock().unwrap().push(p);
        ControlFlow::Continue(())
    });
    assert_eq!(done.unwrap().rows, 5);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "N\n0\n1\n2\n3\n4\n");
    assert_eq!(names(folder.path()), ["n.csv"]);
    let told = told.into_inner().unwrap();
    assert!(told.is_sorted_by_key(|p| p.rows) && told.iter().all(|p| p.total == Some(5)));
    assert_eq!(told.last().unwrap().rows, 5);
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
        let ended = export(&mut numbers(1000), &Csv, Options::default(), &path, &stop);
        assert!(matches!(ended, Err(ExportError::Stopped)), "{ended:?}");
        assert_eq!(names(folder.path()), ["n.csv"], "stopped at row {stop_at}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
    }
}

#[test]
fn a_source_that_fails_is_told_with_its_cause() {
    struct Broken(Head);
    impl Source for Broken {
        fn head(&self) -> &Head {
            &self.0
        }
        fn next(&mut self, _: &mut Rows) -> Result<(), SourceError> {
            Err("the page is damaged".into())
        }
    }
    let folder = tempfile::tempdir().unwrap();
    let mut source = Broken(every_kind().head);
    let error = export(&mut source, &Csv, Options::default(), &folder.path().join("x.csv"), &on).unwrap_err();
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
fn a_full_disk_is_told() {
    let error = export_to(&mut numbers(1000), &Csv, Options::default(), Full(100), &on).unwrap_err();
    let ExportError::Write(cause) = &error else { panic!("{error:?}") };
    assert_eq!(cause.kind(), std::io::ErrorKind::StorageFull);
}

#[test]
fn a_file_that_cannot_be_written_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let missing = folder.path().join("no-such-folder").join("n.csv");
    let error = export(&mut numbers(1), &Csv, Options::default(), &missing, &on).unwrap_err();
    assert!(
        error.to_string().contains("no-such-folder") && error.to_string().contains("was not created"),
        "{error}"
    );
    let error = export(&mut numbers(1), &Csv, Options::default(), Path::new("/"), &on).unwrap_err();
    assert!(matches!(error, ExportError::NoFileName(_)), "{error:?}");
    // A folder stands where the file should: the rename fails and the part goes.
    let taken = folder.path().join("taken");
    std::fs::create_dir_all(taken.join("inside")).unwrap();
    let error = export(&mut numbers(1), &Csv, Options::default(), &taken, &on).unwrap_err();
    assert!(error.to_string().contains("was not put in place"), "{error}");
    assert_eq!(names(folder.path()), ["taken"]);
}

#[test]
fn a_format_of_its_own_shape_goes_through_the_same_door() {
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
