//! What a keep rule does to a lane (TL-395): a bar over each kept stretch with its card, its click and its menu, the edge
//! of the window, the sign on the head with its card and its menu, and what is kept by hand and let go.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions, SnapshotResults};
use eventfull_core::{
    Actor, ActorId, EntryRef, FactRef, ItemRef, KeepRule, KeepWindow, NamedByOwned, OnHungJudge, OnKeptFull, RunId, TrackId, UndoKinds,
};
use eventfull_samples::keep::{KEEP_ITEM_EVERY, KeepSample};
use eventfull_store::{Judge, KeepAsk};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{EditEvent, Frame, Timeline, keep_labels};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, Selection, ViewState, Window};
use exact_units::{Bytes, Nanos};

use crate::{cpu_harness, texts_at};

const WIDTH: f32 = 1000.0;
const HIGH: f32 = 480.0;
const MS: i64 = 1_000_000;
const MIB: u64 = 1 << 20;
/// How long the window drawn is.
const SHOWN_MS: i64 = 2_000;
/// Items of [SHOWN_MS].
const ITEMS: usize = 20_000;
/// The window of [rule], in time.
const WINDOW_MS: i64 = 500;

struct S {
    sample: KeepSample,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    edits: Vec<EditEvent>,
}

impl S {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("a timeline")
    }

    fn at(&self) -> (RunId, TrackId) {
        (self.sample.run(), self.sample.track)
    }

    fn lane(&self) -> Rect {
        self.timeline().lane_rect(self.sample.track).expect("the lane on screen")
    }

    /// The spans its track keeps.
    fn kept(&self) -> Vec<TickSpan> {
        self.sample.store.kept_spans(self.at()).iter().map(|k| k.span).collect()
    }

    /// The entry the last edit made.
    fn made(&self) -> EntryRef {
        match self.edits.last() {
            Some(EditEvent::Made(entry)) => *entry,
            other => panic!("an entry: {other:?}"),
        }
    }
}

/// A window of `age_ms`, and of more bytes than are recorded in that time, so its age decides what goes. Without the bytes
/// its pieces would be as long as the window and wait for a batch of eight: nothing would go within [SHOWN_MS].
fn window(age_ms: i64) -> KeepWindow {
    let age = u64::try_from(age_ms).expect("positive");
    KeepWindow {
        age: Some(Nanos::new(age * MS as u64)),
        bytes: Some(Bytes::new(age * 16 * MIB / 1000)),
    }
}

/// A window of [WINDOW_MS] with room for 64 MiB of kept stretches.
fn rule() -> KeepRule {
    KeepRule::new(window(WINDOW_MS), Bytes::new(2 * MIB), Bytes::new(64 * MIB))
}

fn ms(from: i64, to: i64) -> TickSpan {
    TickSpan::new(Tick(from * MS), Tick(to * MS)).expect("ordered")
}

/// A sample under `rule`, before its first item.
fn sample(rule: Option<KeepRule>) -> KeepSample {
    let s = KeepSample::new().expect("sample");
    if let Some(rule) = rule {
        s.store.set_keep_rule(None, (s.run(), s.track), rule).expect("a rule");
    }
    s
}

/// A sample under [rule] and recorded over [SHOWN_MS], `asks` kept as soon as half of it is there.
fn recorded<const N: usize>(asks: [KeepAsk; N]) -> KeepSample {
    recorded_with(|_| asks)
}

/// [recorded], what is kept made from the sample.
fn recorded_with<const N: usize>(asks: impl FnOnce(&KeepSample) -> [KeepAsk; N]) -> KeepSample {
    let mut s = sample(Some(KeepRule { window: window(1_000), ..rule() }));
    s.push(ITEMS / 2).expect("items");
    for ask in asks(&s) {
        s.store.keep(None, (s.run(), s.track), ask).expect("kept");
    }
    s.store.set_keep_rule(None, (s.run(), s.track), rule()).expect("a shorter window");
    s.push(ITEMS / 2).expect("items");
    s
}

/// `span` kept by `by` for item `item`.
fn ask(span: TickSpan, by: NamedByOwned, item: Option<ItemRef>) -> KeepAsk {
    KeepAsk {
        span,
        by,
        item,
        why: Some("NACK at 0x50\nsecond line".to_owned()),
    }
}

fn harness(sample: KeepSample, mode: Mode) -> Harness<'static, S> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("window");
    let s = S {
        sample,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("keep"),
        edits: Vec::new(),
    };
    let theme = Theme::of(mode);
    let mut h = cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
            let frame = Frame {
                title: "keep",
                clock_name: "host · 1 ns",
                markers: &[],
                run: Some(ms(0, SHOWN_MS)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let r = timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            s.edits.extend(r.edit);
        },
        s,
    );
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, S>) {
    for _ in 0..40 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// A point `down` points into the lane at `at_ms` of the window drawn.
fn on_lane(h: &Harness<'_, S>, at_ms: i64, down: f32) -> Pos2 {
    let lane = h.state().lane();
    pos2(lane.left() + lane.width() * at_ms as f32 / SHOWN_MS as f32, lane.top() + down)
}

fn click(h: &mut Harness<'_, S>, at: Pos2, button: PointerButton) {
    h.event(Event::PointerMoved(at));
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

fn key(h: &mut Harness<'_, S>, key: Key, modifiers: Modifiers) {
    for pressed in [true, false] {
        h.event(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
    }
    h.run_steps(2);
}

/// The texts of the card where the pointer rests at `at`, any other one put away; none while none is up.
fn card(h: &mut Harness<'_, S>, at: Pos2) -> Vec<String> {
    h.hover_at(at);
    // the card of a thing the pointer left stays up for that long
    let grace = Theme::LIGHT.motion.hover_grace.as_secs_f32();
    h.run_steps((grace * 60.0).ceil() as usize + 4);
    let rect = h.state().timeline().thing_popup();
    rect.map(|r| texts_at(h, r)).unwrap_or_default()
}

/// Whether a text of `texts` holds `part`.
fn says(texts: &[String], part: &str) -> bool {
    texts.iter().any(|t| t.contains(part))
}

/// Where the sign of the lane is, by its name for assistive tools; none where it has none.
fn sign(h: &Harness<'_, S>) -> Option<Rect> {
    h.query_by_label_contains("Keep rule: ").map(|n| n.rect())
}

fn image(h: &mut Harness<'_, S>, name: &str) {
    h.event(Event::PointerGone);
    h.run_steps(4);
    h.snapshot_options(format!("keep_{name}"), &SnapshotOptions::new().threshold(1.0).max_failed_pixels(40));
}

/// The bar of a stretch says who asked, for which item and why, in one line; a click selects the item.
#[test]
fn a_bar_says_who_asked_and_a_click_goes_to_the_item() {
    let item_of = |s: &KeepSample| ItemRef { run: s.run(), track: s.track, ordinal: 5_500 };
    let s = recorded_with(|s| [ask(ms(500, 600), NamedByOwned::Judge("I2C decode".to_owned()), Some(item_of(s)))]);
    let item = item_of(&s);
    let mut h = harness(s, Mode::Light);
    let at = on_lane(&h, 550, 1.5);
    let texts = card(&mut h, at);
    for part in ["Kept by I2C decode", "item 5500 of", "NACK at 0x50 second line", "goes to the item"] {
        assert!(says(&texts, part), "{part}: {texts:?}");
    }
    assert!(h.state().timeline().hover_popup().is_none(), "one card, the stretch's");
    click(&mut h, at, PointerButton::Primary);
    assert_eq!(h.state().view.selection().items(), [item]);
    let below = on_lane(&h, 550, 20.0);
    assert!(!says(&card(&mut h, below), "Kept by"), "off the bar the lane's own card");
}

/// A trigger's and a hand's stretches name themselves, and one for no item says where a click goes.
#[test]
fn a_bar_names_a_trigger_and_a_hand() {
    let s = recorded([
        ask(ms(200, 300), NamedByOwned::Trigger("over current".to_owned()), None),
        KeepAsk { why: None, ..ask(ms(600, 700), NamedByOwned::Hand, None) },
    ]);
    let mut h = harness(s, Mode::Light);
    for (at_ms, title) in [(250, "Kept by trigger over current"), (650, "Kept by hand")] {
        let at = on_lane(&h, at_ms, 1.5);
        let texts = card(&mut h, at);
        assert!(says(&texts, title), "{title}: {texts:?}");
        assert!(says(&texts, "goes to its start"), "{texts:?}");
    }
}

/// The right click on a bar lets the stretch go, and the entry's undo holds it again.
#[test]
fn a_stretch_is_let_go_from_its_bar_and_held_again() {
    let mut h = harness(recorded([ask(ms(1_600, 1_700), NamedByOwned::Hand, None)]), Mode::Light);
    let at = on_lane(&h, 1_650, 1.5);
    click(&mut h, at, PointerButton::Secondary);
    h.get_by_label(keep_labels::LET_GO).click();
    h.run_steps(3);
    assert_eq!(h.state().kept(), []);
    assert!(h.query_by_label(keep_labels::LET_GO).is_none(), "the menu is closed");
    assert!(!says(&card(&mut h, at), "Kept by hand"), "no bar any more");
    let entry = h.state().made();
    h.state().sample.store.undo_entry(entry).expect("undone");
    assert_eq!(h.state().kept(), [ms(1_600, 1_700)]);
}

/// The edge of the window lies its length behind the newest data, and its card says what goes next.
#[test]
fn the_edge_of_the_window_says_what_goes_next() {
    let mut h = harness(recorded([]), Mode::Light);
    let at = on_lane(&h, SHOWN_MS - WINDOW_MS, 1.5);
    let texts = card(&mut h, at);
    assert!(says(&texts, "Edge of the window"), "{texts:?}");
    assert!(says(&texts, "goes next"), "{texts:?}");
}

/// The sign's card has the rule's settings and what the track holds; its menu keeps what just happened.
#[test]
fn the_sign_tells_the_rule_and_keeps_what_just_happened() {
    let mut h = harness(recorded([ask(ms(500, 600), NamedByOwned::Hand, None)]), Mode::Light);
    let at = sign(&h).expect("a sign").center();
    let texts = card(&mut h, at);
    for part in [
        "Keep rule",
        "window",
        "keeps past it",
        "if one hangs",
        "held in the window",
        "1 stretch kept",
    ] {
        assert!(says(&texts, part), "{part}: {texts:?}");
    }
    assert!(!says(&texts, "needs a look"), "all is well: {texts:?}");
    click(&mut h, at, PointerButton::Primary);
    h.get_by_label(keep_labels::JUST_HAPPENED).click();
    h.run_steps(3);
    let kept = h.state().kept();
    let newest = Tick(h.state().sample.edge().0 - KEEP_ITEM_EVERY.0);
    let window = kept.last().expect("the window kept");
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(
        window.start().0 <= newest.0 - WINDOW_MS * MS && window.end() > newest,
        "the whole window: {window:?}"
    );
}

/// A judge that holds data past half of what may wait, one past all of it, and a recording that stopped each warn.
#[test]
fn the_sign_warns_of_a_judge_behind() {
    /// The sample of `rule` with a judge that looked at nothing, recorded until it is told to stop.
    fn behind(rule: KeepRule, items: usize) -> (KeepSample, Judge) {
        let rule_stops = rule.hung == OnHungJudge::StopRecording;
        let mut s = sample(Some(rule));
        let judge = s.store.add_judge((s.run(), s.track), "I2C decode").expect("a judge");
        assert_eq!(s.push(items).is_err(), rule_stops, "the rule alone stops the recording");
        (s, judge)
    }
    let waits = KeepRule { wait_max: Bytes::new(64 * MIB), ..rule() };
    let stops = KeepRule { hung: OnHungJudge::StopRecording, ..rule() };
    let cases = [
        ("behind", KeepRule { wait_max: Bytes::new(20 * MIB), ..waits.clone() }, "is behind"),
        ("unseen", rule(), "went before every judge"),
        ("stopped", stops, "The recording stopped"),
    ];
    let mut images = SnapshotResults::new();
    for (name, rule, says_so) in cases {
        let (s, judge) = behind(rule, ITEMS);
        let mut h = harness(s, Mode::Light);
        let at = sign(&h).unwrap_or_else(|| panic!("{name}: a sign")).center();
        assert!(h.query_by_label_contains(says_so).is_some(), "{name}: assistive tools are told");
        let texts = card(&mut h, at);
        for part in ["needs a look", says_so, "judge I2C decode", "has looked at nothing yet"] {
            assert!(says(&texts, part), "{name}, {part}: {texts:?}");
        }
        image(&mut h, &format!("sign_{name}"));
        images.extend_harness(&mut h);
        drop(judge);
    }
    let (s, judge) = behind(waits, ITEMS / 2);
    assert!(is_quiet(s), "a judge with most of its wait left is no warning");
    drop(judge);
}

/// Whether the sign of `s` warns of nothing.
fn is_quiet(s: KeepSample) -> bool {
    let h = harness(s, Mode::Light);
    assert!(sign(&h).is_some(), "a sign");
    h.query_by_label_contains("is behind").is_none()
}

/// Kept data at its limit says what gives way.
#[test]
fn the_sign_warns_of_a_full_budget() {
    for (full, says_so) in [
        (OnKeptFull::KeepFirst, "new stretches are not kept"),
        (OnKeptFull::KeepNewest, "the oldest stretches go"),
    ] {
        let mut s = sample(Some(KeepRule { kept_max: Bytes::new(3 * MIB), full, ..rule() }));
        // 100 ms recorded and kept at a time, 15 MB of them in all
        for from in (0..1_500).step_by(100) {
            s.push(ITEMS / 20).expect("items");
            let hand = ask(ms(from, from + 100), NamedByOwned::Hand, None);
            s.store.keep(None, (s.run(), s.track), hand).expect("asked");
        }
        s.push(ITEMS / 4).expect("items");
        assert!(s.store.is_kept_full((s.run(), s.track)), "{full:?}: {:?}", s.store.keep_now((s.run(), s.track)));
        let h = harness(s, Mode::Light);
        assert!(h.query_by_label_contains(says_so).is_some(), "{full:?}");
    }
}

/// Shift+K keeps the window as it is now, and one undo lets it go.
#[test]
fn a_key_keeps_what_just_happened() {
    let mut h = harness(recorded([]), Mode::Light);
    key(&mut h, Key::K, Modifiers::SHIFT);
    assert_eq!(h.state().kept().len(), 1, "{:?}", h.state().edits);
    let entry = h.state().made();
    assert!(matches!(entry, EntryRef::Fact(FactRef { .. })), "{entry:?}");
    h.state().sample.store.undo_entry(entry).expect("undone");
    assert_eq!(h.state().kept(), []);
}

/// A host without an editor names who keeps: the key's keep and a stretch let go are theirs, and their undo takes back each.
#[test]
fn a_host_names_who_keeps() {
    const PERSON: Actor = Actor { id: ActorId(7), session: 1 };
    let mut h = harness(recorded([]), Mode::Light);
    h.state_mut().timeline.as_mut().expect("a timeline").set_keep_actor(Some(PERSON));
    let newest_by = |h: &Harness<'_, S>| h.state().sample.store.undo_next_by(PERSON, UndoKinds::NONE).map(|u| u.edit);
    assert_eq!(newest_by(&h), None);

    key(&mut h, Key::K, Modifiers::SHIFT);
    let EntryRef::Fact(kept) = h.state().made() else {
        panic!("a fact of the run")
    };
    assert_eq!(newest_by(&h), Some(EntryRef::Fact(kept)));

    let said = h.state_mut().timeline.as_mut().expect("a timeline").let_kept_go(kept);
    assert!(matches!(said, EditEvent::Made(entry) if newest_by(&h) == Some(entry)), "{said:?}");
    assert_eq!(h.state().kept(), []);

    h.state().sample.store.undo_as(PERSON).expect("undone");
    assert_eq!(h.state().kept().len(), 1);
    h.state().sample.store.undo_as(PERSON).expect("undone");
    assert_eq!(h.state().kept(), []);
}

/// The selection's menu keeps the selected stretch; what is gone already is refused, saying so.
#[test]
fn the_selection_is_kept_by_hand() {
    let mut h = harness(recorded([]), Mode::Light);
    h.state_mut().view.select(Selection::range_only(ms(1_600, 1_700)));
    settle(&mut h);
    let at = on_lane(&h, 1_650, 20.0);
    click(&mut h, at, PointerButton::Secondary);
    h.get_by_label(keep_labels::KEEP_SELECTION).click();
    h.run_steps(3);
    assert_eq!(h.state().kept(), [ms(1_600, 1_700)]);

    let gone = h.state().sample.store.rule_gone_to(h.state().at()).expect("something went");
    let old = TickSpan::new(Tick(0), Tick(gone.0 / 2)).expect("ordered");
    let s = h.state_mut();
    s.view.select(Selection::range_only(old));
    let said = s.timeline.as_mut().expect("a timeline").keep_selection(&s.view);
    assert!(matches!(&said, EditEvent::Refused(why) if why.contains("already")), "{said:?}");
    assert_eq!(h.state().kept().len(), 1);
}

/// A track without a rule has no sign, no edge and no bar, and its key says that there is no rule.
#[test]
fn a_track_without_a_rule_looks_as_before() {
    let mut s = sample(None);
    s.push(ITEMS).expect("items");
    let mut h = harness(s, Mode::Light);
    assert!(sign(&h).is_none());
    for at_ms in [550, SHOWN_MS - WINDOW_MS] {
        let at = on_lane(&h, at_ms, 1.5);
        let texts = card(&mut h, at);
        assert!(!says(&texts, "Kept") && !says(&texts, "Edge of the window"), "{texts:?}");
    }
    key(&mut h, Key::K, Modifiers::SHIFT);
    assert!(
        matches!(h.state().edits.last(), Some(EditEvent::Refused(why)) if why.contains("keep rule")),
        "{:?}",
        h.state().edits
    );
}

/// Bars, the edge, the hole of what went and the quiet sign, in both themes.
#[test]
fn a_lane_under_a_rule_as_drawn() {
    let mut images = SnapshotResults::new();
    for (mode, name) in [(Mode::Light, "lane_light"), (Mode::Dark, "lane_dark")] {
        let s = recorded([
            ask(ms(500, 600), NamedByOwned::Judge("I2C decode".to_owned()), None),
            ask(ms(700, 701), NamedByOwned::Hand, None),
        ]);
        let mut h = harness(s, mode);
        image(&mut h, name);
        images.extend_harness(&mut h);
    }
}
