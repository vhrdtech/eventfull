//! [Listener]: one client's readings of an endpoint that is listened to.

use std::task::{Context, Poll};

use exact_units::Index;
use exact_units::units::Item;

use crate::listen::ListeningOwned;
use crate::meter::LiveOwned;
use crate::metering::Metering;
use crate::stream::StreamInfoOwned;

/// One listener of an endpoint, from [AudioInputServer::listen](crate::AudioInputServer::listen): dropped, it listens
/// no more, and the last one's stream closes after the linger.
///
/// It reads the newest readings when asked; one that never asks costs the stream nothing.
#[derive(Debug)]
pub struct Listener {
    number: u32,
    info: StreamInfoOwned,
    metering: Metering,
    seen: u64,
}

impl Listener {
    pub(super) fn new(metering: Metering, info: StreamInfoOwned) -> Self {
        let number = metering.join();
        Self { number, info, metering, seen: 0 }
    }

    /// Its number and the stream it joined, as a client is told.
    pub fn listening(&self) -> ListeningOwned {
        ListeningOwned { listener: self.number(), stream: self.info.clone() }
    }

    /// Its number.
    pub const fn number(&self) -> Index<Item, u32> {
        Index::new(self.number)
    }

    /// The stream it joined.
    pub const fn info(&self) -> &StreamInfoOwned {
        &self.info
    }

    /// Its readings as they stand; `None` once no stream was measured.
    pub fn live(&self) -> Option<LiveOwned> {
        self.metering.heard(self.number)
    }

    /// Starts its held peaks and clipped samples anew; nobody else's change.
    pub fn clear(&self) {
        // It is listed until it drops.
        let _listed = self.metering.clear(self.number);
    }

    /// Its readings once they changed since the last call; after the stream ended by itself the last ones, whose
    /// counters name the cause, then `None`.
    pub fn poll_live(&mut self, cx: &mut Context<'_>) -> Poll<Option<LiveOwned>> {
        self.metering.poll_heard(self.number, &mut self.seen, cx)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.metering.leave(self.number);
    }
}
