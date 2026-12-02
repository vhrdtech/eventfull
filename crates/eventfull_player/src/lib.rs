//! A media player for eventfull, generic over [VideoRead](eventfull_picture::VideoRead) and
//! [SoundRead](eventfull_sound::SoundRead): decode ahead on threads, the sound device as the clock, seek, scrub, the
//! J / K / L speeds and reverse.
//!
//! - Readers on their own threads, no async runtime: the picture reader keeps a bounded queue of full-size frames
//!   ahead of the playhead ([PlayerSettings::pictures_ahead]), the sound reader keeps about half a second of sound in
//!   the device's [SoundFeed] ([PlayerSettings::sound_ahead_ms]), the thumbnail reader decodes the picture lane's
//!   tiles while the picture reader is not short of frames.
//! - The clock: while sound plays, the samples the [AudioOut] device took from the feed minus its latency, the
//!   sample heard by now; without sound (none, muted, a failed device, a speed other than forward at 1) the wall
//!   clock times the speed.
//! - [Player::seek] and [Player::scrub] start a new generation: both queues empty and the readers drop what they
//!   were decoding. A seek shows the frame at its tick exactly; a scrub while paused shows the keyframe before it
//!   first, the latest scrub winning.
//! - Speeds are `eventfull_view`'s J / K / L ladder: above 1 the sound is muted. Past [PlayerSettings::fast_above]
//!   every frame of the [FastVideo] shows where it covers the playhead, a proxy at a low rate on its own reader
//!   thread, so fast play moves on evenly; elsewhere only the video's keyframes decode, never behind the playhead.
//!   Pausing after fast play shows the video's frame at the playhead. Reverse decodes a group of pictures forward from
//!   its keyframe, keeps it, and shows it last frame first.
//! - [PlayerFrames] is the [FrameSource](eventfull_view::frames::FrameSource) of the frame view and the picture
//!   lane; [Player::drive] puts a view's playhead as its host player (`PlaySource::Host`) and follows its transport.
//!
//! Ticks count the source's media clock, 1 ns each ([TICKS_PER_SECOND]), the clock of the view the player drives.
//! Feature `fake` gives `FakeAudioOut`, a sound device on a manual clock.
//!
//! Its item in `FEATURES.md`: `TL-104`.

mod audio;
#[cfg(feature = "fake")]
mod fake;
mod frames;
mod index;
mod player;
mod readers;
mod settings;
mod shared;

pub use audio::{AudioFault, AudioOut, Heard, SoundFeed, Taken};
#[cfg(feature = "fake")]
pub use fake::{FAKE_KEPT_VALUES_MAX, FakeAudioOut};
pub use frames::PlayerFrames;
pub use index::fixed_rate_of;
pub use player::{FastVideo, Player, PlayerError, PlayerInput};
pub use settings::{
    FAST_ABOVE, KEYFRAME_SEARCH_FRAMES_MAX, PICTURES_AHEAD, PlayerSettings, REVERSE_GROUP_FRAMES_MAX, REVERSE_GROUP_FRAMES_MIN,
    SOUND_AHEAD_MS, SOUND_CHUNK_SAMPLES, THUMB_REQUESTS_MAX, THUMBS_KEPT_MAX,
};
pub use shared::{OnScreen, ReaderFault, ReaderKind, Repaint};

/// Ticks a second of a source's media clock: a tick is a nanosecond.
pub const TICKS_PER_SECOND: i64 = eventfull_picture::TICKS_PER_SECOND;
