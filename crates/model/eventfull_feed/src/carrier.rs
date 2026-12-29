//! What frames travel over.

use std::error::Error;
use std::fmt;
use std::task::{Context, Poll};

use eventfull_feed_api::FrameOwned;

/// One end of a link that carries frames both ways, in order, each once, until it breaks.
///
/// A broken carrier stays broken: the feed goes on over a new one, from the positions the two sides tell each other.
/// It bounds what is on the way, so a slow reader stops the sender and no memory grows.
///
/// [poll_ready](Self::poll_ready) and [poll_receive](Self::poll_receive) each keep the waker of their last call, also
/// when they answer Ready. That of poll_ready is woken for room and when [taken](Self::taken) grows: a sender that
/// waits for its last frame to be taken has nothing else to wait on. That of poll_receive is woken for a frame that
/// came. Both are woken when the link breaks.
pub trait Carrier: Send {
    /// Ready when a frame can be sent.
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>>;

    /// Sends a frame, after [poll_ready](Self::poll_ready) was ready.
    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken>;

    /// The next frame from the other side.
    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>>;

    /// How many of the frames sent here the program on the other side has taken out of its end.
    ///
    /// Every frame counts, [Finish](FrameOwned::Finish) too: a direction is done only when that one is taken.
    /// Frames that only reached a buffer of the link do not count: after a break the other side may ask for them again.
    ///
    /// The number never goes down and never passes the frames sent here. The carrier checks that before it tells it: a
    /// count of the other side that breaks this breaks the link. A broken carrier keeps its last number, also when a new
    /// one took its place: a feed whose last frame was taken before the break is done.
    fn taken(&self) -> u64;
}

/// For an end whose kind is known only while the program runs.
impl<C: Carrier + ?Sized> Carrier for Box<C> {
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Broken>> {
        (**self).poll_ready(cx)
    }

    fn send(&mut self, frame: FrameOwned) -> Result<(), Broken> {
        (**self).send(frame)
    }

    fn poll_receive(&mut self, cx: &mut Context<'_>) -> Poll<Result<FrameOwned, Broken>> {
        (**self).poll_receive(cx)
    }

    fn taken(&self) -> u64 {
        (**self).taken()
    }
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
