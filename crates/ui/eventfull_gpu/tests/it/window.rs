//! The window's arrangement painted (E13, TL-85): frame v01 with time down, wide and narrow in both themes, and the
//! same window turned to time across (frame 1), with real event and series lanes from the samples.
//!
//! Put each PNG beside the frame's: `v01_window_wide_*` ↔ `v01-window-wide-*`, `v01_window_narrow_*` ↔
//! `v01-window-narrow-*`, `frame1_window_*` ↔ `01-window-wide-*`. The marker names, packet columns (E14), overview
//! content (TL-51) and readout counts the frames draw come later; the parts, sizes and switch are these.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::{gpu_harness, with_lanes_state};
use egui::{Align2, Color32, LayerId, Painter, Pos2, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use egui_kittest::kittest::Queryable as _;
use eventfull_core::TrackId;
use eventfull_samples::EventsRun;
use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, write_labels_of};
use eventfull_samples::series::{SeriesRun, frame4_phase_run};
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::window::{self, LaneContent, Marker, WindowInput};
use eventfull_timeline::{events, series};
use eventfull_view::arrange::{
    self, Arrangement, HiddenRoom, Hit, Input, LaneSize, NarrowRuler, ReadoutField, Slot, SlotKind, WindowSettings,
};
use eventfull_view::events::{CategoryBits, CountScale, EventLaneInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::lanes::{Lanes, TrackInfo, build};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::series::{Channels, SeriesLane, SeriesLaneInput, SeriesTrack, ValueAxisState};
use eventfull_view::{GroupKeyOwned, IdleMode, LayoutOwned, NO_SPANS, Orientation, Selection, TimeAxis, ViewState, Viewport, Window};

/// v01's window: 150 ms around the CRC burst, the cursor on it, a selection of 23.5 ms.
const WINDOW_S: (f64, f64) = (14.375, 0.15);
const CURSOR_NS: i64 = 14_452_800_000;
const SELECTION_NS: (i64, i64) = (14_437_000_000, 14_460_500_000);
const WIDE: [f32; 2] = [1600.0, 1000.0];
const NARROW: [f32; 2] = [720.0, 1200.0];

/// What each track of the window shows.
#[derive(Clone, Copy)]
enum Kind {
    /// CAN frames with labels.
    Can { labels: bool },
    /// The phase currents, a lane per channel or overlaid.
    Phase(Channels),
}

/// The window's tracks: id, path, what it shows, its size across down and across.
const TRACKS: [(u64, &str, Kind, [f32; 2]); 9] = [
    (1, "can0.frames", Kind::Can { labels: true }, [40.0, 384.0]),
    (2, "can0.repeats", Kind::Can { labels: false }, [32.0, 110.0]),
    (3, "can0.can1.a", Kind::Can { labels: false }, [32.0, 110.0]),
    (4, "can0.can1.b", Kind::Can { labels: false }, [32.0, 110.0]),
    (5, "motor.phase", Kind::Phase(Channels::Auto), [136.0, 170.0]),
    (6, "motor.state", Kind::Can { labels: false }, [32.0, 76.0]),
    (7, "motor.current", Kind::Phase(Channels::Overlay), [72.0, 110.0]),
    (8, "power.events", Kind::Can { labels: false }, [32.0, 110.0]),
    (9, "log", Kind::Can { labels: true }, [32.0, 180.0]),
];

fn can_flags() -> &'static FlagTable {
    static T: OnceLock<FlagTable> = OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
            .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
            .expect("bits under 32")
    })
}

fn frames() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| frame2_run(2).expect("frame 2's run"))
}

fn phase() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let run = frame4_phase_run(4).expect("frame 4's phase run");
        let t = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
        (run, t)
    })
}

fn kind(t: TrackId) -> Option<(Kind, &'static str)> {
    TRACKS.iter().find(|x| x.0 == t.0).map(|x| (x.2, x.1))
}

fn lanes(folded: bool) -> Lanes {
    let tracks: Vec<TrackInfo> = TRACKS
        .iter()
        .map(|(id, path, ..)| TrackInfo::new(TrackId(*id), path.split('.').map(str::to_owned).collect(), ClockKey(0)))
        .collect();
    let mut layout = LayoutOwned::new("v01");
    layout.set_collapsed(&GroupKeyOwned::Path { segments: vec!["can0".to_owned(), "can1".to_owned()] }, folded);
    build(&tracks, &layout, ClockKey(0), |_, _| false)
}

fn view() -> ViewState {
    let clock = frames().clock().clone();
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(WINDOW_S.0), FloatSecs::of(WINDOW_S.1)).expect("a window");
    let mut v = ViewState::new(clock, w).expect("same clock");
    v.set_cursor(Some(Tick(CURSOR_NS)));
    let span = TickSpan::new(Tick(SELECTION_NS.0), Tick(SELECTION_NS.1)).expect("ordered");
    v.select(Selection::range_only(span));
    v
}

fn arranged(o: Orientation, size: [f32; 2], theme: &Theme, scroll: f32) -> Arrangement {
    let sizes = window::sizes(theme, o);
    let lanes = lanes(true);
    let lane = |t: LaneTrack, _: Option<u16>| {
        let across = TRACKS.iter().find(|x| x.0 == t.track.0).map_or(32.0, |x| match o {
            Orientation::Horizontal => x.3[0],
            Orientation::Vertical => x.3[1],
        });
        LaneSize {
            across,
            tall_head: matches!(kind(t.track), Some((Kind::Phase(_), _))),
            grows: false,
            default_across: across,
        }
    };
    arrange::arrange(&Input {
        motion: None,
        settings: WindowSettings { orientation: o, ..WindowSettings::default() },
        ruler_style: RulerStyle::Instrument,
        narrow_ruler: NarrowRuler::AsSet,
        size,
        sizes: &sizes,
        lanes: &lanes,
        lane: &lane,
        scroll,
        markers: true,
        // no view lanes among these lanes
        view: &|_, _| LaneSize { across: 0.0, tall_head: false, grows: false, default_across: 0.0 },
        hidden: HiddenRoom::default(),
    })
}

/// The samples as lanes; series lanes kept from their body for their head's value axis.
struct Samples<'t> {
    theme: &'t Theme,
    series: BTreeMap<u64, SeriesLane>,
    cursor: Option<Tick>,
}

impl LaneContent for Samples<'_> {
    fn head(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        let c = &self.theme.colors;
        let SlotKind::Track(t) = slot.kind else { return };
        let Some((k, path)) = kind(t.track) else { return };
        let name = path.rsplit('.').next().unwrap_or(path);
        let at = rect.left_top()
            + vec2(
                8.0 + if o == Orientation::Horizontal {
                    f32::from(slot.depth) * 12.0
                } else {
                    0.0
                },
                6.0,
            );
        let glyph = if matches!(k, Kind::Can { .. }) { "◆" } else { "~" };
        painter.text(at, Align2::LEFT_TOP, format!("{glyph} {name}"), self.theme.label_font(), c.ink);
        if let Some(lane) = self.series.get(&t.track.0) {
            series::paint_value_axis(painter, rect, o, self.theme, lane);
        }
    }

    fn body(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation, axis: &TimeAxis) {
        let SlotKind::Track(t) = slot.kind else { return };
        let Some((k, _)) = kind(t.track) else { return };
        let across_px = f64::from(match o {
            Orientation::Horizontal => rect.height(),
            Orientation::Vertical => rect.width(),
        });
        match k {
            Kind::Can { labels } => {
                let run = frames();
                let reads = run.reads().expect("reads");
                let look = |ordinal: u64, _: u32, out: &mut eventfull_view::Texts| {
                    // an item whose payload does not read has no label
                    write_labels_of(&reads, ordinal, |t| out.list_fmt(t)).unwrap_or(());
                };
                let width = events::label_width(painter, self.theme);
                let input = EventLaneInput {
                    axis,
                    clock: run.clock(),
                    map: None,
                    orientation: o,
                    across_px,
                    flags: can_flags(),
                    glyph: GroupGlyph::default(),
                    scale: CountScale::default(),
                    labels,
                    width: &width,
                    line_px: events::line_px(self.theme),
                    look: &look,
                    shown_at: None,
                    explain: false,
                    rows: None,
                };
                let lane = eventfull_view::events::layout(&reads, &input).expect("an event lane");
                crate::paint_events(painter, rect, o, self.theme, &lane);
            }
            Kind::Phase(channels) => self.series_lane(painter, (rect, o, axis, across_px), t.track, (phase(), channels, "A")),
        }
    }
}

impl Samples<'_> {
    fn series_lane(
        &mut self,
        painter: &Painter,
        (rect, o, axis, across_px): (Rect, Orientation, &TimeAxis, f64),
        t: TrackId,
        ((run, track), channels, unit): (&(SeriesRun, SeriesTrack), Channels, &str),
    ) {
        let input = SeriesLaneInput {
            budget: Default::default(),
            digits: eventfull_view::series::Digits::DEFAULT,
            digits_from: eventfull_view::series::DigitsFrom::Span,
            width: eventfull_view::series::NumberWidth::Natural,
            readout: eventfull_view::series::CursorReadout::Held,
            end: None,
            axis,
            clock: run.clock(),
            map: None,
            orientation: o,
            across_px,
            channels,
            unit: unit.into(),
            names: &[],
            value: &ValueAxisState::default(),
            cursor: self.cursor,
            hover: None,
            wrap: None,
        };
        let lane = eventfull_view::series::layout(run.chain(), track, &input).expect("a series lane");
        crate::paint_series(painter, rect, o, self.theme, &lane);
        self.series.insert(t.0, lane);
    }
}

/// What a board's frame did, for the tests that click.
#[derive(Default)]
struct Out {
    orientation: Option<Orientation>,
    toggled: Option<GroupKeyOwned>,
}

/// The window at `size` with time running `o`, painted from the top left.
fn board(ui: &mut Ui, theme: &Theme, o: Orientation, size: [f32; 2], out: &mut Out) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let a = arranged(o, size, theme, 0.0);
    let mut view = view();
    let vp = Viewport::new(f64::from(a.along_len())).expect("lanes along");
    let axis = TimeAxis::new(view.clock(), view.window(), vp, NO_SPANS, IdleMode::Folded).expect("an axis");
    let markers = [
        Marker { tick: Tick(14_385_200_000), number: 1, name: "ramp start" },
        Marker { tick: Tick(CURSOR_NS), number: 2, name: "CRC burst" },
    ];
    let extra = [ReadoutField::new("selected", "can0.frames #4 102")];
    let input = WindowInput {
        arrangement: &a,
        axis: &axis,
        title: "bench-17.wwt",
        clock_name: "host · 1 ns",
        markers: &markers,
        data: NO_SPANS,
        idle: NO_SPANS,
        run: Some(TickSpan::new(Tick(0), Tick(20_000_000_000)).expect("ordered")),
        fits: Some(TickSpan::new(Tick(0), Tick(20_000_000_000)).expect("ordered")),
        readout: &extra,
        lane_drag: Some(eventfull_timeline::window::LaneDrag::default()),
        tool: eventfull_view::shape::SelectTool::default(),
        tool_buttons: true,
        pin: eventfull_timeline::window::TimePin::default(),
        outlines: &[],
        settings: false,
        strips: &[],
        transport: None,
        tracks: None,
    };
    let mut content = Samples { theme, series: BTreeMap::new(), cursor: view.cursor() };
    let mut scroll = 0.0;
    let r = window::show(ui, Pos2::ZERO, theme, &mut view, &input, &mut content, &mut scroll).expect("a window");
    out.orientation = out.orientation.or(r.orientation);
    out.toggled = out.toggled.clone().or(r.toggled);
}

fn harness(theme: &Theme, o: Orientation, size: [f32; 2]) -> egui_kittest::Harness<'static, Out> {
    let theme = *theme;
    let (builder, render_state) = gpu_harness();
    builder.with_size(vec2(size[0], size[1])).build_ui_state(
        with_lanes_state(render_state, move |ui, out: &mut Out| board(ui, &theme, o, size, out)),
        Out::default(),
    )
}

fn snapshot(theme: &Theme, o: Orientation, size: [f32; 2], name: &str) {
    let mut h = harness(theme, o, size);
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(80));
}

#[test]
fn v01_window_wide_light() {
    snapshot(&Theme::LIGHT, Orientation::Vertical, WIDE, "v01_window_wide_light");
}

#[test]
fn v01_window_wide_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, WIDE, "v01_window_wide_dark");
}

#[test]
fn v01_window_narrow_light() {
    snapshot(&Theme::LIGHT, Orientation::Vertical, NARROW, "v01_window_narrow_light");
}

#[test]
fn v01_window_narrow_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, NARROW, "v01_window_narrow_dark");
}

#[test]
fn frame1_window_wide_light() {
    snapshot(&Theme::LIGHT, Orientation::Horizontal, [1600.0, 900.0], "frame1_window_wide_light");
}

#[test]
fn frame1_window_wide_dark() {
    snapshot(&Theme::DARK, Orientation::Horizontal, [1600.0, 900.0], "frame1_window_wide_dark");
}

fn pixel(h: &mut egui_kittest::Harness<'_, Out>, at: Pos2) -> Color32 {
    let img = h.render().expect("a render");
    let p = img.get_pixel(at.x as u32, at.y as u32);
    Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])
}

/// The parts land where the arrangement put them: the ruler's ground, the cursor's accent line across a lane, the
/// overview strip down the right edge.
#[test]
#[expect(
    clippy::float_cmp_const,
    reason = "the layout takes this value from the constant itself; no arithmetic rounds it"
)]
fn v01_parts_sit_where_arranged() {
    let theme = Theme::LIGHT;
    let a = arranged(Orientation::Vertical, WIDE, &theme, 0.0);
    assert_eq!((a.ruler.x1, a.markers.x1), (160.0, 236.0));
    assert_eq!(a.overview.x0, WIDE[0] - 28.0);
    let mut h = harness(&theme, Orientation::Vertical, WIDE);
    h.run();
    // the cursor's line along time: 14.4528 s of a 150 ms window from 14.375 s over the lanes' length
    let along = ((CURSOR_NS as f64 / 1e9 - WINDOW_S.0) / WINDOW_S.1 * f64::from(a.along_len())) as f32;
    let y = a.body.y0 + along.round() + 0.5;
    let log = a.slots.iter().find(|s| s.track() == Some(LaneTrack::of(TrackId(9)))).expect("the log column");
    let x = log.body.x1 - 3.0;
    assert_eq!(pixel(&mut h, pos2(x, y)), theme.colors.accent, "the cursor crosses the log column");
    assert_eq!(
        pixel(&mut h, pos2(a.overview.x0 + 14.0, a.overview.y1 - 4.0)),
        theme.colors.surface,
        "the overview's ground"
    );
}

/// A click on the toolbar's "time across" cell asks to turn the window; a click on a group's head folds it.
#[test]
fn the_switch_turns_the_window_and_a_group_head_folds() {
    let mut h = harness(&Theme::DARK, Orientation::Vertical, WIDE);
    h.run();
    h.get_by_label("time across").click();
    h.run();
    assert_eq!(h.state().orientation, Some(Orientation::Horizontal));
    h.get_by_label("group motor").click();
    h.run();
    assert_eq!(h.state().toggled, Some(GroupKeyOwned::Path { segments: vec!["motor".to_owned()] }));
}

/// Narrow, the columns past the right edge are counted for the hint, and Shift+wheel scrolls them in.
#[test]
fn v01_narrow_counts_columns_past_the_edge() {
    let theme = Theme::LIGHT;
    let a = arranged(Orientation::Vertical, NARROW, &theme, 0.0);
    assert!(a.after >= 2, "{} columns past the edge", a.after);
    assert!(!a.marker_names, "numbers only under 1000 points");
    let b = arranged(Orientation::Vertical, NARROW, &theme, a.scroll.max);
    assert_eq!(b.after, 0);
    assert_eq!(b.hit(b.body.x1 - 1.0, b.body.y0 + 1.0).map(|h| matches!(h, Hit::Lane { .. })), Some(true));
}
