//! A track's inspector (TL-328): a window of its own per track, its rail, its keys and what it reads.

use egui::accesskit::Role;
use egui::{Key, Pos2, Rect};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::widget::{Timeline, TimelineOptions};
use eventfull_view::holes::HoleKind;
use eventfull_view::inspect::section::Section;

use crate::widget::{State, drag, harness_of, harness_sized, harness_themed, settle, state_of, until};

/// The harness over the video sample, its lanes read; two of its tracks.
fn sample() -> (Harness<'static, State>, [TrackId; 2]) {
    let mut h = harness_of(state_of(SampleStore::with_video(5).expect("sample store")));
    settle(&mut h, 8);
    let facts = &h.state().timeline.as_ref().expect("timeline").lanes().groups;
    let mut lanes = facts.iter().flat_map(|g| g.pinned.iter().chain(&g.entries)).filter_map(|e| match e {
        eventfull_view::lanes::Entry::Track { track, .. } => Some(track.track),
        _ => None,
    });
    let two = [lanes.next().expect("a lane"), lanes.next().expect("a second lane")];
    drop(lanes);
    (h, two)
}

pub(crate) fn inspect(h: &mut Harness<'_, State>, track: TrackId, section: Section) {
    h.state_mut().timeline.as_mut().expect("timeline").inspect(LaneTrack::of(track), section);
    until(h, "the window", |s| rect(s, track).is_some());
    h.run_steps(2);
}

fn rect(s: &State, track: TrackId) -> Option<Rect> {
    s.timeline.as_ref()?.inspector_rect(LaneTrack::of(track))
}

fn open(h: &Harness<'_, State>) -> Vec<(TrackId, Section)> {
    let t = h.state().timeline.as_ref().expect("timeline");
    t.inspected().map(|(l, s)| (l.track, s)).collect()
}

/// It opens at the section asked for; asked again it goes to the other section and stays one window.
#[test]
fn it_opens_at_the_section_asked_for() {
    let (mut h, [a, _]) = sample();
    inspect(&mut h, a, Section::Storage);
    assert_eq!(open(&h), [(a, Section::Storage)]);
    assert!(h.query_by_label_contains("the chunks in the file").is_some(), "the page of the section stands");
    inspect(&mut h, a, Section::Time);
    assert_eq!(open(&h), [(a, Section::Time)]);
    assert!(h.query_by_label_contains("the chunks in the file").is_none(), "the page before is gone");
}

/// Two tracks have their windows open side by side, each at its own section; Close closes its own alone.
#[test]
fn two_tracks_have_two_windows() {
    let (mut h, [a, b]) = sample();
    inspect(&mut h, a, Section::Storage);
    inspect(&mut h, b, Section::Time);
    assert_eq!(open(&h), [(a, Section::Storage), (b, Section::Time)]);
    let (ra, rb) = (rect(h.state(), a).expect("open"), rect(h.state(), b).expect("open"));
    assert_ne!(ra.min, rb.min, "the second window leaves the first one's head in sight");
    let close = h
        .get_all_by_label("Close")
        .find(|n| rb.contains(n.rect().center()) && n.rect().right() > ra.right())
        .expect("the front window's Close");
    close.click();
    h.run_steps(2);
    assert_eq!(open(&h), [(a, Section::Storage)]);
}

/// The arrows walk the rail from the section open and stop at its ends; Escape closes the window.
#[test]
fn the_keyboard_walks_the_rail_and_closes() {
    let (mut h, [a, _]) = sample();
    inspect(&mut h, a, Section::Overview);
    let press = |h: &mut Harness<'_, State>, key| {
        h.key_press(key);
        h.run_steps(2);
        open(h).first().map(|(_, s)| *s)
    };
    assert_eq!(press(&mut h, Key::ArrowUp), Some(Section::Overview), "nothing stands above the first");
    for s in Section::ALL.into_iter().skip(1) {
        assert_eq!(press(&mut h, Key::ArrowDown), Some(s));
    }
    assert_eq!(press(&mut h, Key::ArrowDown), Some(Section::Time), "nothing stands below the last");
    assert_eq!(press(&mut h, Key::ArrowUp), Some(Section::MadeFrom));
    assert_eq!(press(&mut h, Key::Escape), None);
}

/// Show in lanes scrolls the lanes to the window's track.
#[test]
fn show_in_lanes_scrolls_to_the_track() {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let mut h = harness_sized(state_of(sample), TimelineOptions::default(), [900.0, 230.0]);
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.lane_scroll().abs() < f32::EPSILON, "the lanes stand at their start");
    let entries = t.lanes().groups.iter().rev().flat_map(|g| g.entries.iter().rev());
    let mut from_the_last = entries.filter_map(|e| match e {
        eventfull_view::lanes::Entry::Track { track, .. } => Some(track.track),
        _ => None,
    });
    let last = from_the_last.next().expect("a lane");
    assert_eq!(t.name_rect(last), None, "the last lane starts out of sight");
    inspect(&mut h, last, Section::Overview);
    click(&mut h, "Show in lanes");
    let in_sight = |t: &Timeline| t.lane_scroll() > 0.0 && t.name_rect(last).is_some();
    until(&mut h, "the last lane in sight", |s| s.timeline.as_ref().is_some_and(in_sight));
}

/// Steps until a widget's label contains `text`.
fn until_label(h: &mut Harness<'_, State>, text: &str) {
    for _ in 0..200 {
        h.step();
        if h.query_all_by_label_contains(text).next().is_some() {
            return;
        }
    }
    panic!("no label contains {text:?} after 200 frames");
}

pub(crate) fn has(h: &Harness<'_, State>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// The Type section of the last track `sample` adds, once `ready` stands in it.
fn type_page(sample: SampleStore, ready: &str) -> (Harness<'static, State>, TrackId) {
    let track = *sample.more.last().expect("a track added");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Type);
    until_label(&mut h, ready);
    (h, track)
}

pub(crate) fn click(h: &mut Harness<'_, State>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

/// The Type section says each field's type, unit and text as the file's definition has them, and the rail the type.
#[test]
fn the_type_of_the_items_is_read_from_the_file() {
    let (h, _) = type_page(SampleStore::with_bursts(5).expect("sample store"), "The largest magnitude of a sample");
    for text in [
        "centroid",
        "Hz",
        "Whether the burst was cut",
        "21 bytes before compression",
        "Burst, wire w4.",
    ] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
}

/// A section left closed reads nothing: its page begins to read in the frame it opens.
#[test]
fn a_section_reads_once_it_opens() {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("bursts");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Storage);
    until_label(&mut h, "Burst, wire w4.");
    h.state_mut().timeline.as_mut().expect("timeline").inspect(LaneTrack::of(track), Section::Type);
    h.step();
    assert!(has(&h, "Reading the definition of the type."));
    assert!(!h.state().timeline.as_ref().expect("timeline").settled(), "a picture waits for the read");
    until_label(&mut h, "The largest magnitude of a sample");
}

/// The `ww_self` tab shows the type's own record; a number in it leads to that entry, and Back returns.
#[test]
fn a_number_of_the_record_leads_to_its_entry_and_back() {
    let (mut h, _) = type_page(SampleStore::with_bursts(5).expect("sample store"), "The largest magnitude of a sample");
    click(&mut h, "ww_self");
    assert!(has(&h, "Struct Burst"));
    let link = h.get_all_by_role(egui::accesskit::Role::Link).next().expect("a field names an entry");
    link.click();
    h.run_steps(3);
    assert!(!has(&h, "Struct Burst"), "another entry stands");
    let back = h.query_all_by_label_contains("Back to").next().expect("the way back");
    back.click();
    h.run_steps(3);
    assert!(has(&h, "Struct Burst"));
    assert!(!has(&h, "Back to"), "nothing stands before the first entry");
}

/// A click on a field of the record shows its text alone, a second one the whole entry again; Copy all copies it.
#[test]
fn a_field_of_the_record_shows_its_own_text() {
    let (mut h, _) = type_page(SampleStore::with_bursts(5).expect("sample store"), "The largest magnitude of a sample");
    click(&mut h, "ww_self");
    let copied = |h: &mut Harness<'_, State>| {
        h.get_by_label("Copy all").click();
        // the frame that takes the click is the one that copies
        for _ in 0..3 {
            h.step();
            for c in &h.output().platform_output.commands {
                if let egui::OutputCommand::CopyText(t) = c {
                    return t.clone();
                }
            }
        }
        panic!("nothing was copied");
    };
    let whole = copied(&mut h);
    let field = |h: &mut Harness<'_, State>| {
        let row = h
            .query_all_by_label_contains("energy")
            .find(|n| n.accesskit_node().role() != egui::accesskit::Role::Label);
        row.expect("the row of energy").click();
        h.run_steps(3);
    };
    field(&mut h);
    let one = copied(&mut h);
    assert!(one.len() < whole.len() && one.contains("energy"), "{one}");
    assert!(!one.contains("centroid"));
    field(&mut h);
    assert_eq!(copied(&mut h), whole);
}

/// A series has its numbers in place of fields: the sample, its unit, and how often one comes.
#[test]
fn a_series_shows_its_numbers() {
    let (h, _) = type_page(SampleStore::with_channel_series(5).expect("sample store"), "Sample every");
    for text in ["i16", "signed, 16 bit", "Channels", "exactly"] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
}

/// A grid says where the cells of its axis lie, in the axis's unit.
#[test]
fn a_grid_shows_its_axes() {
    let (h, _) = type_page(SampleStore::with_spectrogram(5).expect("sample store"), "Column every");
    for text in ["0 to ", "Hz, every ", "Chunk"] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
}

/// The window at `section` of the bursts track in `theme`, both tabs of Type among them.
fn pictures(theme: egui::Theme, name: &str) {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("bursts");
    let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1180.0, 800.0]), Some(theme));
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Type);
    until_label(&mut h, "The largest magnitude of a sample");
    h.run_steps(3);
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(60);
    h.snapshot_options(format!("inspector_type_{name}"), &options);
    click(&mut h, "ww_self");
    h.snapshot_options(format!("inspector_record_{name}"), &options);
}

#[test]
fn the_window_in_the_light_theme() {
    pictures(egui::Theme::Light, "light");
}

#[test]
fn the_window_in_the_dark_theme() {
    pictures(egui::Theme::Dark, "dark");
}

const MS: i64 = 1_000_000;
/// How the label of a strip starts: the producer of the samples, then its run.
const STRIP: &str = "samples ";

/// The section `section` of `track`, once `ready` stands in it.
fn page(sample: SampleStore, (track, section): (TrackId, Section), ready: &str) -> Harness<'static, State> {
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    inspect(&mut h, track, section);
    until_label(&mut h, ready);
    h
}

/// The frames of the CAN bus with a track derived from it and from its errors.
fn derived() -> (SampleStore, TrackId) {
    let sample = SampleStore::short(7).expect("samples");
    let over = TickSpan::new(Tick(0), Tick(1_000 * MS)).expect("a span");
    let made = sample.derived("can0.late", (&["can0.frames", "can0.errors"], Some(over)), &[10, 20]);
    (sample, made.expect("derived"))
}

/// How many buttons have `text` in their label, and the place of the first.
fn buttons(h: &Harness<'_, State>, text: &str) -> (usize, Option<Pos2>) {
    let all: Vec<Pos2> = h
        .query_all_by_label_contains(text)
        .filter(|n| n.accesskit_node().role() == Role::Button)
        .map(|n| n.rect().center())
        .collect();
    (all.len(), all.first().copied())
}

/// Clicks the one button with `text` in its label.
fn press_button(h: &mut Harness<'_, State>, text: &str) {
    let (count, at) = buttons(h, text);
    assert_eq!(count, 1, "one button says {text:?}");
    drag(h, at.expect("the button"), egui::Vec2::ZERO, egui::PointerButton::Primary);
    h.run_steps(3);
}

/// The box of an input opens that track in the window; the box of the track looked at does nothing.
#[test]
fn a_box_of_the_chain_opens_its_track() {
    let (sample, track) = derived();
    let input = sample.tracks[0];
    let mut h = page(sample, (track, Section::MadeFrom), "What it read");
    assert_eq!(buttons(&h, "can0.late: 2 items").0, 0, "the track looked at opens nothing");
    press_button(&mut h, "can0.frames: ");
    assert!(open(&h).contains(&(input, Section::MadeFrom)), "{:?}", open(&h));
}

/// An input shown from another run since it was read says so on its line and under the inputs.
#[test]
fn a_changed_input_is_said() {
    let (sample, track) = derived();
    let h = page(sample, (track, Section::MadeFrom), "What it read");
    assert!(!has(&h, "since it was computed"));
    drop(h);
    let (sample, track) = derived();
    let span = TickSpan::new(Tick(0), Tick(10 * MS));
    sample.rerun_frames(&[5 * MS], span).expect("a rerun");
    let h = page(sample, (track, Section::MadeFrom), "What it read");
    assert!(has(&h, "can0.frames was replaced in part since it was computed."));
    assert!(!has(&h, "can0.errors was replaced"));
}

/// The settings stand by the names, values and texts of their type, the producer with what it wrote.
#[test]
fn the_settings_of_the_producer_are_read_from_the_file() {
    let sample = SampleStore::short(5).expect("samples");
    let track = sample.analysed().expect("a spectrogram");
    let h = page(sample, (track, Section::MadeFrom), "was set to");
    for text in [
        "eventfull_spectrogram was set to",
        "256",
        "Points of the FFT",
        "Settings, wire w",
        "Made from: 1 input",
    ] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
}

/// A track with one gap, from 300 to 500 ms.
fn gapped(sample: &SampleStore) -> TrackId {
    let ticks: Vec<i64> = (0..100).map(|k| k * 10 * MS).filter(|t| !(300 * MS..500 * MS).contains(t)).collect();
    sample.gapped("probe.gapped", &ticks, (300 * MS, 500 * MS)).expect("a gap")
}

/// The head of a track whose items name no type says its kind alone, with no dot after it.
#[test]
fn the_head_of_a_track_without_a_type_says_its_kind_alone() {
    let sample = SampleStore::short(1).expect("samples");
    let track = gapped(&sample);
    let h = page(sample, (track, Section::Time), "The clock it counts");
    assert!(h.query_by_label("events").is_some(), "the kind stands alone");
    assert!(!has(&h, "events ·"));
}

/// A click in a gap of the strip, and one on its row, puts the cursor on its start.
#[test]
fn a_click_on_a_gap_moves_the_cursor_there() {
    let sample = SampleStore::short(1).expect("samples");
    let track = gapped(&sample);
    let mut h = page(sample, (track, Section::Time), "The clock it counts");
    let cursor = |h: &Harness<'_, State>| h.state().view.cursor();
    assert_eq!(cursor(&h), None);
    press_button(&mut h, HoleKind::Gap.title());
    assert_eq!(cursor(&h), Some(Tick(300 * MS)));

    h.state_mut().view.go_to(Tick(0)).expect("a place");
    h.run_steps(3);
    // the middle of the strip is at 495 ms, in the gap
    press_button(&mut h, STRIP);
    assert_eq!(cursor(&h), Some(Tick(300 * MS)));
}

/// A track shown from two runs has a strip for each.
#[test]
fn each_layer_has_its_strip() {
    let sample = SampleStore::short(1).expect("samples");
    let track = sample.tracks[2];
    sample.rerun_phase(4_000, 2_000).expect("a second run");
    let h = page(sample, (track, Section::Time), "The clock it counts");
    assert_eq!(buttons(&h, STRIP).0, 2);
    assert!(has(&h, "No gaps."));
}

/// The pages of Made from and Time in `theme`.
fn origin_pictures(theme: egui::Theme, name: &str) {
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(60);
    let shoot = |sample: SampleStore, (track, section): (TrackId, Section), (ready, picture): (&str, &str)| {
        let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1180.0, 800.0]), Some(theme));
        settle(&mut h, 8);
        inspect(&mut h, track, section);
        until_label(&mut h, ready);
        h.run_steps(3);
        h.snapshot_options(format!("inspector_{picture}_{name}"), &options);
    };
    let sample = SampleStore::short(5).expect("samples");
    let track = sample.analysed().expect("a spectrogram");
    shoot(sample, (track, Section::MadeFrom), ("What it read", "made_from"));
    let sample = SampleStore::with_hosts(5).expect("sample store");
    let track = gapped(&sample);
    shoot(sample, (track, Section::Time), ("The clock it counts", "time"));
}

#[test]
fn made_from_and_time_in_the_light_theme() {
    origin_pictures(egui::Theme::Light, "light");
}

#[test]
fn made_from_and_time_in_the_dark_theme() {
    origin_pictures(egui::Theme::Dark, "dark");
}
