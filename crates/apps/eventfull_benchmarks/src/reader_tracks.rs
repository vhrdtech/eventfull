//! What a recording costs that a reader brings in: an hour of stereo sound at 48 kHz and 16 bits (DATA-10).
//!
//! The reader is that of `eventfull_takes_trial`, in the app and as the program `trial_takes`, confined and started as an app
//! does it. `cargo build --release -p eventfull_table_trial --bins` puts it and its relay beside this binary. The file lies in
//! the page cache, and each run goes into a project file of its own in the scratch folder.
//!
//! Beside the wall time stands the CPU time of the app and that of the module, whose start is in it. The first cases say what
//! a part costs alone; two are ways past a module: the samples straight into the sink, and symphonia into a series writer.

use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Read as _, Write as _};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_feed::{RunsError, WriteItems as _};
use eventfull_feed_api::{HowOwned, RunId};
use eventfull_feed_store::StoreRecordings;
use eventfull_module_host::TokioTimer;
use eventfull_program_testkit::Bench;
use eventfull_reader_api::{
    BeginError, FileInfoOwned, FoundOwned, JobEnd, ReaderModuleDyn, RecordingOwned, RecordingSink, RequestOwned, WantedOwned,
    WantedRecordingOwned,
};
use eventfull_reader_module::value;
use eventfull_store::{CloseAs, RunOptions, SeriesChain, Store, StoreOptions};
use eventfull_symphonia::SoundFile;
use eventfull_table_client::ReaderProgram;
use eventfull_table_host::{ByteSource, FeedLink, Opening, OwnError, TURN};
use eventfull_takes_trial::{NOTES, Piece, SOUND, Take, TakesSettings, record, recording, takes, takes_file};
use eventfull_time::Tick;
use exact_units::{Micros, Nanos};
use futures_lite::future::block_on;
use wire_weaver::CallContext;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use crate::block_feed::Back;
use crate::run_file::project_path;

/// The program of the reader and its relay, as cargo names them.
const PROGRAMS: [&str; 2] = ["trial_takes", "table_relay"];
const RATE: u32 = 48_000;
/// Stereo samples of the recording: an hour.
const SAMPLES: usize = 3600 * RATE as usize;
/// How often each case runs.
const ROUNDS: usize = 3;
/// Samples that the reader reads and writes at once: 1 KiB of the file, and 1 MiB, the most that one call brings.
const SMALL: u32 = 256;
const LARGE: u32 = 262_144;
/// Recordings without a sample: what is left is their begin, attach and end.
const EMPTY: usize = 200;
/// Bytes of a megabyte.
const MB: f64 = 1e6;

type Failed = Box<dyn Error + Send + Sync>;

/// How the reader runs.
#[derive(Clone, Copy)]
enum Runs {
    /// In the app.
    Here,
    /// As a confined program.
    Confined,
}

/// Where the samples go.
#[derive(Clone, Copy)]
enum Into {
    /// Nobody wants them, so they stay with the reader.
    Nowhere,
    /// They come back and are dropped.
    Dropped,
    /// Into a run, written on a thread of its own.
    Run,
    /// The same, written on the thread of the job.
    RunHere,
    /// The same in turns, as a page does it.
    RunInTurns,
}

/// What a round took.
#[derive(Clone, Copy, Default)]
struct Took {
    wall: Duration,
    app: Duration,
    module: Option<Duration>,
}

/// Runs the cases whose name has `only` in it, all by an empty one, in folder `scratch`, with the programs beside this binary.
pub(crate) fn run(scratch: &str, only: &str) -> Result<(), Failed> {
    let programs = beside()?;
    let dir = tempfile::tempdir_in(scratch)?;
    let files = Files::made(dir.path())?;
    println!(
        "== an hour of stereo i16 at 48 kHz, {:.0} MB; the middle one of {ROUNDS} rounds by its wall time",
        mb(SAMPLES * 4)
    );
    println!("{:<52} {:>8} {:>8} {:>8} {:>8}", "case", "wall s", "MB/s", "app s", "module s");
    let report =
        |case: &str, round: &mut dyn FnMut() -> Result<Took, Failed>| if case.contains(only) { report(case, round) } else { Ok(()) };
    report("read the file only", &mut || timed(|| files.read_only()))?;
    report("symphonia into a series writer, no module", &mut || files.symphonia(scratch))?;
    report("the samples into the sink, no module", &mut || files.sink_alone(scratch))?;
    let cases = [
        ("confined, large reads, nothing comes back", Runs::Confined, LARGE, Into::Nowhere),
        ("confined, large reads, the samples are dropped", Runs::Confined, LARGE, Into::Dropped),
        ("confined, large reads, into a run", Runs::Confined, LARGE, Into::Run),
        ("confined, small reads, into a run", Runs::Confined, SMALL, Into::Run),
        ("confined, large reads, into a run on one thread", Runs::Confined, LARGE, Into::RunHere),
        ("in the app, large reads, the samples are dropped", Runs::Here, LARGE, Into::Dropped),
        ("in the app, large reads, into a run", Runs::Here, LARGE, Into::Run),
        ("in the app, small reads, into a run", Runs::Here, SMALL, Into::Run),
        ("in the app, large reads, into a run on one thread", Runs::Here, LARGE, Into::RunHere),
        ("in the app, large reads, into a run in turns", Runs::Here, LARGE, Into::RunInTurns),
    ];
    for (name, runs, batch, into) in cases {
        report(name, &mut || read(&programs, scratch, &files.take, runs, batch, into))?;
    }
    for (name, runs) in [("confined, empty", Runs::Confined), ("in the app, empty", Runs::Here)] {
        if !name.contains(only) {
            continue;
        }
        let took = middle(|| read(&programs, scratch, &files.empty, runs, LARGE, Into::Run))?;
        let each = took.wall.as_secs_f64() * 1e3 / EMPTY as f64;
        println!("{name}: {each:.2} ms for each of {EMPTY} recordings without a sample");
    }
    Ok(())
}

/// The programs beside this binary.
fn beside() -> Result<[String; 2], Failed> {
    let path = |name: &str| -> Result<String, Failed> {
        let mut program = std::env::current_exe()?;
        program.set_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        if program.is_file() {
            Ok(program.to_str().ok_or("the path of the programs is no text")?.to_owned())
        } else {
            Err(format!("{} is no program: build the bins of eventfull_table_trial with the same profile", program.display()).into())
        }
    };
    Ok([path(PROGRAMS[0])?, path(PROGRAMS[1])?])
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / MB
}

/// The middle one of [ROUNDS] by its wall time.
fn middle(mut round: impl FnMut() -> Result<Took, Failed>) -> Result<Took, Failed> {
    let mut rounds = (0..ROUNDS).map(|_| round()).collect::<Result<Vec<_>, _>>()?;
    rounds.sort_by_key(|took| took.wall);
    Ok(rounds[ROUNDS / 2])
}

fn report(case: &str, round: impl FnMut() -> Result<Took, Failed>) -> Result<(), Failed> {
    let took = middle(round)?;
    let module = took.module.map_or_else(|| "-".to_owned(), |time| format!("{:.2}", time.as_secs_f64()));
    let wall = took.wall.as_secs_f64();
    println!("{case:<52} {wall:>8.2} {:>8.0} {:>8.2} {module:>8}", mb(SAMPLES * 4) / wall, took.app.as_secs_f64());
    Ok(())
}

/// The CPU time of this process, every thread.
fn cpu_time() -> Duration {
    #[cfg(unix)]
    {
        let time = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
        Duration::new(time.tv_sec.unsigned_abs(), time.tv_nsec.try_into().unwrap_or_default())
    }
    #[cfg(not(unix))]
    {
        Duration::ZERO
    }
}

/// The CPU time of the programs that this one started and that ended, in steps of 10 ms; None where the system does not say.
fn cpu_time_of_ended() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // the name of the program may hold anything, so the fields are counted from the bracket behind it
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_whitespace().skip(13);
    let ticks: u64 = fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?;
    Some(Duration::from_millis(ticks * 10))
}

fn timed(work: impl FnOnce() -> Result<(), Failed>) -> Result<Took, Failed> {
    let (cpu, began) = (cpu_time(), Instant::now());
    work()?;
    Ok(Took {
        wall: began.elapsed(),
        app: cpu_time().saturating_sub(cpu),
        module: None,
    })
}

/// The recording as a file of the trial's format and as WAV, and a file of recordings without a sample.
struct Files {
    take: PathBuf,
    wav: PathBuf,
    empty: PathBuf,
}

/// Two tones with a little noise, so that they pack as sound does.
fn stereo() -> Vec<i16> {
    let mut noise = 0x2545_f491_u32;
    let mut out = Vec::with_capacity(2 * SAMPLES);
    for n in 0..SAMPLES {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let at = n as f64 / f64::from(RATE) * std::f64::consts::TAU;
        let hiss = f64::from(noise >> 26) - 32.0;
        out.extend([
            (8000.0 * (at * 440.0).sin() + hiss) as i16,
            (5000.0 * (at * 97.0).sin() - hiss) as i16,
        ]);
    }
    out
}

impl Files {
    fn made(dir: &Path) -> Result<Self, Failed> {
        let path = |name: &str| dir.join(name);
        let files = Self {
            take: path("hour.take"),
            wav: path("hour.wav"),
            empty: path("empty.take"),
        };
        let empty = Take { channels: 2, period: Micros::new(21), pieces: vec![] };
        std::fs::write(&files.empty, takes_file(&[], &vec![empty; EMPTY]))?;
        let samples = stereo();
        let mut wav = BufWriter::new(File::create(&files.wav)?);
        wav.write_all(&wav_head(samples.len() * 2)?)?;
        for chunk in samples.chunks(1 << 16) {
            wav.write_all(&chunk.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<u8>>())?;
        }
        wav.into_inner()?.sync_all()?;
        let take = Take {
            channels: 2,
            period: Micros::new(21),
            pieces: vec![Piece::Samples(samples)],
        };
        let mut file = File::create(&files.take)?;
        file.write_all(&takes_file(&[], &[take]))?;
        // no round pays for the disk that takes these files
        file.sync_all()?;
        Ok(files)
    }

    fn read_only(&self) -> Result<(), Failed> {
        let mut file = File::open(&self.take)?;
        let mut block = vec![0; 1 << 20];
        while file.read(&mut block)? > 0 {}
        Ok(())
    }

    /// Without a module and its contract: the decoder beside the writer.
    fn symphonia(&self, scratch: &str) -> Result<Took, Failed> {
        let (_dir, store) = store(scratch)?;
        let said = said()?;
        timed(|| {
            let mut writer = store.begin_run(&record("wav"), RunOptions::deterministic())?;
            for clock in &said.clocks {
                writer.add_clock(&(&clock.clock).try_into()?)?;
            }
            let mut series = writer.add_series_track(&said.tracks[0].def, Tick(0), None, SeriesChain::Shared)?;
            let (mut sound, mut block) = (SoundFile::open_path(&self.wav)?, Vec::<i16>::new());
            while sound.next_block(&mut block)?.is_some() {
                series.push_samples(&block)?;
            }
            drop(series);
            writer.close(CloseAs::Closed)?;
            Ok(())
        })
    }

    /// Without a module: the bytes of the file straight into the sink that stores recordings.
    fn sink_alone(&self, scratch: &str) -> Result<Took, Failed> {
        let (_dir, store) = store(scratch)?;
        let said = said()?;
        let mut sink = sink(&store);
        timed(|| {
            let mut file = File::open(&self.wav)?;
            file.read_exact(&mut [0; WAV_HEAD])?;
            let (_, mut writer) = sink.begin(&said, &[SOUND])?;
            for clock in &said.clocks {
                writer.define(&DescribeOwned::Clock(clock.definition()))?;
            }
            writer.define(&DescribeOwned::Track(said.tracks[0].def.clone()))?;
            writer.begin_track(SOUND, ItemNum::ZERO)?;
            writer.start_samples(SOUND, SeriesGrid::start(0, 0, ww_tape::Magnitude::ONE))?;
            let mut block = vec![0; 1 << 20];
            loop {
                let len = file.read(&mut block)?;
                if len == 0 {
                    break;
                }
                let values: Vec<i16> = block[..len].as_chunks().0.iter().map(|two| i16::from_le_bytes(*two)).collect();
                writer.push_flagged(SOUND, &values, 0)?;
            }
            writer.end(SOUND, &HowOwned::Finished)?;
            sink.end(writer, &HowOwned::Finished)?;
            Ok(())
        })
    }
}

/// Bytes of the head of the WAV file.
const WAV_HEAD: usize = 44;

fn wav_head(data: usize) -> Result<Vec<u8>, Failed> {
    let data = u32::try_from(data)?;
    let mut head = Vec::with_capacity(WAV_HEAD);
    head.extend(b"RIFF");
    head.extend((data + 36).to_le_bytes());
    head.extend(b"WAVEfmt ");
    head.extend(16_u32.to_le_bytes());
    // PCM of two channels
    head.extend([1, 0, 2, 0]);
    head.extend(RATE.to_le_bytes());
    head.extend((RATE * 4).to_le_bytes());
    // 4 bytes a stereo sample, 16 bits a number
    head.extend([4, 0, 16, 0]);
    head.extend(b"data");
    head.extend(data.to_le_bytes());
    Ok(head)
}

/// The recording as the reader says it, for the ways without one.
fn said() -> Result<RecordingOwned, Failed> {
    recording(1, 2, Nanos::new(21_000), SAMPLES as u64).map_err(|error| format!("{error:?}").into())
}

/// A store in a folder of its own under `scratch`.
fn store(scratch: &str) -> Result<(tempfile::TempDir, Arc<Store>), Failed> {
    let dir = tempfile::tempdir_in(scratch)?;
    let store = Store::open(&project_path(dir.path()), StoreOptions::deterministic())?;
    Ok((dir, Arc::new(store)))
}

fn sink(store: &Arc<Store>) -> StoreRecordings {
    let begin = |recording: &RecordingOwned| Ok((record(&recording.name), RunOptions::deterministic()));
    StoreRecordings::new(Arc::clone(store), "bench", begin)
}

/// A file that is read where the reader asks.
struct OnDisk(File);

impl ByteSource for OnDisk {
    fn bytes(&mut self, at: u64, len: u32) -> Result<Vec<u8>, OwnError> {
        use std::io::{Seek as _, SeekFrom};
        let mut bytes = vec![0; len as usize];
        self.0.seek(SeekFrom::Start(at))?;
        self.0.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// A round of a reader over the file at `path`.
fn read(programs: &[String; 2], scratch: &str, path: &Path, runs: Runs, batch: u32, into: Into) -> Result<Took, Failed> {
    let (_dir, store) = store(scratch)?;
    match runs {
        Runs::Here => {
            let module = takes();
            let link = FeedLink::in_app(|request, carrier| module.attach(request, carrier));
            timed(|| block_on(job(&module, &link, path, batch, into, &store)))
        }
        Runs::Confined => {
            let before = cpu_time_of_ended();
            let bench = Bench::new(&programs[0], &programs[1], ReaderProgram::start);
            let mut took = bench.run(async |program| {
                let cx = CallContext::local();
                let cx = &cx;
                let link = FeedLink::new(Arc::new(TokioTimer::start()), async move |request| program.attach(cx, request).await);
                let (cpu, began) = (cpu_time(), Instant::now());
                job(program, &link, path, batch, into, &store).await?;
                Ok::<_, Failed>(Took {
                    wall: began.elapsed(),
                    app: cpu_time().saturating_sub(cpu),
                    module: None,
                })
            })?;
            drop(bench.end(ReaderProgram::end));
            took.module = cpu_time_of_ended().zip(before).map(|(now, before)| now.saturating_sub(before));
            Ok(took)
        }
    }
}

/// The whole file through `module`, as an app reads it.
async fn job(
    module: &dyn ReaderModuleDyn,
    link: &FeedLink<'_>,
    path: &Path,
    batch: u32,
    into: Into,
    store: &Arc<Store>,
) -> Result<(), Failed> {
    let cx = CallContext::local();
    let mut file = OnDisk(File::open(path)?);
    let info = takes().readers().readers.remove(0);
    let request = RequestOwned {
        reader: info.id.clone(),
        file: FileInfoOwned { name: "hour.take".to_owned(), size: file.0.metadata()?.len() },
        settings: vec![value(&TakesSettings { batch }).map_err(|error| format!("{error:?}"))?],
    };
    let mut opening = Opening::new(module, &cx, &info, request).await?.feed_link(link);
    if matches!(into, Into::RunHere | Into::RunInTurns) {
        opening = opening.store_here();
    }
    if let Into::RunInTurns = into {
        let began = Instant::now();
        opening = opening.in_turns(move || began.elapsed(), TURN);
    }
    let pace = |_| ControlFlow::Continue(());
    let found = opening.found(&mut file, &pace).await?;
    let reading = opening.read(wanted(&found, into)).await?;
    let mut rows = |_| Ok::<(), OwnError>(());
    if let Into::Nowhere | Into::Dropped = into {
        reading.run(&mut file, &mut rows, &mut Drops, &pace).await?;
    } else {
        reading.run(&mut file, &mut rows, &mut sink(store), &pace).await?;
    }
    Ok(())
}

/// Every recording, or only the notes of each, of which there are none.
fn wanted(found: &FoundOwned, into: Into) -> WantedOwned {
    let tracks = if let Into::Nowhere = into {
        vec![NOTES]
    } else {
        vec![SOUND, NOTES]
    };
    let recordings = (0..).take(found.recordings.len());
    WantedOwned {
        parts: vec![],
        recordings: recordings.map(|recording| WantedRecordingOwned { recording, tracks: tracks.clone() }).collect(),
    }
}

/// Takes every recording and keeps nothing.
struct Drops;

impl RecordingSink for Drops {
    type Writer = Back;

    fn begin(&mut self, _: &RecordingOwned, _: &[TrackNum]) -> Result<(RunId, Back), BeginError> {
        Ok((RunId { record: [1; 16], nonce: 1 }, Back::default()))
    }

    fn end(&mut self, _: Back, _: &HowOwned) -> Result<(), RunsError> {
        Ok(())
    }

    fn close(&mut self, _: JobEnd<'_>) -> Result<(), RunsError> {
        Ok(())
    }
}
