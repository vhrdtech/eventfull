use crate::track::{Track, TrackId};
use postage::broadcast;
use postage::prelude::{Sink, Stream};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{error, trace, Event};

/// Timeline is a collection of tracks, where each track represents a time series of events.
#[derive(Clone)]
pub struct Timeline {
    stable_order: Vec<TrackId>,
    tracks: HashMap<TrackId, Arc<RwLock<Track>>>,

    broadcast_tx: broadcast::Sender<BroadcastMessage>,
    broadcast_rx: broadcast::Receiver<BroadcastMessage>,
}

impl Timeline {
    pub fn new() -> Self {
        let (broadcast_tx, broadcast_rx) = broadcast::channel(64);
        Timeline {
            stable_order: vec![],
            tracks: Default::default(),
            broadcast_tx,
            broadcast_rx,
        }
    }

    pub fn push_track(&mut self, track: Track) {
        self.stable_order.push(track.id.clone());
        let id = track.id.clone();
        let track = Arc::new(RwLock::new(track));
        self.tracks.insert(id.clone(), track.clone());
        if self
            .broadcast_tx
            .blocking_send(BroadcastMessage::AddTrack(id.clone(), track))
            .is_err()
        {
            error!("push_track: broadcast channel fail");
        }
    }

    pub fn get(&self, track_id: TrackId) -> Option<Arc<RwLock<Track>>> {
        self.tracks.get(&track_id).map(|t| t.clone())
    }

    pub fn tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.stable_order.iter().cloned()
    }

    pub fn process_events(&mut self) {
        while let Ok(msg) = self.broadcast_rx.try_recv() {
            match msg {
                BroadcastMessage::AddTrack(track_id, track) => {
                    if !self.tracks.contains_key(&track_id) {
                        trace!("track added: {:?}", track_id);
                        self.stable_order.push(track_id.clone());
                        self.tracks.insert(track_id, track);
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
enum BroadcastMessage {
    AddTrack(TrackId, Arc<RwLock<Track>>),
}
