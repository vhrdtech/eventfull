//! `project-layers`: a rerun put over part of a run as a result layer, undone and redone, then read back by a second
//! open of the file.

use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::{EntryRef, FactRef, Layer, TrackId};
use eventfull_samples::store::SampleStore;
use eventfull_scenario::{Scenario, ScenarioEntry, Setup, Size, Stage, StepCtx, StepError, StepInfo};
use eventfull_store::{Follow, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan, Ticks};

inventory::submit! {
    ScenarioEntry {
        name: "project-layers",
        title: "A rerun as a result layer, undone and redone",
        about: "A project with a closed run; a rerun of part of its phase current is put over it as a result layer, \
                undone, redone, and found again by a second open of the file.",
        make: ProjectLayers::make,
    }
}

const STEPS: &[StepInfo] = &[
    StepInfo {
        name: "write",
        about: "a project with a closed run: CAN frames, errors and a phase current, made current",
    },
    StepInfo {
        name: "rerun",
        about: "a rerun of the phase's samples 5000 to 15000 put over the run as a result layer",
    },
    StepInfo {
        name: "undo",
        about: "the put undone: the phase shows the first run alone",
    },
    StepInfo {
        name: "redo",
        about: "the undo undone: the rerun's layer is back",
    },
    StepInfo { name: "cycles", about: "undo and redo again, many times, timed" },
    StepInfo {
        name: "read-back",
        about: "a second open of the file, read-only, finds the same layers",
    },
];

/// The rerun's first sample and count, at 10 kHz: 0.5 s to 1.5 s.
const RERUN_FIRST: u32 = 5_000;
const RERUN_SAMPLES: u32 = 10_000;
/// The sample run's length on the 1 GHz host clock: two seconds.
const RUN_SPAN: Ticks = Ticks(2_000_000_000);

/// The scenario's state between steps.
pub(crate) struct ProjectLayers {
    scratch: PathBuf,
    seed: u64,
    size: Size,
    sample: Option<SampleStore>,
    /// The rerun's put.
    put: Option<FactRef>,
    /// The undo of the put, which the redo takes.
    undone: Option<EntryRef>,
    /// The phase's layers as the redo left them.
    layers: Vec<Layer>,
}

impl ProjectLayers {
    // spirit-level: allow(near-duplicate-fns) each scenario's constructor fills its own state from the same setup
    #[expect(clippy::unnecessary_wraps, reason = "the signature ScenarioEntry::make takes")]
    fn make(setup: &Setup<'_>) -> Result<Box<dyn Scenario>, StepError> {
        Ok(Box::new(Self {
            scratch: setup.scratch.to_path_buf(),
            seed: setup.seed,
            size: setup.size,
            sample: None,
            put: None,
            undone: None,
            layers: Vec::new(),
        }))
    }

    fn sample(&self) -> Result<&SampleStore, StepError> {
        self.sample.as_ref().ok_or_else(|| "no project yet".into())
    }

    fn phase(&self) -> Result<TrackId, StepError> {
        Ok(self.sample()?.tracks[2])
    }

    fn put(&self) -> Result<FactRef, StepError> {
        self.put.ok_or_else(|| "no rerun put yet".into())
    }

    fn phase_layers(&self) -> Result<Vec<Layer>, StepError> {
        Ok(self.sample()?.store.layers(self.phase()?))
    }

    fn write(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let sample = SampleStore::new_in(&self.scratch, self.seed)?;
        ctx.count("CAN frames", eventfull_samples::store::FRAMES as u64, "items");
        ctx.count("phase samples", eventfull_samples::store::PHASE_SAMPLES as u64, "samples");
        self.sample = Some(sample);
        let layers = self.phase_layers()?;
        ctx.check_eq("layers of the phase", &layers.len(), &1);
        Ok(())
    }

    fn rerun(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let run = self.sample()?.rerun_phase(RERUN_FIRST, RERUN_SAMPLES)?;
        let layers = self.phase_layers()?;
        ctx.check_eq("layers of the phase", &layers.len(), &2);
        let top = layers.last().ok_or("the phase has no layer")?;
        ctx.check_eq("the top layer is the rerun's", &top.run, &run);
        let span = TickSpan::new(Tick(i64::from(RERUN_FIRST) * 100_000), Tick(i64::from(RERUN_FIRST + RERUN_SAMPLES) * 100_000));
        ctx.check_eq("the top layer's range", &top.range.map(|r| r.span), &span);
        self.put = top.put();
        Ok(())
    }

    fn undo(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let store = &self.sample()?.store;
        self.undone = Some(store.undo_entry(EntryRef::Fact(self.put()?))?);
        let layers = self.phase_layers()?;
        ctx.check_eq("layers of the phase", &layers.len(), &1);
        let gone = layers.iter().all(|l| l.put() != self.put);
        ctx.check("the rerun's layer is gone", gone, if gone { String::new() } else { format!("{layers:?}") });
        Ok(())
    }

    fn redo(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let store = &self.sample()?.store;
        let undo = self.undone.ok_or("nothing undone yet")?;
        store.redo_entry(undo)?;
        let layers = self.phase_layers()?;
        ctx.check_eq("layers of the phase", &layers.len(), &2);
        ctx.check_eq("the top layer is the rerun's put", &layers.last().and_then(|l| l.put()), &self.put);
        self.layers = layers;
        Ok(())
    }

    fn cycles(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let n = self.size.pick(10u32, 200, 2_000);
        let store = Arc::clone(&self.sample()?.store);
        let put = EntryRef::Fact(self.put()?);
        let t0 = std::time::Instant::now();
        for _ in 0..n {
            let undo = store.undo_entry(put)?;
            store.redo_entry(undo)?;
        }
        let per = t0.elapsed() / n;
        ctx.count("cycles", n.into(), "");
        ctx.metric("undo and redo", per.as_secs_f64() * 1e6, "us");
        let layers = self.phase_layers()?;
        ctx.check_eq("layers after the cycles", &layers, &self.layers);
        Ok(())
    }

    fn read_back(&mut self, ctx: &mut StepCtx) -> Result<(), StepError> {
        let sample = self.sample()?;
        sample.store.project().flush()?;
        let path = sample.project_path().to_path_buf();
        ctx.count("project file", std::fs::metadata(&path)?.len(), "B");
        let t0 = std::time::Instant::now();
        let other = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh)?;
        ctx.millis("open to read", t0.elapsed());
        let layers = other.layers(self.phase()?);
        ctx.check_eq("the second open's layers of the phase", &layers, &self.layers);
        Ok(())
    }
}

impl Scenario for ProjectLayers {
    fn steps(&self) -> &'static [StepInfo] {
        STEPS
    }

    fn step(&mut self, i: usize, ctx: &mut StepCtx) -> Result<(), StepError> {
        match i {
            0 => self.write(ctx),
            1 => self.rerun(ctx),
            2 => self.undo(ctx),
            3 => self.redo(ctx),
            4 => self.cycles(ctx),
            5 => self.read_back(ctx),
            _ => Err(format!("project-layers has no step {i}").into()),
        }
    }

    fn stage(&self) -> Stage {
        let Some(sample) = &self.sample else { return Stage::default() };
        let layers = sample.store.layers(sample.tracks[2]);
        let mut notes = vec![format!("layers of motor.phase: {}", layers.len())];
        if let Some(top) = layers.last().filter(|l| l.range.is_some()) {
            notes.push(format!("top layer: the rerun, over {:?}", top.range.map(|r| r.span)));
        }
        Stage {
            store: Some(Arc::clone(&sample.store)),
            span: TickSpan::new(Tick(0), Tick(RUN_SPAN.0)),
            notes,
            comments: false,
        }
    }
}
