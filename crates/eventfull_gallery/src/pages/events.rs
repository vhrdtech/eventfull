//! The event row page (E3, frame 2): frame 2's seeded CAN run at its five zooms, and the group glyph board in the
//! three glyphs, each a compact ruler over an event row read from a real store run. The page's switches: the group
//! glyph (OQ1), labels, and the row's thickness. Each panel pans and zooms alone; only the panels in view are laid
//! out.

use std::sync::OnceLock;

use egui::{Align2, Label, Rect, RichText, Sense, Ui, UiBuilder, pos2, vec2};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{
    BOARD_SPAN_S, CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, frame2_zooms, glyph_board, name_of, run,
};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{events, ruler};
use eventfull_view::events::{CategoryBits, EventRow, EventRowInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::ruler::{DateStyle, LabelFit, OffsetReference, RulerInput, RulerStyle, fmt_dur};
use eventfull_view::{IdleMode, NO_SPANS, TimeAxis, ViewState, Viewport, Window, WindowError};

use super::ruler::view_orientation;
use crate::{Globals, Orientation, Page, PageEntry};

inventory::submit! { PageEntry { name: "Event row", group: "Elements", make: || Box::new(EventsPage::new()) } }

/// The seed of frame 2's run.
const SEED: u64 = 2;
/// The CAN samples' flag bits by name.
fn can() -> &'static FlagTable {
    static T: std::sync::OnceLock<FlagTable> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
            .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
            .expect("bits under 32")
    })
}

/// The head cell's length along a horizontal row, and its height above a vertical one.
const HEAD_H_PT: f32 = 140.0;
const HEAD_V_PT: f32 = 40.0;
/// A panel's caption: its height over horizontal rows, over vertical ones (it wraps).
const CAPTION_H_PT: f32 = 20.0;
const CAPTION_V_PT: f32 = 84.0;
/// Room after a panel, and for the scroll bar.
const GAP_PT: f32 = 12.0;
const SCROLL_BAR_PT: f32 = 14.0;

/// The row's thickness across the axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Thickness {
    Thin,
    /// Frame 2's 40 points, a 110 point column in vertical (the design's pick).
    #[default]
    Normal,
    Thick,
}

impl Thickness {
    const ALL: [Thickness; 3] = [Thickness::Thin, Thickness::Normal, Thickness::Thick];

    /// Points across a horizontal row and a vertical column.
    fn px(self, o: Orientation) -> f32 {
        match (self, o) {
            (Thickness::Thin, Orientation::Horizontal) => 22.0,
            (Thickness::Normal, Orientation::Horizontal) => 40.0,
            (Thickness::Thick, Orientation::Horizontal) => 64.0,
            (Thickness::Thin, Orientation::Vertical) => 60.0,
            (Thickness::Normal, Orientation::Vertical) => 110.0,
            (Thickness::Thick, Orientation::Vertical) => 180.0,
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
    /// The glyph board, always in its own glyph.
    Board(GroupGlyph),
}

/// Seconds to the nanosecond, the samples' tick; "~" when that rounds.
fn secs(s: f64) -> String {
    let text = format!("{s:.9}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    match text.parse::<f64>() == Ok(s) {
        true => text.to_owned(),
        false => format!("~{text}"),
    }
}

/// One panel: a caption, its view, and what it read last.
struct Panel {
    /// The status line's name: "z1" to "z5", "board A" to "board C".
    name: String,
    caption: String,
    data: Data,
    view: Result<ViewState, WindowError>,
    /// The last frame's row; none when it was not laid out.
    row: Option<Result<EventRow, String>>,
}

impl Panel {
    fn new(name: String, caption: String, data: Data, start_s: f64, span_s: f64, samples: &Samples) -> Panel {
        let clock = match data {
            Data::Frame2 => samples.frame2.clock(),
            Data::Board(_) => samples.board.clock(),
        };
        let view = Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s).and_then(|w| ViewState::new(clock.clone(), w));
        Panel { name, caption, data, view, row: None }
    }

    /// "z2 · 58.2 s + 2 s · 31 marks · 9 labels · 1 204 segments read", with what stopped it.
    fn status(&self) -> String {
        let window = match &self.view {
            Ok(v) => {
                let w = v.window();
                let base = w.seconds_of(v.clock(), Tick(0)).unwrap_or_default();
                format!("{} s + {} s", secs(w.start_s() - base), secs(w.span_s()))
            }
            Err(e) => format!("no view: {e}"),
        };
        let row = match &self.row {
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
        format!("{} · {window} · {row}", self.name)
    }
}

struct EventsPage {
    panels: Result<Vec<Panel>, String>,
    glyph: GroupGlyph,
    labels: bool,
    thickness: Thickness,
    /// The last pan or zoom the view refused, shown until the next succeeds.
    error: Option<WindowError>,
}

impl EventsPage {
    fn new() -> EventsPage {
        let panels = samples().as_ref().map_err(Clone::clone).map(|s| {
            let zooms = frame2_zooms(SEED).into_iter().enumerate().map(|(k, z)| {
                Panel::new(format!("z{}", k + 1), format!("Zoom {} · {}", k + 1, z.what), Data::Frame2, z.start_s, z.span_s, s)
            });
            let boards = GLYPHS.into_iter().map(|(g, text)| {
                let name = format!("board {}", glyph_letter(g));
                Panel::new(name, format!("Group glyph board · {text}"), Data::Board(g), 0.0, BOARD_SPAN_S, s)
            });
            zooms.chain(boards).collect()
        });
        EventsPage {
            panels,
            glyph: GroupGlyph::default(),
            labels: true,
            thickness: Thickness::default(),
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
            ui.label("Group glyph")
                .on_hover_text("How merged items are drawn (OQ1); the board below shows all three");
            for (glyph, text) in GLYPHS {
                ui.selectable_value(&mut self.glyph, glyph, glyph_letter(glyph)).on_hover_text(text);
            }
            ui.separator();
            ui.checkbox(&mut self.labels, "labels");
            ui.separator();
            ui.label("Row");
            for th in Thickness::ALL {
                ui.selectable_value(&mut self.thickness, th, format!("{} pt", th.px(g.orientation)));
            }
        });
        ui.label(RichText::new(self.readout(g.orientation)).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    /// The page's state in one line: "event row · glyph A · labels on · row 40 pt · laid out 3 of 8 · 2 410 segments
    /// read".
    fn readout(&self, o: Orientation) -> String {
        let (laid, read, total) = match &self.panels {
            Ok(p) => {
                let rows: Vec<&EventRow> = p.iter().filter_map(|x| x.row.as_ref().and_then(|r| r.as_ref().ok())).collect();
                (rows.len(), rows.iter().map(|r| r.segments_read).sum::<usize>(), p.len())
            }
            Err(_) => (0, 0, 0),
        };
        format!(
            "event row · glyph {} · labels {} · row {} pt · laid out {laid} of {total} · {read} segments read",
            glyph_letter(self.glyph),
            if self.labels { "on" } else { "off" },
            self.thickness.px(o),
        )
    }

    /// The panels in a scroll area: down for time across, across for time down; only panels in view are laid out.
    fn panels(&mut self, ui: &mut Ui, g: &Globals) {
        let o = g.orientation;
        let thick = ruler::thickness(&g.theme, RulerStyle::Compact, view_orientation(o));
        let row_px = self.thickness.px(o);
        let room = ui.available_size();
        let (body_len, extent) = match o {
            Orientation::Horizontal => (room.x - HEAD_H_PT - SCROLL_BAR_PT, CAPTION_H_PT + thick + row_px + GAP_PT),
            Orientation::Vertical => (room.y - CAPTION_V_PT - HEAD_V_PT - SCROLL_BAR_PT, (thick + row_px).max(HEAD_H_PT) + GAP_PT),
        };
        let body_len = body_len.max(40.0);
        let (glyph, labels) = (self.glyph, self.labels);
        let Ok(panels) = self.panels.as_mut() else { return };
        let Ok(samples) = samples().as_ref() else { return };
        let total = extent * panels.len() as f32;
        let area = match o {
            Orientation::Horizontal => egui::ScrollArea::vertical(),
            Orientation::Vertical => egui::ScrollArea::horizontal(),
        };
        let source = egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() };
        let mut error = None;
        area.scroll_source(source).auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
            let top_left = ui.max_rect().min;
            let size = match o {
                Orientation::Horizontal => vec2(room.x - SCROLL_BAR_PT, total),
                Orientation::Vertical => vec2(total, room.y - SCROLL_BAR_PT),
            };
            ui.allocate_rect(Rect::from_min_size(top_left, size), Sense::hover());
            for (k, panel) in panels.iter_mut().enumerate() {
                let at = extent * k as f32;
                let span = match o {
                    Orientation::Horizontal => Rect::from_min_size(pos2(0.0, at), vec2(viewport.width(), extent)),
                    Orientation::Vertical => Rect::from_min_size(pos2(at, 0.0), vec2(extent, viewport.height())),
                };
                if !span.intersects(viewport) {
                    panel.row = None;
                    continue;
                }
                let origin = top_left + span.min.to_vec2();
                let (caption, body_origin) = match o {
                    Orientation::Horizontal => {
                        (Rect::from_min_size(origin, vec2(span.width(), CAPTION_H_PT)), origin + vec2(0.0, CAPTION_H_PT))
                    }
                    Orientation::Vertical => {
                        (Rect::from_min_size(origin, vec2(extent - GAP_PT, CAPTION_V_PT)), origin + vec2(0.0, CAPTION_V_PT))
                    }
                };
                let run = match panel.data {
                    Data::Frame2 => &samples.frame2,
                    Data::Board(_) => &samples.board,
                };
                let look = Look {
                    glyph: match panel.data {
                        Data::Frame2 => glyph,
                        Data::Board(b) => b,
                    },
                    labels,
                    thick,
                    row_px,
                    body_len,
                };
                let child = ui.new_child(UiBuilder::new().id_salt(("event-panel", k)).max_rect(ui.max_rect()));
                if let Err(e) = show_panel(&child, g, body_origin, panel, run, &look) {
                    error = Some(e);
                }
                caption_ui(ui, caption, &g.theme, &panel.caption, &panel.status(), o);
            }
        });
        if error.is_some() {
            self.error = error;
        }
    }
}

/// How a panel is drawn: the page's switches and the sizes they come to.
struct Look {
    glyph: GroupGlyph,
    labels: bool,
    /// The ruler's thickness across.
    thick: f32,
    /// The row's thickness across.
    row_px: f32,
    /// The bodies' length along.
    body_len: f32,
}

/// The head and body of a band `across` thick at `across0` from a panel's `origin`.
fn cells(o: Orientation, origin: egui::Pos2, across0: f32, across: f32, body_len: f32) -> (Rect, Rect) {
    match o {
        Orientation::Horizontal => (
            Rect::from_min_size(origin + vec2(0.0, across0), vec2(HEAD_H_PT, across)),
            Rect::from_min_size(origin + vec2(HEAD_H_PT, across0), vec2(body_len, across)),
        ),
        Orientation::Vertical => (
            Rect::from_min_size(origin + vec2(across0, 0.0), vec2(across, HEAD_V_PT)),
            Rect::from_min_size(origin + vec2(across0, HEAD_V_PT), vec2(across, body_len)),
        ),
    }
}

/// Lays out and paints `panel` from `origin`: its ruler, then its row; pans and zooms it by the pointer.
fn show_panel(ui: &Ui, g: &Globals, origin: egui::Pos2, panel: &mut Panel, run: &EventsRun, look: &Look) -> Result<(), WindowError> {
    let (o, vo, theme) = (g.orientation, view_orientation(g.orientation), &g.theme);
    let (rhead, rbody) = cells(o, origin, 0.0, look.thick, look.body_len);
    let (head, body) = cells(o, origin, look.thick, look.row_px, look.body_len);
    let Some(vp) = Viewport::new(f64::from(look.body_len)) else {
        return Ok(());
    };
    let Ok(view) = panel.view.as_mut() else {
        return Ok(());
    };
    pan_and_zoom(ui, rbody.union(body), o, vp, view)?;
    let clock = view.clock().clone();
    let axis = TimeAxis::new(&clock, view.window(), vp, NO_SPANS, IdleMode::TrueTime)?;
    let input = RulerInput {
        style: RulerStyle::Compact,
        clock: &clock,
        cursor: None,
        selection: None,
        markers: &[],
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::WindowStart,
        date: DateStyle::default(),
    };
    let painter = ui.painter();
    let tick_w = ruler::tick_width(painter, theme);
    let rl = eventfull_view::ruler::layout(&axis, &input, &LabelFit::new(vo, &tick_w));
    ruler::paint(painter, rbody, theme, &rl);
    let span_ns = (view.window().span_s() * 1e9) as i128;
    ruler::paint_head(painter, rhead, theme, &rl, &format!("host · {}", fmt_dur(span_ns, 1_000_000_000)));
    painter.rect_filled(head, 0.0, theme.colors.surface);
    painter.text(
        head.left_top() + vec2(8.0, 6.0),
        Align2::LEFT_TOP,
        "can0.frames",
        theme.label_font(),
        theme.colors.ink,
    );
    panel.row = Some(row(painter, theme, body, &axis, &clock, run, look, vo));
    if let Some(Ok(r)) = &panel.row {
        events::paint(painter, body, vo, theme, r);
    }
    Ok(())
}

/// The event row of `run` over `body`.
#[expect(clippy::too_many_arguments, reason = "one call site; the panel's parts")]
fn row(
    painter: &egui::Painter,
    theme: &Theme,
    body: Rect,
    axis: &TimeAxis,
    clock: &eventfull_time::Clock,
    run: &EventsRun,
    look: &Look,
    vo: eventfull_view::Orientation,
) -> Result<EventRow, String> {
    let reads = run.reads().map_err(|e| e.to_string())?;
    let item_look = |ordinal: u64, _: u32| name_of(&reads, ordinal).map_or_else(|_| Vec::new(), |n| n.labels);
    let width = events::label_width(painter, theme);
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => body.height(),
        eventfull_view::Orientation::Vertical => body.width(),
    });
    let input = EventRowInput {
        axis,
        clock,
        orientation: vo,
        across_px,
        flags: can(),
        glyph: look.glyph,
        labels: look.labels,
        width: &width,
        line_px: events::line_px(theme),
        look: &item_look,
    };
    eventfull_view::events::layout(&reads, &input).map_err(|e| e.to_string())
}

/// Pans `view` by a drag over `hit`, zooms it by Ctrl+wheel about the pointer.
fn pan_and_zoom(ui: &Ui, hit: Rect, o: Orientation, vp: Viewport, view: &mut ViewState) -> Result<(), WindowError> {
    let along = |p: egui::Pos2| {
        f64::from(match o {
            Orientation::Horizontal => p.x - hit.left(),
            Orientation::Vertical => p.y - hit.top(),
        })
    };
    let response = ui.interact(hit, ui.id().with("event-panel-body"), Sense::drag());
    if response.dragged() {
        let d = response.drag_delta();
        let d = match o {
            Orientation::Horizontal => d.x,
            Orientation::Vertical => d.y,
        };
        if d != 0.0 {
            view.pan_px(-f64::from(d), vp)?;
        }
    }
    if let Some(p) = response.hover_pos() {
        let zoom = ui.input(|i| i.zoom_delta());
        if zoom != 1.0 {
            view.zoom_about_px(along(p), f64::from(zoom), vp)?;
        }
    }
    Ok(())
}

/// A panel's caption and, beside or under it, its status in the faint ink.
fn caption_ui(ui: &mut Ui, rect: Rect, theme: &Theme, caption: &str, status: &str, o: Orientation) {
    let text = RichText::new(caption).font(theme.ui_font()).color(theme.colors.ink);
    let faint = RichText::new(status).font(theme.ui_font()).color(theme.colors.ink4);
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(("event-caption", caption)));
    match o {
        Orientation::Horizontal => {
            child.horizontal(|ui| {
                ui.add(Label::new(text).truncate());
                ui.add(Label::new(faint).truncate());
            });
        }
        Orientation::Vertical => {
            child.add(Label::new(text).wrap());
            child.add(Label::new(faint).truncate());
        }
    }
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
