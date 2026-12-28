//! The player's limits: how far each reader decodes ahead, when the fast video or only keyframes show, how large a
//! reverse group is, how long a scrub settles, how sound plays faster at its own pitch.

use exact_units::Millis;

/// Full-size pictures the picture reader decodes ahead of the playhead.
pub const PICTURES_AHEAD: usize = 8;
/// The sound the sound reader decodes ahead of the device.
pub const SOUND_AHEAD: Millis<u32> = Millis::new(500);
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
/// How long the playhead stays where a scrub put it before the exact frame decodes: a drag shows only previews,
/// and the frame where it stops decodes once.
pub const SCRUB_SETTLE: Millis<u32> = Millis::new(120);

/// The length of a frame of the sound played faster than real time (TL-154).
///
/// One frame of the source is taken each `times` half frames and laid half over the next. Longer frames carry pitch
/// better and blur quick sounds more.
pub const STRETCH_FRAME: Millis<u32> = Millis::new(40);
/// How far a frame of the sound played faster may move either way to match the frame before it in phase.
pub const STRETCH_SEEK: Millis<u32> = Millis::new(10);

/// How long the sound takes to die away where play waits at a live extent's end, and to come back once the end moved.
///
/// Short enough to pass unheard, long enough for the edge of the sound not to click.
pub const HOLE_FADE: Millis<u32> = Millis::new(5);

/// How long the new sound takes to take over from the old one when the sound is renewed while it plays
/// ([Player::renew_sound](crate::Player::renew_sound)).
///
/// Short enough to be heard at once, long enough for a change of the level not to click.
pub const RENEW_FADE: Millis<u32> = Millis::new(10);

/// How much must be ahead of the playhead before play that ran dry at a live extent's end goes on: none, it goes on with
/// whatever comes. A stream that comes in bursts takes about a burst, a few seconds.
pub const LIVE_REFILL: Millis<u32> = Millis::new(0);

/// How far past the first tick held play goes on once the oldest part was dropped under the playhead, at most half of what is
/// held: at the very first tick the next drop would overtake it at once.
pub const FRONT_MARGIN: Millis<u32> = Millis::new(10_000);

/// How long after a try to open a lost sound device the next one comes ([Player::reopen_with](crate::Player::reopen_with)).
pub const DEVICE_RETRY: Millis<u32> = Millis::new(1_000);

/// How long play waits for a silent sound device before it goes on by the wall clock, where the device may be opened again.
///
/// A removed output stops first and says so seconds later. It is longer than the periods sound servers ask for.
pub const DEVICE_STALL: Millis<u32> = Millis::new(200);

/// The player's limits, each defaulting to its constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerSettings {
    /// [PICTURES_AHEAD].
    pub pictures_ahead: usize,
    /// [SOUND_AHEAD].
    pub sound_ahead: Millis<u32>,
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
    /// [SCRUB_SETTLE].
    pub scrub_settle: Millis<u32>,
    /// [STRETCH_FRAME].
    pub stretch_frame: Millis<u32>,
    /// [STRETCH_SEEK].
    pub stretch_seek: Millis<u32>,
    /// [HOLE_FADE]; 0 for the bare sound.
    pub hole_fade: Millis<u32>,
    /// [RENEW_FADE]; 0 for a hard cut.
    pub renew_fade: Millis<u32>,
    /// [LIVE_REFILL]; past 0 play over a live extent starts once its picture and its sound are both decoded, and one that
    /// ran dry waits for so much ([Player::waiting](crate::Player::waiting)).
    pub live_refill: Millis<u32>,
    /// [FRONT_MARGIN].
    pub front_margin: Millis<u32>,
    /// [DEVICE_RETRY].
    pub device_retry: Millis<u32>,
    /// [DEVICE_STALL].
    pub device_stall: Millis<u32>,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        Self {
            pictures_ahead: PICTURES_AHEAD,
            sound_ahead: SOUND_AHEAD,
            sound_chunk_samples: SOUND_CHUNK_SAMPLES,
            fast_above: FAST_ABOVE,
            reverse_group_frames_min: REVERSE_GROUP_FRAMES_MIN,
            reverse_group_frames_max: REVERSE_GROUP_FRAMES_MAX,
            keyframe_search_frames_max: KEYFRAME_SEARCH_FRAMES_MAX,
            thumbs_kept_max: THUMBS_KEPT_MAX,
            thumb_requests_max: THUMB_REQUESTS_MAX,
            scrub_settle: SCRUB_SETTLE,
            stretch_frame: STRETCH_FRAME,
            stretch_seek: STRETCH_SEEK,
            hole_fade: HOLE_FADE,
            renew_fade: RENEW_FADE,
            live_refill: LIVE_REFILL,
            front_margin: FRONT_MARGIN,
            device_retry: DEVICE_RETRY,
            device_stall: DEVICE_STALL,
        }
    }
}
