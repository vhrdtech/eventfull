//! The player as a [FrameSource]: the frame view's picture from the picture queue, the picture lane's thumbnails
//! from the thumbnail reader.

use std::sync::Arc;

use eventfull_picture::{FrameIndex, Picture};
use eventfull_time::ClockKey;
use eventfull_view::frames::{FrameSource, FullPicture, PictureSize};

use crate::readers::thumb_shape;
use crate::settings::PlayerSettings;
use crate::shared::Shared;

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

    fn index(&self) -> &dyn FrameIndex {
        &*self.index
    }

    fn size(&self) -> [u32; 2] {
        self.size
    }

    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>> {
        match size {
            PictureSize::Full => self.full_picture(ordinal).map(|f| f.picture),
            PictureSize::Thumb { height_px } => self.thumb(ordinal, height_px),
        }
    }

    /// The frame on screen or decoded ahead that stands for `ordinal`, the video's own frame before a stand-in; of
    /// stand-ins the one that starts last, the nearest to the frame, the one on screen where two start together.
    fn full_picture(&self, ordinal: u64) -> Option<FullPicture> {
        let p = self.shared.pictures();
        let held = p.on_screen.iter().chain(p.queue.iter()).filter(|f| f.stands_for(ordinal));
        let mut stand_in: Option<&crate::OnScreen> = None;
        for f in held {
            if !f.stand_in {
                return Some(FullPicture { picture: Arc::clone(&f.picture), stand_in: false });
            }
            if stand_in.is_none_or(|s| f.start > s.start) {
                stand_in = Some(f);
            }
        }
        stand_in.map(|f| FullPicture { picture: Arc::clone(&f.picture), stand_in: true })
    }
}
