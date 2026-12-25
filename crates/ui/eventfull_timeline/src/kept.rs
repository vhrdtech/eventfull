//! What the painters of a timeline's lanes keep between frames, held by the timeline that draws them: two timelines
//! showing one track in one window share nothing, and it goes with its timeline.

use std::fmt;

use egui::mutex::Mutex;
use egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions};
use eventfull_store::LaneTrack;
use eventfull_view::heatmap::ColourMap;

/// Time axes whose cursor's side is kept at most: a window resized with the cursor near its end leaves one behind for
/// each width.
const SIDES_MAX: usize = 16;

/// A time axis on screen: where it starts and ends, in whole points.
pub(crate) type Along = (i32, i32);

/// What the lanes of one timeline keep between frames: the heat maps' textures and the side of the cursor's values.
///
/// One per timeline, handed to its painters with each [Surface](crate::surface::Surface). A lane drawn once, or alone,
/// takes a new one.
#[derive(Default)]
pub struct Kept(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    /// Each heat-map lane's texture as last uploaded.
    rasters: Vec<(LaneTrack, Raster)>,
    /// The time axes whose cursor's values go before the cursor; on every other they go after it.
    before: Vec<Along>,
    uploads: u64,
}

/// A lane's texture: the layout it shows, by its version, in the colours of `map`.
struct Raster {
    version: u64,
    map: ColourMap,
    texture: TextureHandle,
}

impl Kept {
    /// How many times a heat map's texture was uploaded: a still frame adds none.
    pub fn uploads(&self) -> u64 {
        self.0.lock().uploads
    }

    /// The texture of `track`'s lane at layout `version` in colour map `map`: the one kept, else `image`'s, uploaded.
    pub(crate) fn raster(
        &self,
        ctx: &Context,
        track: LaneTrack,
        (version, map): (u64, ColourMap),
        image: impl FnOnce() -> ColorImage,
    ) -> TextureId {
        let kept = &mut *self.0.lock();
        let at = kept.rasters.iter().position(|(t, _)| *t == track);
        if let Some((_, r)) = at.and_then(|i| kept.rasters.get_mut(i)) {
            if (r.version, r.map) != (version, map) {
                r.texture.set(image(), TextureOptions::NEAREST);
                (r.version, r.map) = (version, map);
                kept.uploads += 1;
            }
            return r.texture.id();
        }
        let texture = ctx.load_texture(format!("eventfull heat map {track:?}"), image(), TextureOptions::NEAREST);
        let id = texture.id();
        kept.rasters.push((track, Raster { version, map, texture }));
        kept.uploads += 1;
        id
    }

    /// Lets go of the textures of tracks `shown` does not hold.
    pub(crate) fn retain(&self, shown: impl Fn(LaneTrack) -> bool) {
        self.0.lock().rasters.retain(|(t, _)| shown(*t));
    }

    /// Lets go of every texture: the next frames upload them again, in the context that draws them.
    pub(crate) fn clear(&self) {
        self.0.lock().rasters.clear();
    }

    /// Which side the cursor's values go on along `axis`, after the cursor or before it: `side` answers it from the one
    /// kept, after at first.
    pub(crate) fn cursor_after(&self, axis: Along, side: impl FnOnce(bool) -> bool) -> bool {
        let before = &mut self.0.lock().before;
        let at = before.iter().position(|a| *a == axis);
        let after = side(at.is_none());
        match at {
            Some(i) if after => {
                before.remove(i);
            }
            None if !after => {
                if before.len() == SIDES_MAX {
                    before.remove(0);
                }
                before.push(axis);
            }
            _ => {}
        }
        after
    }
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kept = self.0.lock();
        f.debug_struct("Kept")
            .field("rasters", &kept.rasters.len())
            .field("uploads", &kept.uploads)
            .finish_non_exhaustive()
    }
}
