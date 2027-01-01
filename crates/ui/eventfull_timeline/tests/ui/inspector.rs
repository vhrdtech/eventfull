//! A track's inspector (TL-328): a window of its own per track, its rail, its keys and what it reads.

use std::sync::Arc;
use std::time::Duration;

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::{Aborted, Catalogue, CloseAs, LaneTrack, SeriesChain};
use eventfull_time::{ClockSpan, Tick, TickSpan};
use eventfull_timeline::widget::{Timeline, TimelineOptions};
use eventfull_view::decode::Decoders;
use eventfull_view::holes::HoleKind;
use eventfull_view::inspect::section::Section;
use eventfull_view::known_types::KnownTypes;
use exact_units::Fixed;
use shrink_wrap::SerializeShrinkWrapOwned as _;
use ww_tape::{ItemsOwned, TrackDefOwned, TypeRefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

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

/// A click in the page takes the keyboard off the rail's line, and Escape still closes the window.
#[test]
fn escape_closes_after_a_click_in_the_page() {
    let (mut h, track) = type_page(SampleStore::with_bursts(5).expect("sample store"), "The largest magnitude of a sample");
    let window = rect(h.state(), track).expect("open");
    let text = h.query_all_by_label_contains("The largest magnitude of a sample").next().expect("a text");
    let at = text.rect().center();
    assert!(window.contains(at));
    click_at(&mut h, at);
    assert_eq!(open(&h), [(track, Section::Type)]);
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!(open(&h), []);
}

/// On a screen too low for the window every section still stands in its rail.
#[test]
fn a_low_window_shows_every_section() {
    let sample = SampleStore::short(1).expect("samples");
    let track = sample.tracks[0];
    let mut h = harness_sized(state_of(sample), TimelineOptions::default(), [900.0, 380.0]);
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Type);
    let window = rect(h.state(), track).expect("open");
    for s in Section::ALL {
        let label = format!("{}: ", s.name());
        let mut lines = h.query_all_by_label_contains(&label);
        let line = lines.find(|n| (n.rect().left() - window.left()).abs() < 1.0).expect("a line of the rail");
        assert!(line.rect().bottom() <= window.bottom(), "{} is cut", s.name());
    }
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
        // a read takes real time, which a step does not
        std::thread::sleep(Duration::from_millis(5));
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

/// The way back to the entry shown before: "Back to" and its number, unlike the transport's jump back.
fn entry_back<'h>(h: &'h Harness<'_, State>) -> Option<egui_kittest::Node<'h>> {
    let numbered = |label: String| label.strip_prefix("Back to ").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    h.query_all_by_label_contains("Back to ")
        .find(|node| node.accesskit_node().label().is_some_and(numbered))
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
    let back = entry_back(&h).expect("the way back");
    back.click();
    h.run_steps(3);
    assert!(has(&h, "Struct Burst"));
    assert!(entry_back(&h).is_none(), "nothing stands before the first entry");
}

/// Shows track `label` from one more run on top, its `k`th, with one item of `eventfull_core`'s type `path`.
fn on_top(sample: &SampleStore, (label, k): (&str, u32), (path, item): (&str, &[u8])) -> TrackId {
    let (mut w, d) = sample.begin_states(label, k).expect("a run");
    let d = TrackDefOwned {
        items: ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(path)),
        ..d
    };
    let mut e = w.add_events_track(&d).expect("the track");
    e.push(Tick(0), Tick(0), 0, item).expect("an item");
    drop(e);
    let run = w.id();
    w.close(CloseAs::Closed).expect("a close");
    let track = eventfull_store::describe::track_def_id(&d);
    sample.store.put(run, &[track], None, Aborted::Refuse).expect("a put");
    track
}

/// A keyframe as an item's bytes.
fn a_key() -> Vec<u8> {
    let key = eventfull_core::Key {
        run: eventfull_core::RunId { record: [7; 16], nonce: 0 },
        item: 3,
        frame_type: eventfull_core::FrameType::Idr,
        ordinal: None,
    };
    key.to_ww_bytes_owned().expect("encodes")
}

/// A burst as an item's bytes.
fn a_burst() -> Vec<u8> {
    let burst = eventfull_core::Burst {
        peak: Fixed::try_new(0.5).expect("finite"),
        rise: Fixed::try_new(0.25).expect("finite"),
        energy: Fixed::try_new(2.0).expect("finite"),
        centroid: Fixed::try_new(440.0).expect("finite"),
        ratio: Fixed::try_new(3.0).expect("finite"),
        cut: true,
    };
    burst.to_ww_bytes_owned().expect("encodes")
}

/// A text of the Type section over keyframes, and one over bursts.
const OF_A_KEY: &str = "The keyframe's item number in the packet track.";
const OF_A_BURST: &str = "The largest magnitude of a sample";

/// Computed again with items of another type while its page is open, the page shows the new type on both tabs.
#[test]
fn a_run_with_another_type_replaces_the_page() {
    let sample = SampleStore::short(1).expect("samples");
    let track = on_top(&sample, ("bus.found", 0), (eventfull_core::KEY_PATH, &a_key()));
    let mut h = page(sample, (track, Section::Type), OF_A_KEY);
    on_top(&h.state().sample, ("bus.found", 1), (eventfull_core::BURST_PATH, &a_burst()));
    until_label(&mut h, OF_A_BURST);
    assert!(!has(&h, OF_A_KEY), "the type before is gone");
    click(&mut h, "ww_self");
    assert!(has(&h, "Struct Burst") && !has(&h, "Struct Key"));
}

static SNAPSHOTS: ww_snapshots::Set = ww_api::snapshot_set!();

/// The definitions of `exact_units`.
pub(crate) fn exact_units() -> &'static ww_self::ApiBundleOwned {
    let version = SNAPSHOTS.versions().find(|v| v.crate_id == "exact_units").expect("built with exact_units");
    SNAPSHOTS.get(&version).expect("its bundle")
}

/// A series of eight levels in `unit`, which its run names and does not define.
fn levels(sample: &SampleStore, unit: TypeRefOwned) -> TrackId {
    let (mut w, d) = sample.begin_states("level", 0).expect("a run");
    let d = TrackDefOwned {
        items: ItemsOwned::Numbers {
            element: ww_tape::ElementDesc::of(ww_tape::Element::I16),
            unit: Some(unit),
        },
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Series(ww_tape::GridDefOwned {
            channels: shrink_wrap::UNib32(1),
            period: ww_tape::Ratio64::int(1_000).expect("positive"),
            scale: exact_units::Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        }),
        ..d
    };
    let mut s = w.add_series_track(&d, Tick(0), None, SeriesChain::Shared).expect("a series");
    s.push_samples(&[-3_i16; 8]).expect("samples");
    drop(s);
    let run = w.id();
    w.close(CloseAs::Closed).expect("a close");
    let track = eventfull_store::describe::track_def_id(&d);
    sample.store.put(run, &[track], None, Aborted::Refuse).expect("a put");
    track
}

/// The page of a track whose run only names decibels of exact_units `version`, in a program called Bench that knows
/// the crate; opened once `ready` stands in it.
fn named_only(version: (u32, u32, u32), ready: &str) -> Harness<'static, State> {
    let sample = SampleStore::short(1).expect("samples");
    let ty = TypeRefOwned {
        bundle: b"no such!".to_vec(),
        krate: FullVersionOwned::new("exact_units".into(), VersionOwned::new(version.0, version.1, version.2)),
        path: "units::Decibel".into(),
        wire: None,
    };
    let track = levels(&sample, ty);
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let mut decoders = Decoders::default();
    decoders.set_known_types(KnownTypes::new("Bench", &SNAPSHOTS));
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(Arc::new(decoders));
    inspect(&mut h, track, Section::Type);
    click(&mut h, "ww_self");
    until_label(&mut h, ready);
    h
}

/// A type the file only names shows as the program knows it, and the page says so (TL-358).
#[test]
fn a_type_the_file_only_names_is_shown_from_the_program() {
    let known = "Known to Bench, not in this file.";
    let h = named_only((0, 2, 0), known);
    assert!(has(&h, "Struct units::Decibel"));
}

/// A version the program does not know is said, with the one it knows (TL-358).
#[test]
fn a_version_the_program_does_not_know_is_said() {
    let known = SNAPSHOTS.versions().filter(|krate| krate.crate_id == "exact_units").map(|krate| krate.version);
    // the newest it knows is the one it was built with
    let (major, minor, patch) = known.map(|v| (v.major.0, v.minor.0, v.patch.0)).max().expect("built with exact_units");
    let h = named_only((9, 1, 0), &format!("It names exact_units 9.1.0; Bench knows exact_units {major}.{minor}.{patch}"));
    assert!(!has(&h, "Known to Bench"));
}

/// The definition a file holds is said to be from it (TL-358).
#[test]
fn a_definition_in_the_file_is_said_to_be_from_it() {
    let (mut h, _) = type_page(SampleStore::with_bursts(5).expect("sample store"), OF_A_BURST);
    click(&mut h, "ww_self");
    assert!(has(&h, "From this file."));
}

/// The same for items that name no type: the page of the run before goes with its run.
#[test]
fn a_run_with_a_type_replaces_the_page_of_one_without() {
    let sample = SampleStore::short(1).expect("samples");
    let track = sample.state_events("robot.mode", &[(0, b"idle")]).expect("states");
    let mut h = page(sample, (track, Section::Type), "the track names no type");
    on_top(&h.state().sample, ("robot.mode", 1), (eventfull_core::KEY_PATH, &a_key()));
    until_label(&mut h, OF_A_KEY);
    assert!(!has(&h, "the track names no type"));
}

/// The page of a recorded property that names no item type, once `ready` stands in it.
fn voltages(ready: &str) -> Harness<'static, State> {
    let sample = SampleStore::short(1).expect("samples");
    let (_, track) = eventfull_samples::streams::write_voltages(&sample.store, exact_units()).expect("the run");
    page(sample, (track, Section::Type), ready)
}

/// Its path in the run's bundle tells the type, which both tabs show.
#[test]
fn the_type_of_a_property_is_told_by_its_path_on_both_tabs() {
    let mut h = voltages("8 bytes before compression");
    assert!(has(&h, "its value") && has(&h, "i64"), "one row, by the number it is stored as");
    assert!(!has(&h, "does not name the type"));
    click(&mut h, "ww_self");
    assert!(has(&h, "From this file."));
    assert!(has(&h, "voltage") && has(&h, "Fixed"), "the property and the type's own entry");
    assert!(!has(&h, "name no type"));
}

/// A stream that names no item type is told the same way; a built-in type has no entry.
#[test]
fn a_streams_type_is_told_by_its_path_on_both_tabs() {
    let sample = SampleStore::short(1).expect("samples");
    let (_, track) = eventfull_samples::streams::write_run(&sample.store).expect("the run");
    let mut h = page(sample, (track, Section::Type), "2 bytes before compression");
    click(&mut h, "ww_self");
    assert!(has(&h, "A built-in type: no entry defines it."));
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
    let reads = eventfull_store::JoinedReads::alone(&held, track).expect("reads");
    let bad = (0..80).filter(|i| reads.own().payload(*i).is_err()).count();
    assert_eq!(bad, 8, "the items of one chunk");
    (sample, track)
}

/// Brings the figure called `label` in sight; where it stands.
fn figure(h: &mut Harness<'_, State>, label: &str) -> Rect {
    h.get_by_label(label).scroll_to_me();
    h.run_steps(20);
    h.get_by_label(label).rect()
}

pub(crate) fn click_at(h: &mut Harness<'_, State>, at: Pos2) {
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
    assert_eq!(h.query_all_by_label("damaged").count(), 2, "under the file and along time");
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
    let (sample, track) = grid();
    let mut h = storage_page(sample, track);
    let r = figure(&mut h, "The chunks along frequency");
    assert!(h.state().view.cursor().is_none());
    click_at(&mut h, r.center());
    assert!(h.state().view.cursor().is_some(), "a click there moves the cursor as well");
}

/// What the rail says of Storage; None until it is read.
fn rail_storage(h: &Harness<'_, State>) -> Option<String> {
    let said = h.query_all_by_label_contains("Storage: ").find_map(|n| n.accesskit_node().label());
    said.filter(|s| s != "Storage: –")
}

/// The rail's line of Storage once it is read, with `section` of `track` open.
fn rail_at(h: &mut Harness<'_, State>, track: TrackId, section: Section) -> String {
    inspect(h, track, section);
    for _ in 0..200 {
        h.step();
        if let Some(said) = rail_storage(h) {
            return said;
        }
        // a read takes real time, which a step does not
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the rail says nothing of Storage after 200 frames");
}

/// The rail says one size and one count of chunks, whichever page is open: a grid's chunks, not its columns of them.
#[test]
fn the_rail_says_one_size_and_count_on_storage_and_on_overview() {
    let (grid, of_grid) = grid();
    let held = grid.store.read_run(grid.run).expect("the run reads");
    let chunks = held.chain_of(of_grid).grid_index(of_grid).expect("an index").chunk_count();
    let series = SampleStore::new(9).expect("sample store");
    let of_series = series.tracks[2];
    let (events, of_events) = damaged();
    for (sample, track, says) in [
        (grid, of_grid, format!(", {} chunks", eventfull_view::group_digits(chunks as u64))),
        (events, of_events, ", 10 chunks".to_owned()),
        (series, of_series, " chunk".to_owned()),
    ] {
        let mut h = harness_of(state_of(sample));
        settle(&mut h, 8);
        let on_storage = rail_at(&mut h, track, Section::Storage);
        assert!(on_storage.contains(&says), "{on_storage} has {says:?}");
        assert_eq!(rail_at(&mut h, track, Section::Overview), on_storage);
    }
}

/// Overview and Time say one length of a series and of a grid.
#[test]
fn the_rail_says_one_length_on_overview_and_on_time() {
    let series = SampleStore::new(9).expect("sample store");
    let of_series = series.tracks[2];
    for (sample, track) in [grid(), (series, of_series)] {
        let mut h = harness_of(state_of(sample));
        settle(&mut h, 8);
        inspect(&mut h, track, Section::Time);
        until_read(&mut h);
        let lines = rail(&h, track);
        let said = |s: Section| {
            let start = format!("{}: ", s.name());
            lines.iter().find_map(|l| l.strip_prefix(&start)).expect("its line").to_owned()
        };
        let (overview, time) = (said(Section::Overview), said(Section::Time));
        assert!(!overview.is_empty() && time.starts_with(&format!("{overview}, ")), "{overview} and {time}");
    }
}

/// Steps until no window waits for a read or a count.
fn until_read(h: &mut Harness<'_, State>) {
    for _ in 0..2_000 {
        h.step();
        if h.state().timeline.as_ref().is_some_and(Timeline::settled) {
            // what the last read found is drawn a frame later
            h.run_steps(3);
            return;
        }
        // a read takes real time, which a step does not
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("the window still reads after 2 000 frames");
}

/// The rail's six lines as they stand.
fn rail(h: &Harness<'_, State>, track: TrackId) -> Vec<String> {
    let left = rect(h.state(), track).expect("open").left();
    let line = |s: Section| {
        let start = format!("{}: ", s.name());
        let mut all = h.query_all_by_label_contains(&start).filter(|n| (n.rect().left() - left).abs() < 1.0);
        all.find_map(|n| n.accesskit_node().label()).expect("a line of the rail")
    };
    Section::ALL.into_iter().map(line).collect()
}

/// Every line of the rail has its fact once the window is open, and says the same whatever page is open.
#[test]
fn every_line_of_the_rail_is_filled_whatever_page_is_open() {
    let bursts = SampleStore::with_bursts(5).expect("sample store");
    let of_bursts = *bursts.more.last().expect("bursts");
    let sample = SampleStore::short(1).expect("samples");
    let ticks: Vec<i64> = (0..100).map(|k| k * 10 * MS).filter(|t| !(300 * MS..500 * MS).contains(t)).collect();
    let gapped = sample.gapped("probe.gapped", &ticks, (300 * MS, 500 * MS)).expect("a gap");
    for (sample, track) in [(bursts, of_bursts), grid(), (sample, gapped)] {
        let mut h = harness_of(state_of(sample));
        settle(&mut h, 8);
        inspect(&mut h, track, Section::Type);
        until_read(&mut h);
        let at_type = rail(&h, track);
        assert!(at_type.iter().all(|line| !line.ends_with('–')), "{at_type:?}");
        for section in Section::ALL {
            inspect(&mut h, track, section);
            until_read(&mut h);
            assert_eq!(rail(&h, track), at_type, "at {section:?}");
        }
    }
}

/// The Storage page of `track` in `theme`.
fn storage_picture((sample, track): (SampleStore, TrackId), theme: egui::Theme, picture: &str) {
    let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1180.0, 1000.0]), Some(theme));
    settle(&mut h, 8);
    rail_at(&mut h, track, Section::Storage);
    until_label(&mut h, "How it packs");
    h.run_steps(3);
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(60);
    h.snapshot_options(format!("inspector_storage_{picture}"), &options);
}

/// A grid in a file of its own.
fn grid() -> (SampleStore, TrackId) {
    let sample = SampleStore::with_spectrogram(5).expect("sample store");
    let track = *sample.more.first().expect("a grid");
    (sample, track)
}

#[test]
fn the_storage_page_of_a_damaged_track_in_the_light_theme() {
    storage_picture(damaged(), egui::Theme::Light, "damaged_light");
}

#[test]
fn the_storage_page_of_a_damaged_track_in_the_dark_theme() {
    storage_picture(damaged(), egui::Theme::Dark, "damaged_dark");
}

#[test]
fn the_storage_page_of_a_grid_in_the_light_theme() {
    storage_picture(grid(), egui::Theme::Light, "grid_light");
}

#[test]
fn the_storage_page_of_a_grid_in_the_dark_theme() {
    storage_picture(grid(), egui::Theme::Dark, "grid_dark");
}

/// The window at `section` of the bursts track in `theme`, both tabs of Type among them.
fn pictures(theme: egui::Theme, name: &str) {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("bursts");
    let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1180.0, 800.0]), Some(theme));
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Type);
    until_label(&mut h, "The largest magnitude of a sample");
    // the page counts the track for its figures
    until_read(&mut h);
    assert!(!has(&h, "Counting the track"), "the count is done");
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
    // the head and the rail have reads of their own
    until_read(&mut h);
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

/// A click on a gap out of sight brings the view to it.
#[test]
fn a_click_on_a_gap_out_of_sight_shows_it() {
    let sample = SampleStore::short(1).expect("samples");
    let track = gapped(&sample);
    let mut h = page(sample, (track, Section::Time), "The clock it counts");
    let sees = |s: &State| s.view.visible().is_ok_and(|v| v.contains(Tick(300 * MS)));
    h.state_mut().view.go_to(Tick(60_000 * MS)).expect("a place");
    until(&mut h, "the view far from the gap", |s| !sees(s));
    press_button(&mut h, HoleKind::Gap.title());
    assert_eq!(h.state().view.cursor(), Some(Tick(300 * MS)));
    until(&mut h, "the gap in sight", sees);
}

/// What the picture of the Overview section is called.
const PICTURE: &str = "The track over all of its time";

/// The Overview section says the track in short, and its rail the same count.
#[test]
fn the_overview_says_the_track_in_short() {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("bursts");
    let h = page(sample, (track, Section::Overview), PICTURE);
    assert!(!has(&h, "Overview: –"), "the rail has its fact");
    assert!(has(&h, "Burst, wire w4."), "a line says the type");
    assert_eq!(h.query_all_by_label("Inspect").count(), 0, "it is the inspector already");
}

/// A track in no lane in sight says in its window that it is being recorded, and no more once it stopped (TL-370).
#[test]
fn the_head_says_live_until_the_track_stops() {
    let sample = SampleStore::new(5).expect("sample store");
    let mut live = sample.live_series("stops", SeriesChain::Own).expect("a live run");
    live.push(1_000).expect("pushed");
    let (run, track) = (live.run(), live.track);
    let mut h = harness_of(state_of(sample));
    h.state_mut().layout.lane_mut(LaneTrack::of(track)).hidden = true;
    settle(&mut h, 8);
    inspect(&mut h, track, Section::Overview);
    until_read(&mut h);
    assert!(h.query_by_label("closed").is_none(), "it is being recorded");
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    let over = Some(ClockSpan {
        clock,
        span: TickSpan::new(Tick(0), Tick(50 * MS)).expect("a span"),
    });
    h.state().sample.store.put(run, &[track], over, Aborted::Refuse).expect("put");
    until_read(&mut h);
    assert!(h.query_by_label("closed").is_some(), "it stopped, its run written on");
    live.close().expect("closed");
}

/// A line of the overview and its picture lead to their sections in the same window.
#[test]
fn a_line_of_the_overview_opens_its_section() {
    for (label, section) in [("Storage: ", Section::Storage), (PICTURE, Section::Contents)] {
        let sample = SampleStore::with_bursts(5).expect("sample store");
        let track = *sample.more.last().expect("bursts");
        let mut h = page(sample, (track, Section::Overview), PICTURE);
        // the rail has a line of the same name at the page's left
        let line = h
            .query_all_by_label_contains(label)
            .filter(|n| n.accesskit_node().role() == Role::Button)
            .max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()));
        line.expect("the line").click();
        h.run_steps(3);
        assert_eq!(open(&h), [(track, section)], "{label:?}");
    }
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

/// Covers what a release changes of a page: the version of what the workspace's own crates wrote, and the id of their run,
/// which comes from it.
fn mask_version(h: &mut Harness<'_, State>) {
    let labels = |h: &Harness<'_, State>, text: &str| -> Vec<(Rect, String)> {
        let all = h.query_all_by_label_contains(text);
        // a label's text is its value
        let says = |n: &egui_kittest::Node<'_>| n.accesskit_node().label().or_else(|| n.accesskit_node().value());
        all.map(|n| (n.rect(), says(&n).unwrap_or_default())).collect()
    };
    let own = labels(h, env!("CARGO_PKG_VERSION"));
    let runs = own.iter().filter_map(|(_, says)| says.split_once(" wrote run ").map(|(_, run)| run.to_owned()));
    let of_runs: Vec<_> = runs.flat_map(|run| labels(h, &run)).collect();
    assert!(own.is_empty() || !of_runs.is_empty(), "the run of an own crate is found");
    own.into_iter().chain(of_runs).for_each(|(rect, _)| h.mask(rect));
}

/// The picture `picture` of `section` of `track` in `theme`, once `ready` stands in it.
fn origin_picture(sample: SampleStore, (track, section): (TrackId, Section), (ready, picture): (&str, &str), theme: egui::Theme) {
    let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), [1180.0, 800.0]), Some(theme));
    settle(&mut h, 8);
    inspect(&mut h, track, section);
    until_label(&mut h, ready);
    until_read(&mut h);
    h.run_steps(3);
    mask_version(&mut h);
    let options = SnapshotOptions::new().threshold(1.0).max_failed_pixels(60);
    h.snapshot_options(format!("inspector_{picture}"), &options);
}

/// The page of Overview, over a track of bursts.
fn overview_picture(theme: egui::Theme, picture: &str) {
    let sample = SampleStore::with_bursts(5).expect("sample store");
    let track = *sample.more.last().expect("bursts");
    origin_picture(sample, (track, Section::Overview), (PICTURE, picture), theme);
}

/// The page of Made from, over a track a real producer wrote.
fn made_from_picture(theme: egui::Theme, picture: &str) {
    let sample = SampleStore::short(5).expect("samples");
    let track = sample.analysed().expect("a spectrogram");
    origin_picture(sample, (track, Section::MadeFrom), ("What it read", picture), theme);
}

/// The page of Time, over a track with a gap in a project of two hosts' clocks.
fn time_picture(theme: egui::Theme, picture: &str) {
    let sample = SampleStore::with_hosts(5).expect("sample store");
    let track = gapped(&sample);
    origin_picture(sample, (track, Section::Time), ("The clock it counts", picture), theme);
}

#[test]
fn overview_in_the_light_theme() {
    overview_picture(egui::Theme::Light, "overview_light");
}

#[test]
fn overview_in_the_dark_theme() {
    overview_picture(egui::Theme::Dark, "overview_dark");
}

#[test]
fn made_from_in_the_light_theme() {
    made_from_picture(egui::Theme::Light, "made_from_light");
}

#[test]
fn made_from_in_the_dark_theme() {
    made_from_picture(egui::Theme::Dark, "made_from_dark");
}

#[test]
fn time_in_the_light_theme() {
    time_picture(egui::Theme::Light, "time_light");
}

#[test]
fn time_in_the_dark_theme() {
    time_picture(egui::Theme::Dark, "time_dark");
}

/// Where the desktop gives an app windows of its own, the inspector still opens inside the app's (TL-345): a group of
/// tabs would hide the lanes behind it.
#[test]
fn the_inspector_asks_the_system_for_no_window() {
    egui::Context::set_immediate_viewport_renderer(|_, _| panic!("a window of the system"));
    let (mut h, [a, _]) = sample();
    h.ctx.set_embed_viewports(false);
    inspect(&mut h, a, Section::Overview);
    let window = rect(h.state(), a).expect("open");
    assert!(h.ctx.content_rect().contains_rect(window), "{window:?}");
}
