//! What a view asks another PC for: each byte once for as long as it wants it, and [ReadView::answered] moves when something
//! it lacked came.

use std::sync::Arc;
use std::sync::mpsc::channel;

use eventfull_remote_store::LONG;
use eventfull_store::{ReadView, Store, StoreFiles};
use logweaver_marks::fakes::Collect;
use logweaver_marks::{Drain, Filter, Level, set_filter};

use crate::project::{one_run, packets_id};
use crate::reads::{items, samples};
use crate::{World, here};

/// Calls that asked the other PC for bytes since the last look.
fn asks() -> usize {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    let names = sink.marks.iter().filter_map(|m| logweaver_marks::callsite(m.callsite));
    names.filter(|site| site.name() == "store.remote.ask").count()
}

/// A world whose run is open and whose gate is shut from then on: its items and samples lie in files of their own.
fn shut() -> (World, Store, eventfull_core::RunId) {
    let (w, run) = World::new(one_run);
    let store = w.remote();
    drop(store.opened_run(run).expect("the run opens"));
    set_filter(Filter::up_to(Level::Trace));
    asks();
    w.home.shut();
    (w, store, run)
}

#[test]
fn a_view_asks_for_a_byte_once() {
    let (w, store, run) = shut();
    let (view, other) = (ReadView::new(), ReadView::new());
    let read = |view: &ReadView| here(view.read(|| items(&store, run, packets_id())));
    assert_eq!(read(&view), None);
    assert_ne!(asks(), 0, "it lacks some");
    for _ in 0..3 {
        assert_eq!(read(&view), None);
    }
    assert_eq!(asks(), 0, "they are on their way");
    assert_eq!(read(&other), None);
    assert_ne!(asks(), 0, "another view asks for itself");

    // given up by one, still wanted by the other
    other.renew();
    assert_eq!(read(&view), None);
    assert_eq!(asks(), 0, "the first wants them as before");
    view.renew();
    assert_eq!(read(&view), None);
    assert_ne!(asks(), 0, "what was given up is asked for again");

    w.home.open_gate();
    let got = w.bell.until(|| read(&view));
    assert!(got == items(&w.local(), run, packets_id()).expect("the local read"), "every byte");
}

/// Bytes given up by the view that asked first come for the one that asked second, and it says so.
#[test]
fn bytes_another_view_gave_up_still_come() {
    let (w, store, run) = shut();
    let (first, second) = (ReadView::new(), ReadView::new());
    let read = |view: &ReadView| here(view.read(|| items(&store, run, packets_id())));
    assert_eq!((read(&first), read(&second)), (None, None));
    first.renew();
    drop(first);
    let mut answered = second.answered();
    w.home.open_gate();
    // read again only when the view says that something came
    let got = w.bell.until(|| {
        let now = second.answered();
        (core::mem::replace(&mut answered, now) != now).then(|| read(&second)).flatten()
    });
    assert!(got == items(&w.local(), run, packets_id()).expect("the local read"), "every byte");
}

/// Bytes that came between the look that missed them and the ask for them: their news was told before the view wanted them, so
/// the listeners are told again.
#[test]
fn bytes_that_came_before_the_ask_are_told_once_more() {
    let (w, store, run) = shut();
    let (view, other) = (ReadView::new(), ReadView::new());
    w.home.open_gate();
    w.bell.until(|| here(view.read(|| samples(&store, run))));
    w.home.shut();
    let before = view.answered();

    assert_eq!(here(other.read(|| items(&store, run, packets_id()))), None);
    let (name, range) = w.home.wait_asked(1).swap_remove(0);
    w.home.open_gate();
    w.bell.until(|| here(other.read(|| items(&store, run, packets_id()))));

    // its look, the one of `before`, began before they came
    w.home.shut();
    let file = w.files.open(&w.files.root().join(name)).expect("it is listed");
    let (told, tells) = channel();
    w.files.on_arrival(Arc::new(move || told.send(()).is_ok()));
    drop(view.read(|| file.bring_exact(&[range])));
    assert_ne!(view.answered(), before, "they are here");
    tells.recv_timeout(LONG).expect("the listeners look again");
    w.home.open_gate();
}

#[test]
fn only_the_view_that_lacked_bytes_is_told_of_them() {
    let (w, store, run) = shut();
    let (of_items, of_samples) = (ReadView::new(), ReadView::new());
    assert_eq!(here(of_samples.read(|| samples(&store, run))), None);
    let (file, _) = w.home.wait_asked(1).swap_remove(0);
    assert_eq!(here(of_items.read(|| items(&store, run, packets_id()))), None);
    let (items_before, samples_before) = (of_items.answered(), of_samples.answered());
    w.home.let_files_through(&file);
    w.bell.until(|| (of_samples.answered() != samples_before).then_some(()));
    assert_eq!(of_items.answered(), items_before, "nothing of it came");
    w.home.open_gate();
    w.bell.until(|| (of_items.answered() != items_before).then_some(()));
}

/// What was asked for before the link was lost comes once it is back, and nobody asks for it again.
#[test]
fn what_is_wanted_comes_after_a_lost_link() {
    let (w, store, run) = shut();
    let view = ReadView::new();
    let read = || here(view.read(|| items(&store, run, packets_id())));
    assert_eq!(read(), None);
    w.home.wait_asked(1);
    asks();
    w.home.set_down(true);
    w.bell.until(|| store.link_error());
    w.home.set_down(false);
    w.bell.until(|| store.link_error().is_none().then_some(()));
    let before = view.answered();
    w.home.open_gate();
    w.bell.until(|| (view.answered() != before).then_some(()));
    assert_eq!(asks(), 0, "the first ask holds");
    assert!(w.bell.until(read) == items(&w.local(), run, packets_id()).expect("the local read"), "every byte");
    assert!(w.files.folder().link_error().is_none(), "within {LONG:?}");
}
