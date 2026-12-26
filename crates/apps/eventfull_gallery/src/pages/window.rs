//! The window page (E13, frames 1 and v01): the window's arrangement with real lanes, time across or down, turned by
//! the switch on its overview's row or the gallery's. Its switches: the overview's place (S11), the marker column (S12) and the
//! narrow ruler (S3). Wheel: the lanes across, time with time down; wheel sideways: the other; Shift: time; Alt: five times
//! as far; Ctrl+wheel: zoom; a click puts the cursor; a group's head folds it.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Painter, Rect, RichText, Sense, Ui};
use eventfull_core::TrackId;
use eventfull_samples::EventsRun;
use eventfull_samples::can::{frame2_run, write_labels_of};
use eventfull_samples::series::{SeriesRun, frame4_phase_run};
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::head::{self, HeadIcon, LaneHead};
use eventfull_timeline::input::input_map;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::window::{self, LaneContent, Marker, WindowInput};
use eventfull_timeline::{events, series};
use eventfull_view::WheelKeys;
use eventfull_view::arrange::{self, HiddenRoom, Input, LaneSize, MarkerColumn, NarrowRuler, OverviewPlace, Slot, SlotKind};
use eventfull_view::events::{CountScale, EventLaneInput, GroupGlyph};
use eventfull_view::lanes::{TrackInfo, build};
use eventfull_view::series::{Channels, SeriesLane, SeriesLaneInput, SeriesTrack, ValueAxisState};
use eventfull_view::{
    IdleMode, LayoutOwned, NO_SPANS, Orientation, PlayClock, Selection, SystemPlayClock, TimeAxis, ViewState, Viewport, Window,
};

use super::events::can;
use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};
use eventfull_timeline::surface::Body;

inventory::submit! {
    PageEntry {
        name: "Window",
        group: "Assembly",
        element: "Window",
        order: 600,
        story: Story {
            problem: "A protocol analyser shows ten tracks at once: CAN frames, motor phase currents, power events, a log. \
                      On a wide monitor time should run across; on a tall one, or beside code, time running down fits \
                      better. Rebuilding the layout by hand for each case loses the overview, the ruler and markers.",
            setup: "The whole window over frame 2's CAN run and frame 4's phase currents: overview, ruler, \
                    marker column and ten real lanes in groups, 150 ms around a CRC error burst, with a cursor and a \
                    23.5 ms selection.",
            try_it: "Turn the window with the switch on the overview's row or the gallery's orientation switch: every part moves to \
                     its place. The wheel scrolls the lanes (time, with time down), the wheel sideways the other way, \
                     Shift and either scroll time, Alt scrolls five times as far, Ctrl and the wheel zoom; click a group's head to fold it. Drag \
                     the overview's box to pan, either of its ends to zoom.",
            solution: "The window's arrangement is computed from one layout (eventfull_view) for either orientation, \
                       with switches for the overview's place, the marker column and the narrow ruler. The same lanes \
                       and painters serve both.",
        },
        make: || Box::new(WindowPage::new(Variant::Plain)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Lanes past both edges",
        group: "Assembly",
        element: "Window",
        order: 601,
        story: Story {
            problem: "Ten lanes do not fit a laptop's window. Scrolled down to the motor's lanes, the CAN lanes above are \
                      out of sight, and nothing says they are there or how to get back to them.",
            setup: "The window page's run and lanes, scrolled part way down: lanes lie past the top edge and past the \
                    bottom edge.",
            try_it: "Click the chip at the top of the heads to bring back the lanes scrolled past, the one at the bottom \
                     for the lanes still to come. Turn the window: with time down the chips stand at the left and the \
                     right of the head band.",
            solution: "The arrangement counts the lanes wholly past either edge; a chip at each edge says how many and \
                       scrolls a page that way, the lane the edge cut coming in whole (TL-138).",
        },
        make: || Box::new(WindowPage::new(Variant::Scrolled)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Standard view widths",
        group: "Assembly",
        element: "Window",
        order: 602,
        story: Story {
            problem: "Comparing two captures means looking at both at the same width: 10 ms of CAN traffic here, 10 ms \
                      there. Zooming with the wheel lands on 9.7 ms or 13 ms, never on the round span a person has in \
                      mind.",
            setup: "The window page's run and lanes, 150 ms wide, with the width menu open at the readout bar's right \
                    end.",
            try_it: "Pick a width: the window glides to it about the cursor, which stays where it is on screen. Fit all \
                     glides to all the data. The button shows the width at any zoom; a width the view's limits refuse \
                     is listed disabled, its tooltip saying why.",
            solution: "The standard widths are a list in eventfull_view (1 µs to a week); the view zooms to one about the \
                       cursor where the window shows it, else about its middle, and follow keeps the window (TL-139).",
        },
        make: || Box::new(WindowPage::new(Variant::WidthMenu)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Following the playhead",
        group: "Assembly",
        element: "Window",
        order: 603,
        story: Story {
            problem: "Watching a recording play, or data arrive live, the interesting moment should stay where the eye \
                      is: not run off the right edge, not jump a page at a time. Where that place is depends on the \
                      task: the middle to see what comes before and after, near the right edge for live data.",
            setup: "The window page's run and lanes, follow on, its handle at 70 % of the width and the cursor there. \
                    Play moves the cursor on the gallery's clock.",
            try_it: "Press Play: the lanes scroll under the cursor, which stays at the handle. Drag the triangle on the \
                     ruler's lower edge to move that place. Pan or zoom: follow lets go and its button after the ruler styles \
                     shows it; click the button to take the view back, again to turn follow off.",
            solution: "Follow is part of the view's transport: on or off, let go by the person's pan, zoom or drag, and \
                       a place across the window the followed time keeps. The host says which time: the playhead, or \
                       the newest tick of live data (ViewState::follow_to) (TL-140).",
        },
        make: || Box::new(WindowPage::new(Variant::Following)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Before the first marker",
        group: "Assembly",
        element: "Window",
        order: 604,
        story: Story {
            problem: "On a laptop every row of height is time not shown. A toolbar row that holds only a name and two \
                      buttons, and a marker lane that stays empty until someone drops a marker, take two rows from the \
                      lanes.",
            setup: "The window page's run and lanes with no marker: the name and the orientation switch sit in the \
                    overview's head cell, the ruler right under the overview.",
            try_it: "Rest the pointer on the name: the project's title or source shows after 0.2 s. Drag the overview's \
                     box to pan, drag either of its ends to move that end of the window, click beside it to centre \
                     the window there.",
            solution: "The arrangement has no toolbar: the overview's head cell holds the name and the switch, stacked \
                       over the strip when it runs down the side. The marker lane or column takes no room while no \
                       marker exists (TL-146).",
        },
        make: || Box::new(WindowPage::new(Variant::NoMarkers)),
    }
}

/// The place the Following page holds the cursor at.
const FOLLOW_PLACE: f64 = 0.7;
/// How fast the Following page plays, times real time: 150 ms of the run cross the window in 3 s.
const PLAY_RATE: f64 = 0.05;

/// The system's clock slowed to [PLAY_RATE].
#[derive(Debug, Default)]
struct SlowClock(SystemPlayClock);

impl PlayClock for SlowClock {
    fn now(&self) -> FloatSecs {
        self.0.now() * PLAY_RATE
    }
}

/// What a window page starts with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Variant {
    /// The lanes at the top.
    Plain,
    /// The lanes scrolled [SCROLLED_PX] on: lanes past both edges.
    Scrolled,
    /// The width menu open.
    WidthMenu,
    /// Follow at [FOLLOW_PLACE], the cursor there, a Play switch.
    Following,
    /// No marker: no marker lane.
    NoMarkers,
}

/// How far the Scrolled page starts scrolled across, in points.
const SCROLLED_PX: f32 = 90.0;

/// The seeds of frame 2's CAN run and frame 4's phase run.
const SEEDS: (u64, u64) = (2, 4);
/// v01's window: 150 ms around the CRC burst, the cursor on it, a 23.5 ms selection.
const WINDOW: (FloatSecs, FloatSecs) = (FloatSecs::of(14.375), FloatSecs::of(0.15));
const CURSOR: Tick = Tick(14_452_800_000);
const SELECTION: (Tick, Tick) = (Tick(14_437_000_000), Tick(14_460_500_000));
/// The phase run's length, the overview's run.
const RUN: Ticks = Ticks(20_000_000_000);

/// What a track of the page shows.
#[derive(Clone, Copy)]
enum Kind {
    /// CAN frames, with item labels or without.
    Can(bool),
    /// The phase currents, a lane per channel or overlaid.
    Phase(Channels),
}

/// The page's tracks: id, path, what it shows, its size across with time across and down.
const TRACKS: [(u64, &str, Kind, [f32; 2]); 10] = [
    (1, "can0.frames", Kind::Can(true), [40.0, 384.0]),
    (2, "can0.repeats", Kind::Can(false), [32.0, 110.0]),
    (3, "can0.can1.rx", Kind::Can(false), [32.0, 110.0]),
    (4, "can0.can1.tx", Kind::Can(false), [32.0, 110.0]),
    (5, "motor.phase", Kind::Phase(Channels::Auto), [136.0, 170.0]),
    (6, "motor.state", Kind::Can(false), [32.0, 76.0]),
    (7, "motor.current", Kind::Phase(Channels::Overlay), [72.0, 110.0]),
    (8, "power.events", Kind::Can(false), [32.0, 110.0]),
    (9, "log", Kind::Can(true), [32.0, 180.0]),
    (10, "i2c0.transfer", Kind::Can(false), [32.0, 140.0]),
];

fn kind(t: TrackId) -> Option<(Kind, &'static str, [f32; 2])> {
    TRACKS.iter().find(|x| x.0 == t.0).map(|x| (x.2, x.1, x.3))
}

/// The page's state: its layout (the window's settings among them), its view, the lanes' scroll.
struct WindowPage {
    runs: Result<(EventsRun, SeriesRun, SeriesTrack), String>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    scroll: f32,
    narrow_ruler: NarrowRuler,
    /// Open the width menu at the next frame.
    open_width_menu: bool,
    /// The page plays the cursor (Following); its clock.
    play: Option<Arc<dyn PlayClock>>,
    /// Whether the page has markers.
    markers: bool,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<Orientation>,
    error: Option<String>,
}

/// The Window page's line of help under the wheel's keys `keys` (IX-11, IX-23).
fn wheel_help(keys: WheelKeys) -> String {
    format!(
        "wheel: lanes, time down: time · sideways: the other · {}: time · {}: 5× as far · {}+wheel: zoom · click: cursor · \
         drag: select · Ctrl+drag: scrub · group head: fold",
        keys.along().name(),
        keys.fast().name(),
        keys.zoom().name()
    )
}

impl WindowPage {
    fn new(variant: Variant) -> Self {
        let runs = (|| {
            let frames = frame2_run(SEEDS.0).map_err(|e| e.to_string())?;
            let phase = frame4_phase_run(SEEDS.1).map_err(|e| e.to_string())?;
            let track = SeriesTrack::open(phase.chain(), phase.track()).map_err(|e| e.to_string())?;
            Ok((frames, phase, track))
        })();
        let view = runs.as_ref().ok().and_then(|(frames, ..)| {
            let clock = frames.clock().clone();
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), WINDOW.0, WINDOW.1).ok()?;
            let mut v = ViewState::new(clock, w).ok()?;
            v.set_cursor(Some(CURSOR));
            v.select(Selection::range_only(TickSpan::new(SELECTION.0, SELECTION.1)?));
            if variant == Variant::Following {
                v.transport_mut().set_follow_place(FOLLOW_PLACE).ok()?;
                v.follow_to(CURSOR).ok()?;
            }
            Some(v)
        });
        let mut layout = LayoutOwned::new("v01");
        layout.set_collapsed(&eventfull_view::GroupKeyOwned::Path { segments: vec!["can0".to_owned(), "can1".to_owned()] }, true);
        Self {
            runs,
            view,
            layout,
            scroll: if variant == Variant::Scrolled { SCROLLED_PX } else { 0.0 },
            narrow_ruler: NarrowRuler::AsSet,
            open_width_menu: variant == Variant::WidthMenu,
            play: (variant == Variant::Following).then(|| Arc::new(SlowClock::default()) as Arc<dyn PlayClock>),
            markers: variant != Variant::NoMarkers,
            global: None,
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, theme: &Theme) {
        let help = wheel_help(input_map(ui.ctx()).wheel);
        ui.label(RichText::new(help).font(theme.ui_font()).color(theme.colors.ink2));
        let a = &mut self.layout.arrangement;
        ui.horizontal_wrapped(|ui| {
            ui.label("Overview, time down:");
            ui.radio_value(&mut a.overview, OverviewPlace::Side, "right edge");
            ui.radio_value(&mut a.overview, OverviewPlace::Top, "top");
            ui.separator();
            ui.label("Marker column:");
            ui.radio_value(&mut a.markers, MarkerColumn::ByWidth, "by width");
            ui.radio_value(&mut a.markers, MarkerColumn::Names, "names");
            ui.radio_value(&mut a.markers, MarkerColumn::Numbers, "numbers");
            ui.separator();
            ui.label("Narrow ruler:");
            ui.radio_value(&mut self.narrow_ruler, NarrowRuler::AsSet, "as set");
            ui.radio_value(&mut self.narrow_ruler, NarrowRuler::CompactUnder900, "compact under 900");
            if let (Some(_), Some(view)) = (&self.play, self.view.as_mut()) {
                ui.separator();
                let playing = view.transport().playing().is_some();
                let label = if playing { "Pause" } else { "Play" };
                if ui.button(label).on_hover_text(format!("Play the cursor at {PLAY_RATE} times real time")).clicked() {
                    view.transport_mut().play_pause();
                }
            }
        });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(theme.colors.error));
        }
    }

    /// The window in the rest of the page.
    fn window(&mut self, ui: &mut Ui, g: &Globals) -> Result<(), String> {
        let theme = &g.theme;
        let (Ok((frames, phase, track)), Some(view)) = (&self.runs, self.view.as_mut()) else {
            return Ok(());
        };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let o = self.layout.arrangement.orientation;
        let infos: Vec<TrackInfo> = TRACKS
            .iter()
            .map(|(id, path, ..)| TrackInfo::new(TrackId(*id), path.split('.').map(str::to_owned).collect(), ClockKey(0)))
            .collect();
        let lanes = build(&infos, &self.layout, ClockKey(0), |_, _| false);
        let sizes = window::sizes(theme, o);
        let lane = |t: LaneTrack, _: Option<u16>| {
            let (k, _, px) = kind(t.track).unwrap_or((Kind::Can(false), "", [32.0, 110.0]));
            let across = if o == Orientation::Horizontal { px[0] } else { px[1] };
            LaneSize {
                across,
                tall_head: matches!(k, Kind::Phase(_)),
                grows: false,
                default_across: across,
            }
        };
        let a = arrange::arrange(&Input {
            motion: None,
            settings: self.layout.arrangement,
            ruler_style: self.layout.ruler_style,
            narrow_ruler: self.narrow_ruler,
            size: [rect.width(), rect.height()],
            sizes: &sizes,
            lanes: &lanes,
            lane: &lane,
            scroll: self.scroll,
            markers: self.markers,
            // no view lanes among these lanes
            view: &|_, _| LaneSize { across: 0.0, tall_head: false, grows: false, default_across: 0.0 },
            hidden: HiddenRoom::default(),
        });
        self.scroll = a.scroll.offset;
        let Some(vp) = Viewport::new(f64::from(a.along_len())) else {
            return Ok(());
        };
        let axis = TimeAxis::new(view.clock(), view.window(), vp, NO_SPANS, IdleMode::Folded).map_err(|e| e.to_string())?;
        let all = [
            Marker { tick: Tick(14_385_200_000), number: 1, name: "ramp start" },
            Marker { tick: CURSOR, number: 2, name: "CRC burst" },
        ];
        let markers = if self.markers { &all[..] } else { &[] };
        let input = WindowInput {
            arrangement: &a,
            axis: &axis,
            title: "bench-17.wwt",
            clock_name: "host · 1 ns",
            markers,
            data: NO_SPANS,
            idle: NO_SPANS,
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            fits: TickSpan::new(Tick(0), Tick(RUN.0)),
            readout: &[],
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
        let mut content = Samples {
            theme,
            g,
            frames,
            phase: (phase, track),
            series: BTreeMap::new(),
            cursor: view.cursor(),
        };
        if let Some(clock) = &self.play {
            view.advance(clock, TickSpan::new(Tick(0), Tick(RUN.0))).map_err(|e| e.to_string())?;
            if view.transport().playing().is_some() {
                ui.ctx().request_repaint();
            }
        }
        if std::mem::take(&mut self.open_width_menu) {
            window::open_width_menu(ui);
        }
        let r = window::show(ui, rect.min, theme, view, &input, &mut content, &mut self.scroll).map_err(|e| e.to_string())?;
        if let Some(o) = r.orientation {
            self.layout.arrangement.orientation = o;
        }
        if let Some(s) = r.ruler_style {
            self.layout.ruler_style = s;
        }
        if let Some(key) = r.toggled {
            let folded = self.layout.is_collapsed(&key);
            self.layout.set_collapsed(&key, !folded);
        }
        Ok(())
    }
}

impl Page for WindowPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.controls(ui, &g.theme);
        if let Err(e) = &self.runs {
            ui.label(format!("No sample data: {e}"));
            return;
        }
        self.error = self.window(ui, g).err();
    }
}

/// The sample runs as lanes; series lanes kept from their body for their head's value axis.
struct Samples<'a> {
    theme: &'a Theme,
    g: &'a Globals,
    frames: &'a EventsRun,
    phase: (&'a SeriesRun, &'a SeriesTrack),
    series: BTreeMap<u64, SeriesLane>,
    cursor: Option<Tick>,
}

impl LaneContent for Samples<'_> {
    fn head(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation) {
        let SlotKind::Track(t) = slot.kind else { return };
        let Some((k, path, _)) = kind(t.track) else { return };
        let name = path.rsplit('.').next().unwrap_or(path);
        let icon = if matches!(k, Kind::Can(_)) {
            HeadIcon::Events
        } else {
            HeadIcon::Series
        };
        let head = LaneHead {
            depth: slot.depth,
            scaled: self.series.contains_key(&t.track.0),
            ..LaneHead::new(icon, name)
        };
        head::paint(painter, self.theme, &head, (rect, o));
        if let Some(lane) = self.series.get(&t.track.0) {
            series::paint_value_axis(painter, rect, o, self.theme, lane);
        }
    }

    fn body(&mut self, painter: &Painter, slot: &Slot, rect: Rect, o: Orientation, axis: &TimeAxis) {
        let SlotKind::Track(t) = slot.kind else { return };
        let Some((k, ..)) = kind(t.track) else { return };
        let across_px = f64::from(if o == Orientation::Horizontal {
            rect.height()
        } else {
            rect.width()
        });
        match k {
            Kind::Can(labels) => self.can_lane(painter, (rect, o, axis, across_px), labels),
            Kind::Phase(channels) => {
                let (run, track) = self.phase;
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
                    unit: "A".into(),
                    names: &[],
                    value: &ValueAxisState::default(),
                    cursor: self.cursor,
                    hover: None,
                    wrap: None,
                };
                if let Ok(lane) = eventfull_view::series::layout(run.chain(), track, &input) {
                    self.g.paint_lane(painter, rect, o, Body::Series(&lane));
                    self.series.insert(t.track.0, lane);
                }
            }
        }
    }
}

impl Samples<'_> {
    fn can_lane(&self, painter: &Painter, (rect, o, axis, across_px): (Rect, Orientation, &TimeAxis, f64), labels: bool) {
        let Ok(reads) = self.frames.reads() else { return };
        let look = |ordinal: u64, _: u32, out: &mut eventfull_view::Texts| {
            // an item whose payload does not read has no label
            write_labels_of(&reads, ordinal, |t| out.list_fmt(t)).unwrap_or(());
        };
        let width = events::label_width(painter, self.theme);
        let input = EventLaneInput {
            axis,
            clock: self.frames.clock(),
            map: None,
            orientation: o,
            across_px,
            flags: can(),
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
        if let Ok(lane) = eventfull_view::events::layout(&reads, &input) {
            self.g.paint_lane(painter, rect, o, Body::Events(&lane));
        }
    }
}
