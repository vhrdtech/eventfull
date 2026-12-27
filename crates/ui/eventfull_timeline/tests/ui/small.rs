//! A lane outside the timeline (TL-377).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, ViewportId, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::NodeT as _;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_samples::streams::{HeldReadings, reading, write_held_readings, write_readings};
use eventfull_store::LaneTrack;
use eventfull_time::{Tick, Ticks};
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{Chosen, LaneSource, LaneState, Offer, Scale, SmallLane, SmallLaneAnswer, Span, SpanOffer};
use eventfull_timeline::surface::{Body, Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use eventfull_view::decode::Decoders;
use eventfull_view::series::SeriesLook;
use exact_units::Millis;

/// Draws no bodies: a test here reads what a lane answers.
pub(crate) struct Nobody;

impl eventfull_timeline::surface::SurfaceProvider for Nobody {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, _surface: &eventfull_timeline::surface::Surface<'_>) {}
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}

/// The state a lane of `field` answers over a store without its track, the host refusing it for `why`.
fn state(field: Option<&str>, why: Option<&'static str>) -> LaneState {
    let sample = SampleStore::short(1).expect("a store");
    let source = LaneSource {
        track: LaneTrack::of(TrackId(u64::MAX)),
        field: field.map(str::to_owned),
    };
    let mut reader = LaneReader::new(Arc::clone(&sample.store), eventfull_samples::ns_clock().expect("a clock"));
    let mut h = Harness::builder().with_size(vec2(400.0, 80.0)).build_ui_state(
        move |ui, state: &mut Option<LaneState>| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            reader.follow(ui.ctx(), Tick(0));
            let theme = Theme::for_egui(egui::Theme::Light);
            let lane = SmallLane::new(&source, "Current").size(vec2(236.0, 40.0)).refused(why);
            *state = Some(lane.show(ui, &mut reader, &mut Nobody, &theme).state);
        },
        None,
    );
    h.run_steps(2);
    let size = h.get_by_label("Current").rect().size();
    assert_eq!(size, vec2(236.0, 40.0), "the lane takes the room its host gives it");
    h.state().clone().expect("the lane was shown")
}

#[test]
fn a_lane_without_values_waits_and_says_what_its_host_refuses() {
    assert_eq!(state(Some("current"), None), LaneState::Waiting);
    let refused = "256 values are followed already. Close a panel.";
    assert_eq!(state(None, Some(refused)), LaneState::Refused(refused.to_owned()));
}

/// Keeps where the last body was drawn and its lines, and draws none.
#[derive(Default)]
struct Seen {
    rect: Option<Rect>,
    /// The lines of the last body, each its points along the lane with their values.
    lines: Vec<Vec<(f64, f64)>>,
}

impl SurfaceProvider for Seen {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, surface: &Surface<'_>) {
        self.rect = Some(surface.rect);
        self.lines.clear();
        if let Body::Series(lane) = surface.body {
            let line = |t| lane.points_of(t).iter().map(|p| (p.along, p.value)).collect();
            self.lines.extend(lane.traces.iter().map(line));
        }
    }
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: Vec2) -> Option<egui::Shape> {
        None
    }
}

/// Ticks between two readings.
const READING: i64 = 40;
/// Ticks between two samples of [gapped].
const PERIOD: Ticks = Ticks(10_000_000);
/// Frames a lane may take to read what it shows.
const FRAMES: usize = 8;

/// One lane over a store, and what a host sets of it.
struct Host {
    sample: SampleStore,
    reader: Option<LaneReader>,
    source: LaneSource,
    now: Tick,
    span: Span,
    scale: Scale,
    limit: Option<f64>,
    reach: Option<f64>,
    names: &'static [(f64, &'static str)],
    about: Option<&'static str>,
    /// Its values are amperes.
    has_unit: bool,
    /// Why no moment can be shown; none when every one can.
    why_not_shown: Option<&'static str>,
    /// Above the lane, in points: enough of it puts the lane out of sight.
    above_px: f32,
    seen: Seen,
    answer: Option<SmallLaneAnswer>,
    /// What was chosen in any frame so far.
    chosen: Vec<Chosen>,
}

impl Host {
    fn of(sample: SampleStore, track: TrackId, field: Option<&str>, span: Span, now: Tick) -> Self {
        Self {
            sample,
            reader: None,
            source: LaneSource { track: LaneTrack::of(track), field: field.map(str::to_owned) },
            now,
            span,
            scale: Scale::default(),
            limit: None,
            reach: None,
            names: &[],
            about: None,
            has_unit: false,
            why_not_shown: None,
            above_px: 0.0,
            seen: Seen::default(),
            answer: None,
            chosen: Vec::new(),
        }
    }

    fn answer(&self) -> &SmallLaneAnswer {
        self.answer.as_ref().expect("the lane was shown")
    }
}

/// Decoders that give every series the unit ampere.
fn amperes() -> Decoders {
    let look = Arc::new(SeriesLook { unit: "A".into(), ..SeriesLook::default() });
    let mut decoders = Decoders::default();
    decoders.set_series_looks(Arc::new(move |_: &str| Some(Arc::clone(&look))));
    decoders
}

/// A lane of the field `field` of readings that measured `currents`, from the first to the last of them.
fn readings(currents: &[f32], field: &str) -> Host {
    let sample = SampleStore::short(1).expect("a store");
    let items: Vec<_> = currents.iter().map(|c| reading(None, *c)).collect();
    let (_, track) = write_readings(&sample.store, &items).expect("readings");
    let end = Tick(READING * i64::try_from(currents.len() - 1).expect("a few readings"));
    Host::of(sample, track, Some(field), Span::Between(Tick(0), end), end)
}

/// A lane of a series from -1 to 1 with a gap from 1 s to 2 s, `n` samples after it.
fn gapped(n: usize, span: Span, now: Tick) -> Host {
    let sample = SampleStore::short(1).expect("a store");
    let track = sample.gapped_series("meter.level", PERIOD, &[(0, 100), (2_000_000_000, n)]).expect("a series");
    Host::of(sample, track, None, span, now)
}

fn harness(host: Host) -> Harness<'static, Host> {
    let mut h = Harness::builder().with_size(vec2(420.0, 300.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, s: &mut Host| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let clock = eventfull_samples::ns_clock().expect("a clock");
            let reader = s.reader.get_or_insert_with(|| {
                let mut reader = LaneReader::new(Arc::clone(&s.sample.store), clock);
                if s.has_unit {
                    reader.set_decoders(Arc::new(amperes()));
                }
                reader
            });
            reader.follow(ui.ctx(), s.now);
            ui.add_space(s.above_px);
            let theme = Theme::for_egui(egui::Theme::Light);
            let spans = [
                SpanOffer { length: Millis::new(1_000), why_not: None },
                SpanOffer {
                    length: Millis::new(600_000),
                    why_not: Some("Record it to see more."),
                },
            ];
            let why = s.why_not_shown;
            let why_not = |_: Tick| why.map(str::to_owned);
            let offer = Offer { spans: &spans, why_not_shown: Some(&why_not) };
            let lane = SmallLane::new(&s.source, "Current")
                .size(vec2(400.0, 60.0))
                .span(s.span)
                .scale(s.scale)
                .limit(s.limit)
                .reach(s.reach)
                .words(s.names)
                .about(s.about)
                .offer(offer);
            let answer = lane.show(ui, reader, &mut s.seen, &theme);
            s.chosen.extend(answer.chosen);
            s.answer = Some(answer);
        },
        host,
    );
    h.run_steps(FRAMES);
    h
}

/// The point of the lane's body at `part` of its length.
fn at(h: &Harness<'_, Host>, part: f32) -> Pos2 {
    let body = h.state().seen.rect.expect("a body was drawn");
    body.left_center() + vec2(body.width() * part, 0.0)
}

fn click(h: &mut Harness<'_, Host>, pos: Pos2, button: PointerButton) {
    h.hover_at(pos);
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
}

fn repaint_after(h: &Harness<'_, Host>) -> Duration {
    h.output().viewport_output[&ViewportId::ROOT].repaint_delay
}

#[test]
fn a_lane_always_says_the_lowest_and_highest_value_it_shows() {
    let h = harness(readings(&[0.12, 0.48, 0.3], "current"));
    let answer = h.state().answer();
    assert_eq!(answer.state, LaneState::Live);
    let extremes = answer.extremes.as_ref().expect("values are shown");
    assert!((extremes.lowest - 0.12).abs() < 1e-6 && (extremes.highest - 0.48).abs() < 1e-6, "{extremes:?}");
    assert!(extremes.text.contains(" to "), "{}", extremes.text);
    let newest = answer.newest.as_ref().and_then(|p| p.value).expect("a newest value");
    assert!((newest - 0.3).abs() < 1e-6, "{newest}");
    let said = h.get_by_label("Current").accesskit_node().value().expect("the lane says its values");
    assert!(said.contains(&extremes.text), "{said}");
}

#[test]
fn a_field_without_a_graph_is_told_from_one_that_is_missing() {
    let missing = harness(readings(&[0.1], "voltage"));
    assert_eq!(missing.state().answer().state, LaneState::NoField);
    let structure = harness(readings(&[0.1], "axis"));
    assert_eq!(structure.state().answer().state, LaneState::NotANumber);
}

#[test]
fn the_pointer_reads_a_value_and_in_a_gap_why_there_is_none() {
    let whole = Span::Between(Tick(0), Tick(3_000_000_000));
    let mut h = harness(gapped(100, whole, Tick(3_000_000_000)));
    h.hover_at(at(&h, 0.2));
    h.run_steps(2);
    let there = h.state().answer().pointer.clone().expect("the pointer is on the lane");
    assert!(there.value.is_some(), "{there:?}");
    h.hover_at(at(&h, 0.5));
    h.run_steps(2);
    let gap = h.state().answer().pointer.clone().expect("the pointer is on the lane");
    assert_eq!(gap.value, None);
    assert!(!gap.text.is_empty(), "it says why nothing is there");
    h.remove_cursor();
    h.run_steps(2);
    assert_eq!(h.state().answer().pointer, None);
}

#[test]
fn a_lane_after_its_last_value_is_quiet_and_keeps_it() {
    let last = Span::Last(Millis::new(1_000));
    let mut h = harness(gapped(100, last, Tick(2_500_000_000)));
    assert_eq!(h.state().answer().state, LaneState::Live);
    h.state_mut().now = Tick(60_000_000_000);
    h.run_steps(FRAMES);
    let answer = h.state().answer();
    assert_eq!((&answer.state, answer.extremes.is_none()), (&LaneState::Quiet, true));
    assert!(answer.newest.is_some(), "the last value it had");
    assert_eq!(repaint_after(&h), Duration::MAX, "nothing in it moves");
}

#[test]
fn a_click_and_enter_show_the_moment_on_the_timeline() {
    let end = Tick(3_000_000_000);
    let mut h = harness(gapped(100, Span::Between(Tick(0), end), end));
    let middle = at(&h, 0.8);
    click(&mut h, middle, PointerButton::Primary);
    let [Chosen::Show(shown)] = h.state().chosen[..] else {
        panic!("{:?}", h.state().chosen)
    };
    assert!((shown.0 - 2_400_000_000).abs() < 20_000_000, "{shown:?}");
    h.state_mut().chosen.clear();
    h.remove_cursor();
    h.get_by_label("Current").focus();
    h.step();
    h.key_press(Key::Enter);
    h.run_steps(2);
    let newest = h.state().answer().newest.as_ref().map(|p| p.tick).expect("a newest value");
    assert_eq!(h.state().chosen, [Chosen::Show(newest)]);
}

#[test]
fn a_moment_that_cannot_be_shown_is_not_chosen() {
    let end = Tick(3_000_000_000);
    let mut host = gapped(100, Span::Between(Tick(0), end), end);
    host.why_not_shown = Some("It was not recorded.");
    let mut h = harness(host);
    let middle = at(&h, 0.8);
    click(&mut h, middle, PointerButton::Primary);
    assert!(h.state().chosen.is_empty(), "{:?}", h.state().chosen);
    h.run_steps(2);
    assert!(h.query_by_label("It was not recorded.").is_some(), "the card says why");
}

#[test]
fn the_menu_offers_every_choice_by_the_pointer_and_by_a_key() {
    let end = Tick(3_000_000_000);
    let mut h = harness(gapped(100, Span::Between(Tick(0), end), end));
    let middle = at(&h, 0.8);
    click(&mut h, middle, PointerButton::Secondary);
    h.run_steps(2);
    assert!(h.get_by_label("Last 10 min").accesskit_node().is_disabled(), "it stays visible, off");
    h.get_by_label("Show on the timeline");
    let fitted = h.get_by_label("Fitted to the values").rect().center();
    click(&mut h, fitted, PointerButton::Primary);
    assert_eq!(h.state().chosen, [Chosen::Scale(Scale::Fitted)]);
    h.remove_cursor();
    h.run_steps(2);
    h.get_by_label("Current").focus();
    h.step();
    h.key_press_modifiers(Modifiers::SHIFT, Key::F10);
    h.run_steps(2);
    h.get_by_label("Show on the timeline");
}

#[test]
fn a_steady_value_is_said_once_with_its_unit() {
    let mut host = readings(&[0.069, 0.069, 0.069], "current");
    host.has_unit = true;
    let h = harness(host);
    let extremes = h.state().answer().extremes.clone().expect("values are shown");
    assert_eq!(extremes.text, "69.0 mA");
    let mut host = readings(&[0.069, 0.069_004, 0.069], "current");
    host.has_unit = true;
    let nearly = harness(host);
    let extremes = nearly.state().answer().extremes.clone().expect("values are shown");
    assert!(extremes.lowest < extremes.highest, "{extremes:?}");
    assert_eq!(extremes.text, "69.0 mA", "they read the same");
    let width = |h: &Harness<'_, Host>| h.state().seen.rect.expect("a body was drawn").width();
    let mut host = readings(&[0.069, 0.072, 0.069], "current");
    host.has_unit = true;
    assert_eq!(width(&h).to_bits(), width(&harness(host)).to_bits(), "nothing moves when the two part");
}

/// The texts of the two values in 100 frames of a lane of the last `span`, the width of its body the same in each.
fn texts_at_one_width(span: Millis<u32>, has_unit: bool) -> BTreeSet<String> {
    let mut host = gapped(2_000, Span::Last(span), Tick(3_000_000_000));
    host.has_unit = has_unit;
    let mut h = harness(host);
    let width = |h: &Harness<'_, Host>| h.state().seen.rect.expect("a body was drawn").width();
    let first = width(&h);
    let mut texts = BTreeSet::new();
    for _ in 0..100 {
        h.state_mut().now.0 += 50_000_000;
        h.step();
        let answer = h.state().answer();
        texts.extend(answer.extremes.as_ref().map(|e| e.text.clone()));
        assert_eq!(width(&h).to_bits(), first.to_bits(), "at {:?}: {:?}", h.state().now, answer.extremes);
    }
    texts
}

#[test]
fn the_two_values_keep_their_width_while_they_change() {
    let texts = texts_at_one_width(Millis::new(500), false);
    assert!(texts.len() > 10, "the values changed: {texts:?}");
}

#[test]
fn the_two_values_keep_their_width_while_their_unit_changes_its_prefix() {
    let texts = texts_at_one_width(Millis::new(100), true);
    let with = |unit: &str| texts.iter().filter(|t| t.ends_with(unit)).count();
    assert!(with(" mA") > 5 && with(" A") > 5, "both prefixes: {texts:?}");
}

#[test]
fn a_window_that_ends_after_the_last_value_still_says_it() {
    let mut host = readings(&[0.12, 0.48, 0.3], "current");
    let end = Tick(4 * READING);
    (host.span, host.now) = (Span::Between(Tick(0), end), end);
    let h = harness(host);
    let answer = h.state().answer();
    assert_eq!(answer.state, LaneState::Quiet, "the run ended before the window does");
    let newest = answer.newest.as_ref().expect("the last value");
    assert_eq!(newest.tick, Tick(2 * READING));
    assert!(newest.value.is_some_and(|v| (v - 0.3).abs() < 1e-6) && newest.text.starts_with("0.3"), "{newest:?}");
}

#[test]
fn a_lane_asks_for_a_frame_only_while_it_moves() {
    let last = Span::Last(Millis::new(1_000));
    let now = Tick(2_500_000_001);
    let mut h = harness(gapped(100, last, now));
    let pixel = Duration::from_millis(5);
    assert!(repaint_after(&h) <= pixel, "the next pixel is due: {:?}", repaint_after(&h));
    h.state_mut().above_px = 1_000.0;
    h.run_steps(FRAMES);
    assert_eq!(repaint_after(&h), Duration::MAX, "out of sight");
    let fixed = harness(gapped(100, Span::Between(Tick(0), Tick(1_000_000_000)), now));
    assert_eq!(repaint_after(&fixed), Duration::MAX, "a fixed stretch");
}

#[test]
fn a_warm_frame_allocates_its_texts_alone() {
    let warm = |n: usize| {
        let end = Tick(2_000_000_000 + PERIOD.0 * i64::try_from(n).expect("a few samples"));
        let host = gapped(n, Span::Between(Tick(0), end), end);
        let Host { sample, source, span, .. } = host;
        let clock = eventfull_samples::ns_clock().expect("a clock");
        let mut reader = LaneReader::new(Arc::clone(&sample.store), clock);
        let mut h = Harness::builder().with_size(vec2(420.0, 80.0)).build_ui(move |ui| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            reader.follow(ui.ctx(), end);
            let theme = Theme::for_egui(egui::Theme::Light);
            crate::alloc::count_this_thread();
            let answer = SmallLane::new(&source, "Current").span(span).show(ui, &mut reader, &mut Nobody, &theme);
            crate::alloc::count_no_more();
            assert!(answer.chosen.is_none());
        });
        h.run_steps(FRAMES);
        let before = crate::alloc::counted();
        h.step();
        crate::alloc::counted() - before
    };
    let (few, many) = (warm(20), warm(4_000));
    assert_eq!(few, many, "nothing is laid out again, however much the lane shows");
    assert!(few <= 32, "the texts it draws and answers with: {few}");
}

#[test]
fn a_reach_leaves_the_two_values_as_they_are() {
    let mut host = readings(&[1e-5, 2e-5, 4e-6], "current");
    host.reach = Some(0.01);
    let h = harness(host);
    let extremes = h.state().answer().extremes.clone().expect("values are shown");
    assert!((extremes.lowest - 4e-6).abs() < 1e-9 && (extremes.highest - 2e-5).abs() < 1e-9, "{extremes:?}");
}

#[test]
fn a_named_value_is_said_by_its_name_and_another_by_its_number() {
    let mut host = readings(&[0.0, 1.0, 0.0, 1.0, 1.0], "current");
    host.names = &[(0.0, "low"), (1.0, "high")];
    let mut h = harness(host);
    let answer = h.state().answer();
    assert_eq!(answer.extremes.as_ref().map(|e| e.text.as_str()), Some("low to high"));
    assert_eq!(answer.newest.as_ref().map(|p| (p.value, p.text.as_str())), Some((Some(1.0), "high")));
    let said = h.get_by_label("Current").accesskit_node().value().expect("the lane says its values");
    assert_eq!(said, "high, low to high");
    h.hover_at(at(&h, 0.1));
    h.run_steps(2);
    assert_eq!(h.state().answer().pointer.as_ref().map(|p| p.text.as_str()), Some("low"));
    assert!(h.query_by_label_contains("low, ").is_some(), "the card says the name");
    h.state_mut().names = &[(0.0, "off")];
    h.run_steps(2);
    let text = h.state().answer().extremes.as_ref().map(|e| e.text.clone()).expect("values are shown");
    assert!(text.starts_with("off to 1"), "other names at once, and a number without one: {text}");
}

#[test]
fn the_card_says_what_the_lane_measures_under_the_value() {
    let mut host = readings(&[0.12, 0.48, 0.3], "current");
    host.about = Some("What the board draws.");
    let mut h = harness(host);
    assert!(h.query_by_label("What the board draws.").is_none(), "only in the card");
    h.hover_at(at(&h, 0.5));
    h.run_steps(2);
    let help = h.get_by_label("What the board draws.").rect();
    let value = h.get_by_label_contains(", ").rect();
    assert!(help.top() >= value.bottom(), "{help:?} under {value:?}");
}

#[test]
fn a_lost_source_leaves_the_last_value_with_its_own_time() {
    for n in [3_usize, 600] {
        let sample = SampleStore::short(1).expect("a store");
        let mut told: Vec<_> = (0..n).map(|k| Some(reading(None, if k + 1 == n { 0.3 } else { 0.1 }))).collect();
        told.extend(vec![None; n]);
        let (_writer, track) = write_held_readings(&sample.store, "meter.held", &told).expect("readings");
        let ticks = |k: usize| Tick(READING * i64::try_from(k).expect("a few readings"));
        let end = ticks(2 * n);
        let mut h = harness(Host::of(sample, track, Some("current"), Span::Between(Tick(0), end), end));
        let answer = h.state().answer();
        assert_eq!(answer.state, LaneState::Quiet);
        let newest = answer.newest.as_ref().expect("the last value");
        assert!(newest.value.is_some_and(|v| (v - 0.3).abs() < 1e-6), "{newest:?}");
        // to a point of the lane
        assert!((newest.tick.0 - ticks(n - 1).0).abs() <= end.0 / 300, "{newest:?} of {n}");
        h.hover_at(at(&h, 0.75));
        h.run_steps(2);
        let gap = h.state().answer().pointer.clone().expect("the pointer is on the lane");
        assert_eq!(gap.value, None, "nothing was measured there: {gap:?}");
    }
}

/// A tick `ms` milliseconds after tick 0.
fn ms(ms: i64) -> Tick {
    Tick(ms * 1_000_000)
}

/// A lane of the last 8 s of a run still written: the current of its first track, on the timeline or not. Its second track
/// is another device's.
fn held(is_put: bool) -> (Harness<'static, Host>, HeldReadings) {
    let sample = SampleStore::short(1).expect("a store");
    let mut run = HeldReadings::begin(&sample.store, &["meter.held", "other.held"], is_put).expect("a run");
    run.tell(0, ms(0), Some(&reading(None, 0.5))).expect("a reading");
    run.cover(0, ms(0));
    let track = run.track(0).expect("the first track");
    let mut host = Host::of(sample, track, Some("current"), Span::Last(Millis::new(8_000)), ms(0));
    if !is_put {
        host.source.track.run = Some(run.run().id());
    }
    (harness(host), run)
}

/// Moves `h` on to `now` and gives the lane time to read.
fn move_on(h: &mut Harness<'_, Host>, now: Tick) {
    h.state_mut().now = now;
    h.run_steps(FRAMES);
}

fn newest(h: &Harness<'_, Host>) -> Option<f64> {
    h.state().answer().newest.as_ref().and_then(|p| p.value)
}

#[test]
fn a_value_that_stays_the_same_is_live_whatever_another_track_does() {
    for (is_put, other) in [(true, None), (true, Some(1_000)), (false, None), (false, Some(1_000))] {
        let (mut h, run) = held(is_put);
        if let Some(to) = other {
            run.cover(1, ms(to));
        }
        for now in (0..=20_000).step_by(100) {
            if now % 500 == 0 {
                run.cover(0, ms(now));
            }
            h.state_mut().now = ms(now);
            h.step();
            let answer = h.state().answer();
            assert_eq!((&answer.state, newest(&h)), (&LaneState::Live, Some(0.5)), "at {now} ms, {is_put} {other:?}");
        }
        move_on(&mut h, ms(20_000));
        let extremes = h.state().answer().extremes.clone().expect("a value is shown");
        assert_eq!((extremes.lowest, extremes.highest), (0.5, 0.5));
        let width = f64::from(h.state().seen.rect.expect("a body was drawn").width());
        let [line] = h.state().seen.lines.as_slice() else {
            panic!("one line: {:?}", h.state().seen.lines)
        };
        let ends = line.first().zip(line.last()).expect("two ends");
        assert!(ends.0.0 <= 0.0 && ends.1.0 >= width - 2.0, "over the window of {width}: {line:?}");
        assert!(line.iter().all(|p| p.1 == 0.5), "{line:?}");
        // nobody says that it still holds
        move_on(&mut h, ms(21_000));
        assert_eq!(h.state().answer().state, LaneState::Live, "a step may take that long");
        move_on(&mut h, ms(21_100));
        assert_eq!((&h.state().answer().state, newest(&h)), (&LaneState::Quiet, Some(0.5)));
        run.cover(0, ms(21_100));
        h.run_steps(FRAMES);
        assert_eq!(h.state().answer().state, LaneState::Live, "said again");
    }
}

#[test]
fn a_value_that_comes_back_unchanged_goes_on_after_the_gap() {
    for is_put in [true, false] {
        let (mut h, mut run) = held(is_put);
        run.cover(0, ms(2_000));
        run.tell(0, ms(2_000), None).expect("lost");
        run.cover(0, ms(4_000));
        move_on(&mut h, ms(4_000));
        assert_eq!((&h.state().answer().state, newest(&h)), (&LaneState::Quiet, Some(0.5)), "lost, {is_put}");
        run.tell(0, ms(5_000), Some(&reading(None, 0.5))).expect("the same again");
        run.cover(0, ms(6_000));
        move_on(&mut h, ms(6_000));
        assert_eq!((&h.state().answer().state, newest(&h)), (&LaneState::Live, Some(0.5)), "{is_put}");
        let px_per_s = f64::from(h.state().seen.rect.expect("a body was drawn").width()) / 8.0;
        let at_s: Vec<Vec<f64>> = h.state().seen.lines.iter().map(|l| l.iter().map(|p| p.0 / px_per_s - 2.0).collect()).collect();
        let [before, after] = at_s.as_slice() else {
            panic!("a line on each side of the gap: {at_s:?}")
        };
        let ends = |l: &[f64]| (l.first().copied().unwrap_or(f64::NAN), l.last().copied().unwrap_or(f64::NAN));
        let near = |(a, b): (f64, f64), (c, d): (f64, f64)| (a - c).abs() < 0.05 && (b - d).abs() < 0.05;
        assert!(near(ends(before), (0.0, 2.0)) && near(ends(after), (5.0, 6.0)), "{at_s:?}");
        // only the value after the gap is left in the window
        run.cover(0, ms(12_000));
        move_on(&mut h, ms(12_000));
        let answer = h.state().answer();
        assert_eq!(answer.extremes.as_ref().map(|e| (e.lowest, e.highest)), Some((0.5, 0.5)), "{is_put}");
        // lost again: it was measured last where it came back
        run.tell(0, ms(12_000), None).expect("lost");
        run.cover(0, ms(14_000));
        move_on(&mut h, ms(14_000));
        let answer = h.state().answer();
        assert_eq!(answer.state, LaneState::Quiet);
        let tick = answer.newest.as_ref().expect("the last value").tick;
        assert!((tick.0 - ms(5_000).0).abs() < 50_000_000, "{tick:?}, {is_put}");
    }
}

/// Twenty lanes of the last 8 s of the first track of [HeldReadings], and what each answered.
struct Rack {
    sample: SampleStore,
    reader: Option<LaneReader>,
    source: LaneSource,
    now: Tick,
    answers: Vec<SmallLaneAnswer>,
}

/// Lanes in a [Rack].
const LANES: usize = 20;
/// Those of them laid out in one frame because time moved them on.
const TURNS: usize = 4;

/// A rack over a run that measured 0.5 at tick 0.
fn rack() -> (Harness<'static, Rack>, HeldReadings) {
    let sample = SampleStore::short(1).expect("a store");
    let mut run = HeldReadings::begin(&sample.store, &["meter.held"], true).expect("a run");
    run.tell(0, ms(0), Some(&reading(None, 0.5))).expect("a reading");
    run.cover(0, ms(0));
    let source = LaneSource {
        track: LaneTrack::of(run.track(0).expect("the track")),
        field: Some("current".to_owned()),
    };
    let host = Rack { sample, reader: None, source, now: ms(0), answers: Vec::new() };
    let mut h = Harness::builder().with_size(vec2(420.0, 900.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        |ui, s: &mut Rack| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let clock = || eventfull_samples::ns_clock().expect("a clock");
            let reader = s.reader.get_or_insert_with(|| LaneReader::new(Arc::clone(&s.sample.store), clock()));
            reader.follow(ui.ctx(), s.now);
            let theme = Theme::for_egui(egui::Theme::Light);
            s.answers.clear();
            for k in 0..LANES {
                let name = format!("Current {k}");
                let lane = SmallLane::new(&s.source, &name).size(vec2(400.0, 40.0)).span(Span::Last(Millis::new(8_000)));
                s.answers.push(lane.show(ui, reader, &mut Nobody, &theme));
            }
        },
        host,
    );
    h.run_steps(FRAMES);
    (h, run)
}

/// The lanes of `h` whose newest value is `value`.
fn that_say(h: &Harness<'_, Rack>, value: f64) -> usize {
    let says = |a: &&SmallLaneAnswer| a.newest.as_ref().and_then(|p| p.value) == Some(value);
    h.state().answers.iter().filter(says).count()
}

#[test]
fn a_new_value_reaches_many_lanes_a_few_in_each_frame() {
    let (mut h, mut run) = rack();
    assert_eq!(that_say(&h, 0.5), LANES);
    run.tell(0, ms(1_000), Some(&reading(None, 0.75))).expect("a reading");
    run.cover(0, ms(1_000));
    h.state_mut().now = ms(1_000);
    for frame in 1..=LANES / TURNS {
        h.step();
        assert_eq!(that_say(&h, 0.75), frame * TURNS, "frame {frame}");
        let next = h.output().viewport_output[&ViewportId::ROOT].repaint_delay;
        assert!(frame == LANES / TURNS || next.is_zero(), "the lanes that wait ask for a frame at once: {next:?}");
    }
}

#[test]
fn many_lanes_of_a_steady_value_stay_live() {
    let (mut h, run) = rack();
    for now in (0..=10_000).step_by(20) {
        if now % 500 == 0 {
            run.cover(0, ms(now));
        }
        h.state_mut().now = ms(now);
        h.step();
        assert_eq!(that_say(&h, 0.5), LANES, "at {now} ms");
        assert!(h.state().answers.iter().all(|a| a.state == LaneState::Live), "at {now} ms");
    }
}
