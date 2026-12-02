//! The player as a [FrameSource]: the frame view's picture from the picture queue, the picture lane's thumbnails
//! from the thumbnail reader.

use std::sync::Arc;

use eventfull_picture::{FrameRef, Picture};
use eventfull_time::{ClockKey, Tick};
use eventfull_view::frames::{FrameSource, PictureSize};

use crate::readers::thumb_shape;
use crate::settings::PlayerSettings;
use crate::shared::Shared;
use eventfull_picture::FrameIndex;

/// A player's frames for the frame view and the picture lane; clones share the player's queues.
///
/// A full-size picture is the frame on screen or one decoded ahead, or a picture of the fast video that stands for the
/// frame; a thumbnail not decoded yet is asked of the thumbnail reader, the newest ask first, and the host repaints
/// when it arrives.
#[derive(Clone)]
pub struct PlayerFrames {
    shared: Arc<Shared>,
    index: Arc<dyn FrameIndex>,
    clock: ClockKey,
    size: [u32; 2],
    requests_max: usize,
}

impl PlayerFrames {
    pub(crate) fn new(shared: Arc<Shared>, index: Arc<dyn FrameIndex>, clock: ClockKey, size: [u32; 2], settings: PlayerSettings) -> Self {
        Self {
            shared,
            index,
            clock,
            size,
            requests_max: settings.thumb_requests_max,
        }
    }

    fn thumb(&self, ordinal: u64, height_px: u32) -> Option<Arc<Picture>> {
        let eventfull_picture::FrameShape::Scaled { height, .. } = thumb_shape(self.size, height_px) else {
            return None;
        };
        let key = (ordinal, height.get());
        let mut t = self.shared.thumbs();
        if let Some(p) = t.kept.get(&key) {
            return Some(Arc::clone(p));
        }
        if t.requests.front() != Some(&key) {
            t.requests.retain(|r| *r != key);
            t.requests.push_front(key);
            t.requests.truncate(self.requests_max);
        }
        drop(t);
        self.shared.thumb_asked.notify_all();
        None
    }
}

impl FrameSource for PlayerFrames {
    fn clock(&self) -> ClockKey {
        self.clock
    }

    fn len(&self) -> u64 {
        self.index.len()
    }

    fn frame(&self, ordinal: u64) -> Option<FrameRef> {
        self.index.frame(ordinal)
    }

    fn ordinal_at(&self, t: Tick) -> Option<u64> {
        self.index.ordinal_at(t)
    }

    fn size(&self) -> [u32; 2] {
        self.size
    }

    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>> {
        match size {
            PictureSize::Full => {
                let p = self.shared.pictures();
                let on_screen = p.on_screen.iter().chain(p.queue.iter());
                on_screen.filter(|f| f.stands_for(ordinal)).map(|f| Arc::clone(&f.picture)).next()
            }
            PictureSize::Thumb { height_px } => self.thumb(ordinal, height_px),
        }
    }
}
