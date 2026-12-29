//! The event lane in rows (TL-199): a track of overlapping spans, a piece of a screen each, zoomed in and out. The
//! page's switches: rows packed or a row per piece, how many rows show before the rest fold, and the fold open.
//!
//! Its second page points at the lane (TL-206): zoomed in, at the widest item, picked alone; zoomed out, at the
//! largest cluster, under the beam. The pointer over a panel points there instead.

use std::sync::OnceLock;

use egui::{DragValue, RichText, Ui, UiBuilder};
use eventfull_sample_decoders::{piece_label, piece_rows};
use eventfull_samples::{EventsRun, pieces};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::cut;
use eventfull_timeline::events;
use eventfull_timeline::surface::Body;
use eventfull_view::events::{
    CountScale, EventLane, EventLaneInput, FlagTable, Focus, GroupGlyph, LaneRows, Mark, PICK_MIN_PX_DEFAULT, ROWS_MAX, RowIndex, row_px,
};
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
        make: || Box::new(RowsPage::new(false)),
    }
}

inventory::submit! {
    PageEntry {
        name: "Pointing at items in rows",
        group: "Elements",
        element: "Event lane",
        order: 209,
        story: Story {
            problem: "In a lane of many rows, a group in one row spans items of the rows around it. Lighting what the \
                      pointer's item overlaps lit a whole region, not the item the pointer was on.",
            setup: "The lane of the page before, over one minute and over five. Each panel points where the pointer would: \
                    zoomed in at the widest item, zoomed out at the fullest short group.",
            try_it: "Move the pointer over the panels: a wide item lights alone and the card names it. Over a cluster or a \
                     short item, the beam lights everything under the pointer and the card counts it.",
            solution: "The pointer picks the mark drawn under it in the row under it, the topmost of those as near. An item \
                       drawn at least the pick length long (6 pt, a view setting) is picked alone: its mark alone lights, \
                       and the host's links follow that one item. Groups and shorter items show the beam.",
        },
        make: || Box::new(RowsPage::new(true)),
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

/// How long a group the zoomed-out panel points at is drawn, in points: long enough to point at, short enough to be a
/// cluster rather than a stretch.
const CLUSTER_PX: core::ops::RangeInclusive<f64> = 4.0..=40.0;

/// Where a panel points when the pointer is not over it.
#[derive(Clone, Copy)]
enum Pin {
    /// At the widest item alone.
    Widest,
    /// At the middle one along the lane of the groups [CLUSTER_PX] long.
    Cluster,
}

impl Pin {
    /// The mark of `lane` it points at, in a row that is not folded.
    fn mark(self, lane: &EventLane) -> Option<&Mark> {
        let open = |m: &&Mark| lane.rows.get(usize::from(m.row)).is_some_and(|r| !r.folded());
        let marks = lane.marks.iter().filter(open);
        match self {
            Self::Widest => marks
                .filter(|m| m.count == 1)
                .max_by(|a, b| (a.along1 - a.along0).total_cmp(&(b.along1 - b.along0))),
            Self::Cluster => {
                let mut groups: Vec<&Mark> = marks.filter(|m| m.count > 1 && CLUSTER_PX.contains(&(m.along1 - m.along0))).collect();
                groups.sort_by(|a, b| a.along0.total_cmp(&b.along0));
                groups.get(groups.len() / 2).copied()
            }
        }
    }
}

/// One panel: a caption, its view, and what it laid out last.
struct Panel {
    caption: String,
    view: Result<ViewState, WindowError>,
    lane: Option<Result<EventLane, String>>,
    /// Where it points without the pointer; None on the page that does not point.
    pin: Option<Pin>,
    /// What it pointed at last.
    pointed: Option<Focus>,
}

impl Panel {
    fn new(caption: &str, (start_s, span_s): (f64, f64), run: &EventsRun, pin: Option<Pin>) -> Self {
        let clock = run.clock();
        let view = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))
            .and_then(|w| ViewState::new(clock.clone(), w));
        Self {
            caption: caption.to_owned(),
            view,
            lane: None,
            pin,
            pointed: None,
        }
    }

    /// "60 s + 60 s · 212 marks · 17 rows shown".
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => format!("{} s + {} s", secs(v.window().start().get()), secs(v.window().span().get())),
            Err(e) => format!("no view: {e}"),
        };
        let lane = match &self.lane {
            None => "not laid out".to_owned(),
            Some(Err(e)) => format!("refused: {e}"),
            Some(Ok(l)) => format!("{} marks · {} rows shown", l.marks.len(), l.rows.len()),
        };
        let pointed = match (self.pin, self.pointed) {
            (None, _) => String::new(),
            (Some(_), None) => " · pointing at nothing".to_owned(),
            (Some(_), Some(f)) if f.alone => format!(" · item #{} picked alone", f.from),
            (Some(_), Some(f)) => format!(" · the beam over {} items", f.to - f.from),
        };
        format!("{window} · {lane}{pointed}")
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
    /// The page; `point` points at each panel's lane.
    fn new(point: bool) -> Self {
        let panels = sample().as_ref().map_or_else(
            |_| Vec::new(),
            |s| {
                if point {
                    vec![
                        Panel::new("Zoomed in · one minute", (100.0, 60.0), &s.run, Some(Pin::Widest)),
                        Panel::new("Zoomed out · five minutes", (100.0, 300.0), &s.run, Some(Pin::Cluster)),
                    ]
                } else {
                    vec![
                        Panel::new("Zoomed in · one minute", (100.0, 60.0), &s.run, None),
                        Panel::new("Zoomed out · the whole run", (0.0, 1300.0), &s.run, None),
                    ]
                }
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
            let label = ui.label("Rows before folding");
            ui.add(DragValue::new(&mut self.max).range(1..=ROWS_MAX)).labelled_by(label.id);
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
    panel.pointed = None;
    if let Some(Ok(l)) = &panel.lane {
        let at = panel.pin.and_then(|pin| pointer(ui, &band, vo, l, pin));
        panel.pointed = at.and_then(|at| l.pointed(at, f64::from(PICK_MIN_PX_DEFAULT)));
        cut::show(ui, &g.paint_lane_in_focus(painter, (band.body, vo), Body::Events(l), panel.pointed));
        if let Some(at) = at {
            point(painter, g, (&band, vo), (at, panel.pointed), run);
        }
    }
    Ok(())
}

/// Where `lane` is pointed at, along and across its body: the pointer over the body, else the middle of `pin`'s mark.
fn pointer(ui: &Ui, band: &Band, vo: eventfull_view::Orientation, lane: &EventLane, pin: Pin) -> Option<(f64, f64)> {
    let body = band.body;
    let hover = ui.ctx().pointer_hover_pos().filter(|p| body.contains(*p)).map(|p| match vo {
        eventfull_view::Orientation::Horizontal => (f64::from(p.x - body.left()), f64::from(p.y - body.top())),
        eventfull_view::Orientation::Vertical => (f64::from(p.y - body.top()), f64::from(p.x - body.left())),
    });
    hover.or_else(|| {
        let m = pin.mark(lane)?;
        Some((f64::midpoint(m.along0, m.along1), f64::midpoint(m.band.0, m.band.1)))
    })
}

/// Draws the pointer at `at` and, beside it, a card of what it points at: the item's piece, or the beam's count.
#[expect(clippy::cast_possible_truncation, reason = "points on screen")]
fn point(
    painter: &egui::Painter,
    g: &Globals,
    (band, vo): (&Band, eventfull_view::Orientation),
    ((along, across), focus): ((f64, f64), Option<Focus>),
    run: &EventsRun,
) {
    let body = band.body;
    let p = match vo {
        eventfull_view::Orientation::Horizontal => egui::pos2(body.left() + along as f32, body.top() + across as f32),
        eventfull_view::Orientation::Vertical => egui::pos2(body.left() + across as f32, body.top() + along as f32),
    };
    let c = &g.theme.colors;
    let arrow = [p, p + egui::vec2(0.0, 14.0), p + egui::vec2(4.0, 10.5), p + egui::vec2(10.0, 10.0)];
    painter.add(egui::Shape::convex_polygon(
        arrow.to_vec(),
        c.ink,
        egui::Stroke::new(g.theme.sizes.hairline_px, c.bg),
    ));
    let Some(f) = focus else { return };
    let text = if f.alone {
        let piece = run
            .reads()
            .ok()
            .and_then(|r| r.with_payload(f.from, |b| pieces::key_of(b).map(str::to_owned)).ok().flatten().flatten());
        format!("{} · #{}", piece.as_deref().unwrap_or("item"), f.from)
    } else {
        format!("{} items under the pointer", f.to - f.from)
    };
    let galley = painter.layout_no_wrap(text, g.theme.ui_font(), c.ink);
    let size = galley.size() + egui::vec2(12.0, 8.0);
    // past the body's end, the card goes before the pointer
    let at = if p.x + 12.0 + size.x > body.right() {
        p + egui::vec2(-4.0 - size.x, 14.0)
    } else {
        p + egui::vec2(12.0, 14.0)
    };
    let card = egui::Rect::from_min_size(at, size);
    painter.rect(
        card,
        g.theme.sizes.corner_small_px,
        c.raised,
        egui::Stroke::new(g.theme.sizes.hairline_px, c.line),
        egui::StrokeKind::Inside,
    );
    painter.galley(at + egui::vec2(6.0, 4.0), galley, c.ink);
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
        map: None,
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
