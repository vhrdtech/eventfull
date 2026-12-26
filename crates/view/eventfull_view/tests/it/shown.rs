//! Tracks of a closed project shown by what a host answers (TL-375).

use std::sync::{Arc, Mutex};

use eventfull_core::TrackId;
use eventfull_datagen::bundled;
use eventfull_look::LookOwned;
use eventfull_show_api::{ShownBatchOwned, ShownItemOwned, SummaryOwned};
use eventfull_view::decode::{CellValue, Cells, Decoders, ShowAsk, ShowHost, ShowReply, ShowWhat, ShownBy};

use crate::run_look::{MSGS, Project, bytes, def, full, kept, labels};

/// Labels each item with its level, a field read by its name in the event table, as a script would.
struct ByField {
    name: &'static str,
    /// The paths of the types it was given.
    types: Mutex<Vec<String>>,
}

impl ByField {
    fn named(name: &'static str) -> Self {
        Self { name, types: Mutex::default() }
    }
}

impl ShowHost for ByField {
    fn ask(&self, ask: ShowAsk, reply: ShowReply) {
        let ty = ask.of.ty.as_ref().expect("the track names a type");
        assert!(ask.of.bundle.is_some(), "the run holds the type's definitions");
        self.types.lock().expect("kept").push(ty.path.clone());
        let ShowWhat::Items(batch) = ask.what else {
            return reply.summary(SummaryOwned::default());
        };
        let items = batch.items.iter().map(|item| {
            let mut cells = Cells::default();
            ask.of.plain.cells(&item.payload, item.flags, &mut cells);
            let level = cells.iter().find_map(|cell| match cell.value {
                CellValue::Number(level) if cell.name == self.name => Some(level),
                _ => None,
            });
            ShownItemOwned::of(format!("{} %", level.unwrap_or_default() * 100.0))
        });
        reply.items(ShownBatchOwned { items: items.collect() });
    }
}

/// The id of the track with the key `key`. It closes the file again: a decoder of the project opens it.
fn track_id(project: &Project, key: u64) -> TrackId {
    let (_store, described) = project.read();
    eventfull_store::describe::track_def_id(def(&described, key))
}

#[test]
fn one_track_is_shown_by_its_host_and_the_others_as_before() {
    let project = Project::new(2, &[]);
    let host = Arc::new(ByField::named("level"));
    let by = ShownBy::new(Arc::clone(&host) as Arc<dyn ShowHost>, || {});
    let track = track_id(&project, 2);
    let mut decoders = Decoders::default();
    let before = labels(&project.decoder(&decoders, 1), &bytes(&MSGS[0]));
    decoders.show_track(track, by.clone());
    let [first, second] = [1, 2].map(|key| labels(&project.decoder(&decoders, key), &bytes(&MSGS[0])));
    assert_eq!(first, before);
    assert_eq!(second, ["25 %"]);
    assert_eq!(*host.types.lock().expect("kept"), [bundled::type_ref().path]);
    assert_eq!(decoders.answered(), 1);

    // an app makes its decoders again: what was answered stays
    let mut decoders = Decoders::default();
    decoders.show_track(track, by);
    assert_eq!(labels(&project.decoder(&decoders, 2), &bytes(&MSGS[0])), ["25 %"]);
    assert_eq!(decoders.answered(), 1);
}

#[test]
fn a_host_goes_before_the_look_and_leaves_it_after_a_failure() {
    let project = Project::new(1, &[kept(1, 0, full()), kept(2, 0, LookOwned::line("{level}"))]);
    let track = track_id(&project, 1);
    let shown = |by: ShownBy| {
        let mut decoders = Decoders::default();
        decoders.show_track(track, by);
        let d = project.decoder(&decoders, 1);
        (labels(&d, &bytes(&MSGS[0])), d.fault())
    };
    // the look names the column
    let by_field = ShownBy::new(Arc::new(ByField::named("Level")), || {});
    assert_eq!(shown(by_field), (vec!["25 %".to_owned()], None));
    let (by_look, fault) = shown(ShownBy::unready("it failed"));
    assert_eq!(by_look, ["Standard(5) at 0.25", "5"], "what shows it otherwise");
    assert_eq!(fault.as_deref(), Some("it failed"));
}
