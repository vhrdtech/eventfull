//! Picture lanes in the widget (TL-38): the host hands a frame source per track, and that track's lane shows its
//! frames as tiles.
//!
//! The draw list's layout finds the frames' clock and its route to the view's clock ([Pictured]); the lane is tiled
//! from them each frame it is drawn. A frame source answers from memory and the host repaints when a picture is
//! decoded, so the next frame shows it, though the list is laid out again only when its request or the store changes.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_store::LaneTrack;
use eventfull_time::{Clock, ClockKey, ClockMap, Tick};
use eventfull_view::frames::{FrameSource, PictureLane, PictureLaneInput};
use eventfull_view::{LaneMap, Orientation, TimeAxis};

use crate::lane::reads::LaneError;

/// What the list's layout found for a picture lane: the frames' clock and its route to the axis' clock.
#[derive(Debug, Clone)]
pub(crate) struct Pictured {
    /// The clock the track's items count, which the frames must count too.
    pub clock: Clock,
    /// Its route to the view's clock, for a lane of the view's group on another clock.
    pub map: Option<Arc<ClockMap>>,
    /// The clock of the lane's group when it is laid out on that clock's own axis (TL-23); None on the view's axis.
    pub own: Option<ClockKey>,
}

/// The frame sources the host handed, by track, and their lanes as last tiled.
#[derive(Default)]
pub(crate) struct Pictures {
    sources: BTreeMap<LaneTrack, Arc<dyn FrameSource>>,
    /// Each lane as last tiled, and why it could not be when it could not.
    lanes: BTreeMap<LaneTrack, (PictureLane, Option<LaneError>)>,
    /// Each clip's pictures as last tiled (TL-163).
    pub(crate) clips: super::clips::ClipPictures,
}

impl core::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Pictures")
            .field("sources", &self.sources.keys().collect::<Vec<_>>())
            .field("lanes", &self.lanes.len())
            .field("clips", &self.clips)
            .finish()
    }
}

/// What a frame tiles its picture lanes with.
pub(crate) struct Tiling<'a> {
    /// The view's clock, the axis' clock of its own group.
    pub view: &'a Clock,
    /// Which way time runs.
    pub orientation: Orientation,
    /// Pixels a point, for the thumbnails' size.
    pub pixels_per_point: f32,
    /// The cursor on the view's clock.
    pub cursor: Option<Tick>,
}

impl Pictures {
    /// Shows `track`'s lane as the frames of `source`, or as its kind draws it when None.
    pub(crate) fn set(&mut self, track: LaneTrack, source: Option<Arc<dyn FrameSource>>) {
        if let Some(s) = source {
            self.sources.insert(track, s);
        } else {
            self.sources.remove(&track);
            self.lanes.remove(&track);
        }
    }

    /// The frames the host handed for `track`.
    pub(crate) fn source(&self, track: LaneTrack) -> Option<&Arc<dyn FrameSource>> {
        self.sources.get(&track)
    }

    /// The tracks the host handed frames for, sorted.
    pub(crate) fn framed(&self) -> impl Iterator<Item = LaneTrack> + '_ {
        self.sources.keys().copied()
    }

    /// Whether the host handed frames for `track`.
    pub(crate) fn has(&self, track: LaneTrack) -> bool {
        self.sources.contains_key(&track)
    }

    /// `track`'s lane as last tiled, or why it could not be; None before its first tiling or without frames.
    pub(crate) fn lane(&self, track: LaneTrack) -> Option<Result<&PictureLane, &LaneError>> {
        let (lane, failed) = self.lanes.get(&track).filter(|_| self.has(track))?;
        Some(failed.as_ref().map_or(Ok(lane), Err))
    }

    /// Tiles `track`'s lane, `thick` points across, along `axis` from what the list's layout found: the view's axis, or the
    /// own axis of its group's clock. Nothing without frames.
    pub(crate) fn tile(&mut self, track: LaneTrack, found: &Pictured, (axis, thick): (&TimeAxis, f32), at: &Tiling<'_>) {
        let Some(source) = self.sources.get(&track) else { return };
        let (lane, failed) = self.lanes.entry(track).or_default();
        let input = PictureLaneInput {
            clock: &found.clock,
            map: found.map.as_deref().map(|m| LaneMap { map: m, axis_clock: at.view }),
            axis,
            orientation: at.orientation,
            thickness: thick,
            pixels_per_point: at.pixels_per_point,
            cursor: at.cursor.filter(|_| found.own.is_none()),
        };
        *failed = lane.layout(source.as_ref(), &input).err().map(LaneError::Frames);
    }
}
