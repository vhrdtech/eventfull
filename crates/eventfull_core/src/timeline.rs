use crate::track::{SharedTrack, Track, TrackId};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{RwLock, RwLockWriteGuard};
use tracing::error;

const MAX_UN_SYNC_DURATION: Duration = Duration::from_millis(50);

/// Timeline is a collection of tracks, where each track consists of events associated with time ranges.
#[derive(Clone)]
pub struct Timeline {
    tracks: RefCell<HashMap<TrackId, SharedTrack>>,
    shared_tracks: Arc<RwLock<HashMap<TrackId, SharedTrack>>>,
    last_sync: Cell<Option<Instant>>,
}

pub struct TrackIdsRandomIter {
    not_yielded: Vec<TrackId>,
}

impl Timeline {
    pub fn new() -> Self {
        Timeline {
            tracks: Default::default(),
            shared_tracks: Arc::new(Default::default()),
            last_sync: Cell::new(Some(Instant::now())),
        }
    }

    pub fn insert_blocking(&mut self, track: SharedTrack) -> Option<TrackId> {
        let wr = self.shared_tracks.blocking_write();
        Self::insert_inner(track, wr, self.tracks.get_mut())
    }

    pub async fn insert(&mut self, track: SharedTrack) -> Option<TrackId> {
        let wr = self.shared_tracks.write().await;
        Self::insert_inner(track, wr, self.tracks.get_mut())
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

    fn maybe_sync(&self) {
        if let Some(last_sync) = self.last_sync.get() {
            if let Some(dt) = Instant::now().checked_duration_since(last_sync) {
                if dt < MAX_UN_SYNC_DURATION {
                    return;
                }
            }
        }
        if let Ok(mut tracks) = self.tracks.try_borrow_mut() {
            let shared = self.shared_tracks.blocking_read();
            tracks.retain(|local_id, _| shared.contains_key(local_id));
            self.last_sync.replace(Some(Instant::now()));
        }
    }

    pub fn get(&self, track_id: &TrackId) -> Option<Arc<RwLock<Track>>> {
        self.maybe_sync();
        if let Ok(tracks) = self.tracks.try_borrow() {
            tracks.get(track_id).map(|t| t.inner.clone())
        } else {
            error!("internal error: get track returned None because RefCell was borrowed");
            None
        }
    }

    pub fn iter_random(&self) -> TrackIdsRandomIter {
        if let Ok(tracks) = self.tracks.try_borrow() {
            TrackIdsRandomIter { not_yielded: tracks.keys().cloned().collect() }
        } else {
            error!("internal error: iter_random returned an empty iter because RefCell was borrowed");
            TrackIdsRandomIter { not_yielded: vec![] }
        }
    }
}

#[derive(Clone)]
enum BroadcastMessage {
    AddTrack(Arc<RwLock<Track>>),
    AddManyTracks(Vec<Arc<RwLock<Track>>>),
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
