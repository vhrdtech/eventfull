//! A module that lies in its feed is refused or ended, with the reason (FEED-9).
//!
//! `module_feed_hostile` runs as a program of its own over its pipes. What a lie in frames may take of the memory is asserted
//! in `feed_lies`, over the same lies.

use std::future::poll_fn;
use std::process::Stdio;
use std::task::{Context, Poll};

use eventfull_feed::{
    AnswerError, Begin, Broken, Carrier, FeedReader, FeedWriter, News, ReadError, ReadItems, Receiver, WriteError, WriteItems, Wrong, go_on,
};
use eventfull_feed_api::{
    AttachOwned, AttachedOwned, Bad, DELAY_MAX, FeedErrorOwned, FrameOwned, Input, Late, Limits, Next, Part, REASON_MAX, RunId,
};
use eventfull_module_host::client_config;
use eventfull_module_host::feed::{AttachError, HostCarrier, LinkFault, Links, attach};
use eventfull_module_trial::untrusted_feed::{
    EVENTS, FLOOD, FLOOD_COUNTS, FRAME_LIES, FeedLie, MISLEADING, NO_COUNT, NO_FRAME, SMALL, clock, honest_events, said, says, track_def,
};
use eventfull_module_trial::{FeedTrialClient, feed_link};
use eventfull_module_trial_api::{FEED_CONTRACT, FeedTrialled};
use tokio::process::{Child, Command};
use tokio::time::timeout;
use wire_weaver::CallContext;
use wire_weaver_client::{ConnectionEvent, GapReason, Overrun, StreamError, WwClient};
use ww_tape::{ClockOrigin, DescribeOwned, ItemNum, TrackNum};

use crate::support::HANG_MAX;

const HOSTILE: &str = env!("CARGO_BIN_EXE_module_feed_hostile");
/// The path of the feed's output in the trial contract.
const OUTPUT: [u32; 2] = [1, 2];
/// The path of the module's counts of the frames it took.
const INPUT_TAKEN: [u32; 2] = [1, 4];
/// The input that every attach names. It does not start at 0, so there is a place before it.
const INPUT: Input = Input {
    track: TrackNum::new(EVENTS),
    run: RunId { record: [2; 16], nonce: 7 },
    first_item: ItemNum::new(8),
};
/// The frames that a flood of large ones may leave in the client's queue: its window of 4 MiB over their 60 KiB, and one.
const QUEUED_MAX: usize = 70;

/// The module, killed when it drops.
struct Module {
    client: FeedTrialClient,
    /// The attaches so far
    attaches: u32,
    _child: Child,
}

impl Module {
    async fn start() -> Self {
        let mut child = Command::new(HOSTILE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("the module starts");
        let output = child.stdout.take().expect("its output");
        let input = child.stdin.take().expect("its input");
        let config = client_config(FeedTrialClient::default_config(), &FEED_CONTRACT, "feed", output, input, HANG_MAX);
        let mut client = within(feed_link(config)).await.expect("the module answers");
        // a busy PC takes longer than the client's own limit for a call
        client.cmd.set_local_timeout(HANG_MAX);
        Self { client, attaches: 0, _child: child }
    }

    /// Attaches a feed that goes wrong by `lie`. The carrier of the attach before is dropped by then.
    async fn attach(&mut self, lie: FeedLie, go_on: Vec<Next>) -> Result<(AttachedOwned, HostCarrier), AttachError> {
        self.attaches += 1;
        let request = AttachOwned {
            number: self.attaches,
            inputs: vec![INPUT],
            output: lie.output(),
            go_on,
            limits: SMALL,
            delay_max: DELAY_MAX,
        };
        let level = FeedTrialled::feed(&self.client);
        within(Box::pin(async {
            let links = Links {
                input: level.input().await.expect("the way in opens"),
                output: level.output(),
                output_taken: level.output_taken().await.expect("the way of the counts opens"),
                input_taken: level.input_taken(),
            };
            attach(&level, &CallContext::local(), request, links).await
        }))
        .await
    }

    /// The carrier of a feed that starts and goes wrong later.
    async fn carrier(&mut self, lie: FeedLie) -> HostCarrier {
        let (_, carrier) = self.attach(lie, vec![]).await.unwrap_or_else(|e| panic!("{lie:?}: {}", said(&e)));
        carrier
    }

    /// A carrier whose output stopped after its first frame, which is read: from then on the client counts what comes.
    async fn stopped(&mut self) -> HostCarrier {
        let mut carrier = self.carrier(FeedLie::Stops).await;
        let first = within(poll_fn(|cx| carrier.poll_receive(cx))).await.expect("the link is there");
        assert!(matches!(first, FrameOwned::Define(_)), "an honest first frame: {first:?}");
        carrier
    }

    /// Why an attach with `lie` fails.
    async fn no_feed(&mut self, lie: FeedLie) -> AttachError {
        match self.attach(lie, vec![]).await {
            Ok((answer, _)) => panic!("{lie:?} is taken: {answer:?}"),
            Err(error) => error,
        }
    }

    /// The answer to an attach with `lie`, which is good by itself.
    async fn answer(&mut self, lie: FeedLie) -> AttachedOwned {
        let (answer, _) = self.attach(lie, vec![]).await.unwrap_or_else(|e| panic!("{lie:?}: {}", said(&e)));
        answer
    }

    /// Has the module write one item that does not decode, by `order`.
    async fn write_garbage(&self, order: u32) {
        let answer = within(FeedTrialled::ping(&self.client, &CallContext::local(), order)).await;
        assert_eq!(answer.expect("the module writes it"), order);
    }

    /// The module still answers: a refused feed costs it nothing else.
    async fn assert_serves(&self) {
        let answer = within(FeedTrialled::ping(&self.client, &CallContext::local(), 7)).await;
        assert_eq!(answer.expect("the module still serves"), 7);
    }
}

/// What `work` gives, which only a hang keeps from ending.
async fn within<T>(work: impl Future<Output = T>) -> T {
    timeout(HANG_MAX, work).await.expect("the module hangs")
}

/// A receiver for the output of `lie`.
fn receiver(lie: FeedLie) -> Receiver {
    let mut receiver = Receiver::new(SMALL);
    assert_eq!(receiver.begin_output(lie.output()).len(), 0, "it holds nothing yet");
    receiver
}

/// Reads until the receiver refuses a frame or the link breaks, and gives why. It reads on after the end of the feed.
async fn refusal(carrier: &mut HostCarrier, receiver: &mut Receiver) -> String {
    refusal_after(carrier, receiver).await.1
}

/// The same, with how many frames were taken before.
async fn refusal_after(carrier: &mut HostCarrier, receiver: &mut Receiver) -> (usize, String) {
    let refusal = async {
        let mut taken = 0;
        loop {
            match poll_fn(|cx| carrier.poll_receive(cx)).await {
                Ok(frame) => {
                    if let Err(fault) = receiver.take(frame) {
                        return (taken, said(&fault));
                    }
                    taken += 1;
                }
                Err(broken) => return (taken, said(&broken)),
            }
        }
    };
    within(refusal).await
}

/// Reads up to the first items, drops the carrier and attaches again: the carrier and the receiver that go on.
async fn gone_on(module: &mut Module, lie: FeedLie) -> (HostCarrier, Receiver) {
    let mut receiver = receiver(lie);
    let mut carrier = module.carrier(lie).await;
    let first_items = async {
        loop {
            let frame = poll_fn(|cx| carrier.poll_receive(cx)).await.expect("the link is there");
            if let Some(News::Events(batch)) = receiver.take(frame).expect("an honest frame") {
                return batch.items.len();
            }
        }
    };
    assert_eq!(within(first_items).await, 32, "the first block");
    drop(carrier);

    let go_on = receiver.begin_output(lie.output());
    let next = Next { track: TrackNum::new(EVENTS), item: ItemNum::new(32) };
    assert!(go_on.contains(&next), "it goes on after the first block: {go_on:?}");
    let (_, carrier) = module.attach(lie, go_on).await.expect("the module takes the feed");
    (carrier, receiver)
}

/// Why the way into the module breaks.
async fn send_break(carrier: &mut HostCarrier) -> Broken {
    within(poll_fn(|cx| match carrier.poll_ready(cx) {
        Poll::Ready(Err(broken)) => Poll::Ready(broken),
        // a break wakes this task
        Poll::Ready(Ok(())) | Poll::Pending => Poll::Pending,
    }))
    .await
}

/// What the link says of `broken`.
fn cause(broken: &Broken) -> &LinkFault {
    let cause = broken.cause.as_deref().expect("a break has its cause");
    cause.downcast_ref().unwrap_or_else(|| panic!("another cause: {cause:?}"))
}

/// `broken` says that an item of a stream does not decode.
fn assert_garbage(broken: &Broken) {
    let fault = cause(broken);
    assert!(
        matches!(fault, LinkFault::Stream(e) if matches!(**e, StreamError::DeserializeError(_))),
        "{fault:?}"
    );
    assert!(said(broken).contains("a stream of the feed failed"), "{}", said(broken));
}

/// Sends two frames, whatever they say: the module only counts them.
async fn send_two(carrier: &mut HostCarrier) {
    for items in 1..=2 {
        within(poll_fn(|cx| carrier.poll_ready(cx))).await.expect("room for a frame");
        let frame = FrameOwned::Late(Late { track: TrackNum::new(EVENTS), items });
        carrier.send(frame).expect("the link is there");
    }
}

#[tokio::test]
async fn a_lie_in_any_field_of_a_frame_is_refused_by_name() {
    let mut module = Module::start().await;
    for (place, lie) in (0..).zip(FRAME_LIES) {
        let asked = FeedLie::Frames(place);
        let mut carrier = module.carrier(asked).await;
        let (taken, refused) = refusal_after(&mut carrier, &mut receiver(asked)).await;
        assert!(says(&refused, lie.refusal), "{}: {refused}, not {}", lie.name, lie.refusal);
        assert_eq!(taken, (lie.frames)().len() - 1, "{}: the frames before the lie", lie.name);
    }
    module.assert_serves().await;
}

#[tokio::test]
async fn frames_of_an_earlier_attach_are_refused() {
    let mut module = Module::start().await;
    // its frames start at the first item in each attach
    let (carrier, receiver) = gone_on(&mut module, FeedLie::OtherCounts).await;
    let mut reader = FeedReader::new(carrier, receiver);
    let fault = within(async {
        loop {
            match poll_fn(|cx| reader.poll_next(cx)).await {
                Ok(Some(News::Define(_))) => {}
                Ok(news) => panic!("the items of before are taken again: {news:?}"),
                Err(ReadError::Fault(fault)) => return fault,
                Err(error) => panic!("the link broke: {}", said(&error)),
            }
        }
    })
    .await;
    assert_eq!(said(&fault), "track 1 item 32: item 0 came, item 32 was next");
    // the reader takes nothing more of this feed
    let after = within(poll_fn(|cx| reader.poll_next(cx))).await;
    assert!(
        matches!(&after, Err(ReadError::Fault(fault)) if matches!(fault.why, Wrong::Ended)),
        "the feed goes on after a lie: {after:?}"
    );
    module.assert_serves().await;
}

#[tokio::test]
async fn a_track_defined_otherwise_after_a_resume_is_refused() {
    let mut module = Module::start().await;
    let (mut carrier, mut receiver) = gone_on(&mut module, FeedLie::DefinesAnew).await;
    let refused = refusal(&mut carrier, &mut receiver).await;
    assert_eq!(refused, "track 1: defined again, and otherwise");
    module.assert_serves().await;
}

#[tokio::test]
async fn an_item_of_the_output_that_is_no_frame_breaks_the_feed() {
    let mut module = Module::start().await;
    let mut carrier = module.stopped().await;
    module.write_garbage(NO_FRAME).await;
    let broken = within(poll_fn(|cx| carrier.poll_receive(cx))).await.expect_err("bytes that are no frame");
    assert_garbage(&broken);
    // the same cause the other way
    assert_garbage(&send_break(&mut carrier).await);
    module.assert_serves().await;
}

#[tokio::test]
async fn an_item_of_the_counts_that_is_no_count_breaks_the_way_in() {
    let mut module = Module::start().await;
    let mut carrier = module.stopped().await;
    module.write_garbage(NO_COUNT).await;
    assert_garbage(&send_break(&mut carrier).await);
    let receives = poll_fn(|cx| Poll::Ready(carrier.poll_receive(cx))).await;
    assert!(receives.is_pending(), "the frames that come out may go on: {receives:?}");
    module.assert_serves().await;
}

#[tokio::test]
async fn an_output_that_closes_before_its_end_breaks_the_feed() {
    let mut module = Module::start().await;
    let mut carrier = module.carrier(FeedLie::Closes).await;
    let mut receiver = receiver(FeedLie::Closes);
    let refused = refusal(&mut carrier, &mut receiver).await;
    assert!(refused.ends_with("the module closed the feed"), "{refused}");
    assert!(!receiver.is_finished(), "a feed without its end is not finished");
    module.assert_serves().await;
}

#[tokio::test]
async fn a_count_above_what_was_sent_breaks_the_feed() {
    let mut module = Module::start().await;
    let mut carrier = module.carrier(FeedLie::CountAbove).await;
    let refused = refusal(&mut carrier, &mut receiver(FeedLie::CountAbove)).await;
    assert!(refused.ends_with("the module says it took 1 frames, after 0 and of 0 sent"), "{refused}");
    assert_eq!(carrier.taken(), 0, "a false count is not kept");
    module.assert_serves().await;
}

#[tokio::test]
async fn a_count_that_goes_back_breaks_the_feed() {
    let mut module = Module::start().await;
    let mut carrier = module.carrier(FeedLie::CountBack).await;
    send_two(&mut carrier).await;
    let refused = refusal(&mut carrier, &mut receiver(FeedLie::CountBack)).await;
    assert!(refused.ends_with("the module says it took 1 frames, after 2 and of 2 sent"), "{refused}");
    assert_eq!(carrier.taken(), 2, "the count before the lie stays");
    module.assert_serves().await;
}

#[tokio::test]
async fn counts_of_other_attaches_are_dropped() {
    let mut module = Module::start().await;
    let lie = FeedLie::OtherCounts;
    let mut carrier = module.carrier(lie).await;
    let mut receiver = receiver(lie);
    send_two(&mut carrier).await;
    within(async {
        while !receiver.is_finished() {
            let frame = poll_fn(|cx| carrier.poll_receive(cx)).await.expect("the link is there");
            receiver.take(frame).expect("an honest frame");
        }
        poll_fn(|cx| {
            if let Poll::Ready(Err(broken)) = carrier.poll_ready(cx) {
                panic!("a count of another attach breaks the feed: {}", said(&broken));
            }
            if carrier.taken() == 2 { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
    })
    .await;
    module.assert_serves().await;
}

#[tokio::test]
async fn a_first_count_of_another_attach_starts_no_feed() {
    let mut module = Module::start().await;
    let error = module.no_feed(FeedLie::OtherStart).await;
    assert!(matches!(error, AttachError::Link(LinkFault::WrongStart)), "{error:?}");
    module.assert_serves().await;
}

#[tokio::test]
async fn a_first_count_that_is_not_0_starts_no_feed() {
    let mut module = Module::start().await;
    let error = module.no_feed(FeedLie::LateStart).await;
    assert!(matches!(error, AttachError::Link(LinkFault::WrongStart)), "{error:?}");
    module.assert_serves().await;
}

/// A link for a writer that sends nothing over it.
struct Nowhere;

impl Carrier for Nowhere {
    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        Poll::Pending
    }

    fn send(&mut self, _frame: FrameOwned) -> Result<(), Broken> {
        Err(Broken::default())
    }

    fn poll_receive(&mut self, _cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        Poll::Pending
    }

    fn taken(&self) -> u64 {
        0
    }
}

/// Writes four items of [INPUT] over `carrier`, for a side that takes `limits`.
fn four_items<C: Carrier>(carrier: C, limits: &Limits) -> FeedWriter<C> {
    let mut writer = FeedWriter::inputs(carrier, limits);
    writer.define(&clock(1, ClockOrigin::Boot)).expect("an honest definition");
    writer.define(&DescribeOwned::Track(track_def(EVENTS))).expect("an honest definition");
    writer.begin_track(INPUT.track, INPUT.first_item).expect("the first item of the input");
    writer.push_items(INPUT.track, &honest_events(0..4)).expect("honest items");
    writer
}

#[tokio::test]
async fn a_position_in_another_run_is_dropped() {
    let mut module = Module::start().await;
    let answer = module.answer(FeedLie::PositionOfAnotherRun).await;
    assert_eq!(answer.go_on.len(), 1, "the lie is there: {answer:?}");
    assert_eq!(go_on(&[INPUT], &answer), Ok(vec![]), "the input starts at its first item");
    module.assert_serves().await;
}

#[tokio::test]
async fn a_position_before_the_first_item_is_refused() {
    let mut module = Module::start().await;
    let answer = module.answer(FeedLie::PositionTooEarly).await;
    let error = go_on(&[INPUT], &answer).expect_err("a position that was never attached");
    assert!(matches!(error, AnswerError::TooEarly { .. }), "{error:?}");
    assert_eq!(said(&error), "track 1: goes on at item 7, attached from item 8");
    module.assert_serves().await;
}

#[tokio::test]
async fn a_position_of_a_track_not_attached_is_refused() {
    let mut module = Module::start().await;
    let answer = module.answer(FeedLie::PositionNotAttached).await;
    let error = go_on(&[INPUT], &answer).expect_err("a track that was never attached");
    assert_eq!(error, AnswerError::NotAttached(TrackNum::new(9)));
    assert_eq!(said(&error), "track 9: goes on and was not attached");
    module.assert_serves().await;
}

#[tokio::test]
async fn a_position_past_what_was_sent_is_refused_by_the_writer() {
    let mut module = Module::start().await;
    let answer = module.answer(FeedLie::PositionPast).await;
    let go_on = go_on(&[INPUT], &answer).expect("only the source knows its last item");
    let past = Next { track: INPUT.track, item: ItemNum::new(u64::MAX) };
    assert_eq!(go_on, [past], "the lie is passed on");
    let mut writer = four_items(Nowhere, &answer.limits);
    let begin = Begin { go_on, limits: answer.limits, delay_max: DELAY_MAX };
    let error = writer.resume(Nowhere, &begin).expect_err("an item that was never sent");
    assert!(matches!(error, WriteError::Ahead { .. }), "{error:?}");
    assert_eq!(said(&error), "track 1: item 18446744073709551615 was asked for and never sent");
    module.assert_serves().await;
}

#[tokio::test]
async fn an_answer_with_limits_below_the_least_is_refused() {
    let mut module = Module::start().await;
    for limit in [0, 1] {
        let error = module.no_feed(FeedLie::Limits(limit)).await;
        assert!(
            matches!(error, AttachError::Answer(Bad::TooSmall { part: Part::Frame, .. })),
            "{limit}: {error:?}"
        );
        let text = format!("the module's answer to an attach breaks the contract: frame: {limit}, at least 1024");
        assert_eq!(said(&error), text);
    }
    module.assert_serves().await;
}

#[tokio::test]
async fn the_largest_limits_there_are_take_a_feed() {
    let mut module = Module::start().await;
    let (answer, carrier) = module.attach(FeedLie::Limits(u32::MAX), vec![]).await.expect("no limit is too large");
    assert_eq!(answer.limits.block.get(), u32::MAX, "the lie is there");
    let mut writer = four_items(carrier, &answer.limits);
    within(poll_fn(|cx| writer.poll_room(cx))).await.expect("the items go out");
    module.assert_serves().await;
}

#[tokio::test]
async fn an_answer_that_names_a_track_twice_is_refused() {
    let mut module = Module::start().await;
    let error = module.no_feed(FeedLie::TrackTwice).await;
    assert!(matches!(error, AttachError::Answer(Bad::Twice(_))), "{error:?}");
    assert!(said(&error).ends_with("track 1 named twice"), "{}", said(&error));
    module.assert_serves().await;
}

#[tokio::test]
async fn an_answer_with_too_many_tracks_is_refused() {
    let mut module = Module::start().await;
    let error = module.no_feed(FeedLie::TracksTooMany).await;
    assert!(matches!(error, AttachError::Answer(Bad::TooLarge { .. })), "{error:?}");
    assert!(said(&error).ends_with("tracks: 4097, at most 4096"), "{}", said(&error));
    module.assert_serves().await;
}

#[tokio::test]
async fn the_words_of_a_refusal_are_cleaned_and_cut() {
    let mut module = Module::start().await;
    let error = module.no_feed(FeedLie::Misleading).await;
    let AttachError::Refused(FeedErrorOwned::Refused(why)) = &error else {
        panic!("{error:?}")
    };
    assert!(!why.contains(MISLEADING), "a character that turns the text around: {why:?}");
    assert!(why.len() <= REASON_MAX, "{} bytes of a refusal", why.len());
    assert!(why.ends_with("xxx"), "the words themselves stay: {why:?}");
    module.assert_serves().await;
}

/// Has the module flood a stream that nobody reads by `order`, until its link ends. Gives why it ended.
async fn end_of_flood(module: &Module, order: u32) -> GapReason {
    let mut events = module.client.cmd.connection_events();
    let answer = timeout(HANG_MAX * 3, FeedTrialled::ping(&module.client, &CallContext::local(), order)).await;
    let answer = answer.expect("the client ends the flood");
    assert!(answer.is_err(), "the module answered, so its flood ended by itself: {answer:?}");
    within(async {
        loop {
            let event = events.recv().await.expect("the end of the link is told");
            if let ConnectionEvent::Disconnected { reason, .. } = event {
                return reason;
            }
        }
    })
    .await
}

/// `reason` names the window of the stream at `stream`.
fn assert_past_the_window(reason: &GapReason, stream: [u32; 2]) {
    let GapReason::DeviceOverrun(Some(Overrun::ReliableWindow { path, .. })) = reason else {
        panic!("the link ended for another reason: {reason}")
    };
    assert_eq!(path, &stream, "the stream that went on");
}

#[tokio::test]
async fn a_module_that_ignores_the_window_is_ended_by_the_client() {
    let mut module = Module::start().await;
    let mut carrier = module.stopped().await;
    assert_past_the_window(&end_of_flood(&module, FLOOD).await, OUTPUT);
    within(async {
        for _ in 0..=QUEUED_MAX {
            if let Err(broken) = poll_fn(|cx| carrier.poll_receive(cx)).await {
                assert!(matches!(cause(&broken), LinkFault::Disconnected), "{broken:?}");
                return;
            }
        }
        panic!("more than {QUEUED_MAX} frames were kept")
    })
    .await;
    let after = within(FeedTrialled::ping(&module.client, &CallContext::local(), 7)).await;
    assert!(after.is_err(), "the link is ended: {after:?}");
}

#[tokio::test]
async fn a_module_that_floods_its_counts_is_ended_by_the_client() {
    let mut module = Module::start().await;
    // nobody polls the carrier meanwhile, so no count is read
    let mut carrier = module.stopped().await;
    assert_past_the_window(&end_of_flood(&module, FLOOD_COUNTS).await, INPUT_TAKEN);
    let broken = send_break(&mut carrier).await;
    assert!(matches!(cause(&broken), LinkFault::Disconnected), "{broken:?}");
    let after = within(FeedTrialled::ping(&module.client, &CallContext::local(), 7)).await;
    assert!(after.is_err(), "the link is ended: {after:?}");
}

/// What the memory of a flood takes on Linux, which tells it.
#[cfg(target_os = "linux")]
mod memory {
    use eventfull_module_trial::untrusted_feed::FLOOD_SMALL;

    use super::*;

    /// The most this process may grow by: the window of 4 MiB, the buffers of the link and what the allocator keeps.
    const GROWTH_MAX: u64 = 32 << 20;

    /// The bytes of this process in memory.
    fn resident() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").expect("the kernel tells it");
        let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:")).expect("its line");
        let kib = line.trim().trim_end_matches(" kB").parse::<u64>().expect("a number");
        kib << 10
    }

    /// How much this process grew by the flood of `order`, while the carrier still holds what came.
    async fn growth(order: u32) -> u64 {
        let mut module = Module::start().await;
        let carrier = module.stopped().await;
        let before = resident();
        let reason = end_of_flood(&module, order).await;
        let grown = resident().saturating_sub(before);
        drop(carrier);
        assert_past_the_window(&reason, OUTPUT);
        grown
    }

    #[tokio::test]
    async fn a_module_that_ignores_the_window_takes_little_memory() {
        let grown = growth(FLOOD).await;
        assert!(grown < GROWTH_MAX, "{grown} bytes more");
    }

    /// The client lets as many events wait as the window has bytes, and each costs far more than a byte: `Inner::overrun` in
    /// wire_weaver_client's `client/positioned.rs`.
    #[ignore = "FEED-9, P2401#24dec-1746: wire_weaver's client keeps 4 Mi events of a reliable stream nobody reads"]
    #[tokio::test]
    async fn a_module_that_floods_with_tiny_frames_takes_little_memory() {
        let grown = growth(FLOOD_SMALL).await;
        assert!(grown < GROWTH_MAX, "{grown} bytes more");
    }
}
