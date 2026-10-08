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

impl Default for Timeline {
    fn default() -> Self {
        Self::new()
    }
}

impl Timeline {
    pub fn new() -> Self {
        Timeline { local: Default::default(), shared: Arc::new(Default::default()) }
    }

    /// Inserts a new Track into this Timeline (blocking).
    /// Returns None if Track ID was unique, and Some(id_with_unique_suffix) otherwise.
    pub fn insert_blocking(&mut self, track: SharedTrack) -> Option<TrackId> {
        let mut wr = self.shared.blocking_write();
        Self::insert_inner(track, &mut wr, &mut self.local)
    }

    /// Inserts a new Track into this Timeline.
    /// Returns None if Track ID was unique, and Some(id_with_unique_suffix) otherwise.
    pub async fn insert(&mut self, track: SharedTrack) -> Option<TrackId> {
        let mut wr = self.shared.write().await;
        Self::insert_inner(track, &mut wr, &mut self.local)
    }

    /// Inserts multiple Track's into this Timeline (blocking).
    pub fn insert_many_blocking(&mut self, tracks: Vec<SharedTrack>) {
        let mut wr = self.shared.blocking_write();
        for track in tracks {
            Self::insert_inner(track, &mut wr, &mut self.local);
        }
    }

    /// Inserts multiple Track's into this Timeline.
    pub async fn insert_many(&mut self, tracks: Vec<SharedTrack>) {
        let mut wr = self.shared.write().await;
        for track in tracks {
            Self::insert_inner(track, &mut wr, &mut self.local);
        }
    }

    /// Gets new tracks from other copies of this Timeline onto this one.
    /// See also [sync](Self::sync).
    pub fn sync_blocking(&mut self) {
        let shared = self.shared.blocking_read();
        Self::sync_inner(&mut self.local, shared);
    }

    /// Gets new tracks from other copies of this Timeline onto this one.
    /// See also [sync_blocking](Self::sync_blocking).
    pub async fn sync(&mut self) {
        let shared = self.shared.read().await;
        Self::sync_inner(&mut self.local, shared);
    }

    /// Returns a Track with the given id.
    pub fn get_by_id(&self, track_id: &TrackId) -> Option<SharedTrack> {
        self.local.get(track_id).cloned()
    }

    /// Returns a Track with the given user type id.
    pub fn get_by_user_type_id(&self, user_type_id: &'static str) -> Vec<SharedTrack> {
        self.local.values().filter(|t| t.header.user_type_id == Some(user_type_id)).cloned().collect()
    }

    /// Returns an iterator over all Tracks on this Timeline, yielding in random order.
    /// Note that [sync](Self::sync) might need to be called prior to this method to synchronise with other Timeline copies.
    pub fn iter_random(&self) -> TrackIdsRandomIter {
        TrackIdsRandomIter { not_yielded: self.local.keys().cloned().collect() }
    }

    fn insert_inner(
        track: SharedTrack,
        wr: &mut RwLockWriteGuard<HashMap<TrackId, SharedTrack>>,
        tracks: &mut HashMap<TrackId, SharedTrack>,
    ) -> Option<TrackId> {
        let (unique_id, was_non_unique) = if wr.contains_key(&track.header.id) {
            (Self::next_unique_id(&track.header.id, wr), true)
        } else {
            (track.header.id.clone(), false)
        };
        wr.insert(unique_id.clone(), track.clone());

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

    fn sync_inner(local: &mut HashMap<TrackId, SharedTrack>, shared: RwLockReadGuard<HashMap<TrackId, SharedTrack>>) {
        local.retain(|local_id, _| shared.contains_key(local_id));
        for (shared_id, track) in shared.iter() {
            if local.contains_key(shared_id) {
                continue;
            }
            local.insert(shared_id.clone(), track.clone());
        }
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
