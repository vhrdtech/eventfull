//! A module with a feed on its bare carrier, for the tests of the link (FEED-8).
//!
//! The nonce of the output's run orders what it does: with 0 it gives every frame back, else it says that many frames of
//! its own and exits at once.

use std::future::poll_fn;
use std::process::ExitCode;
use std::task::Poll;

use eventfull_feed::{Broken, Carrier};
use eventfull_feed_api::{AttachOwned, AttachedOwned, FeedErrorOwned, FrameOwned, Late, Limits};
use eventfull_module::Described;
use eventfull_module::feed::{FeedModule, Feeds, ModuleCarrier};
use eventfull_module_trial::shape;
use eventfull_module_trial_api::FeedTrialled;
use wire_weaver::CallContext;
use wire_weaver::call::Error;
use ww_tape::TrackNum;

/// Does what each attach orders, on a task of its own.
pub struct Author;

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the kit's trait is async, and these answers are at hand"
)]
impl FeedModule for Author {
    async fn attach(&self, request: AttachOwned, carrier: ModuleCarrier) -> Result<AttachedOwned, FeedErrorOwned> {
        let answer = AttachedOwned { go_on: Vec::new(), limits: Limits::DEFAULT, wanted: vec![] };
        // the end of a feed is no error here: the app detached, or left
        if request.output.nonce == 0 {
            tokio::spawn(async move { drop(give_back(carrier).await) });
        } else {
            let frames = request.output.nonce;
            tokio::spawn(async move {
                if say(carrier, frames).await.is_ok() {
                    leave();
                }
            });
        }
        Ok(answer)
    }
}

/// Sends every frame back, in order, to the last.
async fn give_back(mut carrier: ModuleCarrier) -> Result<(), Broken> {
    let mut sent = 0;
    loop {
        let frame = poll_fn(|cx| carrier.poll_receive(cx)).await?;
        let is_last = frame == FrameOwned::Finish;
        poll_fn(|cx| carrier.poll_ready(cx)).await?;
        carrier.send(frame)?;
        sent += 1;
        if is_last {
            return all_taken(&mut carrier, sent).await;
        }
    }
}

/// Says `frames` numbered ones and the end, and waits until the app has them.
async fn say(mut carrier: ModuleCarrier, frames: u64) -> Result<(), Broken> {
    for items in 1..=frames {
        poll_fn(|cx| carrier.poll_ready(cx)).await?;
        carrier.send(FrameOwned::Late(Late { track: TrackNum::new(1), items }))?;
    }
    poll_fn(|cx| carrier.poll_ready(cx)).await?;
    carrier.send(FrameOwned::Finish)?;
    all_taken(&mut carrier, frames + 1).await
}

/// Waits until the app's program has taken `sent` frames.
async fn all_taken(carrier: &mut ModuleCarrier, sent: u64) -> Result<(), Broken> {
    poll_fn(|cx| {
        let polled = carrier.poll_ready(cx);
        if carrier.taken() >= sent {
            return Poll::Ready(Ok(()));
        }
        match polled {
            Poll::Ready(Err(broken)) => Poll::Ready(Err(broken)),
            Poll::Ready(Ok(())) | Poll::Pending => Poll::Pending,
        }
    })
    .await
}

/// Ends the program, with whatever still waits on the link.
#[expect(
    clippy::exit,
    reason = "nothing may be left to send once a sender is done, and an exit at once shows it"
)]
fn leave() -> ! {
    std::process::exit(0)
}

/// The module.
pub struct Linked {
    module: Described,
    feeds: Feeds<Author>,
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "the contract's trait is async, and these answers are at hand"
)]
impl FeedTrialled for Linked {
    type Module<'a> = &'a Described;
    type Feed<'a> = &'a Feeds<Author>;

    fn module(&self) -> &Described {
        &self.module
    }

    fn feed(&self) -> &Feeds<Author> {
        &self.feeds
    }

    async fn ping(&self, _cx: &CallContext, value: u32) -> Result<u32, Error> {
        Ok(value)
    }
}

eventfull_module::serve! {
    contract: eventfull_module_trial_api :: FeedTrial,
    terms: eventfull_module_trial_api::FEED_CONTRACT,
    local: "eventfull_module_trial_api::FeedTrialled",
    id: eventfull_module_trial_api::FEED_TRIAL_FULL_GID,
    wire: eventfull_module_trial_api::FEED_TRIAL_WIRE_VERSION,
    module: crate::Linked,
}

fn main() -> ExitCode {
    let shape = shape();
    served::run(Linked { module: Described::new(shape.clone()), feeds: Feeds::new(Author) }, &shape)
}
