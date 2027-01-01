//! What a module says, as steps nobody vouches for, into a store with recordings: the body of the fuzz target of the sink
//! (FEED-9).
//!
//! The bytes are [Step]s, see [decode]. They choose what a module puts out, with the ends of the range of ticks and of numbers as
//! likely as those between, and when somebody reads it. What they say goes to the sink as a receiver lets it through: numbers in
//! order, no item before the last one or before a mark, no definition twice. The values are the attacker's. One thing no receiver
//! lets through is said too: samples past the last tick, as an app that writes to the sink itself could say them.
//!
//! - **The scene.** A project has two recordings, of two devices, and a map between their clocks. A module is given a track of each.
//!   Its run is then copied into a second project with the same recordings, and from there into a third. A project that no module
//!   writes into says how the recordings were: its answers are kept between inputs, and no input changes them.
//! - **After each step** that says something, the conversions between the devices are as they were, no track names a run that the
//!   module was not given, no device is defined another way, the recordings that show hold their items, and a new reader gets what
//!   the sink took.
//! - **When the run is over**, because the feed is or because the sink refused something, it closes. A reader that went on with a new
//!   source at any step has each item once and in order, no item came before a mark of its track, both copies hold the same, and the
//!   run says how many items it lacks. Then it is shown, its timeline reads, and the
//!   store closes.
//! - **A refusal** ends the feed, and says why. One for the order of the items is a finding: the steps keep it.
//!
//! [Step::Reopen] needs a file. [run] has one where it is given a folder, as the test over the seeds does, which removes it. The fuzz
//! target runs in memory, where the step ends the run and begins another in the same store.
//!
//! Panics are the findings.

mod module;
mod project;
mod read;
mod steps;

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use eventfull_core::TrackId;
use eventfull_feed_store::{FeedEnd, FeedNumbers, StoreTrack};
use eventfull_store::Aborted;

pub use steps::{
    COUNT_MAX, Cause, DONE_MAX, End, Ends, Kind, LAST_MAX, Loses, Many, NUMBERS_MAX, Owner, Payload, Recording, STEPS_MAX, Said, Segments,
    Step, TickAt, Whose, decode, encode,
};

use module::{Module, copy};
use project::Project;
use read::read_now;

/// Most runs that a module puts out in one input.
const RUNS_MAX: usize = 4;

/// With the first input, and after this many more, a program makes what it keeps between inputs anew, and compares.
const KEPT_CHECK_EVERY: u32 = 4096;

/// The body of the target `feed-store`: the steps of `bytes`, in memory.
pub fn store(bytes: &[u8]) {
    static INPUTS: AtomicU32 = AtomicU32::new(0);
    if INPUTS.fetch_add(1, Ordering::Relaxed).is_multiple_of(KEPT_CHECK_EVERY) {
        Project::check_untouched();
    }
    run(&decode(bytes), None);
}

/// Carries out `steps` on a project in `folder`, or in memory without one. Why the sink ended the feed of each run that it
/// refused something of.
pub fn run(steps: &[Step], folder: Option<&Path>) -> Vec<String> {
    let mut scene = Scene::new(folder);
    let mut before: Vec<Step> = Vec::new();
    let mut done = 0;
    for step in steps {
        let mut changed = false;
        if let Step::Repeat { last, times } = step {
            let from = before.len().saturating_sub(usize::from(*last));
            let again = before.get(from..).unwrap_or_default();
            for step in (0..*times).flat_map(|_| again) {
                if done == DONE_MAX {
                    break;
                }
                done += 1;
                changed |= scene.step(*step);
            }
        } else {
            before.push(*step);
            changed = scene.step(*step);
        }
        // a step that says nothing leaves what was checked before
        if changed {
            scene.check();
        }
    }
    scene.finish()
}

struct Scene {
    /// Where the module's output goes
    project: Project,
    /// Where it is copied to, and from there again. None before the first run with tracks
    copies: Option<[Project; 2]>,
    module: Module,
    /// The closed runs of the module, with their tracks of events
    over: Vec<Vec<StoreTrack>>,
    refused: Vec<String>,
}

impl Scene {
    fn new(folder: Option<&Path>) -> Self {
        let project = Project::new(folder);
        let module = Module::begin(&project, "module 0");
        Self {
            project,
            copies: None,
            module,
            over: Vec::new(),
            refused: Vec::new(),
        }
    }

    /// Does `step`. Whether it did something.
    fn step(&mut self, step: Step) -> bool {
        match step {
            Step::Hide { recording } => self.project.hide(recording),
            Step::Reopen => {
                if self.over.len() + 1 < RUNS_MAX {
                    self.end_run(FeedEnd::Stopped { why: "the app closes" });
                    self.project.reopen();
                    self.check();
                    self.module = Module::begin(&self.project, &format!("module {}", self.over.len()));
                }
            }
            step => return self.module.step(step, &self.project),
        }
        true
    }

    /// What holds after every step.
    fn check(&self) {
        self.project.check_recordings("the project of the module");
        self.module.check(&self.project);
    }

    /// Ends the run of the module, and copies it twice.
    fn end_run(&mut self, end: FeedEnd<'_>) {
        self.module.close(end);
        self.check();
        self.module.check_closed(&self.project);
        self.refused.extend(self.module.refused.take());

        let sent = self.module.sent();
        if sent.is_empty() {
            // there is nothing to copy, and no app begins a copy of nothing
            self.over.push(sent);
            return;
        }
        let name = format!("copy {}", self.over.len());
        let missing = |project: &Project, track: &StoreTrack| {
            let numbers = FeedNumbers::read(&project.store, track.run, track.id).expect("the numbers of a fed track");
            numbers.missing().to_vec()
        };
        let (mut from, mut tracks) = (&self.project, sent.clone());
        for into in self.copies.get_or_insert_with(|| [Project::new(None), Project::new(None)]) {
            into.hide_as(&self.project);
            let (run, came) = copy(&from.store, tracks.clone(), into, &name);
            self.module.compare("what a copy is made of", &came);
            let copied: Vec<StoreTrack> = tracks.iter().map(|t| StoreTrack { run, ..*t }).collect();
            self.module.compare("a copy", &read_now(&into.store, &copied));
            for (before, after) in tracks.iter().zip(&copied) {
                let (want, got) = (missing(from, before), missing(into, after));
                assert_eq!(got, want, "what a copy lacks of track {}", before.number.get());
            }
            into.check_recordings("the project of a copy");
            (from, tracks) = (&*into, copied);
        }
        self.over.push(sent.into_iter().filter(|t| self.module.is_events(t.number)).collect());
    }

    /// Ends the feed, shows every recording and every run, and reads the timeline.
    fn finish(mut self) -> Vec<String> {
        self.end_run(FeedEnd::Finished);
        self.project.show_all();
        self.check();
        for tracks in &self.over {
            for track in tracks {
                self.show(track);
            }
        }
        self.check();
        self.project.close();
        self.refused
    }

    /// Shows `track` and reads it from the timeline.
    fn show(&self, track: &StoreTrack) {
        let id: TrackId = track.id;
        let store = &self.project.store;
        // a track whose clock no map joins to the one below it does not show, and nothing is wrong with that
        if store.put(track.run, &[id], None, Aborted::Allow).is_ok() {
            let timeline = store.timeline().expect("the project has a timeline");
            let shown = timeline.track(id).expect("the track shows");
            let read = shown.items(None).expect("the timeline reads");
            let ordered = read.items.is_sorted_by_key(|i| i.start);
            assert!(ordered, "the timeline of track {} is in order", track.number.get());
        }
    }
}
