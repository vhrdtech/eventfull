//! What frames travel over.

use std::error::Error;
use std::fmt;
use std::task::{Context, Poll};

use eventfull_feed_api::FrameOwned;

/// One end of a link that carries frames both ways, in order, each once, until it breaks.
///
/// A broken carrier stays broken: the feed goes on over a new one, from the positions the two sides tell each other.
/// It bounds what is on the way, so a slow reader stops the sender and no memory grows.
pub trait Carrier: Send {
    /// Ready when a frame can be sent. Pending wakes the task when one can, when [taken](Self::taken) grows, or when
    /// the link breaks.
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>>;

    /// Sends a frame, after [poll_ready](Self::poll_ready) was ready.
    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken>;

    /// The next frame from the other side. Pending wakes the task when there is one, or when the link breaks.
    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>>;

    /// How many of the frames sent here the program on the other side has taken out of its end.
    ///
    /// Frames that only reached a buffer of the link do not count: after a break the other side may ask for them again.
    fn taken(&self) -> u64;
}

/// The link is gone.
#[derive(Debug, Default)]
pub struct Broken {
    /// What the link says of it.
    pub cause: Option<Box<dyn Error + Send + Sync>>,
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the link of the feed broke")
    }
}

impl Error for Broken {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|e| -> &(dyn Error + 'static) { e })
    }
}
