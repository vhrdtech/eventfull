//! What an author reads with.

use std::error::Error;
use std::fmt;
use std::task::{Context, Poll, ready};

use eventfull_feed_api::{Input, Next, Position, RunId};

use crate::batch::News;
use crate::carrier::{Broken, Carrier};
use crate::error::Fault;
use crate::receiver::Receiver;

/// The items of some tracks, in the order they are given: over a feed, or from a store in the same program.
pub trait ReadItems {
    /// Why it cannot go on.
    type Error;

    /// The next news; None once every track has ended. Pending wakes the task when there is more.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, Self::Error>>;
}

/// Reads the items of a feed from a carrier.
#[derive(Debug)]
pub struct FeedReader<C> {
    carrier: C,
    receiver: Receiver,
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
        Self { carrier, receiver }
    }

    /// The carrier, for the direction the other way.
    pub fn carrier_mut(&mut self) -> &mut C {
        &mut self.carrier
    }

    /// Goes on over `carrier` with `inputs` ([Receiver::begin_inputs]).
    pub fn resume_inputs(&mut self, carrier: C, inputs: &[Input]) -> Vec<Position> {
        self.carrier = carrier;
        self.receiver.begin_inputs(inputs)
    }

    /// Goes on over `carrier` with the output `run` ([Receiver::begin_output]).
    pub fn resume_output(&mut self, carrier: C, run: RunId) -> Vec<Next> {
        self.carrier = carrier;
        self.receiver.begin_output(run)
    }
}

impl<C: Carrier> ReadItems for FeedReader<C> {
    type Error = ReadError;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, ReadError>> {
        loop {
            if self.receiver.is_finished() {
                return Poll::Ready(Ok(None));
            }
            let frame = ready!(self.carrier.poll_receive(cx)).map_err(ReadError::Broken)?;
            if let Some(news) = self.receiver.take(frame).map_err(ReadError::Fault)? {
                return Poll::Ready(Ok(Some(news)));
            }
        }
    }
}
