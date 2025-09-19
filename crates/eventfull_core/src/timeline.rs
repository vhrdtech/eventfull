use crate::track::{SharedTrack, Track, TrackId};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{RwLock, RwLockWriteGuard};

/// Timeline is a collection of tracks, where each track consists of events associated with time ranges.
#[derive(Clone)]
pub struct Timeline {
    tracks: HashMap<TrackId, SharedTrack>,
    shared_tracks: Arc<RwLock<HashMap<TrackId, SharedTrack>>>,
}

pub struct TrackIdsRandomIter {
    not_yielded: Vec<TrackId>,
}

impl Timeline {
    pub fn new() -> Self {
        Timeline {
            tracks: Default::default(),
            shared_tracks: Arc::new(Default::default()),
        }
    }

    pub fn insert_blocking(&mut self, track: SharedTrack) -> Option<TrackId> {
        let wr = self.shared_tracks.blocking_write();
        Self::insert_inner(track, wr, &mut self.tracks)
    }

    pub async fn insert(&mut self, track: SharedTrack) -> Option<TrackId> {
        let wr = self.shared_tracks.write().await;
        Self::insert_inner(track, wr, &mut self.tracks)
    }

    fn insert_inner(
        track: SharedTrack,
        mut wr: RwLockWriteGuard<HashMap<TrackId, SharedTrack>>,
        tracks: &mut HashMap<TrackId, SharedTrack>,
    ) -> Option<TrackId> {
        let (unique_id, was_non_unique) = if wr.contains_key(&track.header.id) {
            (Self::next_unique_id(&track.header.id, &wr), true)
        } else {
            (track.header.id.clone(), false)
        };
        wr.insert(unique_id.clone(), track.clone());
        drop(wr);

        if was_non_unique {
            tracks.insert(unique_id.clone(), track);
            Some(unique_id)
        } else {
            tracks.insert(unique_id, track);
            None
        }
    }

    fn next_unique_id(non_unique: &TrackId, wr: &RwLockWriteGuard<HashMap<TrackId, SharedTrack>>) -> TrackId {
        let mut idx = 0;
        loop {
            let id = TrackId(format!("{}_{idx}", non_unique.0));
            if wr.contains_key(&id) {
                idx += 1;
                continue;
            } else {
                return id;
            }
        }
    }

    pub fn sync_blocking(&mut self) {
        let shared = self.shared_tracks.blocking_read();
        self.tracks.retain(|local_id, _| shared.contains_key(local_id));
    }

    pub async fn sync(&mut self) {
        let shared = self.shared_tracks.read().await;
        self.tracks.retain(|local_id, _| shared.contains_key(local_id));
    }

    pub fn get_by_id(&self, track_id: &TrackId) -> Option<Arc<RwLock<Track>>> {
        self.tracks.get(track_id).map(|t| t.inner.clone())
    }

    pub fn iter_random(&self) -> TrackIdsRandomIter {
        TrackIdsRandomIter { not_yielded: self.tracks.keys().cloned().collect() }
    }
}

impl Iterator for TrackIdsRandomIter {
    type Item = TrackId;

    fn next(&mut self) -> Option<Self::Item> {
        if self.not_yielded.is_empty() {
            return None;
        }
        let random_idx = rand::random_range(0..self.not_yielded.len());
        Some(self.not_yielded.remove(random_idx))
    }
}
