//! A track's inspector (TL-328): a window of its own per track, its rail, its keys and what it reads.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::{Catalogue, LaneTrack, SeriesChain};
use eventfull_time::Tick;
use eventfull_timeline::widget::TimelineOptions;
use eventfull_view::inspect::section::Section;

use crate::widget::{State, harness_of, harness_sized, harness_themed, settle, state_of, until};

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

fn inspect(h: &mut Harness<'_, State>, track: TrackId, section: Section) {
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
    until_label(&mut h, "read like a page");
    inspect(&mut h, a, Section::Time);
    assert_eq!(open(&h), [(a, Section::Time)]);
    assert!(!has(&h, "read like a page"), "the page before is gone");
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
    let mut h = harness_sized(state_of(sample), TimelineOptions::default(), [900.0, 380.0]);
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.lane_scroll().abs() < f32::EPSILON, "the lanes stand at their start");
    let entries = t.lanes().groups.iter().rev().flat_map(|g| g.entries.iter().rev());
    let mut from_the_last = entries.filter_map(|e| match e {
        eventfull_view::lanes::Entry::Track { track, .. } => Some(track.track),
        _ => None,
    });
    let last = from_the_last.next().expect("a lane");
    inspect(&mut h, last, Section::Overview);
    click(&mut h, "Show in lanes");
    until(&mut h, "the lanes scrolled", |s| s.timeline.as_ref().is_some_and(|t| t.lane_scroll() > 0.0));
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

fn has(h: &Harness<'_, State>, text: &str) -> bool {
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

fn click(h: &mut Harness<'_, State>, label: &str) {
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

/// The Storage section of `track`, read.
fn storage_page(sample: SampleStore, track: TrackId) -> Harness<'static, State> {
    let mut h = harness_sized(state_of(sample), TimelineOptions::default(), [1180.0, 900.0]);
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Storage);
    until_label(&mut h, "How it packs");
    h
}

/// Eighty items a millisecond apart, eight a chunk, the fourth chunk damaged and every chunk read once.
fn damaged() -> (SampleStore, TrackId) {
    let sample = SampleStore::new(9).expect("sample store");
    let ticks: Vec<i64> = (0..80).map(|i| i * MS).collect();
    let track = sample.damaged("bus.damaged", &ticks, (8, 3)).expect("a damaged track");
    let mut catalogue = Catalogue::new();
    catalogue.refresh(&sample.store, &[]).expect("the catalogue");
    let run = catalogue.tracks().get(LaneTrack::of(track)).expect("the track").run;
    let held = sample.store.read_run(run).expect("the run");
    let reads = held.chain_of(track).event_reads(track).expect("reads");
    let bad = (0..80).filter(|i| reads.payload(*i).is_err()).count();
    assert_eq!(bad, 8, "the items of one chunk");
    (sample, track)
}

const MS: i64 = 1_000_000;

/// Brings the figure called `label` in sight; where it stands.
fn figure(h: &mut Harness<'_, State>, label: &str) -> Rect {
    h.get_by_label(label).scroll_to_me();
    h.run_steps(20);
    h.get_by_label(label).rect()
}

fn click_at(h: &mut Harness<'_, State>, at: Pos2) {
    h.hover_at(at);
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    h.run_steps(2);
}

/// A chunk under the pointer says its number; a click on it puts the cursor at its start.
#[test]
fn a_click_on_a_chunk_along_time_moves_the_cursor_to_its_start() {
    let (sample, track) = damaged();
    let mut h = storage_page(sample, track);
    let r = figure(&mut h, "The chunks along time");
    // the sixth chunk, over 40 to 47 ms of 79; the names of the rows stand left of it
    let left = r.left() + 96.0;
    let at = pos2(left + (r.right() - left) * 44.0 / 79.0, r.bottom() - 2.0);
    h.hover_at(at);
    until_label(&mut h, "Chunk 6");
    click_at(&mut h, at);
    assert_eq!(h.state().view.cursor(), Some(Tick(40 * MS)));
    let last = h.state().moves.last().expect("the host hears of it");
    assert_eq!(last.to, Some(Tick(40 * MS)));
}

/// The same in the file: wherever a chunk is clicked, the cursor stands at the start of one.
#[test]
fn a_click_on_a_chunk_in_the_file_moves_the_cursor_to_its_start() {
    let (sample, track) = damaged();
    let mut h = storage_page(sample, track);
    let r = figure(&mut h, "The chunks in the file");
    let mut found = None;
    for i in 1..40 {
        let part = i as f32 / 40.0;
        // along the lines, a little further down each time
        let at = pos2(r.left() + 70.0 + (r.width() - 80.0) * (part * 7.0).fract(), r.top() + r.height() * part);
        click_at(&mut h, at);
        found = h.state().view.cursor();
        if found.is_some() {
            break;
        }
    }
    let Tick(at) = found.expect("one of the clicks met a chunk");
    assert!((0..10).any(|k| at == k * 8 * MS), "{at} is the start of a chunk");
}

/// Each state the chunks of a track are in stands under its strip, in words.
#[test]
fn the_state_of_the_chunks_is_said() {
    let says = |h: &Harness<'_, State>, word: &str| h.query_all_by_label(word).next().is_some();

    let (sample, track) = damaged();
    let h = storage_page(sample, track);
    assert!(says(&h, "damaged"));
    assert!(!says(&h, "open") && !says(&h, "pruned"));
    assert!(!has(&h, "Nothing found damaged"));

    let sample = SampleStore::new(9).expect("sample store");
    let phase = sample.tracks[2];
    sample.store.prune_track(sample.run, phase).expect("a prune");
    let h = storage_page(sample, phase);
    assert!(says(&h, "pruned") && !says(&h, "damaged"));

    let sample = SampleStore::new(9).expect("sample store");
    let mut live = sample.live_series("motor.live", SeriesChain::Own).expect("a live run");
    live.push(4_000).expect("a push");
    live.push_open(500).expect("a push");
    let track = live.track;
    let h = storage_page(sample, track);
    assert!(says(&h, "open"), "the samples in no chunk yet");
    assert!(has(&h, "Nothing found damaged"));
}

/// The parts of the chunks and the other tracks stand in tables, their names from the store.
#[test]
fn the_tables_say_what_packs_and_what_the_others_take() {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("bursts");
    let mut h = storage_page(sample, track);
    // a table draws its rows in sight alone
    figure(&mut h, "Beside the others");
    for text in [
        "payload lengths",
        "payloads",
        "definitions and types",
        "Beside the others",
        "Bytes of one field: not known",
    ] {
        assert!(has(&h, text), "{text:?} stands in the window");
    }
}

/// A grid's chunks stand over its axis too, under the axis's own name.
#[test]
fn the_chunks_of_a_grid_stand_over_its_axis() {
    let sample = SampleStore::with_spectrogram(5).expect("sample store");
    let track = *sample.more.first().expect("a grid");
    let mut h = storage_page(sample, track);
    let r = figure(&mut h, "The chunks along frequency");
    assert!(h.state().view.cursor().is_none());
    click_at(&mut h, r.center());
    assert!(h.state().view.cursor().is_some(), "a click there moves the cursor as well");
}

/// The Storage page of a damaged events track and of a grid in `theme`.
fn storage_pictures(theme: egui::Theme, name: &str) {
    let grid = SampleStore::with_spectrogram(5).expect("sample store");
    let of_grid = *grid.more.first().expect("a grid");
    let (events, of_events) = damaged();
    for (sample, track, kind) in [(events, of_events, "damaged"), (grid, of_grid, "grid")] {
        let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1180.0, 1000.0]), Some(theme));
        settle(&mut h, 8);
        inspect(&mut h, track, Section::Storage);
        until_label(&mut h, "How it packs");
        h.run_steps(3);
        let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(60);
        h.snapshot_options(format!("inspector_storage_{kind}_{name}"), &options);
    }
}

#[test]
fn the_storage_page_in_the_light_theme() {
    storage_pictures(egui::Theme::Light, "light");
}

#[test]
fn the_storage_page_in_the_dark_theme() {
    storage_pictures(egui::Theme::Dark, "dark");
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
