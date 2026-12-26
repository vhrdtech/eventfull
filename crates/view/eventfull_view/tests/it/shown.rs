//! Tracks of a closed project shown by what a host answers (TL-375).

use std::sync::{Arc, Mutex};

use eventfull_datagen::bundled;
use eventfull_look::LookOwned;
use eventfull_show_api::{ShownBatchOwned, ShownItemOwned, SummaryOwned};
use eventfull_view::decode::{CellValue, Cells, Decoders, ShowAsk, ShowHost, ShowReply, ShowWhat, ShownBy};

use crate::run_look::{MSGS, Project, bytes, def, full, kept, labels};

/// Labels each item with its field `level`, read by name as a script would. Keeps the paths of the types it was given.
#[derive(Default)]
struct ByField(Mutex<Vec<String>>);

impl ShowHost for ByField {
    fn ask(&self, ask: ShowAsk, reply: ShowReply) {
        let ty = ask.of.ty.as_ref().expect("the track names a type");
        assert!(ask.of.bundle.is_some(), "the run holds the type's definitions");
        self.0.lock().expect("kept").push(ty.path.clone());
        let ShowWhat::Items(batch) = ask.what else {
            return reply.summary(SummaryOwned::default());
        };
        let items = batch.items.iter().map(|item| {
            let mut cells = Cells::default();
            ask.of.plain.cells(&item.payload, item.flags, &mut cells);
            let level = cells.iter().find_map(|cell| match (cell.name, cell.value) {
                ("level", CellValue::Number(level)) => Some(level),
                _ => None,
            });
            ShownItemOwned::of(format!("{} %", level.unwrap_or_default() * 100.0))
        });
        reply.items(ShownBatchOwned { items: items.collect() });
    }
}

#[test]
fn one_track_is_shown_by_its_host_and_the_others_as_before() {
    let project = Project::new(2, &[]);
    let host = Arc::new(ByField::default());
    let by = ShownBy::new(Arc::clone(&host) as Arc<dyn ShowHost>, || {});
    let (_store, described) = project.read();
    let track = eventfull_store::describe::track_def_id(def(&described, 2));
    let mut decoders = Decoders::default();
    let before = labels(&project.decoder(&decoders, 1), &bytes(&MSGS[0]));
    decoders.show_track(track, by.clone());
    let [first, second] = [1, 2].map(|key| labels(&project.decoder(&decoders, key), &bytes(&MSGS[0])));
    assert_eq!(first, before);
    assert_eq!(second, ["25 %"]);
    assert_eq!(*host.0.lock().expect("kept"), [bundled::type_ref().path]);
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
    let (_store, described) = project.read();
    let track = eventfull_store::describe::track_def_id(def(&described, 1));
    let shown = |by: ShownBy| {
        let mut decoders = Decoders::default();
        decoders.show_track(track, by);
        let d = project.decoder(&decoders, 1);
        (labels(&d, &bytes(&MSGS[0])), d.fault())
    };
    assert_eq!(shown(ShownBy::new(Arc::new(ByField::default()), || {})), (vec!["25 %".to_owned()], None));
    let (by_look, fault) = shown(ShownBy::unready("it failed"));
    assert_eq!(by_look, ["Standard(5) at 0.25", "5"], "what shows it otherwise");
    assert_eq!(fault.as_deref(), Some("it failed"));
}
