use crate::track::{SharedTrack, Track, TrackId};
use postage::broadcast;
use postage::prelude::{Sink, Stream};
use postage::sink::TrySendError;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{trace, warn};

/// Timeline is a collection of tracks, where each track represents a time series of events.
#[derive(Clone)]
pub struct Timeline {
    stable_order: Vec<TrackId>,
    tracks: HashMap<TrackId, Arc<RwLock<Track>>>,

    broadcast_tx: broadcast::Sender<BroadcastMessage>,
    broadcast_rx: broadcast::Receiver<BroadcastMessage>,
}

pub struct TrackIdsRandomIter {
    not_yielded: Vec<TrackId>,
}

impl Timeline {
    pub fn new() -> Self {
        let (broadcast_tx, broadcast_rx) = broadcast::channel(128);
        Timeline {
            stable_order: vec![],
            tracks: Default::default(),
            broadcast_tx,
            broadcast_rx,
        }
    }

    pub fn try_push_track(&mut self, track: SharedTrack) -> Result<(), TrySendError<()>> {
        self.broadcast_tx.try_send(BroadcastMessage::AddTrack(track.clone())).map_err(|e| match e {
            TrySendError::Pending(_) => TrySendError::Pending(()),
            TrySendError::Rejected(_) => TrySendError::Rejected(()),
        })?;

        self.add_track(track);
        Ok(())
    }

    pub fn try_broadcast_track(&mut self, track: SharedTrack) -> Result<(), TrySendError<()>> {
        self.broadcast_tx.try_send(BroadcastMessage::AddTrack(track)).map_err(|e| match e {
            TrySendError::Pending(_) => TrySendError::Pending(()),
            TrySendError::Rejected(_) => TrySendError::Rejected(()),
        })?;

        Ok(())
    }

    pub fn try_push_tracks(&mut self, tracks: Vec<SharedTrack>) -> Result<(), TrySendError<()>> {
        if tracks.is_empty() {
            return Ok(());
        }
        self.broadcast_tx.try_send(BroadcastMessage::AddManyTracks(tracks.clone())).map_err(|e| match e {
            TrySendError::Pending(_) => TrySendError::Pending(()),
            TrySendError::Rejected(_) => TrySendError::Rejected(()),
        })?;

        for track in tracks.into_iter() {
            self.add_track(track);
        }
        Ok(())
    }

    pub fn try_broadcast_tracks(&mut self, tracks: Vec<SharedTrack>) -> Result<(), TrySendError<()>> {
        if tracks.is_empty() {
            return Ok(());
        }
        self.broadcast_tx.try_send(BroadcastMessage::AddManyTracks(tracks)).map_err(|e| match e {
            TrySendError::Pending(_) => TrySendError::Pending(()),
            TrySendError::Rejected(_) => TrySendError::Rejected(()),
        })?;

        Ok(())
    }

    pub fn get(&self, track_id: &TrackId) -> Option<Arc<RwLock<Track>>> {
        self.tracks.get(track_id).map(|t| t.clone())
    }

    pub fn track_ids_iter_stable(&self) -> impl Iterator<Item = &TrackId> + '_ {
        self.stable_order.iter()
    }

    pub fn track_ids_iter_random(&self) -> TrackIdsRandomIter {
        TrackIdsRandomIter { not_yielded: self.stable_order.clone() }
    }

    pub fn process_events(&mut self) {
        while let Ok(msg) = self.broadcast_rx.try_recv() {
            match msg {
                BroadcastMessage::AddTrack(track) => {
                    self.add_track(track);
                }
                BroadcastMessage::AddManyTracks(tracks) => {
                    for track in tracks.into_iter() {
                        self.add_track(track);
                    }
                }
            }
        }
    }

    fn add_track(&mut self, track: Arc<RwLock<Track>>) {
        let track_id = track.blocking_read().id.clone();
        if !self.tracks.contains_key(&track_id) {
            trace!("track added: {:?}", track_id);
            self.stable_order.push(track_id.clone());
            self.tracks.insert(track_id, track);
        } else {
            warn!("Track is being replaced: {track_id:?}");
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
        let random_idx = rand::random_range(0..=self.not_yielded.len());
        Some(self.not_yielded.remove(random_idx))
    }
}
