//! One view's state: reference clock, window, cursor, hover, selection, and its link to a shared context.

use core::fmt;
use core::time::Duration;
use std::sync::Arc;

use eventfull_core::ItemRef;
use eventfull_store::ClockNames;
use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, FloatSecs, MapError, Moment, Rounding, Tick, TickSpan};

use crate::axis::{IdleMode, TimeAxis};
use crate::command::{CARD_ACTS_MAX, CardAct, KeepAct};
use crate::context::{Highlight, Hover, Shared, ViewContext, ViewId, ViewLink};
use crate::exact::Grid;
use crate::glide::{Glide, TakeOver};
use crate::layout::{ClockMatch, ClockRefOwned, LayoutOwned, SavedWindow};
use crate::moments::{Exact, MomentSpan, moment_at, offset_of};
use crate::ruler::OffsetReference;
use crate::running::{Course, RunningPlay};
use crate::selection::Selection;
use crate::snap::{FineClock, free_moment};
use crate::spans::Spans;
use crate::speed::Speed;
use crate::stretches::LaneEdges;
use crate::sweep::Sweep;
use crate::through::{OffMap, Seen, Through};
use crate::time_text::{Extent, HeldExtent, HeldLength, WIDTH_DIGITS};
use crate::transport::{FOLLOW_PAGE_LEAD, Follow, PlayClock, PlaySource, Transport};
use crate::window::{ViewSettings, Viewport, Window, WindowError};

mod stretches;

/// The points a window is taken to be long where a text has no screen to ask ([ViewState::readout_point]).
const READOUT_POINTS: f64 = 1000.0;

/// Points the time under the pointer may stand from it after a zoom over folds ([ViewState::zoom_about_px]).
pub const ZOOM_HOLD_PX: f64 = 0.5;
/// Moves of the window a zoom over folds takes at most to bring the time under the pointer back.
const ZOOM_HOLD_STEPS: usize = 4;

/// Why a view could not link to a context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkError {
    /// The context counts another clock than the view's reference clock.
    ClockMismatch {
        /// The view's reference clock.
        view: ClockKey,
        /// The context's clock.
        context: ClockKey,
    },
    /// The clock given for the context is not the one the context counts.
    ContextClock {
        /// The clock given.
        given: ClockKey,
        /// The context's clock.
        context: ClockKey,
    },
    /// The map does not run from the view's reference clock to the context's clock.
    MapClocks {
        /// The map's source clock.
        from: ClockKey,
        /// The map's target clock.
        to: ClockKey,
    },
    /// The map has no inverse: one-way, or past `i64`.
    Map(MapError),
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClockMismatch { view, context } => {
                write!(f, "the view counts clock {} and the context clock {}", view.0, context.0)
            }
            Self::ContextClock { given, context } => {
                write!(f, "clock {} given for a context on clock {}", given.0, context.0)
            }
            Self::MapClocks { from, to } => write!(f, "the map runs from clock {} to clock {}", from.0, to.0),
            Self::Map(e) => write!(f, "the map does not invert: {e}"),
        }
    }
}

impl core::error::Error for LinkError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Map(e) => Some(e),
            _ => None,
        }
    }
}

/// One view's state, outside the widget: the widget takes `&mut ViewState` each frame.
///
/// Linked to a [ViewContext], every change of the cursor, hover, selection or window goes to the context too, and
/// [ViewState::sync] takes what others changed. A pinned view keeps its own window both ways, one in a place of its own
/// ([ViewState::set_own_place]) its window and its cursor. Linked through a clock map ([ViewState::link_through],
/// API-7), the times cross the map both ways.
///
/// The cursor, the skimmer, the ends of the selection and the start of a play are exact places of the reference clock
/// (TL-396): each call in whole ticks has one in moments beside it, [ViewState::cursor] and [ViewState::cursor_moment].
/// Set in whole ticks, both say the same.
#[derive(Debug, Clone)]
pub struct ViewState {
    clock: Arc<Clock>,
    /// The names of the runs' clocks that the clock goes by ([Self::follow_names]).
    names: Option<Arc<ClockNames>>,
    settings: ViewSettings,
    window: Window,
    cursor: Option<Exact>,
    hover: Option<ItemRef>,
    /// Items marked in every view of the context (AX-2).
    highlight: Option<Highlight>,
    /// The time under the pointer: this view's own, or another's as the context shares it.
    skim: Option<(Exact, Option<ViewId>)>,
    selection: Selection,
    pinned: bool,
    /// Whether the cursor and the window are this view's own while linked ([Self::set_own_place]).
    own_place: bool,
    idle: IdleMode,
    /// The stretches where no shown track has data, on the reference clock (TL-50), as the host last set them.
    quiet: Arc<Spans>,
    /// The quiet stretches the person opened: they keep true time while folded.
    opened: Vec<TickSpan>,
    /// The quiet stretches that fold: as long as the settings' shortest, and not opened.
    folding: Arc<Spans>,
    offsets: OffsetReference,
    transport: Transport,
    /// Where the sweep's page started, while follow sweeps ([Follow::Sweep]).
    sweep_page: Option<Tick>,
    viewer_fullscreen: bool,
    /// What commands asked of the cards, for the timeline to take (TL-352).
    card_acts: Vec<CardAct>,
    /// What commands asked to keep by hand, for the timeline to take (TL-395): each once.
    keep_acts: Vec<KeepAct>,
    /// A copy is another view with a number of its own; a view that unlinks or goes away takes its hover and skim
    /// with it.
    link: Option<ViewLink>,
    /// The way to a context on another clock (API-7); none on the context's clock.
    through: Option<Arc<Through>>,
    /// Through a map: the context's times this view last took in or pushed. None until it first takes in the context's
    /// state, which it then takes whole.
    seen: Option<Seen>,
    /// The clock the playhead goes on by.
    play_clock: Option<Arc<dyn PlayClock>>,
    /// Whether the context may hold this view's play.
    shares_play: bool,
    /// The play of another view that moves the cursor.
    watched: Option<RunningPlay>,
    /// What the context holds that the map does not reach.
    off: OffMap,
    /// The move of the window under way (TL-60).
    glide: Option<Glide>,
    /// How long a jump of the window glides; zero jumps at once (TL-60).
    glide_length: Duration,
    /// Follow taking the window over while it plays (TL-197).
    take_over: TakeOver,
    /// The recorded stretches of the lanes selected, else of all shown, as the host last set them (TL-359).
    stretches: Arc<Spans>,
    /// Where those of any one of the lanes start and end, as the host last set them (TL-359).
    lane_edges: Arc<LaneEdges>,
    /// The clocks of the lanes shown that are not the view's (TL-396).
    fine_clocks: Arc<Vec<FineClock>>,
    /// The UTC of the clock's tick 0 in nanoseconds since the Unix epoch, as the host set it (TL-262).
    wall_zero: Option<Tick>,
    /// What the readouts of the selected range keep while it is dragged (TL-201).
    held_extent: HeldExtent,
    /// What the readout of the window's width keeps while it zooms (TL-201).
    held_width: HeldLength,
}

impl ViewState {
    /// A view on the reference clock `clock`, showing `window`, with default settings.
    pub fn new(clock: Clock, window: Window) -> Result<Self, WindowError> {
        let mut v = Self {
            window: Window::new(window.anchor(), FloatSecs::of(0.0), FloatSecs::of(1.0))?,
            clock: Arc::new(clock),
            names: None,
            settings: ViewSettings::default(),
            cursor: None,
            hover: None,
            highlight: None,
            skim: None,
            selection: Selection::default(),
            pinned: false,
            own_place: false,
            idle: IdleMode::Folded,
            quiet: Arc::default(),
            opened: Vec::new(),
            folding: Arc::default(),
            offsets: OffsetReference::CursorElseStart,
            transport: Transport::new(),
            sweep_page: None,
            viewer_fullscreen: false,
            card_acts: Vec::new(),
            keep_acts: Vec::new(),
            link: None,
            through: None,
            seen: None,
            play_clock: None,
            shares_play: false,
            watched: None,
            off: OffMap::default(),
            glide: None,
            glide_length: Duration::ZERO,
            take_over: TakeOver::default(),
            stretches: Arc::default(),
            lane_edges: Arc::default(),
            fine_clocks: Arc::default(),
            wall_zero: None,
            held_extent: HeldExtent::default(),
            held_width: HeldLength::default(),
        };
        v.set_window(window)?;
        Ok(v)
    }

    /// The reference clock.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Goes by `names`, the names of the runs' clocks now: where they changed since the last call, the reference clock and
    /// that of a linked context get the names they have now ([ClockNames::renamed]). True when the view's own did.
    ///
    /// A view made since goes by them already. A timeline does this each frame; a host does it before it takes the clock
    /// of a view that no timeline shows.
    pub fn follow_names(&mut self, names: &Arc<ClockNames>) -> bool {
        let before = self.names.replace(Arc::clone(names));
        let Some(before) = before.filter(|b| !Arc::ptr_eq(b, names)) else {
            return false;
        };
        let was = self.clock.key();
        let is = names.renamed(was, &before);
        let shared = self.through.as_ref().map_or(was, |t| t.context().key());
        let shared_is = names.renamed(shared, &before);
        if shared != shared_is {
            if let Some(link) = &self.link {
                link.context().rename_clock(shared, shared_is);
            }
            if let Some(through) = &mut self.through {
                Arc::make_mut(through).rename_context(shared_is);
            }
            if let Some(seen) = &mut self.seen {
                seen.window = seen.window.map(|w| w.with_clock(shared_is));
            }
        }
        if was == is {
            return false;
        }
        self.clock = Arc::new(Clock::clone(&self.clock).with_key(is));
        self.window = self.window.with_clock(is);
        if let Some(glide) = &mut self.glide {
            glide.rename_clock(is);
        }
        true
    }

    /// The UTC of the clock's tick 0, in nanoseconds since the Unix epoch, when the host knows it (TL-262).
    pub fn wall_zero(&self) -> Option<Tick> {
        self.wall_zero
    }

    /// Sets the UTC of the clock's tick 0, in nanoseconds since the Unix epoch: the ruler then reads wall time as a
    /// calendar on a clock of any origin, such as a session clock counting from its start (TL-262).
    pub fn set_wall_zero(&mut self, wall_zero: Option<Tick>) {
        self.wall_zero = wall_zero;
    }

    /// The navigation limits and steps.
    pub fn settings(&self) -> &ViewSettings {
        &self.settings
    }

    /// Whether the host's viewer fills the screen (IX-24).
    pub fn viewer_fullscreen(&self) -> bool {
        self.viewer_fullscreen
    }

    /// Shows the viewer fullscreen, or back in its place (IX-24). The view's own: linked views keep theirs.
    pub fn set_viewer_fullscreen(&mut self, on: bool) {
        self.viewer_fullscreen = on;
    }

    /// Asks the view's timeline for `act` on its cards, done in its next frame (TL-352). The view's own: linked views
    /// keep their cards. Past [CARD_ACTS_MAX] kept the oldest goes.
    pub fn ask_card(&mut self, act: CardAct) {
        if self.card_acts.len() == CARD_ACTS_MAX {
            self.card_acts.remove(0);
        }
        self.card_acts.push(act);
    }

    /// Takes what was asked of the cards since the last call, in order: a timeline's, once a frame.
    pub fn take_card_acts(&mut self) -> Vec<CardAct> {
        core::mem::take(&mut self.card_acts)
    }

    /// Asks the view's timeline to keep `act` by hand, done in its next frame (TL-395); asked twice before that, it is
    /// kept once.
    pub fn ask_keep(&mut self, act: KeepAct) {
        if !self.keep_acts.contains(&act) {
            self.keep_acts.push(act);
        }
    }

    /// Takes what was asked to be kept since the last call, in order: a timeline's, once a frame.
    pub fn take_keep_acts(&mut self) -> Vec<KeepAct> {
        core::mem::take(&mut self.keep_acts)
    }

    /// The visible window.
    pub fn window(&self) -> Window {
        self.window
    }

    /// The cursor (playhead) on the reference clock.
    pub fn cursor(&self) -> Option<Tick> {
        self.cursor.map(Exact::tick)
    }

    /// The cursor's exact place on the reference clock; [Self::cursor] gives the tick at or below it.
    pub fn cursor_moment(&self) -> Option<Moment> {
        self.cursor.map(Exact::moment)
    }

    /// The item under the pointer.
    pub fn hover(&self) -> Option<ItemRef> {
        self.hover
    }

    /// The items marked in every view of its context, as another view of it set them (AX-2).
    pub fn highlight(&self) -> Option<&Highlight> {
        self.highlight.as_ref()
    }

    /// The time under the pointer, in this view or, linked, in any view of its context (IX-1).
    pub fn skim(&self) -> Option<Tick> {
        self.skim.map(|(at, _)| at.tick())
    }

    /// The exact place of [Self::skim].
    pub fn skim_moment(&self) -> Option<Moment> {
        self.skim.map(|(at, _)| at.moment())
    }

    /// The time under the pointer in another view of its context, or as the host set it: what this view shows as the
    /// skimmer, its own pointer being where it points already.
    pub fn skim_elsewhere(&self) -> Option<Tick> {
        self.skimmed_elsewhere().map(Exact::tick)
    }

    /// The exact place of [Self::skim_elsewhere].
    pub fn skim_elsewhere_moment(&self) -> Option<Moment> {
        self.skimmed_elsewhere().map(Exact::moment)
    }

    fn skimmed_elsewhere(&self) -> Option<Exact> {
        let own = self.link.as_ref()?.id();
        self.skim.filter(|(_, by)| *by != Some(own)).map(|(at, _)| at)
    }

    /// The selection.
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// Whether the view keeps its own window while linked.
    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// Whether the view keeps a window and a cursor of its own while linked ([Self::set_own_place]).
    pub fn has_own_place(&self) -> bool {
        self.own_place
    }

    /// Keeps a window and a cursor of the view's own while linked, or shares both again: call it before
    /// [Self::link].
    ///
    /// The hover, the selection and the highlight stay shared. The context then holds the window and the cursor of the
    /// view that leads ([Self::lead]): a table, a histogram or the host that sets either there moves that view alone,
    /// and views of values at the cursor follow it. A view linked to a context in use starts where the context is.
    pub fn set_own_place(&mut self, own: bool) {
        self.own_place = own;
    }

    /// Whether the context's cursor is this view's: always, but for a view in a place of its own that does not lead.
    pub fn leads(&self) -> bool {
        !self.own_place || self.link.as_ref().is_none_or(|l| l.context().lead() == Some(l.id()))
    }

    /// Makes this view, in a place of its own, the one that leads: the context takes its cursor and its window. Nothing
    /// for one that leads already.
    pub fn lead(&mut self) {
        if self.leads() {
            return;
        }
        let Some(id) = self.link.as_ref().map(ViewLink::id) else { return };
        self.push(|s| s.lead = Some(id));
        self.put_cursor(self.cursor);
        if !self.pinned {
            self.push_window(self.window);
        }
    }

    /// Whether the views in places of their own show one window all the same ([Self::link_windows]).
    pub fn windows_linked(&self) -> bool {
        self.link.as_ref().is_some_and(|l| l.context().windows_linked())
    }

    /// Links the windows of the context's views in places of their own, starting at this view's, or parts them where
    /// they are.
    pub fn link_windows(&mut self, on: bool) {
        self.push(|s| s.windows_linked = on);
        if on && !self.pinned {
            self.push_window(self.window);
        }
    }

    /// Whether the window and the context's are one.
    fn shares_window(&self) -> bool {
        !self.pinned && (self.leads() || self.windows_linked())
    }

    /// How idle stretches show (S4): folded by default.
    pub fn idle(&self) -> IdleMode {
        self.idle
    }

    /// Folds idle stretches or shows them in true time. A change to [IdleMode::Folded] folds the stretches opened
    /// before again.
    pub fn set_idle(&mut self, idle: IdleMode) {
        if idle == IdleMode::Folded && self.idle != idle {
            self.fold_all();
        }
        self.idle = idle;
    }

    /// The stretches where no shown track has data, on the reference clock (TL-50).
    pub fn quiet(&self) -> &Arc<Spans> {
        &self.quiet
    }

    /// Sets the stretches where no shown track has data: the widget sets them from the store each frame, cheap when
    /// they are the ones already set.
    pub fn set_quiet(&mut self, quiet: &Arc<Spans>) {
        if !Arc::ptr_eq(&self.quiet, quiet) {
            self.quiet = Arc::clone(quiet);
            self.refold();
        }
    }

    /// The idle stretches the axis folds, or the ruler offers to skip in true time: the quiet ones as long as
    /// [ViewSettings::idle_min], less those opened.
    pub fn folding(&self) -> &Arc<Spans> {
        &self.folding
    }

    /// The quiet stretches opened so far, which keep true time while folded.
    pub fn opened(&self) -> &[TickSpan] {
        &self.opened
    }

    /// Opens the fold of `span`: the quiet stretches it overlaps keep true time until [Self::fold_all].
    pub fn open_fold(&mut self, span: TickSpan) {
        if !self.opened.contains(&span) {
            self.opened.push(span);
            self.refold();
        }
    }

    /// Folds every stretch opened before again.
    pub fn fold_all(&mut self) {
        if !self.opened.is_empty() {
            self.opened.clear();
            self.refold();
        }
    }

    /// The folding stretches from the quiet ones, the settings and those opened.
    fn refold(&mut self) {
        let min = self.settings.idle_min().get();
        let clock = &self.clock;
        let long = |s: &TickSpan| AxisAnchor::new(clock.key(), s.start()).offset_of(clock, s.end()).is_some_and(|d| d.get() >= min);
        let open = |s: &TickSpan| self.opened.iter().any(|o| o.start() < s.end() && s.start() < o.end());
        let folding: Spans = self.quiet.as_slice().iter().copied().filter(|s| long(s) && !open(s)).collect();
        if folding != *self.folding {
            self.folding = Arc::new(folding);
        }
    }

    /// The time axis of the window over `vp`: the folding stretches folded or in true time, as [Self::idle] says.
    pub fn axis(&self, vp: Viewport) -> Result<TimeAxis, WindowError> {
        // a sweep keeps its data still: folds would move it
        let idle = if self.sweeps() { IdleMode::TrueTime } else { self.idle };
        TimeAxis::new(&self.clock, self.window, vp, &self.folding, idle)
    }

    /// Whether follow holds the view as a sweep (TL-197).
    fn sweeps(&self) -> bool {
        self.transport.holds() && self.transport.follow() == Follow::Sweep && self.sweep_page.is_some()
    }

    /// The sweep the view draws over a lanes' length `vp`, while follow holds it as one ([Follow::Sweep], TL-197):
    /// the window ends at the followed time, drawn at the write point. None draws the window as it is.
    pub fn sweep(&self, vp: Viewport) -> Option<Sweep> {
        let page = self.sweep_page.filter(|_| self.sweeps())?;
        let w = self.window;
        let into = w.end() - w.offset_of(&self.clock, page).ok()?;
        Some(Sweep::new(vp.len_px(), into, w.span()))
    }

    /// The start of the sweep's page holding `s`, a time of the window: the last one, a whole number of spans on,
    /// or a new one at `s` before the first or when time went back.
    fn sweep_page_at(&self, s: FloatSecs, span: FloatSecs) -> Result<Tick, WindowError> {
        let w = self.window;
        let (s, span) = (s.get(), span.get());
        let last = self
            .sweep_page
            .and_then(|t| w.offset_of(&self.clock, t).ok())
            .map(FloatSecs::get)
            .filter(|p| *p <= s && span > 0.0);
        let page = last.map_or(s, |p| p + ((s - p) / span).floor() * span);
        w.tick_at(&self.clock, FloatSecs::of(page), Rounding::NearestEven)
    }

    /// Whether the axis may fold: a stretch folds and the view folds them.
    fn folds(&self) -> bool {
        self.idle == IdleMode::Folded && !self.folding.is_empty()
    }

    /// What the ruler's offsets count from (S26): the cursor, else the window start, by default.
    pub fn offset_reference(&self) -> OffsetReference {
        self.offsets
    }

    /// Sets what the ruler's offsets count from.
    pub fn set_offset_reference(&mut self, reference: OffsetReference) {
        self.offsets = reference;
    }

    /// While the transport plays and the playhead crosses the page, where play began: the cursor when play started or
    /// the person last put it. The ruler's offsets count from it in place of the moving cursor. None while paused, and
    /// while follow holds the playhead at its place ([Follow::Place]): the offsets then count from the playhead, which
    /// stands still on screen while the page scrolls under it.
    pub fn played_from(&self) -> Option<Tick> {
        self.play_began().map(Exact::tick)
    }

    /// The exact place of [Self::played_from].
    pub fn played_from_moment(&self) -> Option<Moment> {
        self.play_began().map(Exact::moment)
    }

    fn play_began(&self) -> Option<Exact> {
        let held = self.transport.steers() && self.transport.follow() == Follow::Place;
        self.transport.playing().and(self.transport.from).filter(|_| !held)
    }

    /// The context this view is linked to.
    pub fn context(&self) -> Option<&ViewContext> {
        self.link.as_ref().map(ViewLink::context)
    }

    /// Changes the navigation settings; the window keeps inside the new limits. Refused, changing nothing, when the
    /// shortest span is longer than the reference clock's whole range.
    pub fn set_settings(&mut self, settings: ViewSettings) -> Result<(), WindowError> {
        if settings.span_min().get() > self.clock_span().get() {
            return Err(WindowError::SpanMinPastClock);
        }
        let before = self.settings;
        self.settings = settings;
        self.set_window(self.window).inspect_err(|_| self.settings = before)?;
        self.refold();
        Ok(())
    }

    /// Shows `window`, its span held inside the limits and the window moved onto the reference clock's range.
    pub fn set_window(&mut self, window: Window) -> Result<(), WindowError> {
        if window.clock() != self.clock.key() {
            return Err(WindowError::ClockMismatch { expected: self.clock.key(), got: window.clock() });
        }
        let w = self.bounded(window)?;
        self.window = w;
        self.measure_width();
        if self.shares_window() {
            self.push_window(w);
        }
        Ok(())
    }

    /// Shares `w` with the context, through the map when linked through one; a window whose middle the map does not
    /// reach is not shared.
    fn push_window(&mut self, w: Window) {
        let Some(out) = self.window_out(w) else { return };
        self.push(|s| s.window = Some(out));
        self.seen(|v| v.window = Some(out));
    }

    /// `w` inside the limits and the clock's range, its anchor moved close when it sits too far.
    fn bounded(&self, w: Window) -> Result<Window, WindowError> {
        let w = w.limited(self.settings.span_min(), self.span_max())?;
        let (first, last) = self.clock_range(w.anchor());
        w.kept_within(first, last)?.rebased(&self.clock)
    }

    /// Moves the window by `d_along_px` points along the axis, stopping at the clock's ends: a positive move shows
    /// later time. Beside folds a point is a point of the true time drawn ([TimeAxis::s_per_px]).
    ///
    /// A pan is the person's: follow, while on, lets go (IX-14).
    pub fn pan_px(&mut self, d_along_px: f64, vp: Viewport) -> Result<(), WindowError> {
        let s_per_px = if self.folds() {
            self.axis(vp)?.s_per_px()
        } else {
            self.window.span().get() / vp.len_px()
        };
        self.pan(FloatSecs::of(d_along_px * s_per_px))
    }

    /// Moves the window by `d`, stopping at the clock's ends: a positive move shows later time. A pan, as
    /// [Self::pan_px].
    pub fn pan(&mut self, d: FloatSecs) -> Result<(), WindowError> {
        self.transport.let_go();
        self.set_window(self.window.panned(d)?)
    }

    /// Zooms in by `factor` (out below 1) about `along_px` points along the axis from the start edge, which stays put.
    ///
    /// A zoom keeps follow (TL-140): while follow moves the window ([Follow::Place], playing or to a host's follow
    /// time), the zoom is about the follow handle instead, so the followed time stays where it stands.
    ///
    /// Over folds the time under `along_px` stays under it: the folds change with the window, so the window moves
    /// after the zoom until that time is back, to within [ZOOM_HOLD_PX].
    pub fn zoom_about_px(&mut self, along_px: f64, factor: f64, vp: Viewport) -> Result<(), WindowError> {
        if let Some(about) = self.follow_about() {
            return self.zoom_about(about, factor);
        }
        if !self.folds() {
            return self.zoom_about(self.window.offset_at_px(along_px, vp), factor);
        }
        let axis = self.axis(vp)?;
        let offset = axis.offset_through(along_px);
        // as a tick: the zoomed window may count from another anchor
        let about = self.window.tick_at(&self.clock, offset, Rounding::NearestEven)?;
        self.zoom_about(offset, factor)?;
        for _ in 0..ZOOM_HOLD_STEPS {
            let axis = self.axis(vp)?;
            let at = axis.along_clamped(self.window.offset_of(&self.clock, about)?);
            if (at - along_px).abs() <= ZOOM_HOLD_PX {
                break;
            }
            self.set_window(self.window.panned(FloatSecs::of((at - along_px) * axis.s_per_px()))?)?;
        }
        Ok(())
    }

    /// Zooms in by `factor` (out below 1) about the middle, or about the follow handle as for [Self::zoom_about_px].
    pub fn zoom(&mut self, factor: f64) -> Result<(), WindowError> {
        let about = self.follow_about().unwrap_or_else(|| self.window.center());
        self.zoom_about(about, factor)
    }

    /// The follow handle's place in the window's time while follow moves the window to it ([Follow::Place]): a
    /// zoom holds it still.
    fn follow_about(&self) -> Option<FloatSecs> {
        let place = match self.transport.follow() {
            _ if !self.transport.moves() => return None,
            Follow::Place => self.transport.follow_place(),
            // a sweep keeps the followed time at the window's end
            Follow::Sweep => 1.0,
            Follow::Page => return None,
        };
        Some(self.window.start() + self.window.span() * place)
    }

    /// Zooms by `factor` about `about`, the factor cut so the span lands inside the limits: a clamp after the
    /// zoom would lose the window's place to rounding at extreme factors.
    fn zoom_about(&mut self, about: FloatSecs, factor: f64) -> Result<(), WindowError> {
        if !factor.is_finite() || !about.get().is_finite() {
            return Err(WindowError::NotFinite);
        }
        if factor <= 0.0 {
            return Err(WindowError::NotPositive);
        }
        let span = (self.window.span().get() / factor).clamp(self.settings.span_min().get(), self.span_max().get());
        self.set_window(self.window.zoomed(about, self.window.span().get() / span)?)
    }

    /// Shows a window `span` long (a width of the window's menu, TL-139) about the follow handle while follow moves
    /// the window to it, else about the cursor where the window shows it, else about its middle. Follow keeps the
    /// window. A jump ([Self::glide_length]).
    ///
    /// # Errors
    ///
    /// A span the view does not show ([Self::shows_span]), or not finite.
    pub fn set_span(&mut self, span: FloatSecs) -> Result<(), WindowError> {
        if !span.get().is_finite() {
            return Err(WindowError::NotFinite);
        }
        if !self.shows_span(span) {
            return Err(WindowError::SpanOutside);
        }
        let w = self.settled();
        let cursor = self
            .cursor
            .and_then(|c| Some((c.moment(), offset_of(w.anchor(), &self.clock, c.moment())?)))
            .filter(|(_, s)| (w.start().get()..=w.end().get()).contains(&s.get()));
        let follow = self.follow_about();
        let about = follow.or_else(|| cursor.map(|(_, s)| s)).unwrap_or_else(|| w.center());
        // counted from near the place that stays, so a span far finer than the anchor's distance is still a window
        let tick = match cursor.filter(|_| follow.is_none()) {
            Some((m, _)) => m.floor(),
            None => w.tick_at(&self.clock, about, Rounding::Floor)?,
        };
        let (near, at) = w.anchored_at(&self.clock, (tick, about), span)?;
        // the cursor's offset from the new anchor, from its exact place
        let about = match cursor.filter(|_| follow.is_none()) {
            Some((m, _)) => offset_of(near.anchor(), &self.clock, m).ok_or(WindowError::Overflow)?,
            None => at,
        };
        self.jump(near.zoomed(about, w.span().get() / span.get())?)
    }

    /// Whether the view shows a window `span` long: inside the settings' limits and the reference clock's range.
    pub fn shows_span(&self, span: FloatSecs) -> bool {
        (self.settings.span_min().get()..=self.span_max().get()).contains(&span.get())
    }

    /// Shows `span` with the margin of the settings; an instant is centred at the current zoom. A jump
    /// ([Self::glide_length]).
    pub fn fit(&mut self, span: TickSpan) -> Result<(), WindowError> {
        self.jump(self.fitted(span.into())?)
    }

    /// How long a jump of the window glides (TL-60): a width picked, a fit, a go-to, a reveal, a focus. Zero, the
    /// default, jumps at once; the timeline sets its theme's `Motion::glide` each frame. A pan, a zoom, follow and a
    /// window set whole ([Self::set_window]) never glide; follow that takes the window over while playing eases it to its
    /// place over as long (TL-197).
    pub fn glide_length(&self) -> Duration {
        self.glide_length
    }

    /// Sets how long a jump of the window glides; a glide under way keeps its own length.
    pub fn set_glide_length(&mut self, length: Duration) {
        self.glide_length = length;
    }

    /// Moves the window to `to` as a jump: a glide over [Self::glide_length] that [Self::glide] steps each frame, or at
    /// once when that is zero.
    fn jump(&mut self, to: Window) -> Result<(), WindowError> {
        let to = self.bounded(to)?;
        if self.glide_length.is_zero() || to == self.window {
            self.glide = None;
            return self.set_window(to);
        }
        self.glide = Some(Glide::new(self.window, to, self.glide_length));
        Ok(())
    }

    /// The window the view settles on: where a glide under way ends, else the window shown. A jump counts from it, so
    /// one made while another glides ends where it would after the first.
    fn settled(&self) -> Window {
        match self.glide {
            Some(g) if g.holds(self.window) => g.to(),
            _ => self.window,
        }
    }

    /// Moves a glide (a jump, [Self::glide_length]) on by `dt` of wall time, a frame's; whether it goes on, so the next frame
    /// is wanted. A glide stops where something else moved the window: a pan, a zoom, follow. Follow taking the window
    /// over (TL-197) goes on by `dt` too.
    pub fn glide(&mut self, dt: Duration) -> Result<bool, WindowError> {
        if !self.transport.steers() {
            self.take_over.forget();
        }
        let taking = self.take_over.step(dt);
        let Some(mut glide) = self.glide.take().filter(|g| g.holds(self.window)) else {
            return Ok(taking);
        };
        let (w, arrived) = glide.step(&self.clock, dt)?;
        self.set_window(w)?;
        if !arrived {
            glide.shows(self.window);
            self.glide = Some(glide);
        }
        Ok(!arrived || taking)
    }

    /// Whether a glide (a jump, [Self::glide_length]) is under way, or follow takes the window over.
    pub fn gliding(&self) -> bool {
        self.take_over.moves() || self.glide.is_some_and(|g| g.holds(self.window))
    }

    /// The window that shows `span` with the margin of the settings, an instant centred at the current zoom.
    fn fitted(&self, span: MomentSpan) -> Result<Window, WindowError> {
        if span.is_instant() {
            return self.centred_on(span.start());
        }
        let w = self.window_of(span)?;
        let margin = w.span().get() * self.settings.fit_margin();
        let (first, last) = self.clock_range(w.anchor());
        let start = (w.start().get() - margin).max(first.get());
        let end = (w.end().get() + margin).min(last.get());
        Window::new(w.anchor(), FloatSecs::of(start), FloatSecs::of(end - start))
    }

    /// The window showing exactly `span`, anchored at the tick at or below its start; an instant is refused.
    fn window_of(&self, span: MomentSpan) -> Result<Window, WindowError> {
        let anchor = AxisAnchor::new(self.clock.key(), span.start().floor());
        let at = |m| offset_of(anchor, &self.clock, m).ok_or(WindowError::Overflow);
        let start = at(span.start())?;
        Window::new(anchor, start, at(span.end())? - start)
    }

    /// The window of the current zoom with `m` in its middle.
    fn centred_on(&self, m: Moment) -> Result<Window, WindowError> {
        let anchor = AxisAnchor::new(self.clock.key(), m.floor());
        let span = self.settled().span();
        Window::new(anchor, offset_of(anchor, &self.clock, m).ok_or(WindowError::Overflow)? - span / 2.0, span)
    }

    /// The longest span the view shows: the settings' limit, at most the reference clock's whole `i64` range.
    pub fn span_max(&self) -> FloatSecs {
        let range = self.clock_span();
        self.settings.span_max().map_or(range, |m| FloatSecs::of(m.get().min(range.get())))
    }

    /// The time from the reference clock's first tick to its last.
    fn clock_span(&self) -> FloatSecs {
        let (first, last) = self.clock_range(AxisAnchor::new(self.clock.key(), Tick(0)));
        last - first
    }

    /// The time from `anchor` to the reference clock's first and last tick.
    fn clock_range(&self, anchor: AxisAnchor) -> (FloatSecs, FloatSecs) {
        let at = |t| anchor.offset_of(&self.clock, Tick(t)).expect("the anchor is on the view's clock");
        (at(i64::MIN), at(i64::MAX))
    }

    /// Writes the view's reference clock and exact window into `layout`.
    pub fn to_layout(&self, layout: &mut LayoutOwned) {
        layout.reference = Some(ClockRefOwned::of(&self.clock));
        layout.window = Some(SavedWindow {
            anchor: self.window.anchor().tick,
            start_s: self.window.start().get(),
            span_s: self.window.span().get(),
        });
    }

    /// Shows the window `layout` saved, exactly, with no fit margin; a layout without one leaves the window as it is.
    /// Refused when the layout counts another reference clock, or saves a window without naming its clock. A layout saved
    /// before a device restart names the clock by origin and label too: it matches the restarted clock, and its window,
    /// ticks of the old boot, is not shown.
    pub fn apply_layout(&mut self, layout: &LayoutOwned) -> Result<(), WindowError> {
        let Some(w) = layout.window else { return Ok(()) };
        match layout.reference.as_ref().map(|r| (r, r.matches(&self.clock))) {
            None => Err(WindowError::NoReference),
            Some((r, ClockMatch::Other)) => Err(WindowError::ClockMismatch { expected: self.clock.key(), got: r.key }),
            // The device restarted: the saved ticks count the old boot, so the window stays where it is.
            Some((_, ClockMatch::Restarted)) => Ok(()),
            Some((_, ClockMatch::Same)) => {
                let anchor = AxisAnchor::new(self.clock.key(), w.anchor);
                self.set_window(Window::new(anchor, FloatSecs::of(w.start_s), FloatSecs::of(w.span_s))?)
            }
        }
    }

    /// Centres the window on `t`, keeping the zoom. A jump ([Self::glide_length]).
    pub fn centre_on(&mut self, t: Tick) -> Result<(), WindowError> {
        self.centre_on_moment(t.into())
    }

    /// As [Self::centre_on], on an exact place.
    pub fn centre_on_moment(&mut self, m: Moment) -> Result<(), WindowError> {
        self.jump(self.centred_on(m)?)
    }

    /// Puts the cursor on `t` and centres the window there, a jump ([Self::glide_length]).
    pub fn go_to(&mut self, t: Tick) -> Result<(), WindowError> {
        self.go_to_moment(t.into())
    }

    /// As [Self::go_to], to an exact place.
    pub fn go_to_moment(&mut self, m: Moment) -> Result<(), WindowError> {
        self.centre_on_moment(m)?;
        self.set_cursor_moment(Some(m));
        Ok(())
    }

    /// The tick a step along a lane counts from (TL-297): the cursor's where the window holds it, else the window's
    /// middle. While a glide is under way, by the window it ends on, so one step made while another glides goes on from it.
    ///
    /// # Errors
    ///
    /// The window reaches past the clock's ticks.
    pub fn step_from(&self) -> Result<Tick, WindowError> {
        let window = self.settled();
        let shown = window.visible(&self.clock)?;
        match self.cursor().filter(|c| shown.start() <= *c && *c <= shown.end()) {
            Some(c) => Ok(c),
            None => window.tick_at(&self.clock, window.center(), Rounding::NearestEven),
        }
    }

    /// The exact place a step along a lane counts from, as [Self::step_from]. The middle of a window shorter than a tick
    /// is no whole tick, as none need lie in it.
    ///
    /// # Errors
    ///
    /// As [Self::step_from].
    pub fn step_from_moment(&self) -> Result<Moment, WindowError> {
        let window = self.settled();
        if let Some(c) = self.cursor.map(Exact::moment)
            && self.holds(window, MomentSpan::instant(c))?
        {
            return Ok(c);
        }
        let middle = Moment::at(window.tick_at(&self.clock, window.center(), Rounding::NearestEven)?);
        if self.holds(window, MomentSpan::instant(middle))? {
            return Ok(middle);
        }
        moment_at(window.anchor(), &self.clock, window.center()).ok_or(WindowError::Overflow)
    }

    /// Whether `window` shows `span` whole. Whole ticks go by the ticks the window touches, as long as it is a tick long.
    fn holds(&self, window: Window, span: MomentSpan) -> Result<bool, WindowError> {
        let tick = window.anchor().same_clock(&self.clock).ok_or(WindowError::Overflow)?.per_tick;
        if let Some(whole) = span.whole().filter(|_| window.span().get() >= tick) {
            let visible = window.visible(&self.clock)?;
            return Ok(visible.start() <= whole.start() && whole.end() <= visible.end());
        }
        let at = |m| offset_of(window.anchor(), &self.clock, m).ok_or(WindowError::Overflow);
        Ok(window.start().get() <= at(span.start())?.get() && at(span.end())?.get() <= window.end().get())
    }

    /// Selects `item`, which covers `span`, puts the cursor at its start and brings it into view: centred at the
    /// current zoom, or fitted when it is longer than the window: a jump ([Self::glide_length]).
    pub fn focus(&mut self, item: ItemRef, span: TickSpan) -> Result<(), WindowError> {
        self.focus_moment(item, span.into())
    }

    /// As [Self::focus], of an item whose span is exact.
    pub fn focus_moment(&mut self, item: ItemRef, span: MomentSpan) -> Result<(), WindowError> {
        self.bring(span)?;
        self.select(Selection::item(item));
        self.set_cursor_moment(Some(span.start()));
        Ok(())
    }

    /// Puts the cursor at the start of `span` and brings it into view when the window does not hold it whole: centred
    /// at the current zoom, or fitted when it is longer than the window: a jump ([Self::glide_length]). A span in view,
    /// or in the window a glide under way ends on, leaves the window as it is.
    pub fn reveal(&mut self, span: TickSpan) -> Result<(), WindowError> {
        self.reveal_moment(span.into())
    }

    /// As [Self::reveal], of an exact span.
    pub fn reveal_moment(&mut self, span: MomentSpan) -> Result<(), WindowError> {
        if !self.holds(self.settled(), span)? {
            self.bring(span)?;
        }
        self.set_cursor_moment(Some(span.start()));
        Ok(())
    }

    /// Centres the window on `span` at the current zoom, or fits it when it is longer than the window.
    fn bring(&mut self, span: MomentSpan) -> Result<(), WindowError> {
        let now = self.settled().span();
        match self.window_of(span).ok() {
            Some(w) if w.span().get() > now.get() * (1.0 - 2.0 * self.settings.fit_margin()) => self.jump(self.fitted(span)?),
            Some(w) => self.jump(w.with_span(now)?),
            None => self.centre_on_moment(span.start()),
        }
    }

    /// The tick at `along_px` points along the axis from the start edge, rounded by `r`; in a fold, its start.
    pub fn tick_at_px(&self, along_px: f64, vp: Viewport, r: Rounding) -> Result<Tick, WindowError> {
        let s = if self.folds() {
            self.axis(vp)?.offset_at(along_px)
        } else {
            self.window.offset_at_px(along_px, vp)
        };
        self.window.tick_at(&self.clock, s, r)
    }

    /// Points along the axis from the start edge at tick `t`; in a fold, across its band in proportion.
    pub fn px_at_tick(&self, t: Tick, vp: Viewport) -> Result<f64, WindowError> {
        self.px_at_moment(t.into(), vp)
    }

    /// As [Self::px_at_tick], at an exact place.
    pub fn px_at_moment(&self, m: Moment, vp: Viewport) -> Result<f64, WindowError> {
        let s = offset_of(self.window.anchor(), &self.clock, m).ok_or(WindowError::Overflow)?;
        if self.folds() {
            return Ok(self.axis(vp)?.along_clamped(s));
        }
        Ok(self.window.px_at(s, vp))
    }

    /// The ticks the window covers, rounded outward.
    pub fn visible(&self) -> Result<TickSpan, WindowError> {
        self.window.visible(&self.clock)
    }

    /// Sets the cursor; while playing on the view's own clock, play goes on from there. Paused, Stop forgets where the
    /// last play began ([Self::stop_to]).
    ///
    /// The tick it stands at already ([Self::cursor]) leaves its exact place as it is, so a host in whole ticks that gives
    /// back what it read moves nothing; [Self::set_cursor_moment] puts it on the tick itself.
    pub fn set_cursor(&mut self, cursor: Option<Tick>) {
        self.jump_cursor(cursor.map(|t| self.stays_at(t)));
    }

    /// The cursor's place where `t` is its tick, else `t`: what a caller in whole ticks means by it.
    fn stays_at(&self, t: Tick) -> Exact {
        self.cursor.filter(|c| c.tick() == t).unwrap_or(t.into())
    }

    /// As [Self::set_cursor], to an exact place.
    pub fn set_cursor_moment(&mut self, cursor: Option<Moment>) {
        self.jump_cursor(cursor.map(Exact::from));
    }

    fn jump_cursor(&mut self, cursor: Option<Exact>) {
        self.transport.course = None;
        self.transport.from = None;
        self.transport.until = None;
        if self.transport.playing().is_none() {
            self.transport.started = None;
        }
        self.put_cursor(cursor);
    }

    /// Puts the cursor at `t` as the person drags it (a scrub): as [Self::set_cursor], and follow lets go of the window as
    /// for a pan (IX-14), so a window that holds the playhead at its place does not move off under the pointer.
    pub fn scrub(&mut self, t: Tick) {
        self.scrub_moment(t.into());
    }

    /// As [Self::scrub], to an exact place.
    pub fn scrub_moment(&mut self, m: Moment) {
        self.transport.let_go();
        self.set_cursor_moment(Some(m));
    }

    /// Puts the playhead at `to`, in view, and play goes on from there. Paused, follow lets go of the window, so live
    /// data does not take it off the playhead; playing, the window follows the playhead.
    ///
    /// # Errors
    ///
    /// The window could not move to `to`.
    pub fn rewind(&mut self, to: Tick) -> Result<(), WindowError> {
        self.rewind_moment(to.into())
    }

    /// As [Self::rewind], to an exact place.
    ///
    /// # Errors
    ///
    /// As [Self::rewind].
    pub fn rewind_moment(&mut self, to: Moment) -> Result<(), WindowError> {
        if self.transport.playing().is_some() {
            self.set_cursor_moment(Some(to));
        } else {
            self.scrub_moment(to);
        }
        // follow brings the playhead into view itself, over some frames
        if self.transport.steers() {
            self.take_over.forget();
            return Ok(());
        }
        let shown = match to.tick() {
            Some(t) => self.visible()?.contains(t),
            None => self.holds(self.window, MomentSpan::instant(to))?,
        };
        if shown {
            return Ok(());
        }
        self.centre_on_moment(to)
    }

    /// Sets the cursor and shares it; a cursor the map does not reach clears the shared one, as no time of the context
    /// is there. In a place of its own the view shares it only while it leads.
    fn put_cursor(&mut self, cursor: Option<Exact>) {
        self.cursor = cursor;
        if !self.leads() {
            return;
        }
        self.watched = None;
        let out = self.place_out(cursor);
        let play = self.link.as_ref().and_then(|l| self.running(l.id()));
        self.shares_play = play.is_some();
        self.push(|s| {
            s.put_cursor(out);
            s.play = play;
        });
        self.seen(|v| v.cursor = out);
    }

    /// This view's play under way for the context, as view `id` there.
    fn running(&self, id: ViewId) -> Option<RunningPlay> {
        let course = self.transport.course.filter(|_| self.transport.playing().is_some())?;
        let clocks = (&self.clock, self.play_clock.as_ref()?);
        Some(RunningPlay::new(course, clocks, self.through.as_ref(), (self.place_out(self.cursor), id)))
    }

    /// Ends the play this view shares, once it plays no more.
    fn unshare_play(&mut self) {
        if !core::mem::take(&mut self.shares_play) {
            return;
        }
        let Some(id) = self.link.as_ref().map(ViewLink::id) else { return };
        self.push(|s| {
            if s.play.as_ref().is_some_and(|p| p.by() == id) {
                s.play = None;
            }
        });
    }

    /// Whether the cursor is the playhead of a play under way in another view: it moves at each [Self::sync], so the
    /// view draws again.
    pub fn watches_play(&self) -> bool {
        self.watched.as_ref().is_some_and(|play| play.now().moves)
    }

    /// The replay transport (IX-15): playing or paused, the speed, the source of time and follow.
    pub fn transport(&self) -> &Transport {
        &self.transport
    }

    /// Changes the replay transport: play, pause, the J / K / L speed steps, how and where follow holds the playhead.
    pub fn transport_mut(&mut self) -> &mut Transport {
        &mut self.transport
    }

    /// Turns follow on, or off. On, where follow did not hold the view (off or let go), takes the view and shows the
    /// playhead by follow's rule at once, paused too: a view taken back shows what it follows before play or the host
    /// moves it. While playing the window goes there over [Self::glide_length] (TL-197). Where follow holds the view
    /// already, the window stays.
    ///
    /// # Errors
    ///
    /// The window could not move to the cursor; follow is on all the same.
    pub fn set_following(&mut self, on: bool) -> Result<(), WindowError> {
        let took = on && !self.transport.holds();
        self.transport.set_following(on);
        match self.cursor {
            Some(t) if took => self.keep_in_view(t.moment()),
            _ => Ok(()),
        }
    }

    /// What a follow button does: turns follow off while it holds the view, else on, taking a let-go view back
    /// ([Self::set_following]).
    ///
    /// # Errors
    ///
    /// As [Self::set_following].
    pub fn toggle_following(&mut self) -> Result<(), WindowError> {
        self.set_following(!self.transport.holds())
    }

    /// Plays the selection's range again and again until paused (TL-212): from its start forward, from its end when
    /// playing backward. Play keeps its speed; paused, it plays forward in real time. False, changing nothing, when the
    /// selection has no range or an empty one.
    ///
    /// The range is the selection's at each frame ([Self::loop_span]): a selection changed while looping loops the
    /// new range, and one without a range ends the loop, play going on.
    pub fn play_loop(&mut self) -> bool {
        let Some(span) = self.selection.range_moments().filter(|s| !s.is_instant()) else {
            return false;
        };
        let speed = self.transport.playing().unwrap_or(Speed::FORWARD);
        if self.transport.playing().is_none() {
            self.transport.play(speed);
        }
        self.transport.set_looping(true);
        self.set_cursor_moment(Some(if speed.is_reverse() { span.end() } else { span.start() }));
        true
    }

    /// What the loop key and the selection's menu do (TL-212): pauses a loop play, else starts one
    /// ([Self::play_loop]). True when the transport changed.
    pub fn toggle_loop(&mut self) -> bool {
        if self.transport.is_looping() {
            self.pause();
            return true;
        }
        self.play_loop()
    }

    /// The range a loop play loops now (TL-212): the selection's, while the transport loops; none while it does not, or
    /// while the selection has no range or an empty one. A host's player reads it each frame.
    pub fn loop_span(&self) -> Option<TickSpan> {
        self.selection.range().filter(|s| self.loop_moments().is_some() && s.start() < s.end())
    }

    /// The exact ends of [Self::loop_span]: a play on the view's own clock wraps at them.
    pub fn loop_moments(&self) -> Option<MomentSpan> {
        let looping = self.transport.is_looping() && self.transport.playing().is_some();
        self.selection.range_moments().filter(|s| looping && !s.is_instant())
    }

    /// Where a play at `t` goes next within its loop: `t` itself inside it, else the end it plays from.
    fn held_to_loop(&self, t: Exact) -> Exact {
        let reverse = self.transport.playing().is_some_and(Speed::is_reverse);
        let at = t.moment();
        match self.loop_moments() {
            Some(l) if !reverse && (at < l.start() || at >= l.end()) => l.start().into(),
            Some(l) if reverse && (at <= l.start() || at > l.end()) => l.end().into(),
            _ => t,
        }
    }

    /// Where a host's player at `t` goes next while looping (TL-212), none where it plays on: playing forward, the
    /// loop's start once `t` reaches its end or lies before its start; playing backward, its end once `t` reaches its
    /// start or lies past its end. A host that plays its own sound seeks there.
    pub fn loop_seek(&self, t: Tick) -> Option<Tick> {
        let span = self.loop_span()?;
        let reverse = self.transport.playing().is_some_and(Speed::is_reverse);
        match reverse {
            false if t < span.start() || t >= span.end() => Some(span.start()),
            true if t <= span.start() || t > span.end() => Some(span.end()),
            _ => None,
        }
    }

    /// Where Stop puts the playhead back (TL-237): where the last play began, or where the person last put the cursor
    /// while it played. None before any play, and once the person puts the cursor while paused.
    pub fn stop_to(&self) -> Option<Tick> {
        self.transport.started.map(Exact::tick)
    }

    /// The exact place of [Self::stop_to].
    pub fn stop_to_moment(&self) -> Option<Moment> {
        self.transport.started.map(Exact::moment)
    }

    /// Stop (TL-237): pauses, a loop play too, and puts the playhead back where the last play began
    /// ([Self::stop_to]), bringing it into view where the window does not show it. True when the transport or the
    /// cursor changed.
    ///
    /// # Errors
    ///
    /// The window could not move to the play start; the transport is paused and the cursor there all the same.
    pub fn stop(&mut self) -> Result<bool, WindowError> {
        let played = self.transport.playing().is_some();
        self.pause();
        let Some(t) = self.transport.started.filter(|&t| self.cursor != Some(t)) else {
            return Ok(played);
        };
        self.put_cursor(Some(t));
        if !self.holds(self.window, MomentSpan::instant(t.moment()))? {
            self.keep_in_view(t.moment())?;
        }
        Ok(true)
    }

    /// Ends a loop play whose selection lost its range, play going on.
    fn end_lost_loop(&mut self) {
        if self.transport.is_looping() && self.loop_moments().is_none() {
            self.transport.set_looping(false);
        }
    }

    /// Moves the playhead by `clock` while playing on the view's own clock ([PlaySource::Own]), stopping at the ends of
    /// `stop` (a run's extent) or of the reference clock, and keeps it in view by follow. True when the playhead moved.
    ///
    /// The first call after play starts or changes takes the clock's time and the playhead as its origin, so time
    /// before it does not count. A play forward from the end of `stop` starts at its start, a play back at its end.
    /// Without a cursor, a play forward starts at the window's start and a play back at its end. While looping
    /// ([Self::play_loop]) the playhead wraps within [Self::loop_span] in place of stopping. A play to a stretch's end
    /// ([Self::play_stretch]) stops there.
    ///
    /// Linked, the play is shared ([Shared::play]): the other views go on by the same formula at their own frames,
    /// however seldom this one is called.
    pub fn advance(&mut self, clock: &Arc<dyn PlayClock>, stop: Option<TickSpan>) -> Result<bool, WindowError> {
        self.end_lost_loop();
        let Some(speed) = self.transport.playing() else {
            self.unshare_play();
            return Ok(false);
        };
        if self.transport.source() != PlaySource::Own {
            if self.transport.course.is_none() {
                // the host holds the playhead, as while its sound device opens
                self.unshare_play();
            }
            return Ok(false);
        }
        let now = clock.now();
        self.play_clock = Some(Arc::clone(clock));
        let loops = self.loop_moments();
        let Some(mut course) = self.transport.course else {
            let t = self.play_start(speed.is_reverse(), stop)?;
            let t = self.held_to_loop(t);
            self.transport.started = Some(*self.transport.from.get_or_insert(t));
            let moved = self.cursor != Some(t);
            self.aim(t);
            let stop = self.stop_of(speed, stop);
            self.transport.course = Some(Course { from: t, since: now, speed, loops, stop });
            self.place_playhead(t)?;
            return Ok(moved);
        };
        if course.loops != loops {
            // from where the old loop stands, into the new one
            let t = course.stand(&self.clock, now).at;
            course = Course { from: self.held_to_loop(t), since: now, loops, ..course };
        }
        course.stop = self.stop_of(speed, stop);
        self.transport.course = Some(course);
        let stand = course.stand(&self.clock, now);
        let moved = self.cursor != Some(stand.at);
        if stand.ended {
            self.end_play(stand.at)?;
        } else {
            self.place_playhead(stand.at)?;
        }
        Ok(moved)
    }

    /// Puts the playhead at `t`, the end of play, and pauses.
    fn end_play(&mut self, t: Exact) -> Result<(), WindowError> {
        self.transport.course = None;
        let placed = self.place_playhead(t);
        self.pause();
        placed
    }

    /// Pauses where the playhead stands, for the views linked to this one too: at once, not at this view's next frame.
    pub fn pause(&mut self) {
        self.transport.pause();
        self.unshare_play();
    }

    /// Where a play at `speed` ends: at the end of its recorded stretch or of `run`, whichever comes first.
    fn stop_of(&self, speed: Speed, run: Option<TickSpan>) -> Option<Tick> {
        let until = self.transport.until;
        if speed.is_reverse() {
            until.into_iter().chain(run.map(|r| r.start())).max()
        } else {
            until.into_iter().chain(run.map(|r| r.end())).min()
        }
    }

    /// Where a play starts: the cursor, else the window's edge it plays from; from an end of `stop` it plays away from,
    /// the other end.
    fn play_start(&self, reverse: bool, stop: Option<TickSpan>) -> Result<Exact, WindowError> {
        let t = self.stands_at(reverse)?;
        let at = t.moment();
        Ok(match stop {
            Some(s) if !reverse && at >= Moment::at(s.end()) => s.start().into(),
            Some(s) if reverse && at <= Moment::at(s.start()) => s.end().into(),
            _ => t,
        })
    }

    /// Puts the playhead (the cursor) at `t` from the host's player ([PlaySource::Host]), such as the app's audio
    /// position, and keeps it in view by follow while the transport plays. On the view's own clock it is a seek: play
    /// goes on from `t`. The tick the cursor stands at already leaves its exact place, as [Self::set_cursor].
    pub fn drive(&mut self, t: Tick) -> Result<(), WindowError> {
        self.driven_to(self.stays_at(t))
    }

    /// As [Self::drive], to an exact place: a player that stands still at one. A player that runs gives ticks of its
    /// media clock through [Self::drive_by].
    ///
    /// # Errors
    ///
    /// As [Self::drive].
    pub fn drive_moment(&mut self, t: Moment) -> Result<(), WindowError> {
        self.driven_to(t.into())
    }

    fn driven_to(&mut self, t: Exact) -> Result<(), WindowError> {
        self.end_lost_loop();
        self.transport.course = None;
        self.place_playhead(t)
    }

    /// Puts the playhead at `t` as [Self::drive] does, for a player whose position goes on by `clock` at the
    /// transport's speed: the views linked to this one go on from `t` by it until the next call, never past `end`,
    /// where the player ends, nor a recorded stretch's end it plays to.
    ///
    /// # Errors
    ///
    /// As [Self::drive].
    pub fn drive_by(&mut self, clock: &Arc<dyn PlayClock>, t: Tick, end: Option<TickSpan>) -> Result<(), WindowError> {
        self.share_drive(clock, t.into(), end);
        self.place_playhead(self.stays_at(t))
    }

    /// As [Self::drive_by], from an exact place: a player below real time stands between two ticks (TL-397). At a whole
    /// tick it is [Self::drive_by].
    ///
    /// # Errors
    ///
    /// As [Self::drive].
    pub fn drive_by_moment(&mut self, clock: &Arc<dyn PlayClock>, m: Moment, end: Option<TickSpan>) -> Result<(), WindowError> {
        if let Some(t) = m.tick() {
            return self.drive_by(clock, t, end);
        }
        self.share_drive(clock, m.into(), end);
        self.place_playhead(m.into())
    }

    /// The play of the host's player from `from` on by `clock`, for the views linked to this one.
    fn share_drive(&mut self, clock: &Arc<dyn PlayClock>, from: Exact, end: Option<TickSpan>) {
        self.end_lost_loop();
        self.play_clock = Some(Arc::clone(clock));
        self.transport.course = self.transport.playing().map(|speed| Course {
            from,
            since: clock.now(),
            speed,
            loops: self.loop_moments(),
            stop: self.stop_of(speed, end),
        });
    }

    /// Keeps the host's follow time `t` in view (TL-140), such as the newest tick of live data: while follow is on and
    /// not let go, playing or not, the window moves so `t` stands at the follow place ([Follow::Place]) or turns a
    /// page when `t` leaves it ([Follow::Page]). The cursor stays; [Self::drive] moves the playhead instead.
    pub fn follow_to(&mut self, t: Tick) -> Result<(), WindowError> {
        if !self.transport.holds() {
            return Ok(());
        }
        self.transport.hosted = true;
        self.keep_in_view(t.into())
    }

    /// The cursor at `t` as the playhead, and the window following it.
    fn place_playhead(&mut self, t: Exact) -> Result<(), WindowError> {
        if self.transport.playing().is_some() {
            self.transport.started = Some(*self.transport.from.get_or_insert(self.cursor.unwrap_or(t)));
        }
        self.put_cursor(Some(t));
        if !self.transport.steers() {
            return Ok(());
        }
        self.keep_in_view(t.moment())
    }

    /// The window moved by follow's rule so it shows `t`.
    fn keep_in_view(&mut self, t: Moment) -> Result<(), WindowError> {
        let reverse = self.transport.playing().is_some_and(|s| s.is_reverse());
        let w = self.window;
        let s = offset_of(w.anchor(), &self.clock, t).ok_or(WindowError::Overflow)?;
        let span = w.span();
        let next = match self.transport.follow() {
            Follow::Place => {
                let start = s - span * self.transport.follow_place();
                if self.transport.steers() {
                    let off = self.take_over.off(w, start, self.glide_length);
                    Window::new(w.anchor(), start + off, span)?
                } else {
                    Window::new(w.anchor(), start, span)?
                }
            }
            Follow::Page if s.get() >= w.start().get() && s.get() <= w.end().get() => return Ok(()),
            Follow::Page if reverse => Window::new(w.anchor(), s + span * FOLLOW_PAGE_LEAD - span, span)?,
            Follow::Page => Window::new(w.anchor(), s - span * FOLLOW_PAGE_LEAD, span)?,
            Follow::Sweep => {
                self.sweep_page = Some(self.sweep_page_at(s, span)?);
                Window::new(w.anchor(), s - span, span)?
            }
        };
        self.set_window(next)
    }

    /// Sets the hovered item.
    ///
    /// Linked, the context keeps who hovers: `None` clears the shared hover only when this view set it, so a view
    /// the pointer is not over never clears another's, and shows it after.
    pub fn set_hover(&mut self, hover: Option<ItemRef>) {
        self.hover = match &mut self.link {
            Some(l) => l.set_hover(hover),
            None => hover,
        };
    }

    /// Sets the clocks of the lanes shown that are not the view's: [Self::free_moment] goes by the finest of them. The
    /// widget sets them each frame.
    pub fn set_fine_clocks(&mut self, clocks: &Arc<Vec<FineClock>>) {
        if !Arc::ptr_eq(&self.fine_clocks, clocks) {
            self.fine_clocks = Arc::clone(clocks);
        }
    }

    /// The place at `offset` from the window's anchor, as fine as the float tells: what a snap looks around (TL-156), as no
    /// clock shown may have a tick there. [Self::free_moment] gives the one a cursor stands on.
    ///
    /// # Errors
    ///
    /// The offset lies past the clock's ticks.
    pub fn moment_at(&self, offset: FloatSecs) -> Result<Moment, WindowError> {
        moment_at(self.window.anchor(), &self.clock, offset).ok_or(WindowError::Overflow)
    }

    /// Where the pointer puts the cursor at `offset` from the window's anchor, one point being `per_px`: on the nearest
    /// tick of the finest clock shown that the zoom tells apart, as [free_moment] says; the nearest tick of the view's
    /// clock while it shows no finer one.
    ///
    /// # Errors
    ///
    /// The offset lies past the clock's ticks.
    pub fn free_moment(&self, offset: FloatSecs, per_px: FloatSecs) -> Result<Moment, WindowError> {
        free_moment(&self.clock, self.window.anchor(), (offset, per_px), &self.fine_clocks).ok_or(WindowError::Overflow)
    }

    /// Sets the time under the pointer as the pointer moves over the view, None as it leaves (IX-1).
    ///
    /// Linked, the context keeps who skims, as for [Self::set_hover]: `None` clears the shared skim only when this view
    /// set it.
    ///
    /// Linked through a map, a time the map does not reach clears this view's shared skim and stays this view's own.
    pub fn set_skim(&mut self, at: Option<Tick>) {
        self.put_skim(at.map(Exact::from));
    }

    /// As [Self::set_skim], at an exact place.
    pub fn set_skim_moment(&mut self, at: Option<Moment>) {
        self.put_skim(at.map(Exact::from));
    }

    fn put_skim(&mut self, at: Option<Exact>) {
        let out = self.place_out(at);
        let (own, after) = match &mut self.link {
            Some(l) => (Some(l.id()), l.put_skim(out)),
            None => (None, at.map(|at| (at, None))),
        };
        if self.through.is_none() {
            self.skim = after;
            return;
        }
        self.seen(|v| v.skim = after);
        let (other, off) = self.place_in(after.map(|(at, _)| at));
        self.skim = match at {
            Some(at) => Some((at, own)),
            None => other.map(|at| (at, after.and_then(|(_, by)| by))),
        };
        self.off.skim = at.is_none() && off;
    }

    /// Drops the selected and the hovered item `keep` refuses, here and, linked, in the context: the host's hook after
    /// the store dropped items from memory. The range stays. True when anything went.
    ///
    /// `keep` is called for each item once here, and again under the context's lock: it must not call the context.
    pub fn retain_items(&mut self, mut keep: impl FnMut(&ItemRef) -> bool) -> bool {
        let mut changed = self.selection.retain(&mut keep);
        if self.hover.is_some_and(|h| !keep(&h)) {
            self.hover = None;
            changed = true;
        }
        self.push(|s| {
            s.retain_items(&mut keep);
        });
        changed
    }

    /// What the readouts of the selected range keep while an end of it is dragged, so that their digits and unit stay in
    /// place (TL-201): for the ruler's input.
    pub fn held_extent(&self) -> HeldExtent {
        self.held_extent
    }

    /// What the readout of the window's width keeps while it zooms (TL-201).
    pub(crate) fn held_width(&self) -> HeldLength {
        self.held_width
    }

    /// The time a point of the screen covers, as far as a view without a screen knows: a thousandth of the window, which
    /// a lane of about that many points tells apart. The readout bar's digits go by it.
    pub(crate) fn readout_point(&self) -> f64 {
        self.window.span().get() / READOUT_POINTS
    }

    /// The length of `span` as the readouts take it: a range of whole ticks down to the clock's tick; one that ends
    /// between ticks to what [Self::readout_point] tells apart. None past `i128`.
    pub(crate) fn extent_of(&self, g: &Grid, span: MomentSpan) -> Option<Extent> {
        match span.whole() {
            Some(s) => {
                let units = g.units(g.sub(g.tick(s.end()), g.tick(s.start())))?;
                Some(Extent { units, per_s: g.per_s(), decimals: g.digits(), rounded: false })
            }
            None => Extent::of(g, span.length().ok()?, Some(self.readout_point())),
        }
    }

    /// Takes the selected range into its readouts; without a range they start anew.
    fn measure_extent(&mut self) {
        let extent = Grid::of(&self.clock).zip(self.selection.range_moments()).and_then(|(g, s)| self.extent_of(&g, s));
        match extent {
            Some(e) => self.held_extent.measure_exact(e),
            None => self.held_extent = HeldExtent::default(),
        }
    }

    /// Takes the window's width into its readout.
    fn measure_width(&mut self) {
        let _ = self.held_width.show(self.window.span(), WIDTH_DIGITS);
    }

    /// Sets the selection.
    pub fn select(&mut self, selection: Selection) {
        let out = self.selection_out(&selection);
        let range = out.range_moments();
        self.selection = selection;
        self.measure_extent();
        self.push(|s| s.selection = out);
        self.seen(|v| v.range = range);
    }

    /// Pins the view to its own window, or unpins it to follow the context's again.
    pub fn set_pinned(&mut self, pinned: bool) {
        let was = self.pinned;
        self.pinned = pinned;
        if was
            && !pinned
            && self.shares_window()
            && let Some(l) = &self.link
        {
            if let Some(w) = l.context().get().1.window {
                self.take_window(w);
            } else {
                self.push_window(self.window);
            }
        }
    }

    /// Links the view to `ctx`, replacing a link it had. The context's state wins where it has one; a context
    /// nobody changed yet takes the view's.
    pub fn link(&mut self, ctx: &ViewContext) -> Result<(), LinkError> {
        if ctx.clock() != self.clock.key() {
            return Err(LinkError::ClockMismatch { view: self.clock.key(), context: ctx.clock() });
        }
        self.join(ctx, None);
        Ok(())
    }

    /// Links the view to `ctx`, a context on clock `context`, through `map` from the view's reference clock to it
    /// (API-7), replacing a link it had: the view keeps its own clock, and the cursor, the skim, the selection's range
    /// and the window cross the map both ways. Items and tracks cross as they are. The context's state wins as in
    /// [Self::link].
    ///
    /// A time of the context the map does not reach shows as off the view ([Self::off_map]): no cursor, the view's
    /// own window kept; it is never moved to the map's edge. A time of this view the map does not reach clears the
    /// shared cursor or skim, and a window or a range there is not shared.
    ///
    /// The map comes from a store's clock graph ([ClockGraph::route](eventfull_store::ClockGraph::route)) or from
    /// segments set by hand ([ClockMap::new], [ClockMap::with_manual]).
    ///
    /// # Errors
    ///
    /// `context` is not the context's clock, the map runs between other clocks, or it does not invert.
    pub fn link_through(&mut self, ctx: &ViewContext, context: &Clock, map: ClockMap) -> Result<(), LinkError> {
        if context.key() != ctx.clock() {
            return Err(LinkError::ContextClock { given: context.key(), context: ctx.clock() });
        }
        if map.from() != self.clock.key() || map.to() != ctx.clock() {
            return Err(LinkError::MapClocks { from: map.from(), to: map.to() });
        }
        let back = map.inverse().map_err(LinkError::Map)?;
        self.join(ctx, Some(Through::new(context.clone(), map, back)));
        Ok(())
    }

    /// Links to `ctx`, through a map or on its clock.
    fn join(&mut self, ctx: &ViewContext, through: Option<Through>) {
        let (link, version, shared) = ViewLink::joined(ctx);
        let id = link.id();
        self.link = Some(link);
        self.through = through.map(Arc::new);
        self.seen = None;
        self.watched = None;
        self.off = OffMap::default();
        if version == 0 {
            let mine = self.shared(id);
            let seen = Seen {
                cursor: mine.cursor_place(),
                skim: mine.skimmed(),
                range: mine.selection.range_moments(),
                window: mine.window,
            };
            self.seen = self.through.is_some().then_some(seen);
            self.shares_play = mine.play.is_some();
            self.push(|s| *s = mine);
        } else {
            let has_window = shared.window.is_some();
            let led = shared.lead.is_some();
            // a view in a place of its own starts where the context is
            self.adopt(shared, true);
            if self.own_place && !led {
                self.lead();
            } else if self.shares_window() && !has_window {
                self.push_window(self.window);
            }
        }
    }

    /// Ends the link; the view keeps what it shows, and the context drops the hover this view set.
    pub fn unlink(&mut self) {
        self.link = None;
        self.through = None;
        self.seen = None;
        self.shares_play = false;
        self.watched = None;
        self.off = OffMap::default();
    }

    /// What the context holds that this view's map does not reach (API-7): shown as off the view. Nothing on the
    /// context's own clock.
    pub fn off_map(&self) -> OffMap {
        self.off
    }

    /// Takes in what others changed in the context since the last call; true when anything did, so the widget
    /// repaints.
    pub fn sync(&mut self) -> bool {
        let taken = self.link.as_mut().and_then(ViewLink::take);
        let changed = taken.is_some();
        if let Some(shared) = taken {
            let leads = !self.own_place || self.link.as_ref().is_some_and(|l| shared.lead == Some(l.id()));
            self.adopt(shared, leads);
        }
        self.watch() || changed
    }

    /// Moves the cursor on with the play of another view; true when it moved.
    fn watch(&mut self) -> bool {
        let Some(play) = &self.watched else { return false };
        let (cursor, off) = self.place_in(play.place().0);
        self.off.cursor = off;
        core::mem::replace(&mut self.cursor, cursor) != cursor
    }

    /// Takes in the context's state `s`, its cursor and window only for a view that `leads` or shares them. Through a
    /// map, a time the context still holds as this view last saw it keeps this view's own value, so a round trip
    /// through the map never moves it by a rounding.
    fn adopt(&mut self, s: Shared, leads: bool) {
        let seen = self.seen.clone();
        // without a map, or at the link, every time is new
        let fresh = seen.is_none();
        let seen = seen.unwrap_or_default();
        // a watched play moved the cursor on from where the context holds it
        let watched = core::mem::take(&mut self.watched).is_some();
        let (shared_cursor, shared_skim) = (s.cursor_place(), s.skimmed());
        if leads && (fresh || watched || seen.cursor != shared_cursor) {
            let (cursor, off) = self.place_in(shared_cursor);
            if self.cursor != cursor {
                self.transport.course = None;
                self.transport.until = None;
            }
            self.cursor = cursor;
            self.off.cursor = off;
        }
        if leads {
            let mine = self.link.as_ref().map(ViewLink::id);
            self.watched = s.play.filter(|p| p.holds(shared_cursor) && Some(p.by()) != mine);
        }
        self.hover = s.hover.map(|h| h.item);
        self.highlight = s.highlight;
        if fresh || seen.skim != shared_skim {
            let (at, off) = self.place_in(shared_skim.map(|(at, _)| at));
            self.skim = shared_skim.zip(at).map(|((_, by), at)| (at, by));
            self.off.skim = off;
        }
        let range = s.selection.range_moments();
        if self.through.is_none() {
            self.selection = s.selection;
        } else if fresh || seen.range != range {
            let (own, off) = self.span_in(range);
            self.selection = s.selection.crossed(own);
            self.off.range = off;
        } else {
            self.selection = s.selection.crossed(self.selection.range().zip(self.selection.range_moments()));
        }
        self.measure_extent();
        if !self.pinned
            && (leads || s.windows_linked)
            && (fresh || seen.window != s.window)
            && let Some(w) = s.window
        {
            self.take_window(w);
        }
        if self.through.is_some() {
            self.seen = Some(Seen {
                cursor: shared_cursor,
                skim: shared_skim,
                range,
                window: s.window,
            });
        }
    }

    /// Shows a window another view or the host set, inside this view's limits, without pushing it back: views with
    /// other limits then each keep their own fit of it. A window this view cannot show leaves its own as it was, as
    /// does one whose middle the map does not reach.
    fn take_window(&mut self, w: Window) {
        let own = match &self.through {
            Some(th) => th.window_in(&self.clock, w),
            None => Some(w),
        };
        self.seen(|v| v.window = Some(w));
        self.off.window = own.is_none();
        if let Some(Ok(own)) = own.map(|w| self.bounded(w)) {
            self.window = own;
            self.measure_width();
        }
    }

    /// This view's state for the context, through the map when linked through one.
    fn shared(&self, id: ViewId) -> Shared {
        let mut shared = Shared {
            play: self.running(id),
            hover: self.hover.map(|item| Hover { item, by: Some(id) }),
            selection: self.selection_out(&self.selection),
            window: (!self.pinned).then_some(self.window).and_then(|w| self.window_out(w)),
            highlight: self.highlight.clone(),
            lead: self.own_place.then_some(id),
            ..Shared::default()
        };
        shared.put_cursor(self.place_out(self.cursor));
        shared.put_skim(self.place_out(self.skim.map(|(at, _)| at)).map(|at| (at, Some(id))));
        shared
    }

    /// `t` on the context's clock: through the map, none where it does not reach.
    fn place_out(&self, t: Option<Exact>) -> Option<Exact> {
        match &self.through {
            Some(th) => t.and_then(|t| th.place_out(t)),
            None => t,
        }
    }

    /// `t` of the context's clock on this view's, and whether the map does not reach it.
    fn place_in(&self, t: Option<Exact>) -> (Option<Exact>, bool) {
        match (&self.through, t) {
            (Some(th), Some(t)) => th.place_in(t).map_or((None, true), |t| (Some(t), false)),
            (_, t) => (t, false),
        }
    }

    /// A range of the context's clock on this view's, in whole ticks and exactly, and whether the map does not reach an end
    /// of it.
    fn span_in(&self, s: Option<MomentSpan>) -> (Option<(TickSpan, MomentSpan)>, bool) {
        match (&self.through, s) {
            (Some(th), Some(s)) => th.span_in(s).map_or((None, true), |s| (Some(s), false)),
            (_, s) => (s.map(|s| (s.ticks(), s)), false),
        }
    }

    /// `w` on the context's clock: through the map, none where it does not reach the window's middle.
    fn window_out(&self, w: Window) -> Option<Window> {
        match &self.through {
            Some(th) => th.window_out(&self.clock, w),
            None => Some(w),
        }
    }

    /// `selection` on the context's clock: through the map, its range crossed, or none where the map does not reach
    /// an end of it.
    fn selection_out(&self, selection: &Selection) -> Selection {
        match &self.through {
            Some(th) => selection.crossed(selection.range_moments().and_then(|r| th.span_out(r))),
            None => selection.clone(),
        }
    }

    /// Changes what this view last saw of the context, while linked through a map.
    fn seen(&mut self, f: impl FnOnce(&mut Seen)) {
        if let Some(seen) = &mut self.seen {
            f(seen);
        }
    }

    fn push(&mut self, f: impl FnOnce(&mut Shared)) {
        if let Some(l) = &mut self.link {
            l.push(f);
        }
    }
}
