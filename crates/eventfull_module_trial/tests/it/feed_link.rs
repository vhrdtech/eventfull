//! The link of a feed over the pipes of a confined module (FEED-8).

use std::future::poll_fn;
use std::task::Poll;
use std::time::{Duration, Instant};

use eventfull_feed::{Broken, Carrier};
use eventfull_feed_api::{
    AttachOwned, AttachedOwned, BlockPartOwned, DELAY_MAX, Feed, FrameOwned, Late, Limits, OUTPUT_WINDOW, RunId, Taken,
};
use eventfull_module_host::feed::{AttachError, HostCarrier, LinkFault, Links, attach};
use eventfull_module_host::{AllowList, PersonsAct, Running, Started, read_module, start};
use eventfull_module_trial::{FeedTrialClient, feed_link, shape};
use eventfull_module_trial_api::{FEED_CONTRACT, FeedTrialled};
use exact_units::Fixed;
use tokio::time::timeout;
use wire_weaver::CallContext;
use ww_tape::{ItemNum, TrackNum};

use crate::start::Bench;
use crate::support::{HANG_MAX, granted};

/// The module whose nonce orders what it does.
const FEED_LINK: &str = env!("CARGO_BIN_EXE_module_feed_link");
/// The nonce that has every frame given back.
const GIVE_BACK: u64 = 0;
/// The bytes of a large frame: half of what a frame may carry.
const LARGE: u32 = 32 << 10;

/// The module, installed, allowed, confined and started.
async fn started() -> (Bench, FeedTrialClient, Running) {
    let bench = Bench::new(FEED_LINK, None, &shape());
    let file = read_module(&bench.program).expect("a module");
    let mut list = AllowList::default();
    list.allow(PersonsAct::by_the_person(), &file, granted()).expect("it can work with this");
    let started = start(&list, &file, &FEED_CONTRACT, &bench.starter, feed_link);
    let Started { client, running, .. } = timeout(HANG_MAX * 2, started).await.expect("a start ends").expect("it starts");
    (bench, client, running)
}

/// Attach number `number`, whose output's run has `nonce`.
fn request(number: u32, nonce: u64) -> AttachOwned {
    let (inputs, go_on, limits) = (Vec::new(), Vec::new(), Limits::DEFAULT);
    let output = RunId { record: [7; 16], nonce };
    AttachOwned { number, inputs, output, go_on, limits, delay_max: DELAY_MAX }
}

/// Attaches as number `number`, with an output whose run has `nonce`.
async fn asked(client: &FeedTrialClient, number: u32, nonce: u64) -> Result<(AttachedOwned, HostCarrier), AttachError> {
    let request = request(number, nonce);
    let level = client.feed();
    let links = Links {
        input: level.input().await.expect("the input"),
        output: level.output(),
        output_taken: level.output_taken().await.expect("the counts of the output"),
        input_taken: level.input_taken(),
    };
    let cx = CallContext::local();
    let feed = FeedTrialled::feed(client);
    attach(&feed, &cx, request, links).await
}

/// The app's end of a feed, attached as number `number`, whose output's run has `nonce`.
async fn attached(client: &FeedTrialClient, running: &Running, number: u32, nonce: u64) -> HostCarrier {
    let answer = running.call("attach", HANG_MAX, asked(client, number, nonce)).await.expect("it runs");
    let (said, carrier) = answer.expect("the module takes the feed");
    assert_eq!(said.limits, Limits::DEFAULT);
    carrier
}

/// The frame number `n` of a feed, with its number in its bytes.
fn large(n: u32) -> FrameOwned {
    let mut bytes = n.to_le_bytes().to_vec();
    bytes.resize(usize::try_from(LARGE).expect("a small number"), 0x55);
    let (at, len) = (Fixed::new(0), Fixed::new(LARGE));
    FrameOwned::Block(BlockPartOwned {
        track: TrackNum::new(1),
        first_item: ItemNum::new(n.into()),
        at,
        len,
        bytes,
    })
}

/// The smallest frame there is with a number.
fn small(items: u64) -> FrameOwned {
    FrameOwned::Late(Late { track: TrackNum::new(1), items })
}

/// Sends `frame` once there is room.
async fn send(carrier: &mut HostCarrier, frame: FrameOwned) -> Result<(), Broken> {
    poll_fn(|cx| carrier.poll_ready(cx)).await?;
    carrier.send(frame)
}

async fn next(carrier: &mut HostCarrier) -> Result<FrameOwned, Broken> {
    poll_fn(|cx| carrier.poll_receive(cx)).await
}

/// Sends `frames` and the end while it reads what comes back, and checks that it is the same in the same order.
async fn there_and_back(carrier: &mut HostCarrier, frames: u32, frame: impl Fn(u32) -> FrameOwned) {
    let of = |n: u32| if n < frames { frame(n) } else { FrameOwned::Finish };
    let (mut sent, mut got) = (0, 0);
    poll_fn(|cx| {
        while sent <= frames
            && let Poll::Ready(ready) = carrier.poll_ready(cx)
        {
            ready.and_then(|()| carrier.send(of(sent))).expect("the link is there");
            sent += 1;
        }
        while let Poll::Ready(came) = carrier.poll_receive(cx) {
            assert!(came.expect("the link is there") == of(got), "frame {got} is not the one that was sent");
            got += 1;
            if got > frames {
                return Poll::Ready(());
            }
        }
        Poll::Pending
    })
    .await;
    // the module had every frame before it gave the last one back; its count of them may come a little later
    let all = u64::from(frames) + 1;
    poll_fn(|cx| {
        let polled = carrier.poll_ready(cx);
        if carrier.taken() == all {
            return Poll::Ready(());
        }
        assert!(!matches!(polled, Poll::Ready(Err(_))), "the link broke before the last count");
        Poll::Pending
    })
    .await;
}

#[tokio::test]
async fn frames_go_both_ways_through_a_confined_module() {
    let (_bench, client, running) = started().await;
    let mut carrier = attached(&client, &running, 1, GIVE_BACK).await;
    // more than all the credit and windows of the link together
    timeout(HANG_MAX, there_and_back(&mut carrier, 500, large))
        .await
        .expect("no way waits for the other");
}

#[tokio::test]
async fn a_second_attach_gets_a_feed_of_its_own() {
    let (_bench, client, running) = started().await;
    let mut first = attached(&client, &running, 1, GIVE_BACK).await;
    // left in the middle: the frames that are on the way belong to nobody
    for n in 0..20 {
        send(&mut first, large(n)).await.expect("the link is there");
    }
    next(&mut first).await.expect("one came back");
    drop(first);
    let mut second = attached(&client, &running, 2, GIVE_BACK).await;
    let whole = there_and_back(&mut second, 20, |n| small(u64::from(n) + 100));
    timeout(HANG_MAX, whole).await.expect("it starts from nothing");
}

/// A module that is gone right after its sender is done: the app has every frame, and then sees the end.
#[tokio::test]
async fn nothing_is_lost_when_the_module_exits_right_after_its_sender_is_done() {
    // more than the module's queue holds, and a few times: the exit meets the link in different moments
    for frames in [1_u64, 7, 300, 301] {
        let (_bench, client, running) = started().await;
        let mut carrier = attached(&client, &running, 1, frames).await;
        let all = async {
            for items in 1..=frames {
                assert_eq!(next(&mut carrier).await.expect("the feed is not complete"), small(items));
            }
            assert_eq!(next(&mut carrier).await.expect("the end is part of the feed"), FrameOwned::Finish);
            next(&mut carrier).await.expect_err("the module is gone")
        };
        let broken = timeout(HANG_MAX, all).await.expect("the module exits");
        let cause = broken.cause.expect("a break has its cause");
        assert!(cause.downcast_ref::<LinkFault>().is_some(), "{cause}");
    }
}

/// Both ends rest on this: a count is made only when the one before was read, so one is on the way and the next is the newest.
///
/// The streams are opened by hand, so that the counts wait unread. Were the module asked for its next count any earlier, it
/// would say 1, not 10.
#[tokio::test]
async fn a_count_is_made_only_when_the_one_before_was_read() {
    const FRAMES: u64 = 10;
    let (_bench, client, running) = started().await;
    let cx = CallContext::local();
    let feed = FeedTrialled::feed(&client);
    let answer = running.call("attach", HANG_MAX, Feed::attach(&feed, &cx, request(1, GIVE_BACK))).await;
    answer.expect("it runs").expect("the module takes the feed");
    let level = client.feed();
    // the window that the app's end asks for
    let mut counts = level.input_taken().window(1).call().await.expect("the counts open");
    let mut output = level.output().window(OUTPUT_WINDOW.get()).call().await.expect("the output opens");
    let mut input = level.input().await.expect("the input");
    input.open().await.expect("the input opens");
    let all = async {
        for n in 1..=FRAMES {
            input.send_owned(small(n)).await.expect("the link is there");
            // back again, so the module took it before the next one goes in
            assert_eq!(output.recv().await.expect("the link is there"), small(n));
        }
        // a call there and back: whatever the module had to say by now has arrived
        ask(&client).await;
        assert_eq!(counts.recv().await.expect("the first count"), Taken { attach: 1, frames: 0 });
        assert_eq!(counts.recv().await.expect("the next count"), Taken { attach: 1, frames: FRAMES });
    };
    timeout(HANG_MAX, all).await.expect("the counts come");
}

/// A small call.
async fn ask(client: &FeedTrialClient) {
    assert_eq!(FeedTrialled::ping(client, &CallContext::local(), 7).await.expect("an answer"), 7);
}

/// Sends large frames, which nobody takes back, until both ways stand full. Gives how many went in.
///
/// It is full when nothing more goes in after 100 calls there and back than before them. So those calls passed a full feed,
/// however slow the PC is.
async fn fill(carrier: &mut HostCarrier, client: &FeedTrialClient) -> u32 {
    /// What the credit and the window of the link hold: 4 MiB in and 1 MiB out.
    const HELD_MIN: u32 = 5 << 20;
    /// More than the link holds with the queues at each end: 32 MiB.
    const FRAMES: u32 = 1024;
    let mut sent = 0;
    loop {
        let before = sent;
        poll_fn(|cx| {
            while let Poll::Ready(ready) = carrier.poll_ready(cx) {
                ready.and_then(|()| carrier.send(large(sent))).expect("the link is there");
                sent += 1;
                assert!(sent < FRAMES, "the link holds {FRAMES} frames that nobody takes");
            }
            Poll::Ready(())
        })
        .await;
        if sent == before && sent * LARGE >= HELD_MIN {
            return sent;
        }
        for _ in 0..100 {
            ask(client).await;
        }
    }
}

/// Nobody takes what comes back, so both ways fill up and stand. Calls pass them.
#[tokio::test]
async fn calls_are_answered_beside_a_full_feed() {
    let (_bench, client, running) = started().await;
    let mut carrier = attached(&client, &running, 1, GIVE_BACK).await;
    let sent = timeout(HANG_MAX, fill(&mut carrier, &client)).await.expect("calls pass the feed");
    // it stood, and goes on
    let rest = async {
        for n in 0..sent {
            assert!(next(&mut carrier).await.expect("the link is there") == large(n), "frame {n}");
        }
    };
    timeout(HANG_MAX, rest).await.expect("the feed goes on");
}

#[tokio::test]
async fn a_carrier_dropped_while_the_link_is_full_leaves_the_next_feed_whole() {
    let (_bench, client, running) = started().await;
    let mut first = attached(&client, &running, 1, GIVE_BACK).await;
    timeout(HANG_MAX, fill(&mut first, &client)).await.expect("it fills");
    drop(first);
    let mut second = attached(&client, &running, 2, GIVE_BACK).await;
    // more than the link holds: it has all its credit again
    timeout(HANG_MAX, there_and_back(&mut second, 500, large)).await.expect("it is whole");
}

/// Gives an attach up after its first step, then one after its second, and so on until one gets to its end. A feed after
/// each is whole.
#[tokio::test]
async fn an_attach_given_up_halfway_leaves_the_next_feed_whole() {
    let (_bench, client, running) = started().await;
    let all = async {
        let mut number = 0;
        for steps in 1_u32.. {
            number += 1;
            let mut call = Box::pin(asked(&client, number, GIVE_BACK));
            let mut polls = 0;
            let done = poll_fn(|cx| {
                if polls == steps {
                    return Poll::Ready(None);
                }
                polls += 1;
                call.as_mut().poll(cx).map(Some)
            })
            .await;
            drop(call);
            let is_done = done.is_some();
            // the carrier of one that got to its end goes here
            drop(done.map(|answer| answer.expect("the module takes the feed")));
            number += 1;
            let mut carrier = attached(&client, &running, number, GIVE_BACK).await;
            there_and_back(&mut carrier, 20, |n| small(n.into())).await;
            if is_done {
                assert!(steps > 1, "an attach waits for the module");
                return;
            }
        }
    };
    timeout(HANG_MAX * 3, all).await.expect("each feed is whole");
}

/// An app must not do this. What the two give is open, but both end, and the next feed is whole.
#[tokio::test]
async fn two_attaches_at_once_leave_the_next_feed_whole() {
    let (_bench, client, running) = started().await;
    let both = async { tokio::join!(asked(&client, 1, GIVE_BACK), asked(&client, 2, GIVE_BACK)) };
    drop(timeout(HANG_MAX, Box::pin(both)).await.expect("both end"));
    let mut third = attached(&client, &running, 3, GIVE_BACK).await;
    let whole = there_and_back(&mut third, 20, |n| small(n.into()));
    timeout(HANG_MAX, whole).await.expect("it is whole");
}

/// What the link costs at full rate, and what a call waits beside it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "FEED-8: measures time, so it runs alone and in release"]
async fn ninety_nine_of_a_hundred_calls_take_at_most_5_ms_beside_a_full_feed() {
    const FRAMES: u32 = 20_000;
    const CALL_MAX: Duration = Duration::from_millis(5);
    let (_bench, client, running) = started().await;

    let mut carrier = attached(&client, &running, 1, GIVE_BACK).await;
    let begin = Instant::now();
    there_and_back(&mut carrier, FRAMES, |n| small(n.into())).await;
    let each = begin.elapsed() / FRAMES;
    drop(carrier);

    let mut carrier = attached(&client, &running, 2, GIVE_BACK).await;
    let begin = Instant::now();
    let feed = tokio::spawn(async move { there_and_back(&mut carrier, FRAMES, large).await });
    let mut waits = Vec::new();
    while !feed.is_finished() {
        let asked = Instant::now();
        ask(&client).await;
        waits.push(asked.elapsed());
    }
    feed.await.expect("the feed is whole");
    let rate = f64::from(FRAMES) * f64::from(LARGE) / f64::from(1 << 20) / begin.elapsed().as_secs_f64();
    waits.sort_unstable();
    assert!(waits.len() >= 100, "only {} calls beside the feed", waits.len());
    let at = *waits.get(waits.len() * 99 / 100).expect("100 calls at least");
    let worst = *waits.last().expect("100 calls at least");
    {
        eprintln!("a small frame there and back with its counts: {each:?}");
        eprintln!(
            "large frames: {rate:.0} MiB/s each way; {} calls, 99 of 100 within {at:?}, all within {worst:?}",
            waits.len()
        );
    }
    assert!(at <= CALL_MAX, "99 of 100 calls within {at:?}");
}
