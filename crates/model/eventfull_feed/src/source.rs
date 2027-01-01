//! What a feed is sent from.

use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed_api::{EndOwned, Gap, Late, Limits, Mark, Next, WantedOwned};
use eventfull_time::Tick;
use ww_tape::{ItemNum, TrackNum};

/// Where a feed starts or goes on.
#[derive(Debug, Clone)]
pub struct Begin {
    /// Where each track goes on. A track not named starts at its first item.
    pub go_on: Vec<Next>,
    /// The most the other side takes.
    ///
    /// Its `tracks` are those an output may define. The source keeps them: a sender cannot tell an output from inputs,
    /// which the attach named.
    pub limits: Limits,
    /// How long a live item may wait for others before it is supplied.
    pub delay_max: Duration,
    /// The signals the other side takes of some banks; a bank not named goes whole. One that the source cannot pick is an
    /// error of [begin](Source::begin).
    pub wanted: Vec<WantedOwned>,
}

/// Definitions and blocks to send, of a store or of a program that makes them.
///
/// The source keeps the promises of the feed: a definition before what needs it, each track's items in order without a
/// hole that no [Gap] names, a live item supplied at the latest `delay_max` after it came.
///
/// A clock or a map may come between the blocks of a live feed. A map between the same two clocks as one before replaces
/// it, as often as it grows.
pub trait Source {
    /// Why it cannot go on.
    type Error;

    /// Starts anew: the definitions again, then each track from its position. What was supplied before is void.
    fn begin(&mut self, begin: &Begin) -> Result<(), Self::Error>;

    /// The next thing to send; None once every track has ended. Pending wakes the task when there is more, except for
    /// what only waits for [wake_at](Self::wake_at).
    ///
    /// `now` is the time since any fixed moment, the same one at every call.
    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, Self::Error>>;

    /// When to poll again though no task is woken: a live item has then waited long enough.
    fn wake_at(&self) -> Option<Duration>;

    /// The other side has all of a track before `next`, a bank by its tick where that says one: none of it is asked for again.
    fn taken(&mut self, next: Next);
}

/// One thing to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Supply {
    /// A definition: one of ww_tape's `Describe` records.
    Define(Arc<[u8]>),
    /// A block.
    Block(SupplyBlock),
    /// Items that do not come.
    Gap(Gap),
    /// A track is complete up to a time.
    Mark(Mark),
    /// Items came too late for a track.
    Late(Late),
    /// A track has ended.
    End(EndOwned),
}

/// A block to send: an events, a series or a levels chunk, numbered as the feed numbers its track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupplyBlock {
    /// The track.
    pub track: TrackNum,
    /// Its first item.
    pub first_item: ItemNum,
    /// The item after its last one.
    pub next_item: ItemNum,
    /// Of a bank, the tick where it ends; None for any other track.
    pub known_to: Option<Tick>,
    /// The block.
    pub bytes: Arc<[u8]>,
}
