//! What a module says about its pipelines.

use eventfull_feed_api::BUNDLES_BYTES_MAX;
use eventfull_module_api::{NeedsOwned, PermissionKindOwned, PermissionOwned, ServedOwned, SettingsGroupOwned, Shape, ShapeOwned};
use eventfull_pipeline_api::{CONTRACT, GivesOwned, OPENS_MAX, Pipelines, PipelinesOwned, SourceInfoOwned};
use eventfull_table_api::EntriesError;
use eventfull_table_api::entry::EntryPart;
use shrink_wrap::prelude::*;
use ww_version::{FullVersionOwned, VersionOwned};

use crate::sample::{pipelines, source, ty};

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

fn source_changed(change: impl FnOnce(&mut SourceInfoOwned)) -> Result<(), EntriesError> {
    changed(|all| {
        *first(all) = source();
        change(first(all).source.as_mut().expect("a source"));
    })
}

#[test]
fn a_source_names_what_is_opened_by_a_setting() {
    assert_eq!(source_changed(|_| ()), Ok(()));
    assert_eq!(source_changed(|source| source.opens.clear()), Ok(()), "one that makes its items itself");
    let wrong = |part| Err(EntriesError::Entry { at: 0, part });
    let foreign = source_changed(|source| source.opens[0].group = "test.other".to_owned());
    assert_eq!(foreign, wrong(EntryPart::Source), "a group that the pipeline does not read");
    let opener = source_changed(|source| source.opens[0].opener = "/bin/sh".to_owned());
    assert_eq!(opener, wrong(EntryPart::Source), "no id");
    assert_eq!(source_changed(|source| source.opens[0].field.clear()), wrong(EntryPart::Source));
    let twice = source_changed(|source| source.opens.extend(source.opens.clone()));
    assert_eq!(twice, wrong(EntryPart::Source));
    let many = source_changed(|source| {
        let one = source.opens[0].clone();
        source.opens = (0..=OPENS_MAX)
            .map(|n| eventfull_pipeline_api::OpensOwned { field: format!("f{n}"), ..one.clone() })
            .collect();
    });
    assert_eq!(many, wrong(EntryPart::Source));
    let inputs = changed(|all| first(all).source = Some(SourceInfoOwned { opens: vec![] }));
    assert_eq!(inputs, wrong(EntryPart::Inputs), "a source with an input");
}

#[test]
fn a_source_asks_the_person_for_each_opener() {
    let asking = |openers: &[&str]| {
        let permission = |opener: &&str| PermissionOwned {
            kind: PermissionKindOwned::Opener((*opener).to_owned()),
            required: false,
            reason: "To show pulses.".to_owned(),
        };
        let all = PipelinesOwned { pipelines: vec![source()], ..pipelines() };
        let shape = ShapeOwned {
            module: "test.pulses".to_owned(),
            label: "Pulses".to_owned(),
            version: "1.0.0".to_owned(),
            licence: "MIT".to_owned(),
            entries: Vec::new(),
            serves: vec![ServedOwned {
                contract: FullVersionOwned {
                    crate_id: CONTRACT.id.to_owned(),
                    version: VersionOwned::new(1, 0, 0),
                },
                wire: CONTRACT.wire,
                about: all.to_ww_bytes_owned().expect("a list that writes"),
            }],
            groups: vec![SettingsGroupOwned {
                id: "test.pulses".to_owned(),
                label: "Pulses".to_owned(),
                model: vec![],
                initial: vec![],
            }],
            needs: NeedsOwned {
                permissions: openers.iter().map(permission).collect(),
                ..NeedsOwned::default()
            },
        };
        let bytes = shape.to_ww_bytes_owned().expect("a shape that writes");
        Pipelines::of(&Shape::read(&bytes).expect("a shape")).map(|_| ())
    };
    assert_eq!(asking(&["test.pulses"]), Ok(()));
    let hidden = Err(EntriesError::Entry { at: 0, part: EntryPart::Source });
    assert_eq!(asking(&[]), hidden, "the person would never be asked");
    assert_eq!(asking(&["test.other"]), hidden);
}
