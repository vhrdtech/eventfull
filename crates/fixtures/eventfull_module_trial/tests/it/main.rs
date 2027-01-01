//! The kit and the host of modules over real programs of this crate.

mod confine;
mod end;
mod entries;
mod feed;
mod feed_hostile;
mod feed_lies;
mod feed_link;
mod feed_store;
mod find;
mod hostile;
mod kit;
mod layers;
mod start;
mod support;

use eventfull_feed::{Fault, News, Receiver};
use eventfull_feed_api::FrameOwned;

/// A receiver of which a test wants one frame's news, and no frame says two.
trait TakeOne {
    fn take_one(&mut self, frame: FrameOwned) -> Result<Option<News>, Fault>;
}

impl TakeOne for Receiver {
    fn take_one(&mut self, frame: FrameOwned) -> Result<Option<News>, Fault> {
        let mut taken = self.take(frame)?;
        let news = taken.next();
        assert_eq!(taken.next(), None, "a frame with one news");
        Ok(news)
    }
}
