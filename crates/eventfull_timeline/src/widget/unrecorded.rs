//! What the host tells the timeline of its time now, for the lanes' not recording marks (TL-273).

use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_view::unrecorded::UnrecordedMark;

use super::Timeline;

impl Timeline {
    /// Sets the host's time now on the view's clock, from the next frame on: past a track's last stopped run up to
    /// it, its lane marks not recording (TL-273). None marks up to the frame's run end.
    pub fn set_now(&mut self, now: Option<Tick>) {
        self.now = now;
    }

    /// The stretches of `track`'s lane the last frame marked not recording, in order along the axis, held to the
    /// host's now; empty for a lane it marked none in.
    pub fn unrecorded(&self, track: impl Into<LaneTrack>) -> Vec<UnrecordedMark> {
        let marks = self.shown.unrecorded.get(&track.into()).map_or(&[][..], Vec::as_slice);
        eventfull_view::unrecorded::up_to(marks, self.now_at).collect()
    }
}
