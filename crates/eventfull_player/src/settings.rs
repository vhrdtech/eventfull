//! The player's limits: how far each reader decodes ahead, when the fast video or only keyframes show, how large a
//! reverse group is, how long a scrub settles, how sound plays faster at its own pitch.

/// Full-size pictures the picture reader decodes ahead of the playhead.
pub const PICTURES_AHEAD: usize = 8;
/// Milliseconds of sound the sound reader decodes ahead of the device.
pub const SOUND_AHEAD_MS: u32 = 500;
/// Samples the sound reader reads in one call.
pub const SOUND_CHUNK_SAMPLES: usize = 1024;
/// Speeds above this many times real time show every frame of the fast video where it covers the playhead, else the
/// source's keyframes only.
pub const FAST_ABOVE: u8 = 2;
/// Frames a reverse group holds at least, where the index does not say which frames are keyframes.
pub const REVERSE_GROUP_FRAMES_MIN: u64 = 15;
/// Frames a reverse group holds at most: the decoded pictures of one group are kept to be shown backwards.
pub const REVERSE_GROUP_FRAMES_MAX: u64 = 300;
/// Frames the index is walked back or on to find a keyframe.
pub const KEYFRAME_SEARCH_FRAMES_MAX: u64 = 1200;
/// Thumbnails kept for the picture lane.
pub const THUMBS_KEPT_MAX: usize = 512;
/// Thumbnail requests waiting; the oldest drop first.
pub const THUMB_REQUESTS_MAX: usize = 64;
/// Milliseconds the playhead stays where a scrub put it before the exact frame decodes: a drag shows only previews,
/// and the frame where it stops decodes once.
pub const SCRUB_SETTLE_MS: u32 = 120;

/// Milliseconds of a frame of the sound played faster than real time (TL-154).
///
/// One frame of the source is taken each `times` half frames and laid half over the next. Longer frames carry pitch
/// better and blur quick sounds more.
pub const STRETCH_FRAME_MS: u32 = 40;
/// Milliseconds a frame of the sound played faster may move either way to match the frame before it in phase.
pub const STRETCH_SEEK_MS: u32 = 10;

/// The player's limits, each defaulting to its constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerSettings {
    /// [PICTURES_AHEAD].
    pub pictures_ahead: usize,
    /// [SOUND_AHEAD_MS].
    pub sound_ahead_ms: u32,
    /// [SOUND_CHUNK_SAMPLES].
    pub sound_chunk_samples: usize,
    /// [FAST_ABOVE].
    pub fast_above: u8,
    /// [REVERSE_GROUP_FRAMES_MIN].
    pub reverse_group_frames_min: u64,
    /// [REVERSE_GROUP_FRAMES_MAX].
    pub reverse_group_frames_max: u64,
    /// [KEYFRAME_SEARCH_FRAMES_MAX].
    pub keyframe_search_frames_max: u64,
    /// [THUMBS_KEPT_MAX].
    pub thumbs_kept_max: usize,
    /// [THUMB_REQUESTS_MAX].
    pub thumb_requests_max: usize,
    /// [SCRUB_SETTLE_MS].
    pub scrub_settle_ms: u32,
    /// [STRETCH_FRAME_MS].
    pub stretch_frame_ms: u32,
    /// [STRETCH_SEEK_MS].
    pub stretch_seek_ms: u32,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            pictures_ahead: PICTURES_AHEAD,
            sound_ahead_ms: SOUND_AHEAD_MS,
            sound_chunk_samples: SOUND_CHUNK_SAMPLES,
            fast_above: FAST_ABOVE,
            reverse_group_frames_min: REVERSE_GROUP_FRAMES_MIN,
            reverse_group_frames_max: REVERSE_GROUP_FRAMES_MAX,
            keyframe_search_frames_max: KEYFRAME_SEARCH_FRAMES_MAX,
            thumbs_kept_max: THUMBS_KEPT_MAX,
            thumb_requests_max: THUMB_REQUESTS_MAX,
            scrub_settle_ms: SCRUB_SETTLE_MS,
            stretch_frame_ms: STRETCH_FRAME_MS,
            stretch_seek_ms: STRETCH_SEEK_MS,
        }
    }
}
