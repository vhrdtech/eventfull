//! The card over a stretch of a lane without data (TL-325): why there is none, and what would change it.
//!
//! [Pointed] is what is known of the point under the pointer. [Pointed::why] picks the one reason that holds there, a
//! [NoData], and [NoData::card] says it as a [NoDataCard]: the state's light, a title, the time or stretch, the
//! distances, a sentence and at most [CARD_FIELDS_MAX] rows. A value from elsewhere is named as such, never shown as if
//! it were here. Reasons only a host knows (why a recording stopped, where a source was) come from it.

use core::time::Duration;

use eventfull_store::{HoleWhy, KeepHole, KeepHoleWhy};
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};

use crate::amount::Size;
use crate::card::{CARD_FIELDS_MAX, CARD_LINES_MAX, CARD_TEXT_LINES_MAX};
use crate::holes::{HoleKind, HoleMark, unjudged_text, why_text};
use crate::status::{LaneState, LaneStatus, Progress, StaleCause, StateKind, stale_text};
use crate::tape::Tape;
use crate::time_text::{clock_time, duration, duration_on};

/// How long a read takes before a card says so: a fast disk never shows it.
pub const READING_SHOWN_AFTER: Duration = Duration::from_millis(300);

/// What stands before a [NoDataCard]'s title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    /// The light of a state, as the lane's head shows it.
    State(StateKind),
    /// The light of a computation, a pie filled to `percent`; it turns while that is not known.
    Computing {
        /// The share done.
        percent: Option<u8>,
    },
    /// The light of a stretch without data.
    NoData,
    /// The light of data that was there and is lost.
    Lost,
    /// The light of a source that is not there.
    Missing,
    /// The lane's own sign, in its colour: the stretch has no fault.
    Lane,
    /// A clock: the card is about time.
    Clock,
}

/// Something a card measures its point's distance to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Near<'a> {
    /// Its name, as people say it: `READY`, `the start`.
    pub name: &'a str,
    /// Where it is.
    pub at: Tick,
}

/// A stretch no run recorded, and what the host knows of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unrecorded<'a> {
    /// The stretch; an end at the first or last tick is open.
    pub span: TickSpan,
    /// Why nothing was recorded, a sentence: `Recording was stopped by hand.`
    pub why: Option<&'a str>,
    /// The track's last value before it, with its unit.
    pub before: Option<&'a str>,
}

/// A source the lane reads that is not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingSource<'a> {
    /// The project's name.
    pub project: &'a str,
    /// Where it was: `drive LAB-3, not connected`.
    pub was_on: Option<&'a str>,
    /// What brings it back, a sentence: `Its items show again when the drive is back.`
    pub returns: Option<&'a str>,
}

/// A track that is known and never had data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Expected<'a> {
    /// What it waits for, a sentence: `Starts when the device sends its first sample.`
    pub waits_for: &'a str,
    /// Where its data will come from: `power meter, port 2`.
    pub from: Option<&'a str>,
}

/// What is known of a point of a lane that shows no data there, its ticks on one clock.
#[derive(Debug, Clone, Copy)]
pub struct Pointed<'a> {
    /// The point.
    pub at: Tick,
    /// The project's tape, and the live edge of the frame.
    pub tape: Option<(Tape, Option<Tick>)>,
    /// The source the lane reads, where it is not there.
    pub source: Option<MissingSource<'a>>,
    /// The hole under the point.
    pub hole: Option<&'a HoleMark>,
    /// The track holds states, whose value a gap leaves unknown.
    pub states: bool,
    /// The states of the track.
    pub status: &'a LaneStatus,
    /// How far a computed track's results reach, inclusive; none before the first.
    pub reached: Option<Tick>,
    /// The time until a computation reaches the point, where its speed is known.
    pub reaches_in: Option<Duration>,
    /// Set for a track that never had data.
    pub expected: Option<Expected<'a>>,
    /// The stretch around the point no run recorded.
    pub unrecorded: Option<Unrecorded<'a>>,
    /// The events track holds no event at all, as its head says ([Absence::NoEvents](crate::absence::Absence::NoEvents)).
    pub no_events: bool,
    /// How long the stretch has been read for; none once it is read.
    pub reading: Option<Duration>,
    /// The items on both sides of the point.
    pub around: (Option<Near<'a>>, Option<Near<'a>>),
}

impl<'a> Pointed<'a> {
    /// A point at `at` of a track with `status`, nothing else known of it.
    pub fn new(at: Tick, status: &'a LaneStatus) -> Self {
        Self {
            at,
            tape: None,
            source: None,
            hole: None,
            states: false,
            status,
            reached: None,
            reaches_in: None,
            expected: None,
            unrecorded: None,
            no_events: false,
            reading: None,
            around: (None, None),
        }
    }

    /// Why there is no data at the point. The first that holds: the point is outside the project; the source is
    /// missing; a hole; the computation failed or has not come here; the track never had data; no run recorded here;
    /// the stretch is being read. Else no event came at all, or nothing happened there. None while a read is younger than
    /// [READING_SHOWN_AFTER].
    pub fn why(&self) -> Option<NoData<'a>> {
        let at = self.at;
        if let Some(outside) = self.outside() {
            return Some(outside);
        }
        if let Some(source) = self.source {
            return Some(NoData::SourceMissing(source));
        }
        if let Some(mark) = self.hole {
            return Some(NoData::Hole { mark, states: self.states });
        }
        if self.reached.is_none_or(|r| at > r) {
            for s in &self.status.states {
                match s {
                    LaneState::Failed { reason } => return Some(NoData::Failed { reason }),
                    LaneState::Computing { progress } => {
                        return Some(NoData::Computing {
                            progress: *progress,
                            reached: self.reached,
                            reaches_in: self.reaches_in,
                        });
                    }
                    LaneState::LateLeft(_)
                    | LaneState::Waiting { .. }
                    | LaneState::Live
                    | LaneState::Stale { .. }
                    | LaneState::Unsaved
                    | LaneState::Done => {}
                }
            }
        }
        if let Some(e) = self.expected {
            return Some(NoData::Expected(e));
        }
        if let Some(u) = self.unrecorded {
            return Some(NoData::NotRecorded(u));
        }
        if let Some(waited) = self.reading {
            return (waited >= READING_SHOWN_AFTER).then_some(NoData::Reading { at });
        }
        let computed = self.computed();
        if self.no_events {
            return Some(NoData::NoEvents { at, computed });
        }
        Some(NoData::Nothing { at, around: self.around, computed })
    }

    /// The point's side of the project where it lies outside of it.
    fn outside(&self) -> Option<NoData<'a>> {
        let (at, (tape, edge)) = (self.at, self.tape?);
        if at < tape.from {
            return Some(NoData::Before { at, start: tape.from });
        }
        let end = tape.end(edge);
        if at < end {
            return None;
        }
        if !tape.live {
            return Some(NoData::After { at, end });
        }
        // with no edge known the project may reach the point already
        edge.map(|_| NoData::NotYet { at, now: end, records: self.has(StateKind::Live) })
    }

    /// Whether the track is computed from others.
    fn computed(&self) -> bool {
        [StateKind::Failed, StateKind::Computing, StateKind::Stale, StateKind::Done]
            .into_iter()
            .any(|k| self.has(k))
    }

    fn has(&self, kind: StateKind) -> bool {
        self.status.states.iter().any(|s| s.kind() == kind)
    }
}

/// Why a point of a lane shows no data.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoData<'a> {
    /// Before the project's start.
    Before {
        /// The point.
        at: Tick,
        /// The project's first tick.
        start: Tick,
    },
    /// After the end of a finished project.
    After {
        /// The point.
        at: Tick,
        /// The project's end.
        end: Tick,
    },
    /// After now, while a run is written.
    NotYet {
        /// The point.
        at: Tick,
        /// The live edge.
        now: Tick,
        /// The track itself is being recorded: its data will reach the point.
        records: bool,
    },
    /// The source the lane reads is not there.
    SourceMissing(MissingSource<'a>),
    /// A hole: data the store lost, or a gap its writer told.
    Hole {
        /// The hole's mark.
        mark: &'a HoleMark,
        /// The track holds states.
        states: bool,
    },
    /// The computation failed before it came here.
    Failed {
        /// Why.
        reason: &'a str,
    },
    /// The computation has not come here yet.
    Computing {
        /// How far it has come; none when not known.
        progress: Option<Progress>,
        /// How far its results reach.
        reached: Option<Tick>,
        /// The time until it comes here.
        reaches_in: Option<Duration>,
    },
    /// The track never had data.
    Expected(Expected<'a>),
    /// No run recorded here.
    NotRecorded(Unrecorded<'a>),
    /// The stretch is being read.
    Reading {
        /// The point.
        at: Tick,
    },
    /// Nothing happened here: an answer, not a fault.
    Nothing {
        /// The point.
        at: Tick,
        /// The items on both sides of it.
        around: (Option<Near<'a>>, Option<Near<'a>>),
        /// The track is computed, not recorded.
        computed: bool,
    },
    /// No event came here or anywhere: the events track was recorded, or computed, and holds none.
    NoEvents {
        /// The point.
        at: Tick,
        /// The track is computed, not recorded.
        computed: bool,
    },
}

/// The value at the right of a [NoDataCard]'s title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoDataKey {
    /// The value.
    pub value: String,
    /// Its unit; empty for none.
    pub unit: String,
}

/// A row of a [NoDataCard].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoDataRow {
    /// Its name.
    pub name: &'static str,
    /// Its value.
    pub value: String,
    /// The value's unit; empty for none.
    pub unit: String,
}

impl NoDataRow {
    fn text(name: &'static str, value: impl Into<String>) -> Self {
        Self { name, value: value.into(), unit: String::new() }
    }
}

/// What a card over a stretch without data says, its times and distances still ticks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoDataCard<'a> {
    /// What stands before the title.
    pub lead: Lead,
    /// The state in a word or two; a stale value's lane.
    pub title: &'a str,
    /// How far a computation has come, or a stale value.
    pub key: Option<NoDataKey>,
    /// The point, an instant, or the stretch: an end at the first or last tick is open.
    pub time: Option<TickSpan>,
    /// What the point is measured from: something before it, and something after it.
    pub around: (Option<Near<'a>>, Option<Near<'a>>),
    /// The reason, and what would change it.
    pub text: String,
    /// At most [CARD_FIELDS_MAX] rows.
    pub rows: Vec<NoDataRow>,
}

impl<'a> NoDataCard<'a> {
    fn new(lead: Lead, title: &'a str, text: String) -> Self {
        Self {
            lead,
            title,
            key: None,
            time: None,
            around: (None, None),
            text,
            rows: Vec::new(),
        }
    }

    fn at(self, at: Tick) -> Self {
        Self { time: Some(TickSpan::instant(at)), ..self }
    }

    /// The card over a value of the lane `name` whose inputs moved on: the value with its unit, when it holds, and
    /// what changed by `causes`.
    pub fn stale(name: &'a str, key: NoDataKey, at: Tick, causes: &[StaleCause]) -> Self {
        let text = format!("Stale: {}.", stale_text(causes));
        Self {
            key: Some(key),
            ..Self::new(Lead::State(StateKind::Stale), name, text)
        }
        .at(at)
    }

    /// Lines its text may wrap to, so the card takes [CARD_LINES_MAX] at most.
    pub fn text_lines_max(&self) -> usize {
        let around = self.around.0.is_some() || self.around.1.is_some();
        let others = 1 + usize::from(self.time.is_some()) + usize::from(around) + self.rows.len();
        CARD_LINES_MAX.saturating_sub(others).min(CARD_TEXT_LINES_MAX)
    }
}

impl NoDataCard<'static> {
    /// The card over a stretch a computation did not reach before it failed, for `reason`.
    pub fn failed(reason: &str) -> Self {
        Self::new(Lead::State(StateKind::Failed), "Failed", reason.to_owned())
    }

    /// The card over a stretch outside the span a lane is computed over (TL-363), `covers`: that span in the host's
    /// words, `20:46:18.1, 1.26 s`.
    pub fn not_computed(covers: &str) -> Self {
        Self::new(Lead::NoData, "Not computed", format!("This lane covers only {covers}."))
    }

    /// The card of the hole `mark`: the case in its first word, the stretch, why, and the limit that caused a drop. `states`
    /// for a state track's, whose value a gap leaves unknown.
    pub fn hole(mark: &HoleMark, states: bool) -> Self {
        let why = &mark.hole.why;
        let unknown = states && *why == HoleWhy::Gap;
        let kind = mark.kind();
        let lead = match kind {
            HoleKind::Missing | HoleKind::Backfill => Lead::Missing,
            HoleKind::Damaged
            | HoleKind::Pruned
            | HoleKind::Evicted
            | HoleKind::PastWindow
            | HoleKind::Unjudged
            | HoleKind::KeptFull
            | HoleKind::LetGo
            | HoleKind::NotOnDisk => Lead::Lost,
            HoleKind::Gap => Lead::NoData,
        };
        let title = if unknown { "Value unknown" } else { kind.title() };
        let text = if unknown {
            "Its last value may no longer hold.".to_owned()
        } else {
            why_text(why)
        };
        let mut rows = Vec::new();
        let size = |name, bytes: u64| {
            let size = Size(bytes).to(3);
            NoDataRow {
                unit: size.unit().to_string(),
                ..NoDataRow::text(name, size.value().to_string())
            }
        };
        match why {
            HoleWhy::Evicted(e) => rows.push(size("limit", e.bytes_max.get())),
            // the sentence has the rule's limit; what several holes held together is not known here
            // after a crash nobody knows how much it was
            HoleWhy::Dropped(h) if mark.joined == 0 && h.bytes.get() > 0 => rows.push(size("held", h.bytes.get())),
            _ => {}
        }
        if mark.joined > 0 {
            rows.push(NoDataRow::text("holes", format!("{}, drawn as one", u64::from(mark.joined) + 1)));
        }
        debug_assert!(rows.len() <= CARD_FIELDS_MAX, "a hole has three rows at most");
        Self { time: Some(mark.span), rows, ..Self::new(lead, title, text) }
    }

    /// The card with what is left of the hole's data ([GoneOverview::said](crate::gone::GoneOverview::said)) after its reason.
    #[must_use]
    pub fn with_overview(self, said: Option<&str>) -> Self {
        match said {
            Some(said) => Self { text: format!("{} {said}", self.text), ..self },
            None => self,
        }
    }

    /// The card of a hole `mark` whose data went unseen, naming the `judges` that were behind; any other as it is.
    #[must_use]
    pub fn with_judges(self, mark: &HoleMark, judges: &[String]) -> Self {
        match mark.hole.why {
            HoleWhy::Dropped(KeepHole { why: KeepHoleWhy::Unjudged(max), .. }) => Self { text: unjudged_text(max, judges), ..self },
            _ => self,
        }
    }
}

impl<'a> NoData<'a> {
    /// The card that says it, the times in its sentence on `clock`, as finely as `point`, the time one point of the
    /// screen covers, tells apart ([clock_time]).
    pub fn card(&self, clock: &Clock, point: Option<FloatSecs>) -> NoDataCard<'a> {
        let time = |t: Tick| clock_time(clock, t, point);
        match *self {
            Self::Before { at, start } => {
                let near = Near { name: "the start", at: start };
                let card = NoDataCard::new(Lead::Clock, "Before the project", format!("It starts at {}.", time(start)));
                NoDataCard { around: (None, Some(near)), ..card }.at(at)
            }
            Self::After { at, end } => {
                let near = Near { name: "the end", at: end };
                let card = NoDataCard::new(Lead::Clock, "After the project", format!("It ended at {}.", time(end)));
                NoDataCard { around: (Some(near), None), ..card }.at(at)
            }
            Self::NotYet { at, now, records } => {
                let mut text = format!("Now is {}.", time(now));
                if records {
                    text.extend([
                        " Data will come here in ",
                        &duration_on(clock, i128::from(at.0) - i128::from(now.0)).to_string(),
                        ".",
                    ]);
                }
                let lead = if records { Lead::State(StateKind::Live) } else { Lead::Clock };
                NoDataCard::new(lead, "Not yet", text).at(at)
            }
            Self::SourceMissing(s) => {
                let text = s.returns.unwrap_or("Its items show again when it is back.");
                let was_on = s.was_on.map(|w| NoDataRow::text("was on", w));
                NoDataCard {
                    rows: [Some(NoDataRow::text("project", s.project)), was_on].into_iter().flatten().collect(),
                    ..NoDataCard::new(Lead::Missing, "Source missing", text.to_owned())
                }
            }
            Self::Hole { mark, states } => NoDataCard::hole(mark, states),
            Self::Failed { reason } => NoDataCard::failed(reason),
            Self::Computing { progress, reached, reaches_in } => {
                let mut said = Vec::new();
                if progress.is_none() {
                    said.push("How far is not known.".to_owned());
                }
                match (reaches_in, reached) {
                    (Some(d), _) => said.push(format!("Reaches this point in about {}.", duration(FloatSecs::of(d.as_secs_f64())))),
                    (None, Some(r)) => said.push(format!("Results so far end at {}.", time(r))),
                    (None, None) => said.push("There are no results yet.".to_owned()),
                }
                let steps = match progress {
                    Some(Progress::Steps { done, of }) => Some(NoDataRow::text("done", format!("{done} of {of}"))),
                    Some(Progress::Run(_)) | None => None,
                };
                NoDataCard {
                    key: progress.map(|p| NoDataKey { value: p.percent().to_string(), unit: "%".to_owned() }),
                    rows: steps.into_iter().collect(),
                    ..NoDataCard::new(Lead::Computing { percent: progress.map(|p| p.percent()) }, "Computing", said.join(" "))
                }
            }
            Self::Expected(e) => NoDataCard {
                rows: e.from.map(|f| NoDataRow::text("from", f)).into_iter().collect(),
                ..NoDataCard::new(Lead::NoData, "No data yet", e.waits_for.to_owned())
            },
            Self::NotRecorded(u) => {
                let mut text = u.why.unwrap_or("No run recorded this track here.").to_owned();
                if let Some(v) = u.before {
                    text.extend([" The value before was ", v, "."]);
                }
                NoDataCard {
                    time: Some(u.span),
                    ..NoDataCard::new(Lead::NoData, "Not recording", text)
                }
            }
            Self::Reading { at } => NoDataCard::new(Lead::Clock, "Reading", "This stretch is being read from the disk.".to_owned()).at(at),
            Self::Nothing { at, around, computed } => {
                let card = NoDataCard::new(Lead::Lane, "Nothing here", quiet_text(computed).to_owned());
                NoDataCard { around, ..card }.at(at)
            }
            Self::NoEvents { at, computed } => NoDataCard::new(Lead::Lane, "No events", quiet_text(computed).to_owned()).at(at),
        }
    }
}

/// Why a stretch where nothing happened is no fault: the track was there, recorded or `computed`.
fn quiet_text(computed: bool) -> &'static str {
    if computed {
        "The results hold nothing here."
    } else {
        "The track was recording."
    }
}

#[cfg(test)]
mod tests;
