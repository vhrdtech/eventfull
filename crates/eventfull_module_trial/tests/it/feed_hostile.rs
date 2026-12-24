//! A module that lies in its feed is refused or ended, with the reason (FEED-9).
//!
//! `module_feed_hostile` runs as a program of its own over its pipes. What a lie in frames may take of the memory is asserted
//! in `feed_lies`, over the same lies.

use std::future::poll_fn;
use std::process::Stdio;
use std::task::Poll;

use eventfull_feed::{Carrier, FeedReader, News, ReadError, ReadItems, Receiver, Wrong};
use eventfull_feed_api::{AttachOwned, AttachedOwned, Bad, DELAY_MAX, Feed as _, FeedErrorOwned, FrameOwned, Late, Next, REASON_MAX};
use eventfull_module_host::client_config;
use eventfull_module_host::feed::{AttachError, HostCarrier, LinkFault, Links, attach};
use eventfull_module_trial::untrusted_feed::{EVENTS, FLOOD, FRAME_LIES, FeedLie, MISLEADING, SMALL, said};
use eventfull_module_trial::{FeedTrialClient, feed_link};
use eventfull_module_trial_api::{FEED_CONTRACT, FeedTrialled};
use tokio::process::{Child, Command};
use tokio::time::timeout;
use wire_weaver::CallContext;
use wire_weaver_client::{ConnectionEvent, GapReason, Overrun, WwClient};
use ww_tape::{ItemNum, TrackNum};

use crate::support::HANG_MAX;

const HOSTILE: &str = env!("CARGO_BIN_EXE_module_feed_hostile");
/// The path of the feed's output in the trial contract.
const OUTPUT: [u32; 2] = [1, 2];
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
            inputs: vec![],
            output: lie.output(),
            go_on,
            limits: SMALL,
            delay_max: DELAY_MAX,
        };
        let level = FeedTrialled::feed(&self.client);
        within(async {
            let links = Links {
                input: level.input().await.expect("the way in opens"),
                output: level.output(),
                output_taken: level.output_taken().await.expect("the way of the counts opens"),
                input_taken: level.input_taken(),
            };
            attach(&level, &CallContext::local(), request, links).await
        })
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
    let refusal = async {
        loop {
            match poll_fn(|cx| carrier.poll_receive(cx)).await {
                Ok(frame) => {
                    if let Err(fault) = receiver.take(frame) {
                        return said(&fault);
                    }
                }
                Err(broken) => return said(&broken),
            }
        }
    };
    within(refusal).await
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
        let refused = refusal(&mut carrier, &mut receiver(asked)).await;
        assert!(refused.contains(lie.refusal), "{}: {refused}, not {}", lie.name, lie.refusal);
    }
    module.assert_serves().await;
}

#[tokio::test]
async fn frames_of_an_earlier_attach_are_refused() {
    let mut module = Module::start().await;
    // its frames start at the first item in each attach
    let lie = FeedLie::OtherCounts;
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
    assert!(said(&fault).contains("item 0 came, item 32 was next"), "{}", said(&fault));
    // the reader takes nothing more of this feed
    let after = within(poll_fn(|cx| reader.poll_next(cx))).await;
    assert!(
        matches!(&after, Err(ReadError::Fault(fault)) if matches!(fault.why, Wrong::Ended)),
        "the feed goes on after a lie: {after:?}"
    );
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

/// Has the module flood the output that nobody reads with `order`, until its link ends. Gives why it ended.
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

/// `reason` names the output's window.
fn assert_past_the_window(reason: &GapReason) {
    let GapReason::DeviceOverrun(Some(Overrun::ReliableWindow { path, .. })) = reason else {
        panic!("the link ended for another reason: {reason}")
    };
    assert_eq!(path, &OUTPUT, "the stream that went on");
}

#[tokio::test]
async fn a_module_that_ignores_the_window_is_ended_by_the_client() {
    let mut module = Module::start().await;
    let mut carrier = module.stopped().await;
    assert_past_the_window(&end_of_flood(&module, FLOOD).await);
    within(async {
        for _ in 0..=QUEUED_MAX {
            if let Err(broken) = poll_fn(|cx| carrier.poll_receive(cx)).await {
                assert!(said(&broken).len() > "the link of the feed broke".len(), "a break without its cause");
                return;
            }
        }
        panic!("more than {QUEUED_MAX} frames were kept")
    })
    .await;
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
        assert_past_the_window(&reason);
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
