//! The inspector (TL-328): a window of its own per track, with six sections in a rail at its left.
//!
//! - [`Inspector`] holds the open windows. An app that lets egui open windows of the system gets one of those for each;
//!   in any other host, a test or the gallery, each is a window inside egui's.
//! - [`section::InspectorSection`] is one section. [`sections`] lists them all: a new one takes its place there.
//! - [`read::Reader`] reads the store off the UI's thread. A section closed reads nothing.

mod later;
mod parts;
mod read;
mod section;
mod storage;
mod type_section;
mod window;

use std::sync::Arc;

use egui::{Color32, Context, Rect};
use eventfull_store::{LaneTrack, Store, Tracks};
use eventfull_time::{ClockKey, Tick};
use eventfull_view::inspect::section::Section;

use self::later::Later;
use self::section::{InspectorAsk, InspectorSection};
use self::storage::StorageSection;
use self::type_section::TypeSection;
use self::window::Window;
use crate::head::HeadState;
use crate::theme::Theme;

/// A new window's sections, in the order of the rail.
fn sections() -> [Box<dyn InspectorSection>; 6] {
    [
        Box::new(Later(Section::Overview)),
        Box::new(Later(Section::Contents)),
        Box::new(TypeSection::default()),
        Box::new(StorageSection::default()),
        Box::new(Later(Section::MadeFrom)),
        Box::new(Later(Section::Time)),
    ]
}

/// What the windows show the tracks of.
#[derive(Clone, Copy)]
pub(crate) struct Shown<'a> {
    pub(crate) theme: &'a Theme,
    pub(crate) store: &'a Arc<Store>,
    pub(crate) tracks: &'a Arc<Tracks>,
    /// A track's colour.
    pub(crate) colour: &'a dyn Fn(LaneTrack) -> Color32,
    /// A track's most pressing state, with its line in words; none for one recorded or computed and current.
    pub(crate) state: &'a dyn Fn(LaneTrack) -> Option<(HeadState, String)>,
    /// Whether the timeline shows a lane of a track.
    pub(crate) in_lanes: &'a dyn Fn(LaneTrack) -> bool,
}

/// What the windows ask of the timeline in a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Asked {
    /// The track whose lane is to be in sight.
    pub(crate) lane: Option<LaneTrack>,
    /// Where the cursor is to go, on the clock its tick counts on.
    pub(crate) cursor: Option<(ClockKey, Tick)>,
}

/// The inspector windows open, in the order opened, one per track.
#[derive(Debug, Default)]
pub(crate) struct Inspector {
    windows: Vec<Window>,
}

impl Inspector {
    /// Opens `lane`'s window at `section`. One open already goes there and comes to the front.
    pub(crate) fn open(&mut self, lane: LaneTrack, section: Section) {
        match self.windows.iter_mut().find(|w| w.lane == lane) {
            Some(w) => w.go_to(section),
            None => self.windows.push(Window::new(lane, section)),
        }
    }

    /// The tracks whose windows are open and the section each shows, in the order opened.
    pub(crate) fn opened(&self) -> impl Iterator<Item = (LaneTrack, Section)> + '_ {
        self.windows.iter().map(|w| (w.lane, w.on))
    }

    /// Whether a window waits for a read of the store.
    pub(crate) fn is_reading(&self) -> bool {
        self.windows.iter().any(Window::is_reading)
    }

    /// Where `lane`'s window was drawn last frame, in the points of the window it is in.
    pub(crate) fn rect(&self, lane: LaneTrack) -> Option<Rect> {
        self.windows.iter().find(|w| w.lane == lane)?.rect
    }

    /// Draws every window, and closes those a person closed or whose track is gone. Gives what was
    /// asked for in them.
    pub(crate) fn show(&mut self, ctx: &Context, shown: &Shown<'_>) -> Asked {
        // before the first catalogue every track is unknown
        if shown.tracks.version() == 0 {
            return Asked::default();
        }
        let mut asks = Vec::new();
        let mut at = 0;
        self.windows.retain_mut(|w| {
            let Some(facts) = shown.tracks.get(w.lane) else { return false };
            let (keep, ask) = w.show(ctx, (shown, facts), at);
            at += 1;
            asks.extend(ask);
            keep
        });
        let mut asked = Asked::default();
        for ask in asks {
            match ask {
                InspectorAsk::Open(track, section) => {
                    self.open(track, section);
                    ctx.request_repaint();
                }
                InspectorAsk::Lane(track) => asked.lane = Some(track),
                InspectorAsk::Cursor { clock, tick } => asked.cursor = Some((clock, tick)),
            }
        }
        asked
    }
}
