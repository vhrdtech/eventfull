//! Tests of both ends of a feed.
#![expect(clippy::indexing_slicing, reason = "an index past the end fails the test, as it should")]
mod answer;
mod bank;
mod bank_out;
mod by_time;
mod cut;
mod feed;
mod lanes;
mod made;
mod memory;
mod order;
mod pump;
mod refuse;
mod sender;
mod writer;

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
