//! A media player for eventfull, generic over [VideoRead](eventfull_picture::VideoRead) and
//! [SoundRead](eventfull_sound::SoundRead): decode ahead on threads, the sound device as the clock, seek, scrub, the
//! J / K / L speeds and reverse.
//!
//! - Readers on their own threads, no async runtime: the picture reader keeps a bounded queue of full-size frames
//!   ahead of the playhead ([PlayerSettings::pictures_ahead]), the sound reader keeps about half a second of sound in
//!   the device's [SoundFeed] ([PlayerSettings::sound_ahead]), the thumbnail reader decodes the picture lane's
//!   tiles while the picture reader is not short of frames.
//! - The sound renewed while it plays: [Player::renew_sound] opens the source anew where the device is, for a host whose
//!   sound changed, such as a mix. The old sound plays on until the new one is ready and takes over in
//!   [PlayerSettings::renew_fade]; the playhead never stops ([RenewalState]).
//! - The clock: while sound plays, the samples the [AudioOut] device took from the feed minus its latency, the
//!   sample heard by now times the speed; without sound (none, muted, a failed device, backward, below
//!   real time) the wall clock times the speed.
//! - A sound device that is lost, or not there at the start, is opened again ([Player::reopen_with]): the picture goes on by
//!   the wall clock, and the sound of the new device, of whatever rate and channels, joins it at the playhead.
//! - [Player::seek] and [Player::scrub] start a new generation: both queues empty and the readers drop what they
//!   were decoding. A seek shows the frame at its tick exactly. A scrub while paused shows a preview at once: the fast
//!   video's picture where it covers the tick, else the keyframe before it. The exact frame decodes once the playhead
//!   stood still for [PlayerSettings::scrub_settle] on the wall clock, so a drag decodes only previews and the
//!   frame where it stops; the latest scrub wins. A preview is a stand-in ([OnScreen::stand_in]) that the exact
//!   frame replaces.
//! - Speeds are `eventfull_view`'s J / K / L steps. Forward above 1 the sound plays faster at its own pitch, time
//!   stretched by WSOLA ([PlayerSettings::stretch_frame]); backward and below real time plays no sound, and the
//!   transport says so (`SlowPlay::Silent`). Past [PlayerSettings::fast_above]
//!   every frame of the [FastVideo] shows where it covers the playhead, a proxy at a low rate on its own reader
//!   thread, so fast play moves on evenly; elsewhere only the video's keyframes decode, never behind the playhead.
//!   Pausing after fast play shows the video's frame at the playhead. Reverse decodes a group of pictures forward from
//!   its keyframe, keeps it, and shows it last frame first.
//! - [PlayerFrames] is the [FrameSource](eventfull_view::frames::FrameSource) of the frame view and the picture
//!   lane; [Player::drive] puts a view's playhead as its host player (`PlaySource::Host`) and follows its transport.
//! - Sound only: a player without video ([NoVideo]) plays a host's [SoundRead](eventfull_sound::SoundRead), sound it
//!   makes from a run, over the extent an [ExtentSource] gives: a run's span. While the extent is live (a run being
//!   written, its end at `Store::covered`) the sound reader reads up to its end and waits there, and play stands at
//!   the end without pausing and goes on as it moves; the sound dies away into that wait and comes back from it
//!   without a click ([PlayerSettings::hole_fade]). A closed run's end pauses play.
//!
//! - Over files of another PC ([Player::over], TL-379) the readers wait for their bytes on their own threads. Play goes on
//!   through what is here; where a reader runs short, the playhead stands and the sound dies away, and both go on together
//!   by themselves once half of what is kept ahead is here again. [Player::waiting] says so meanwhile. A seek, a pause and
//!   a drop end a read that waits.
//!
//! Ticks count the source's media clock, 1 ns each ([TICKS_PER_SECOND]), the clock of the view the player drives.
//! Feature `fakes` gives `FakeAudioOut`, a sound device on a manual clock.
//!
//! Its items in `FEATURES.md`: `TL-104`, sound only and live runs `TL-177`, the wait without a click `TL-376`,
//! the wait for bytes of another PC `TL-379`.

mod audio;
mod away;
mod extent;
#[cfg(feature = "fakes")]
mod fake;
mod frames;
mod index;
mod no_video;
mod player;
mod readers;
mod renew;
mod settings;
mod shared;
mod stretch;

pub use audio::{AudioFault, AudioOut, Heard, SoundFeed, Taken};
pub use extent::{Extent, ExtentSource};
#[cfg(feature = "fakes")]
pub use fake::{DevicePace, FAKE_KEPT_VALUES_MAX, FakeAudioOut, PacedAudioOut};
pub use frames::PlayerFrames;
pub use index::fixed_rate_of;
pub use no_video::NoVideo;
pub use player::{FastVideo, OpenAudio, Player, PlayerError, PlayerInput, VideoInput};
pub use renew::{RenewalState, Renewed};
pub use settings::{
    DEVICE_RETRY, DEVICE_STALL, FAST_ABOVE, FRONT_MARGIN, HOLE_FADE, KEYFRAME_SEARCH_FRAMES_MAX, LIVE_REFILL, PICTURES_AHEAD,
    PlayerSettings, RENEW_FADE, REVERSE_GROUP_FRAMES_MAX, REVERSE_GROUP_FRAMES_MIN, SCRUB_SETTLE, SOUND_AHEAD, SOUND_CHUNK_SAMPLES,
    STRETCH_FRAME, STRETCH_SEEK, THUMB_REQUESTS_MAX, THUMBS_KEPT_MAX,
};
pub use shared::{OnScreen, ReaderFault, ReaderKind, Repaint};

/// Ticks a second of a source's media clock: a tick is a nanosecond.
pub const TICKS_PER_SECOND: i64 = eventfull_picture::TICKS_PER_SECOND;
