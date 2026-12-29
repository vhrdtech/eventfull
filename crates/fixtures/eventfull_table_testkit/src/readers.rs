//! The test every module of readers passes.

use core::cell::Cell;
use core::ops::ControlFlow;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use eventfull_feed_api::{BLOCK_MIN, FRAME_MIN, HowOwned, Limits, UNPACKED_MIN};
use eventfull_module_api::{GroupValueOwned, Shape, ShapeOwned};
use eventfull_module_host::TokioTimer;
use eventfull_program_testkit::{check_program, check_shape};
use eventfull_reader_api::{
    CONTRACT, FileHeadOwned, FileInfoOwned, FoundOwned, HEAD_BYTES_MAX, NextOwned, ReaderInfoOwned, ReaderModuleDyn, Readers, ReadersOwned,
    RecordingOwned, RequestOwned, RestOwned, Sure, WantedOwned, WantedRecordingOwned,
};
use eventfull_table_api::{BlockOwned, JobErrorOwned};
use eventfull_table_client::ReaderClient;
use eventfull_table_host::{FeedLink, Opening, OwnError, Progress, RunError, recognise};
use exact_units::Bytes;
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use wire_weaver::shrink_wrap::prelude::*;
use ww_tape::TrackNum;

use crate::recorded::{REFUSED, Recorded, Recorder, Refuses, check_recorded};
use crate::refusal::{is_bad_call, is_gone, refusal, rows_as_text};
use crate::steps::given_settings;

/// Calls after which a reader is stopped, each once.
const STOPS_MAX: u32 = 200;
/// No reader of a test's file is called so often.
const CALLS_MAX: u32 = 1 << 20;
/// Lengths a file is cut to, and places it is damaged at, spread over it.
const DAMAGES_MAX: usize = 300;
/// The same for a program, where each call goes through two pipes.
const PROGRAM_DAMAGES_MAX: usize = 25;
/// The rows a reader may give of a damaged file: a damaged length must not fill the memory.
const RESULT_BYTES_MAX: Bytes<u64> = Bytes::new(256 << 20);

/// A file a reader reads.
#[derive(Debug, Clone, Copy)]
pub struct Sample<'a> {
    /// The id of the reader.
    pub reader: &'a str,
    /// The name of the file.
    pub name: &'a str,
    /// Its bytes. Made by the test, never a file of somebody.
    pub bytes: &'a [u8],
}

/// Everything that a reader made of a file.
#[derive(Debug, Clone)]
pub struct Whole {
    /// What the file holds.
    pub found: FoundOwned,
    /// The rows of its parts.
    pub rows: Vec<BlockOwned>,
    /// Its recordings, by their place in what was found.
    pub recordings: BTreeMap<u16, Recorded>,
    /// What only the reading could show.
    pub rest: RestOwned,
}

/// Checks that `module` keeps the contract, with each of the `files` of its readers:
///
/// - What it says about itself is what an app accepts, and an app can read the model of every settings group. Every reader
///   has a file here.
/// - The reader knows its file, says what it holds, and gives all rows of it; the same each time. A part alone has the rows
///   it has among the others.
/// - The file cut short at any place or with damaged bytes is refused with a reason or read, never a fault, and never more
///   rows than fit in memory. So is an empty file.
/// - Calls that are not due end the job. A reader stopped at any call is gone, and the next file reads as before.
///
/// Settings are the defaults but for those in `settings`. A reader's own tests check what it reads.
///
/// It is for readers of tables. One that gives recordings goes through [check_recordings], which checks its tables too.
///
/// # Panics
///
/// When the module does otherwise, with what it did. When a file of it holds a recording.
pub fn check_readers(module: &dyn ReaderModuleDyn, files: &[Sample<'_>], settings: &[GroupValueOwned]) {
    check(module, None, files, settings, DAMAGES_MAX);
}

/// Checks a module as [check_readers] does, and the recordings that its readers give:
///
/// - A recording is the same, bit for bit, in frames and blocks of any size, written on a thread of its own or in turns
///   with the module. So is each recording and each track alone.
/// - It has the tracks that were said, as many items as the file states or a reason in `short`, and each item is a whole one
///   of its type.
/// - A damaged file is refused with a reason, or gives its good part: a track that has fewer items than the file states is
///   in `short`.
/// - A reader stopped at any call, also while a recording is written, is gone. So is one whose recording the app refuses,
///   each once, or fails to write.
/// - A second job that wants recordings meanwhile is refused as busy, and the first one goes on.
///
/// `link` attaches the feeds of this module: `FeedLink::in_app(|request, carrier| module.attach(request, carrier))`.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_recordings(module: &dyn ReaderModuleDyn, link: FeedLink<'_>, files: &[Sample<'_>], settings: &[GroupValueOwned]) {
    check(module, Some(link), files, settings, DAMAGES_MAX);
}

/// Frames and blocks of other sizes than usual: the least there may be, and an odd one.
fn odd_limits() -> [Limits; 3] {
    let least = Limits {
        frame: FRAME_MIN,
        block: BLOCK_MIN,
        unpacked: UNPACKED_MIN,
        ..Limits::DEFAULT
    };
    [
        least,
        Limits { frame: Bytes::new(3001), ..Limits::DEFAULT },
        Limits { block: Bytes::new(70_001), ..Limits::DEFAULT },
    ]
}

fn check(
    module: &dyn ReaderModuleDyn,
    mut link: Option<FeedLink<'_>>,
    files: &[Sample<'_>],
    settings: &[GroupValueOwned],
    damages_max: usize,
) {
    let cx = CallContext::local();
    let shape = block_on(module.module().shape(&cx)).expect("the shape of the module");
    check_shape(&shape);
    let readers = readers_of(&shape).readers;
    for info in &readers {
        assert!(files.iter().any(|file| file.reader == info.id), "no file for the reader {}", info.id);
    }
    let checked = |file: &Sample<'_>| {
        let place = readers.iter().position(|info| info.id == file.reader);
        let place = place.unwrap_or_else(|| panic!("the module has no reader {}", file.reader));
        let settings = given_settings(&shape, &readers[place].settings, settings);
        (place, settings)
    };
    let mut wholes = Vec::new();
    for file in files {
        let (place, settings) = checked(file);
        let checked = Checked {
            module,
            link: link.as_ref(),
            cx: &cx,
            readers: &readers,
            place,
            settings,
            name: file.name,
            damages_max,
        };
        wholes.push(checked.all(file.bytes));
    }
    for limits in odd_limits() {
        // the same link for ever: the module counts its attaches
        link = link.map(|link| link.with_limits(limits));
        let Some(link) = &link else { return };
        for (file, whole) in files.iter().zip(&wholes).filter(|(_, whole)| !whole.recordings.is_empty()) {
            let (place, settings) = checked(file);
            let request = request(&readers[place], file.name, file.bytes, settings);
            for here in [false, true] {
                let case = format!("{}, frames of {} and blocks of {} bytes", file.name, limits.frame.value, limits.block.value);
                let way = Way { link: Some(link), here, ..Way::default() };
                let read = read_until(module, &readers[place], request.clone(), file.bytes, &way);
                same(&case, &read.unwrap_or_else(|e| panic!("{case}: {e}: {e:?}")), whole);
            }
        }
    }
}

/// Checks that the module `program`, a program of its own, keeps the contract.
///
/// It is checked as by [check_readers] and [check_recordings] with fewer damaged files, over its standard input and output, and as by
/// [check_program] with its shape file and its end.
///
/// Give the program by `Path::new(env!("CARGO_BIN_EXE_my_module"))`.
///
/// # Panics
///
/// When the module does otherwise, with what it did.
pub fn check_readers_program(program: &Path, files: &[Sample<'_>], settings: &[GroupValueOwned]) {
    check_program::<ReaderClient>(program, &CONTRACT, |client| {
        let attach = async |request| client.attach(&CallContext::local(), request).await;
        let link = FeedLink::new(Arc::new(TokioTimer::start()), attach);
        check(client, Some(link), files, settings, PROGRAM_DAMAGES_MAX);
    });
}

/// The readers a shape tells of.
fn readers_of(shape: &ShapeOwned) -> ReadersOwned {
    let bytes = shape.to_ww_bytes_owned().expect("the shape as bytes");
    let read = Shape::read(&bytes).expect("a shape an app accepts");
    Readers::of(&read).expect("readers an app accepts");
    let served = shape.serves.iter().find(|served| served.contract.crate_id == CONTRACT.id).expect("the contract");
    ReadersOwned::from_ww_bytes_owned(&served.about).expect("the readers, read before")
}

/// Reads all parts of a file with the reader `info`: what it holds, its rows, and what only they could show.
///
/// # Errors
///
/// As [Opening::found] and [Reading::run](eventfull_table_host::Reading::run).
pub fn read_all(
    module: &dyn ReaderModuleDyn,
    info: &ReaderInfoOwned,
    name: &str,
    bytes: &[u8],
    settings: Vec<GroupValueOwned>,
) -> Result<(FoundOwned, Vec<BlockOwned>, RestOwned), RunError> {
    let way = Way { choose: &tables, ..Way::default() };
    let whole = read_until(module, info, request(info, name, bytes, settings), bytes, &way)?;
    Ok((whole.found, whole.rows, whole.rest))
}

/// Reads all parts and all recordings of a file with the reader `info`. `link` is as for [check_recordings]; a module
/// has one for all its files.
///
/// # Errors
///
/// As [read_all].
pub fn read_whole(
    module: &dyn ReaderModuleDyn,
    link: &FeedLink<'_>,
    info: &ReaderInfoOwned,
    name: &str,
    bytes: &[u8],
    settings: Vec<GroupValueOwned>,
) -> Result<Whole, RunError> {
    let way = Way { link: Some(link), ..Way::default() };
    read_until(module, info, request(info, name, bytes, settings), bytes, &way)
}

fn request(info: &ReaderInfoOwned, name: &str, bytes: &[u8], settings: Vec<GroupValueOwned>) -> RequestOwned {
    RequestOwned {
        reader: info.id.clone(),
        file: FileInfoOwned { name: name.to_owned(), size: bytes.len() as u64 },
        settings,
    }
}

/// How a file is read.
#[derive(Clone, Copy)]
struct Way<'a, 'm> {
    link: Option<&'a FeedLink<'m>>,
    /// The recordings are written on the thread that reads.
    here: bool,
    choose: &'a dyn Fn(&FoundOwned) -> WantedOwned,
    /// The number of the call at which it stops.
    stop: Option<u32>,
    refuses: Refuses,
}

impl Default for Way<'_, '_> {
    fn default() -> Self {
        Self {
            link: None,
            here: true,
            choose: &everything,
            stop: None,
            refuses: Refuses::default(),
        }
    }
}

/// All parts and all recordings.
fn everything(found: &FoundOwned) -> WantedOwned {
    let recordings = (0_u16..).zip(&found.recordings);
    let all = |(recording, found): (u16, &RecordingOwned)| WantedRecordingOwned { recording, tracks: numbers(found) };
    WantedOwned { recordings: recordings.map(all).collect(), ..tables(found) }
}

/// The tracks of a recording, rising.
fn numbers(found: &RecordingOwned) -> Vec<TrackNum> {
    let mut numbers: Vec<_> = found.tracks.iter().map(|track| track.def.number).collect();
    numbers.sort_unstable();
    numbers
}

/// All parts.
fn tables(found: &FoundOwned) -> WantedOwned {
    WantedOwned {
        parts: (0..).take(found.parts.len()).collect(),
        ..WantedOwned::default()
    }
}

fn read_until(
    module: &dyn ReaderModuleDyn,
    info: &ReaderInfoOwned,
    request: RequestOwned,
    bytes: &[u8],
    way: &Way<'_, '_>,
) -> Result<Whole, RunError> {
    let mut recorder = Recorder {
        refuses: way.refuses,
        bytes_max: RESULT_BYTES_MAX.value,
        ..Recorder::default()
    };
    let read = read_into(module, info, request, bytes, way, &mut recorder);
    let how = match &read {
        Ok(_) => "done",
        Err(RunError::Stopped) => "cancelled",
        Err(RunError::Refused { .. }) => "refused",
        Err(error) if error.is_fault_of_module() => "faulty",
        Err(_) => "failed",
    };
    assert!(
        recorder.closed.is_empty() || recorder.closed == [how],
        "{read:?}: the sink heard {:?}",
        recorder.closed
    );
    read
}

fn read_into(
    module: &dyn ReaderModuleDyn,
    info: &ReaderInfoOwned,
    request: RequestOwned,
    mut bytes: &[u8],
    way: &Way<'_, '_>,
    recorder: &mut Recorder,
) -> Result<Whole, RunError> {
    let cx = CallContext::local();
    let calls = Cell::new(0);
    let pace = |_: Progress| {
        calls.set(calls.get() + 1);
        if way.stop == Some(calls.get()) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    block_on(async {
        let mut opening = Opening::new(module, &cx, info, request).await?.bytes_max(RESULT_BYTES_MAX);
        if let Some(link) = way.link {
            opening = opening.feed_link(link);
        }
        if way.here {
            opening = opening.store_here();
        }
        let found = opening.found(&mut bytes, &pace).await?;
        let wanted = (way.choose)(&found);
        assert!(
            way.link.is_some() || wanted.recordings.is_empty(),
            "the reader {} gives recordings: check it by `check_recordings`",
            info.id
        );
        let places: Vec<_> = wanted.recordings.iter().map(|wanted| wanted.recording).collect();
        let mut rows = Vec::new();
        let mut sink = |block| {
            rows.push(block);
            Ok::<(), OwnError>(())
        };
        let rest = opening.read(wanted).await?.run(&mut bytes, &mut sink, recorder, &pace).await?;
        let mut recordings = BTreeMap::new();
        for (place, (how, recorded)) in places.into_iter().zip(core::mem::take(&mut recorder.recordings)) {
            assert_eq!(how, HowOwned::Finished, "recording {place} of a job that is done");
            check_recorded(&info.id, place, &found.recordings[usize::from(place)], &recorded, &rest);
            recordings.insert(place, recorded);
        }
        Ok(Whole { found, rows, recordings, rest })
    })
}

/// A file and its reader.
struct Checked<'a, 'm> {
    module: &'a dyn ReaderModuleDyn,
    link: Option<&'a FeedLink<'m>>,
    cx: &'a CallContext,
    readers: &'a [ReaderInfoOwned],
    /// The reader's place.
    place: usize,
    settings: Vec<GroupValueOwned>,
    name: &'a str,
    damages_max: usize,
}

impl<'m> Checked<'_, 'm> {
    fn all(&self, bytes: &[u8]) -> Whole {
        self.known(bytes);
        let whole = self.read("whole", bytes, &everything);
        let whole = whole.unwrap_or_else(|e| panic!("{}: its own file is refused: {e:?}", self.name));
        self.parts(bytes, &whole);
        self.recordings(bytes, &whole);
        self.damaged(bytes);
        self.wrong_calls(bytes);
        self.stopped(bytes);
        if !whole.recordings.is_empty() {
            self.refused(bytes, &whole);
            self.busy(bytes);
        }
        same(
            &format!("{}, later", self.name),
            &self.read("again", bytes, &everything).expect("read before"),
            &whole,
        );
        whole
    }

    fn info(&self) -> &ReaderInfoOwned {
        &self.readers[self.place]
    }

    fn request(&self, bytes: &[u8]) -> RequestOwned {
        request(self.info(), self.name, bytes, self.settings.clone())
    }

    fn way(&self) -> Way<'_, 'm> {
        Way { link: self.link, ..Way::default() }
    }

    fn read(&self, case: &str, bytes: &[u8], choose: &dyn Fn(&FoundOwned) -> WantedOwned) -> Result<Whole, JobErrorOwned> {
        let way = Way { choose, ..self.way() };
        let read = read_until(self.module, self.info(), self.request(bytes), bytes, &way);
        refusal(&format!("{}, {case}", self.name), read)
    }

    /// How sure the reader is of a file with these bytes; none where it does not know it.
    fn guess(&self, case: &str, bytes: &[u8]) -> Option<Sure> {
        let head = FileHeadOwned {
            file: FileInfoOwned { name: self.name.to_owned(), size: bytes.len() as u64 },
            head: bytes[..bytes.len().min(HEAD_BYTES_MAX)].to_vec(),
        };
        let guesses = block_on(recognise(self.module, self.cx, self.readers, &head));
        let guesses = guesses.unwrap_or_else(|e| panic!("{}, {case}: a file it does not know is a fault: {e:?}", self.name));
        guesses.iter().find(|guess| usize::from(guess.reader) == self.place).map(|guess| guess.sure)
    }

    fn known(&self, bytes: &[u8]) {
        let sure = self.guess("whole", bytes);
        assert!(
            matches!(sure, Some(Sure::Sure | Sure::Perhaps)),
            "{}: the reader does not know its file: {sure:?}",
            self.name
        );
    }

    /// Each part alone is as it is among the others.
    fn parts(&self, bytes: &[u8], whole: &Whole) {
        for part in (0_u16..).take(whole.found.parts.len()) {
            let case = format!("part {part} alone");
            let choose = move |_: &FoundOwned| WantedOwned { parts: vec![part], ..WantedOwned::default() };
            let alone = self.read(&case, bytes, &choose).unwrap_or_else(|e| panic!("{}, {case}: {e:?}", self.name));
            let among: Vec<_> = whole.rows.iter().filter(|block| block.table == part).cloned().collect();
            assert_eq!(rows_as_text(&alone.rows), rows_as_text(&among), "{}, {case}: other rows", self.name);
        }
    }

    /// Each recording and each track alone is as it is among the others.
    fn recordings(&self, bytes: &[u8], whole: &Whole) {
        for (&recording, among) in &whole.recordings {
            let all = numbers(&whole.found.recordings[usize::from(recording)]);
            let alone = all.iter().map(|track| vec![*track]).filter(|_| all.len() > 1);
            for tracks in alone.chain([all.clone()]) {
                let case = format!("{}, tracks {tracks:?} of recording {recording} alone", self.name);
                let choose = |_: &FoundOwned| WantedOwned {
                    parts: vec![],
                    recordings: vec![WantedRecordingOwned { recording, tracks: tracks.clone() }],
                };
                let alone = self.read(&case, bytes, &choose).unwrap_or_else(|e| panic!("{case}: {e:?}"));
                let wanted = among.tracks.iter().filter(|(number, _)| tracks.contains(number));
                let among = Recorded {
                    tracks: wanted.map(|(number, track)| (*number, track.clone())).collect(),
                };
                alone.recordings[&recording].same(&among).unwrap_or_else(|what| panic!("{case}: {what}"));
            }
        }
    }

    /// An app that refuses any recording, or cannot write it, ends the job and nothing else.
    fn refused(&self, bytes: &[u8], whole: &Whole) {
        let read = |refuses| read_until(self.module, self.info(), self.request(bytes), bytes, &Way { refuses, ..self.way() });
        for recording in 0..whole.recordings.len() {
            let ended = read(Refuses { recording: Some(recording), items: false });
            let is_refused = matches!(&ended, Err(RunError::Refused { reason }) if reason == REFUSED);
            assert!(is_refused, "{}: recording {recording} is refused: {ended:?}", self.name);
        }
        let ended = read(Refuses { recording: None, items: true });
        assert!(matches!(ended, Err(RunError::Sink(_))), "{}: no item can be written: {ended:?}", self.name);
        same(
            &format!("{}, after a refusal", self.name),
            &self.read("after a refusal", bytes, &everything).expect("read before"),
            whole,
        );
    }

    /// One job at a time reads recordings.
    fn busy(&self, bytes: &[u8]) {
        let Some(link) = self.link else { return };
        let recordings = |found: &FoundOwned| WantedOwned { parts: vec![], ..everything(found) };
        let begun = async || {
            let opening = Opening::new(self.module, self.cx, self.info(), self.request(bytes)).await?;
            let mut opening = opening.feed_link(link);
            let found = opening.found(&mut { bytes }, &|_| ControlFlow::Continue(())).await?;
            opening.read(recordings(&found)).await
        };
        block_on(async {
            let first = begun().await.unwrap_or_else(|e| panic!("{}: its recordings alone: {e:?}", self.name));
            let second = begun().await.map(drop);
            let is_busy = matches!(&second, Err(RunError::Module(JobErrorOwned::Busy { .. })));
            assert!(is_busy, "{}: two jobs read recordings at once: {second:?}", self.name);
            let mut recorder = Recorder { bytes_max: RESULT_BYTES_MAX.value, ..Recorder::default() };
            let mut rows = |_| Ok::<(), OwnError>(());
            let ended = first.run(&mut { bytes }, &mut rows, &mut recorder, &|_| ControlFlow::Continue(())).await;
            ended.unwrap_or_else(|e| panic!("{}: the first job after a second one was refused: {e:?}", self.name));
        });
    }

    /// Nothing in a file makes a reader break the contract.
    fn damaged(&self, bytes: &[u8]) {
        let every = bytes.len().div_ceil(self.damages_max).max(1);
        for len in (0..bytes.len()).step_by(every) {
            let case = format!("cut to {len} bytes");
            self.guess(&case, &bytes[..len]);
            self.read(&case, &bytes[..len], &everything).ok();
        }
        for at in (0..bytes.len()).step_by(every) {
            for change in [0x01, 0x80, 0xFF] {
                let mut damaged = bytes.to_vec();
                damaged[at] ^= change;
                let case = format!("byte {at} changed by {change:#04x}");
                self.guess(&case, &damaged);
                self.read(&case, &damaged, &everything).ok();
            }
        }
    }

    /// Calls of a host that breaks the contract end the job.
    fn wrong_calls(&self, bytes: &[u8]) {
        let begin = || block_on(self.module.begin(self.cx, self.request(bytes))).expect("the file is taken");
        let job = begin();
        is_bad_call("bytes nobody asked for", &block_on(self.module.give(self.cx, job, vec![0])));
        is_gone("bytes nobody asked for", &block_on(self.module.take(self.cx, job)));
        let job = begin();
        let first = WantedOwned { parts: vec![0], ..WantedOwned::default() };
        is_bad_call("a choice before anything is found", &block_on(self.module.read(self.cx, job, first)));
        let job = begin();
        let first = block_on(self.module.take(self.cx, job)).expect("the first step");
        if let NextOwned::Give(ask) = first.next {
            let more = vec![0; ask.len as usize + 1];
            is_bad_call("more bytes than asked for", &block_on(self.module.give(self.cx, job, more)));
        } else {
            block_on(self.module.cancel(self.cx, job)).expect("a job can be cancelled");
        }
        is_gone("a job that ended", &block_on(self.module.take(self.cx, job)));
        let no_reader = RequestOwned {
            reader: format!("{}-other", self.info().id),
            ..self.request(bytes)
        };
        assert!(block_on(self.module.begin(self.cx, no_reader)).is_err(), "a reader that is not there begins");
    }

    /// A reader stopped at any call leaves nothing behind.
    fn stopped(&self, bytes: &[u8]) {
        let stopped = |stop| {
            let way = Way { stop: Some(stop), ..self.way() };
            match read_until(self.module, self.info(), self.request(bytes), bytes, &way) {
                Err(RunError::Stopped) => true,
                Ok(_) => false,
                Err(e) => panic!("{}: stopped at call {stop}: {e:?}", self.name),
            }
        };
        if (1..=STOPS_MAX).all(stopped) {
            // a recording may begin late: further calls, each twice as far as the one before
            (1..u32::BITS)
                .map_while(|n| STOPS_MAX.checked_shl(n))
                .take_while(|stop| *stop < CALLS_MAX)
                .all(stopped);
        }
    }
}

/// Fails unless both are the same, bit for bit.
fn same(case: &str, read: &Whole, whole: &Whole) {
    let told = |whole: &Whole| format!("{:?}\n{}\n{:?}", whole.found, rows_as_text(&whole.rows).join("\n"), whole.rest);
    assert_eq!(told(read), told(whole), "{case}: not the same");
    assert!(read.recordings.keys().eq(whole.recordings.keys()), "{case}: other recordings");
    for (place, recorded) in &read.recordings {
        recorded
            .same(&whole.recordings[place])
            .unwrap_or_else(|what| panic!("{case}: recording {place}: {what}"));
    }
}
