//! A module that takes a feed and gives one back, killed in the middle too (FEED-10).
//!
//! The module is a real program over its pipes. It gives every item back as it came, so what comes back is compared with
//! what was recorded. A test that fails names its seed.

mod holes;
mod host;
mod made;

use std::cell::Cell;
use std::process::Stdio;
use std::sync::Arc;

use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, Next, RunId};
use eventfull_feed_store::StoreSource;
use eventfull_module_host::client_config;
use eventfull_module_host::feed::{AttachError, HostCarrier, Links, attach};
use eventfull_module_trial::{FeedTrialClient, feed_link};
use eventfull_module_trial_api::{FEED_CONTRACT, FeedTrialled};
use eventfull_store::{Pressure, Store};
use exact_units::Count;
use tokio::process::{Child, Command};
use wire_weaver::CallContext;
use wire_weaver_client::WwClient;
use ww_tape::{ItemNum, TrackNum};

use crate::support::HANG_MAX;
use host::{BLOCK_BYTES, Back, Feed, Halting, Stopped, request};
use made::{FRAMES, Held, Random, Recording, SAMPLES, chunks, defined, held, memory};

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
        match within(feed.go(Some(back_of(recording.steps())))).await {
            Stopped::Back if recording.steps() == STEPS => recording.close(),
            Stopped::Back => recording.step(),
            stopped => return stopped,
        }
    }
    within(feed.go(None)).await
}

/// What comes back once `steps` steps did.
fn back_of(steps: u32) -> Back {
    let steps = usize::try_from(steps).expect("small");
    Back { frames: steps * FRAMES, values: steps * SAMPLES * 2 }
}

/// Checks that run `copy` of `into` is what `recording` holds in `from`: its items, how they are defined, their clock.
fn same_as_recorded(from: &Store, recording: &Recording, into: &Store, copy: eventfull_core::RunId, seed: u64) {
    let written = held(from, recording.run, recording);
    assert!(held(into, copy, recording) == written, "seed {seed}: other items came back");
    for track in [recording.can, recording.iq] {
        assert_eq!(defined(into, copy, track), defined(from, recording.run, track), "seed {seed}");
    }
}

/// Feeds a whole run and compares it.
async fn undisturbed(way: Way, seed: u64) {
    let (from, into) = (memory(), memory());
    let mut recording = way.begin(&from, seed);
    let module = Module::start().await;
    let mut feed = module.feed((&from, &recording), &into, output(seed, 1), u64::MAX).await;
    assert_eq!(feed_on(&mut recording, &mut feed).await, Stopped::Over, "seed {seed}");
    let copy = feed.copy();
    feed.close_whole();
    let written = held(&from, recording.run, &recording);
    let steps = usize::try_from(STEPS).expect("small");
    assert_eq!(
        (written.frames.len(), written.samples.len(), written.stretches.len()),
        (steps * FRAMES, steps * SAMPLES * 2, 2),
        "the run holds what was written"
    );
    same_as_recorded(&from, &recording, &into, copy, seed);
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

/// Checks that `module` holds nothing of the output that `old` asks to go on with.
async fn refuses_unknown(module: &Module, old: &AttachOwned) {
    assert!(!old.go_on.is_empty(), "only a feed that goes on is refused");
    let refused = module.attach(old).await.map(|(_, answer)| answer);
    let unknown = matches!(refused, Err(AttachError::Refused(FeedErrorOwned::UnknownRun)));
    assert!(unknown, "the module holds nothing of output {:?}: {refused:?}", old.output);
}

/// Gives the rest of a feed whose module is gone to a new one: it refuses to go on, takes the run anew, and all comes back.
async fn again_from_the_start(
    (from, into): (&Arc<Store>, &Store),
    recording: &mut Recording,
    mut feed: Feed<HostCarrier>,
    seed: u64,
) {
    let module = Module::start().await;
    let old = feed.again();
    let (partly, back) = (feed.copy(), feed.back());
    assert!(back == Back::default() || !old.go_on.is_empty(), "seed {seed}: the app says what it has: {back:?}");
    // with nothing of a track there is nothing to go on with
    if !old.go_on.is_empty() {
        refuses_unknown(&module, &old).await;
    }
    if recording.is_open() {
        // a step is recorded once the one before is back
        let least = back_of(recording.steps().saturating_sub(1));
        assert!(back.frames >= least.frames && back.values >= least.values, "seed {seed}: {back:?} came back");
    }
    feed.close();
    let mut feed = module.feed((from, recording), into, output(seed, 2), u64::MAX).await;
    assert_eq!(feed_on(recording, &mut feed).await, Stopped::Over, "seed {seed}");
    let copy = feed.copy();
    feed.close_whole();
    let written = held(from, recording.run, recording);
    let part = held(into, partly, recording);
    assert_eq!(
        (part.frames.len(), part.samples.len()),
        (back.frames, back.values),
        "seed {seed}: the copy keeps what came back"
    );
    assert!(starts(&written, &part), "seed {seed}: what came back before the kill is wrong");
    same_as_recorded(from, recording, into, copy, seed);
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

/// Kills a module from outside after the frame that `seed` picks.
async fn killed(way: Way, seed: u64) {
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
        // all that was left may be on the link already, and an app still gets that
        let after = within(feed.go(None)).await;
        assert!(
            matches!(after, Stopped::Broken | Stopped::Over),
            "seed {seed}: the feed hears that the module is gone: {after:?}"
        );
    }
    again_from_the_start((&from, &into), &mut recording, feed, seed).await;
}

/// The kill may meet a feed that is over already: what comes back afterwards is whole all the same.
#[tokio::test]
async fn a_module_killed_from_outside_at_any_time_is_replaced_by_a_new_one() {
    for way in [Way::Recorded, Way::Live] {
        for seed in 1..=SEEDS {
            killed(way, seed).await;
        }
    }
}

/// The frame that a seed picks may lie before all that comes back. Here the app surely has items and asks for the rest.
#[tokio::test]
async fn a_module_killed_after_a_block_came_back_is_replaced_by_a_new_one() {
    for way in [Way::Recorded, Way::Live] {
        let (from, into) = (memory(), memory());
        let mut recording = way.begin(&from, 10);
        let module = Module::start().await;
        let mut feed = module.feed((&from, &recording), &into, output(10, 1), u64::MAX).await;
        feed.halt_at_block();
        assert_eq!(feed_on(&mut recording, &mut feed).await, Stopped::Halted, "{way:?}: one block is not all");
        module.kill().await;
        assert_ne!(feed.back(), Back::default(), "{way:?}: the block has items");
        again_from_the_start((&from, &into), &mut recording, feed, 10).await;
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
    // each link brings something back, however few frames it has: the definitions alone may be more than those
    let carrier = Halting::new(carrier, halt_at()).counting_arrivals();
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
        feed.go_on(&answer, Halting::new(carrier, halt_at()).counting_arrivals());
    }
    assert!(went_on > 0, "seed {seed}: no track went on past its start");
    let copy = feed.copy();
    feed.close_whole();
    same_as_recorded(&from, &recording, &into, copy, seed);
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
    assert_eq!(within(feed.go(Some(back_of(1)))).await, Stopped::Back);
    let level = FeedTrialled::feed(&module.client);
    within(eventfull_feed_api::Feed::detach(&level, &CallContext::local()))
        .await
        .expect("the module detaches");
    let old = feed.again();
    refuses_unknown(&module, &old).await;
}

/// The frames after which [a_feed_of_which_nothing_came_back_goes_on_all_the_same] ends a link: past the definitions, and
/// fewer than the run takes.
const TAKEN_PER_LINK: u64 = 16;

#[tokio::test]
async fn a_feed_of_which_nothing_came_back_goes_on_all_the_same() {
    let (from, into) = (memory(), memory());
    let recording = Recording::whole(&from, 5, STEPS);
    let most = sure(Way::Recorded, Frames::Taken, &from, &recording);
    assert!(TAKEN_PER_LINK < most, "the first link does not carry all: {most}");
    let module = Module::start().await;
    let mut request = request(&recording, output(5, 1));
    request.limits.tracks = Count::new(0);
    let (carrier, answer) = module.attach(&request).await.expect("the module attaches");
    let carrier = Halting::new(carrier, TAKEN_PER_LINK).counting_taken();
    let mut feed = Feed::new((&from, &recording), &into, request, &answer, carrier);
    let mut links = 1;
    loop {
        match within(feed.go(None)).await {
            Stopped::Over => break,
            stopped => assert_eq!(stopped, Stopped::Halted, "the module is there"),
        }
        links += 1;
        assert!(links <= LINKS_MAX, "the feed does not move on");
        let again = feed.again();
        assert_eq!(again.go_on, vec![], "nothing came back");
        let (carrier, answer) = module.attach(&again).await.expect("the module goes on");
        let further = answer.go_on.iter().any(|p| p.next_item > ItemNum::ZERO);
        assert!(further, "the module says what it has: {:?}", answer.go_on);
        feed.go_on(&answer, Halting::new(carrier, TAKEN_PER_LINK).counting_taken());
    }
    assert!(links > 1, "the feed was attached again");
}

/// The module lets go of what an app took. A new app that asks for the same output with nothing gets it from the start.
#[tokio::test]
async fn an_app_that_lost_what_came_back_gets_all_of_it_again() {
    let (from, lost, into) = (memory(), memory(), memory());
    let mut recording = Recording::begin(&from, 6);
    let module = Module::start().await;
    let mut feed = module.feed((&from, &recording), &lost, output(6, 1), u64::MAX).await;
    for _ in 0..STEPS / 2 {
        recording.step();
        assert_eq!(within(feed.go(Some(back_of(recording.steps())))).await, Stopped::Back);
    }
    feed.close();
    let anew = request(&recording, output(6, 1));
    let (carrier, answer) = module.attach(&anew).await.expect("the module begins anew");
    let source = StoreSource::new(Arc::clone(&from), recording.tracks(), Pressure::Everything);
    // where the module still holds every item it goes on instead, and says so in its answer
    let mut feed = Feed::of(source, &into, anew, &answer, Halting::new(carrier, u64::MAX));
    assert_eq!(feed_on(&mut recording, &mut feed).await, Stopped::Over);
    let copy = feed.copy();
    feed.close_whole();
    same_as_recorded(&from, &recording, &into, copy, 6);
}

#[tokio::test]
async fn an_attach_with_other_inputs_is_refused_and_loses_nothing() {
    let (from, into) = (memory(), memory());
    let mut recording = Recording::begin(&from, 7);
    recording.step();
    let module = Module::start().await;
    let mut feed = module.feed((&from, &recording), &into, output(7, 1), u64::MAX).await;
    assert_eq!(within(feed.go(Some(back_of(1)))).await, Stopped::Back);
    let again = feed.again();
    let mut other = again.clone();
    other.inputs.pop().expect("two tracks go in");
    let refused = module.attach(&other).await.map(|(_, answer)| answer);
    let said = matches!(refused, Err(AttachError::Refused(FeedErrorOwned::Refused(_))));
    assert!(said, "the output was begun with one track more: {refused:?}");

    let (carrier, answer) = module.attach(&again).await.expect("the module still holds the feed");
    assert!(answer.go_on.iter().all(|p| p.next_item > ItemNum::ZERO), "{:?}", answer.go_on);
    feed.go_on(&answer, Halting::new(carrier, u64::MAX));
    assert_eq!(feed_on(&mut recording, &mut feed).await, Stopped::Over);
    let copy = feed.copy();
    feed.close_whole();
    same_as_recorded(&from, &recording, &into, copy, 7);
}

/// The module cannot give back two tracks to an app that takes one.
#[tokio::test]
async fn a_feed_that_fails_breaks_its_link_and_is_let_go() {
    let (from, into) = (memory(), memory());
    let recording = Recording::whole(&from, 8, STEPS);
    let module = Module::start().await;
    let mut request = request(&recording, output(8, 1));
    request.limits.tracks = Count::new(1);
    let (carrier, answer) = module.attach(&request).await.expect("the module attaches");
    let mut feed = Feed::new((&from, &recording), &into, request, &answer, Halting::new(carrier, u64::MAX));
    assert_eq!(within(feed.go(None)).await, Stopped::Broken, "the app hears of it");
    let mut old = feed.again();
    old.go_on = vec![Next { track: TrackNum::new(7), item: ItemNum::new(1) }];
    refuses_unknown(&module, &old).await;
}

/// Nothing comes back of this feed, so only its link can say that the module found the damage.
#[tokio::test]
async fn a_damaged_block_ends_a_feed_of_which_nothing_comes_back() {
    let (from, into) = (memory(), memory());
    let recording = Recording::whole(&from, 9, STEPS);
    let module = Module::start().await;
    let mut request = request(&recording, output(9, 1));
    request.limits.tracks = Count::new(0);
    let (carrier, answer) = module.attach(&request).await.expect("the module attaches");
    let carrier = Halting::new(carrier, u64::MAX).damaging();
    let mut feed = Feed::new((&from, &recording), &into, request.clone(), &answer, carrier);
    assert_eq!(within(feed.go(None)).await, Stopped::Broken, "each block that goes in is checked");
    feed.close();

    // the module is well, and holds nothing of the feed that failed
    let (carrier, answer) = module.attach(&request).await.expect("the module attaches again");
    let mut feed = Feed::new((&from, &recording), &memory(), request, &answer, Halting::new(carrier, u64::MAX));
    assert_eq!(within(feed.go(None)).await, Stopped::Over);
}
