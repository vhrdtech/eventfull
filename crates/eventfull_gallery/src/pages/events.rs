//! The event lane pages (E3, frame 2): frame 2's seeded CAN run at each of its five zooms, and the group glyph board,
//! a page each, a compact ruler over an event lane read from a real store run. The page's switches: the group glyph
//! (OQ1), labels, and the lane's thickness. The panel pans and zooms alone.

use std::sync::OnceLock;

use egui::{RichText, Ui, UiBuilder};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{
    BOARD_SPAN, CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, frame2_zooms, glyph_board, run,
    write_labels_of,
};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{cut, events};
use eventfull_view::events::{CategoryBits, CountScale, EventLane, EventLaneInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{ViewState, Window, WindowError};

use super::panel::{Band, Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll, secs};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};
use eventfull_timeline::surface::Body;

/// The group and element every event lane page is listed under.
const GROUP: &str = "Elements";
const ELEMENT: &str = "Event lane";

inventory::submit! {
    PageEntry {
        name: "Single frames with full labels",
        group: GROUP,
        element: ELEMENT,
        order: 200,
        story: Story {
            problem: "A CAN bus carries thousands of frames a second. Zoomed in on 1.4 ms around an error frame, you want \
                      each frame as a box you can read: its id, its data, and whether it is the error.",
            setup: "A compact ruler over an event lane of frame 2's seeded CAN run, read from a real store run, zoomed to \
                    1.4 ms around the error.",
            try_it: "Read the labels inside each frame; the error has its own colour and label. Drag the lane to pan, or \
                     turn labels off to see the bare boxes.",
            solution: "The event lane reads the items in the window from the store and lays out one box per item with a \
                       label cut to fit the box. The texts come from the item's decoder.",
        },
        make: || Box::new(EventsPage::new(Show::Zoom(5))),
    }
}

inventory::submit! {
    PageEntry {
        name: "Single frames with short labels",
        group: GROUP,
        element: ELEMENT,
        order: 201,
        story: Story {
            problem: "Zoom out a little and the boxes get narrower than their text. Labels that overflow overlap their \
                      neighbours, and the lane turns into unreadable smudge.",
            setup: "The same run at 6 ms: frames are still single boxes, but too narrow for their full labels.",
            try_it: "Read the shortened labels: the id alone, or CRC for the error. Zoom in with Ctrl and the wheel until \
                     the full ones come back.",
            solution: "Each label has several lengths, longest first, and the lane picks the longest that fits the box. \
                       No label draws past its item.",
        },
        make: || Box::new(EventsPage::new(Show::Zoom(4))),
    }
}

inventory::submit! {
    PageEntry {
        name: "Frames merging into groups",
        group: GROUP,
        element: ELEMENT,
        order: 202,
        story: Story {
            problem: "At 100 ms across, frames are 3 to 4 px wide and some gaps are under 3 px. Drawn one by one, they \
                      blur into a grey bar where you cannot tell one frame from ten.",
            setup: "The same run at 100 ms: the transition between single frames and groups.",
            try_it: "Look for frames standing alone and frames merged into a group. Zoom in slowly with Ctrl and the wheel \
                     and watch groups split into frames as the gaps grow past 3 px.",
            solution: "The lane merges neighbours whose gap is under a few pixels into one group with its count. What is \
                       drawn depends on pixels, not on how many items the window holds.",
        },
        make: || Box::new(EventsPage::new(Show::Zoom(3))),
    }
}

inventory::submit! {
    PageEntry {
        name: "Bursts as groups",
        group: GROUP,
        element: ELEMENT,
        order: 203,
        story: Story {
            problem: "Over 2 s the bus shows bursts of 5 to 12 frames, and one burst holds an error frame. In a grey blob \
                      that error is invisible.",
            setup: "The same run at 2 s: each burst is a group.",
            try_it: "Find the group with the error: a red mark stays on it. Switch the Group glyph between A, B and C to \
                     compare how groups draw.",
            solution: "A group carries the flags of its items ORed together, so an error or a warning inside it shows on \
                       the group itself. The glyph shows the count.",
        },
        make: || Box::new(EventsPage::new(Show::Zoom(2))),
    }
}

inventory::submit! {
    PageEntry {
        name: "The whole run",
        group: GROUP,
        element: ELEMENT,
        order: 204,
        story: Story {
            problem: "A two-minute capture holds two busy stretches and sparse heartbeats between them. You want the \
                      overall shape at a glance, without the lane reading every frame of the run each frame.",
            setup: "The same run zoomed out to the whole 120 s.",
            try_it: "See the two busy stretches as groups and the idle heartbeats as single marks. Set Full height at to \
                     10^4, 10^6 or 10^9: the count a group draws at full height.",
            solution: "The lane reads from the store's segments and summaries, a bounded amount of data however long the \
                       track. The status line counts the segments read.",
        },
        make: || Box::new(EventsPage::new(Show::Zoom(1))),
    }
}

inventory::submit! {
    PageEntry {
        name: "Group glyph board",
        group: GROUP,
        element: ELEMENT,
        order: 205,
        story: Story {
            problem: "A group may stand for 10 frames or 10 000, and it may hide a warning or two errors. One glyph has to \
                      show the count and the flags in a few pixels.",
            setup: "The glyph board: a frame alone, groups of growing size, a group with a warning, two errors beside the \
                    big group that merge with each other, and an error alone.",
            try_it: "Switch the Group glyph between A (density histogram), B (block shaded by log count) and C (hatched \
                     block), and Full height at between its three counts.",
            solution: "The three glyphs share one layout and differ only in drawing. The count scale maps a group's count \
                       to its height on a log scale.",
        },
        make: || Box::new(EventsPage::new(Show::Board)),
    }
}

/// The seed of frame 2's run.
const SEED: u64 = 2;
/// The CAN samples' flag bits by name.
pub(super) fn can() -> &'static FlagTable {
    static T: std::sync::OnceLock<FlagTable> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
            .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
            .expect("bits under 32")
    })
}

/// The lane's thickness across the axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Thickness {
    Thin,
    /// Frame 2's 40 points, a 110 point column in vertical (the design's pick).
    #[default]
    Normal,
    Thick,
}

impl Thickness {
    const ALL: [Self; 3] = [Self::Thin, Self::Normal, Self::Thick];

    /// Points across a horizontal lane and a vertical column.
    fn px(self, o: Orientation) -> f32 {
        match (self, o) {
            (Self::Thin, Orientation::Horizontal) => 22.0,
            (Self::Normal, Orientation::Horizontal) => 40.0,
            (Self::Thick, Orientation::Horizontal) => 64.0,
            (Self::Thin, Orientation::Vertical) => 60.0,
            (Self::Normal, Orientation::Vertical) => 110.0,
            (Self::Thick, Orientation::Vertical) => 180.0,
        }
    }
}

fn glyph_letter(g: GroupGlyph) -> &'static str {
    match g {
        GroupGlyph::Histogram | GroupGlyph::Unknown(_) => "A",
        GroupGlyph::Block => "B",
        GroupGlyph::Hatched => "C",
    }
}

/// The count scales (S31), by the count drawn at full height.
const SCALES: [(CountScale, &str); 3] = [(CountScale::To10k, "10^4"), (CountScale::To1M, "10^6"), (CountScale::To1G, "10^9")];

const GLYPHS: [(GroupGlyph, &str); 3] = [
    (GroupGlyph::Histogram, "A density histogram"),
    (GroupGlyph::Block, "B block, shade by log count"),
    (GroupGlyph::Hatched, "C hatched block"),
];

/// The two sample runs, written once per process: a store run of frame 2 takes a while to write, and every page of
/// every test gallery reads the same immutable data.
struct Samples {
    frame2: EventsRun,
    board: EventsRun,
}

fn samples() -> &'static Result<Samples, String> {
    static SAMPLES: OnceLock<Result<Samples, String>> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let frame2 = frame2_run(SEED).map_err(|e| format!("frame 2's run: {e}"))?;
        let board = run(&glyph_board()).map_err(|e| format!("the glyph board's run: {e}"))?;
        Ok(Samples { frame2, board })
    })
}

/// Which run a panel reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Data {
    Frame2,
    /// The glyph board.
    Board,
}

/// One panel: a caption, its view, and what it read last.
struct Panel {
    /// The status line's name: "z1" to "z5", "board A" to "board C".
    name: String,
    caption: String,
    data: Data,
    view: Result<ViewState, WindowError>,
    /// The last frame's lane; none when it was not laid out.
    lane: Option<Result<EventLane, String>>,
}

impl Panel {
    fn new(name: String, caption: String, data: Data, start_s: f64, span_s: f64, samples: &Samples) -> Self {
        let clock = match data {
            Data::Frame2 => samples.frame2.clock(),
            Data::Board => samples.board.clock(),
        };
        let view = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))
            .and_then(|w| ViewState::new(clock.clone(), w));
        Self { name, caption, data, view, lane: None }
    }

    /// "z2 · 58.2 s + 2 s · 31 marks · 9 labels · 1 204 segments read", with what stopped it.
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => {
                let w = v.window();
                let base = w.offset_of(v.clock(), Tick(0)).unwrap_or_default();
                format!("{} s + {} s", secs((w.start() - base).get()), secs(w.span().get()))
            }
            Err(e) => format!("no view: {e}"),
        };
        let lane = match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(r)) => {
                let stop = r.truncated_at.map_or_else(String::new, |a| format!(" · stopped at {a:.0} pt"));
                let unread = match r.marks.iter().filter(|m| !m.flags_known).count() {
                    0 => String::new(),
                    n => format!(" · {n} with flags unread"),
                };
                format!(
                    "{} marks{unread} · {} labels · {} segments read{stop}",
                    r.marks.len(),
                    r.labels.len(),
                    r.segments_read
                )
            }
        };
        format!("{} · {window} · {lane}", self.name)
    }
}

struct EventsPage {
    panels: Result<Vec<Panel>, String>,
    glyph: GroupGlyph,
    scale: CountScale,
    labels: bool,
    thickness: Thickness,
    /// The rulers' style, set by the switch in any ruler's head.
    ruler_style: RulerStyle,
    /// The rulers' thickness across as last laid out, points.
    ruler_px: f32,
    /// The ruler heads' length along the axis, grown to their texts.
    head: HeadFit<(RulerStyle, Orientation)>,
    /// The last pan or zoom the view refused, shown until the next succeeds.
    error: Option<WindowError>,
}

/// What a page shows: one of frame 2's zooms, numbered from 1, or the glyph board.
#[derive(Debug, Clone, Copy)]
enum Show {
    Zoom(usize),
    Board,
}

impl EventsPage {
    fn new(show: Show) -> Self {
        let panels = samples().as_ref().map_err(Clone::clone).map(|s| match show {
            Show::Zoom(k) => frame2_zooms(SEED)
                .into_iter()
                .zip(1..)
                .filter(|(_, n)| *n == k)
                .map(|(z, n)| Panel::new(format!("z{n}"), format!("Zoom {n} · {}", z.what), Data::Frame2, z.start.get(), z.span.get(), s))
                .collect(),
            Show::Board => vec![Panel::new(
                "board".to_owned(),
                "Group glyph board".to_owned(),
                Data::Board,
                0.0,
                BOARD_SPAN.get(),
                s,
            )],
        });
        Self {
            panels,
            glyph: GroupGlyph::default(),
            scale: CountScale::default(),
            labels: true,
            thickness: Thickness::default(),
            ruler_style: RulerStyle::Compact,
            ruler_px: 0.0,
            head: HeadFit::new(),
            error: None,
        }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("Drag: pan · Ctrl+wheel: zoom about the pointer · wheel: scroll the panels · each panel moves alone")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Group glyph").on_hover_text("How merged items are drawn (OQ1)");
            for (glyph, text) in GLYPHS {
                ui.selectable_value(&mut self.glyph, glyph, glyph_letter(glyph)).on_hover_text(text);
            }
            ui.separator();
            ui.label("Full height at")
                .on_hover_text("The count a group draws at full height (S31); one item draws lowest");
            for (scale, text) in SCALES {
                ui.selectable_value(&mut self.scale, scale, text);
            }
            ui.separator();
            ui.checkbox(&mut self.labels, "labels");
            ui.separator();
            ui.label("Lane");
            for th in Thickness::ALL {
                ui.selectable_value(&mut self.thickness, th, format!("{} pt", th.px(g.orientation)));
            }
        });
        ui.label(RichText::new(self.readout(g.orientation)).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    /// The page's state in one line: "event lane · glyph A · full at 10^6 · labels on · lane 40 pt · laid out 3 of 8 ·
    /// 2 410 segments read".
    fn readout(&self, o: Orientation) -> String {
        let (laid, read, total) = match &self.panels {
            Ok(p) => {
                let lanes: Vec<&EventLane> = p.iter().filter_map(|x| x.lane.as_ref().and_then(|r| r.as_ref().ok())).collect();
                (lanes.len(), lanes.iter().map(|r| r.segments_read).sum::<usize>(), p.len())
            }
            Err(_) => (0, 0, 0),
        };
        format!(
            "event lane · glyph {} · full at {} · labels {} · lane {} pt · laid out {laid} of {total} · {read} segments read · ruler {} {:.0} pt",
            glyph_letter(self.glyph),
            SCALES.iter().find(|(s, _)| *s == self.scale).map_or("10^6", |(_, t)| t),
            if self.labels { "on" } else { "off" },
            self.thickness.px(o),
            self.ruler_style.letter(),
            self.ruler_px,
        )
    }

    /// The panels in a scroll area; only panels in view are laid out.
    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let look = (self.ruler_style, g.orientation);
        let head = self.head.len(look, head_limits(g.orientation));
        let bands = Bands::new(
            ui.available_size(),
            &g.theme,
            g.orientation,
            (self.thickness.px(g.orientation), head),
            self.ruler_style,
        );
        let (glyph, scale, labels) = (self.glyph, self.scale, self.labels);
        let mut style = self.ruler_style;
        self.ruler_px = bands.thick;
        let Ok(panels) = self.panels.as_mut() else { return };
        let Ok(samples) = samples().as_ref() else { return };
        let mut error = None;
        let n = panels.len();
        scroll(ui, g.orientation, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.lane = None;
                return;
            };
            let run = match panel.data {
                Data::Frame2 => &samples.frame2,
                Data::Board => &samples.board,
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("event-panel", k)).max_rect(ui.max_rect()));
            if let Err(e) = show_panel(&child, g, slot.origin, (&bands, &mut style), panel, run, (glyph, scale, labels)) {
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

/// Lays out and paints `panel` from `origin`: its ruler, then its lane in `glyph` on `scale`; pans and zooms it by the
/// pointer.
fn show_panel(
    ui: &Ui,
    g: &Globals,
    origin: egui::Pos2,
    (bands, style): (&Bands, &mut RulerStyle),
    panel: &mut Panel,
    run: &EventsRun,
    look: (GroupGlyph, CountScale, bool),
) -> Result<(), WindowError> {
    let Ok(view) = panel.view.as_mut() else {
        return Ok(());
    };
    let Some(band) = ruler_band(ui, g, origin, bands, view, ("can0.frames", style))? else {
        return Ok(());
    };
    let (vo, theme, painter) = (view_orientation(g.orientation), &g.theme, ui.painter());
    panel.lane = Some(lane(painter, theme, &band, run, look, vo));
    if let Some(Ok(r)) = &panel.lane {
        cut::show(ui, &g.paint_lane(painter, band.body, vo, Body::Events(r)));
    }
    Ok(())
}

/// The event lane of `run` over `band`, in a glyph, with or without labels.
fn lane(
    painter: &egui::Painter,
    theme: &Theme,
    band: &Band,
    run: &EventsRun,
    (glyph, scale, labels): (GroupGlyph, CountScale, bool),
    vo: eventfull_view::Orientation,
) -> Result<EventLane, String> {
    let body = band.body;
    let reads = run.reads().map_err(|e| e.to_string())?;
    let item_look = |ordinal: u64, _: u32, out: &mut eventfull_view::Texts| {
        // an item whose payload does not read has no label
        write_labels_of(&reads, ordinal, |t| out.list_fmt(t)).unwrap_or(());
    };
    let width = events::label_width(painter, theme);
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => body.height(),
        eventfull_view::Orientation::Vertical => body.width(),
    });
    let input = EventLaneInput {
        axis: &band.axis,
        clock: &band.clock,
        orientation: vo,
        across_px,
        flags: can(),
        glyph,
        scale,
        labels,
        width: &width,
        line_px: events::line_px(theme),
        look: &item_look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    eventfull_view::events::layout(&reads, &input).map_err(|e| e.to_string())
}

impl Page for EventsPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, g);
        if let Err(e) = &self.panels {
            ui.label(format!("No sample data: {e}"));
            return;
        }
        self.panels(ui, g);
    }
}
