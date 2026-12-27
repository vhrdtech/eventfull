//! The small lane pages (TL-377): a measured value over time as a panel shows it, outside the timeline. One page has every
//! state of a lane, both scales, a limit, values below zero, a gap and three sizes; the other has 64 live lanes over one
//! store and one reader.
//!
//! The page is the lanes' host: it writes the values, follows the store once a frame, says what a lane may offer, and
//! carries out and keeps what a person chose on one. Its time is its own. It starts after some seconds of values, runs
//! while the page is shown, and stops and goes by a button. Where the gallery shows no measured times, it stands still
//! until Go is pressed, so a picture of the page is the same on every run.

use std::sync::Arc;
use std::time::Duration;

use egui::{Align, Button, Label, Layout, RichText, ScrollArea, Ui, Vec2, vec2};
use eventfull_core::{ClockSpan, EventsDef, ProducerOwned, RunRecordOwned, TrackId, TrackKindOwned};
use eventfull_datagen::{Rng, bundled};
use eventfull_samples::{SampleError, file_clock, ns_clock, streams};
use eventfull_store::{Aborted, CloseAs, EventsWriter, LaneTrack, MemoryBound, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::{Clock, Tick, TickSpan, Ticks};
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{Chosen, LaneSource, LaneState, Offer, SIZE_DEFAULT, Scale, SmallLane, SmallLaneAnswer, Span, SpanOffer};
use eventfull_view::decode::Decoders;
use eventfull_view::series::SeriesLook;
use exact_units::{Bytes, Millis};
use shrink_wrap::SerializeShrinkWrapOwned;
use ww_tape::{Segment, TrackDefOwned, TrackNum, TrackRepeat, track_key};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::gallery::{GAP_PX, GAP_WIDE_PX};
use crate::{FrameReport, Globals, Page, PageEntry, Story};

/// The group and element both pages are listed under.
const GROUP: &str = "Elements";
const ELEMENT: &str = "Small lane";

inventory::submit! {
    PageEntry {
        name: "Small lane states",
        group: GROUP,
        element: ELEMENT,
        order: 320,
        story: Story {
            problem: "A device's panel shows a current as a number. The number alone does not say whether it rises, how high \
                      it was a moment ago, or whether the device still answers.",
            setup: "Small lanes over one store in memory: a current every 50 ms in the scales, with a limit, below zero and \
                    with a gap, then a lane for each reason to have no values, then three sizes. Under each lane is the state \
                    it answers.",
            try_it: "Rest on a lane: the value and its time stand in a card, and buttons choose the scale and the span. \
                     Click a value of the last 5 s, then one older. Right-click for every choice, the refused ones with \
                     their reason.",
            solution: "SmallLane draws a track as the timeline does, without ruler and head. The lowest and highest value \
                       always stand on it with their unit. It keeps no choice: it answers what was chosen, and the page \
                       carries it out and keeps it.",
        },
        make: || Box::new(SmallLanePage::new(Board::of_states())),
    }
}

inventory::submit! {
    PageEntry {
        name: "Sixty-four small lanes",
        group: GROUP,
        element: ELEMENT,
        order: 321,
        story: Story {
            problem: "A rack of devices shows a lane for each. With a reader for every lane the same runs are opened again \
                      and again, and any new value lays all lanes out anew.",
            setup: "64 lanes over one store in memory and one reader, each a track of its own with 20 values a second from a \
                    seeded generator.",
            try_it: "Turn on Repaint continuously and read the frame times on top. Press Stop and compare. Choose 2 min for \
                     every lane.",
            solution: "LaneReader holds one subscription, one list of tracks and each run opened once. The page follows it \
                       once a frame, then shows any number of lanes with it, and a lane is laid out again only when its own \
                       track or its window changed.",
        },
        make: || Box::new(SmallLanePage::new(Board::of_many())),
    }
}

const TICKS_PER_S: i64 = 1_000_000_000;
/// The time between two values of a source: 20 a second.
const STEP: Ticks = Ticks(TICKS_PER_S / 20);
/// What the sources wrote before a page is first shown.
const HISTORY: Ticks = Ticks(12 * TICKS_PER_S);
/// The most a page's time moves on in one frame: a page hidden for a while goes on where it stood.
const FRAME_STEP_MAX: Ticks = Ticks(TICKS_PER_S / 4);
/// How far back the page has a timeline to show a moment on.
const SHOWN_BACK_MAX: Ticks = Ticks(5 * TICKS_PER_S);
const TOO_OLD: &str = "Older than 5 s: this page has only the last 5 s on its timeline.";
/// What the store holds before it drops its oldest values.
const LIVE_MEMORY: Bytes<u64> = Bytes::new(8 << 20);
/// The seed of every source's values.
const SEED: u64 = 377;
/// The lanes of the page of many.
const MANY: u64 = 64;
/// The number of a reading the lanes show, and its unit.
const FIELD: &str = "current";
const UNIT: &str = "A";
/// The voltage of every reading, volts.
const VBUS: f32 = 5.0;
/// The current of the source that never changes, amperes.
const STEADY: f64 = 0.069;
/// The limit drawn on one lane, amperes.
const LIMIT: f64 = 0.5;

/// The spans a lane may take, and their names on the page's buttons.
const OFFERS: [SpanOffer<'static>; 4] = [
    SpanOffer { length: Millis::new(8_000), why_not: None },
    SpanOffer { length: Millis::new(30_000), why_not: None },
    SpanOffer { length: Millis::new(120_000), why_not: None },
    SpanOffer {
        length: Millis::new(600_000),
        why_not: Some("The page keeps live values for about 2 min. Record them to see more."),
    },
];
const SPAN_NAMES: [&str; 4] = ["8 s", "30 s", "2 min", "10 min"];
/// The scales a lane may take, by their names on the page's buttons.
const SCALES: [(Scale, &str); 2] = [(Scale::FromZero, "From zero"), (Scale::Fitted, "Fitted")];

/// A lane of the page of states by default, a smaller one, and the smallest that still has its words.
const SIZE_SMALL: Vec2 = vec2(140.0, 32.0);
const SIZE_SMALLEST: Vec2 = vec2(96.0, 24.0);
/// A lane of the page of many.
const SIZE_MANY: Vec2 = vec2(118.0, 32.0);

/// When a source sends: from `from` to `to` in each `every`, and is lost in the rest of it.
#[derive(Debug, Clone, Copy)]
struct Sends {
    every: Ticks,
    from: Ticks,
    to: Ticks,
}

impl Sends {
    /// All the time.
    const ALWAYS: Self = Self {
        every: Ticks(TICKS_PER_S),
        from: Ticks(0),
        to: Ticks(TICKS_PER_S),
    };
    /// Never yet.
    const NEVER: Self = Self { every: Ticks(TICKS_PER_S), from: Ticks(0), to: Ticks(0) };
    /// With a gap of 1.5 s in every 5 s, the last one before [HISTORY] ends 2 s before it.
    const WITH_GAPS: Self = Self {
        every: Ticks(5 * TICKS_PER_S),
        from: Ticks(0),
        to: Ticks(7 * TICKS_PER_S / 2),
    };
    /// Lost for 7 s in every 10 s, 3 s of them before [HISTORY] ends.
    const MOSTLY_LOST: Self = Self {
        every: Ticks(10 * TICKS_PER_S),
        from: Ticks(6 * TICKS_PER_S),
        to: Ticks(9 * TICKS_PER_S),
    };

    /// Whether a value comes at `at`.
    fn at(self, at: Tick) -> bool {
        (self.from.0..self.to.0).contains(&at.0.rem_euclid(self.every.0))
    }
}

/// A current that wanders between two bounds, the same for the same seed.
struct Walk {
    rng: Rng,
    /// The bounds, amperes.
    range: (f64, f64),
    level: f64,
    goal: f64,
}

impl Walk {
    /// How often it takes a new goal, how much of the way there it goes in a step, and its noise in parts of its range.
    const NEW_GOAL: f64 = 0.04;
    const PULL: f64 = 0.15;
    const NOISE: f64 = 0.04;

    fn new(seed: u64, range: (f64, f64)) -> Self {
        let middle = f64::midpoint(range.0, range.1);
        Self { rng: Rng::new(seed), range, level: middle, goal: middle }
    }

    /// The next current in amperes, to the milliampere.
    fn step(&mut self) -> f32 {
        let (low, high) = self.range;
        if self.rng.unit() < Self::NEW_GOAL {
            self.goal = low + self.rng.unit() * (high - low);
        }
        let noise = (self.rng.unit() - 0.5) * Self::NOISE * (high - low);
        self.level = (self.level + (self.goal - self.level) * Self::PULL + noise).clamp(low, high);
        #[expect(clippy::cast_possible_truncation, reason = "a current as a device sends it, in single precision")]
        let sent = ((self.level * 1000.0).round() / 1000.0) as f32;
        sent
    }
}

/// What a source is told to be: when it sends and between which currents, amperes.
type SourceDef = (Sends, (f64, f64));

/// A device that sends readings, and the track they go to.
struct Source {
    sends: Sends,
    walk: Walk,
    out: EventsWriter,
    /// Whether its values are missing now: before the first, and in a gap.
    lost: bool,
}

/// The sources of a page and the run they write, still open.
struct Feed {
    sources: Vec<Source>,
    writer: StoreWriter,
    clock: Clock,
    /// The place of the next value in steps from tick 0.
    next: i64,
    /// Values written so far.
    values: u64,
}

impl Feed {
    /// A run of a track per source in `store`, shown on the timeline from tick 0 on; and its tracks.
    fn begin(store: &Store, defs: &[SourceDef]) -> Result<(Self, Vec<TrackId>), SampleError> {
        let clock = ns_clock()?;
        let (writer, outs) = begin_run(store, &clock, ("live", defs.len()))?;
        let tracks: Vec<TrackId> = outs.iter().map(EventsWriter::id).collect();
        let span = TickSpan::new(Tick(0), Tick(i64::MAX)).ok_or(SampleError::Empty)?;
        let shown = ClockSpan { clock: clock.key(), span };
        store.put(writer.id(), &tracks, Some(shown), Aborted::Refuse)?;
        let sources = defs.iter().zip(outs).zip(SEED..);
        let sources = sources.map(|((&(sends, range), out), seed)| Source { sends, walk: Walk::new(seed, range), out, lost: true });
        let feed = Self { sources: sources.collect(), writer, clock, next: 0, values: 0 };
        Ok((feed, tracks))
    }

    /// Writes every value up to `now`, a gap from where a source is lost; how many values it wrote.
    fn write_to(&mut self, now: Tick) -> Result<u64, SampleError> {
        let before = self.values;
        while self.next * STEP.0 <= now.0 {
            let at = Tick(self.next * STEP.0);
            for source in &mut self.sources {
                if source.sends.at(at) {
                    let reading = streams::reading(Some(VBUS), source.walk.step()).to_ww_bytes_owned()?;
                    source.out.push(at, at, 0, &reading)?;
                    source.lost = false;
                    self.values += 1;
                } else if !source.lost {
                    source.out.gap_from(at)?;
                    source.lost = true;
                }
            }
            self.next += 1;
        }
        self.writer.cover_to(&self.clock, now);
        Ok(self.values - before)
    }
}

/// Begins a run in `store` with `n` tracks of readings on `clock`, each what a property last told, holding until it tells
/// the next. `about` tells the run apart from the store's others.
fn begin_run(store: &Store, clock: &Clock, (about, n): (&str, usize)) -> Result<(StoreWriter, Vec<EventsWriter>), SampleError> {
    let bundle = streams::readings_bundle();
    let hash = ww_self::signature::api_hash(&bundle);
    let mut options = RunOptions::deterministic();
    options.bundles.push((hash.to_vec(), bundle));
    let mut writer = store.begin_run(&record(about), options)?;
    let clock_number = writer.add_clock(clock)?;
    let defs: Vec<TrackDefOwned> = (1..)
        .take(n)
        .map(|number: u32| {
            let label = format!("{about}.meter[{number}].reading");
            TrackDefOwned {
                number: TrackNum::new(number),
                key: track_key(SEED, &[Segment::Name(&label)]),
                dimensions: Vec::new(),
                items: streams::items(&hash, &streams::READINGS, Some(bundled::WIRE)),
                label,
                repeat: TrackRepeat::STATE,
                kind: TrackKindOwned::Events(EventsDef::INSTANTS),
                ..eventfull_samples::frames::frames_def(clock_number)
            }
        })
        .collect();
    let outs = writer.add_events_tracks(&defs)?;
    Ok((writer, outs))
}

/// The record of the run `about`.
fn record(about: &str) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: format!("gallery.small_lane.{about}"),
            version: FullVersionOwned::new("eventfull_gallery".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// A closed run in `store` on a clock that no map joins to the lanes' own: its one track, which a lane cannot place.
fn unplaced(store: &Store) -> Result<TrackId, SampleError> {
    let (mut writer, outs) = begin_run(store, &file_clock()?, ("unplaced", 1))?;
    let mut out = outs.into_iter().next().ok_or(SampleError::Empty)?;
    let track = out.id();
    out.push(Tick(0), Tick(0), 0, &streams::reading(Some(VBUS), 0.25).to_ww_bytes_owned()?)?;
    drop(out);
    writer.close(CloseAs::Closed)?;
    store.put(writer.id(), &[track], None, Aborted::Refuse)?;
    Ok(track)
}

/// What a person chose for a lane, as its host keeps it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Look {
    span: Span,
    scale: Scale,
}

impl Look {
    /// Carries out `chosen`; the moment to show on the timeline, where that is what was chosen.
    fn take(&mut self, chosen: Chosen) -> Option<Tick> {
        match chosen {
            Chosen::Scale(scale) => self.scale = scale,
            Chosen::Span(length) => self.span = Span::Last(length),
            Chosen::Show(at) => return Some(at),
        }
        None
    }
}

/// A lane with what its host says of it.
struct Lane {
    /// Its name, to people and to accessibility.
    name: String,
    /// What it shows, under its name; empty for none.
    about: &'static str,
    source: LaneSource,
    look: Look,
    size: Vec2,
    limit: Option<f64>,
    refused: Option<&'static str>,
}

impl Lane {
    /// The lane of the current of `track`, called `name`: the last 8 s from zero, in a panel's usual size.
    fn new(name: impl Into<String>, about: &'static str, track: TrackId) -> Self {
        Self {
            name: name.into(),
            about,
            source: LaneSource { track: LaneTrack::of(track), field: Some(FIELD.to_owned()) },
            look: Look::default(),
            size: SIZE_DEFAULT,
            limit: None,
            refused: None,
        }
    }

    /// This lane over the field `field` of its track's items.
    fn field(mut self, field: &str) -> Self {
        self.source.field = Some(field.to_owned());
        self
    }

    /// This lane `size` points large.
    fn sized(self, size: Vec2) -> Self {
        Self { size, ..self }
    }
}

/// A state's name, as the code has it.
fn state_name(state: &LaneState) -> &'static str {
    match state {
        LaneState::Waiting => "LaneState::Waiting",
        LaneState::Live => "LaneState::Live",
        LaneState::Quiet => "LaneState::Quiet",
        LaneState::NoField => "LaneState::NoField",
        LaneState::NotANumber => "LaneState::NotANumber",
        LaneState::Refused(_) => "LaneState::Refused",
        LaneState::Failed(_) => "LaneState::Failed",
    }
}

/// Why the moment `at` cannot be shown on the page's timeline at `now`; none when it can.
fn why_not_shown(now: Tick, at: Tick) -> Option<String> {
    (now.0.saturating_sub(at.0) > SHOWN_BACK_MAX.0).then(|| TOO_OLD.to_owned())
}

/// How many cells `width` wide stand side by side in `room`, `gap` apart: at least one.
fn columns(room: f32, width: f32, gap: f32) -> usize {
    #[expect(clippy::cast_possible_truncation, reason = "a window holds few cells")]
    #[expect(clippy::cast_sign_loss, reason = "at least 1")]
    let n = ((room + gap) / (width + gap)).max(1.0) as usize;
    n
}

/// The lanes of a page, what they read, and the page's time.
struct Board {
    feed: Feed,
    reader: LaneReader,
    lanes: Vec<Lane>,
    /// The page's time, on the lanes' clock.
    now: Tick,
    /// The gallery's host time in the last frame; none before the first.
    host: Option<Tick>,
    /// Whether the page's time runs, once a person chose; before that it runs where the gallery shows times.
    going: Option<bool>,
    /// The moment last asked for on the timeline, in words.
    shown: Option<String>,
    /// Values written in the last frame.
    ingested: u64,
}

impl Board {
    /// A store in memory with a source per entry of `defs`, written up to [HISTORY], and the lanes `lanes` makes of it and
    /// its tracks.
    fn new(defs: &[SourceDef], lanes: impl FnOnce(&Store, &[TrackId]) -> Result<Vec<Lane>, SampleError>) -> Result<Self, SampleError> {
        let store = Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(LIVE_MEMORY.get()))?);
        let (mut feed, tracks) = Feed::begin(&store, defs)?;
        let now = Tick(HISTORY.0);
        feed.write_to(now)?;
        let lanes = lanes(&store, &tracks)?;
        let mut decoders = Decoders::default();
        let look = Arc::new(SeriesLook { unit: UNIT.to_owned(), ..SeriesLook::default() });
        decoders.set_series_looks(Arc::new(move |_: &str| Some(Arc::clone(&look))));
        let mut reader = LaneReader::new(store, feed.clock.clone());
        reader.set_decoders(Arc::new(decoders));
        Ok(Self {
            feed,
            reader,
            lanes,
            now,
            host: None,
            going: None,
            shown: None,
            ingested: 0,
        })
    }

    /// Every scale, state and size.
    fn of_states() -> Result<Self, SampleError> {
        let above = (0.1, 0.45);
        let defs = [
            (Sends::ALWAYS, above),
            (Sends::ALWAYS, (-0.3, 0.4)),
            (Sends::WITH_GAPS, above),
            (Sends::NEVER, above),
            (Sends::MOSTLY_LOST, above),
            (Sends::ALWAYS, (STEADY, STEADY)),
        ];
        Self::new(&defs, |store, tracks| {
            let &[steady, both_ways, with_gaps, empty, lost, idle] = tracks else {
                return Err(SampleError::Empty);
            };
            let mut fitted = Lane::new("Fitted", "The same values from the lowest to the highest.", steady);
            fitted.look.scale = Scale::Fitted;
            let mut limited = Lane::new("Limit", "A dashed line at 0.5 A, what the device allows.", steady);
            limited.limit = Some(LIMIT);
            let mut refused = Lane::new("Refused by the panel", "The panel follows too many values already.", steady);
            refused.refused = Some("256 values are followed already. Close a panel.");
            Ok(vec![
                Lane::new("From zero", "A current every 50 ms, from zero.", steady),
                fitted,
                limited,
                Lane::new("Below zero", "A current that also flows back.", both_ways),
                Lane::new("One value", "A current that stays: its value once.", idle),
                Lane::new("Gaps", "The link is lost for 1.5 s in every 5 s.", with_gaps),
                Lane::new("No value yet", "The device has not sent its first value.", empty),
                Lane::new("Device lost", "The device answers for 3 s, then is lost for 7 s.", lost),
                Lane::new("Unknown field", "The reading has no temperature.", steady).field("temperature"),
                Lane::new("Flag", "The field is on or off, not a number.", steady).field("on"),
                refused,
                Lane::new("Unplaced clock", "No map joins the track's clock to the lane's.", unplaced(store)?),
                Lane::new("Usual size", "236 by 40 points.", steady),
                Lane::new("Small", "140 by 32 points.", steady).sized(SIZE_SMALL),
                Lane::new("Smallest", "96 by 24 points.", steady).sized(SIZE_SMALLEST),
            ])
        })
    }

    /// The lanes of [MANY] devices.
    fn of_many() -> Result<Self, SampleError> {
        let mut rng = Rng::new(SEED);
        let defs: Vec<SourceDef> = (0..MANY)
            .map(|_| {
                let low = rng.unit() * 0.5;
                (Sends::ALWAYS, (low, low + 0.1 + rng.unit()))
            })
            .collect();
        Self::new(&defs, |_, tracks| {
            let lanes = tracks.iter().zip(1..);
            Ok(lanes.map(|(&track, n)| Lane::new(format!("Channel {n}"), "", track).sized(SIZE_MANY)).collect())
        })
    }

    /// Whether the page's time runs under the switches `g`.
    fn goes(&self, g: &Globals) -> bool {
        self.going.unwrap_or(g.timings)
    }

    /// Moves the page's time on by what passed on the gallery's host since the last frame, where it goes, and writes the
    /// values up to it.
    fn advance(&mut self, host: Tick, goes: bool) -> Result<(), SampleError> {
        let passed = self.host.replace(host).map_or(0, |before| host.0.saturating_sub(before.0));
        if goes {
            self.now = Tick(self.now.0 + passed.clamp(0, FRAME_STEP_MAX.0));
        }
        self.ingested = self.feed.write_to(self.now)?;
        Ok(())
    }

    /// The time from now to the next value.
    fn until_next(&self) -> Duration {
        Duration::from_nanos(u64::try_from(self.feed.next * STEP.0 - self.now.0).unwrap_or(0))
    }

    /// The switches of every lane at once, stop and go, and what the page did.
    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.horizontal_wrapped(|ui| {
            let goes = self.goes(g);
            let (word, hover) = if goes {
                ("Stop", "Stop the time of this page and its values")
            } else {
                ("Go", "Let the time of this page and its values go on")
            };
            if ui.button(word).on_hover_text(hover).clicked() {
                self.going = Some(!goes);
            }
            ui.separator();
            ui.label("Span of every lane");
            for (offer, name) in OFFERS.iter().zip(SPAN_NAMES) {
                let span = Span::Last(offer.length);
                let all = self.lanes.iter().all(|l| l.look.span == span);
                let button = ui.add_enabled(offer.why_not.is_none(), Button::selectable(all, name));
                if button.on_disabled_hover_text(offer.why_not.unwrap_or_default()).clicked() {
                    self.lanes.iter_mut().for_each(|l| l.look.span = span);
                }
            }
            ui.separator();
            ui.label("Scale of every lane");
            for (scale, name) in SCALES {
                let all = self.lanes.iter().all(|l| l.look.scale == scale);
                if ui.add(Button::selectable(all, name)).clicked() {
                    self.lanes.iter_mut().for_each(|l| l.look.scale = scale);
                }
            }
        });
        ui.label(RichText::new(self.status()).font(t.ui_font()).color(t.colors.ink3));
    }

    /// "64 lanes, 15424 values written. Click a lane to show the moment on a timeline.", or the moment last shown.
    fn status(&self) -> String {
        let shown = self.shown.as_deref().unwrap_or("Click a lane to show the moment on a timeline.");
        format!("{} lanes, {} values written. {shown}", self.lanes.len(), self.feed.values)
    }

    /// The lanes in rows, each under its name, and what was chosen on them carried out.
    fn cells(&mut self, ui: &mut Ui, g: &Globals) {
        let Some(bodies) = g.lanes.as_ref() else {
            ui.label("Small lanes draw on the GPU, which this window has not: the reason stands with the switches on top.");
            return;
        };
        let mut bodies = bodies.borrow_mut();
        let now = self.now;
        let not_shown = |at: Tick| why_not_shown(now, at);
        let offer = Offer { spans: &OFFERS, why_not_shown: Some(&not_shown) };
        let width = self.lanes.iter().map(|l| l.size.x).fold(0.0, f32::max);
        let columns = columns(ui.available_width(), width, GAP_WIDE_PX);
        let Self { lanes, reader, shown, .. } = self;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(GAP_WIDE_PX, GAP_PX);
            for (r, row) in lanes.chunks_mut(columns).enumerate() {
                ui.horizontal_top(|ui| {
                    for (c, lane) in row.iter_mut().enumerate() {
                        ui.push_id((r, c), |ui| {
                            ui.allocate_ui_with_layout(vec2(width, lane.size.y), Layout::top_down(Align::Min), |ui| {
                                ui.set_min_width(width);
                                caption(ui, g, lane);
                                let small = SmallLane::new(&lane.source, &lane.name)
                                    .span(lane.look.span)
                                    .scale(lane.look.scale)
                                    .limit(lane.limit)
                                    .size(lane.size)
                                    .offer(offer)
                                    .refused(lane.refused);
                                let answer = small.show(ui, reader, &mut *bodies, &g.theme);
                                if !lane.about.is_empty() {
                                    state(ui, g, &answer);
                                }
                                if let Some(at) = answer.chosen.and_then(|chosen| lane.look.take(chosen)) {
                                    *shown = Some(moment(&lane.name, now, at));
                                }
                            });
                        });
                    }
                });
                ui.add_space(GAP_PX);
            }
        });
    }
}

/// "The timeline shows From zero 3.2 s ago.": what a host does with a moment chosen on the lane `name`, in words.
fn moment(name: &str, now: Tick, at: Tick) -> String {
    let ago = Millis::<i64>::new((now.0 - at.0) / 1_000_000);
    #[expect(clippy::cast_precision_loss, reason = "a few seconds")]
    let seconds = ago.get() as f64 / 1000.0;
    format!("The timeline shows {name} {seconds:.1} s ago.")
}

/// The name of `lane`, and what it shows.
fn caption(ui: &mut Ui, g: &Globals, lane: &Lane) {
    let t = &g.theme;
    ui.add(Label::new(RichText::new(&lane.name).font(t.ui_font()).color(t.colors.ink)).truncate());
    if !lane.about.is_empty() {
        ui.add(Label::new(RichText::new(lane.about).font(t.ui_font()).color(t.colors.ink3)).truncate())
            .on_hover_text(lane.about);
    }
}

/// The state a lane answered.
fn state(ui: &mut Ui, g: &Globals, answer: &SmallLaneAnswer) {
    let t = &g.theme;
    ui.label(RichText::new(state_name(&answer.state)).font(t.label_font()).color(t.colors.ink3));
}

struct SmallLanePage {
    board: Result<Board, SampleError>,
    /// The last write the store refused.
    error: Option<SampleError>,
}

impl SmallLanePage {
    fn new(board: Result<Board, SampleError>) -> Self {
        Self { board, error: None }
    }
}

impl Page for SmallLanePage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let board = match &mut self.board {
            Ok(board) => board,
            Err(e) => {
                ui.label(format!("No live values: {e}"));
                return;
            }
        };
        let goes = board.goes(g);
        if let Err(e) = board.advance(g.now, goes) {
            self.error = Some(e);
        }
        board.reader.follow(ui.ctx(), board.now);
        board.controls(ui, g);
        if let Some(e) = &self.error {
            ui.label(RichText::new(format!("Not written: {e}")).color(g.theme.colors.error));
        }
        board.cells(ui, g);
        if board.goes(g) {
            // the page is the source of the values, so it asks for the frame of the next one
            ui.ctx().request_repaint_after(board.until_next());
        }
    }

    fn report(&self) -> FrameReport {
        FrameReport {
            ingested_items: self.board.as_ref().map_or(0, |b| b.ingested),
            ..FrameReport::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use eventfull_selfperf::host::ManualHost;

    use super::*;
    use crate::{Gallery, Settings};

    const STATES: &str = "Small lane states";
    const MANY_LANES: &str = "Sixty-four small lanes";
    const WINDOW: Vec2 = vec2(1280.0, 2400.0);
    /// What each frame moves the host on by.
    const FRAME: Ticks = Ticks(TICKS_PER_S / 100);

    /// The gallery on `page`, tall enough for all its lanes, on a host each frame moves on by [FRAME]; `timings` as a
    /// person has it, or off as a snapshot does.
    fn page(page: &str, timings: bool) -> Harness<'static, Gallery> {
        let host = Arc::new(ManualHost::new(Tick(TICKS_PER_S)));
        let (builder, render_state) = eventfull_headless::gpu_harness();
        let settings = Settings { page: page.to_owned(), ..Settings::default() };
        let gallery = Gallery::with_host(settings, host.clone(), Some(render_state));
        let gallery = if timings { gallery } else { gallery.without_timings() };
        let mut h = builder.with_size(WINDOW).build_ui_state(
            move |ui, g: &mut Gallery| {
                host.advance(FRAME);
                g.ui(ui, None);
            },
            gallery,
        );
        h.run_steps(5);
        h
    }

    /// The values the page says it wrote.
    fn written(h: &Harness<'_, Gallery>) -> u64 {
        let status = h.query_all_by_label_contains(" values written").find_map(|n| n.accesskit_node().value());
        let status = status.expect("the status line");
        let count = status.split(", ").nth(1).and_then(|s| s.split(' ').next());
        count.and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("a count in {status}"))
    }

    #[test]
    fn the_page_of_states_shows_each_state_by_its_name() {
        let h = page(STATES, false);
        for state in ["Waiting", "Live", "Quiet", "NoField", "NotANumber", "Refused", "Failed"] {
            let name = format!("LaneState::{state}");
            assert!(h.query_all_by_label(&name).next().is_some(), "no lane answers {name}");
        }
    }

    #[test]
    fn the_page_of_many_has_64_lanes_with_20_values_a_second_each() {
        let mut h = page(MANY_LANES, true);
        for n in 1..=MANY {
            assert!(h.query_all_by_label(&format!("Channel {n}")).next().is_some(), "channel {n}");
        }
        let before = written(&h);
        // 100 frames of 10 ms are a second
        h.run_steps(100);
        assert_eq!(written(&h) - before, MANY * 20);
    }

    #[test]
    fn stop_ends_the_values_and_go_starts_them_where_they_ended() {
        let mut h = page(MANY_LANES, true);
        h.get_by_label("Stop").click();
        h.run_steps(2);
        let stopped = written(&h);
        h.run_steps(50);
        assert_eq!(written(&h), stopped, "no value while stopped");
        h.get_by_label("Go").click();
        h.run_steps(2);
        let going = written(&h);
        assert!(going - stopped <= MANY, "the time stopped is not made up for");
        h.run_steps(50);
        assert_eq!(written(&h) - going, MANY * 10);
    }

    #[test]
    fn a_gallery_without_times_stands_still_until_told_to_go() {
        let mut h = page(STATES, false);
        let before = written(&h);
        h.run_steps(50);
        assert_eq!(written(&h), before);
        h.get_by_label("Go").click();
        h.run_steps(50);
        assert!(written(&h) > before);
    }

    #[test]
    fn a_page_hidden_for_long_goes_on_where_it_stood() {
        let mut board = Board::of_many().expect("a board");
        board.advance(Tick(0), true).expect("the first frame");
        board.advance(Tick(3600 * TICKS_PER_S), true).expect("an hour later");
        assert_eq!(board.now, Tick(HISTORY.0 + FRAME_STEP_MAX.0));
    }

    #[test]
    fn a_choice_is_kept_for_its_lane_and_a_moment_goes_to_the_timeline() {
        let mut look = Look::default();
        assert_eq!(look.take(Chosen::Scale(Scale::Fitted)), None);
        assert_eq!(look.take(Chosen::Span(Millis::new(30_000))), None);
        let chosen = Look { span: Span::Last(Millis::new(30_000)), scale: Scale::Fitted };
        assert_eq!(look, chosen);
        assert_eq!(look.take(Chosen::Show(Tick(7))), Some(Tick(7)));
        assert_eq!(look, chosen, "showing a moment changes no look");
    }

    #[test]
    fn a_moment_older_than_5_s_is_refused_with_a_reason() {
        let now = Tick(HISTORY.0);
        assert_eq!(why_not_shown(now, Tick(now.0 - SHOWN_BACK_MAX.0)), None);
        assert_eq!(why_not_shown(now, Tick(now.0 - SHOWN_BACK_MAX.0 - 1)).as_deref(), Some(TOO_OLD));
    }

    #[test]
    fn a_page_opens_on_a_gap_that_ended_and_a_device_lost_3_s_ago() {
        let sends = |sends: Sends, tenths: i64| sends.at(Tick(tenths * TICKS_PER_S / 10));
        assert!(sends(Sends::WITH_GAPS, 84) && !sends(Sends::WITH_GAPS, 85));
        assert!(!sends(Sends::WITH_GAPS, 99) && sends(Sends::WITH_GAPS, 100));
        assert!(sends(Sends::WITH_GAPS, 120), "values come again");
        assert!(sends(Sends::MOSTLY_LOST, 89) && !sends(Sends::MOSTLY_LOST, 90));
        assert!(!sends(Sends::MOSTLY_LOST, 120), "still lost");
        assert!(!sends(Sends::NEVER, 0));
    }

    #[test]
    fn the_same_seed_gives_the_same_currents_within_their_bounds() {
        let walk = |seed| {
            let mut w = Walk::new(seed, (-0.3, 0.4));
            (0..1000).map(|_| w.step()).collect::<Vec<f32>>()
        };
        let currents = walk(1);
        assert_eq!(currents, walk(1));
        assert_ne!(currents, walk(2));
        assert!(currents.iter().all(|a| (-0.3..=0.4).contains(a)), "{currents:?}");
        assert!(currents.iter().any(|a| *a < 0.0) && currents.iter().any(|a| *a > 0.0), "both ways");
    }

    #[test]
    fn cells_fill_the_room_and_never_fall_to_none() {
        assert_eq!(columns(1000.0, 118.0, 10.0), 7);
        assert_eq!(columns(20.0, 118.0, 10.0), 1);
    }
}
