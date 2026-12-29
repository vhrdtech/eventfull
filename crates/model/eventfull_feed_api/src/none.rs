//! The feed of a module that has none.

use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error, ItemSource, ItemStream};
use wire_weaver::stream::{Cursor, Positioned};

use crate::{AttachOwned, AttachedOwned, Feed, FeedErrorOwned, FrameOwned, Taken};

/// The feed of a module whose contract mounts one and that gives nothing by it: it refuses every attach.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoFeed;

const NONE: &str = "the module has no feed";

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; nothing here waits")]
impl Feed for NoFeed {
    async fn attach(&self, _: &CallContext, _: AttachOwned) -> Result<AttachedOwned, CallError<FeedErrorOwned>> {
        Err(CallError::Api(FeedErrorOwned::Refused(NONE.to_owned())))
    }

    async fn input(&self, _: &CallContext, _: ItemSource<FrameOwned>) -> Result<(), Error> {
        Err(Error::unavailable(NONE))
    }

    async fn output(&self, _: &CallContext) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        Err(Error::unavailable(NONE))
    }

    async fn output_resume(&self, _: &CallContext, _: Cursor) -> Result<ItemStream<Positioned<FrameOwned>>, Error> {
        Err(Error::unavailable(NONE))
    }

    async fn output_taken(&self, _: &CallContext, _: ItemSource<Taken>) -> Result<(), Error> {
        Err(Error::unavailable(NONE))
    }

    async fn input_taken(&self, _: &CallContext) -> Result<ItemStream<Positioned<Taken>>, Error> {
        Err(Error::unavailable(NONE))
    }

    async fn input_taken_resume(&self, _: &CallContext, _: Cursor) -> Result<ItemStream<Positioned<Taken>>, Error> {
        Err(Error::unavailable(NONE))
    }

    async fn detach(&self, _: &CallContext) -> Result<(), Error> {
        Ok(())
    }
}
