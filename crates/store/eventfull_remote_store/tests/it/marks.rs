//! The marks of waits for another PC: an opening over it shows what it asked for, waited for, and that it came.

use std::sync::Arc;

use logweaver_marks::fakes::{Collect, Owned};
use logweaver_marks::{Drain, Filter, Level, set_filter};

use crate::project::{one_run, packets_id};
use crate::reads::items;
use crate::{World, options, shown};

use eventfull_store::{Follow, Marks, ReadWait, Store, StoreOptions};

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

/// The marks named `name`: for each, its start, end and arguments.
fn named(sink: &Collect, name: &str) -> Vec<(u64, u64, Vec<Owned>)> {
    let is_named = |m: &&logweaver_marks::fakes::Kept| logweaver_marks::callsite(m.callsite).is_some_and(|c| c.name() == name);
    let marks = sink.marks.iter().filter(is_named);
    marks
        .map(|m| (m.start.get(), m.end.get(), m.args.iter().map(|(_, v)| v.clone()).collect()))
        .collect()
}

#[test]
fn an_opening_over_another_pc_shows_its_waits() {
    let (w, run) = World::new(one_run);
    set_filter(Filter::up_to(Level::Info));
    // the gate opens once a read of the opening waits, and no block comes before
    w.home.shut();
    let gate = w.home.clone();
    let store = ReadWait::new(Arc::new(move || gate.open_gate())).read(|| w.remote());
    items(&store, run, packets_id()).expect("the packets");
    let sink = drained();
    let waits = named(&sink, "store.remote.wait");
    assert_ne!(waits.len(), 0, "the first blocks are on the other PC");
    for (_, _, args) in &waits {
        assert!(
            matches!(args.as_slice(), [Owned::U64(_), Owned::U64(1..), Owned::Bool(true)]),
            "where, how much, came: {args:?}"
        );
    }
    let opening = named(&sink, "store.project.open");
    let [(start, end, _)] = opening.as_slice() else {
        panic!("one opening: {opening:?}")
    };
    assert!(waits.iter().any(|(from, to, _)| start <= from && to <= end), "the opening of the project waited");
    assert_ne!(named(&sink, "store.remote.came").len(), 0, "what came is told");
}

#[test]
fn a_store_with_marks_off_shows_no_wait() {
    let (w, run) = World::new(one_run);
    set_filter(Filter::up_to(Level::Trace));
    let mut quiet: StoreOptions = options(&w.files);
    quiet.project.marks = Marks::Off;
    let store = Store::open_read(&shown(crate::PROJECT), quiet, Follow::OnRefresh).expect("open");
    items(&store, run, packets_id()).expect("the packets");
    let sink = drained();
    // the thread that brings the bytes serves every store of the folder
    let others = sink.marks.len() - named(&sink, "store.remote.came").len();
    assert_eq!(others, 0, "{:?}", sink.marks);
}
