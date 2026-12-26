//! The kit: a format of a few lines through the contract, blocks and requests that are wrong, and the files' steps.
//! Then [check_module]: it takes a format of every shape, and finds those that break the contract.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod blocks;
mod levels;
mod module;

use std::io::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};

use eventfull_export_module::api::{
    BlockOwned, DataOwned, ExportErrorOwned, ExportModule, FilePlanOwned, FormatInfoOwned, JobId, NextOwned, Place, Preview, RequestOwned,
    ShapeKind, StepOwned, Takes, VerdictOwned,
};
use eventfull_export_module::{End, Files, Format, Module, NoFeed, OutFile, Result, Writer, failed, losses, unfit};
use eventfull_export_testkit::check_module;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

/// What a format does wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    Nothing,
    /// It writes a line per block.
    Blocks,
    /// It refuses an empty track only when it begins.
    Late,
    /// It counts its exports in the file.
    Counted,
}

/// Writes what it is given as Rust prints it, whatever its shape.
struct Dump(Fault, AtomicU32);

impl Format for Dump {
    fn info(&self) -> FormatInfoOwned {
        let shapes = [ShapeKind::Table, ShapeKind::Samples, ShapeKind::CanFrames, ShapeKind::Levels];
        FormatInfoOwned {
            id: "dump".into(),
            label: "Dump".into(),
            about: "Everything as text.".into(),
            extensions: vec!["txt".into()],
            media_type: "text/plain".into(),
            takes: shapes.map(|shape| Takes { shape, tracks_max: 3 }).to_vec(),
            preview: Preview::Text,
            settings: vec![],
        }
    }

    fn check(&self, _: &RequestOwned) -> Result<VerdictOwned> {
        Ok(VerdictOwned {
            losses: vec![losses::not_held(Place::Track(0), "its order")],
            files: vec![FilePlanOwned { suffix: String::new(), extension: "txt".into() }],
            about: vec![],
        })
    }

    fn begin(&self, request: RequestOwned, files: Files) -> Result<Box<dyn Writer>> {
        if self.0 == Fault::Late && request.tracks.iter().any(|track| track.shape.length() == Some(0)) {
            return Err(unfit(Place::Track(0), "There is nothing in it."));
        }
        let mut out = files.file(0);
        let n = self.1.fetch_add(1, Ordering::Relaxed);
        if self.0 == Fault::Counted {
            writeln!(out, "{n}").map_err(failed)?;
        }
        write!(out, "{request:?}").map_err(failed)?;
        Ok(Box::new(Dumping { out, per_block: self.0 == Fault::Blocks, size: 0 }))
    }
}

struct Dumping {
    out: OutFile,
    per_block: bool,
    size: usize,
}

impl Writer for Dumping {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        self.size += block.data.size();
        if let DataOwned::Table(cells) = &block.data {
            // the states may be left out, so only the values are the same however a table is cut
            self.size -= cells.iter().map(|cells| cells.states.len()).sum::<usize>();
        }
        if self.per_block {
            writeln!(self.out, "{}", block.track).map_err(failed)?;
        }
        Ok(())
    }

    fn end(&mut self) -> Result<End> {
        write!(self.out, "{}", self.size).map_err(failed)?;
        Ok(End::Done { losses: vec![] })
    }
}

fn module(fault: Fault) -> Module {
    Module::new("tech.vhrd.dump", "Dump", "1.0.0", "MIT").format(Dump(fault, AtomicU32::new(0)))
}

#[test]
fn a_format_that_keeps_the_contract_passes() {
    check_module(&module(Fault::Nothing));
}

#[test]
#[should_panic(expected = "blocks of 1 rows give another answer")]
fn a_file_that_depends_on_the_blocks_is_found() {
    check_module(&module(Fault::Blocks));
}

#[test]
#[should_panic(expected = "check takes it, and the export fails")]
fn a_begin_that_refuses_what_check_takes_is_found() {
    check_module(&module(Fault::Late));
}

#[test]
#[should_panic(expected = "give another answer")]
fn a_file_that_changes_from_one_export_to_the_next_is_found() {
    check_module(&module(Fault::Counted));
}

/// What a module does wrong that was not made with the kit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lapse {
    /// It takes any block.
    AnyBlock,
    /// It never drops an export.
    Keeps,
    /// A text of its own has a line break.
    Text,
}

/// A module that was not made with the kit.
struct Lax(Module, Lapse);

type Answer<T> = core::result::Result<T, CallError<ExportErrorOwned>>;

impl ExportModule for Lax {
    type Module<'a> = <Module as ExportModule>::Module<'a>;
    type Feed<'a> = NoFeed;

    fn module(&self) -> Self::Module<'_> {
        self.0.module()
    }
    fn feed(&self) -> NoFeed {
        NoFeed
    }
    async fn check(&self, cx: &CallContext, request: RequestOwned) -> Answer<VerdictOwned> {
        let mut verdict = self.0.check(cx, request).await?;
        if self.1 == Lapse::Text {
            verdict.losses.iter_mut().for_each(|loss| loss.text = "Two\nlines".into());
        }
        Ok(verdict)
    }
    async fn begin(&self, cx: &CallContext, request: RequestOwned) -> Answer<JobId> {
        self.0.begin(cx, request).await
    }
    async fn write(&self, cx: &CallContext, job: JobId, block: BlockOwned) -> Answer<StepOwned> {
        match self.0.write(cx, job, block).await {
            Err(_) if self.1 == Lapse::AnyBlock => Ok(StepOwned { pieces: vec![], next: NextOwned::Block }),
            answer => answer,
        }
    }
    async fn finish(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.0.finish(cx, job).await
    }
    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<StepOwned> {
        self.0.take(cx, job).await
    }
    async fn give(&self, cx: &CallContext, job: JobId, nth: u32) -> Answer<StepOwned> {
        self.0.give(cx, job, nth).await
    }
    async fn cancel(&self, cx: &CallContext, job: JobId) -> core::result::Result<(), Error> {
        if self.1 == Lapse::Keeps {
            Ok(())
        } else {
            self.0.cancel(cx, job).await
        }
    }
}

#[test]
#[should_panic(expected = "a block of another shape")]
fn a_module_that_takes_any_block_is_found() {
    check_module(&Lax(module(Fault::Nothing), Lapse::AnyBlock));
}

#[test]
#[should_panic(expected = "still there after a cancel")]
fn a_module_that_keeps_stopped_exports_is_found() {
    check_module(&Lax(module(Fault::Nothing), Lapse::Keeps));
}

#[test]
#[should_panic(expected = "a text cannot be shown")]
fn a_text_that_cannot_be_shown_is_found() {
    check_module(&Lax(module(Fault::Nothing), Lapse::Text));
}
