use crate::track::{Track, TrackId};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Timeline is a collection of tracks, where each track represents a time series of events.
#[derive(Clone)]
pub struct Timeline {
    stable_order: Vec<TrackId>,
    tracks: HashMap<TrackId, Arc<RwLock<Track>>>,
}

impl Timeline {
    pub fn new() -> Self {
        Timeline {
            stable_order: vec![],
            tracks: Default::default(),
        }
    }

    pub fn push_track(&mut self, track: Track) {
        self.stable_order.push(track.id.clone());
        self.tracks
            .insert(track.id.clone(), Arc::new(RwLock::new(track)));
    }

    pub fn get(&self, track_id: TrackId) -> Option<Arc<RwLock<Track>>> {
        self.tracks.get(&track_id).map(|t| t.clone())
    }

    pub fn tracks(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.stable_order.iter().cloned()
    }
}
