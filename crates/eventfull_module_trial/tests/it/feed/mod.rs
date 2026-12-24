//! A module that takes a feed and gives one back, killed in the middle too (FEED-10).
//!
//! The module is a real program over its pipes. It gives every item back as it came, so what comes back is compared with
//! what was recorded. A test that fails names its seed.

mod host;
mod made;

use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, RunId};
use eventfull_module_host::client_config;
use eventfull_module_host::feed::{AttachError, HostCarrier, Links, attach};
use eventfull_module_trial::FeedTrialClient;
use eventfull_module_trial_api::{FEED_CONTRACT, FeedTrialled};
use eventfull_store::Store;
use exact_units::Count;
use tokio::process::{Child, Command};
use wire_weaver::CallContext;
use wire_weaver_client::{PreparedConnection, WwClient};

use crate::support::HANG_MAX;
use host::{Back, Feed, Halting, Stopped, request};
use made::{FRAMES, Held, Random, Recording, SAMPLES, held, memory};

/// The program of the module that gives a feed back.
const FEED: &str = env!("CARGO_BIN_EXE_module_feed");
/// The steps of a run.
const STEPS: u32 = 12;
/// Feeds of each test that stops one at a random frame.
const SEEDS: u64 = 12;
/// More links than any feed of these runs needs, so one that does not move on ends.
const LINKS_MAX: u32 = 500;

/// What `work` gives, which only a hang keeps from ending.
async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(HANG_MAX, work).await.expect("the module hangs")
}

/// The module as a program of its own. Killed when it drops.
struct Module {
    child: Child,
    client: FeedTrialClient,
    /// Feeds attached so far
    attaches: AtomicU32,
}

impl Module {
    async fn start() -> Self {
        let mut child = Command::new(FEED)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the module starts");
        let output = child.stdout.take().expect("its output");
        let input = child.stdin.take().expect("its input");
        let config = client_config(FeedTrialClient::default_config(), &FEED_CONTRACT, "feed", output, input, HANG_MAX);
        let mut client = PreparedConnection::<FeedTrialClient>::new(config).connect().await.expect("the module answers");
        // a busy PC takes longer than the client's own limit for a call
        client.cmd.set_local_timeout(HANG_MAX);
        Self { child, client, attaches: AtomicU32::new(0) }
    }

    async fn attach(&self, request: &AttachOwned) -> Result<(HostCarrier, AttachedOwned), AttachError> {
        let level = FeedTrialled::feed(&self.client);
        let number = self.attaches.fetch_add(1, Ordering::Relaxed) + 1;
        let request = AttachOwned { number, ..request.clone() };
        within(Box::pin(async {
            let links = Links {
                input: level.input().await.expect("the way in opens"),
                output_taken: level.output_taken().await.expect("the way of what was taken opens"),
                output: level.output(),
                input_taken: level.input_taken(),
            };
            let (answer, carrier) = attach(&level, &CallContext::local(), request, links).await?;
            Ok((carrier, answer))
        }))
        .await
    }

    /// A feed of `recording` from its start into `into`, which stands still after `halt_at` frames.
    async fn feed(&self, (from, recording): (&Arc<Store>, &Recording), into: &Store, output: RunId, halt_at: u64) -> Feed<HostCarrier> {
        let request = request(recording, output);
        let (carrier, answer) = self.attach(&request).await.expect("the module attaches");
        Feed::new((from, recording), into, request, &answer, Halting::new(carrier, halt_at))
    }

    /// Asks the module to go on with a feed it does not hold, and checks that it says so.
    async fn holds_nothing_of(&self, old: &AttachOwned) {
        let refused = self.attach(old).await.map(|(_, answer)| answer);
        let unknown = matches!(refused, Err(AttachError::Refused(FeedErrorOwned::UnknownRun)));
        assert!(unknown, "the module holds nothing of the old output: {refused:?}");
    }

    /// Ends the program at once, as a crash does. No core is dumped.
    async fn kill(mut self) {
        self.child.start_kill().expect("it runs");
        let status = within(self.child.wait()).await.expect("its status");
        assert!(!status.success(), "killed, not ended: {status}");
    }
}

/// The run that comes out of feed `count` of `seed`.
fn output(seed: u64, count: u64) -> RunId {
    RunId { record: u128::from(seed).to_le_bytes(), nonce: count }
}

/// Whether a run is written while it is fed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Recorded,
    Live,
}

impl Way {
    /// A run made by `seed`: whole, or one that has only begun.
    fn begin(self, store: &Store, seed: u64) -> Recording {
        match self {
            Self::Recorded => Recording::whole(store, seed, STEPS),
            Self::Live => Recording::begin(store, seed),
        }
    }
}

/// Feeds to the end of the run. One that is still written goes on only when all that was written has come back.
async fn feed_on(recording: &mut Recording, feed: &mut Feed<HostCarrier>) -> Stopped {
    while recording.is_open() {
        let steps = usize::try_from(recording.steps()).expect("small");
        let wanted = Back { frames: steps * FRAMES, values: steps * SAMPLES * 2 };
        match within(feed.go(Some(wanted))).await {
            Stopped::Back if recording.steps() == STEPS => recording.close(),
            Stopped::Back => recording.step(),
            stopped => return stopped,
        }
    }
    within(feed.go(None)).await
}

/// Feeds a whole run and compares it; how many frames that took, both ways together.
async fn undisturbed(way: Way, seed: u64) -> u64 {
    let (from, into) = (memory(), memory());
    let mut recording = way.begin(&from, seed);
    let module = Module::start().await;
    let mut feed = module.feed((&from, &recording), &into, output(seed, 1), u64::MAX).await;
    assert_eq!(feed_on(&mut recording, &mut feed).await, Stopped::Over, "seed {seed}");
    let (copy, frames) = (feed.copy(), feed.frames());
    feed.close();
    let written = held(&from, recording.run, &recording);
    let steps = usize::try_from(STEPS).expect("small");
    assert_eq!(
        (written.frames.len(), written.samples.len(), written.stretches.len()),
        (steps * FRAMES, steps * SAMPLES * 2, 2),
        "the run holds what was written"
    );
    assert!(held(&into, copy, &recording) == written, "seed {seed}: other items came back");
    frames
}

#[tokio::test]
async fn recorded_iq_and_can_frames_come_back() {
    undisturbed(Way::Recorded, 1).await;
}

#[tokio::test]
async fn live_items_come_back_while_the_run_is_written() {
    undisturbed(Way::Live, 2).await;
}

/// Whether `part` is what `whole` starts with.
fn starts(whole: &Held, part: &Held) -> bool {
    whole.frames.starts_with(&part.frames) && whole.samples.starts_with(&part.samples)
}

/// The run that comes back when `module` is fed all of `recording`.
async fn fed_anew(module: &Module, (from, recording): (&Arc<Store>, &mut Recording), into: &Store, seed: u64) -> eventfull_core::RunId {
    let mut feed = module.feed((from, recording), into, output(seed, 2), u64::MAX).await;
    assert_eq!(feed_on(recording, &mut feed).await, Stopped::Over, "seed {seed}");
    let copy = feed.copy();
    feed.close();
    copy
}

/// Kills the module after a random one of `frames`, then feeds the run to a new one. Whether the kill came before the end.
async fn killed(way: Way, seed: u64, frames: u64) -> bool {
    let mut random = Random::new(seed);
    let (from, into) = (memory(), memory());
    let mut recording = way.begin(&from, seed);
    let module = Module::start().await;
    let halt_at = 1 + random.below(frames);
    let mut feed = module.feed((&from, &recording), &into, output(seed, 1), halt_at).await;
    let stopped = feed_on(&mut recording, &mut feed).await;
    if stopped == Stopped::Over {
        return false;
    }
    assert_eq!(stopped, Stopped::Halted, "seed {seed}");
    module.kill().await;
    feed.let_go();
    assert_eq!(within(feed.go(None)).await, Stopped::Broken, "seed {seed}: the feed hears that the module is gone");

    let module = Module::start().await;
    let old = feed.again();
    if !old.go_on.is_empty() {
        module.holds_nothing_of(&old).await;
    }
    let partly = feed.copy();
    feed.close();
    let copy = fed_anew(&module, (&from, &mut recording), &into, seed).await;
    let written = held(&from, recording.run, &recording);
    assert!(
        starts(&written, &held(&into, partly, &recording)),
        "seed {seed}: what came back before the kill is wrong"
    );
    assert!(held(&into, copy, &recording) == written, "seed {seed}: other items came back after the kill");
    true
}

/// Kills a module at a random frame of each seed's feed.
async fn killed_each(way: Way) {
    let frames = undisturbed(way, 0).await;
    let mut kills = 0;
    for seed in 1..=SEEDS {
        kills += u64::from(killed(way, seed, frames).await);
    }
    // a feed may take a few frames less than the first did, so a late one can be over before its kill
    assert!(kills > SEEDS / 2, "{kills} of {SEEDS} modules were killed before the end of {frames} frames");
}

#[tokio::test]
async fn a_recorded_run_comes_back_whole_after_the_module_is_killed_at_any_frame() {
    killed_each(Way::Recorded).await;
}

#[tokio::test]
async fn a_live_run_comes_back_whole_after_the_module_is_killed_at_any_frame() {
    killed_each(Way::Live).await;
}

/// Attaches again and again after random numbers of frames, to the same module; how many tracks went on past their start.
async fn attached_again(way: Way, seed: u64, frames: u64) -> usize {
    let mut random = Random::new(seed);
    // a third of the feed at most, so each is cut several times
    let mut halt_at = || 1 + random.below(frames / 3);
    let (from, into) = (memory(), memory());
    let mut recording = way.begin(&from, seed);
    let module = Module::start().await;
    let mut feed = module.feed((&from, &recording), &into, output(seed, 1), halt_at()).await;
    let mut went_on = 0;
    let mut links = 1;
    loop {
        match feed_on(&mut recording, &mut feed).await {
            Stopped::Over => break,
            stopped => assert_eq!(stopped, Stopped::Halted, "seed {seed}: the module is there"),
        }
        links += 1;
        assert!(links <= LINKS_MAX, "seed {seed}: the feed does not move on");
        let (carrier, answer) = module.attach(&feed.again()).await.expect("the module goes on");
        went_on += answer.go_on.iter().filter(|p| p.next_item.get() > 0).count();
        feed.go_on(&answer, Halting::new(carrier, halt_at()));
    }
    let copy = feed.copy();
    feed.close();
    assert!(
        held(&into, copy, &recording) == held(&from, recording.run, &recording),
        "seed {seed}: other items came back"
    );
    went_on
}

#[tokio::test]
async fn a_feed_attached_again_goes_on_where_each_side_is() {
    for way in [Way::Recorded, Way::Live] {
        let frames = undisturbed(way, 0).await;
        let mut went_on = 0;
        for seed in 1..=SEEDS {
            went_on += attached_again(way, seed, frames).await;
        }
        assert!(went_on > 0, "{way:?}: no track went on past its start: nothing was resumed");
    }
}

#[tokio::test]
async fn a_caller_that_takes_no_track_gets_only_the_end() {
    let (from, into) = (memory(), memory());
    let recording = Recording::whole(&from, 3, STEPS);
    let module = Module::start().await;
    let mut request = request(&recording, output(3, 1));
    request.limits.tracks = Count::new(0);
    let (carrier, answer) = module.attach(&request).await.expect("the module attaches");
    let mut feed = Feed::new((&from, &recording), &into, request, &answer, Halting::new(carrier, u64::MAX));
    assert_eq!(within(feed.go(None)).await, Stopped::Over);
    assert_eq!(feed.back(), Back::default());
}

#[tokio::test]
async fn a_detached_feed_does_not_go_on() {
    let (from, into) = (memory(), memory());
    let mut recording = Recording::begin(&from, 4);
    recording.step();
    let module = Module::start().await;
    let mut feed = module.feed((&from, &recording), &into, output(4, 1), u64::MAX).await;
    let step = Back { frames: FRAMES, values: SAMPLES * 2 };
    assert_eq!(within(feed.go(Some(step))).await, Stopped::Back);
    let level = FeedTrialled::feed(&module.client);
    within(eventfull_feed_api::Feed::detach(&level, &CallContext::local()))
        .await
        .expect("the module detaches");
    let old = feed.again();
    assert!(!old.go_on.is_empty(), "items came back");
    module.holds_nothing_of(&old).await;
}
