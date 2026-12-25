//! The honest program.

use std::io::Cursor;
use std::path::Path;

use eventfull_export_client::ExportProgram;
use eventfull_export_host::{Exporter, Order, Output, Source};
use eventfull_export_module::api::ExportModuleDyn;
use eventfull_export_testkit::{check_module, check_program, every_kind, on, order};
use eventfull_export_trial::trial;
use eventfull_module_host::EndReason;
use futures_lite::future::block_on;
use wire_weaver::CallContext;

use crate::{TRIAL, started};

/// The only file of a table with every kind of value, written by `module`.
fn written(module: &dyn ExportModuleDyn, order: &Order) -> Vec<u8> {
    let mut sources: [Box<dyn Source>; 1] = [Box::new(every_kind())];
    let mut file = Cursor::new(Vec::new());
    let outputs: Vec<Box<dyn Output + '_>> = vec![Box::new(&mut file)];
    block_on(Exporter::new(module, &CallContext::local()).export_to(order, &mut sources, outputs, &on)).unwrap();
    file.into_inner()
}

#[test]
fn a_program_writes_what_the_same_formats_write_in_the_app() {
    let bench = started(TRIAL);
    for format in ["csv", "tsv"] {
        let order = order(&trial(), format, "Test");
        let file = written(&bench.program, &order);
        assert_ne!(file, b"", "{format}");
        assert_eq!(file, written(&trial(), &order), "{format}");
    }
}

/// The host's limits and the confinement change nothing for an honest module.
#[test]
fn a_started_program_keeps_the_contract() {
    check_module(&started(TRIAL).program);
}

#[test]
fn a_program_alone_keeps_the_contract() {
    check_program(Path::new(TRIAL));
}

#[test]
fn a_program_ends_when_asked() {
    let ended = started(TRIAL).end(ExportProgram::end);
    assert_eq!(ended.reason, EndReason::Asked, "{ended}");
}
