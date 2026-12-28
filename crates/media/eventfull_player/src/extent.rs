//! Where a player's media reaches on its clock: the host's say ([ExtentSource]) or the video's frame index.

use eventfull_time::TickSpan;

/// The ticks a player's media covers now, and whether its end still moves on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    /// The ticks covered now: the playhead stays within them.
    pub span: TickSpan,
    /// Whether the span's end still moves on, as it does for a run being written.
    ///
    /// Play then stops at the end without pausing and goes on as the end moves; the sound reader reads up to the end
    /// and waits there. Once it is false, play pauses at the end, as it does for a closed run or a file.
    pub live: bool,
}

/// The host's say on a player's extent: a closed run's span, or a live run's span up to its live edge
/// (`eventfull_store::Store::covered`).
///
/// The player reads it on the host's thread at each [Player::update](crate::Player::update) and at each change of
/// play, so it answers from memory at once. Between two reads its span may grow at its end, and lose its oldest part where
/// the media is kept for its last minutes only: see [Player::lost](crate::Player::lost).
pub trait ExtentSource: Send + Sync {
    /// The extent now.
    fn extent(&self) -> Extent;
}

impl<F: Fn() -> Extent + Send + Sync> ExtentSource for F {
    fn extent(&self) -> Extent {
        self()
    }
}
