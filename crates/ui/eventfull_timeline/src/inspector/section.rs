//! What a section of the inspector is to its window: [`InspectorSection`], and what it draws from, [`SectionCx`].

use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use egui::{Color32, Context, Ui};
use eventfull_core::RunId;
use eventfull_store::{Described, LaneTrack, Store, TrackFacts, Tracks};
use eventfull_time::{ClockKey, Tick};
use eventfull_view::colour::LaneHue;
use eventfull_view::inspect::section::Section;
use eventfull_view::known_types::KnownTypes;
use ww_tape::TrackDefOwned;

use super::contents::Tally;
use super::read::Reading;
use crate::theme::Theme;
use crate::widget::LaneNotes;
use crate::widget::info_read::TrackInfo;

/// How often a section reads again a track being written; whole seconds.
const STAMP_LIVE: Duration = Duration::from_secs(1);
/// How long a value read stands while its window is drawn, whole seconds: reads of the lanes may find damage meanwhile.
const STAMP: Duration = Duration::from_secs(5);

/// One section of an inspector window: its line in the rail and its page.
///
/// A window holds one of each kind from when it opens to when it closes, so a section keeps what it read and picked.
/// It reads the store only from [`Self::ui`], which runs while the section is open, and only through a
/// [`Reader`](super::read::Reader).
pub(crate) trait InspectorSection: fmt::Debug + Send {
    /// Which section it is.
    fn section(&self) -> Section;

    /// Its one fact in the rail, from what is held already; None shows a dash. Runs each frame, open or not. The same
    /// words whichever section is open: they come from the window's read of the track, not from the section's own.
    fn fact(&self, cx: &SectionCx<'_>) -> Option<String> {
        Some(cx.info.ready()?.fact(self.section()).to_owned())
    }

    /// Whether a read its page waits for is on its way: a [`Reader`](super::read::Reader)'s `is_reading`. A picture of
    /// the window waits until none is.
    fn is_reading(&self) -> bool {
        false
    }

    /// Lets go of a read on its way that nobody looks at. Runs each frame while another section is open.
    fn rest(&mut self) {}

    /// Lets go of what belongs to the egui context it was drawn in, textures and times: it is drawn in another from now
    /// on.
    fn moved(&mut self) {}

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
    /// Any track's colour.
    pub(crate) colour_of: &'a dyn Fn(LaneTrack) -> Color32,
    /// The track in short, which the window reads as it opens.
    pub(crate) info: Reading<'a, TrackInfo>,
    /// The track's colour as the view gives it; None where no lane shows it.
    pub(crate) hue: Option<LaneHue>,
    /// What the host says of the device the track waits for.
    pub(crate) waits: Option<&'a str>,
    /// The host's notes on the tracks.
    pub(crate) notes: Option<&'a LaneNotes>,
    /// The definitions the program holds, for the types a run only names.
    pub(crate) known: &'a KnownTypes,
    /// The definitions of [`Self::run`], read once by the window.
    pub(crate) described: Reading<'a, Arc<Described>>,
    /// The count of the track, which a page that shows its values asks for each frame it is drawn.
    pub(crate) tally: &'a RefCell<Tally>,
}

impl<'a> SectionCx<'a> {
    /// What a value read over several runs is read for: the run shown, the catalogue, and how late it is. It changes
    /// with the store, once a second while the run is written, and on a frame drawn later than [STAMP].
    pub(crate) fn stamp(&self, ctx: &Context) -> Stamp {
        let every = if self.facts.live { STAMP_LIVE } else { STAMP };
        if self.facts.live {
            ctx.request_repaint_after(every);
        }
        let since_start = Duration::try_from_secs_f64(ctx.input(|i| i.time)).unwrap_or_default();
        let late = since_start.as_secs() / every.as_secs();
        Stamp { run: self.run, tracks: self.tracks.version(), late }
    }

    /// The track's definition, once read.
    pub(crate) fn def(&self) -> Option<&'a TrackDefOwned> {
        self.described.ready()?.track_by_id(self.lane.track)
    }
}

/// What a section's value was read for ([SectionCx::stamp]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    run: RunId,
    /// The catalogue's version.
    tracks: u64,
    late: u64,
}

/// What a click in an inspector window asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InspectorAsk {
    /// A track's window at a section: its own window's other section, or another track's window.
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
