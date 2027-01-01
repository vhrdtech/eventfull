//! The runs of a job in a store: outputs replaced, taken back and left over, room asked for, and where a job goes on
//! (MOD-20).

use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

use eventfull_core::{
    Actor, ActorId, CallOwned, ClockSpan, EntryRef, FactRef, Pin, ProjectState, RunId, TRACK_ORIGIN_VALUE_MAX, TrackId, TypedItemOwned,
    UserItemOwned,
};
use eventfull_feed::{EventRef, News, Pump, PumpError, ReadItems, Runs as _, WriteItems as _};
use eventfull_feed_api::{Gap, GapCause, HowOwned, Input, Position, RunId as FeedRun};
use eventfull_feed_store::{OutputError, StoreOutput, StoreReader, StoreRuns, StoreSink, StoreTrack};
use eventfull_store::describe::{clock_to_tape, track_def_id};
use eventfull_store::{Aborted, CallHook, CloseAs, HookVerdict, Pressure, Refused, Store, StoreError, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use ww_tape::{DescribeOwned, ItemNum, TrackDefOwned, TrackNum};

use crate::feed::tracks;
use crate::made::{Held, Writing, begin, held, memory};
use crate::source::{arrived, clock, gaps, instants};

/// The person at the app, whose edits Undo takes back.
const PERSON: Actor = Actor { id: ActorId(0), session: 0 };

/// Steps of a recording, and what they write.
const STEPS: i64 = 40;
const EVENTS: u64 = 17 * 40;
const SAMPLES: u64 = 40 * 40;

/// A closed recording in memory.
fn recording() -> (Arc<Store>, Writing) {
    recording_of(&memory())
}

fn recording_of(store: &Arc<Store>) -> (Arc<Store>, Writing) {
    let mut writing = Writing::begin(store);
    (0..STEPS).for_each(|_| writing.step());
    writing.close(CloseAs::Closed);
    (Arc::clone(store), writing)
}

fn open(path: &Path) -> Arc<Store> {
    Arc::new(Store::open(path, StoreOptions::deterministic()).expect("a project file"))
}

/// A folder with a project file, which is opened again as often as a test wants.
fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("scratch");
    let path = dir.path().join("outputs");
    (dir, path)
}

/// Jobs that read `tracks` of `from` and write into `into`, each output a run of its own.
fn jobs(from: &Arc<Store>, tracks: Vec<StoreTrack>, into: &Arc<Store>, name: &'static str) -> StoreRuns {
    let (output, count) = (Arc::clone(into), AtomicU32::new(0));
    let begin = move || Ok(begin(&output, &format!("{name} {}", count.fetch_add(1, Ordering::Relaxed))));
    StoreRuns::new(Arc::clone(from), tracks, Pressure::Everything, begin).with_output(Arc::clone(into))
}

fn stored(run: FeedRun) -> RunId {
    RunId { record: run.record, nonce: run.nonce }
}

fn in_feed(run: RunId) -> FeedRun {
    FeedRun { record: run.record, nonce: run.nonce }
}

/// An output with everything a closed recording has, not ended yet.
fn written(runs: &StoreRuns) -> (FeedRun, StoreOutput) {
    let mut reader = runs.reader().expect("a reader");
    let (run, mut output) = runs.begin().expect("an output");
    let mut cx = Context::from_waker(Waker::noop());
    let mut pump = Pump::default();
    // a pump gives control back now and then
    while pump
        .poll(&mut cx, &mut reader, &mut output)
        .map(|over| over.expect("everything is written"))
        .is_pending()
    {}
    (run, output)
}

/// An output that is whole.
fn whole(runs: &StoreRuns) -> FeedRun {
    let (run, output) = written(runs);
    runs.end(output, &HowOwned::Finished).expect("it closes");
    run
}

/// An output whose job died: nobody ended it.
fn broken(runs: &StoreRuns) -> FeedRun {
    let (run, output) = written(runs);
    drop(output);
    run
}

/// A label that `PERSON` writes.
fn label(store: &Store, text: &str) {
    let put = |id| {
        CallOwned::PutItem(UserItemOwned {
            id,
            anchors: vec![],
            parent: None,
            payload: TypedItemOwned {
                ty: eventfull_core::type_ref_owned("Marker"),
                value: text.as_bytes().to_vec(),
            },
            based_on: None,
            attachments: vec![],
        })
    };
    store.call_made_as(PERSON, |_, id: EntryRef| Ok::<_, Infallible>(put(id))).expect("a label");
}

fn labels(store: &Store) -> Vec<Vec<u8>> {
    store.project().state().items.into_values().map(|item| item.payload.value).collect()
}

/// The runs shown over `track`.
fn shown(store: &Store, track: TrackId) -> Vec<RunId> {
    store.layers(track).iter().map(|layer| layer.run).collect()
}

fn is_hidden(store: &Store, run: FeedRun) -> bool {
    store.run_state(stored(run)).expect("a run of the store").hidden
}

/// What `run` takes, track by track.
fn bytes_of(store: &Store, run: FeedRun) -> u64 {
    let run = stored(run);
    let held = store.read_run(run).expect("it reads");
    let described = store.described(run).expect("it is described");
    let of = |def: &TrackDefOwned| held.track_bytes(track_def_id(def)).expect("its bytes").disk.expect("in a file");
    described.tracks.values().map(of).sum()
}

/// Everything `reader` has now.
fn now(reader: &mut StoreReader) -> Vec<News> {
    let mut cx = Context::from_waker(Waker::noop());
    let next = || match reader.poll_next(&mut cx) {
        Poll::Ready(news) => news.expect("the store reads"),
        Poll::Pending => None,
    };
    std::iter::from_fn(next).collect()
}

/// How many items came of track `number`.
fn came(news: &[News], number: u32) -> u64 {
    let of = |n: &News| match n {
        News::Events(b) if b.track.get() == number => b.items.len() as u64,
        News::Samples(b) if b.track.get() == number => b.len() as u64,
        _ => 0,
    };
    news.iter().map(of).sum()
}

fn at(track: u32, run: RunId, next_item: u64) -> Position {
    Position {
        track: TrackNum::new(track),
        run: in_feed(run),
        next_item: ItemNum::new(next_item),
        known_to: None,
    }
}

/// Notes who changes the project, and whether one of two runs was shown over a track before each change.
struct Watch {
    track: TrackId,
    runs: [RunId; 2],
    seen: Mutex<Vec<(ActorId, bool)>>,
}

impl CallHook for Watch {
    fn check(&self, _: &CallOwned, actor: Actor, state: &ProjectState) -> HookVerdict {
        let is_shown = state
            .puts
            .iter()
            .any(|(at, put): (&FactRef, _)| self.runs.contains(&at.run) && put.tracks.contains(&self.track));
        self.seen.lock().expect("no panic held it").push((actor.id, is_shown));
        HookVerdict::Accept
    }
}

#[test]
fn a_replaced_run_is_hidden_its_bytes_count_and_no_undo_shows_it() {
    let (from, input) = recording();
    let (_dir, path) = project();
    let into = open(&path);
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let (old, new) = (whole(&runs), whole(&runs));
    label(&into, "before");
    into.set_current(stored(old)).expect("the person shows the first output");
    label(&into, "after");
    assert_eq!(shown(&into, input.events), [stored(old)]);
    assert_eq!(runs.hidden_bytes().expect("counted"), Bytes::new(0), "nothing is hidden yet");
    let bytes = bytes_of(&into, old);
    assert!(bytes > 0, "it holds something");

    runs.replace(&[old], &[new]).expect("replaced");
    let only_new = |when: &str| {
        assert!(is_hidden(&into, old) && !is_hidden(&into, new), "{when}");
        for track in [input.events, input.iq] {
            assert_eq!(shown(&into, track), [stored(new)], "{when}");
        }
    };
    only_new("replaced");
    assert_eq!(runs.hidden_bytes().expect("counted"), Bytes::new(bytes), "what a compact would free");
    let state = into.project().state();
    runs.replace(&[old], &[new]).expect("done already");
    assert_eq!(into.project().state(), state, "the same call again changes nothing");

    into.undo().expect("the second label goes");
    assert_eq!(labels(&into), [b"before".to_vec()]);
    only_new("after an Undo of something else");
    into.undo().expect("the first label goes: no step is about the replaced run");
    assert_eq!(labels(&into).len(), 0);
    only_new("after the next Undo");
    let nothing = into.undo();
    assert!(
        matches!(nothing, Err(StoreError::Refused(Refused::NothingToUndo))),
        "replacing is no step: {nothing:?}"
    );

    let compacted = into.compact().expect("a compact");
    assert_eq!(compacted.runs, [stored(old)]);
    assert_eq!(runs.hidden_bytes().expect("counted"), Bytes::new(0), "its bytes are gone");
}

#[test]
fn while_a_run_is_replaced_one_of_the_two_is_always_shown() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let (old, new) = (whole(&runs), whole(&runs));
    into.set_current(stored(old)).expect("shown");
    let watch = Arc::new(Watch {
        track: input.events,
        runs: [stored(old), stored(new)],
        seen: Mutex::default(),
    });
    let hook: Arc<dyn CallHook> = Arc::<Watch>::clone(&watch);
    into.project().set_hook(Some(hook));
    runs.replace(&[old], &[new]).expect("replaced");
    into.project().set_hook(None);
    let seen = watch.seen.lock().expect("no panic held it");
    assert!(seen.len() >= 3, "put, taken off, hidden: {seen:?}");
    assert!(seen.iter().all(|(_, is_shown)| *is_shown), "before each change one was shown: {seen:?}");
    assert!(seen.iter().all(|(actor, _)| *actor != PERSON.id), "no change is the person's: {seen:?}");
    assert_eq!(shown(&into, input.events), [stored(new)]);
}

/// Ticks `from..to` on the clock that `run` counts `track` by.
fn ticks(store: &Store, run: FeedRun, track: TrackId, (from, to): (i64, i64)) -> ClockSpan {
    let extent = store.timeline().expect("a timeline").run_extent(stored(run), track).expect("it reads");
    let span = TickSpan::new(Tick(from), Tick(to)).expect("in order");
    ClockSpan { span, ..extent.expect("it has items") }
}

/// The pins over `track`, oldest first.
fn pins(store: &Store, track: TrackId) -> Vec<(RunId, Option<TickSpan>)> {
    let pins = store.layers(track).into_iter().filter(|layer| layer.put().is_none());
    pins.map(|layer| (layer.run, layer.range.map(|range| range.span))).collect()
}

#[test]
fn a_run_that_the_person_put_over_the_old_one_stays_in_view() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let (old, new, chosen) = (whole(&runs), whole(&runs), whole(&runs));
    into.set_current(stored(old)).expect("shown");
    into.set_current(stored(chosen)).expect("the person chose another");
    runs.replace(&[old], &[new]).expect("replaced");
    assert!(is_hidden(&into, old));
    assert_eq!(shown(&into, input.events), [stored(chosen)], "the old one was not in view");
    assert_eq!(shown(&into, input.iq), [stored(chosen)]);
}

#[test]
fn a_correction_stays_above_the_new_output() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let (old, new, correction) = (whole(&runs), whole(&runs), whole(&runs));
    into.set_current(stored(old)).expect("shown");
    let range = ticks(&into, correction, input.events, (100, 200));
    into.put(stored(correction), &[input.events], Some(range), Aborted::Refuse)
        .expect("over a part of it");
    runs.replace(&[old], &[new]).expect("replaced");
    let layers = into.layers(input.events);
    let of: Vec<_> = layers.iter().map(|layer| (layer.run, layer.range.map(|range| range.span))).collect();
    assert_eq!(of, [(stored(new), None), (stored(correction), Some(range.span))]);
    assert!(layers.iter().all(|layer| !layer.concurrent), "their order is known");
    assert_eq!(shown(&into, input.iq), [stored(new)], "it is over the events only");
    into.undo().expect("the person's own step is not in the way");
    assert!(is_hidden(&into, old) && !is_hidden(&into, new));
}

#[test]
fn a_run_pinned_twice_is_replaced_and_taken_back() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let (old, new) = (whole(&runs), whole(&runs));
    let pin = |run: FeedRun, span| {
        let range = Some(ticks(&into, run, input.events, span));
        into.call(CallOwned::Pin(Pin { track: input.events, run: stored(run), range })).expect("pinned");
    };
    pin(old, (100, 200));
    pin(old, (300, 400));
    runs.replace(&[old], &[new]).expect("replaced");
    assert!(is_hidden(&into, old));
    let span = TickSpan::new(Tick(300), Tick(400));
    assert_eq!(pins(&into, input.events), [(stored(new), span)], "over the range pinned last");

    let other = whole(&runs);
    pin(other, (100, 200));
    pin(other, (300, 400));
    runs.take_back(other).expect("taken back");
    assert!(is_hidden(&into, other));
    assert_eq!(pins(&into, input.events), [(stored(new), span)]);
}

/// Lets no run be hidden.
struct KeepsRuns;

impl CallHook for KeepsRuns {
    fn check(&self, call: &CallOwned, _: Actor, _: &ProjectState) -> HookVerdict {
        match call {
            CallOwned::DeleteRun(_) => HookVerdict::Veto("every run stays"),
            _ => HookVerdict::Accept,
        }
    }
}

#[test]
fn a_replacement_that_is_refused_midway_changes_nothing() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let (old, new) = (whole(&runs), whole(&runs));
    into.set_current(stored(old)).expect("shown");
    let range = Some(ticks(&into, old, input.events, (100, 200)));
    into.call(CallOwned::Pin(Pin { track: input.events, run: stored(old), range })).expect("pinned");
    let before = (into.layers(input.events).len(), pins(&into, input.events));
    into.project().set_hook(Some(Arc::new(KeepsRuns)));
    runs.replace(&[old], &[new]).expect_err("the app keeps the old run");
    runs.take_back(old).expect_err("the same");
    into.project().set_hook(None);
    assert!(!is_hidden(&into, old) && !is_hidden(&into, new));
    assert_eq!(shown(&into, input.iq), [stored(old)]);
    assert_eq!(shown(&into, input.events), [stored(old), stored(old)], "its put and its pin");
    assert_eq!((into.layers(input.events).len(), pins(&into, input.events)), before);
    runs.replace(&[old], &[new]).expect("nothing is in the way of a later one");
    assert_eq!(shown(&into, input.iq), [stored(new)]);
}

/// Whether a task was woken.
#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// An output with what a live input has now. Its job died.
fn died(runs: &StoreRuns) -> FeedRun {
    let mut reader = runs.reader().expect("a reader");
    let (run, mut output) = runs.begin().expect("an output");
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut pump = Pump::default();
    loop {
        let polled = pump.poll(&mut Context::from_waker(&waker), &mut reader, &mut output);
        assert!(polled.is_pending(), "the input is live: {polled:?}");
        if !woken.0.swap(false, Ordering::Relaxed) {
            break;
        }
    }
    runs.end(output, &HowOwned::Failed("the program died".into())).expect("it closes");
    run
}

/// The starts of the events in view.
fn events_shown(store: &Store, track: TrackId) -> Vec<i64> {
    let track = store.timeline().expect("a timeline").track(track).expect("a track");
    track.items(None).expect("it reads").items.iter().map(|item| item.start).collect()
}

#[test]
fn the_parts_of_a_job_that_went_on_are_all_shown_and_all_replaced() {
    let from = memory();
    let mut input = Writing::begin(&from);
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    (0..STEPS / 2).for_each(|_| input.step());
    let first = died(&runs);
    let done = held(&into, stored(first), (input.events, input.iq));
    let events = u64::try_from(done.events.len()).expect("small");
    let samples = u64::try_from(done.samples.iter().map(|(_, values)| values.len()).sum::<usize>()).expect("small") / 2;
    assert!(events > 0 && samples > 0, "it wrote something of both");
    (0..STEPS / 2).for_each(|_| input.step());
    input.close(CloseAs::Closed);
    let last = whole(&runs.after(&[at(7, input.run, events), at(3, input.run, samples)]).expect("goes on there"));
    let again = [whole(&runs), whole(&runs)];

    into.set_current(stored(again[0])).expect("shown");
    let all = events_shown(&into, input.events);
    assert_eq!(all.len(), usize::try_from(EVENTS).expect("small"));
    runs.replace(&[again[0]], &[last, first]).expect_err("the last part was cut short");
    runs.replace(&[again[0]], &[first, last]).expect("replaced");
    assert!(is_hidden(&into, again[0]));
    for track in [input.events, input.iq] {
        assert_eq!(shown(&into, track), [stored(first), stored(last)]);
    }
    assert_eq!(events_shown(&into, input.events), all, "every item once, those before the death too");

    runs.replace(&[first, last], &[again[1]]).expect("replaced");
    assert!(is_hidden(&into, first) && is_hidden(&into, last), "no part is left beside it");
    for track in [input.events, input.iq] {
        assert_eq!(shown(&into, track), [stored(again[1])]);
    }
}

#[test]
fn an_output_that_is_not_whole_replaces_nothing() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let old = whole(&runs);
    into.set_current(stored(old)).expect("shown");
    let (failed, output) = written(&runs);
    runs.replace(&[old], &[failed]).expect_err("it is still written");
    runs.end(output, &HowOwned::Failed("no luck".into())).expect("closes");
    runs.replace(&[old], &[failed]).expect_err("it was cut short");
    runs.replace(&[old], &[old]).expect_err("itself");
    assert!(!is_hidden(&into, old));
    assert_eq!(shown(&into, input.events), [stored(old)], "nothing changed");
}

#[test]
fn an_output_is_taken_back_once_nobody_writes_it() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline");
    let (run, output) = written(&runs);
    runs.take_back(run).expect_err("it is written");
    assert!(into.is_run_open(stored(run)), "and goes on");
    runs.end(output, &HowOwned::Cancelled).expect("closes");
    runs.take_back(run).expect("taken back");
    assert!(is_hidden(&into, run));
    runs.take_back(run).expect("the same again");
    let unknown = FeedRun { record: [9; 16], nonce: 9 };
    runs.take_back(unknown).expect_err("no such run");
}

#[test]
fn what_an_attachment_left_over_is_found_also_after_the_project_was_opened_again() {
    let from = memory();
    let (_, input) = recording_of(&from);
    let other_input = {
        let mut writer = begin(&from, "another recording");
        writer.add_clock(&clock(1, "host")).expect("a clock");
        let def = instants(1, "events");
        drop(crate::source::add(&mut writer, &def));
        let track = crate::source::sent(&writer, 7, &def);
        writer.close(CloseAs::Closed).expect("closes");
        track
    };
    let (_dir, path) = project();
    let made = |into: &Arc<Store>| {
        let near = |name| jobs(&from, tracks(&input), into, name);
        [
            near("one").of_attachment("spectrum"),
            near("two").of_attachment("decoder"),
            jobs(&from, vec![other_input], into, "three").of_attachment("spectrum"),
            near("four"),
        ]
    };
    let left = |runs: &StoreRuns| runs.left_over().expect("listed");

    let into = open(&path);
    let [spectrum, decoder, elsewhere, nameless] = made(&into);
    let (first, output) = written(&spectrum);
    assert!(left(&spectrum).is_empty(), "it is still written");
    drop(output);
    let _ended = whole(&spectrum);
    let (cut, output) = written(&spectrum);
    spectrum.end(output, &HowOwned::Failed("no luck".into())).expect("closes");
    let (second, third, fourth) = (broken(&spectrum), broken(&decoder), broken(&elsewhere));
    broken(&nameless);
    let check = |[spectrum, decoder, elsewhere, nameless]: &[StoreRuns; 4], when: &str| {
        assert_eq!(left(spectrum), [first, second], "{when}: its own, oldest first");
        assert_eq!(left(decoder), [third], "{when}");
        assert_eq!(left(elsewhere), [fourth], "{when}: those over its own input");
        assert!(left(nameless).is_empty(), "{when}: nobody named it");
    };
    let all = [spectrum, decoder, elsewhere, nameless];
    check(&all, "before the app ended");
    into.project().flush().expect("on its way to the file");
    drop((all, into));

    let into = open(&path);
    let all = made(&into);
    check(&all, "at the next start");
    all[0].take_back(first).expect("dropped");
    assert_eq!(left(&all[0]), [second]);
    assert!(is_hidden(&into, first) && !is_hidden(&into, cut), "one that was ended stays");
    drop((all, into));

    let into = open(&path);
    assert_eq!(left(&made(&into)[0]), [second], "it stays dropped");
}

#[test]
fn a_run_that_nobody_ended_is_taken_back_in_the_same_process() {
    let (from, input) = recording();
    let (_dir, path) = project();
    let into = open(&path);
    let runs = jobs(&from, tracks(&input), &into, "pipeline").of_attachment("spectrum");
    let run = broken(&runs);
    assert!(into.is_run_open(stored(run)));
    runs.take_back(run).expect("ended, then hidden");
    assert!(is_hidden(&into, run) && !into.is_run_open(stored(run)));
    drop((runs, into));
    assert!(is_hidden(&open(&path), run), "also for the next start");
}

#[test]
fn an_attachment_without_a_usable_name_begins_no_output() {
    let (from, input) = recording();
    let into = memory();
    let named = |name: String| jobs(&from, tracks(&input), &into, "pipeline").of_attachment(name);
    for name in [String::new(), "n".repeat(TRACK_ORIGIN_VALUE_MAX + 1)] {
        assert!(named(name).begin().is_err());
    }
    assert!(into.project().state().runs.is_empty(), "no run is left of it");
    let longest = named("n".repeat(TRACK_ORIGIN_VALUE_MAX));
    let run = broken(&longest);
    assert_eq!(longest.left_over().expect("listed"), [run]);
}

/// The run that numbered the items of a copy first.
const FIRST: RunId = RunId { record: [3; 16], nonce: 41 };

/// A copy of [FIRST] that is being written, with the definition of its track.
fn live_copy(store: &Store) -> (StoreSink, TrackDefOwned) {
    let def = instants(1, "events");
    let input = Input {
        track: def.number,
        run: in_feed(FIRST),
        first_item: ItemNum::ZERO,
        by_module: false,
    };
    let mut sink = StoreSink::for_app(begin(store, "copy"), &[input]).expect("a sink");
    sink.define(&DescribeOwned::Clock(clock_to_tape(1, &clock(1, "host")))).expect("the clock");
    let owner = FIRST.to_tape().0;
    sink.define(&DescribeOwned::Track(TrackDefOwned { owner, ..def.clone() })).expect("the track");
    (sink, def)
}

/// Writes items `items` of the first run, each with its number as its payload.
fn write(sink: &mut StoreSink, items: std::ops::Range<i64>) {
    for i in items {
        let (start, payload) = (Tick(i * 10), i.to_le_bytes());
        let item = EventRef { start, end: start, flags: 0, payload: &payload, relations: &[] };
        sink.push(TrackNum::new(1), item).expect("an item");
    }
}

fn leave_out(sink: &mut StoreSink, first_item: u64, items: u64, cause: GapCause) {
    let first_item = ItemNum::new(first_item);
    sink.gap(Gap { track: TrackNum::new(1), first_item, items, cause }).expect("a gap");
}

#[test]
fn a_job_over_a_live_copy_goes_on_at_the_item_of_the_first_run() {
    let store = memory();
    let (mut sink, def) = live_copy(&store);
    write(&mut sink, 0..20);
    leave_out(&mut sink, 20, 5, GapCause::Damaged);
    write(&mut sink, 25..30);
    let track = StoreTrack {
        number: TrackNum::new(7),
        run: sink.writer().id(),
        id: track_def_id(&def),
        first_item: ItemNum::ZERO,
        known_to: None,
    };
    let runs = jobs(&store, vec![track], &store, "pipeline");
    assert_eq!(runs.inputs().expect("inputs")[0].run, in_feed(FIRST), "whose numbers a position names");
    assert!(runs.tracks().expect("tracks")[0].live);
    for next in 0..=30 {
        let from = i64::try_from(next).expect("small");
        let after = runs.after(&[at(7, FIRST, next)]).expect("goes on there");
        let news = now(&mut after.reader().expect("a reader"));
        let rest: Vec<i64> = (from.min(20)..20).chain(from.max(25)..30).collect();
        assert_eq!(arrived(&news, 7), rest, "from {next} on");
        let hole = if next < 25 {
            vec![(next.max(20), 25 - next.max(20), GapCause::Damaged)]
        } else {
            vec![]
        };
        assert_eq!(gaps(&news, 7), hole, "from {next} on");
    }

    // the copy grows on, with another hole
    let after = runs.after(&[at(7, FIRST, 28)]).expect("goes on there");
    let mut reader = after.reader().expect("a reader");
    assert_eq!(arrived(&now(&mut reader), 7), [28, 29]);
    write(&mut sink, 30..37);
    leave_out(&mut sink, 37, 3, GapCause::TooLarge);
    write(&mut sink, 40..43);
    let news = now(&mut reader);
    assert_eq!(arrived(&news, 7), (30..37).chain(40..43).collect::<Vec<_>>());
    assert_eq!(gaps(&news, 7), [(37, 3, GapCause::TooLarge)]);

    assert!(runs.after(&[at(7, track.run, 28)]).is_err(), "the copy did not number them");
    assert!(runs.after(&[at(8, FIRST, 28)]).is_err(), "no such track goes in");
}

#[test]
fn going_on_keeps_what_the_job_was_given() {
    let (from, input) = recording();
    let into = memory();
    let runs = jobs(&from, tracks(&input), &into, "pipeline").of_attachment("spectrum");
    let run = broken(&runs.after(&[at(7, input.run, 17)]).expect("goes on there"));
    assert_eq!(runs.left_over().expect("listed"), [run], "in the same store, for the same attachment");

    let full = jobs(&from, tracks(&input), &into, "another").of_attachment("spectrum").with_room(|_| false);
    let after = full.after(&[at(7, input.run, 17)]).expect("goes on there");
    let (_, mut output) = after.begin().expect("an output");
    let refused = output.define(&DescribeOwned::Clock(clock_to_tape(1, &clock(1, "host"))));
    assert!(matches!(refused, Err(OutputError::NoRoom { .. })), "the room is still asked for: {refused:?}");
}

#[test]
fn the_newest_item_of_each_track_is_told_while_it_is_written_and_after() {
    let store = memory();
    let mut input = Writing::begin(&store);
    let runs = jobs(&store, tracks(&input), &store, "pipeline");
    assert!(runs.newest().expect("told").is_empty(), "no item yet");
    let both = |step: i64| {
        [
            (TrackNum::new(7), Tick((17 * step - 1) * 10)),
            (TrackNum::new(3), Tick((40 * step - 1) * 8)),
        ]
    };
    // up to where the samples have their break; chunks are sealed on the way
    for step in 1..=9 {
        input.step();
        assert_eq!(runs.newest().expect("told"), both(step), "after step {step}");
    }
    input.close(CloseAs::Closed);
    assert_eq!(runs.newest().expect("told"), both(9), "closed");
}

/// Room for `max` bytes, and how often it was asked for.
fn room(max: u64) -> (Arc<AtomicU64>, Arc<AtomicU32>, impl Fn(Bytes<u64>) -> bool + Send + Sync + 'static) {
    let (left, asked) = (Arc::new(AtomicU64::new(max)), Arc::new(AtomicU32::new(0)));
    let (l, a) = (Arc::clone(&left), Arc::clone(&asked));
    let may_write = move |bytes: Bytes<u64>| {
        a.fetch_add(1, Ordering::Relaxed);
        l.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(bytes.get())).is_ok()
    };
    (left, asked, may_write)
}

#[test]
fn without_room_the_job_fails_and_what_was_written_stays() {
    let (from, input) = recording();
    let ids = (input.events, input.iq);
    let all: Held = held(&from, input.run, ids);
    // whatever the end says: a job whose last write was refused is not whole
    for how in [HowOwned::Failed("the writer failed".into()), HowOwned::Finished] {
        let into = memory();
        let (left, asked, may_write) = room(20_000);
        let runs = jobs(&from, tracks(&input), &into, "pipeline").with_room(may_write);
        let mut reader = runs.reader().expect("a reader");
        let (run, mut output) = runs.begin().expect("an output");
        let mut cx = Context::from_waker(Waker::noop());
        let mut pump = Pump::default();
        let error = loop {
            match pump.poll(&mut cx, &mut reader, &mut output) {
                Poll::Ready(Err(PumpError::Write(error))) => break error,
                Poll::Ready(over) => panic!("it ended without the error: {over:?}"),
                Poll::Pending => {}
            }
        };
        assert!(matches!(error, OutputError::NoRoom { bytes } if bytes.get() > 0), "{error:?}");

        // room that comes back does not hide what is missing
        left.store(u64::MAX, Ordering::Relaxed);
        let times = asked.load(Ordering::Relaxed);
        let item = EventRef {
            start: Tick(1 << 40),
            end: Tick(1 << 40),
            flags: 0,
            payload: &[],
            relations: &[],
        };
        assert!(matches!(output.push(TrackNum::new(7), item), Err(OutputError::NoRoom { .. })));
        assert!(matches!(output.end(TrackNum::new(7), &HowOwned::Finished), Err(OutputError::NoRoom { .. })));
        assert_eq!(asked.load(Ordering::Relaxed), times, "the app is not asked again");

        runs.end(output, &how).expect("the run closes");
        let state = into.run_state(stored(run)).expect("a run");
        assert!(state.is_closed() && state.aborted, "cut short: {how:?}");
        assert!(state.abort.as_deref().is_some_and(|why| why.contains("no room")), "and why: {:?}", state.abort);
        let kept = held(&into, stored(run), ids);
        let samples = |held: &Held| held.samples.iter().flat_map(|(_, values)| values.clone()).collect::<Vec<i16>>();
        assert!(all.events.starts_with(&kept.events) && samples(&all).starts_with(&samples(&kept)), "the first ones");
        let count = kept.events.len() + samples(&kept).len();
        assert!(count > 0 && count < all.events.len() + samples(&all).len(), "some, not all: {count}");
    }
}

#[test]
fn with_room_everything_is_written_and_all_of_it_was_asked_for() {
    let (from, input) = recording();
    let into = memory();
    let (left, asked, may_write) = room(u64::MAX);
    let runs = jobs(&from, tracks(&input), &into, "pipeline").with_room(may_write);
    let run = whole(&runs);
    let ids = (input.events, input.iq);
    let all = held(&from, input.run, ids);
    assert_eq!(held(&into, stored(run), ids), all);
    let payloads: usize = all.events.iter().map(|(.., payload)| payload.len()).sum();
    let least = u64::try_from(payloads).expect("small") + SAMPLES * 4;
    let told = u64::MAX - left.load(Ordering::Relaxed);
    assert!(told >= least, "{told} bytes asked for, {least} came");
    assert!(asked.load(Ordering::Relaxed) > 2, "before each write, not once");
}

#[test]
fn pruned_items_are_a_gap_with_their_count_also_where_a_job_goes_on() {
    let (_dir, path) = project();
    let store = open(&path);
    let mut input = Writing::begin_apart(&store, "recording");
    (0..STEPS).for_each(|_| input.step());
    input.close(CloseAs::Closed);
    for track in [input.events, input.iq] {
        store.prune_track(input.run, track).expect("pruned");
    }
    let runs = jobs(&store, tracks(&input), &store, "pipeline");
    let news = now(&mut runs.reader().expect("a reader"));
    assert_eq!(gaps(&news, 7), [(0, EVENTS, GapCause::Removed)]);
    assert_eq!(gaps(&news, 3), [(0, SAMPLES, GapCause::Removed)]);

    let after = runs.after(&[at(7, input.run, 100), at(3, input.run, 1)]).expect("goes on there");
    let news = now(&mut after.reader().expect("a reader"));
    assert_eq!(gaps(&news, 7), [(100, EVENTS - 100, GapCause::Removed)]);
    assert_eq!(gaps(&news, 3), [(1, SAMPLES - 1, GapCause::Removed)]);
    assert_eq!((came(&news, 7), came(&news, 3)), (0, 0), "none of them comes");
}
