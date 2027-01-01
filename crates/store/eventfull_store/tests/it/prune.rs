//! A track of a closed run pruned (CORE-133): its stream file removed, its head kept in the project file, its
//! summaries read and its items a named hole; every other byte, track and run as before; a follower sees it; a crash
//! at any step leaves the track whole or pruned.

use std::path::{Path, PathBuf};

use eventfull_core::{Refusal, RunId, TrackId};
use eventfull_store::{
    CloseAs, EventItem, EventsOptions, Follow, HoleWhy, MergedColumns, Refused, RunOptions, RunRefused, Store, StoreError, StoreOptions,
    TrackState, default_codec,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Magnitude, Ratio64};
use ww_tape::{Element, SampleShape, TrackDefOwned};

use crate::common::{self, HOST, Layer};
use crate::series::{series_track, wave_i32};

/// Ticks per sample.
const PERIOD: i64 = 1000;
const SAMPLES: usize = 20_000;
const SAMPLES_I64: i64 = 20_000;
fn in_own_chain() -> EventsOptions {
    EventsOptions { window: None, chain: common::own_events() }
}

pub(crate) fn volts() -> TrackDefOwned {
    series_track(
        10,
        1,
        "adc.v",
        SampleShape::scalar(ww_tape::ElementDesc::of(Element::I32)),
        Ratio64::new(PERIOD.unsigned_abs(), 1).expect("positive"),
        Magnitude::pow10(-3),
    )
}

pub(crate) fn packets() -> TrackDefOwned {
    common::track(1, 1, "packets", "a", eventfull_core::EventsDef { ends: eventfull_core::Ends::Spans, flags: true })
}

pub(crate) fn notes() -> TrackDefOwned {
    common::track(2, 1, "notes", "a", eventfull_core::EventsDef::INSTANTS)
}

pub(crate) fn id(def: &TrackDefOwned) -> TrackId {
    eventfull_store::describe::track_def_id(def)
}

fn span(a: i64, b: i64) -> TickSpan {
    TickSpan::new(Tick(a), Tick(b)).expect("ordered")
}

fn options() -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = 64;
    o.window = 0;
    o
}

/// Item `i` of the packets track.
fn packet(i: u64) -> EventItem {
    let start = 1_000 * i.cast_signed();
    EventItem {
        ordinal: i,
        start,
        end: start + 700,
        flags: u32::from(i.is_multiple_of(3)),
        payload: vec![(i % 251) as u8; 40],
        suspect: false,
    }
}

/// A closed run of seed `seed`: a series in its own file, a packets track in its own file, a notes track in the
/// project file.
pub(crate) fn write(store: &Store, seed: u64) -> RunId {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_series_track(&volts(), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("series");
    w.push_samples(10, &wave_i32(SAMPLES, i32::try_from(seed).expect("small"))).expect("samples");
    let mut p = w.add_events_track_with(&packets(), in_own_chain()).expect("packets");
    for it in (0..3_000).map(packet) {
        p.push(Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
    }
    drop(p);
    w.add_events_track(&notes()).expect("notes");
    for i in 0..100 {
        w.push(2, Tick(i * 7_000), Tick(i * 7_000), 0, b"note").expect("push");
    }
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

pub(crate) fn stream_file(root: &Path, run: RunId, track: TrackId) -> PathBuf {
    common::stream_path(root, run, track)
}

/// What a read of run `run` gives of every track: the items of the two events tracks, the series' samples, its
/// summary nodes at level 1 and its columns.
#[derive(Debug, PartialEq)]
pub(crate) struct Reads {
    packets: Option<Vec<EventItem>>,
    notes: Vec<EventItem>,
    samples: Option<Vec<i32>>,
    /// As printed: a component of none is NaN
    nodes: String,
    columns: Drawn,
    tree: Vec<eventfull_store::TreeNode>,
}

/// What a drawing takes of series columns: their spans and statistics (as printed: a component of none is NaN), the
/// samples no node covers, where they stopped.
type Drawn = (Vec<std::ops::Range<u64>>, String, Vec<std::ops::Range<u64>>, Option<eventfull_store::Damage>);

fn drawn(c: &eventfull_store::SeriesColumns) -> Drawn {
    (c.spans.clone(), format!("{:?}", c.stats), c.uncovered.clone(), c.stopped)
}

pub(crate) fn reads(store: &Store, run: RunId) -> Reads {
    reads_of(&store.read_run(run).expect("read the run"))
}

/// [reads] through reader `r`.
pub(crate) fn reads_of(r: &eventfull_store::RunReader) -> Reads {
    let v = r.chain_of(id(&volts()));
    let pruned = |t: TrackId| r.pruned.contains(&t);
    let samples = (!pruned(id(&volts()))).then(|| {
        let read = v.samples::<i32>(id(&volts()), None).expect("samples");
        assert_eq!(read.stopped, None);
        read.runs.into_iter().flat_map(|r| r.values).collect()
    });
    let items = (!pruned(id(&packets()))).then(|| r.chain_of(id(&packets())).items(id(&packets()), None).expect("items").items);
    let summaries = v.series_summaries(id(&volts()), 1, 0..SAMPLES as u64).expect("summaries");
    assert_eq!(
        (summaries.stopped, summaries.uncovered.len()),
        (None, 0),
        "summaries over every sample: {:?}",
        summaries.uncovered
    );
    let columns = drawn(&v.series_columns(id(&volts()), 0..SAMPLES as u64, 100).expect("columns"));
    let p = r.chain_of(id(&packets()));
    let level = p.event_tree_levels(id(&packets())).expect("levels").first().expect("a level").0;
    let tree = p.event_tree(id(&packets()), level, 0..3_000).expect("tree");
    assert_eq!(tree.stopped, None);
    Reads {
        packets: items,
        notes: r.chain_of(id(&notes())).items(id(&notes()), None).expect("notes").items,
        samples,
        nodes: format!("{:?}", summaries.nodes),
        columns,
        tree: tree.nodes,
    }
}

crate::common::on_both_layouts! {
fn a_pruned_series_keeps_its_summaries_and_every_other_byte() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let (a, b) = (write(&store, 1), write(&store, 2));
    store.project().flush().expect("flush");
    let file = stream_file(root.path(), a, id(&volts()));
    let others = [
        stream_file(root.path(), a, id(&packets())),
        stream_file(root.path(), b, id(&volts())),
        stream_file(root.path(), b, id(&packets())),
    ];
    let bytes_of = |p: &PathBuf| std::fs::read(p).expect("a stream file");
    let before: Vec<Vec<u8>> = others.iter().map(bytes_of).collect();
    let project_before = std::fs::read(common::project_path(root.path())).expect("the project file");
    let (reads_a, reads_b) = (reads(&store, a), reads(&store, b));
    assert!(file.exists());

    store.prune_track(a, id(&volts())).expect("prune");

    assert!(!file.exists(), "the stream file is removed");
    assert_eq!(others.iter().map(bytes_of).collect::<Vec<_>>(), before, "no other stream file changes");
    let project_after = std::fs::read(common::project_path(root.path())).expect("the project file");
    assert!(project_after.starts_with(&project_before), "the project file is appended to");
    assert_eq!(reads(&store, b), reads_b, "the other run reads the same");
    let after = reads(&store, a);
    assert_eq!(after, Reads { samples: None, ..reads_a }, "every track reads the same, the series' samples aside");
    let r = store.read_run(a).expect("read");
    assert!(r.chain_of(id(&volts())).is_pruned());
    assert_eq!(r.missing, []);
    assert!(r.failed.is_empty(), "{:?}", r.failed);

    // reopened: the same reads from the head
    drop(r);
    drop(store);
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open again");
    assert_eq!(reads(&store, a), after);
    assert_eq!(reads(&store, b), reads_b);
}
}

crate::common::on_both_layouts! {
fn a_pruned_series_layer_is_a_named_hole_with_its_columns() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    common::set_layers(&store, id(&volts()), &[Layer { run: a, range: None }], eventfull_store::Aborted::Refuse);
    let all = span(0, SAMPLES_I64 * PERIOD);
    let columns = |store: &Store| {
        let t = store.timeline().expect("timeline").track(id(&volts())).expect("track");
        let mut out = MergedColumns::default();
        t.series().expect("series").columns_into(all, 50, &mut out).expect("columns");
        out.parts().iter().map(|p| (p.stretch, drawn(&p.read))).collect::<Vec<_>>()
    };
    let before = columns(&store);
    store.prune_track(a, id(&volts())).expect("prune");

    let t = store.timeline().expect("timeline").track(id(&volts())).expect("track");
    assert_eq!(t.layers[0].state, TrackState::Pruned);
    let m = t.series_merge().expect("merge");
    assert!(m.sources[0].pruned);
    assert_eq!(m.holes.len(), 1);
    assert_eq!(m.holes[0].why, HoleWhy::Pruned);
    assert_eq!(m.holes[0].span, span(0, (SAMPLES_I64 - 1) * PERIOD + 1), "the run's reach");
    assert!(t.series().expect("series").samples::<i32>(all).expect("samples").is_empty(), "no samples");
    assert_eq!(columns(&store), before, "the columns as before");
}
}

crate::common::on_both_layouts! {
fn a_pruned_events_track_reads_as_a_hole_with_its_tree() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    common::set_layers(&store, id(&packets()), &[Layer { run: a, range: None }], eventfull_store::Aborted::Refuse);
    let before = reads(&store, a);
    store.prune_track(a, id(&packets())).expect("prune");
    assert!(!stream_file(root.path(), a, id(&packets())).exists());
    assert_eq!(reads(&store, a), Reads { packets: None, ..before });

    let t = store.timeline().expect("timeline").track(id(&packets())).expect("track");
    assert_eq!(t.layers[0].state, TrackState::Pruned);
    let read = t.items(None).expect("a read, never a failure");
    assert_eq!(read.items, []);
    assert_eq!(read.holes.len(), 1);
    assert_eq!((read.holes[0].why, read.holes[0].run), (HoleWhy::Pruned, a));
    assert_eq!(read.holes[0].span, span(0, 2_999 * 1_000 + 700));

    // drawn: the segments of the whole track from its tree, no chunk read
    let r = store.read_run(a).expect("read");
    let reads = r.chain_of(id(&packets())).event_reads(id(&packets())).expect("reads");
    let segs: Vec<_> = reads
        .segments(span(0, 3_000_000), 100_000)
        .expect("segments, never a failure")
        .collect::<Result<_, _>>()
        .expect("each");
    assert_eq!(segs.iter().map(eventfull_store::Segment::count).sum::<u64>(), 3_000, "every item counted");
}
}

crate::common::on_both_layouts! {
fn a_prune_is_refused_while_the_run_is_written_and_for_a_track_of_the_project_file() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let mut w = common::W::new(store.begin_run(&common::run_record(1), options()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_series_track(&volts(), Tick(0), default_codec(ww_tape::ElementDesc::of(Element::I32)))
        .expect("series");
    w.push_samples(10, &wave_i32(1000, 1)).expect("samples");
    w.add_events_track(&notes()).expect("notes");
    let run = w.id();
    let file = stream_file(root.path(), run, id(&volts()));
    match store.prune_track(run, id(&volts())) {
        Err(StoreError::Runs(RunRefused::Writing { run: r })) => assert_eq!(r, run),
        other => panic!("refused while written: {other:?}"),
    }
    assert!(file.exists());
    w.close(CloseAs::Closed).expect("close");
    match store.prune_track(run, id(&notes())) {
        Err(StoreError::Runs(RunRefused::NoStreamFile { .. })) => {}
        other => panic!("a track of the project file: {other:?}"),
    }
    let missing = RunId { record: [9; 16], nonce: 9 };
    assert!(matches!(
        store.prune_track(missing, id(&volts())),
        Err(StoreError::Runs(RunRefused::NotFound { .. }))
    ));
    let length = std::fs::metadata(common::project_path(root.path())).expect("meta").len();
    store.project().flush().expect("flush");
    assert_eq!(
        std::fs::metadata(common::project_path(root.path())).expect("meta").len(),
        length,
        "a refusal writes nothing"
    );

    store.prune_track(run, id(&volts())).expect("prune");
    match store.prune_track(run, id(&volts())) {
        Err(StoreError::Project(Refusal::Pruned { run: r, track })) => assert_eq!((r, track), (run, id(&volts()))),
        other => panic!("pruned once: {other:?}"),
    }
    // a pruned run is not written on again
    assert!(store.reopen(run, options()).is_err());
    let read =
        Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    assert!(matches!(read.prune_track(run, id(&volts())), Err(StoreError::Refused(Refused::ReadOnly))));
}
}

crate::common::on_both_layouts! {
/// A head keeps no payloads, and only a scan of them finds the chunks of a damaged index: the file stays.
fn a_stream_file_with_a_damaged_index_is_not_pruned() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_path(root.path());
    let store = Store::open(&project, StoreOptions::deterministic()).expect("open");
    let run = write(&store, 1);
    store.close().expect("close");
    for def in [volts(), packets()] {
        let file = stream_file(root.path(), run, id(&def));
        let whole = std::fs::read(&file).expect("the file");
        let mut indexes = Vec::new();
        let mut blocks = ww_tape::FileBlocks::new(&whole[..]);
        while let Some(block) = blocks.next_block() {
            let block = block.expect("good");
            let middle = (block.kind == ww_tape::BlockKind::Index).then_some(block.bytes().len() / 2);
            indexes.extend(middle.map(|m| usize::try_from(blocks.offset()).expect("in memory") + m));
        }
        assert_ne!(indexes, [], "the file has an index");
        for at in indexes {
            let mut hurt = whole.clone();
            hurt[at] ^= 0x55;
            std::fs::write(&file, &hurt).expect("damaged");
            let store = Store::open(&project, StoreOptions::deterministic()).expect("open");
            match store.prune_track(run, id(&def)) {
                Err(StoreError::Runs(RunRefused::NotWhole { run: r, path })) => assert_eq!((r, path), (run, common::stream_place(root.path(), run, id(&def)))),
                other => panic!("index at {at}: {other:?}"),
            }
            store.close().expect("close");
            assert_eq!(std::fs::read(&file).expect("the file stays"), hurt);
        }
        std::fs::write(&file, &whole).expect("mended");
    }
    let store = Store::open(&project, StoreOptions::deterministic()).expect("open");
    store.prune_track(run, id(&volts())).expect("a whole file is pruned");
}
}

crate::common::on_both_layouts! {
fn a_store_open_to_read_sees_a_prune() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    store.project().flush().expect("flush");
    let r = Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    let before = reads(&r, a);
    assert!(before.samples.is_some());
    store.prune_track(a, id(&volts())).expect("prune");
    r.refresh().expect("refresh");
    assert_eq!(reads(&r, a), Reads { samples: None, ..before }, "the follower reads the head");
    assert!(r.read_run(a).expect("read").pruned.contains(&id(&volts())));
}
}

/// Block boundaries of a project file, as the recover tests cut it.
fn boundaries(bytes: &[u8]) -> Vec<usize> {
    crate::recover::boundaries(bytes)
}

crate::common::on_both_layouts! {
/// The crash test of a prune: the project file cut at every block boundary written by the prune (and inside the next
/// block), the stream file there or not as the steps allow. Each recovers to the whole track or the pruned one: an
/// entry without its head, or a head without a summary, never reads.
fn a_prune_killed_at_any_step_leaves_the_track_whole_or_pruned() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    store.project().flush().expect("flush");
    let kept = tempfile::tempdir().expect("scratch");
    common::copy_tree(&eventfull_store::layout::files_dir(&common::project_path(root.path())), kept.path());
    let before = std::fs::read(common::project_path(root.path())).expect("the project file");
    let whole = reads(&store, a);
    store.prune_track(a, id(&volts())).expect("prune");
    let pruned = Reads { samples: None, ..reads(&store, a) };
    drop(store);
    let after = std::fs::read(common::project_path(root.path())).expect("the project file");
    assert!(after.starts_with(&before));

    let cuts: Vec<usize> = boundaries(&after)
        .into_iter()
        .filter(|e| *e >= before.len())
        .flat_map(|e| [e, e + 7])
        .filter(|c| *c <= after.len())
        .collect();
    assert!(cuts.len() > 4, "the head and the entry take blocks: {cuts:?}");
    let (mut saw_whole, mut saw_pruned) = (0, 0);
    for cut in cuts {
        // the file is removed only once the entry is written: before, it is there; after, either
        for with_file in [true, false] {
            let scratch = tempfile::tempdir().expect("scratch");
            std::fs::write(common::project_path(scratch.path()), &after[..cut]).expect("cut");
            std::fs::create_dir_all(eventfull_store::layout::files_dir(&common::project_path(scratch.path()))).expect("folder");
            let files = |root: &Path| eventfull_store::layout::files_dir(&common::project_path(root));
            common::copy_tree(kept.path(), &files(scratch.path()));
            let copy = common::stream_place(scratch.path(), a, id(&volts()));
            if !with_file && common::in_folders() {
                // its files go one by one
                let first = common::files_in(&copy).into_iter().min().expect("a piece");
                std::fs::remove_file(first).expect("removed");
            } else if !with_file {
                std::fs::remove_file(&copy).expect("removed");
            }
            let store = Store::open(&common::project_path(scratch.path()), StoreOptions::deterministic()).expect("open");
            let pruned_now = store.project().state().runs[&a].pruned.contains_key(&id(&volts()));
            if !pruned_now && !with_file {
                // a removed file with no entry: not a state a prune leaves
                continue;
            }
            let got = reads(&store, a);
            if pruned_now {
                assert_eq!(got, pruned, "at {cut}, file {with_file}: pruned");
                assert!(!copy.exists(), "at {cut}: the open removes a pruned track's file");
                saw_pruned += 1;
            } else {
                assert_eq!(got, whole, "at {cut}: whole");
                saw_whole += 1;
            }
        }
    }
    assert!(saw_whole > 0, "a cut before the entry: whole");
    assert!(saw_pruned > 0, "a cut after the entry: pruned");
}
}

crate::common::on_both_layouts! {
/// A track pruned after its project was closed and opened again reads from its head at once, before the next close.
fn a_prune_in_a_reopened_project_reads_before_the_next_close() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    store.prune_track(a, id(&packets())).expect("prune events");
    let before = reads(&store, a);
    store.close().expect("close");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open again");
    store.prune_track(a, id(&volts())).expect("prune series");
    assert_eq!(reads(&store, a), Reads { samples: None, ..before });
    let r = store.read_run(a).expect("read");
    assert!(r.failed.is_empty(), "{:?}", r.failed);
}
}

crate::common::on_both_layouts! {
/// Residency, explain and verify of a pruned track say pruned, never damaged: nothing broke.
fn a_pruned_track_shows_as_pruned_never_damaged() {
    use eventfull_store::{Residency, ResidencyColumn};
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(root.path()), StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    store.prune_track(a, id(&volts())).expect("prune series");
    store.prune_track(a, id(&packets())).expect("prune events");
    let r = store.read_run(a).expect("read");
    let pruned_only = |c: &ResidencyColumn| c.pruned > 0 && c.chunks() == c.pruned;

    let events = r.chain_of(id(&packets())).event_reads(id(&packets())).expect("reads");
    let all = span(0, 3_000_000);
    let res = events.residency(all, 30);
    assert!(res.columns.iter().all(|c| pruned_only(c) && c.state() == Residency::Pruned), "{res:?}");
    let e = events.explain(all, 30);
    assert_eq!((e.pruned, e.damaged, e.states.damaged), (e.total, 0, 0), "{e:?}");
    assert!(e.total > 0);
    assert!(e.stretches.is_empty(), "no damaged or unread stretch: {:?}", e.stretches);
    assert!(events.verify(0..3_000).expect("verify").damaged.is_empty(), "no damage found");

    let series = r.chain_of(id(&volts())).series_reads(id(&volts())).expect("reads");
    let samples = 0..SAMPLES as u64;
    let res = series.residency(samples.clone(), 30);
    assert!(res.columns.iter().all(|c| pruned_only(c) && c.state() == Residency::Pruned), "{res:?}");
    let e = series.explain(samples.clone(), 30);
    assert_eq!((e.pruned, e.damaged), (e.total, 0), "{e:?}");
    assert!(series.verify(samples).expect("verify").damaged.is_empty(), "no damage found");
}
}

/// A hook's say over a prune: it asks before anything is written.
struct Prunes {
    verdict: eventfull_store::HookVerdict,
    seen: std::sync::Mutex<Vec<eventfull_core::CallOwned>>,
}

impl eventfull_store::CallHook for Prunes {
    fn check(
        &self,
        call: &eventfull_core::CallOwned,
        _: eventfull_core::Actor,
        _: &eventfull_core::ProjectState,
    ) -> eventfull_store::HookVerdict {
        self.seen.lock().expect("no panic holds it").push(call.clone());
        match call {
            eventfull_core::CallOwned::PruneTrack(_) => self.verdict.clone(),
            _ => eventfull_store::HookVerdict::Accept,
        }
    }
}

crate::common::on_both_layouts! {
/// A veto, or an adjust that changes the prune, leaves the project file and the stream file as they were; an accepted
/// prune writes the head the hook was asked of.
fn a_vetoed_prune_leaves_the_project_file_as_before() {
    use eventfull_store::HookVerdict;
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let a = write(&store, 1);
    let file = stream_file(root.path(), a, id(&volts()));
    let head = eventfull_core::HeadRef { value: 999, len: 1, hash: [0; 32] };
    let other = eventfull_core::CallOwned::PruneTrack(eventfull_core::PruneTrack { run: a, track: id(&volts()), head });
    for verdict in [HookVerdict::Veto("not now"), HookVerdict::Adjust(Box::new(other))] {
        store.project().flush().expect("flush");
        let before = std::fs::read(&path).expect("the project file");
        let hook = std::sync::Arc::new(Prunes { verdict: verdict.clone(), seen: std::sync::Mutex::default() });
        store.project().set_hook(Some(hook.clone()));
        match store.prune_track(a, id(&volts())) {
            Err(StoreError::Refused(Refused::Vetoed { .. })) => {}
            other => panic!("{verdict:?}: refused, {other:?}"),
        }
        assert_eq!(hook.seen.lock().expect("held").len(), 1, "asked once");
        store.project().flush().expect("flush");
        assert_eq!(std::fs::read(&path).expect("the project file"), before, "{verdict:?}: not a byte written");
        assert!(file.exists(), "the stream file stays");
        assert!(store.read_run(a).expect("read").pruned.is_empty());
    }
    let whole = reads(&store, a);
    drop(store);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open again");
    assert_eq!(reads(&store, a), whole, "reopened: the track whole");

    let hook = std::sync::Arc::new(Prunes { verdict: HookVerdict::Accept, seen: std::sync::Mutex::default() });
    store.project().set_hook(Some(hook.clone()));
    store.prune_track(a, id(&volts())).expect("accepted");
    let asked = match hook.seen.lock().expect("held").as_slice() {
        [eventfull_core::CallOwned::PruneTrack(p)] => p.head,
        other => panic!("one prune asked: {other:?}"),
    };
    assert_eq!(
        store.project().state().runs[&a].pruned.get(&id(&volts())),
        Some(&asked),
        "the head asked of is written"
    );
    assert_eq!(reads(&store, a), Reads { samples: None, ..whole });
}
}
