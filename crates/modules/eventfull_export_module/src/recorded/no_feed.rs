//! The feed level of a module inside the app.

use eventfull_feed_api::{AttachOwned, AttachedOwned, Feed, FeedErrorOwned, FrameOwned, Taken};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemSource, ItemStream};
use wire_weaver::stream::{Cursor, Positioned};

/// Takes no feed: inside the app the recording is read from its store, see [`Module::feed`](crate::Module::feed).
#[derive(Debug, Clone, Copy)]
pub struct NoFeed;

fn none() -> Error {
    Error::unavailable("a module inside the app takes no feed")
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl Feed for NoFeed {
    async fn attach(&self, _: &CallContext, _: AttachOwned) -> Result<AttachedOwned, CallError<FeedErrorOwned>> {
        Err(CallError::Api(FeedErrorOwned::Refused("a module inside the app takes no feed".into())))
    }

    async fn input(&self, _: &CallContext, _: ItemSource<FrameOwned>) -> Result<(), Error> {
        Err(none())
    }

    async fn output(&self, _: &CallContext) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        Err(none())
    }

    async fn output_resume(&self, _: &CallContext, _: Cursor) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        Err(none())
    }

    async fn output_taken(&self, _: &CallContext, _: ItemSource<Taken>) -> Result<(), Error> {
        Err(none())
    }

    async fn input_taken(&self, _: &CallContext) -> Result<ItemStream<Positioned<Taken>>, Error> {
        Err(none())
    }

    async fn input_taken_resume(&self, _: &CallContext, _: Cursor) -> Result<ItemStream<Positioned<Taken>>, Error> {
        Err(none())
    }

    async fn detach(&self, _: &CallContext) -> Result<(), Error> {
        Ok(())
    }
}
