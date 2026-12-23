//! What a section of the inspector is to its window: [`InspectorSection`], and what it draws from, [`SectionCx`].

use std::fmt;
use std::sync::Arc;

use egui::{Color32, Ui};
use eventfull_core::RunId;
use eventfull_store::{Described, LaneTrack, Store, TrackFacts, Tracks};
use eventfull_time::{ClockKey, Tick};
use eventfull_view::inspect::section::Section;
use ww_tape::TrackDefOwned;

use super::read::Reading;
use crate::theme::Theme;

/// One section of an inspector window: its line in the rail and its page.
///
/// A window holds one of each kind from when it opens to when it closes, so a section keeps what it read and picked.
/// It reads the store only from [`Self::ui`], which runs while the section is open, and only through a
/// [`Reader`](super::read::Reader).
pub(crate) trait InspectorSection: fmt::Debug {
    /// Which section it is.
    fn section(&self) -> Section;

    /// Its one fact in the rail, from what is held already; None shows a dash. Runs each frame, open or not.
    fn fact(&self, cx: &SectionCx<'_>) -> Option<String>;

    /// Whether a read its page waits for is on its way: a [`Reader`](super::read::Reader)'s `is_reading`. A picture of
    /// the window waits until none is.
    fn is_reading(&self) -> bool {
        false
    }

    /// Draws its page, from the top of `ui` down as far as it needs: the window scrolls it.
    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk>;
}

/// What a section draws from, the same for all of a window's.
#[derive(Clone, Copy)]
pub(crate) struct SectionCx<'a> {
    /// The colours, fonts and sizes.
    pub(crate) theme: &'a Theme,
    /// The store the track is in.
    pub(crate) store: &'a Arc<Store>,
    /// Every track, for the names of others.
    pub(crate) tracks: &'a Arc<Tracks>,
    /// The track shown.
    pub(crate) lane: LaneTrack,
    /// Its facts.
    pub(crate) facts: &'a TrackFacts,
    /// The run shown: the lane's own where it is pinned to one, else the facts'.
    pub(crate) run: RunId,
    /// The track's colour, for its data alone.
    pub(crate) colour: Color32,
    /// The definitions of [`Self::run`], read once by the window.
    pub(crate) described: Reading<'a, Arc<Described>>,
}

impl<'a> SectionCx<'a> {
    /// The track's definition, once read.
    pub(crate) fn def(&self) -> Option<&'a TrackDefOwned> {
        self.described.ready()?.track_by_id(self.lane.track)
    }
}

/// What a click in an inspector window asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InspectorAsk {
    /// A track's window at a section: its own window's other section, or another track's window.
    #[expect(dead_code, reason = "a section to come asks for it")]
    Open(LaneTrack, Section),
    /// The track's lane in the timeline.
    Lane(LaneTrack),
    /// The timeline's cursor at a tick of a clock.
    Cursor {
        /// The clock the tick counts on.
        clock: ClockKey,
        /// Where the cursor goes.
        tick: Tick,
    },
}
