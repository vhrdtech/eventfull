//! The event lane in rows (TL-199): a track of overlapping spans, a piece of a screen each, zoomed in and out. The
//! page's switches: rows packed or a row per piece, how many rows show before the rest fold, and the fold open.

use std::sync::OnceLock;

use egui::{DragValue, RichText, Ui, UiBuilder};
use eventfull_sample_decoders::{piece_label, piece_rows};
use eventfull_samples::{EventsRun, pieces};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::cut;
use eventfull_timeline::events;
use eventfull_timeline::surface::Body;
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph, LaneRows, ROWS_MAX, RowIndex, row_px};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{ROWS_SHOWN_DEFAULT, ViewState, Window, WindowError};

use super::panel::{Band, Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll, secs};
use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry, Story};

/// Items of the sample.
const ITEMS: usize = 4000;
/// Its seed.
const SEED: u64 = 7;

inventory::submit! {
    PageEntry {
        name: "Overlapping items in rows",
        group: "Elements",
        element: "Event lane",
        order: 208,
        story: Story {
            problem: "A screen's layout holds dozens of pieces at once, each a span that comes and goes. Drawn on top of \
                      each other, one piece hides the rest.",
            setup: "Two panels of 4 000 spans of 24 pieces, read from a real store run: one minute, and the whole run.",
            try_it: "Switch between packed rows and a row per piece. Lower the rows before folding: the last row holds \
                     the rest and names them. Open the fold to see every row. Pan and zoom: an item keeps its row.",
            solution: "The lane walks its items once and gives each a row: the lowest free at its start, or its key's. \
                       Rows past the setting fold into the last one, whose head says what it holds. Zoomed out, a group \
                       spans the rows its items lie in.",
        },
        make: || Box::new(RowsPage::new()),
    }
}

/// The sample's run and its rows, walked once per process.
struct Sample {
    run: EventsRun,
    packed: RowIndex,
    keyed: RowIndex,
}

fn sample() -> &'static Result<Sample, String> {
    static SAMPLE: OnceLock<Result<Sample, String>> = OnceLock::new();
    SAMPLE.get_or_init(|| {
        let run = pieces::run(ITEMS, SEED).map_err(|e| format!("the pieces' run: {e}"))?;
        let packed = piece_rows(&run, false).map_err(|e| format!("the packed rows: {e}"))?;
        let keyed = piece_rows(&run, true).map_err(|e| format!("the keyed rows: {e}"))?;
        Ok(Sample { run, packed, keyed })
    })
}

/// One panel: a caption, its view, and what it laid out last.
struct Panel {
    caption: String,
    view: Result<ViewState, WindowError>,
    lane: Option<Result<EventLane, String>>,
}

impl Panel {
    fn new(caption: &str, (start_s, span_s): (f64, f64), run: &EventsRun) -> Self {
        let clock = run.clock();
        let view = Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s).and_then(|w| ViewState::new(clock.clone(), w));
        Self { caption: caption.to_owned(), view, lane: None }
    }

    /// "60 s + 60 s · 212 marks · 17 rows shown".
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => format!("{} s + {} s", secs(v.window().start_s()), secs(v.window().span_s())),
            Err(e) => format!("no view: {e}"),
        };
        let lane = match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(l)) => format!("{} marks · {} rows shown", l.marks.len(), l.rows.len()),
        };
        format!("{window} · {lane}")
    }
}

struct RowsPage {
    panels: Vec<Panel>,
    keyed: bool,
    max: u16,
    open: bool,
    ruler_style: RulerStyle,
    head: HeadFit<(RulerStyle, Orientation)>,
    error: Option<WindowError>,
}

impl RowsPage {
    fn new() -> Self {
        let panels = sample().as_ref().map_or_else(
            |_| Vec::new(),
            |s| {
                vec![
                    Panel::new("Zoomed in · one minute", (100.0, 60.0), &s.run),
                    Panel::new("Zoomed out · the whole run", (0.0, 1300.0), &s.run),
                ]
            },
        );
        Self {
            panels,
            keyed: false,
            max: ROWS_SHOWN_DEFAULT,
            open: false,
            ruler_style: RulerStyle::Compact,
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
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.keyed, false, "packed")
                .on_hover_text("The fewest rows: an item takes the lowest row free at its start");
            ui.selectable_value(&mut self.keyed, true, "a row per piece")
                .on_hover_text("Each piece its own row, its name in the row's head");
            ui.separator();
            ui.label("Rows before folding");
            ui.add(DragValue::new(&mut self.max).range(1..=ROWS_MAX));
            ui.checkbox(&mut self.open, "show all rows");
        });
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let Ok(s) = sample().as_ref() else { return };
        let index = if self.keyed { &s.keyed } else { &s.packed };
        let rows = LaneRows { index, max: self.max, open: self.open };
        #[expect(clippy::cast_possible_truncation, reason = "a few hundred points")]
        let lane_px = (f64::from(rows.shown()) * row_px(view_orientation(g.orientation))) as f32;
        let look = (self.ruler_style, g.orientation);
        let head = self.head.len(look, head_limits(g.orientation));
        let bands = Bands::new(ui.available_size(), &g.theme, g.orientation, (lane_px, head), self.ruler_style);
        let mut style = self.ruler_style;
        let mut error = None;
        let n = self.panels.len();
        let panels = &mut self.panels;
        scroll(ui, g.orientation, &bands, n, |ui, k, slot| {
            let Some(panel) = panels.get_mut(k) else { return };
            let Some(slot) = slot else {
                panel.lane = None;
                return;
            };
            let child = ui.new_child(UiBuilder::new().id_salt(("rows-panel", k)).max_rect(ui.max_rect()));
            if let Err(e) = show_panel(&child, g, slot.origin, (&bands, &mut style), panel, (&s.run, rows)) {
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

/// Lays out and paints `panel` from `origin`: its ruler, then its lane of `run` in `rows`.
fn show_panel(
    ui: &Ui,
    g: &Globals,
    origin: egui::Pos2,
    (bands, style): (&Bands, &mut RulerStyle),
    panel: &mut Panel,
    (run, rows): (&EventsRun, LaneRows<'_>),
) -> Result<(), WindowError> {
    let Ok(view) = panel.view.as_mut() else {
        return Ok(());
    };
    let Some(band) = ruler_band(ui, g, origin, bands, view, (pieces::LABEL, style))? else {
        return Ok(());
    };
    let (vo, painter) = (view_orientation(g.orientation), ui.painter());
    panel.lane = Some(lane(painter, g, &band, run, (rows, vo)));
    if let Some(Ok(l)) = &panel.lane {
        cut::show(ui, &g.paint_lane(painter, band.body, vo, Body::Events(l)));
    }
    Ok(())
}

/// The lane of `run` over `band` in `rows`, each item named by its piece.
fn lane(
    painter: &egui::Painter,
    g: &Globals,
    band: &Band,
    run: &EventsRun,
    (rows, vo): (LaneRows<'_>, eventfull_view::Orientation),
) -> Result<EventLane, String> {
    let reads = run.reads().map_err(|e| e.to_string())?;
    let look = |o: u64, _: u32, out: &mut eventfull_view::Texts| piece_label(&reads, o, out);
    let width = events::label_width(painter, &g.theme);
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => band.body.height(),
        eventfull_view::Orientation::Vertical => band.body.width(),
    });
    let flags = FlagTable::default();
    let input = EventLaneInput {
        axis: &band.axis,
        clock: &band.clock,
        orientation: vo,
        across_px,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: events::line_px(&g.theme),
        look: &look,
        shown_at: None,
        explain: false,
        rows: Some(rows),
    };
    eventfull_view::events::layout(&reads, &input).map_err(|e| e.to_string())
}

impl Page for RowsPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, g);
        if let Err(e) = sample() {
            ui.label(format!("No sample data: {e}"));
            return;
        }
        self.panels(ui, g);
    }
}
