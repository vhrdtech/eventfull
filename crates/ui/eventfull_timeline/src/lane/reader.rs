//! The one reader the small lanes of a window share (TL-377).

use std::sync::Arc;

use egui::Context;
use eventfull_store::Store;
use eventfull_time::{Clock, Tick};
use eventfull_view::decode::Decoders;

/// What the [small lanes](crate::small) of a window read one store through: one subscription, one list of tracks, and each
/// run opened once however many lanes read it.
///
/// The host keeps one per store and calls [Self::follow] once a frame, before the first lane.
pub struct LaneReader {
    store: Arc<Store>,
    clock: Clock,
    decoders: Arc<Decoders>,
    now: Option<Tick>,
}

impl LaneReader {
    /// A reader of `store` whose lanes count the ticks of `clock`.
    pub fn new(store: Arc<Store>, clock: Clock) -> Self {
        Self { store, clock, decoders: Arc::default(), now: None }
    }

    /// Decodes the items of the lanes with `decoders` from the next frame on.
    pub fn set_decoders(&mut self, decoders: Arc<Decoders>) {
        self.decoders = decoders;
    }

    /// Takes in what the store changed since the last frame, for a frame drawn in `ctx` at `now`. A later change asks `ctx`
    /// for a repaint.
    pub fn follow(&mut self, _ctx: &Context, now: Tick) {
        // TODO(TL-377): the subscription, the list of tracks and the opened runs
        self.now = Some(now);
    }

    /// The store it reads.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// The clock its lanes count.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// What decodes the items of its lanes.
    pub fn decoders(&self) -> &Arc<Decoders> {
        &self.decoders
    }

    /// The time of the frame it last followed the store for; none before the first.
    pub fn now(&self) -> Option<Tick> {
        self.now
    }
}
