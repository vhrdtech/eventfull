//! What a module says about its pipelines.

use eventfull_feed_api::BUNDLES_BYTES_MAX;
use eventfull_pipeline_api::{GivesOwned, Pipelines, PipelinesOwned};
use eventfull_table_api::EntriesError;
use eventfull_table_api::entry::EntryPart;
use shrink_wrap::prelude::*;

use crate::sample::{pipelines, ty};

fn read(pipelines: &PipelinesOwned) -> Result<(), EntriesError> {
    let bytes = pipelines.to_ww_bytes_owned().expect("a list that writes");
    Pipelines::read(&bytes).map(|_| ())
}

fn changed(change: impl FnOnce(&mut PipelinesOwned)) -> Result<(), EntriesError> {
    let mut all = pipelines();
    change(&mut all);
    read(&all)
}

fn first(all: &mut PipelinesOwned) -> &mut eventfull_pipeline_api::PipelineInfoOwned {
    all.pipelines.first_mut().expect("one pipeline")
}

#[test]
fn a_right_list_reads() {
    assert_eq!(read(&pipelines()), Ok(()));
}

#[test]
fn a_wrong_part_is_named() {
    let part = |part| Err(EntriesError::Entry { at: 0, part });
    assert_eq!(changed(|all| first(all).id = "Bursts".to_owned()), part(EntryPart::Id));
    assert_eq!(changed(|all| first(all).inputs[0].tracks_max = 0), part(EntryPart::Inputs), "an input for no track");
    assert_eq!(
        changed(|all| first(all).inputs[0].takes.clear()),
        part(EntryPart::Inputs),
        "an input that takes nothing"
    );
    assert_eq!(changed(|all| first(all).outputs.clear()), part(EntryPart::Outputs), "no output");
    assert_eq!(changed(|all| first(all).outputs[0].on = false), part(EntryPart::Outputs), "off, but not optional");
    let twice = changed(|all| {
        let again = first(all).outputs[0].clone();
        first(all).outputs.push(again);
    });
    assert_eq!(twice, part(EntryPart::Outputs), "two outputs of one name");
}

#[test]
fn an_output_type_needs_its_definition() {
    let undefined = changed(|all| {
        let mut other = ty("Burst");
        other.bundle = vec![9; 8];
        first(all).outputs[0].gives = GivesOwned::Events(other);
    });
    assert_eq!(undefined, Err(EntriesError::Entry { at: 0, part: EntryPart::Outputs }));
}

#[test]
fn too_many_definitions_are_refused() {
    let large = changed(|all| all.bundles[0].bytes = vec![0; BUNDLES_BYTES_MAX + 1]);
    assert_eq!(large, Err(EntriesError::Malformed(shrink_wrap::Error::LenTooLong)));
}

#[test]
fn bytes_cut_short_never_read() {
    let bytes = pipelines().to_ww_bytes_owned().expect("a list that writes");
    for len in 0..bytes.len() {
        // some prefixes read as a shorter list, none may panic
        let cut = bytes.get(..len).expect("a prefix");
        drop(Pipelines::read(cut));
    }
}
