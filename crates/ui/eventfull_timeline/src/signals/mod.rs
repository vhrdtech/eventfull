//! Digital signals as lanes (TL-394): [SignalLane], a view lane of one or more signals.
//!
//! An app registers one with [Timeline::set_view](crate::widget::Timeline::set_view) to pick signals of a bank or of a
//! series of bits, in an order of its own, several in one lane or one each, in groups of lanes that fold
//! ([SignalLane::in_scope]). A bank none of whose signals an app picked gets lanes by itself.

mod runs;

use std::fmt;
use std::sync::Arc;

use egui::{Align2, Ui};
use eventfull_core::{RunId, TrackId};
use eventfull_signal::{Alphabet, GapCause, LevelsBuf, MemorySignal, SignalInfo, SignalRead};
use eventfull_signal_view::{
    LogicLane, LogicRow, LogicScratch, LogicView, ROW_GAP_PX, Told, ValueStyle, WIRE_ROW_MAX_PX, at_tick, neighbours,
};
use eventfull_time::{Clock, ClockKey, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_view::jump::{Neighbours, STOP_GAP_PX};
use eventfull_view::time_text::{clock_time, duration_on};
use eventfull_view::{Orientation, TimeAxis, ViewState};
use exact_units::Count;

pub use runs::SignalRuns;
pub(crate) use runs::{NotOpen, OpenMark};

use crate::lane_view::{LaneView, ViewAt, ViewCx, ViewHit, ViewPlace};
use crate::logic;
use crate::theme::Theme;

/// Least size of a signal lane across, in points: its name in the head has room.
const LANE_PX_MIN: f32 = 24.0;
/// Size of a signal lane across while time runs down, in points.
const COLUMN_PX: f32 = 56.0;
/// Points off the lane's edges.
const PAD_PX: f32 = 4.0;

/// Which signal of the open project a row shows.
///
/// Its run is read from the store as it is now, also while it is written.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SignalSource {
    /// A signal of a bank.
    Bank {
        /// The bank's track.
        track: TrackId,
        /// The run; none for the newest one shown.
        run: Option<RunId>,
        /// The signal's number in the bank.
        signal: u32,
    },
    /// Channels of a series of bits.
    Series {
        /// The series' track.
        track: TrackId,
        /// The run; none for the one the track's lane shows.
        run: Option<RunId>,
        /// The channels that are its wires, the lowest wire first; empty for all of them.
        wires: Vec<u32>,
    },
}

impl SignalSource {
    /// Signal `signal` of bank `track`, in the newest run shown.
    pub fn bank(track: TrackId, signal: u32) -> Self {
        Self::Bank { track, run: None, signal }
    }

    /// The `wires` of the series of bits `track`, in the run its lane shows.
    pub fn series(track: TrackId, wires: impl Into<Vec<u32>>) -> Self {
        Self::Series { track, run: None, wires: wires.into() }
    }

    /// Its track.
    pub fn track(&self) -> TrackId {
        match self {
            Self::Bank { track, .. } | Self::Series { track, .. } => *track,
        }
    }

    /// The run it names; None for the one shown.
    pub fn run(&self) -> Option<RunId> {
        match self {
            Self::Bank { run, .. } | Self::Series { run, .. } => *run,
        }
    }
}

/// Where a row's signal comes from.
enum Of {
    /// The store, in the state it was opened in last.
    Store {
        source: SignalSource,
        mark: Option<OpenMark>,
        problem: Option<NotOpen>,
    },
    /// The app.
    Given,
}

/// A lane of digital signals, one under the other.
pub struct SignalLane {
    name: String,
    of: Vec<Of>,
    /// The sources of the rows that have one
    sources: Vec<SignalSource>,
    rows: Vec<LogicRow>,
    place: ViewPlace,
    scope: Vec<String>,
    /// The other names its signal has
    others: Vec<String>,
    lane: LogicLane,
    scratch: LogicScratch,
}

impl fmt::Debug for SignalLane {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { name, sources, scope, .. } = self;
        f.debug_struct("SignalLane")
            .field("name", name)
            .field("scope", scope)
            .field("sources", sources)
            .finish_non_exhaustive()
    }
}

/// A signal of which nothing is told: what a row shows until its own is open.
fn nothing(onto: ClockKey) -> Arc<dyn SignalRead> {
    let info = SignalInfo {
        width: Count::new(1),
        alphabet: Alphabet::Two,
        clock: onto,
        early: Ticks(0),
    };
    Arc::new(MemorySignal::new(info).expect("one wire is a valid width"))
}

impl SignalLane {
    /// A lane called `name` without a row.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            of: Vec::new(),
            sources: Vec::new(),
            rows: Vec::new(),
            place: ViewPlace::default(),
            scope: Vec::new(),
            others: Vec::new(),
            lane: LogicLane::default(),
            scratch: LogicScratch::default(),
        }
    }

    /// With a row `name` of the signal `source` names, its values written in `style`.
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, source: SignalSource, style: ValueStyle) -> Self {
        self.sources.push(source.clone());
        self.of.push(Of::Store { source, mark: None, problem: None });
        self.rows.push(LogicRow::new(nothing(ClockKey(0)), name, style));
        self
    }

    /// With a row `name` of a signal the app reads itself; it counts the clock of the lane's group.
    #[must_use]
    pub fn with_signal(mut self, name: impl Into<String>, signal: Arc<dyn SignalRead>, style: ValueStyle) -> Self {
        self.of.push(Of::Given);
        self.rows.push(LogicRow::new(signal, name, style));
        self
    }

    /// In the group of lanes `path`, the outermost first: a scope, which folds. Lanes of one path share the group.
    #[must_use]
    pub fn in_scope(mut self, path: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.scope = path.into_iter().map(Into::into).collect();
        self
    }

    /// With the other names its signal has, for its card.
    #[must_use]
    pub fn also_called(mut self, names: Vec<String>) -> Self {
        self.others = names;
        self
    }

    /// Where it goes while the layout says nothing of it.
    #[must_use]
    pub fn placed(mut self, place: ViewPlace) -> Self {
        self.place = place;
        self
    }

    /// The signal of row `row` told further or anew: what its reader tells from now on. Only for a row
    /// [Self::with_signal] made.
    pub fn follow(&mut self, row: usize, signal: Arc<dyn SignalRead>) {
        if matches!(self.of.get(row), Some(Of::Given))
            && let Some(r) = self.rows.get_mut(row)
        {
            r.follow(signal);
        }
    }

    /// Writes the values of row `row` in `style` from now on.
    pub fn set_style(&mut self, row: usize, style: ValueStyle) {
        if let Some(r) = self.rows.get_mut(row) {
            r.set_style(style);
        }
    }

    /// What it drew last.
    pub fn lane(&self) -> &LogicLane {
        &self.lane
    }

    /// Takes the rows' signals as their runs are now.
    fn renew(&mut self, cx: &ViewCx<'_>, onto: ClockKey) {
        let from = (cx.store, cx.tracks);
        for (of, row) in self.of.iter_mut().zip(&mut self.rows) {
            let Of::Store { source, mark, problem } = of else { continue };
            let now = cx.signals.mark(from, source, onto);
            if now.is_some() && now == *mark {
                continue;
            }
            match cx.signals.open(from, source, onto) {
                Ok(signal) => {
                    if !now.zip(*mark).is_some_and(|(now, before)| now.keeps(before)) {
                        row.forget();
                    }
                    row.follow(signal);
                    *problem = None;
                }
                Err(e) => {
                    if problem.as_ref() != Some(&e) {
                        row.follow(nothing(onto));
                        row.forget();
                    }
                    *problem = Some(e);
                }
            }
            *mark = now;
        }
    }

    /// What lies at `at` of row `i`, in words.
    fn words(&self, i: usize, tick: Tick, clock: &Clock) -> Option<ViewHit> {
        let row = self.rows.get(i)?;
        let signal = row.signal();
        let mut levels = LevelsBuf::default();
        let mut lines = Vec::new();
        let mut span = None;
        match at_tick(&**signal, tick, &mut levels) {
            Ok(Told::Level { since, early }) => {
                let mut value = String::new();
                // a String takes every text
                row.style().write(&mut value, levels.levels(), signal.info().width.get()).unwrap_or_default();
                lines.push(format!("{value}{}", meaning(&value, row.is_bus())));
                if let Some(since) = since {
                    lines.push(format!("since {}", clock_time(clock, since, None)));
                    if early.0 > 0 {
                        lines.push(format!("changed up to {} before that", duration_on(clock, i128::from(early.0))));
                    }
                    // the whole stretch of the level: what a click selects
                    let next = neighbours(&**signal, tick, Ticks(1)).ok().and_then(|n| n.after);
                    span = TickSpan::new(since, next.unwrap_or(signal.known_to()).max(tick));
                }
            }
            Ok(Told::Gap { span: gap, cause }) => {
                lines.push(format!("not known: {}", why(cause)));
                span = Some(gap);
            }
            Ok(Told::NotYet) => lines.push("not told so far yet".to_owned()),
            Ok(Told::Ended) => lines.push("the signal ended before".to_owned()),
            Err(e) => lines.push(format!("not read: {e}")),
        }
        if !self.others.is_empty() {
            lines.push(format!("also {}", self.others.join(", ")));
        }
        let mut title = String::new();
        for part in &self.scope {
            title.push_str(part);
            title.push('.');
        }
        title.push_str(row.name());
        Some(ViewHit { span, items: Vec::new(), title, lines })
    }
}

/// What a single wire's letter stands for, after it.
fn meaning(value: &str, is_bus: bool) -> &'static str {
    match value {
        _ if is_bus => "",
        "Z" => ", not driven",
        "X" => ", unknown",
        "U" => ", never set",
        "W" => ", unknown, weakly driven",
        "L" => ", a weak 0",
        "H" => ", a weak 1",
        "-" => ", any level",
        _ => "",
    }
}

/// Why a signal is not known, in words.
fn why(cause: GapCause) -> &'static str {
    match cause {
        GapCause::NotStarted => "the signal had not begun",
        GapCause::NotRecorded => "nothing was recorded",
        GapCause::Damaged => "the data is damaged",
        GapCause::Dropped => "the data was dropped",
        _ => "the data was lost",
    }
}

impl LaneView for SignalLane {
    fn name(&self) -> &str {
        &self.name
    }

    fn place(&self) -> ViewPlace {
        self.place
    }

    fn scope(&self) -> &[String] {
        &self.scope
    }

    fn signals(&self) -> &[SignalSource] {
        &self.sources
    }

    fn across_px(&self, _theme: &Theme, o: Orientation) -> f32 {
        let rows = self.rows.len().max(1) as f32;
        match o {
            Orientation::Horizontal => (rows * (WIRE_ROW_MAX_PX + ROW_GAP_PX) as f32 + 2.0 * PAD_PX).max(LANE_PX_MIN),
            Orientation::Vertical => COLUMN_PX.max(rows * (WIRE_ROW_MAX_PX + ROW_GAP_PX) as f32),
        }
    }

    fn paint(&mut self, ui: &mut Ui, cx: &ViewCx<'_>, _view: &mut ViewState) {
        let (clock, axis) = cx.own.unwrap_or((cx.clock, cx.axis));
        self.renew(cx, clock.key());
        let thick = match cx.orientation {
            Orientation::Horizontal => cx.rect.height(),
            Orientation::Vertical => cx.rect.width(),
        };
        let view = LogicView {
            axis,
            clock,
            across_px: f64::from(thick),
            char_px: logic::char_px(ui, cx.theme),
        };
        let Self { lane, rows, scratch, .. } = self;
        lane.lay_out(&view, rows, scratch);
        // the cursor is a tick of the view's clock: a lane on a clock of its own has no value there
        if let Some(t) = cx.cursor.filter(|_| cx.own.is_none())
            && let Some(along) = axis.offset_of(clock, t).and_then(|s| axis.along_at(s))
        {
            lane.tell_cursor(t, along, rows);
        }
        let problem = self.of.iter().find_map(|of| match of {
            Of::Store { problem, .. } => problem.as_ref(),
            Of::Given => None,
        });
        if let Some(problem) = problem {
            let painter = ui.painter().with_clip_rect(cx.clip);
            painter.text(cx.rect.center(), Align2::CENTER_CENTER, problem, cx.theme.ui_font(), cx.theme.colors.ink3);
        }
    }

    fn logic(&self) -> Option<&LogicLane> {
        Some(&self.lane)
    }

    fn jumps(&self, clock: &Clock, (from, s_per_px): (Tick, FloatSecs), across: f32) -> Option<Result<Neighbours, String>> {
        let signal = self.rows.get(self.lane.row_at(f64::from(across))?)?.signal();
        if signal.info().clock != clock.key() {
            return None;
        }
        let gap = gap_ticks(clock, s_per_px);
        Some(neighbours(&**signal, from, gap).map_err(|e| e.to_string()))
    }

    fn hit(&self, cx: &ViewCx<'_>, at: ViewAt) -> Option<ViewHit> {
        let row = self.lane.row_at(f64::from(at.across))?;
        match cx.own {
            None => self.words(row, at.tick?, cx.clock),
            Some((clock, axis)) => {
                let hit = self.words(row, tick_at(clock, axis, at.along)?, clock)?;
                // a span of another clock selects nothing on the view's
                Some(ViewHit { span: None, ..hit })
            }
        }
    }
}

/// The tick of `clock` at `along` of `axis`.
fn tick_at(clock: &Clock, axis: &TimeAxis, along: f32) -> Option<Tick> {
    axis.anchor().tick_at(clock, axis.offset_at(f64::from(along)), eventfull_time::Rounding::Floor)
}

/// How many ticks of `clock` lie in the least step of a jump, at `s_per_px`.
fn gap_ticks(clock: &Clock, s_per_px: FloatSecs) -> Ticks {
    let per_s = clock.ticks_per_second().map_or(0.0, |r| {
        let (num, den) = r.parts();
        num as f64 / den as f64
    });
    Ticks(((s_per_px.get() * STOP_GAP_PX * per_s).ceil() as i64).max(1))
}
