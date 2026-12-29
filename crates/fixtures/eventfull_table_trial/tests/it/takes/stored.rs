//! The recordings of a file as runs of a store: whole, refused, stopped, cut off by the end of the app, and shown by one
//! entry.

use core::ops::ControlFlow;
use core::task::{Context, Waker};
use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eventfull_core::{Actor, ActorId, CallOwned, ProducerOwned, RunId, RunRecordOwned, ShowPutsOwned};
use eventfull_feed::{Pump, RunsError};
use eventfull_feed_api::HowOwned;
use eventfull_feed_store::{StoreOutput, StoreReader, StoreRecordings, StoreTrack, StoredRecording};
use eventfull_program_testkit::Bench;
use eventfull_reader_module::api::RecordingOwned;
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, MemoryBound, PreparedPut, Pressure, RunOptions, Store, StoreOptions};
use eventfull_table_client::ReaderProgram;
use eventfull_table_host::{BeginError, FeedLink, JobEnd, Progress, RecordingSink, RunError};
use eventfull_table_trial::{NOTES, Piece, SOUND, Take, takes, takes_file};
use exact_units::Micros;
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use ww_tape::{ItemNum, TrackNum};
use ww_version::{FullVersionOwned, VersionOwned};

use super::host::{List, Still, Track, Way, through};
use super::{LEVELS, PROGRAM, RELAY, job, made, samples};
use crate::own;

const PERSON: Actor = Actor { id: ActorId(1), session: 0 };
const MACHINE: Actor = Actor { id: ActorId(70), session: 0 };
/// The project of the child that is killed, and where it stops.
const ROLE: &str = "EVENTFULL_TEST_IMPORT_PROJECT";

pub fn memory() -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).unwrap())
}

fn open(path: &Path) -> Arc<Store> {
    Arc::new(Store::open(path, StoreOptions::deterministic()).unwrap())
}

fn record(name: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: name.into(),
            version: FullVersionOwned::new("eventfull_table_trial".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: vec![],
        covers_parts: vec![],
    }
}

/// The sink of the store, with what a test wants to know of it.
pub struct Watched {
    pub sink: StoreRecordings,
    /// How many recordings began, for a pace that has to know it.
    pub begun: Arc<AtomicUsize>,
    /// Every end of the job that was told.
    pub closed: Vec<&'static str>,
    /// Every end of a recording that was told.
    pub ended: Vec<HowOwned>,
}

impl Watched {
    pub fn new(store: &Arc<Store>, import: &str) -> Self {
        Self::refusing(store, import, usize::MAX)
    }

    /// Refuses the recording `refused`, counted from 0.
    fn refusing(store: &Arc<Store>, import: &str, refused: usize) -> Self {
        let begun = Arc::new(AtomicUsize::new(0));
        let (count, name) = (Arc::clone(&begun), import.to_owned());
        let begin = move |recording: &RecordingOwned| {
            if count.load(Ordering::Relaxed) == refused {
                return Err(BeginError::Refused { reason: format!("There is no room for {}.", recording.name) });
            }
            count.fetch_add(1, Ordering::Relaxed);
            Ok((record(&format!("{name}, {}", recording.name)), RunOptions::deterministic()))
        };
        Self {
            sink: StoreRecordings::new(Arc::clone(store), import, begin),
            begun,
            closed: vec![],
            ended: vec![],
        }
    }
}

impl RecordingSink for Watched {
    type Writer = StoreOutput;

    fn begin(&mut self, recording: &RecordingOwned, tracks: &[TrackNum]) -> Result<(eventfull_feed_api::RunId, StoreOutput), BeginError> {
        assert_eq!(self.closed, [""; 0], "close is the last");
        self.sink.begin(recording, tracks)
    }

    fn end(&mut self, writer: StoreOutput, how: &HowOwned) -> Result<(), RunsError> {
        assert_eq!(self.closed, [""; 0], "close is the last");
        self.ended.push(how.clone());
        self.sink.end(writer, how)
    }

    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError> {
        self.closed.push(match over {
            JobEnd::Done(_) => "Done",
            JobEnd::Cancelled => "Cancelled",
            JobEnd::Refused(_) => "Refused",
            JobEnd::Faulty(_) => "Faulty",
            JobEnd::Failed(_) => "Failed",
        });
        self.sink.close(over)
    }
}

/// The runs that any track shows, also those that a later one covers: both takes are on the same tracks.
fn shown(store: &Store) -> BTreeSet<RunId> {
    let runs = store.project().state().runs.into_keys();
    let tracks: BTreeSet<_> = runs
        .flat_map(|run| store.described(run).unwrap().tracks.values().map(track_def_id).collect::<Vec<_>>())
        .collect();
    tracks.into_iter().flat_map(|track| store.stack(track).into_iter().map(|layer| layer.run)).collect()
}

/// Nothing of a job is shown, listed as stored or left for a later start to clear away.
pub fn assert_nothing_stays(store: &Store, sink: &Watched, case: &str) {
    assert_eq!(shown(store), BTreeSet::new(), "{case}");
    assert_eq!(sink.sink.stored(), [], "{case}");
    assert_eq!(StoreRecordings::left_over(store, |_| true).unwrap(), [], "{case}");
    let state = store.project().state();
    assert!(state.runs.values().all(|run| run.hidden), "{case}: a run is there");
}

/// What a run holds, as it leaves the store.
fn held(store: &Arc<Store>, recording: &StoredRecording) -> BTreeMap<TrackNum, Track> {
    let tracks: Vec<StoreTrack> = [SOUND, NOTES]
        .into_iter()
        .zip(&recording.tracks)
        .map(|(number, id)| StoreTrack { number, run: recording.run, id: *id, first_item: ItemNum::ZERO })
        .collect();
    let mut reader = StoreReader::new(store, &tracks, Pressure::Everything).unwrap();
    let (mut pump, mut list) = (Pump::default(), List::default());
    let mut cx = Context::from_waker(Waker::noop());
    while pump.poll(&mut cx, &mut reader, &mut list).map(Result::unwrap).is_pending() {}
    list.tracks
}

/// An import by an honest reader in the app.
fn import(sink: &mut Watched, file: &[u8], way: &Way<'_>) -> Result<(), RunError> {
    let module = takes();
    let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
    let ended = block_on(through(&module, &link, &job(file, 4096, 64 << 10), sink, way));
    ended.map(drop).map_err(|(error, _)| error)
}

/// Shows an import as an app does: a withheld put for each run, then all of them by one entry.
fn show(store: &Store, stored: &[StoredRecording]) {
    let mut show = vec![];
    for StoredRecording { run, tracks, .. } in stored {
        let put = PreparedPut {
            run: *run,
            tracks: tracks.clone(),
            range: None,
            over: show.clone(),
        };
        show.push(store.prepare_put(MACHINE, put, Aborted::Refuse).unwrap());
    }
    let shows = |_: &_, _: _| Ok::<_, Infallible>(CallOwned::ShowPuts(ShowPutsOwned { show, hide: vec![], items: vec![], paths: vec![] }));
    store.call_made_as(PERSON, shows).unwrap();
}

/// Two recordings and a table: in the app on a thread, in the app in turns, by a confined program and by an own process.
#[test]
fn a_file_is_the_same_runs_from_the_app_and_from_every_program() {
    let file = takes_file(&LEVELS, &made());
    let job = job(&file, 4096, 64 << 10);
    let mut all = vec![];
    for here in [false, true] {
        let (module, store) = (takes(), memory());
        let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
        let mut sink = Watched::new(&store, "one");
        let way = Way { here, ..Way::default() };
        let (rows, ..) = block_on(through(&module, &link, &job, &mut sink, &way)).map_err(|(e, _)| e).unwrap();
        all.push((rows, store, sink));
    }
    let of_program = async |program: &ReaderProgram| {
        let store = memory();
        let cx = CallContext::local();
        let cx = &cx;
        let link = FeedLink::new(Arc::new(Still), async move |request| program.attach(cx, request).await);
        let mut sink = Watched::new(&store, "one");
        let (rows, ..) = through(program, &link, &job, &mut sink, &Way::default()).await.map_err(|(e, _)| e).unwrap();
        (rows, store, sink)
    };
    let bench = Bench::new(PROGRAM, RELAY, ReaderProgram::start);
    all.push(bench.run(async |program| of_program(program).await));
    drop(bench.end(ReaderProgram::end));
    let shape = takes().shape().unwrap();
    all.push(own::runtime().block_on(async {
        let (process, _gone) = own::started(PROGRAM);
        let program = ReaderProgram::over(process, &shape).await.unwrap();
        let got = of_program(&program).await;
        drop(program.end().await);
        got
    }));

    let (rows, store, sink) = &all[0];
    let runs: Vec<_> = sink.sink.stored().iter().map(|stored| held(store, stored)).collect();
    assert_eq!((rows.len(), runs.len()), (1, 2));
    assert_eq!((runs[0][&SOUND].samples.len(), runs[0][&NOTES].items.len()), (500_000, 2));
    let times: Vec<i64> = runs[1][&SOUND].samples.iter().map(|sample| sample.1).collect();
    assert_eq!((times.len(), times[0], times[1000]), (1300, 50_000, 10_820_000), "the gaps keep their time");
    for (other, store, sink) in &all {
        assert_eq!((other, sink.closed.as_slice()), (rows, &["Done"][..]));
        assert_eq!(sink.ended, [HowOwned::Finished, HowOwned::Finished]);
        let others: Vec<_> = sink.sink.stored().iter().map(|stored| held(store, stored)).collect();
        assert!(others == runs, "another result");
        assert_eq!(shown(store), BTreeSet::new(), "nothing is shown before the app says so");
        assert_eq!(StoreRecordings::left_over(store, |name| name == "one").unwrap().len(), 2);
    }
}

#[test]
fn an_import_is_shown_and_undone_by_one_entry() {
    let store = memory();
    let mut sink = Watched::new(&store, "one");
    import(&mut sink, &takes_file(&LEVELS, &made()), &Way::default()).unwrap();
    let runs: BTreeSet<RunId> = sink.sink.stored().iter().map(|stored| stored.run).collect();
    show(&store, sink.sink.stored());
    assert_eq!(shown(&store), runs);
    assert_eq!(StoreRecordings::left_over(&store, |_| true).unwrap(), []);
    assert!(store.project().undo_next_of(PERSON).is_some());
    store.undo_as(PERSON).unwrap();
    assert_eq!((shown(&store), store.project().undo_next_of(PERSON)), (BTreeSet::new(), None));
    assert_eq!(StoreRecordings::left_over(&store, |_| true).unwrap(), [], "a redo needs them");
    store.redo_as(PERSON).unwrap();
    assert_eq!(shown(&store), runs);
}

#[test]
fn a_run_that_cannot_go_keeps_no_other() {
    let store = memory();
    let mut sink = Watched::new(&store, "one");
    import(&mut sink, &takes_file(&[], &[take(3), take(3)]), &Way::default()).unwrap();
    let unknown = RunId { record: [9; 16], nonce: 9 };
    let runs: Vec<RunId> = sink.sink.stored().iter().map(|stored| stored.run).collect();
    StoreRecordings::take_back(&store, &[runs[0], unknown, runs[1]]).unwrap_err();
    assert_eq!(StoreRecordings::left_over(&store, |_| true).unwrap(), []);
    StoreRecordings::take_back(&store, &runs).unwrap();
}

/// A take of `count` samples.
fn take(count: usize) -> Take {
    Take {
        channels: 1,
        period: Micros::new(10),
        pieces: vec![Piece::Samples(samples(count, 1))],
    }
}

/// Reads `file` in the app, on a thread and in turns, into the sink of `sink`. The sink and the error of each.
fn ended_early(file: &[u8], sink: impl Fn(&Arc<Store>) -> Watched, pace: impl Fn(&Watched) -> bool + Copy) -> [(Watched, RunError); 2] {
    [false, true].map(|here| {
        let store = memory();
        let mut sink = sink(&store);
        let begun = Watched { begun: Arc::clone(&sink.begun), ..Watched::new(&store, "") };
        let stops = |_: Progress| {
            if pace(&begun) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let error = import(&mut sink, file, &Way { pace: &stops, here, ..Way::default() }).unwrap_err();
        assert_nothing_stays(&store, &sink, &format!("{error:?}"));
        (sink, error)
    })
}

fn three() -> Vec<u8> {
    takes_file(&LEVELS, &[take(3000), take(3000), take(3000)])
}

#[test]
fn the_second_of_three_is_refused() {
    for (sink, error) in ended_early(&three(), |store| Watched::refusing(store, "one", 1), |_| false) {
        assert!(
            matches!(&error, RunError::Refused { reason } if reason == "There is no room for Take 2."),
            "{error:?}"
        );
        assert!(!error.is_fault_of_module(), "{error:?}");
        assert_eq!((sink.closed.as_slice(), sink.ended.as_slice()), (&["Refused"][..], &[HowOwned::Finished][..]));
    }
}

#[test]
fn a_person_stops_in_the_second_of_three() {
    let is_second = |sink: &Watched| sink.begun.load(Ordering::Relaxed) == 2;
    for (sink, error) in ended_early(&three(), |store| Watched::new(store, "one"), is_second) {
        assert!(matches!(error, RunError::Stopped), "{error:?}");
        assert_eq!((sink.closed, sink.ended), (vec!["Cancelled"], vec![HowOwned::Finished, HowOwned::Cancelled]));
    }
}

#[test]
fn the_second_of_three_is_damaged() {
    let mut file = three();
    // the letter of the second take's one piece
    let second = 6 + LEVELS.len() * 2 + (11 + 5 + 6000) + 11;
    assert_eq!(file[second], b'S');
    file[second] = b'X';
    for (sink, error) in ended_early(&file, |store| Watched::new(store, "one"), |_| false) {
        assert!(matches!(error, RunError::Module(_)), "{error:?}");
        assert_eq!(sink.closed, ["Failed"]);
        assert!(matches!(sink.ended.as_slice(), [HowOwned::Finished, HowOwned::Failed(_)]), "{:?}", sink.ended);
    }
}

#[test]
fn the_disk_is_full_in_the_second_of_three() {
    let full = |store: &Arc<Store>| {
        let mut sink = Watched::new(store, "one");
        let begun = Arc::clone(&sink.begun);
        sink.sink = sink.sink.with_room(move |_| begun.load(Ordering::Relaxed) < 2);
        sink
    };
    for (sink, error) in ended_early(&three(), full, |_| false) {
        assert!(matches!(error, RunError::Sink(_)), "{error:?}");
        assert_eq!((sink.closed.as_slice(), sink.ended.len()), (&["Failed"][..], 2));
    }
}

#[test]
fn a_name_that_cannot_be_marked_begins_no_run() {
    let store = memory();
    let mut sink = Watched::new(&store, "");
    let error = import(&mut sink, &takes_file(&[], &[take(3)]), &Way::default()).unwrap_err();
    assert!(matches!(error, RunError::Sink(_)), "{error:?}");
    assert_eq!((sink.closed.as_slice(), store.project().state().runs.len()), (&["Failed"][..], 0));
}

/// Where the app is killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    WhileWriting,
    Between,
    AllWritten,
    Prepared,
    Shown,
}

const STEPS: [Step; 5] = [Step::WhileWriting, Step::Between, Step::AllWritten, Step::Prepared, Step::Shown];

/// Says that the child is where it should be, and waits to be killed.
fn wait_for_the_end(store: &Store) -> ! {
    store.project().flush().unwrap();
    writeln!(std::io::stdout().lock(), "ready").unwrap();
    let mut line = String::new();
    // the parent never writes
    std::io::stdin().read_line(&mut line).unwrap();
    panic!("the child is killed before its stdin ends");
}

#[test]
#[ignore = "the child of the import's kill test; does nothing when run alone"]
fn import_child() {
    let Some(path) = std::env::var_os(ROLE).map(PathBuf::from) else {
        return;
    };
    let step: usize = std::fs::read_to_string(path.with_extension("step")).unwrap().parse().unwrap();
    let (step, store) = (STEPS[step], open(&path));
    let mut sink = Watched::new(&store, "cut off");
    let begun = Arc::clone(&sink.begun);
    let pace = |now: Progress| {
        let here = match (step, begun.load(Ordering::Relaxed)) {
            (Step::WhileWriting, 2) => now.items_out > 200_000,
            // closed beside the two runs of before, and the next one has not begun
            (Step::Between, 1) if now.items_out == 150_000 => {
                store.project().state().runs.values().filter(|run| run.is_closed()).count() == 3
            }
            _ => false,
        };
        if here {
            wait_for_the_end(&store);
        }
        ControlFlow::Continue(())
    };
    import(
        &mut sink,
        &takes_file(&[], &[take(150_000), take(150_000)]),
        &Way { pace: &pace, here: true, ..Way::default() },
    )
    .unwrap();
    if step == Step::Prepared {
        for StoredRecording { run, tracks, .. } in sink.sink.stored() {
            let put = PreparedPut { run: *run, tracks: tracks.clone(), range: None, over: vec![] };
            store.prepare_put(MACHINE, put, Aborted::Refuse).unwrap();
        }
    }
    if step == Step::Shown {
        show(&store, sink.sink.stored());
    }
    wait_for_the_end(&store);
}

/// Runs the child until it is ready, and kills it.
fn killed(path: &Path) {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "takes::stored::import_child", "--ignored", "--nocapture"]);
    let piped = child.env(ROLE, path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = piped.spawn().unwrap();
    let lines = std::io::BufRead::lines(std::io::BufReader::new(child.stdout.take().unwrap()));
    let ready = lines.map_while(Result::ok).any(|line| line.ends_with("ready"));
    // SIGKILL, which leaves no core
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ready, "the child ended before");
}

#[test]
fn an_app_killed_during_an_import_finds_its_runs_by_the_mark() {
    std::thread::scope(|scope| {
        for (n, step) in STEPS.into_iter().enumerate() {
            scope.spawn(move || {
                let folder = tempfile::tempdir().unwrap();
                let path = folder.path().join("project");
                std::fs::write(path.with_extension("step"), n.to_string()).unwrap();
                // beside it: an import that was shown, and a run that nothing ever showed and that no import made
                let store = open(&path);
                let mut before = Watched::new(&store, "before");
                import(&mut before, &takes_file(&[], &[take(10)]), &Way::default()).unwrap();
                let old = before.sink.stored()[0].run;
                show(&store, before.sink.stored());
                let mut other = store
                    .begin_run(&record("other"), RunOptions { kept_back: true, ..RunOptions::deterministic() })
                    .unwrap();
                other.close(eventfull_store::CloseAs::Closed).unwrap();
                let beside = BTreeSet::from([old, other.id()]);
                store.close().unwrap();
                drop((store, before, other));

                killed(&path);

                let store = open(&path);
                let runs: BTreeSet<RunId> = store.project().state().runs.into_keys().filter(|run| !beside.contains(run)).collect();
                assert_eq!(runs.len(), if step == Step::Between { 1 } else { 2 }, "{step:?}");
                let left: BTreeSet<RunId> = StoreRecordings::left_over(&store, |name| name == "cut off").unwrap().into_iter().collect();
                if step == Step::Shown {
                    assert_eq!((left, shown(&store)), (BTreeSet::new(), &runs | &BTreeSet::from([old])));
                    return;
                }
                assert_eq!(left, runs, "{step:?}");
                assert_eq!(shown(&store), BTreeSet::from([old]), "{step:?}");
                assert_eq!(StoreRecordings::left_over(&store, |name| name == "before").unwrap(), []);
                StoreRecordings::take_back(&store, &runs.iter().copied().collect::<Vec<_>>()).unwrap();
                assert_eq!(StoreRecordings::left_over(&store, |_| true).unwrap(), [], "{step:?}");
                assert_eq!(shown(&store), BTreeSet::from([old]), "{step:?}");
                assert!(store.project().undo_next_of(PERSON).is_some(), "the import before can be undone");
            });
        }
    });
}
