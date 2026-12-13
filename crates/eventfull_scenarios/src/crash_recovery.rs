//! `crash-recovery`: a project file cut at seeded random bytes, as a crash leaves it, and each cut opened: what
//! comes back, and how long the open takes.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_core::{RunId, TrackId};
use eventfull_datagen::Rng;
use eventfull_samples::store::{FRAMES, LiveSample, SampleStore};
use eventfull_scenario::{Scenario, ScenarioEntry, Setup, Size, Stage, StepCtx, StepError, StepInfo};
use eventfull_store::{Refused, Store, StoreError, StoreOptions};
use eventfull_time::{Tick, TickSpan, Ticks};

inventory::submit! {
    ScenarioEntry {
        name: "crash-recovery",
        title: "A crash at a random byte, and the recovery",
        about: "A project with a closed run and a run being written; the file's bytes as a crash at a seeded random \
                byte leaves them, each opened: the closed run whole, the open run's items a prefix of those written.",
        make: CrashRecovery::make,
    }
}

const STEPS: &[StepInfo] = &[
    StepInfo {
        name: "write",
        about: "a project with a closed run, then a run being written, its writer left open",
    },
    StepInfo {
        name: "crash",
        about: "the file's bytes up to seeded random points copied, as a crash leaves them",
    },
    StepInfo {
        name: "recover",
        about: "each copy opened: runs recovered, the closed run whole, the open run a prefix",
    },
];

/// The events track of the run being written.
const LIVE_LABEL: &str = "bus.live";
/// Items pushed between two flushes of the project file.
const BLOCK_ITEMS: usize = 1_000;
/// Ticks between two items of the run being written: 1 ms ([eventfull_samples::store::LiveSample::push]).
const LIVE_STEP: Ticks = Ticks(1_000_000);

/// One crash point: the bytes kept, and what an open of them gave.
#[derive(Debug, Clone)]
struct Cut {
    bytes: u64,
    path: PathBuf,
    opened: Option<Opened>,
}

/// What an open of a cut recovered.
#[derive(Debug, Clone, Copy)]
struct Opened {
    took: Duration,
    /// Items of the run being written read back, a prefix of those written; None when they are not.
    live: Option<u64>,
    /// Items of the closed run's CAN track read back.
    frames: u64,
}

/// The scenario's state between steps.
pub(crate) struct CrashRecovery {
    scratch: PathBuf,
    seed: u64,
    size: Size,
    sample: Option<SampleStore>,
    /// The run being written: its id and track, its items pushed.
    live: Option<(RunId, TrackId, u64)>,
    /// The file's length once the closed run is in it, and at the end.
    closed_bytes: u64,
    cuts: Vec<Cut>,
    /// The whole file opened after the crash, for the window.
    whole: Option<Arc<Store>>,
    /// The writer of the run being written, never closed.
    writer: Option<LiveSample>,
}

impl CrashRecovery {
    #[expect(clippy::unnecessary_wraps, reason = "the signature ScenarioEntry::make takes")]
    fn make(setup: &Setup<'_>) -> Result<Box<dyn Scenario>, StepError> {
        Ok(Box::new(Self {
            scratch: setup.scratch.to_path_buf(),
            seed: setup.seed,
            size: setup.size,
            sample: None,
            live: None,
            closed_bytes: 0,
            cuts: Vec::new(),
            whole: None,
            writer: None,
        }))
    }

    fn sample(&self) -> Result<&SampleStore, StepError> {
        self.sample.as_ref().ok_or_else(|| "no project yet".into())
    }

    fn write(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let sample = SampleStore::new_in(&self.scratch, self.seed)?;
        sample.store.project().flush()?;
        self.closed_bytes = std::fs::metadata(sample.project_path())?.len();
        let items = self.size.pick(5_000usize, 50_000, 500_000);
        let mut live = sample.live(LIVE_LABEL)?;
        let mut left = items;
        while left > 0 {
            let n = left.min(BLOCK_ITEMS);
            live.push(n)?;
            sample.store.project().flush()?;
            left -= n;
        }
        self.live = Some((live.run(), live.track, items as u64));
        // The writer stays open to the end: what is in the file then is what a crash leaves.
        self.writer = Some(live);
        ctx.count("closed run", self.closed_bytes, "B");
        ctx.count("file", std::fs::metadata(sample.project_path())?.len(), "B");
        ctx.count("items written", items as u64, "items");
        self.sample = Some(sample);
        Ok(())
    }

    fn crash(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let path = self.sample()?.project_path().to_path_buf();
        let bytes = std::fs::read(&path)?;
        let len = bytes.len() as u64;
        let n = self.size.pick(3usize, 50, 500);
        let mut rng = Rng::new(self.seed);
        // Half anywhere in the file, half in the bytes of the run being written, which are few beside the closed run's.
        let open_bytes = len.saturating_sub(self.closed_bytes).max(1);
        let mut points: Vec<u64> = (0..n)
            .map(|k| {
                if k % 2 == 0 {
                    rng.next_u64() % len.max(1)
                } else {
                    self.closed_bytes + rng.next_u64() % open_bytes
                }
            })
            .collect();
        points.push(len);
        points.sort_unstable();
        points.dedup();
        let name = path.file_name().ok_or("the project file has no name")?;
        for (k, &cut) in points.iter().enumerate() {
            let dir = self.scratch.join(format!("cut-{k:04}"));
            std::fs::create_dir(&dir)?;
            let copy = dir.join(name);
            let kept = bytes.get(..usize::try_from(cut)?).ok_or("a cut past the file's end")?;
            std::fs::write(&copy, kept)?;
            self.cuts.push(Cut { bytes: cut, path: copy, opened: None });
        }
        ctx.count("cuts", self.cuts.len() as u64, "");
        ctx.count("file", len, "B");
        Ok(())
    }

    fn recover(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let (run, track, written) = self.live.ok_or("no run written yet")?;
        let frames_track = self.sample()?.tracks[0];
        let mut refused = Vec::new();
        let last = self.cuts.len().saturating_sub(1);
        for (k, cut) in self.cuts.iter_mut().enumerate() {
            let t0 = Instant::now();
            match Store::open(&cut.path, StoreOptions::deterministic()) {
                Ok(store) => {
                    let took = t0.elapsed();
                    let live = live_prefix(&store, run, track)?;
                    let frames = count_items(&store, frames_track)?;
                    cut.opened = Some(Opened { took, live, frames });
                    if k == last {
                        self.whole = Some(Arc::new(store));
                    }
                }
                Err(e) => refused.push((cut.bytes, e.to_string())),
            }
        }
        self.report(ctx, written, &refused);
        Ok(())
    }

    /// The metrics and checks of the recovery.
    fn report(&self, ctx: &mut StepCtx, written: u64, refused: &[(u64, String)]) {
        let opened: Vec<(u64, Opened)> = self.cuts.iter().filter_map(|c| c.opened.map(|o| (c.bytes, o))).collect();
        ctx.count("opened", opened.len() as u64, "");
        ctx.count("refused", refused.len() as u64, "");
        let mut took: Vec<f64> = opened.iter().map(|(_, o)| o.took.as_secs_f64() * 1e3).collect();
        took.sort_by(f64::total_cmp);
        for (name, q) in [("open p50", 0.5), ("open max", 1.0)] {
            if let Some(v) = crate::quantile(&took, q) {
                ctx.metric(name, v, "ms");
            }
        }
        let not_prefix: Vec<u64> = opened.iter().filter(|(_, o)| o.live.is_none()).map(|(b, _)| *b).collect();
        ctx.check(
            "the open run's items are a prefix of those written",
            not_prefix.is_empty(),
            if not_prefix.is_empty() {
                String::new()
            } else {
                format!("not at cuts {not_prefix:?}")
            },
        );
        let back: Vec<u64> = opened.iter().filter_map(|(_, o)| o.live).collect();
        let falls = back.windows(2).any(|w| matches!(w, [a, b] if b < a));
        ctx.check("more bytes never give fewer items", !falls, if falls { format!("{back:?}") } else { String::new() });
        if let Some(whole) = back.last() {
            ctx.count("items back from the whole file", *whole, "items");
            ctx.count("items lost with the whole file", written.saturating_sub(*whole), "items");
            ctx.check("never more items than written", *whole <= written, format!("{whole} of {written}"));
        }
        let short: Vec<(u64, u64)> = opened
            .iter()
            .filter(|(b, o)| *b >= self.closed_bytes && o.frames != FRAMES as u64)
            .map(|(b, o)| (*b, o.frames))
            .collect();
        ctx.check(
            "the closed run is whole in every cut past it",
            short.is_empty(),
            if short.is_empty() {
                String::new()
            } else {
                format!("short at {short:?}")
            },
        );
        let late: Vec<&(u64, String)> = refused.iter().filter(|(b, _)| *b >= self.closed_bytes).collect();
        ctx.check(
            "every cut past the closed run opens",
            late.is_empty(),
            if late.is_empty() { String::new() } else { format!("{late:?}") },
        );
    }
}

/// How many items of `track` in `run` read back, when they are the first ones written ([LIVE_STEP] apart from
/// tick 0, ordinals from 0); None when they are not. A run the cut left out reads as none.
fn live_prefix(store: &Store, run: RunId, track: TrackId) -> Result<Option<u64>, StepError> {
    let Ok(held) = store.read_run(run) else { return Ok(Some(0)) };
    let read = match held.events.items(track, None) {
        Ok(r) => r,
        Err(StoreError::Refused(Refused::UnknownTrackId { .. })) => return Ok(Some(0)),
        Err(e) => return Err(e.into()),
    };
    let prefix = read.items.iter().enumerate().all(|(i, it)| {
        it.ordinal == i as u64 && i64::try_from(i).is_ok_and(|k| k.checked_mul(LIVE_STEP.0) == Some(it.start)) && !it.suspect
    });
    Ok(prefix.then_some(read.items.len() as u64))
}

/// Items of `track` in the current run of `store`.
fn count_items(store: &Store, track: TrackId) -> Result<u64, StepError> {
    let Some(layer) = store.layers(track).into_iter().next() else {
        return Ok(0);
    };
    let held = store.read_run(layer.run)?;
    Ok(held.events.items(track, None)?.items.len() as u64)
}

impl Scenario for CrashRecovery {
    fn steps(&self) -> &'static [StepInfo] {
        STEPS
    }

    fn step(&mut self, i: usize, ctx: &mut StepCtx) -> Result<(), StepError> {
        match i {
            0 => self.write(ctx),
            1 => self.crash(ctx),
            2 => self.recover(ctx),
            _ => Err(format!("crash-recovery has no step {i}").into()),
        }
    }

    fn stage(&self) -> Stage {
        let written = self.live.map_or(0, |(_, _, n)| n);
        let span_ns = (i64::try_from(written).unwrap_or(i64::MAX).saturating_mul(LIVE_STEP.0)).max(2_000_000_000);
        let span = TickSpan::new(Tick(0), Tick(span_ns));
        let mut notes = vec![format!(
            "closed run: {} B; items written to {LIVE_LABEL}: {written}",
            self.closed_bytes
        )];
        if !self.cuts.is_empty() {
            notes.push(format!("cuts: {}", self.cuts.len()));
        }
        if let Some(Some(o)) = self.cuts.last().map(|c| c.opened) {
            notes.push(format!("whole file reopened: {} of {written} items back", o.live.unwrap_or(0)));
        }
        let store = self.whole.clone().or_else(|| self.sample.as_ref().map(|s| Arc::clone(&s.store)));
        Stage { store, span, notes, comments: false }
    }
}
