//! Recordings: a made file read in the app and by a confined program.

mod cost;
mod faults;
mod honest;
mod host;
mod hostile;
mod own;
mod patience;
mod stored;
mod turns;

use core::pin::pin;
use core::sync::atomic::{AtomicU64, Ordering};
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use std::sync::{Arc, Mutex};
use std::task::Wake;

use eventfull_feed::{Broken, Carrier, LinkOptions, MemoryEnd, MemoryLink};
use eventfull_feed_api::{AttachOwned, AttachedOwned, Feed as _, FeedErrorOwned, FrameOwned, Limits};
use eventfull_module_host::EndReason;
use eventfull_program_testkit::Bench;
use eventfull_reader_module::api::{FoundOwned, NextOwned, ReaderModule, WantedOwned, WantedRecordingOwned};
use eventfull_reader_module::tables::{JobErrorOwned, ValuesOwned};
use eventfull_reader_module::{Module, value};
use eventfull_table_client::ReaderProgram;
use eventfull_table_trial::{NOTES, Piece, SOUND, Take, TakesSettings, takes, takes_file};
use exact_units::{Bytes, Micros};
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::call::CallError;

use host::{Got, Job, Track, all, read};

const PROGRAM: &str = env!("CARGO_BIN_EXE_trial_takes");
const RELAY: &str = env!("CARGO_BIN_EXE_table_relay");

/// The levels of the made file.
const LEVELS: [u16; 3] = [3, 1, 2];

/// `count` samples of `channels` that differ from each other.
fn samples(count: usize, channels: usize) -> Vec<i16> {
    (0..count * channels).map(|n| i16::try_from(n * 31 % 30_011).unwrap()).collect()
}

/// Two takes: one of a million numbers, one with a gap at every place.
fn made() -> Vec<Take> {
    let long = Take {
        channels: 2,
        period: Micros::new(21),
        pieces: vec![
            Piece::Samples(samples(400_000, 2)),
            Piece::Note(7, 1),
            Piece::Samples(samples(100_000, 2)),
            Piece::Note(900, 2),
        ],
    };
    let holes = Take {
        channels: 1,
        period: Micros::new(10),
        pieces: vec![
            Piece::Lost(5),
            Piece::Samples(samples(1000, 1)),
            Piece::Lost(70),
            Piece::Lost(7),
            Piece::Samples(samples(300, 1)),
            Piece::Lost(9),
            Piece::NotesLost(4),
        ],
    };
    vec![long, holes]
}

/// What a take is by its file: the samples keep their place in time, whatever is lost before them.
fn expected(take: &Take) -> [Track; 2] {
    let period = i64::from(take.period.get()) * 1000;
    let (mut sound, mut notes) = (Track::default(), Track::default());
    let (mut n, mut noted) = (0, 0);
    // gaps that follow each other are one or several: they are told as they were written
    for piece in &take.pieces {
        match piece {
            Piece::Samples(values) => {
                for sample in values.chunks(take.channels.into()) {
                    sound.samples.push((n, n.cast_signed() * period, sample.to_vec()));
                    n += 1;
                }
                sound.mark = None;
            }
            Piece::Lost(count) => {
                sound.gaps.push((n, (*count).into()));
                n += u64::from(*count);
                sound.mark = Some(n.cast_signed() * period);
            }
            Piece::Note(at, value) => {
                notes.items.push((noted, *at, value.to_le_bytes().to_vec()));
                noted += 1;
            }
            Piece::NotesLost(count) => {
                notes.gaps.push((noted, (*count).into()));
                noted += u64::from(*count);
            }
        }
    }
    (sound.end, notes.end) = (Some(n), Some(noted));
    [sound, notes]
}

fn assert_whole(got: &Got, takes: &[Take], case: &str) {
    for (recording, take) in (0..).zip(takes) {
        let [sound, notes] = expected(take);
        assert!(got.tracks[&(recording, SOUND)] == sound, "{case}: the samples of take {recording} differ");
        assert_eq!(got.tracks[&(recording, NOTES)], notes, "{case}: the notes of take {recording}");
    }
    assert_eq!(got.tracks.len(), takes.len() * 2, "{case}");
}

fn job(file: &[u8], batch: u32, frame: u32) -> Job<'_> {
    Job {
        reader: "takes",
        file,
        settings: vec![value(&TakesSettings { batch }).unwrap()],
        limits: Limits { frame: Bytes::new(frame), ..Limits::DEFAULT },
        choose: all,
    }
}

/// A link that carries at most `window` frames, and neither delays nor breaks.
fn link(window: usize) -> (MemoryEnd, MemoryEnd) {
    let options = LinkOptions {
        frames_max: window,
        delay_max: Duration::ZERO,
        cut_permille: 0,
        break_permille: 0,
    };
    MemoryLink::new(1, options).connect()
}

/// Attaches `module` in the app, its end changed by `change`.
fn attach(
    module: &Module,
    window: usize,
    change: impl Fn(MemoryEnd) -> Box<dyn Carrier>,
    request: &AttachOwned,
) -> Result<(AttachedOwned, MemoryEnd), String> {
    let (theirs, ours) = link(window);
    let answer = module.attach(request, change(theirs)).map_err(|e| format!("{e:?}"))?;
    Ok((answer, ours))
}

/// The file read in the app.
fn in_place(module: &Module, window: usize, job: &Job<'_>) -> Result<Got, String> {
    let attach = async |request| attach(module, window, |end| Box::new(end), &request);
    block_on(read(module, attach, job)).map(|(got, _)| got)
}

#[test]
fn a_file_is_the_same_for_every_batch_and_window() {
    let takes_made = made();
    let file = takes_file(&LEVELS, &takes_made);
    let module = takes();
    let mut first = None;
    for (batch, window, frame) in [
        (4096, 8, 64 << 10),
        (1_000_000, 1, 64 << 10),
        (977, 64, 5000),
        (333, 2, 64 << 10),
        (50_000, 3, 1024),
    ] {
        let case = format!("batches of {batch}, {window} frames of {frame}");
        let got = in_place(&module, window, &job(&file, batch, frame)).unwrap_or_else(|e| panic!("{case}: {e}"));
        assert_whole(&got, &takes_made, &case);
        assert_eq!(got.rows[0].columns[0].values, ValuesOwned::U16(LEVELS.to_vec()), "{case}");
        let first = first.get_or_insert_with(|| got.clone());
        assert!(*first == got, "{case}: another result");
    }
}

/// The way of an app: the program is allowed, confined and started, and its frames come over its pipes.
#[test]
fn a_confined_program_gives_what_the_reader_gives_in_the_app() {
    let takes_made = made();
    let file = takes_file(&LEVELS, &takes_made);
    let there = in_place(&takes(), 8, &job(&file, 4096, 64 << 10)).unwrap();
    let bench = Bench::new(PROGRAM, RELAY, ReaderProgram::start);
    // the attaches to a program are counted over all its jobs
    let mut attaches = 0;
    for (batch, frame) in [(4096, 64 << 10), (300_000, 64 << 10), (700, 3000)] {
        let got = bench.run(async |program| {
            let cx = CallContext::local();
            let attach = async |request: AttachOwned| {
                attaches += 1;
                let request = AttachOwned { number: attaches, ..request };
                program.attach(&cx, request).await.map_err(|e| format!("{e:?}"))
            };
            read(program, attach, &job(&file, batch, frame)).await
        });
        let (got, cost) = got.unwrap_or_else(|e| panic!("batches of {batch}: {e}"));
        assert!(got == there, "batches of {batch}: not as in the app");
        assert!(cost.bytes >= file.len() as u64, "{cost:?}");
    }
    assert_eq!(bench.end(ReaderProgram::end).reason, EndReason::Asked);
}

/// Tells the count of taken frames only when it was asked for it so often again.
struct Late<C> {
    inner: C,
    told: u64,
    polls: u32,
    /// How often a count was told late.
    delays: Arc<AtomicU64>,
}

/// More polls than a call of the module makes by itself.
const LATE_POLLS: u32 = 20;

impl<C: Carrier> Carrier for Late<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        if self.inner.taken() > self.told {
            self.polls += 1;
            if self.polls >= LATE_POLLS {
                (self.told, self.polls) = (self.inner.taken(), 0);
                self.delays.fetch_add(1, Ordering::Relaxed);
            }
            cx.waker().wake_by_ref();
        }
        self.inner.poll_ready(cx)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        self.inner.send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        self.inner.poll_receive(cx)
    }

    fn taken(&self) -> u64 {
        self.told
    }
}

#[test]
fn a_late_count_of_taken_frames_hangs_nothing() {
    let takes_made = made();
    let file = takes_file(&LEVELS, &takes_made);
    let module = takes();
    for window in [1, 2, 8] {
        let delays = Arc::new(AtomicU64::new(0));
        let late = |inner| -> Box<dyn Carrier> { Box::new(Late { inner, told: 0, polls: 0, delays: Arc::clone(&delays) }) };
        let attach = async |request| attach(&module, window, late, &request);
        let (got, _) = block_on(read(&module, attach, &job(&file, 4096, 64 << 10))).unwrap();
        assert_whole(&got, &takes_made, &format!("{window} frames"));
        let delays = delays.load(Ordering::Relaxed);
        assert!(delays > 4, "{delays} late counts");
    }
}

#[test]
fn samples_keep_their_time_over_gaps_at_every_place() {
    let some = || Piece::Samples(samples(3, 1));
    let places = [
        ("start", vec![Piece::Lost(2), some()]),
        ("inside", vec![some(), Piece::Lost(2), some()]),
        ("end", vec![some(), Piece::Lost(2)]),
        ("everywhere", vec![Piece::Lost(1), some(), Piece::Lost(4), some(), Piece::Lost(6)]),
        ("alone", vec![Piece::Lost(5)]),
        ("nothing", vec![]),
        ("notes alone", vec![Piece::NotesLost(3)]),
        ("notes", vec![Piece::NotesLost(3), Piece::Note(5, 1), Piece::NotesLost(1)]),
    ];
    for (place, pieces) in places {
        let take = Take { channels: 1, period: Micros::new(4), pieces };
        let file = takes_file(&[], core::slice::from_ref(&take));
        let got = in_place(&takes(), 8, &job(&file, 2, 64 << 10)).unwrap_or_else(|e| panic!("{place}: {e}"));
        assert_whole(&got, &[take], place);
    }
}

#[test]
fn what_nobody_wants_does_not_come() {
    fn notes_of_the_second(_: &FoundOwned) -> WantedOwned {
        let recordings = vec![WantedRecordingOwned { recording: 1, tracks: vec![NOTES] }];
        WantedOwned { parts: vec![], recordings }
    }
    let takes_made = made();
    let file = takes_file(&LEVELS, &takes_made);
    let job = Job { choose: notes_of_the_second, ..job(&file, 4096, 64 << 10) };
    let got = in_place(&takes(), 8, &job).unwrap();
    assert_eq!(got.rows, []);
    let [_, notes] = expected(&takes_made[1]);
    assert_eq!(got.tracks.into_iter().collect::<Vec<_>>(), [((1, NOTES), notes)]);
}

/// Counts how often it is woken.
#[derive(Default)]
struct Woken(AtomicU64);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// Never tells that anything was taken.
struct Mute(MemoryEnd);

impl Carrier for Mute {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        self.0.poll_ready(cx)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        self.0.send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        self.0.poll_receive(cx)
    }

    fn taken(&self) -> u64 {
        0
    }
}

/// A job of [takes] whose first recording is open and has no feed yet.
fn opened(module: &Module, file: &[u8]) -> eventfull_reader_module::tables::JobId {
    opened_by(module, file)
}

fn opened_by(module: &impl ReaderModule, file: &[u8]) -> eventfull_reader_module::tables::JobId {
    let cx = CallContext::local();
    let job = job(file, 4096, 64 << 10);
    let request = eventfull_reader_module::api::RequestOwned {
        reader: "takes".to_owned(),
        file: eventfull_reader_module::api::FileInfoOwned { name: "a".to_owned(), size: file.len() as u64 },
        settings: job.settings,
    };
    block_on(async {
        let id = module.begin(&cx, request).await.unwrap();
        let mut step = module.take(&cx, id).await.unwrap();
        loop {
            step = match step.next {
                NextOwned::Give(ask) => {
                    let bytes = file[ask.at as usize..][..ask.len as usize].to_vec();
                    module.give(&cx, id, bytes).await.unwrap()
                }
                NextOwned::Choose(found) => match module.read(&cx, id, all(&found)).await {
                    Ok(step) => step,
                    Err(CallError::Api(JobErrorOwned::Busy { .. })) => return id,
                    Err(e) => panic!("{e:?}"),
                },
                NextOwned::Take { .. } => module.take(&cx, id).await.unwrap(),
                NextOwned::Open { .. } => return id,
                other => panic!("{other:?}"),
            };
        }
    })
}

fn request(number: u32) -> AttachOwned {
    AttachOwned {
        number,
        inputs: vec![],
        output: eventfull_feed_api::RunId { record: [1; 16], nonce: 1 },
        go_on: vec![],
        limits: Limits::DEFAULT,
        delay_max: eventfull_feed_api::DELAY_MAX,
    }
}

#[test]
fn a_cancel_ends_a_call_that_waits_for_a_count() {
    let file = takes_file(&LEVELS, &made());
    let module = takes();
    let cx = CallContext::local();
    let id = opened(&module, &file);
    let (_, _ours) = attach(&module, 2, |end| Box::new(Mute(end)), &request(1)).unwrap();
    let mut step = block_on(module.take(&cx, id)).unwrap();
    while let NextOwned::Give(ask) = step.next {
        let bytes = file[ask.at as usize..][..ask.len as usize].to_vec();
        step = block_on(module.give(&cx, id, bytes)).unwrap();
    }
    assert!(matches!(step.next, NextOwned::Room { .. }), "{step:?}");
    let woken = Arc::new(Woken::default());
    let waker = Waker::from(Arc::clone(&woken));
    let mut call = pin!(module.take(&cx, id));
    assert!(call.as_mut().poll(&mut Context::from_waker(&waker)).is_pending(), "the count is not there");
    let before = woken.0.load(Ordering::Relaxed);
    block_on(module.cancel(&cx, id)).unwrap();
    assert!(woken.0.load(Ordering::Relaxed) > before, "nobody woke the call");
    let Poll::Ready(answer) = call.as_mut().poll(&mut Context::from_waker(&waker)) else {
        panic!("the call still waits");
    };
    assert!(matches!(answer, Err(CallError::Api(JobErrorOwned::NoJob))), "{answer:?}");
}

#[test]
fn one_job_at_a_time_reads_recordings() {
    let file = takes_file(&LEVELS, &made());
    let module = takes();
    let cx = CallContext::local();
    let first = opened(&module, &file);
    let busy = in_place(&module, 8, &job(&file, 4096, 64 << 10)).unwrap_err();
    assert!(busy.contains("Busy"), "{busy}");
    // rows alone need no feed
    let rows = |found: &FoundOwned| WantedOwned { recordings: vec![], ..all(found) };
    let got = in_place(&module, 8, &Job { choose: rows, ..job(&file, 4096, 64 << 10) }).unwrap();
    assert_eq!((got.rows.len(), got.tracks.len()), (1, 0));
    block_on(module.cancel(&cx, first)).unwrap();
    in_place(&module, 8, &job(&file, 4096, 64 << 10)).unwrap();
}

#[test]
fn an_attach_that_nobody_waits_for_is_refused() {
    let module = takes();
    let refused = |request: &AttachOwned| attach(&module, 8, |end| Box::new(end), request).unwrap_err();
    assert!(refused(&request(1)).contains("no recording waits for a feed"));
    let file = takes_file(&LEVELS, &made());
    let id = opened(&module, &file);
    let position = eventfull_feed_api::Next { track: SOUND, item: ww_tape::ItemNum::new(3) };
    let goes_on = refused(&AttachOwned { go_on: vec![position], ..request(1) });
    assert!(goes_on.contains("Bad"), "{goes_on}");
    attach(&module, 8, |end| Box::new(end), &request(1)).unwrap();
    assert!(refused(&request(2)).contains("no recording waits for a feed"), "it has one");
    block_on(module.cancel(&CallContext::local(), id)).unwrap();
    assert!(refused(&request(3)).contains("no recording waits for a feed"), "the job is gone");
}

/// In the app there is no link whose streams the feed of the contract could open.
#[test]
fn the_feed_of_a_module_in_the_app_says_how_to_attach() {
    let module = takes();
    let answer = block_on(module.feed().attach(&CallContext::local(), request(1)));
    let Err(CallError::Api(FeedErrorOwned::Refused(why))) = answer else {
        panic!("{answer:?}");
    };
    assert!(why.contains("Module::attach"), "{why}");
}

/// A host that goes away breaks the carrier, and the job ends with a sentence that does not blame the module.
#[test]
fn a_feed_that_breaks_ends_the_job() {
    let file = takes_file(&LEVELS, &made());
    let module = takes();
    let broken = Mutex::new(None);
    let attach = async |request: AttachOwned| {
        let memory = MemoryLink::new(
            1,
            LinkOptions {
                frames_max: 2,
                delay_max: Duration::ZERO,
                cut_permille: 0,
                break_permille: 0,
            },
        );
        let (theirs, ours) = memory.connect();
        let answer = module.attach(&request, Box::new(theirs)).map_err(|e| format!("{e:?}"))?;
        memory.break_now();
        *broken.lock().unwrap() = Some(memory);
        Ok((answer, ours))
    };
    let error = block_on(read(&module, attach, &job(&file, 4096, 64 << 10))).unwrap_err();
    assert!(error.starts_with("The app ended the feed of recording 0"), "{error}");
    in_place(&module, 8, &job(&file, 4096, 64 << 10)).unwrap();
}
