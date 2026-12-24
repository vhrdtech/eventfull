//! A module that takes a feed and gives one back, killed in the middle too (FEED-10).
//!
//! The module is a real program over its pipes. It gives every item back as it came, so what comes back is compared with
//! what was recorded. A test that fails names its seed.

mod host;
mod made;

use std::cell::Cell;
use std::process::Stdio;
use std::sync::Arc;

use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, RunId};
use eventfull_module_host::client_config;
use eventfull_module_host::feed::{AttachError, HostCarrier, Links, attach};
use eventfull_module_trial::{FeedTrialClient, feed_link};
use eventfull_module_trial_api::{FEED_CONTRACT, FeedTrialled};
use eventfull_store::Store;
use exact_units::Count;
use tokio::process::{Child, Command};
use wire_weaver::CallContext;
use wire_weaver_client::WwClient;

use crate::support::HANG_MAX;
use host::{BLOCK_BYTES, Back, Feed, Halting, Stopped, request};
use made::{FRAMES, Held, Random, Recording, SAMPLES, chunks, held, memory};

/// The program of the module that gives a feed back.
const FEED: &str = env!("CARGO_BIN_EXE_module_feed");
/// The steps of a run.
const STEPS: u32 = 20;
/// Feeds of each test that stops one at a random frame.
const SEEDS: u64 = 12;
/// The variable that tells the module after which frame to die, as `taken:N` or `sent:N`.
const DIES: &str = "MODULE_FEED_DIES";
/// The tracks of a run.
const TRACKS: u64 = 2;
/// More links than any feed of these runs needs, so one that does not move on ends.
const LINKS_MAX: u32 = 500;

/// What `work` gives, which only a hang keeps from ending.
async fn within<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(HANG_MAX, work).await.expect("the module hangs")
}

/// The module as a program of its own. Killed when it drops.
struct Module {
    /// The attaches so far, over all its feeds
    attaches: Cell<u32>,
    child: Child,
    client: FeedTrialClient,
}

impl Module {
    async fn start() -> Self {
        Self::start_as(&mut Command::new(FEED)).await
    }

    /// One that aborts by itself as `dies` says.
    async fn start_to_die(dies: &str) -> Self {
        Self::start_as(Command::new(FEED).env(DIES, dies)).await
    }

    async fn start_as(program: &mut Command) -> Self {
        let mut child = program
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the module starts");
        let output = child.stdout.take().expect("its output");
        let input = child.stdin.take().expect("its input");
        let config = client_config(FeedTrialClient::default_config(), &FEED_CONTRACT, "feed", output, input, HANG_MAX);
        let mut client = feed_link(config).await.expect("the module answers");
        // a busy PC takes longer than the client's own limit for a call
        client.cmd.set_local_timeout(HANG_MAX);
        Self { attaches: Cell::new(0), child, client }
    }

    async fn attach(&self, request: &AttachOwned) -> Result<(HostCarrier, AttachedOwned), AttachError> {
        self.attaches.set(self.attaches.get() + 1);
        let request = AttachOwned { number: self.attaches.get(), ..request.clone() };
        let level = FeedTrialled::feed(&self.client);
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

    /// Ends the program at once, as a crash does. No core is dumped.
    async fn kill(mut self) {
        self.child.start_kill().expect("it runs");
        self.died().await;
    }

    /// Waits until the program is gone, by a crash.
    async fn died(mut self) {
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

/// Feeds a whole run and compares it.
async fn undisturbed(way: Way, seed: u64) {
    let (from, into) = (memory(), memory());
    let mut recording = way.begin(&from, seed);
    let module = Module::start().await;
    let mut feed = module.feed((&from, &recording), &into, output(seed, 1), u64::MAX).await;
    assert_eq!(feed_on(&mut recording, &mut feed).await, Stopped::Over, "seed {seed}");
    let copy = feed.copy();
    feed.close();
    let written = held(&from, recording.run, &recording);
    let steps = usize::try_from(STEPS).expect("small");
    assert_eq!(
        (written.frames.len(), written.samples.len(), written.stretches.len()),
        (steps * FRAMES, steps * SAMPLES * 2, 2),
        "the run holds what was written"
    );
    assert!(held(&into, copy, &recording) == written, "seed {seed}: other items came back");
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

/// What the module does with a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frames {
    Taken,
    Sent,
}

/// The frames that a feed of `recording` surely has before its last one, whatever the timing: each track's definition and
/// end, and the fewest blocks.
fn sure(way: Way, frames: Frames, store: &Store, recording: &Recording) -> u64 {
    let blocks = match (way, frames) {
        // the next step waits until this one is back, so no block has items of two
        (Way::Live, _) => TRACKS * u64::from(STEPS),
        // a sealed chunk goes as it is, or in several blocks
        (Way::Recorded, Frames::Taken) => u64::try_from(chunks(store, recording)).expect("few"),
        // the samples are noise, which no codec makes smaller
        (Way::Recorded, Frames::Sent) => {
            let samples = u64::try_from(SAMPLES * 2 * size_of::<i16>()).expect("small");
            u64::from(STEPS) * samples / u64::from(BLOCK_BYTES)
        }
    };
    2 * TRACKS + blocks
}

/// Gives the rest of a feed whose module is gone to a new one: it refuses to go on, takes the run anew, and all comes back.
async fn again_from_the_start((from, into): (&Arc<Store>, &Store), recording: &mut Recording, mut feed: Feed<HostCarrier>, seed: u64) {
    let module = Module::start().await;
    let old = feed.again();
    if !old.go_on.is_empty() {
        let refused = module.attach(&old).await.map(|(_, answer)| answer);
        let unknown = matches!(refused, Err(AttachError::Refused(FeedErrorOwned::UnknownRun)));
        assert!(unknown, "seed {seed}: a new module holds nothing of the old output: {refused:?}");
    }
    let partly = feed.copy();
    feed.close();
    let mut feed = module.feed((from, recording), into, output(seed, 2), u64::MAX).await;
    assert_eq!(feed_on(recording, &mut feed).await, Stopped::Over, "seed {seed}");
    let copy = feed.copy();
    feed.close();
    let written = held(from, recording.run, recording);
    assert!(
        starts(&written, &held(into, partly, recording)),
        "seed {seed}: what came back before the kill is wrong"
    );
    assert!(held(into, copy, recording) == written, "seed {seed}: other items came back after the kill");
}

/// Lets a module die after exactly the frame that `seed` picks, then feeds the run to a new one.
async fn dies(way: Way, seed: u64) {
    let mut random = Random::new(seed);
    let (from, into) = (memory(), memory());
    let mut recording = way.begin(&from, seed);
    let frames = if seed.is_multiple_of(2) { Frames::Taken } else { Frames::Sent };
    let last = 1 + random.below(sure(way, frames, &from, &recording));
    let place = match frames {
        Frames::Taken => format!("taken:{last}"),
        Frames::Sent => format!("sent:{last}"),
    };
    let module = Module::start_to_die(&place).await;
    let mut feed = module.feed((&from, &recording), &into, output(seed, 1), u64::MAX).await;
    assert_eq!(feed_on(&mut recording, &mut feed).await, Stopped::Broken, "seed {seed}: the module dies at {place}");
    module.died().await;
    again_from_the_start((&from, &into), &mut recording, feed, seed).await;
}

#[tokio::test]
async fn a_recorded_run_comes_back_whole_after_the_module_dies_at_any_frame() {
    for seed in 1..=SEEDS {
        dies(Way::Recorded, seed).await;
    }
}

#[tokio::test]
async fn a_live_run_comes_back_whole_after_the_module_dies_at_any_frame() {
    for seed in 1..=SEEDS {
        dies(Way::Live, seed).await;
    }
}

/// The kill may meet a feed that is over already: what comes back afterwards is whole all the same.
#[tokio::test]
async fn a_module_killed_from_outside_at_any_time_is_replaced_by_a_new_one() {
    for (seed, way) in [(1, Way::Recorded), (2, Way::Live)] {
        let mut random = Random::new(seed);
        let (from, into) = (memory(), memory());
        let mut recording = way.begin(&from, seed);
        let halt_at = 1 + random.below(2 * sure(way, Frames::Taken, &from, &recording));
        let module = Module::start().await;
        let mut feed = module.feed((&from, &recording), &into, output(seed, 1), halt_at).await;
        let stopped = feed_on(&mut recording, &mut feed).await;
        module.kill().await;
        if stopped != Stopped::Over {
            assert_eq!(stopped, Stopped::Halted, "seed {seed}");
            feed.let_go();
            assert_eq!(within(feed.go(None)).await, Stopped::Broken, "seed {seed}: the feed hears that the module is gone");
        }
        again_from_the_start((&from, &into), &mut recording, feed, seed).await;
    }
}

/// Attaches again and again after random numbers of frames, to the same module.
async fn attached_again(way: Way, seed: u64) {
    let mut random = Random::new(seed);
    let (from, into) = (memory(), memory());
    let mut recording = way.begin(&from, seed);
    // fewer frames than come back in a whole feed, so no link carries one from its start to its end
    let most = sure(way, Frames::Sent, &from, &recording);
    let mut halt_at = || 1 + random.below(most - 1);
    let module = Module::start().await;
    let first = request(&recording, output(seed, 1));
    let (carrier, answer) = module.attach(&first).await.expect("the module attaches");
    // a caller that got nothing begins anew: a link that always stops before that gets nowhere
    let carrier = Halting::new(carrier, halt_at()).from_first_arrival();
    let mut feed = Feed::new((&from, &recording), &into, first, &answer, carrier);
    let mut went_on = 0;
    let mut links = 1;
    loop {
        match feed_on(&mut recording, &mut feed).await {
            Stopped::Over => break,
            stopped => assert_eq!(stopped, Stopped::Halted, "seed {seed}: the module is there"),
        }
        links += 1;
        assert!(links <= LINKS_MAX, "seed {seed}: the feed does not move on");
        let again = feed.again();
        let (carrier, answer) = module.attach(&again).await.expect("the module goes on");
        went_on += answer.go_on.iter().filter(|p| p.next_item.get() > 0).count();
        let carrier = Halting::new(carrier, halt_at());
        let carrier = if again.go_on.is_empty() {
            carrier.from_first_arrival()
        } else {
            carrier
        };
        feed.go_on(&answer, carrier);
    }
    assert!(went_on > 0, "seed {seed}: no track went on past its start");
    let copy = feed.copy();
    feed.close();
    let written = held(&from, recording.run, &recording);
    assert!(held(&into, copy, &recording) == written, "seed {seed}: other items came back");
}

#[tokio::test]
async fn a_feed_attached_again_goes_on_where_each_side_is() {
    for way in [Way::Recorded, Way::Live] {
        for seed in 1..=SEEDS {
            attached_again(way, seed).await;
        }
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
    let refused = module.attach(&old).await.map(|(_, answer)| answer);
    let unknown = matches!(refused, Err(AttachError::Refused(FeedErrorOwned::UnknownRun)));
    assert!(unknown, "the module holds nothing of a detached feed: {refused:?}");
}
