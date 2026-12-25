//! The packet rows pages (E14, frame v02): frame v02's CAN run as a packet column with time down, a page per zoom: four
//! zooms, one over a pair of frames on one tick and a 64-byte frame, and one whose narrow column wraps each row's text.
//! Each is a compact ruler beside a packet column read from a real store run. The page's switches: where rows merge
//! (S8) and the column's width, which drops a row's parts. A click on a row selects it and grows its card; a second
//! click lets go. Packet rows need time down: the page shows them so whatever the gallery's switch says.

use std::sync::OnceLock;

use egui::{RichText, Ui, UiBuilder};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{frame2_error, packets_run};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::events;
use eventfull_timeline::surface::Body;
use eventfull_view::events::CountScale;
use eventfull_view::packets::{PacketLane, PacketLaneInput, RowRule};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{ViewState, Window, WindowError};

use super::events::can;
use super::panel::{Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll, secs};
use crate::{Globals, Orientation, Page, PageEntry, Story};

/// The group and element every packet rows page is listed under.
const GROUP: &str = "Elements";
const ELEMENT: &str = "Packet rows";

inventory::submit! {
    PageEntry {
        name: "Every frame a row",
        group: GROUP,
        element: ELEMENT,
        order: 400,
        story: Story {
            problem: "A protocol engineer reads CAN traffic like a log: one frame per line, its id, fields and bytes, \
                      newest at the bottom. A timeline of boxes is good for timing but bad for reading contents.",
            setup: "Frame v02's CAN run as a packet column with time running down, beside a compact ruler, zoomed to \
                    1.5 ms: every frame is a row of its own.",
            try_it: "Click a row: it is selected and its card grows, with the decoded fields and the raw bytes. Click \
                     it again to let go. Change Column to a narrower width and watch parts drop from each row.",
            solution: "Packet rows are an event lane turned to read like a table: rows sit at their time, and the \
                       row's parts (length, Δ, fields, raw bytes) are dropped by priority as the column narrows.",
        },
        make: || Box::new(PacketsPage::new("z4")),
    }
}

inventory::submit! {
    PageEntry {
        name: "One tick and a long frame",
        group: GROUP,
        element: ELEMENT,
        order: 401,
        story: Story {
            problem: "Two frames carry the same timestamp, and a CAN FD frame carries 64 bytes. A time-placed row would \
                      draw the pair on top of each other, and the long frame's bytes would not fit one line.",
            setup: "The same column over 5.5 ms holding a pair of frames on one tick and a 64-byte frame.",
            try_it: "Find the pair: both rows are shown, one under the other. Click the 64-byte frame to open its card \
                     with all its bytes.",
            solution: "Rows keep their time order and are pushed apart when they share a tick, never drawn over each \
                       other. The card shows a frame's whole payload, however long.",
        },
        make: || Box::new(PacketsPage::new("z5")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Rows a line apart",
        group: GROUP,
        element: ELEMENT,
        order: 402,
        story: Story {
            problem: "At 100 ms per column some frames are a few pixels apart in time. Giving each its own text line \
                      would push rows far from their time; overlapping them makes them unreadable.",
            setup: "The same column at 100 ms: rows a line apart stay rows, nearer ones form groups.",
            try_it: "Switch Rows group at between one line and the 3 pt rule, and compare how many rows stay apart.",
            solution: "Rows that start closer than a rule merge into a group with its count (S8). Each row stays at its \
                       own time, so the ruler beside it reads true.",
        },
        make: || Box::new(PacketsPage::new("z3")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Bursts as row groups",
        group: GROUP,
        element: ELEMENT,
        order: 403,
        story: Story {
            problem: "Over 2 s the bus has bursts and lone heartbeats, and one burst holds errors. As a log, the bursts \
                      would bury the heartbeats and the errors.",
            setup: "The same column at 2 s: bursts group, heartbeats stand alone.",
            try_it: "Find the groups and the single heartbeat rows between them; the errors show on top. Zoom in on a \
                     group with Ctrl and the wheel to see it split into rows.",
            solution: "A group carries its items' flags, so errors stay visible on the group row. Lone frames keep \
                       their own rows.",
        },
        make: || Box::new(PacketsPage::new("z2")),
    }
}

inventory::submit! {
    PageEntry {
        name: "The whole run as density",
        group: GROUP,
        element: ELEMENT,
        order: 404,
        story: Story {
            problem: "Two minutes of traffic in one column: no text fits, but you still want to see where the bus was \
                      busy.",
            setup: "The same column zoomed out to 2 min: everything groups.",
            try_it: "Read the density bars, one per 2 points. Zoom in with Ctrl and the wheel on a busy stretch to get \
                     back to rows.",
            solution: "Zoomed out, groups become a density bar per 2 points, read from the store's summaries, so the \
                       column costs the same at any length.",
        },
        make: || Box::new(PacketsPage::new("z1")),
    }
}

inventory::submit! {
    PageEntry {
        name: "Text wrapped to the next row",
        group: GROUP,
        element: ELEMENT,
        order: 405,
        story: Story {
            problem: "With time down, a row's text had one line: a long message name and its fields ended in \u{2026} \
                      though the next frame was lines away.",
            setup: "Frame v02's CAN run at 1.5 ms in a 220 pt column, which alone would drop the fields: each row's \
                    text wraps over the lines free before the next row.",
            try_it: "Zoom out with Ctrl and the wheel: as rows close in, each keeps fewer lines and cuts only its \
                     last. Change Column to a wider width and the lines grow longer and fewer.",
            solution: "A row's decoded line breaks after a field, else at a space, over the lines up to the next item \
                       (at most 8), its fields shown whenever a second line is free (TL-149).",
        },
        make: || Box::new(PacketsPage::new("z6").with_width(220.0)),
    }
}

/// The seed of frame v02's run.
const SEED: u64 = 2;

/// The columns' widths across: below 520 points the raw bytes go, below 240 the fields.
const WIDTHS: [f32; 4] = [160.0, 220.0, 384.0, 640.0];
/// The design's pick: frame v01's can0.frames.
const WIDTH_DEFAULT: f32 = 384.0;

const RULES: [(RowRule, &str, &str); 2] = [
    (RowRule::Line, "one line", "Rows starting less than a 16 point line apart merge (the pick)"),
    (
        RowRule::Glyph,
        "3 pt rule",
        "The glyph rule: rows stay apart down to 3 points, a crowded row shows no texts",
    ),
];

fn run() -> &'static Result<EventsRun, String> {
    static RUN: OnceLock<Result<EventsRun, String>> = OnceLock::new();
    RUN.get_or_init(|| packets_run(SEED).map_err(|e| format!("frame v02's run: {e}")))
}

/// One panel: a caption, its view, its selected item, and what it laid out last.
struct Panel {
    name: &'static str,
    caption: &'static str,
    view: Result<ViewState, WindowError>,
    selected: Option<u64>,
    lane: Option<Result<PacketLane, String>>,
}

impl Panel {
    fn new(name: &'static str, caption: &'static str, (start_s, span_s): (f64, f64), run: &EventsRun) -> Self {
        let clock = run.clock();
        let view = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))
            .and_then(|w| ViewState::new(clock.clone(), w));
        Self { name, caption, view, selected: None, lane: None }
    }

    /// "z3 · 31.4 s + 100 ms · 12 rows · 9 groups · card of #31 422".
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => format!("{} s + {} s", secs(v.window().start().get()), secs(v.window().span().get())),
            Err(e) => format!("no view: {e}"),
        };
        let lane = match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(l)) => {
                let card = l.card().map_or_else(String::new, |c| format!(" · card of #{}", c.ordinal));
                format!("{} rows · {} groups{card}", l.rows.len(), l.groups.len())
            }
        };
        format!("{} · {window} · {lane}", self.name)
    }
}

struct PacketsPage {
    panels: Result<Vec<Panel>, String>,
    rows: RowRule,
    width: f32,
    ruler_style: RulerStyle,
    head: HeadFit<(RulerStyle, Orientation)>,
    error: Option<WindowError>,
}

impl PacketsPage {
    /// The page of the panel named `name`, "z1" to "z6".
    fn new(name: &str) -> Self {
        let panels = run().as_ref().map_err(Clone::clone).map(|r| {
            let te = frame2_error(SEED).get();
            vec![
                Panel::new("z1", "2 min: everything groups, a density bar per 2 points", (0.0, 120.0), r),
                Panel::new("z2", "2 s: bursts group, heartbeats stand alone, errors on top", (te - 1.0, 2.0), r),
                Panel::new("z3", "100 ms: rows a line apart, groups where nearer", (te - 0.05, 0.1), r),
                Panel::new("z4", "1.5 ms: every frame a row; click one for its card", (te - 0.0009, 0.0015), r),
                Panel::new("z5", "one tick, and a 64-byte frame", (te - 0.0035, 0.0055), r),
                Panel::new("z6", "1.5 ms in 220 pt: text wraps to the next row", (te - 0.0009, 0.0015), r),
            ]
            .into_iter()
            .filter(|p| p.name == name)
            .collect()
        });
        Self {
            panels,
            rows: RowRule::Line,
            width: WIDTH_DEFAULT,
            ruler_style: RulerStyle::Compact,
            head: HeadFit::new(),
            error: None,
        }
    }

    /// The page with its column `width` points across at first.
    fn with_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        let t = &g.theme;
        ui.label(
            RichText::new("Drag: pan · Ctrl+wheel: zoom · click a row: its card · time runs down on this page")
                .font(t.ui_font())
                .color(t.colors.ink2),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Rows group at").on_hover_text("Where rows merge into groups (S8)");
            for (rule, text, why) in RULES {
                ui.selectable_value(&mut self.rows, rule, text).on_hover_text(why);
            }
            ui.separator();
            ui.label("Column")
                .on_hover_text("Raw bytes go below 520 pt, fields below 240, Δ below 200, the length below 160");
            for w in WIDTHS {
                ui.selectable_value(&mut self.width, w, format!("{w} pt"));
            }
        });
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let o = Orientation::Vertical;
        let look = (self.ruler_style, o);
        let head = self.head.len(look, head_limits(o));
        let bands = Bands::new(ui.available_size(), &g.theme, o, (self.width, head), self.ruler_style);
        let mut style = self.ruler_style;
        let rows = self.rows;
        let Ok(panels) = self.panels.as_mut() else { return };
        let Ok(r) = run().as_ref() else { return };
        let mut error = None;
        let n = panels.len();
        scroll(ui, o, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.lane = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("packet-panel", k)).max_rect(ui.max_rect()));
            if let Err(e) = show_panel(&child, g, slot.origin, (&bands, &mut style), panel, (r, rows)) {
                error = Some(e);
            }
            caption_ui(ui, slot.caption, &g.theme, panel.caption, &panel.status(), o);
        });
        self.head.settle(ui, look, bands.need.get(), head_limits(o));
        self.ruler_style = style;
        if error.is_some() {
            self.error = error;
        }
    }
}

/// Lays out and paints `panel` from `origin`: its ruler, then its packet column; a click on a row selects it.
fn show_panel(
    ui: &Ui,
    g: &Globals,
    origin: egui::Pos2,
    (bands, style): (&Bands, &mut RulerStyle),
    panel: &mut Panel,
    (run, rows): (&EventsRun, RowRule),
) -> Result<(), WindowError> {
    let Ok(view) = panel.view.as_mut() else {
        return Ok(());
    };
    let Some(band) = ruler_band(ui, g, origin, bands, view, ("can0.frames", style))? else {
        return Ok(());
    };
    let (theme, painter) = (&g.theme, ui.painter());
    let width = events::label_width(painter, theme);
    let laid = run.reads().map_err(|e| e.to_string()).and_then(|reads| {
        let input = PacketLaneInput {
            axis: &band.axis,
            clock: &band.clock,
            across_px: f64::from(band.body.width()),
            flags: can(),
            scale: CountScale::default(),
            rows,
            width: &width,
            selected: panel.selected,
        };
        let mut lane = PacketLane::default();
        eventfull_view::packets::layout_into(&reads, &input, &eventfull_sample_decoders::can(), None, &mut lane)
            .map(|()| lane)
            .map_err(|e| e.to_string())
    });
    if let Ok(lane) = &laid {
        g.paint_lane(painter, band.body, eventfull_view::Orientation::Vertical, Body::Packets(lane));
        let click = ui.input(|i| i.pointer.primary_clicked().then(|| i.pointer.interact_pos()).flatten());
        if let Some(p) = click.filter(|p| band.body.contains(*p))
            && let Some(items) = lane.at(f64::from(p.y - band.body.top())).filter(|o| o.end - o.start == 1)
        {
            panel.selected = (panel.selected != Some(items.start)).then_some(items.start);
        }
    }
    panel.lane = Some(laid);
    Ok(())
}

impl Page for PacketsPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, g);
        if let Err(e) = &self.panels {
            ui.label(e);
            return;
        }
        self.panels(ui, g);
    }
}
