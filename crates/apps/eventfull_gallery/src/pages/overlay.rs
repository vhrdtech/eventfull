//! The debug overlay pages (TL-68), a page per panel: frame 2's event lane at three zooms and frame 4's phase currents
//! zoomed out and in, each with the overlay over it: chunk and piece lines, the levels that answered, the stretches, and the lane's facts
//! with its time measured around the layout. The page's switches: the overlay, its style (facts, layout, memory:
//! TL-76) and each of its parts. In the layout and memory styles the bands lie under each lane on its time axis, and
//! hovering a box gives its numbers. The panel keeps its reads, so its first frame reads cold and the next warm.

use std::sync::OnceLock;
use std::time::Instant;

use egui::{RichText, Ui, UiBuilder};
use eventfull_datagen::series::FRAME4_SPAN;
use eventfull_samples::EventsRun;
use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, frame2_zooms};
use eventfull_samples::series::{SeriesRun, frame4_phase_run};
use eventfull_store::JoinedReads;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::{cut, events, overlay, series};
use eventfull_view::events::{CategoryBits, CountScale, EventLaneInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::overlay::{LaneCost, LaneOverlay, OverlaySettings, OverlayStyle};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::series::{Channels, SeriesLaneInput, SeriesTrack};
use eventfull_view::{LayoutOwned, ViewState, Window, WindowError};
use exact_units::Micros;

use super::panel::{Band, Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll, secs};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};
use eventfull_timeline::surface::Body;

/// Why the overlay's parts are greyed out, and what turns them on.
const OVERLAY_OFF: &str = "The overlay is off: tick overlay first";

/// The group and element every debug overlay page is listed under.
const GROUP: &str = "Elements";
const ELEMENT: &str = "Debug overlay";

inventory::submit! {
    PageEntry {
        name: "Overlay on single frames",
        group: GROUP,
        element: ELEMENT,
        order: 500,
        story: Story {
            problem: "A lane draws fine but a frame takes 12 ms instead of 1. Was it a cold read from disk, a chunk that \
                      decompressed slowly, or a level of the summary pyramid that did not answer? From the picture alone \
                      you cannot tell.",
            setup: "Frame 2's event lane zoomed in on single frames, with the debug overlay on: chunk and piece lines, \
                    the levels that answered, the stretches, and the lane's facts with its layout time.",
            try_it: "Read the facts line: the first frame read cold, the next warm. Switch the style to layout and hover \
                     a box in the bands under the lane for its numbers.",
            solution: "The lane's reads report what they touched (chunks, pieces, levels, bytes, parse time), and the \
                       overlay draws it on the lane's own time axis. What a frame cost shows where it was spent.",
        },
        make: || Box::new(OverlayPage::new("events z5")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Overlay where frames merge",
        group: GROUP,
        element: ELEMENT,
        order: 501,
        story: Story {
            problem: "At 100 ms the lane starts merging frames into groups. Did the groups come from a summary level, or \
                      from reading every item of the chunks in view?",
            setup: "Frame 2's event lane at 100 ms, the overlay on.",
            try_it: "Tick levels alone to see which level answered each cell. Pan with a drag: chunks that come into view \
                     read cold, the rest stay warm.",
            solution: "The overlay marks the answering level per cell, so the choice between items and summaries is \
                       visible as you zoom.",
        },
        make: || Box::new(OverlayPage::new("events z3")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Overlay on the whole run",
        group: GROUP,
        element: ELEMENT,
        order: 502,
        story: Story {
            problem: "Zoomed out to two minutes, a lane must not read every chunk of the run. You want proof that it reads \
                      a bounded amount, and from where.",
            setup: "Frame 2's event lane over the whole run, the overlay on.",
            try_it: "Switch the style to memory: the bands show the bytes held in memory along the lane and each chunk's \
                     state. Read the bytes read in the facts line.",
            solution: "Zoomed out, the lane answers from summaries, and the overlay shows that only a few blocks were \
                       read. The memory style shows what the cache holds.",
        },
        make: || Box::new(OverlayPage::new("events z1")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Overlay on series samples",
        group: GROUP,
        element: ELEMENT,
        order: 503,
        story: Story {
            problem: "A series lane zoomed in reads raw samples; you want to know which chunk they came from and what \
                      the read cost.",
            setup: "Frame 4's phase currents zoomed in on 3 ms, the overlay on.",
            try_it: "Turn boundaries off and on to see the chunk lines over the samples. Tick timings off to drop the \
                     time readout.",
            solution: "Series reads report the same facts as event reads, so one overlay serves both lanes.",
        },
        make: || Box::new(OverlayPage::new("series in")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Overlay on series summaries",
        group: GROUP,
        element: ELEMENT,
        order: 504,
        story: Story {
            problem: "The envelope of 20 s of phase current is drawn from summary nodes. Which level answered, and is \
                      the pyramid deep enough for this zoom?",
            setup: "Frame 4's phase currents zoomed out to the whole run, the overlay on.",
            try_it: "Switch the style to layout: the pyramid band has a lane per summary level, the level that answered \
                     drawn wider. Hover a block for its numbers.",
            solution: "The overlay draws the summary pyramid under the lane on its time axis, so the level chosen for \
                       each zoom is visible.",
        },
        make: || Box::new(OverlayPage::new("series out")),
    }
}

/// The seeds of frame 2's run and frame 4's phase currents.
const SEED2: u64 = 2;
const SEED4: u64 = 4;
/// Chunk box starts a panel's status names.
const BOX_STARTS_SHOWN: usize = 8;
/// The lanes' thickness, the readout strip under a lane with time across included, the overlay's bands not.
const LANE_H_PT: f32 = 110.0;
const LANE_V_PT: f32 = 240.0;

fn can() -> &'static FlagTable {
    static T: OnceLock<FlagTable> = OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
            .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
            .expect("bits under 32")
    })
}

/// The sample runs, written once per process.
struct Samples {
    frame2: EventsRun,
    phase: (SeriesRun, SeriesTrack),
}

fn samples() -> &'static Result<Samples, String> {
    static SAMPLES: OnceLock<Result<Samples, String>> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let frame2 = frame2_run(SEED2).map_err(|e| format!("frame 2's run: {e}"))?;
        let run = frame4_phase_run(SEED4).map_err(|e| format!("frame 4's phase run: {e}"))?;
        let track = SeriesTrack::open(run.chain(), run.track()).map_err(|e| format!("frame 4's phase track: {e}"))?;
        Ok(Samples { frame2, phase: (run, track) })
    })
}

/// Which lane a panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Data {
    Events,
    Series,
}

/// One panel: its view, its reads kept across frames, and its last overlay.
struct Panel {
    /// The status line's name: "events z1", "series out".
    name: String,
    caption: String,
    data: Data,
    view: Result<ViewState, WindowError>,
    reads: Option<JoinedReads<'static>>,
    /// The last frame's overlay or why there was none; none when not laid out.
    overlay: Option<Result<LaneOverlay, String>>,
}

impl Panel {
    fn new(name: &str, caption: String, (data, start_s, span_s): (Data, f64, f64), s: &'static Samples) -> Self {
        let clock = match data {
            Data::Events => s.frame2.clock(),
            Data::Series => s.phase.0.clock(),
        };
        let view = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))
            .and_then(|w| ViewState::new(clock.clone(), w));
        let reads = match data {
            Data::Events => s.frame2.reads().ok(),
            Data::Series => None,
        };
        Self { name: name.to_owned(), caption, data, view, reads, overlay: None }
    }

    /// "events z1 · 0 s + 120 s · 9 lines · 30 bands · 4 facts": the window and what the overlay laid out; in the
    /// layout and memory styles the chunk boxes' first starts, points along the lane.
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => {
                let w = v.window();
                let base = w.offset_of(v.clock(), Tick(0)).unwrap_or_default();
                format!("{} s + {} s", secs((w.start() - base).get()), secs(w.span().get()))
            }
            Err(e) => format!("no view: {e}"),
        };
        let o = match &self.overlay {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(o)) if o.texts.is_empty() => "overlay off".to_owned(),
            Some(Ok(o)) if !o.lane.is_empty() => {
                let boxes = o.lane.chunks.as_ref().map_or(&[][..], |c| c.boxes.as_slice());
                let starts: Vec<String> = boxes.iter().take(BOX_STARTS_SHOWN).map(|b| format!("{}", b.along0)).collect();
                format!(
                    "{} chunk boxes at {} · {} levels · {} facts",
                    boxes.len(),
                    starts.join(" "),
                    o.lane.pyramid.len(),
                    o.texts.len()
                )
            }
            Some(Ok(o)) => format!("{} lines · {} bands · {} facts", o.lines.len(), o.bands.len(), o.texts.len()),
        };
        format!("{} · {window} · {o}", self.name)
    }
}

struct OverlayPage {
    panels: Result<Vec<Panel>, String>,
    /// The view's saved layout: the overlay is its setting, as an app keeps it.
    layout: LayoutOwned,
    /// The rulers' style, set by the switch in any ruler's head.
    ruler_style: RulerStyle,
    /// The rulers' thickness across as last laid out, points.
    ruler_px: f32,
    /// The ruler heads' length along the axis, grown to their texts.
    head: HeadFit<(RulerStyle, Orientation)>,
    error: Option<WindowError>,
}

impl OverlayPage {
    /// The page of the panel named `name`: "events z1", "events z3", "events z5", "series out" or "series in".
    fn new(name: &str) -> Self {
        let panels = samples().as_ref().map_err(Clone::clone).map(|s| {
            let z = frame2_zooms(SEED2);
            let mut out: Vec<Panel> = [0usize, 2, 4]
                .into_iter()
                .filter_map(|k| z.get(k).map(|z| (k, z)))
                .map(|(k, z)| {
                    let name = format!("events z{}", k + 1);
                    Panel::new(
                        &name,
                        format!("Event lane, zoom {} · {}", k + 1, z.what),
                        (Data::Events, z.start.get(), z.span.get()),
                        s,
                    )
                })
                .collect();
            out.push(Panel::new(
                "series out",
                "Series lane zoomed out · summary nodes".to_owned(),
                (Data::Series, 0.0, FRAME4_SPAN.get()),
                s,
            ));
            out.push(Panel::new(
                "series in",
                "Series lane zoomed in · samples".to_owned(),
                (Data::Series, 14.45, 0.003),
                s,
            ));
            out.retain(|p| p.name == name);
            out
        });
        Self {
            panels,
            layout: LayoutOwned {
                overlay: OverlaySettings { on: true, ..OverlaySettings::default() },
                ..LayoutOwned::new("overlay")
            },
            ruler_style: RulerStyle::Compact,
            ruler_px: 0.0,
            head: HeadFit::new(),
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("Drag: pan · Ctrl+wheel: zoom about the pointer")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        let s = &mut self.layout.overlay;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut s.on, "overlay").on_hover_text("The debug overlay over every lane");
            ui.separator();
            ui.add_enabled_ui(s.on, |ui| {
                for st in OverlayStyle::ALL {
                    ui.selectable_value(&mut s.style, st, st.name())
                        .on_hover_text(match st {
                            OverlayStyle::Layout => "Chunk, piece and pyramid bands under each lane",
                            OverlayStyle::Memory => "Bytes held in memory along each lane, with the chunk band",
                            _ => "Lines and strips over each lane, facts in the readout",
                        })
                        .on_disabled_hover_text(OVERLAY_OFF);
                }
            });
            ui.separator();
            ui.add_enabled_ui(s.on, |ui| {
                ui.checkbox(&mut s.boundaries, "boundaries")
                    .on_hover_text("Chunk and piece lines, each chunk's items, bytes, ratio, codec")
                    .on_disabled_hover_text(OVERLAY_OFF);
                ui.checkbox(&mut s.levels, "levels")
                    .on_hover_text("The level that answered each cell or column, and the grid")
                    .on_disabled_hover_text(OVERLAY_OFF);
                ui.checkbox(&mut s.timings, "timings")
                    .on_hover_text("The lane's layout time, parses and bytes read, cold or warm")
                    .on_disabled_hover_text(OVERLAY_OFF);
                ui.checkbox(&mut s.damage, "damage")
                    .on_hover_text("Unread, lost and damaged stretches")
                    .on_disabled_hover_text(OVERLAY_OFF);
                ui.separator();
                ui.checkbox(&mut s.chunks, "chunks")
                    .on_hover_text("The chunk band: bytes and state of each chunk")
                    .on_disabled_hover_text(OVERLAY_OFF);
                ui.checkbox(&mut s.pieces, "pieces")
                    .on_hover_text("The pieces the chunks lie in")
                    .on_disabled_hover_text(OVERLAY_OFF);
                ui.checkbox(&mut s.pyramid, "pyramid")
                    .on_hover_text("A lane per summary level: blocks held, read this frame")
                    .on_disabled_hover_text(OVERLAY_OFF);
                ui.checkbox(&mut s.memory, "memory total")
                    .on_hover_text("The running total of bytes held in memory")
                    .on_disabled_hover_text(OVERLAY_OFF);
            });
        });
        ui.label(RichText::new(self.readout()).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    /// "debug overlay · on · style facts · boundaries on · levels on · timings on · damage on · chunks on · pieces on ·
    /// pyramid on · memory on · ruler C 36 pt".
    fn readout(&self) -> String {
        let s = self.layout.overlay;
        let on = |b: bool| if b { "on" } else { "off" };
        format!(
            "debug overlay · {} · style {} · boundaries {} · levels {} · timings {} · damage {} · chunks {} · pieces {} · pyramid {} · memory {} · ruler {} {:.0} pt",
            on(s.on),
            s.style.name(),
            on(s.boundaries),
            on(s.levels),
            on(s.timings),
            on(s.damage),
            on(s.chunks),
            on(s.pieces),
            on(s.pyramid),
            on(s.memory),
            self.ruler_style.letter(),
            self.ruler_px,
        )
    }

    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let lane_px = match g.orientation {
            Orientation::Horizontal => LANE_H_PT,
            Orientation::Vertical => LANE_V_PT,
        } + overlay::lane_bands_px(&g.theme, self.layout.overlay);
        let look = (self.ruler_style, g.orientation);
        let head = self.head.len(look, head_limits(g.orientation));
        let mut bands = Bands::new(ui.available_size(), &g.theme, g.orientation, (lane_px, head), self.ruler_style);
        if g.orientation == Orientation::Vertical {
            // room past the bodies' end for the overlay's readout strip
            bands.body_len -= overlay::readout_px(&g.theme);
        }
        let settings = self.layout.overlay;
        let mut style = self.ruler_style;
        self.ruler_px = bands.thick;
        let Ok(panels) = self.panels.as_mut() else { return };
        let Ok(samples) = samples().as_ref() else { return };
        let mut error = None;
        let n = panels.len();
        scroll(ui, g.orientation, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.overlay = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("overlay-panel", k)).max_rect(ui.max_rect()));
            if let Err(e) = show_panel(&child, g, slot.origin, (&bands, &mut style), panel, samples, settings) {
                error = Some(e);
            }
            caption_ui(ui, slot.caption, &g.theme, &panel.caption, &panel.status(), g.orientation);
        });
        self.head.settle(ui, look, bands.need.get(), head_limits(g.orientation));
        self.ruler_style = style;
        if error.is_some() {
            self.error = error;
        }
    }
}

/// Lays out and paints `panel` from `origin`: its ruler, its lane, and the overlay over it.
fn show_panel(
    ui: &Ui,
    g: &Globals,
    origin: egui::Pos2,
    (bands, style): (&Bands, &mut RulerStyle),
    panel: &mut Panel,
    samples: &Samples,
    settings: OverlaySettings,
) -> Result<(), WindowError> {
    let Ok(view) = panel.view.as_mut() else {
        return Ok(());
    };
    let name = match panel.data {
        Data::Events => "can0.frames",
        Data::Series => "phase.current",
    };
    let Some(mut band) = ruler_band(ui, g, origin, bands, view, (name, style))? else {
        return Ok(());
    };
    let (vo, theme, painter) = (view_orientation(g.orientation), &g.theme, ui.painter());
    let (lane, strip) = overlay::readout_strip(band.body, vo, theme);
    let (lane, under) = overlay::split_lane(lane, vo, theme, settings);
    let (head, head_under) = overlay::split_lane(band.head, vo, theme, settings);
    band.body = lane;
    band.head = head;
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => lane.height(),
        eventfull_view::Orientation::Vertical => lane.width(),
    });
    let ov = match (panel.data, panel.reads.as_ref()) {
        (Data::Events, Some(reads)) => events_lane(ui, g, &band, reads, (vo, across_px), settings),
        (Data::Events, None) => Err("no reads".to_owned()),
        (Data::Series, _) => series_lane(painter, g, &band, &samples.phase, (vo, across_px), settings),
    };
    if let Ok(o) = &ov {
        overlay::paint(painter, band.body, vo, theme, o);
        overlay::paint_lane(painter, under, vo, theme, settings, &o.lane);
        overlay::paint_lane_head(painter, head_under, vo, theme, settings, &o.lane);
        overlay::paint_readout(painter, strip, theme, o);
        hover_readout(ui, (band.body, strip), vo, o, panel.name.as_str());
        if !o.lane.is_empty() {
            let r = ui.interact(under, ui.scope_id().with(("overlay-under", panel.name.as_str())), egui::Sense::hover());
            if let Some(p) = r.hover_pos() {
                let texts = overlay::lane_hover(under, vo, theme, settings, &o.lane, p);
                if !texts.is_empty() {
                    r.on_hover_text(texts.join("\n"));
                }
            }
        }
    }
    panel.overlay = Some(ov);
    Ok(())
}

/// The hover readouts: over the lane, the labels of the overlay's bands and the chunk under the pointer; over the
/// readout strip, every fact line.
fn hover_readout(ui: &Ui, (lane, strip): (egui::Rect, egui::Rect), vo: eventfull_view::Orientation, o: &LaneOverlay, name: &str) {
    let lane_r = ui.interact(lane, ui.scope_id().with(("overlay-lane", name)), egui::Sense::hover());
    if let Some(p) = lane_r.hover_pos() {
        let along = f64::from(match vo {
            eventfull_view::Orientation::Horizontal => p.x - lane.left(),
            eventfull_view::Orientation::Vertical => p.y - lane.top(),
        });
        let texts = eventfull_view::overlay::hover(o, along);
        if !texts.is_empty() {
            lane_r.on_hover_text(texts.join("\n"));
        }
    }
    if !o.texts.is_empty() {
        ui.interact(strip, ui.scope_id().with(("overlay-strip", name)), egui::Sense::hover())
            .on_hover_text(o.texts.join("\n"));
    }
}

/// The time since `t0`.
fn since(t0: Instant) -> Micros<u64> {
    Micros::new(u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX))
}

/// The event lane of `reads` over `band`, painted with its cut texts' tooltips, and its overlay.
fn events_lane(
    ui: &Ui,
    g: &Globals,
    band: &Band,
    reads: &JoinedReads<'_>,
    (vo, across_px): (eventfull_view::Orientation, f64),
    settings: OverlaySettings,
) -> Result<LaneOverlay, String> {
    let theme = &g.theme;
    let painter = ui.painter();
    let width = events::label_width(painter, theme);
    let none = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let input = EventLaneInput {
        axis: &band.axis,
        clock: &band.clock,
        map: None,
        orientation: vo,
        across_px,
        flags: can(),
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &width,
        line_px: events::line_px(theme),
        look: &none,
        shown_at: None,
        explain: settings.on,
        rows: None,
    };
    let (before, t0) = (reads.own().counters(), Instant::now());
    let lane = eventfull_view::events::layout(reads, &input).map_err(|e| e.to_string())?;
    let cost = LaneCost {
        layout_time: Some(since(t0)),
        reads: Some(reads.own().counters().since(&before)),
        stamp: None,
    };
    cut::show(ui, &g.paint_lane(painter, band.body, vo, Body::Events(&lane)));
    Ok(eventfull_view::overlay::events(reads.own(), &lane, (&band.axis, &band.clock), settings, cost))
}

/// The series lane of `track` over `band`, painted, and its overlay.
fn series_lane(
    painter: &egui::Painter,
    g: &Globals,
    band: &Band,
    (run, track): &(SeriesRun, SeriesTrack),
    (vo, across_px): (eventfull_view::Orientation, f64),
    settings: OverlaySettings,
) -> Result<LaneOverlay, String> {
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &band.axis,
        clock: &band.clock,
        map: None,
        orientation: vo,
        across_px,
        channels: Channels::Overlay,
        unit: "A".into(),
        names: &[],
        value: &Default::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    let stamp = run.chain().series_reads(track.track()).map_err(|e| e.to_string())?.stamp();
    let t0 = Instant::now();
    let lane = eventfull_view::series::layout(run.chain(), track, &input).map_err(|e| e.to_string())?;
    let cost = LaneCost { layout_time: Some(since(t0)), reads: None, stamp: Some(stamp) };
    series::paint_value_axis(painter, band.head, vo, &g.theme, &lane);
    g.paint_lane(painter, band.body, vo, Body::Series(&lane));
    eventfull_view::overlay::series(run.chain(), track, &lane, (&band.axis, &band.clock), settings, cost).map_err(|e| e.to_string())
}

impl Page for OverlayPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, g);
        if let Err(e) = &self.panels {
            ui.label(format!("No sample data: {e}"));
            return;
        }
        self.panels(ui, g);
    }
}
