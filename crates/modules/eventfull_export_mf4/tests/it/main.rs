//! The measurement file, read back by another reader than its writer.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod can;
mod clip;
mod end;
mod first;
mod table;

use std::io::Cursor;
use std::path::Path;

use eventfull_export_host::{Exporter, Output, Source};
use eventfull_export_mf4::module;
use eventfull_export_module::api::{LossOwned, Stored};
use eventfull_export_testkit::{
    Recorded, bus, check, check_module, check_program, clip as samples, every_kind, golden, on, order, written,
};
use futures_lite::future::block_on;
use mdf4_rs::{Channel, DecodedValue, MDF};
use wire_weaver::CallContext;

/// The file of `source`.
fn file(source: Recorded) -> Vec<u8> {
    written(&module(), &order(&module(), "mf4", "Test"), source)
}

/// The file of `source`, opened by the other reader; `name` is that of the test.
fn read(name: &str, source: Recorded) -> MDF {
    let path = format!("{}/{name}.mf4", env!("CARGO_TARGET_TMPDIR"));
    std::fs::write(&path, file(source)).unwrap();
    MDF::from_file(&path).unwrap()
}

/// The file of all `tracks`, and what is told once it is written.
fn export(tracks: Vec<Recorded>) -> (Vec<u8>, Vec<LossOwned>) {
    let (module, cx) = (module(), CallContext::local());
    let mut sources: Vec<Box<dyn Source>> = tracks.into_iter().map(|track| -> Box<dyn Source> { Box::new(track) }).collect();
    let mut file = Cursor::new(Vec::new());
    let outputs: Vec<Box<dyn Output + '_>> = vec![Box::new(&mut file)];
    let done = block_on(Exporter::new(&module, &cx).export_to(&order(&module, "mf4", "Test"), &mut sources, outputs, &on));
    let losses = done.unwrap().losses;
    (file.into_inner(), losses)
}

/// What is told of `source` before it is written.
fn told(source: Recorded) -> Vec<LossOwned> {
    check(&module(), &order(&module(), "mf4", "Test"), source).unwrap().losses
}

/// Compares the values of `channel`. As text, in which a NaN is like another and -0 is not 0.
fn assert_values(channel: &Channel<'_>, want: &[Option<DecodedValue>]) {
    let name = channel.name().unwrap();
    assert_eq!(format!("{:?}", channel.values().unwrap()), format!("{want:?}"), "{name:?}");
}

#[expect(clippy::unnecessary_wraps, reason = "compared with values that may be not recorded")]
fn float(value: f64) -> Option<DecodedValue> {
    Some(DecodedValue::Float(value))
}

#[test]
fn the_module_keeps_the_contract() {
    check_module(&module());
}

#[test]
fn the_program_keeps_the_contract() {
    check_program(Path::new(env!("CARGO_BIN_EXE_export_mf4")));
}

#[test]
fn files_are_those_of_before() {
    let path = |name: &str| format!("{}/tests/golden/{name}.mf4", env!("CARGO_MANIFEST_DIR"));
    golden(path("table"), &file(Recorded::of(every_kind())));
    golden(path("clip"), &file(samples(Stored::I16)));
    golden(path("can"), &file(bus()));
}

#[test]
fn the_header_says_where_the_file_is_from() {
    let mdf = read("header", Recorded::of(every_kind()));
    let header = &mdf.raw().header;
    // a second behind the date of tick 0
    assert_eq!(header.start_time_ns, 1_763_200_001_000_000_000);
    let groups = mdf.channel_groups();
    let bytes = groups[0].mmap();
    let at = usize::try_from(header.comment_addr).unwrap() + 24;
    let comment = bytes[at..].split(|byte| *byte == 0).next().unwrap();
    let comment = str::from_utf8(comment).unwrap();
    assert!(comment.contains("<TX>Test</TX>"), "{comment}");
    assert!(comment.contains("<e name=\"Program\">eventfull_export_testkit</e>"), "{comment}");
    let track = groups[0].comment().unwrap().unwrap();
    assert!(track.contains("<e name=\"Project\">Bench&#10;run</e>"), "{track}");
    assert!(track.contains("<e name=\"Rate\" unit=\"Hz\">48000</e>"), "{track}");
    assert!(track.contains("<e name=\"Span from\" unit=\"UTC\">2025-11-15T09:46:41.5Z</e>"), "{track}");
}
