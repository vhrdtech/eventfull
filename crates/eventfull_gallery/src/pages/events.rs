//! The event row page (E3, frame 2): frame 2's seeded CAN run at its five zooms, and the group glyph board in the
//! three glyphs, each a compact ruler over an event row read from a real store run. The page's switches: the group
//! glyph (OQ1), labels, and the row's thickness. Each panel pans and zooms alone; only the panels in view are laid
//! out.

use std::sync::OnceLock;

use egui::{RichText, Ui, UiBuilder};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{
    BOARD_SPAN_S, CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, frame2_zooms, glyph_board, name_of, run,
};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{cut, events};
use eventfull_view::events::{CategoryBits, CountScale, EventRow, EventRowInput, FlagMasks, FlagTable, GroupGlyph};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{ViewState, Window, WindowError};

use super::panel::{Band, Bands, HeadFit, caption_ui, head_limits, ruler_band, scroll, secs};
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
    /// The glyph board, always in its own glyph.
    Board(GroupGlyph),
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
            ui.label("Group glyph")
                .on_hover_text("How merged items are drawn (OQ1); the board below shows all three");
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
            ui.label("Row");
            for th in Thickness::ALL {
                ui.selectable_value(&mut self.thickness, th, format!("{} pt", th.px(g.orientation)));
            }
        });
        ui.label(RichText::new(self.readout(g.orientation)).font(t.ui_font()).color(t.colors.ink3));
        let err = self.error.map_or_else(String::new, |e| format!("refused: {e}"));
        ui.label(RichText::new(err).font(t.ui_font()).color(t.colors.ink3));
    }

    /// The page's state in one line: "event row · glyph A · full at 10^6 · labels on · row 40 pt · laid out 3 of 8 ·
    /// 2 410 segments read".
    fn readout(&self, o: Orientation) -> String {
        let (laid, read, total) = match &self.panels {
            Ok(p) => {
                let rows: Vec<&EventRow> = p.iter().filter_map(|x| x.row.as_ref().and_then(|r| r.as_ref().ok())).collect();
                (rows.len(), rows.iter().map(|r| r.segments_read).sum::<usize>(), p.len())
            }
            Err(_) => (0, 0, 0),
        };
        format!(
            "event row · glyph {} · full at {} · labels {} · row {} pt · laid out {laid} of {total} · {read} segments read · ruler {} {:.0} pt",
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
                panel.row = None;
                return;
            };
            let (run, glyph) = match panel.data {
                Data::Frame2 => (&samples.frame2, glyph),
                Data::Board(b) => (&samples.board, b),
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

/// Lays out and paints `panel` from `origin`: its ruler, then its row in `glyph` on `scale`; pans and zooms it by the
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
    panel.row = Some(row(painter, theme, &band, run, look, vo));
    if let Some(Ok(r)) = &panel.row {
        cut::show(ui, &events::paint(painter, band.body, vo, theme, r));
    }
    Ok(())
}

/// The event row of `run` over `band`, in a glyph, with or without labels.
fn row(
    painter: &egui::Painter,
    theme: &Theme,
    band: &Band,
    run: &EventsRun,
    (glyph, scale, labels): (GroupGlyph, CountScale, bool),
    vo: eventfull_view::Orientation,
) -> Result<EventRow, String> {
    let body = band.body;
    let reads = run.reads().map_err(|e| e.to_string())?;
    let item_look = |ordinal: u64, _: u32| name_of(&reads, ordinal).map_or_else(|_| Vec::new(), |n| n.labels);
    let width = events::label_width(painter, theme);
    let across_px = f64::from(match vo {
        eventfull_view::Orientation::Horizontal => body.height(),
        eventfull_view::Orientation::Vertical => body.width(),
    });
    let input = EventRowInput {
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
        explain: false,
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
