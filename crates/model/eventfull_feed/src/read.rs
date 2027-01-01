//! What an author reads with.

use std::error::Error;
use std::fmt;
use std::task::{Context, Poll, ready};

use eventfull_feed_api::{Input, Next, Position, RunId};

use crate::batch::News;
use crate::carrier::{Broken, Carrier};
use crate::error::Fault;
use crate::receiver::{Receiver, Taken};

/// How many frames or news one poll takes at most before other tasks get their turn. Fewer would wake the task more often than
/// it works, more would hold a thread for longer than a picture on the screen lasts.
pub(crate) const NEWS_MAX: usize = 64;

/// The items of some tracks, in the order they are given: over a feed, or from a store in the same program.
pub trait ReadItems {
    /// Why it cannot go on.
    type Error;

    /// The next news; None once every track has ended. Pending wakes the task when there is more, at once where others are
    /// only to get their turn.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, Self::Error>>;
}

/// Reads the items of a feed from a carrier.
#[derive(Debug)]
pub struct FeedReader<C> {
    carrier: C,
    receiver: Receiver,
    /// What the last frame said and nobody took yet, kept over a new link
    taken: Taken,
}

/// Why a reader of a feed cannot go on.
#[derive(Debug)]
pub enum ReadError {
    /// The link broke. The feed goes on over a new one.
    Broken(Broken),
    /// The other side broke the contract. The feed is over.
    Fault(Fault),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Broken(_) => "the feed cannot receive",
            Self::Fault(_) => "the other side of the feed broke the contract",
        })
    }
}

impl Error for ReadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Broken(e) => Some(e),
            Self::Fault(e) => Some(e),
        }
    }
}

impl<C: Carrier> FeedReader<C> {
    /// Reads from `carrier` through `receiver`, which has begun or is begun by the methods here.
    pub fn new(carrier: C, receiver: Receiver) -> Self {
        Self { carrier, receiver, taken: Taken::default() }
    }

    /// The carrier, for the direction the other way.
    pub fn carrier_mut(&mut self) -> &mut C {
        &mut self.carrier
    }

    /// Reads from `carrier` from now on.
    pub fn set_carrier(&mut self, carrier: C) {
        self.carrier = carrier;
    }

    /// Begins or goes on with `inputs` ([Receiver::begin_inputs]), over a carrier set before or after.
    pub fn begin_inputs(&mut self, inputs: &[Input]) -> Vec<Position> {
        self.receiver.begin_inputs(inputs)
    }

    /// Begins or goes on with the output `run` ([Receiver::begin_output]), over a carrier set before or after: the
    /// positions belong in the request that brings the carrier, and `inputs` are the runs of the inputs in it.
    pub fn begin_output(&mut self, run: RunId, inputs: &[RunId]) -> Vec<Next> {
        self.receiver.begin_output(run, inputs)
    }

    /// Goes on over `carrier` with `inputs`.
    pub fn resume_inputs(&mut self, carrier: C, inputs: &[Input]) -> Vec<Position> {
        self.set_carrier(carrier);
        self.begin_inputs(inputs)
    }

    /// Goes on over `carrier` with the output `run` of a module that is given `inputs` ([Receiver::begin_output]).
    pub fn resume_output(&mut self, carrier: C, run: RunId, inputs: &[RunId]) -> Vec<Next> {
        self.set_carrier(carrier);
        self.begin_output(run, inputs)
    }
}

impl<C: Carrier> ReadItems for FeedReader<C> {
    type Error = ReadError;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, ReadError>> {
        if let Some(news) = self.taken.next() {
            return Poll::Ready(Ok(Some(news)));
        }
        if let Some(news) = self.receiver.restarted() {
            return Poll::Ready(Ok(Some(news)));
        }
        for _ in 0..NEWS_MAX {
            if self.receiver.is_finished() {
                return Poll::Ready(Ok(None));
            }
            let frame = ready!(self.carrier.poll_receive(cx)).map_err(ReadError::Broken)?;
            self.taken = self.receiver.take(frame).map_err(ReadError::Fault)?;
            if let Some(news) = self.taken.next() {
                return Poll::Ready(Ok(Some(news)));
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
