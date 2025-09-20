use crate::track::{SharedTrack, TrackId};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Timeline is a collection of tracks, where each track consists of events associated with time ranges.
#[derive(Clone)]
pub struct Timeline {
    local: HashMap<TrackId, SharedTrack>,
    shared: Arc<RwLock<HashMap<TrackId, SharedTrack>>>,
}

pub struct TrackIdsRandomIter {
    not_yielded: Vec<TrackId>,
}

impl Timeline {
    pub fn new() -> Self {
        Timeline { local: Default::default(), shared: Arc::new(Default::default()) }
    }

    pub fn insert_blocking(&mut self, track: SharedTrack) -> Option<TrackId> {
        let wr = self.shared.blocking_write();
        Self::insert_inner(track, wr, &mut self.local)
    }

    pub async fn insert(&mut self, track: SharedTrack) -> Option<TrackId> {
        let wr = self.shared.write().await;
        Self::insert_inner(track, wr, &mut self.local)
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
        let shared = self.shared.blocking_read();
        Self::sync_inner(&mut self.local, shared);
    }

    pub async fn sync(&mut self) {
        let shared = self.shared.read().await;
        Self::sync_inner(&mut self.local, shared);
    }

    fn sync_inner(local: &mut HashMap<TrackId, SharedTrack>, shared: RwLockReadGuard<HashMap<TrackId, SharedTrack>>) {
        local.retain(|local_id, _| shared.contains_key(local_id));
        for (shared_id, track) in shared.iter() {
            if local.contains_key(shared_id) {
                continue;
            }
            local.insert(shared_id.clone(), track.clone());
        }
    }

    pub fn get_by_id(&self, track_id: &TrackId) -> Option<SharedTrack> {
        self.local.get(track_id).cloned()
    }

    pub fn get_by_user_type_id(&self, user_type_id: &'static str) -> Vec<SharedTrack> {
        self.local.values().filter(|t| t.header.user_type_id == Some(user_type_id)).cloned().collect()
    }

    pub fn iter_random(&self) -> TrackIdsRandomIter {
        TrackIdsRandomIter { not_yielded: self.local.keys().cloned().collect() }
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
