//! The window's arrangement in both orientations: the parts of frames 1 and v01, slots and groups across, scrolling,
//! the hint counts, hit testing, the wheel, the readout.

#![expect(clippy::indexing_slicing, reason = "the tests index the slots and parts they arranged")]

use eventfull_core::TrackId;
use eventfull_store::LaneTrack;
use eventfull_time::{ClockKey, FloatSecs, Tick, TickSpan};
use eventfull_view::arrange::{
    self, Area, Arrangement, HeadStep, HiddenRoom, Hit, Input, LaneSize, MarkerColumn, NarrowRuler, OverviewPlace, ReadoutField, Sizes,
    Slot, SlotKind, StripAction, StripWheel, Wheel, WheelAction, WindowSettings, arrange, readout, run_place, strip_wheel, view_width,
    wheel,
};
use eventfull_view::lanes::{Lanes, TrackInfo, ViewInfo, build};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{InputMap, WheelKey, WheelPreset};
use eventfull_view::{LayoutOwned, Orientation, Selection, ViewState, Window};
use shrink_wrap::prelude::*;

/// The design's sizes per orientation (the theme's `Sizes::DEFAULT`).
fn sizes(o: Orientation) -> Sizes {
    Sizes {
        readout: 28.0,
        overview: 28.0,
        ruler: match o {
            Orientation::Horizontal => [52.0, 48.0, 36.0],
            Orientation::Vertical => [160.0, 150.0, 76.0],
        },
        marker_lane: 24.0,
        marker_column: (24.0, 76.0),
        header: [232.0, 170.0, 128.0],
        group_row: 20.0,
        group_tier: 22.0,
        track_tier: (54.0, 66.0),
        group_column: 30.0,
        clock_comb: match o {
            Orientation::Horizontal => 26.0,
            Orientation::Vertical => 84.0,
        },
        head_names: 96.0,
        head_icons: 44.0,
        head_row: 22.0,
    }
}

fn t(id: u64, path: &str, clock: u64) -> TrackInfo {
    TrackInfo::new(TrackId(id), path.split('.').map(str::to_owned).collect(), ClockKey(clock))
}

/// v01's tracks: can0 (frames, repeats, can1 folded), motor (phase, state, speed), power, log, a device clock.
fn tracks() -> Vec<TrackInfo> {
    vec![
        t(1, "can0.frames", 1),
        t(2, "can0.repeats", 1),
        t(3, "can0.can1.a", 1),
        t(4, "can0.can1.b", 1),
        t(5, "motor.phase", 1),
        t(6, "motor.state", 1),
        t(7, "motor.speed", 1),
        t(8, "power.vbus", 1),
        t(9, "log", 1),
        t(10, "dev0.imu", 2),
    ]
}

fn lanes(folded: bool) -> Lanes {
    let mut layout = LayoutOwned::new("v01");
    if folded {
        let key = eventfull_view::GroupKeyOwned::Path { segments: vec!["can0".to_owned(), "can1".to_owned()] };
        layout.set_collapsed(&key, true);
    }
    build(&tracks(), &layout, ClockKey(1), |_, _| false)
}

/// Phase is a series lane with a value axis; frames a wide packet column.
fn lane_size(o: Orientation) -> impl Fn(LaneTrack, Option<u16>) -> LaneSize {
    move |t, px| {
        let across = match (o, t.track.0) {
            (_, _) if px.is_some() => f32::from(px.unwrap_or(0)),
            (Orientation::Vertical, 1) => 384.0,
            (Orientation::Vertical, 5) => 160.0,
            (Orientation::Vertical, _) => 110.0,
            (Orientation::Horizontal, 5) => 136.0,
            (Orientation::Horizontal, _) => 32.0,
        };
        LaneSize {
            across,
            tall_head: t.track.0 == 5,
            grows: false,
            default_across: across,
        }
    }
}

/// No view lanes in these lanes: a size nothing asks for.
fn no_view(_: &str, _: Option<u16>) -> LaneSize {
    LaneSize { across: 0.0, tall_head: false, grows: false, default_across: 0.0 }
}

fn arranged(o: Orientation, size: [f32; 2], scroll: f32, settings: WindowSettings) -> Arrangement {
    arranged_markers(o, size, scroll, settings, true)
}

fn arranged_markers(o: Orientation, size: [f32; 2], scroll: f32, settings: WindowSettings, markers: bool) -> Arrangement {
    let sizes = sizes(o);
    let lanes = lanes(true);
    let lane = lane_size(o);
    arrange(&Input {
        motion: None,
        settings: WindowSettings { orientation: o, ..settings },
        ruler_style: RulerStyle::Instrument,
        narrow_ruler: NarrowRuler::AsSet,
        size,
        sizes: &sizes,
        lanes: &lanes,
        lane: &lane,
        scroll,
        markers,
        view: &no_view,
        hidden: HiddenRoom::default(),
    })
}

fn v01(size: [f32; 2]) -> Arrangement {
    arranged(Orientation::Vertical, size, 0.0, WindowSettings::default())
}

fn fixed(a: &Arrangement) -> Vec<(&'static str, Area)> {
    vec![
        ("readout", a.readout),
        ("brand", a.brand),
        ("overview_head", a.overview_head),
        ("overview", a.overview),
        ("ruler_head", a.ruler_head),
        ("ruler", a.ruler),
        ("markers_head", a.markers_head),
        ("markers", a.markers),
        ("pinned_head", a.pinned_head),
        ("pinned", a.pinned),
        ("heads", a.heads),
        ("body", a.body),
    ]
}

/// The fixed parts never overlap and together cover the window.
fn assert_tiles(a: &Arrangement, size: [f32; 2]) {
    let parts = fixed(a);
    for (i, (n, x)) in parts.iter().enumerate() {
        for (m, y) in &parts[i + 1..] {
            assert!(!x.overlaps(y), "{n} {x:?} overlaps {m} {y:?}");
        }
    }
    let covered: f32 = parts.iter().map(|(_, x)| x.width() * x.height()).sum();
    assert!((covered - size[0] * size[1]).abs() < 0.5, "parts cover {covered} of {}", size[0] * size[1]);
}

#[test]
fn v01_wide_puts_the_ruler_left_the_head_band_on_top_and_the_overview_right() {
    let a = v01([1600.0, 1000.0]);
    assert_tiles(&a, [1600.0, 1000.0]);
    assert_eq!(a.readout, Area::new(0.0, 972.0, 1600.0, 1000.0));
    // phase has a value axis: the track tier grows to 66, the band to 22 + 66
    assert_eq!(a.overview, Area::new(1572.0, 88.0, 1600.0, 972.0), "28 px down the right edge, beside the lanes");
    assert_eq!(a.overview_head, Area::new(1572.0, 0.0, 1600.0, 88.0), "its head cell beside the head band");
    assert!(a.overview_down);
    assert_eq!(a.brand, Area::new(0.0, 0.0, 236.0, 28.0), "the brand cell top left, as with time across");
    assert_eq!(a.ruler_head, Area::new(0.0, 28.0, 160.0, 88.0), "under the brand cell");
    assert_eq!(a.ruler, Area::new(0.0, 88.0, 160.0, 972.0), "style A is 160 px wide");
    assert!(a.marker_names, "names from 1000 px on");
    assert_eq!(a.markers, Area::new(160.0, 88.0, 236.0, 972.0), "the marker column is 76 px with names");
    assert_eq!(a.body, Area::new(236.0, 88.0, 1572.0, 972.0));
    assert_eq!(a.along_len(), 884.0);
}

#[test]
fn v01_narrow_has_the_numbers_column_and_counts_the_columns_past_the_edge() {
    let a = v01([720.0, 1200.0]);
    assert_tiles(&a, [720.0, 1200.0]);
    assert!(!a.marker_names);
    assert_eq!(a.markers.width(), 24.0);
    assert_eq!(a.body.x0, 184.0);
    assert!(a.after > 0, "columns continue past the right edge");
    assert_eq!(a.before, 0);
    let shown = a.slots.iter().filter(|s| a.visible(s)).count();
    assert_eq!(shown + a.after, a.slots.len(), "every slot shows or is counted past the edge");
}

#[test]
fn columns_sit_side_by_side_under_their_group_tier() {
    let a = v01([1600.0, 1000.0]);
    let names: Vec<String> = a
        .slots
        .iter()
        .map(|s| match &s.kind {
            SlotKind::Track(t) => format!("t{}", t.track.0),
            SlotKind::Group { label, collapsed, .. } => format!("{label}{}", if *collapsed { "-" } else { "+" }),
            SlotKind::Clock(c) => format!("clock{}", c.0),
            SlotKind::View(v) => format!("view {v}"),
        })
        .collect();
    // open groups have no column of their own when time runs down; the folded can1 is a 30 px column
    // lane order is the lane list's: paths in order, so can1 before frames and log before motor
    assert_eq!(names, ["can1-", "t1", "t2", "t9", "t5", "t7", "t6", "t8", "clock2", "t10"]);
    let can1 = &a.slots[0];
    assert_eq!(can1.body.width(), 30.0);
    assert_eq!(can1.head.y0, a.heads.y0 + 22.0, "a folded inner group's column sits under its outer group's tier");
    let frames = &a.slots[1];
    assert_eq!(frames.body.width(), 384.0);
    assert_eq!(frames.head.y0, a.heads.y0 + 22.0, "a track's head sits in the track tier");
    for w in a.slots.windows(2) {
        assert_eq!(w[0].body.x1, w[1].body.x0, "columns touch");
    }
    let label = |i: usize| a.groups[i].label.as_str();
    assert_eq!(
        a.groups.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
        ["can0", "can1", "motor", "power", "dev0"]
    );
    let can0 = &a.groups[0];
    assert_eq!(
        (can0.area.x0, can0.area.x1),
        (a.slots[0].body.x0, a.slots[2].body.x1),
        "{} spans its columns",
        label(0)
    );
    assert_eq!(can0.area.height(), 22.0);
    let motor = &a.groups[2];
    assert_eq!((motor.area.x0, motor.area.x1), (a.slots[4].body.x0, a.slots[6].body.x1));
    assert_eq!(a.groups[1].area, can1.head, "a folded group's head is its column's");
}

#[test]
fn frame1_stacks_overview_markers_and_ruler_over_rows_beside_the_header() {
    let size = [1600.0, 900.0];
    let a = arranged(Orientation::Horizontal, size, 0.0, WindowSettings::default());
    assert_tiles(&a, size);
    assert_eq!(a.brand, Area::new(0.0, 0.0, 232.0, 28.0), "the switch and the name, on the overview's row");
    assert!(a.overview_head.is_empty(), "no head cell over the strip");
    assert_eq!(a.overview, Area::new(232.0, 0.0, 1600.0, 28.0));
    assert!(!a.overview_down);
    assert_eq!(a.markers, Area::new(232.0, 28.0, 1600.0, 52.0));
    assert_eq!(a.ruler, Area::new(232.0, 52.0, 1600.0, 104.0), "style A is 52 px tall");
    assert_eq!(a.heads, Area::new(0.0, 104.0, 232.0, 872.0));
    assert_eq!(a.along_len(), 1368.0);
    // across, every group has a row of its own, open or folded
    let rows: Vec<f32> = a.slots.iter().map(|s| s.body.height()).collect();
    // can0, can1 (folded), frames, repeats, log, motor, phase, speed, state, power, vbus, dev0's comb, dev0, imu
    assert_eq!(rows, [20.0, 20.0, 32.0, 32.0, 32.0, 20.0, 136.0, 32.0, 32.0, 20.0, 32.0, 26.0, 20.0, 32.0]);
    let can0 = &a.groups[0];
    assert_eq!(can0.area, a.slots[0].head);
    assert_eq!(can0.slots, 0..4, "can0's row stands for its members down to the next group");
}

#[test]
fn narrow_windows_take_the_narrow_header_and_compact_ruler_when_set() {
    let sizes = sizes(Orientation::Horizontal);
    let lanes = lanes(false);
    let lane = lane_size(Orientation::Horizontal);
    let input = |w: f32, narrow| Input {
        motion: None,
        settings: WindowSettings::default(),
        ruler_style: RulerStyle::Vernier,
        narrow_ruler: narrow,
        size: [w, 800.0],
        sizes: &sizes,
        lanes: &lanes,
        lane: &lane,
        scroll: 0.0,
        markers: true,
        view: &no_view,
        hidden: HiddenRoom::default(),
    };
    let a = arrange(&input(720.0, NarrowRuler::AsSet));
    assert_eq!((a.ruler_style, a.ruler.height(), a.heads.width()), (RulerStyle::Vernier, 48.0, 170.0));
    let a = arrange(&input(720.0, NarrowRuler::CompactUnder900));
    assert_eq!((a.ruler_style, a.ruler.height()), (RulerStyle::Compact, 36.0));
    let a = arrange(&input(500.0, NarrowRuler::AsSet));
    assert_eq!(a.heads.width(), 128.0);
    let a = arrange(&input(1200.0, NarrowRuler::CompactUnder900));
    assert_eq!(a.ruler_style, RulerStyle::Vernier, "wide windows keep the set style");
}

#[test]
fn the_overview_moves_on_top_and_the_marker_column_follows_its_setting() {
    let settings = WindowSettings {
        overview: OverviewPlace::Top,
        markers: MarkerColumn::Numbers,
        ..WindowSettings::default()
    };
    let a = arranged(Orientation::Vertical, [1600.0, 1000.0], 0.0, settings);
    assert_tiles(&a, [1600.0, 1000.0]);
    assert_eq!(a.overview, Area::new(184.0, 0.0, 1600.0, 28.0));
    assert_eq!(a.brand, Area::new(0.0, 0.0, 184.0, 28.0));
    assert!(a.overview_head.is_empty());
    assert!(!a.overview_down);
    assert_eq!(a.body.x1, 1600.0);
    assert!(!a.marker_names);
    let settings = WindowSettings { markers: MarkerColumn::Names, ..WindowSettings::default() };
    let a = arranged(Orientation::Vertical, [720.0, 1000.0], 0.0, settings);
    assert_eq!(a.markers.width(), 76.0);
}

#[test]
fn without_a_marker_the_marker_lane_and_column_take_no_room() {
    let size = [1600.0, 900.0];
    let a = arranged_markers(Orientation::Horizontal, size, 0.0, WindowSettings::default(), false);
    assert_tiles(&a, size);
    assert!(a.markers.is_empty() && a.markers_head.is_empty(), "no marker lane: {:?}", a.markers);
    assert_eq!(a.ruler, Area::new(232.0, 28.0, 1600.0, 80.0), "the ruler right under the overview");
    let size = [1600.0, 1000.0];
    let a = arranged_markers(Orientation::Vertical, size, 0.0, WindowSettings::default(), false);
    assert_tiles(&a, size);
    assert!(a.markers.is_empty(), "no marker column: {:?}", a.markers);
    assert_eq!(a.body.x0, 160.0, "the lanes right beside the ruler");
    assert_eq!(a.hit(10.0, 188.0), Some(Hit::Ruler(100.0)));
}

/// Lanes of default size grow to fill the window across; a lane a person sized keeps its size and moves no other lane
/// (TL-135, TL-147).
#[test]
fn lanes_of_default_size_grow_to_fill_the_window_across() {
    let o = Orientation::Vertical;
    let sizes = sizes(o);
    let lanes = lanes(true);
    // track 9 sized by a person at `nine` points
    let input = |grows: bool, w: f32, nine: Option<f32>| {
        let lane = move |t: LaneTrack, _: Option<u16>| {
            let set = nine.filter(|_| t.track.0 == 9);
            LaneSize {
                across: set.unwrap_or(110.0),
                tall_head: false,
                grows: grows && set.is_none(),
                default_across: 110.0,
            }
        };
        arrange(&Input {
            motion: None,
            settings: WindowSettings { orientation: o, ..WindowSettings::default() },
            ruler_style: RulerStyle::Instrument,
            narrow_ruler: NarrowRuler::AsSet,
            size: [w, 1000.0],
            sizes: &sizes,
            lanes: &lanes,
            lane: &lane,
            scroll: 0.0,
            markers: true,
            view: &no_view,
            hidden: HiddenRoom::default(),
        })
    };
    let fixed = input(false, 2400.0, None);
    assert!(fixed.scroll.content < fixed.scroll.view, "room to spare: {:?}", fixed.scroll);
    let grown = input(true, 2400.0, None);
    assert!(grown.scroll.content <= grown.scroll.view, "no overflow: {:?}", grown.scroll);
    assert!(grown.scroll.view - grown.scroll.content < 9.0, "filled to whole points: {:?}", grown.scroll);
    let width = |a: &Arrangement, id: u64| a.slots.iter().find(|s| s.track() == Some(LaneTrack::of(TrackId(id)))).map(|s| s.body.width());
    assert!(width(&grown, 1) > Some(110.0), "a default column grows: {:?}", width(&grown, 1));
    assert_eq!(grown.slots[0].body.width(), 30.0, "a folded group's column stays");
    for nine in [40.0, 400.0] {
        let sized = input(true, 2400.0, Some(nine));
        assert_eq!(width(&sized, 9), Some(nine), "a set size stays");
        let others = |a: &Arrangement| -> Vec<(f32, f32)> {
            a.slots
                .iter()
                .filter(|s| s.track() != Some(LaneTrack::of(TrackId(9))))
                .map(|s| (s.across1 - s.across0, s.body.x0))
                .collect()
        };
        let before = |a: &Arrangement| a.slots.iter().take_while(|s| s.track() != Some(LaneTrack::of(TrackId(9)))).count();
        let n = before(&grown);
        assert_eq!(others(&sized).get(..n), others(&grown).get(..n), "the lanes before it stay where they were");
        let sizes = |a: &Arrangement| -> Vec<f32> { others(a).iter().map(|x| x.0).collect() };
        assert_eq!(sizes(&sized), sizes(&grown), "a set size of {nine} moves no other lane");
    }
    let wide = input(true, 20_000.0, None);
    assert_eq!(width(&wide, 1), Some(110.0 * arrange::GROW_MAX), "at most GROW_MAX times its size");
    let narrow = input(true, 720.0, None);
    assert_eq!(width(&narrow, 1), Some(110.0), "lanes that overflow do not grow");
}

#[test]
fn scrolling_across_is_held_to_the_content_and_moves_heads_with_bodies() {
    let a = v01([720.0, 1200.0]);
    let max = a.scroll.max;
    assert!(max > 0.0);
    assert_eq!(a.scroll.content, a.scroll.view + max);
    let b = arranged(Orientation::Vertical, [720.0, 1200.0], 1e9, WindowSettings::default());
    assert_eq!(b.scroll.offset, max);
    assert_eq!(b.after, 0);
    assert!(b.before > 0);
    let last = b.slots.last().expect("slots");
    assert_eq!(last.body.x1, b.body.x1, "the last column ends at the edge");
    let c = arranged(Orientation::Vertical, [720.0, 1200.0], 100.0, WindowSettings::default());
    for (s, t) in a.slots.iter().zip(&c.slots) {
        assert_eq!(s.body.x0 - 100.0, t.body.x0);
        assert_eq!(s.head.x0 - 100.0, t.head.x0);
    }
    assert_eq!(c.clamp_scroll(-5.0), 0.0);
    let d = arranged(Orientation::Vertical, [720.0, 1200.0], f32::NAN, WindowSettings::default());
    assert_eq!(d.scroll.offset, 0.0);
}

#[test]
fn a_page_on_starts_at_the_first_lane_the_edge_cuts_and_stops_at_the_end() {
    let o = Orientation::Vertical;
    let a = v01([720.0, 1200.0]);
    let edge = a.scroll.view;
    let cut = a.slots.iter().find(|s| s.across1 > edge).expect("a column past the edge");
    let page = a.page_on();
    assert_eq!(page, cut.across0.min(a.scroll.max), "the cut column comes in whole");
    assert!(page > 0.0);
    let b = arranged(o, [720.0, 1200.0], page, WindowSettings::default());
    assert!(b.after < a.after, "{} past the edge after a page, {} before", b.after, a.after);
    let mut at = b;
    for _ in 0..a.slots.len() {
        at = arranged(o, [720.0, 1200.0], at.page_on(), WindowSettings::default());
    }
    assert_eq!(at.scroll.offset, at.scroll.max, "pages reach the end");
    assert_eq!(at.page_on(), at.scroll.max, "and stay there");
    assert_eq!(at.after, 0);
}

#[test]
fn a_page_back_ends_with_the_last_lane_the_near_edge_cuts_and_stops_at_the_start() {
    let o = Orientation::Vertical;
    let size = [720.0, 1200.0];
    let a = arranged(o, size, 1e9, WindowSettings::default());
    assert!(a.before > 0, "columns scrolled past");
    let near = a.scroll.offset;
    let cut = a.slots.iter().rev().find(|s| s.across0 < near).expect("a column before the edge");
    let page = a.page_back();
    assert_eq!(page, (cut.across1 - a.scroll.view).max(0.0), "the cut column comes in whole");
    let b = arranged(o, size, page, WindowSettings::default());
    assert!(b.before < a.before, "{} past the near edge after a page back, {} before", b.before, a.before);
    assert!(
        b.slots.iter().any(|s| s.across0 == cut.across0 && s.body.x1 <= b.body.x1),
        "the column the edge cut shows whole"
    );
    let mut at = b;
    for _ in 0..a.slots.len() {
        at = arranged(o, size, at.page_back(), WindowSettings::default());
    }
    assert_eq!(at.scroll.offset, 0.0, "pages back reach the start");
    assert_eq!(at.page_back(), 0.0, "and stay there");
    assert_eq!(at.before, 0);
}

#[test]
fn hit_testing_finds_every_part() {
    let a = v01([1600.0, 1000.0]);
    assert_eq!(a.hit(1590.0, 10.0), Some(Hit::OverviewHead));
    assert_eq!(a.hit(10.0, 10.0), Some(Hit::Brand));
    assert_eq!(a.hit(10.0, 990.0), Some(Hit::Readout));
    assert_eq!(a.hit(1590.0, 188.0), Some(Hit::Overview(100.0)));
    assert_eq!(a.hit(10.0, 34.0), Some(Hit::RulerHead));
    assert_eq!(a.hit(10.0, 188.0), Some(Hit::Ruler(100.0)));
    assert_eq!(a.hit(200.0, 34.0), Some(Hit::MarkersHead));
    assert_eq!(a.hit(200.0, 288.0), Some(Hit::Markers(200.0)));
    assert_eq!(a.hit(240.0, 4.0), Some(Hit::GroupHead(0)));
    assert_eq!(a.hit(240.0, 64.0), Some(Hit::GroupHead(1)), "the folded can1's column head");
    assert_eq!(a.hit(280.0, 64.0), Some(Hit::Head(1)));
    assert_eq!(a.hit(286.0, 188.0), Some(Hit::Lane { slot: 1, along: 100.0, across: 20.0 }));
}

#[test]
fn hit_testing_turns_with_the_window() {
    let h = arranged(Orientation::Horizontal, [1600.0, 900.0], 0.0, WindowSettings::default());
    assert_eq!(h.hit(332.0, 124.0), Some(Hit::Lane { slot: 1, along: 100.0, across: 0.0 }));
    assert_eq!(h.hit(332.0, 64.0), Some(Hit::Ruler(100.0)));
    assert_eq!(h.hit(10.0, 114.0), Some(Hit::GroupHead(0)));
    assert_eq!(h.hit(10.0, 10.0), Some(Hit::Brand));
    assert_eq!(h.hit(-1.0, 150.0), None);
}

/// The keys held over a wheel event.
#[derive(Clone, Copy)]
enum Held {
    Nothing,
    Shift,
    Alt,
    AltShift,
}

/// A wheel event in `o` with `held`.
fn turned(o: Orientation, (dx, dy): (f32, f32), held: Held) -> WheelAction {
    wheel(Wheel {
        dx,
        dy,
        along: matches!(held, Held::Shift | Held::AltShift),
        fast: matches!(held, Held::Alt | Held::AltShift),
        zoom: false,
        orientation: o,
    })
}

/// Points of time and of the lanes across.
fn moves(time: f32, across: f32) -> WheelAction {
    WheelAction { time, across }
}

#[test]
fn the_wheel_scrolls_lanes_and_sideways_scrolls_time() {
    let w = |dx, dy| turned(Orientation::Horizontal, (dx, dy), Held::Nothing);
    assert_eq!(w(0.0, -40.0), moves(0.0, 40.0), "down shows lanes further on");
    assert_eq!(w(0.0, 40.0), moves(0.0, -40.0));
    assert_eq!(w(-40.0, 0.0), moves(40.0, 0.0), "a touchpad swiped left: later");
    assert_eq!(w(-10.0, -40.0), moves(10.0, 40.0), "a touchpad moved both ways scrolls both");
    assert_eq!(w(-40.0, 10.0), moves(40.0, -10.0));
    assert_eq!(w(0.0, 0.0), WheelAction::default());
}

#[test]
fn the_wheels_axes_turn_with_the_window_when_time_runs_down() {
    let w = |dx, dy| turned(Orientation::Vertical, (dx, dy), Held::Nothing);
    assert_eq!(w(0.0, -40.0), moves(40.0, 0.0), "down scrolls time down: later");
    assert_eq!(w(0.0, 40.0), moves(-40.0, 0.0));
    assert_eq!(w(-40.0, 0.0), moves(0.0, 40.0), "a touchpad swiped left: lanes further right");
    assert_eq!(w(40.0, 0.0), moves(0.0, -40.0));
    assert_eq!(w(-10.0, -40.0), moves(40.0, 10.0), "a touchpad moved both ways scrolls both");
    assert_eq!(w(-40.0, 10.0), moves(-10.0, 40.0));
}

#[test]
fn shift_scrolls_time_alt_scrolls_faster_and_ctrl_leaves_the_wheel_to_zoom() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        for d in [(0.0, -40.0), (-40.0, 0.0), (-10.0, -40.0), (-40.0, -10.0)] {
            assert_eq!(turned(o, d, Held::Shift), moves(40.0, 0.0), "{o:?} {d:?}: Shift, the larger way only");
            assert_eq!(turned(o, d, Held::AltShift), moves(200.0, 0.0), "{o:?} {d:?}: Alt+Shift");
            let own = turned(o, d, Held::Nothing);
            assert_eq!(turned(o, d, Held::Alt), moves(5.0 * own.time, 5.0 * own.across), "{o:?} {d:?}: Alt keeps the axes");
        }
        let zoom = Wheel {
            dy: -40.0,
            zoom: true,
            along: true,
            orientation: o,
            ..Wheel::default()
        };
        assert_eq!(wheel(zoom), WheelAction::default());
    }
}

#[test]
fn a_saved_layout_keeps_the_arrangement() {
    let mut layout = LayoutOwned::new("v");
    layout.arrangement = WindowSettings {
        orientation: Orientation::Vertical,
        overview: OverviewPlace::Top,
        markers: MarkerColumn::Numbers,
        heads: HeadStep::Names,
        head_px: Some(280),
    };
    let back = LayoutOwned::from_ww_bytes_owned(&layout.to_ww_bytes_owned().expect("encodes")).expect("decodes");
    assert_eq!(back.arrangement, layout.arrangement);
}

/// TL-237: the playhead's place in the run counts from the run's start, before 0 for a cursor before the run; a loop
/// is placed the same way.
#[test]
fn run_place_counts_from_the_start_of_the_run() {
    let mut view = crate::view(14.3, 0.2);
    let run = TickSpan::new(Tick(14_000_000_000), Tick(84_500_000_000)).expect("ordered");
    let place = |view: &ViewState| run_place(view, run).expect("one clock");
    assert_eq!(place(&view).at.get(), 0.0, "the start without a cursor");
    assert_eq!(place(&view).length.get(), 70.5);
    view.set_cursor(Some(Tick(14_250_000_000)));
    assert_eq!(place(&view).at.get(), 0.25);
    view.set_cursor(Some(Tick(13_000_000_000)));
    assert_eq!(place(&view).at.get(), -1.0, "before the start");
    assert!(place(&view).looped.is_none());
    let range = TickSpan::new(Tick(15_000_000_000), Tick(16_500_000_000)).expect("ordered");
    view.select(Selection::range_only(range));
    assert!(view.play_loop());
    let looped = place(&view).looped.map(|(a, b)| (a.get(), b.get()));
    assert_eq!(looped, Some((1.0, 2.5)), "the loop's ends from the run's start");
}

/// `text` without the spaces that keep its width or part its thousands.
fn said(text: &str) -> String {
    text.replace(['\u{2007}', '\u{2009}'], "")
}

#[test]
fn readout_fields_drop_by_priority_to_fit() {
    let mut view = crate::view(14.3, 0.2);
    view.set_cursor(Some(Tick(14_452_800_000)));
    let span = TickSpan::new(Tick(14_437_000_000), Tick(14_460_500_000)).expect("ordered");
    view.select(Selection::new([crate::item(1, 4)], Some(span)));
    let extra = [ReadoutField::new("in view", "1 096 items")];
    let width = |f: &ReadoutField| (f.label.chars().count() + f.value.chars().count() + 1) as f32 * 7.0;
    let all = readout(&view, &extra, 10_000.0, &width, 20.0);
    let labels: Vec<&str> = all.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["cursor", "selection", "Δ", "in view"]);
    assert_eq!(said(&all[2].value), "23.500000 ms · 42.55 Hz");
    assert_eq!(
        view_width(&view).map(|t| said(&t)).as_deref(),
        Some("200.00 ms"),
        "the width button shows the view's width"
    );
    let room = width(&all[0]) + width(&all[2]) + 20.0;
    let narrow = readout(&view, &extra, room, &width, 20.0);
    let labels: Vec<&str> = narrow.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["cursor", "Δ"]);
}

/// A view lane `view` of 40 points across, pinned or not (TL-202), at the start of the lanes of [lanes].
fn with_view(pinned: bool) -> Lanes {
    let mut lanes = lanes(true);
    let mut layout = LayoutOwned::new("v01");
    layout.view_mut("notes").pinned = Some(pinned);
    lanes.place_views(&[ViewInfo::new("notes", ClockKey(1))], &layout, ClockKey(1));
    lanes
}

fn view_40(_: &str, px: Option<u16>) -> LaneSize {
    let across = px.map_or(40.0, f32::from);
    LaneSize { across, tall_head: false, grows: false, default_across: 40.0 }
}

fn arranged_view(o: Orientation, size: [f32; 2], lanes: &Lanes, scroll: f32) -> Arrangement {
    let sizes = sizes(o);
    let lane = lane_size(o);
    arrange(&Input {
        motion: None,
        settings: WindowSettings { orientation: o, ..WindowSettings::default() },
        ruler_style: RulerStyle::Instrument,
        narrow_ruler: NarrowRuler::AsSet,
        size,
        sizes: &sizes,
        lanes,
        lane: &lane,
        scroll,
        markers: false,
        view: &view_40,
        hidden: HiddenRoom::default(),
    })
}

/// A pinned lane stands in the pinned area (TRK-20): under the ruler with time across, beside the marker column with
/// time down, where the commentary lane stood. It takes its room from the lanes, does not scroll, and answers hits as a
/// lane with points along and across.
#[test]
fn a_pinned_lane_sits_beside_the_ruler_in_both_orientations() {
    let lanes = with_view(true);
    let size = [1600.0, 900.0];
    let a = arranged_view(Orientation::Horizontal, size, &lanes, 50.0);
    assert_tiles(&a, size);
    assert_eq!(a.ruler, Area::new(232.0, 28.0, 1600.0, 80.0));
    assert_eq!(a.pinned, Area::new(232.0, 80.0, 1600.0, 120.0), "40 px under the ruler");
    assert_eq!(a.pinned_head, Area::new(0.0, 80.0, 232.0, 120.0));
    assert_eq!(a.body.y0, 120.0, "the lanes start under it");
    let (i, s) = a.slots.iter().enumerate().find(|(_, s)| s.view() == Some("notes")).expect("the view's slot");
    assert!(s.pinned && i == 0, "pinned slots come first");
    assert_eq!(s.body, a.pinned, "the scroll moves it nowhere");
    assert_eq!(a.hit(300.0, 90.0), Some(Hit::Lane { slot: 0, along: 68.0, across: 10.0 }));
    assert_eq!(a.hit(10.0, 90.0), Some(Hit::Head(0)));
    assert!(a.visible(s));
    assert!(a.scroll.content < 2000.0 && a.slots.iter().skip(1).all(|s| !s.pinned));
    let size = [1600.0, 1000.0];
    let a = arranged_view(Orientation::Vertical, size, &lanes, 0.0);
    assert_tiles(&a, size);
    assert_eq!((a.pinned.x0, a.pinned.x1), (160.0, 200.0), "40 px right of the ruler");
    assert_eq!(a.body.x0, 200.0);
    let s = a.slots.first().expect("the view's slot");
    assert_eq!(
        (s.body.x0, s.body.x1, s.head.x0, s.head.x1),
        (160.0, 200.0, 160.0, 200.0),
        "its head over it in the band"
    );
    let plain = self::lanes(true);
    let a = arranged_view(Orientation::Horizontal, [1600.0, 900.0], &plain, 0.0);
    assert!(a.pinned.is_empty() && a.pinned_head.is_empty(), "no pinned lane: no room");
}

/// An unpinned view lane scrolls with the lanes, at the start of its lane group.
#[test]
fn an_unpinned_view_lane_scrolls_with_the_lanes() {
    let lanes = with_view(false);
    let a = arranged_view(Orientation::Horizontal, [1600.0, 900.0], &lanes, 0.0);
    assert!(a.pinned.is_empty());
    let s = a.slots.first().expect("the view's slot");
    assert_eq!((s.view(), s.pinned, s.across0, s.across1), (Some("notes"), false, 0.0, 40.0));
    assert_eq!(s.body.y0, a.body.y0);
    let scrolled = arranged_view(Orientation::Horizontal, [1600.0, 400.0], &lanes, 20.0);
    let s = scrolled.slots.first().expect("the view's slot");
    assert_eq!(s.body.y0, scrolled.body.y0 - 20.0, "it moves with the scroll");
}

/// Pinned lanes fill the pinned area up to half the lanes' room; those past it lead the scrolling lanes (TRK-20).
#[test]
fn pinned_lanes_past_half_the_room_lead_the_scrolling_lanes() {
    let mut layout = LayoutOwned::new("v01");
    for t in [1, 2, 3, 4] {
        layout.lane_mut(TrackId(t)).pinned = true;
    }
    for t in [1, 2, 3] {
        layout.lane_mut(TrackId(t)).across_px = Some(100);
    }
    let lanes = build(&tracks(), &layout, ClockKey(1), |_, _| false);
    let a = arranged_view(Orientation::Horizontal, [1600.0, 500.0], &lanes, 0.0);
    let room = 500.0 - a.pinned.y0 - (a.readout.height());
    let pinned: Vec<LaneTrack> = a.slots.iter().filter(|s| s.pinned).filter_map(Slot::track).collect();
    // lane order is by path: can1.a (100 px), can1.b (32 px), frames (100 px), repeats (100 px)
    assert_eq!(pinned, [LaneTrack::of(TrackId(3)), LaneTrack::of(TrackId(4))], "frames would pass half of {room}");
    assert_eq!(a.pinned.height(), 132.0);
    let next: Vec<LaneTrack> = a.slots.iter().filter(|s| !s.pinned).take(2).filter_map(Slot::track).collect();
    assert_eq!(
        next,
        [LaneTrack::of(TrackId(1)), LaneTrack::of(TrackId(2))],
        "the rest lead the scrolling lanes, in order"
    );
    assert_eq!(a.slots.get(2).map(|s| (s.across0, s.across1)), Some((0.0, 100.0)));
    for g in &a.groups {
        assert!(
            a.slots.get(g.slots.clone()).is_some_and(|s| s.iter().all(|s| !s.pinned)),
            "groups index past the pinned slots"
        );
    }
}

#[test]
fn each_wheel_preset_gives_the_keys_apart() {
    for p in WheelPreset::ALL {
        let k = p.keys();
        assert!(k.zoom() != k.along() && k.zoom() != k.fast() && k.along() != k.fast(), "{p:?}: {k:?}");
        assert_eq!(WheelPreset::from_id(p.id()), Some(p));
        assert_eq!(k.preset(), Some(p));
    }
    assert_eq!(InputMap::default().wheel.preset(), Some(WheelPreset::Eventfull));
    let resolve = WheelPreset::Resolve.keys();
    assert_eq!((resolve.zoom(), resolve.along()), (WheelKey::Alt, WheelKey::Command));
}

#[test]
fn over_a_strip_the_wheel_zooms_up_and_down_and_scrolls_time_sideways() {
    let turn = |dx, dy, zoom, along, fast| strip_wheel(StripWheel { dx, dy, zoom, along, fast });
    let act = |time, zoom| StripAction { time, zoom };
    assert_eq!(turn(0.0, 4.0, true, false, false), act(0.0, 4.0), "up zooms in");
    assert_eq!(turn(0.0, -4.0, true, false, false), act(0.0, -4.0), "down zooms out");
    assert_eq!(turn(-4.0, 0.0, true, false, false), act(4.0, 0.0), "a touchpad swiped left: later");
    assert_eq!(turn(-4.0, 2.0, true, false, false), act(4.0, 2.0), "both ways do both");
    assert_eq!(turn(-4.0, 2.0, true, false, true), act(20.0, 10.0), "the fast key: five times as far");
    assert_eq!(turn(-1.0, -4.0, false, true, false), act(4.0, 0.0), "along: the larger way only, down later");
    assert_eq!(turn(0.0, -4.0, false, false, false), act(0.0, 0.0), "no gesture asked: no lanes to scroll");
    assert_eq!(turn(-4.0, -4.0, false, false, false), act(4.0, 0.0), "sideways still scrolls");
}

/// TL-201: while an end of the selection is dragged over a millisecond's and a second's edge and the window zooms, the
/// bar's extent, its rate and the view's width keep their unit and width, so the fields and buttons beside them stay.
#[test]
fn a_drag_and_a_zoom_move_nothing_beside_their_numbers() {
    let mut view = crate::view(14.3, 0.2);
    let start = 14_000_000_000;
    let value = |view: &ViewState| {
        let all = readout(view, &[], 10_000.0, &|_| 1.0, 0.0);
        all.into_iter().find(|f| f.label == "Δ").expect("a range is selected").value
    };
    let mut drag = |ns: i64| {
        let span = TickSpan::new(Tick(start), Tick(start + ns)).expect("ordered");
        view.select(Selection::range_only(span));
        value(&view)
    };
    let around = [998_000, 1_001_000, 999_000, 1_150_000].map(&mut drag);
    assert!(around.iter().all(|t| t.contains(" µs · ")), "one unit under 1 200: {around:?}");
    let past = [990_000_000, 1_010_000_000, 1_300_000_000, 990_000_000].map(&mut drag);
    let first = past[0].chars().count();
    assert!(past.iter().all(|t| t.chars().count() == first), "one width, with a rate or without: {past:?}");
    view.select(Selection::default());
    let span = TickSpan::new(Tick(start), Tick(start + 1_001_000)).expect("ordered");
    view.select(Selection::range_only(span));
    assert!(value(&view).contains("1.001"), "a new range starts anew: {:?}", value(&view));

    let mut zoom = |s: f64| {
        let w = Window::new(view.window().anchor(), FloatSecs::of(0.0), FloatSecs::of(s)).expect("valid");
        view.set_window(w).expect("inside the limits");
        view_width(&view).expect("a clock with a grid")
    };
    let widths = [0.98, 1.02, 0.99, 1.3, 0.9, 0.7].map(&mut zoom);
    let units: Vec<&str> = widths
        .iter()
        .filter_map(|t| t.rsplit_once(' '))
        .map(|(_, u)| u.trim_end_matches('\u{2007}'))
        .collect();
    assert_eq!(units, ["ms", "ms", "ms", "s", "s", "ms"], "{widths:?}");
    let first = widths[0].chars().count();
    assert!(widths.iter().all(|t| t.chars().count() == first), "one width: {widths:?}");
}

/// The hidden lanes' list takes its line after the last lane, the lanes growing to what is left, and scrolls with them
/// once it is open; without a hidden lane it takes nothing (TL-339).
#[test]
fn the_hidden_lanes_line_follows_the_last_lane() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let sizes = sizes(o);
        let lanes = lanes(true);
        let lane = lane_size(o);
        let at = |hidden, scroll| {
            arrange(&Input {
                motion: None,
                settings: WindowSettings { orientation: o, ..WindowSettings::default() },
                ruler_style: RulerStyle::Instrument,
                narrow_ruler: NarrowRuler::AsSet,
                size: [1600.0, 900.0],
                sizes: &sizes,
                lanes: &lanes,
                lane: &lane,
                scroll,
                markers: true,
                view: &no_view,
                hidden,
            })
        };
        let none = at(HiddenRoom::default(), 0.0);
        assert!(none.hidden.is_empty(), "no line: {:?}", none.hidden);
        let across = |a: Area| if o == Orientation::Vertical { (a.x0, a.x1) } else { (a.y0, a.y1) };
        let open = HiddenRoom { line: 20.0, list: 60.0 };
        let a = at(open, 1e6);
        let last = a.slots.last().expect("lanes");
        let (from, to) = across(a.hidden);
        assert!(
            (from - across(last.head).1).abs() < 0.01,
            "right after the last lane: {:?} {:?}",
            a.hidden,
            last.head
        );
        assert!((to - from - 80.0).abs() < 0.01, "its line and its list: {:?}", a.hidden);
        assert!(to <= across(a.heads).1 + 0.01, "scrolled to its end: {:?} in {:?}", a.hidden, a.heads);
    }
}
