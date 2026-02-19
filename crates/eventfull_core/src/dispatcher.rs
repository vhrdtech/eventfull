use crate::track::SharedTrack;
use std::ops::RangeInclusive;
use tokio::sync::mpsc;
use tokio::sync::mpsc::UnboundedReceiver;
use tracing::error;

/// Command channel that can asynchronously submit data to a [SharedTrack].
/// Especially useful, if data source is behind catch_unwind (tokio's RwLock is not UnwindSafe and std RwLock does not support async).
#[derive(Clone)]
pub struct TrackSink {
    tx: mpsc::UnboundedSender<TrackCommand>,
}

pub(crate) enum TrackCommand {
    InsertNowStd {
        t0: std::time::Instant,
        value: Vec<u8>,
        set_flags: u32,
    },
    InsertStd {
        t0: std::time::Instant,
        range: RangeInclusive<std::time::Instant>,
        value: Vec<u8>,
        set_flags: u32,
    },
}

impl TrackSink {
    pub(crate) fn new(tx: mpsc::UnboundedSender<TrackCommand>) -> Self {
        Self { tx }
    }

    pub fn insert_now_std(&mut self, t0: std::time::Instant, value: &[u8], set_flags: u32) {
        let r = self.tx.send(TrackCommand::InsertNowStd { t0, value: value.to_vec(), set_flags });
        if r.is_err() {
            error!("called insert_now_std when Track dispatcher is not running");
        }
    }

    pub fn insert_std(&mut self, t0: std::time::Instant, range: RangeInclusive<std::time::Instant>, value: &[u8], set_flags: u32) {
        let r = self.tx.send(TrackCommand::InsertStd { t0, range, value: value.to_vec(), set_flags });
        if r.is_err() {
            error!("called insert_std when Track dispatcher is not running");
        }
    }
}

pub(crate) async fn dispatcher(mut cmd_rx: UnboundedReceiver<TrackCommand>, mut track: SharedTrack) {
    loop {
        // TODO: try recv_many
        let Some(cmd) = cmd_rx.recv().await else {
            break;
        };
        match cmd {
            TrackCommand::InsertNowStd { t0, value, set_flags } => {
                track.write().await.insert_now_std(t0, value.as_slice(), set_flags);
            }
            TrackCommand::InsertStd { t0, range, value, set_flags } => {
                track.write().await.insert_std(t0, range, value.as_slice(), set_flags);
            }
        }
    }
}
