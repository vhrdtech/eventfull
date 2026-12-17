//! Attached files ([Store::attach]): another writer's project file shown in a project, followed as it grows, found
//! by id when moved, bounded holes while missing, relinked and detached; a copy a copier appends to as [Measure]
//! says, followed as its source is.

use std::path::{Path, PathBuf};

use eventfull_core::RunId;
use eventfull_store::{
    Aborted, Apart, CloseAs, Follow, HoleWhy, LaneTrack, MEASURE_OPEN_MAX_DEFAULT, Measure, MissingReferences, ProjectOptions, Refused,
    RunFile, Store, StoreError, StoreOptions,
};
use eventfull_time::{ClockSpan, Tick, TickSpan};

use crate::common::{self, HOST};
use crate::live::{options, track_id, writer};
use crate::references::own_id;

/// The starts of the items of the attached track as `store`'s timeline shows them, and its holes.
fn shown(store: &Store) -> (Vec<i64>, Vec<(TickSpan, HoleWhy)>) {
    let t = store.timeline().expect("timeline");
    let items = t.track(track_id()).expect("track").items(None).expect("items");
    (items.items.iter().map(|i| i.start).collect(), items.holes.iter().map(|h| (h.span, h.why)).collect())
}

/// A closed project under `root` with one run of `count` items at 0, 3, 6...; its pieces cut every
/// `chunks_per_piece` chunks.
fn written(root: &Path, seed: u64, count: i64, chunks_per_piece: u64) -> RunId {
    let mut o = options(8, 0);
    o.cut.chunks = exact_units::Count::new(chunks_per_piece);
    let mut w = writer(root, seed, o);
    for i in 0..count {
        w.push(1, Tick(i * 3), Tick(i * 3), 0, &[i as u8; 5]).expect("push");
    }
    w.close(CloseAs::Closed).expect("close").id
}

/// A home project at `dir/home/h.wwt`, of an id of its own.
fn home(dir: &Path) -> (PathBuf, Store) {
    std::fs::create_dir_all(dir.join("home")).expect("home");
    let path = dir.join("home/h.wwt");
    let store = Store::open(&path, own_id()).expect("create the home");
    (path, store)
}

#[test]
fn an_attached_file_is_found_by_id_when_moved_and_leaves_bounded_holes_while_missing() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::create_dir_all(dir.path().join("node")).expect("node");
    let run = written(&dir.path().join("node"), 1, 40, 4);
    let (path, h) = home(dir.path());
    let files = dir.path().join("home/h.files");
    std::fs::create_dir_all(&files).expect("files");
    std::fs::rename(common::project_path(&dir.path().join("node")), files.join("capture.wwt")).expect("into the folder");
    let attached = h.attach(&files.join("capture.wwt")).expect("attach");
    assert_eq!(attached.path, "h.files/capture.wwt", "recorded relative to the home's folder");
    assert_eq!(attached.runs, [(run, vec![track_id()])]);
    let want: Vec<i64> = (0..40).map(|i| i * 3).collect();
    assert_eq!(shown(&h), (want.clone(), vec![]));
    h.close().expect("close");

    // moved inside the folder of files: found by its project id
    std::fs::rename(files.join("capture.wwt"), files.join("renamed.wwt")).expect("rename");
    let again = Store::open(&path, own_id()).expect("found by id");
    assert_eq!(shown(&again), (want.clone(), vec![]));
    again.close().expect("close");

    // gone: listed as missing, its hole ends where its run's items did
    std::fs::rename(files.join("renamed.wwt"), dir.path().join("away.wwt")).expect("away");
    let listed = StoreOptions { missing_references: MissingReferences::Listed, ..own_id() };
    let missing = Store::open(&path, listed).expect("opens listed");
    let (items, holes) = shown(&missing);
    assert_eq!(items, Vec::<i64>::new());
    let extent = TickSpan::new(Tick(0), Tick(118)).expect("ordered");
    assert_eq!(holes.iter().map(|h| h.0).collect::<Vec<_>>(), [extent], "bounded by the recorded extent: {holes:?}");

    missing.relink_reference(attached.project, "../away.wwt").expect("relink");
    assert_eq!(shown(&missing), (want, vec![]));
    missing.detach(attached.project).expect("detach");
    assert!(missing.stack(track_id()).is_empty(), "nothing shown");
    assert!(missing.references().is_empty(), "no reference");
    missing.close().expect("close");
    assert!(dir.path().join("away.wwt").is_file(), "the file stays");
}

#[test]
fn an_attached_file_shows_what_its_writer_adds_at_each_refresh() {
    let dir = tempfile::tempdir().expect("scratch");
    let node = dir.path().join("node.wwt");
    let project = ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() };
    let mut f = RunFile::create(&node, project, &common::run_record(1), options(4, 0)).expect("create");
    f.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut rx = f
        .add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
        .expect("track");
    for n in 0..8 {
        rx.push(Tick(n), Tick(n), 0, &[1]).expect("push");
    }
    f.project().flush().expect("flush");
    let (_, h) = home(dir.path());
    h.attach(&node).expect("attach a run being written");
    let first = shown(&h).0;
    assert!(first.len() <= 8, "{first:?}");
    for n in 8..40 {
        rx.push(Tick(n), Tick(n), 0, &[1]).expect("push");
    }
    drop(rx);
    f.close(CloseAs::Closed).expect("close");
    assert!(h.refresh_references().expect("refresh"));
    assert_eq!(shown(&h), ((0..40).collect(), vec![]), "every item once the run closed");
    assert!(!h.refresh_references().expect("refresh"), "nothing more");
    h.close().expect("close");
}

/// Copy what `measure` says is final of each file of the project at `from` into the same names under `to`: the stream
/// files first, then the project file, each appended from where its copy ends.
fn copy_measured(measure: &mut Measure, from: &Path, to: &Path) {
    let m = measure.measure().expect("measure");
    for f in m.streams.iter().chain(&m.project) {
        let rel = f.path.strip_prefix(from).expect("under the source");
        let dest = to.join(rel);
        std::fs::create_dir_all(dest.parent().expect("a folder")).expect("folder");
        let bytes = std::fs::read(&f.path).expect("the source");
        let end = usize::try_from(f.end).expect("small");
        let have = std::fs::read(&dest).unwrap_or_default();
        assert!(have.len() <= end, "a measured end is never taken back: {} past {end}", have.len());
        assert_eq!(have, bytes[..have.len()], "the copy is a prefix of its source");
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&dest).expect("open the copy");
        std::io::Write::write_all(&mut file, &bytes[have.len()..end]).expect("append");
    }
}

#[test]
fn a_copy_appended_from_a_resumed_writer_is_followed_as_its_source() {
    let dir = tempfile::tempdir().expect("scratch");
    let node = dir.path().join("node");
    std::fs::create_dir_all(&node).expect("node");
    let src = node.join("run.wwt");
    let project = ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() };
    let begin = |seed: u64, from: i64| {
        let mut f = RunFile::open(&src, project.clone(), &common::run_record(seed), options(4, 0)).expect("open");
        f.add_clock(&common::clock(HOST, "host")).expect("clock");
        let mut rx = f
            .add_events_track(&common::track(1, 1, "rx", "a", eventfull_core::EventsDef::INSTANTS))
            .expect("track");
        for n in from..from + 20 {
            rx.push(Tick(n), Tick(n), 0, &[1]).expect("push");
        }
        drop(rx);
        f.project().flush().expect("flush");
        f
    };
    // a writer stopped mid-block: its run left open, its last block torn
    let first = begin(1, 0);
    drop(first);
    let len = std::fs::metadata(&src).expect("len").len();
    std::fs::OpenOptions::new().write(true).open(&src).expect("open").set_len(len - 5).expect("tear");

    let copy = dir.path().join("home/h.files/copy");
    let mut measure = Measure::new(&src, MEASURE_OPEN_MAX_DEFAULT);
    copy_measured(&mut measure, &node, &copy);
    let (_, h) = home(dir.path());
    let attached = h.attach(&copy.join("run.wwt")).expect("attach the copy");
    let seen = shown(&h).0;
    assert!(!seen.is_empty(), "the blocks before the torn one");
    // the copy stalls: nothing new, nothing taken back
    assert!(!h.refresh_references().expect("refresh"));
    assert_eq!(shown(&h).0, seen);

    // the writer resumes: its torn end cut back, a run recovered, the next run begun and closed
    let second = begin(2, 20);
    second.close(CloseAs::Closed).expect("close");
    copy_measured(&mut measure, &node, &copy);
    h.refresh_references().expect("refresh");
    let runs = h.referenced(attached.project).expect("the copy's store").project().state().runs;
    assert_eq!(runs.len(), 2, "the recovered run and the next");
    assert_eq!(
        std::fs::read(copy.join("run.wwt")).expect("copy"),
        std::fs::read(&src).expect("source"),
        "the whole file"
    );
    let first = shown(&h).0;
    assert_eq!(first[..seen.len()], seen, "nothing taken back: {first:?}");
    let run2 = *runs.keys().find(|r| !attached.runs.iter().any(|(a, _)| a == *r)).expect("the second run");
    let after = Some(ClockSpan {
        clock: HOST,
        span: TickSpan::new(Tick(20), Tick(40)).expect("ordered"),
    });
    h.put_from(attached.project, run2, &[track_id()], after, Aborted::Refuse)
        .expect("put the second run");
    let items = shown(&h).0;
    assert_eq!(items, first.iter().copied().chain(20..40).collect::<Vec<_>>(), "the recovered run, then the second");
    h.close().expect("close");
}

/// Whether the project file at `path` names its project and holds a run with a track.
fn holds_a_run(path: &Path) -> bool {
    match Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh) {
        Ok(s) => s.project().state().runs.values().any(|r| !r.tracks.is_empty()),
        Err(StoreError::Refused(Refused::NotAProject)) => false,
        Err(e) => panic!("open to read: {e:?}"),
    }
}

#[test]
fn a_copy_grown_mid_block_and_stalled_is_followed_as_its_writer() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::create_dir_all(dir.path().join("node")).expect("node");
    // pieces cut every 2 chunks: the copy's end falls in pieces' tails too
    written(&dir.path().join("node"), 3, 120, 2);
    let bytes = std::fs::read(common::project_path(&dir.path().join("node"))).expect("the source");
    let want: Vec<i64> = (0..120).map(|i| i * 3).collect();
    let (_, h) = home(dir.path());
    let copy = dir.path().join("home/copy.wwt");
    let mut seen = 0;
    let mut attached = None;
    // 37 bytes a step: most steps end inside a block
    for end in (37..bytes.len() + 37).step_by(37).map(|e| e.min(bytes.len())) {
        std::fs::write(&copy, &bytes[..end]).expect("copy");
        if attached.is_none() {
            // attached once the copy holds the run: a run begun after the attach is put on its own
            if holds_a_run(&copy) {
                let a = h.attach(&copy).expect("attach");
                assert_eq!(a.runs.len(), 1);
                attached = Some(a.project);
            }
            continue;
        }
        h.refresh_references().expect("refresh");
        // a stalled copy: a second look finds nothing new
        assert!(!h.refresh_references().expect("refresh again"), "nothing new at {end}");
        let (items, _) = shown(&h);
        assert!(items.len() >= seen, "items are never taken back at {end}");
        assert_eq!(items, want[..items.len()], "a prefix of the source at {end}");
        seen = items.len();
    }
    let copied = h.referenced(attached.expect("attached")).expect("the copy's store");
    assert!(copied.follow_damage().is_empty(), "{:?}", copied.follow_damage());
    assert_eq!(copied.follow_passed(), 0);
    assert_eq!(shown(&h), (want, vec![]), "every item, no hole");
    h.close().expect("close");
}

#[test]
fn a_measure_only_grows_and_says_a_closed_and_a_replaced_file() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::create_dir_all(dir.path().join("node")).expect("node");
    written(&dir.path().join("node"), 4, 60, 2);
    let path = common::project_path(&dir.path().join("node"));
    let bytes = std::fs::read(&path).expect("the file");
    let grown = dir.path().join("grown.wwt");
    let mut measure = Measure::new(&grown, MEASURE_OPEN_MAX_DEFAULT);
    assert_eq!(measure.measure().expect("not there yet"), eventfull_store::Measured::default());
    let mut last = 0;
    for end in (0..bytes.len()).step_by(53).skip(1).chain([bytes.len()]) {
        std::fs::write(&grown, &bytes[..end]).expect("grow");
        let m = measure.measure().expect("measure");
        let Some(f) = m.project.first() else { continue };
        assert!(f.end >= last && f.end <= end as u64, "{} after {last}, file {end}", f.end);
        assert_eq!(f.closed, end == bytes.len(), "closed only at the whole file");
        assert!(!f.damaged && !f.replaced);
        last = f.end;
    }
    assert_eq!(last, bytes.len() as u64, "a closed file is final to its last byte");
    // a compact's copy renamed over it
    let other = dir.path().join("other.wwt");
    std::fs::write(&other, &bytes).expect("copy");
    std::fs::rename(&other, &grown).expect("rename over");
    let m = measure.measure().expect("measure");
    assert!(m.project[0].replaced && m.project[0].closed, "{m:?}");
    assert_eq!(m.project[0].end, bytes.len() as u64);
}

/// The starts of the items of part `lane` of the attached track, kept apart by `apart`.
fn shown_apart(store: &Store, apart: &Apart, lane: LaneTrack) -> Vec<i64> {
    let t = store.timeline_apart(apart).expect("timeline");
    t.lane(lane).expect("lane").items(None).expect("items").items.iter().map(|i| i.start).collect()
}

/// Two attached projects with the same track: merged, the later attached hides the other; kept apart, each is a part
/// of its own with its own items, and a project's two runs stay layers of its one part.
#[test]
fn attached_projects_kept_apart_read_as_parts_of_their_own() {
    let dir = tempfile::tempdir().expect("scratch");
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    for d in [&a, &b] {
        // each of an id of its own
        std::fs::create_dir_all(d).expect("dir");
        Store::open(&common::project_path(d), own_id()).expect("create").close().expect("close");
    }
    let a_runs = [written(&a, 1, 10, 4), written(&a, 2, 6, 4)];
    written(&b, 3, 20, 4);
    let (_, h) = home(dir.path());
    let pa = h.attach(&common::project_path(&a)).expect("attach a").project;
    let pb = h.attach(&common::project_path(&b)).expect("attach b").project;
    assert_ne!(pa, pb, "two projects");
    let b_items: Vec<i64> = (0..20).map(|i| i * 3).collect();
    assert_eq!(shown(&h).0, b_items, "merged: b's unranged put hides a's");

    let apart = Apart::from([pa, pb]);
    let lanes: Vec<LaneTrack> = h.timeline_apart(&apart).expect("timeline").lanes().collect();
    let mut want = vec![LaneTrack::apart(track_id(), pa), LaneTrack::apart(track_id(), pb)];
    want.sort();
    assert_eq!(lanes, want, "a part per project, none for the rest");
    assert_eq!(shown_apart(&h, &apart, LaneTrack::apart(track_id(), pb)), b_items);
    let in_a = shown_apart(&h, &apart, LaneTrack::apart(track_id(), pa));
    assert!(in_a.len() == 10 || in_a.len() == 6, "one of a's runs, the newer put: {in_a:?}");
    let stack = h.stack_in(LaneTrack::apart(track_id(), pa), &apart);
    assert_eq!(stack.len(), 2, "a's two runs are layers of a's part");
    assert_eq!(
        stack.iter().filter(|l| l.hidden_by.is_some()).count(),
        1,
        "the older hidden by the newer: {stack:?}"
    );
    assert!(stack.iter().all(|l| a_runs.contains(&l.run) && l.origin() == pa));

    // keeping one apart: the other stays in the part none
    let only_a = Apart::from([pa]);
    assert_eq!(shown_apart(&h, &only_a, LaneTrack::of(track_id())), b_items);
    assert_eq!(shown_apart(&h, &only_a, LaneTrack::apart(track_id(), pa)), in_a);
    h.close().expect("close");
}
