//! What the export formats are tested with (CORE-222): [check_module], which every format passes, [check_program], the same for a program of its own, a table with a
//! column of every kind, samples of every type with a gap, CAN frames, levels, a spectrogram, exports in memory and golden files. [check_blocks] is the test of formats that take recorded blocks, and [Take] and [BankTake] record them in a store. For tests
//! only: it panics where a test should fail.

mod buses;
mod cases;
mod check;
mod check_blocks;
mod clip;
mod grid;
mod program;
mod recorded;
mod stored;
mod stored_bank;
mod table;

use core::ops::ControlFlow;
use std::io::Cursor;
use std::path::Path;

use eventfull_export_host::{BlockModule, BlockSource, Done, ExportError, Exporter, Order, Output, Progress, Source};
use eventfull_export_module::Module;
use eventfull_export_module::api::VerdictOwned;
use eventfull_export_module::module_api::GroupValueOwned;
use eventfull_export_module::settings::{Group, value};
use futures_lite::future::block_on;
use wire_weaver::CallContext;

pub use buses::{Frame, bus, frames, pins};
pub use check::check_module;
pub use check_blocks::check_blocks;
pub use clip::{channel, clip, samples};
pub use grid::{grid, spectrogram};
pub use program::check_program;
pub use recorded::Recorded;
pub use stored::{StoredTrack, Take};
pub use stored_bank::{BankEnd, BankOp, BankTake, StoredBank, bank_name, bank_scope, bank_signal};
pub use table::{Table, clock, column, every_kind, fact};

/// A pace that never stops.
pub fn on(_: Progress) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

/// An export called `title` in `format` of `module`, with the defaults of every settings group the format names.
///
/// # Panics
///
/// When the module has no such format, or the shape of the module cannot be written.
pub fn order(module: &Module, format: &str, title: &str) -> Order {
    let formats = module.formats().formats;
    let info = formats.into_iter().find(|info| info.id == format).expect("a format of the module");
    let groups = module.shape().expect("the shape of the module").groups;
    let named = groups.into_iter().filter(|group| info.settings.contains(&group.id));
    Order {
        format: format.to_owned(),
        title: title.to_owned(),
        program: "eventfull_export_testkit".to_owned(),
        facts: Vec::new(),
        settings: named.map(|group| GroupValueOwned { group: group.id, value: group.initial }).collect(),
    }
}

/// `order` with the settings `group`, where its format reads them.
///
/// # Panics
///
/// When the settings cannot be written as bytes.
pub fn with<G: Group>(mut order: Order, group: &G) -> Order {
    for given in &mut order.settings {
        if given.group == G::ID {
            *given = value(group).expect("settings as bytes");
        }
    }
    order
}

/// What `module` says of `source` before it is written.
///
/// # Errors
///
/// Why the format does not take it.
pub fn check<'a>(module: &Module, order: &Order, source: impl Source + 'a) -> Result<VerdictOwned, ExportError> {
    check_of(module, order, &[Box::new(source)])
}

/// What `module` says of an export of several tracks before it.
///
/// # Errors
///
/// What the check ends with.
pub fn check_of<'a>(module: &Module, order: &Order, sources: &[Box<dyn Source + 'a>]) -> Result<VerdictOwned, ExportError> {
    block_on(Exporter::new(module, &CallContext::local()).check(order, sources))
}

/// The files of `source` as `module` writes them.
///
/// # Panics
///
/// When the export fails.
pub fn files<'a>(module: &Module, order: &Order, source: impl Source + 'a) -> Vec<Vec<u8>> {
    files_of(module, order, vec![Box::new(source)])
}

/// The files of several tracks as `module` writes them.
///
/// # Panics
///
/// When the export fails.
pub fn files_of<'a>(module: &Module, order: &Order, mut sources: Vec<Box<dyn Source + 'a>>) -> Vec<Vec<u8>> {
    let cx = CallContext::local();
    let exporter = Exporter::new(module, &cx);
    let verdict = block_on(exporter.check(order, &sources)).expect("a request the format takes");
    let mut files: Vec<Cursor<Vec<u8>>> = verdict.files.iter().map(|_| Cursor::default()).collect();
    let outputs = files.iter_mut().map(|file| -> Box<dyn Output + '_> { Box::new(file) }).collect();
    block_on(exporter.export_to(order, &mut sources, outputs, &on)).expect("an export to memory");
    files.into_iter().map(Cursor::into_inner).collect()
}

/// The only file of `source` as `module` writes it.
///
/// # Panics
///
/// When the export fails or has another number of files.
pub fn written<'a>(module: &Module, order: &Order, source: impl Source + 'a) -> Vec<u8> {
    let [file] = <[Vec<u8>; 1]>::try_from(files(module, order, source)).expect("one file");
    file
}

/// The only file of `source` as `module` writes it, as text.
///
/// # Panics
///
/// When the export fails, has another number of files or is no UTF-8.
pub fn text<'a>(module: &Module, order: &Order, source: impl Source + 'a) -> String {
    String::from_utf8(written(module, order, source)).expect("text in UTF-8")
}

/// The only file of the recorded blocks of `source` as `module` writes it, as text, and what the export told at its end.
///
/// # Panics
///
/// When the export fails, has another number of files or is no UTF-8.
pub fn block_text(module: &dyn BlockModule, order: &Order, source: impl BlockSource + 'static) -> (String, Done) {
    let clock = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("a runtime");
    clock.block_on(async {
        let cx = CallContext::local();
        let mut sources: [Box<dyn BlockSource>; 1] = [Box::new(source)];
        let mut file = Cursor::new(Vec::new());
        let outputs: Vec<Box<dyn Output + '_>> = vec![Box::new(&mut file)];
        let exporter = Exporter::new(module.calls(), &cx).over_blocks(module);
        let done = exporter.export_to(order, &mut sources, outputs, &on).await.expect("an export to memory");
        (String::from_utf8(file.into_inner()).expect("text in UTF-8"), done)
    })
}

/// Compares `got` with the golden file at `path`, or writes it there under `UPDATE_SNAPSHOTS=1`. Give the path from the
/// test's own crate: `concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/small.json")`.
///
/// # Panics
///
/// When the file is missing or differs, with the first place where it does.
pub fn golden(path: impl AsRef<Path>, got: &[u8]) {
    let path = path.as_ref();
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
        }
        std::fs::write(path, got).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    }
    let want = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    if let (Ok(got), Ok(want)) = (str::from_utf8(got), str::from_utf8(&want)) {
        assert_eq!(got, want, "{}", path.display());
    }
    let differs = got.iter().zip(&want).position(|(a, b)| a != b);
    let lengths = (got.len(), want.len());
    assert!(got == want, "{}: byte {differs:?} differs, lengths {lengths:?}", path.display());
}
