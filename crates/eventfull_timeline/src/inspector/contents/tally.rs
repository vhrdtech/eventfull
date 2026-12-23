//! The count of a window's track that its sections share: Contents draws all of it, Type each field's values.

use std::sync::Arc;

use egui::{Context, Ui};
use eventfull_core::{RunId, TrackId};
use eventfull_spread::Wake;
use eventfull_store::Described;
use eventfull_view::inspect::contents::Subject;
use eventfull_view::known_types::KnownTypes;

use super::count::Count;
use crate::inspector::parts;
use crate::inspector::read::{Reader, Reading};
use crate::inspector::section::SectionCx;
use crate::theme::Theme;
use crate::wake::Waker;

/// What of a track is counted, or a sentence why nothing is.
type Counted = Result<Subject, String>;

/// The one count of a window's track.
///
/// It starts with the first section that asks for it and goes on while one does, frame after frame. An unfinished one
/// stops when none does; a whole one keeps its figures for the next section.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    /// Read again when the run comes to hold more definitions.
    subject: Reader<(RunId, [usize; 3]), Counted>,
    pub(super) count: Option<Count>,
    /// Whether a section asked for the count in the frame being drawn, and in the last one drawn.
    pub(super) asked: bool,
    pub(super) shown: bool,
    /// The window the count wakes.
    waker: Waker,
}

/// Why there is no count.
#[derive(Debug)]
pub(crate) enum Missing {
    /// Something is read first.
    Waiting(&'static str),
    /// The track has nothing to count.
    Nothing(String),
    /// A read failed.
    Trouble(String),
}

impl Missing {
    /// Says it on a page.
    pub(crate) fn show(&self, ui: &mut Ui, theme: &Theme) {
        match self {
            Self::Waiting(text) => parts::quiet(ui, theme, text),
            Self::Nothing(text) => parts::quiet(ui, theme, text),
            Self::Trouble(text) => parts::trouble(ui, theme, text),
        }
    }
}

impl Tally {
    /// The count of the track of `cx`, started where there is none of the run shown.
    pub(crate) fn count(&mut self, ctx: &Context, cx: &SectionCx<'_>) -> Result<&mut Count, Missing> {
        self.asked = true;
        self.waker.aim(ctx);
        let described = match cx.described {
            Reading::Waiting => return Err(Missing::Waiting("Reading the definitions of the run.")),
            // the window's head says why
            Reading::Failed(_) => {
                return Err(Missing::Nothing("Without the definitions of the run its values are not known.".to_owned()));
            }
            Reading::Ready(d) => d,
        };
        let (track, of, known) = (cx.lane.track, Arc::clone(described), cx.known.clone());
        self.subject.get(ctx, (cx.run, defined(described)), move || Ok(subject_of(&of, track, &known)));
        let of_this_run = self.count.as_ref().is_some_and(|c| c.run() == cx.run);
        let subject = match self.subject.reading() {
            Reading::Failed(why) => return Err(Missing::Trouble(format!("The definition of the track could not be read: {why}"))),
            // the one held may be of the run shown before
            Reading::Ready(Ok(subject)) if of_this_run || !self.subject.is_reading() => subject,
            Reading::Ready(Err(why)) if !self.subject.is_reading() => return Err(Missing::Nothing(why.clone())),
            Reading::Waiting | Reading::Ready(_) => return Err(Missing::Waiting("Reading the definition of the track.")),
        };
        let held = self.count.take_if(|c| c.run() == cx.run && c.subject() == subject);
        let count = held.unwrap_or_else(|| Count::start(cx.store, (cx.run, track), (subject.clone(), cx.known), wake(&self.waker)));
        Ok(self.count.insert(count))
    }

    /// Lets the count's next report be taken at once: the window is drawn in another egui context, whose time starts
    /// elsewhere.
    pub(crate) fn moved(&mut self) {
        if let Some(count) = &mut self.count {
            count.moved();
        }
    }

    /// Lets go of the count, so the next frame starts one.
    pub(crate) fn again(&mut self, ctx: &Context) {
        self.count = None;
        ctx.request_repaint();
    }

    /// Whether a page drawn waits for more of it.
    pub(crate) fn is_reading(&self) -> bool {
        self.shown && (self.subject.is_reading() || self.count.as_ref().is_some_and(Count::is_counting))
    }

    /// Runs after each frame's page: a count no section asked for stops, unless it is whole.
    pub(crate) fn frame_end(&mut self) {
        self.shown = std::mem::take(&mut self.asked);
        if !self.shown {
            // dropped, its thread stops
            self.count.take_if(|c| c.is_running());
        }
    }
}

/// How much `described` defines of what [subject_of] reads: a run being written defines a track after its other ones.
pub(super) fn defined(described: &Described) -> [usize; 3] {
    [described.tracks.len(), described.clocks.len(), described.bundles.len()]
}

/// What to count of `track`; decodes the bundle of its type, so it runs off the UI's thread.
///
/// A type the run only names is counted as `known` has it.
pub(super) fn subject_of(described: &Described, track: TrackId, known: &KnownTypes) -> Counted {
    let def = described.track_by_id(track).ok_or("The run shown does not define this track.")?;
    let clock = described.clocks.get(&def.clock.0.0).ok_or("The run does not define the clock of this track.")?;
    Subject::of(def, clock, &described.bundles, &|version| known.resolve(version))
}

/// Draws the window of `waker` again.
fn wake(waker: &Waker) -> Wake {
    let waker = waker.clone();
    Arc::new(move || waker.wake())
}
