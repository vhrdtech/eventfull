//! Every tube and every grid of the XY view (TL-355) and every screen it draws on (TL-361) on both themes, each a small
//! view of its own.

use std::sync::Arc;

use egui::{Rect, RichText, Sense, Ui, UiBuilder, pos2, vec2};
use eventfull_time::{Clock, Tick};
use eventfull_timeline::phosphor::BeamProvider;
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::xy::{XyLayer, XyView};
use eventfull_view::ViewContext;
use eventfull_view::xy::{XyGrid, XyGridLook, XyLook, XyModulation, XyPath, XyScreen, XyStyle, XyTube};
use exact_units::Nanos;

use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Tubes and grids",
        group: "Assembly",
        element: "XY view",
        order: 981,
        story: Story {
            problem: "One green light on an empty ground suits few signals. A radar's slow sweep wants an afterglow, a \
                      photograph a short blue flash, and IQ data a grid that shows amplitude and phase. And a real screen is \
                      neither black nor flat.",
            setup: "Every tube draws the same spiral, a lap in the time it glows, so its tail is a lap long. Then \
                    every screen has a tube seen on it, at half its glass, and every grid a path it suits. The left half \
                    is the dark theme, the right half the light one.",
            try_it: "Wheel to zoom and drag to pan in any of them: grid lines stay sharp and labels move with their \
                     lines. Compare P7's blue head with its yellow-green tail. On the page before, the menus at the \
                     view's upper right choose among them.",
            solution: "A tube's light needs a dark ground, so a tube brings its dark screen on the light theme too; the \
                       path's own colour stays ink on the theme's ground. On a chosen screen light and inks move \
                       towards white or black until they are readable. A grid is laid out for the frame, each line on \
                       whole pixels.",
        },
        make: || Box::new(TubesPage::new()),
    }
}

/// Views in a row of one theme's half: as many as leave each tall enough for its grid.
const COLUMNS: usize = 5;
/// A caption's height, and the gap between two views.
const CAPTION_PX: f32 = 16.0;
const GAP_PX: f32 = 4.0;
/// Laps of the spiral and samples a lap.
const LAPS: u32 = 4;
const LAP_SAMPLES: u32 = 720;
/// The time a lap takes where no tube says how long it glows.
const OWN_GLOW: Nanos<u64> = Nanos::new(20_000_000);
/// Symbols of the constellation's path, the samples it rests on each and those between two.
const SYMBOLS: usize = 160;
const REST: usize = 12;
const HOP: usize = 6;

/// A small view and what it shows.
struct Cell {
    name: String,
    about: &'static str,
    xy: XyView,
}

struct TubesPage {
    /// The cells of the dark theme, then of the light one.
    halves: Result<[Vec<Cell>; 2], String>,
}

impl TubesPage {
    fn new() -> Self {
        let halves = || -> Result<_, Box<dyn core::error::Error>> {
            let clock = eventfull_samples::ns_clock()?;
            Ok([cells(&clock)?, cells(&clock)?])
        };
        Self { halves: halves().map_err(|e| e.to_string()) }
    }
}

/// A view of every tube, of every screen, then of every grid.
fn cells(clock: &Clock) -> Result<Vec<Cell>, Box<dyn core::error::Error>> {
    let ctx = ViewContext::new(clock.key());
    let cell = |name: &str, about, path, look| {
        let mut xy = XyView::new(&ctx, clock);
        xy.set_units("V", "V");
        xy.set_path(Some(XyLayer { name: name.to_owned(), path: Arc::new(path) }));
        xy.set_look(look);
        xy.set_controls(false);
        Cell { name: name.to_owned(), about, xy }
    };
    let mut out = Vec::new();
    for tube in XyTube::ALL {
        let glow = tube.persistence().unwrap_or(OWN_GLOW);
        let look = XyLook {
            style: XyStyle::Phosphor,
            persistence: Some(glow),
            ..XyLook::default().with_tube(tube)
        };
        out.push(cell(tube.name(), tube.used_in(), spiral(glow)?, look));
    }
    for screen in XyScreen::ALL.into_iter().filter(|s| *s != XyScreen::AsTube) {
        let tube = tube_of(screen);
        let look = XyLook {
            style: XyStyle::Phosphor,
            persistence: None,
            screen,
            glass: 50,
            ..XyLook::default().with_tube(tube).with_grid(XyGrid::Scope)
        };
        out.push(cell(screen.name(), screen.used_in(), spiral(OWN_GLOW)?, look));
    }
    for grid in XyGrid::ALL.into_iter().filter(|g| *g != XyGrid::None) {
        let look = XyLook::default().with_grid(grid);
        let look = XyLook {
            grid: XyGridLook { modulation: XyModulation::Qam16, ..look.grid },
            ..look
        };
        let path = if grid == XyGrid::Constellation {
            symbols()?
        } else {
            spiral(OWN_GLOW)?
        };
        out.push(cell(grid.name(), grid.about(), path, look));
    }
    Ok(out)
}

/// A tube that was seen on `screen`.
fn tube_of(screen: XyScreen) -> XyTube {
    match screen {
        XyScreen::Amber | XyScreen::P7 => XyTube::P7,
        XyScreen::P11 => XyTube::P11,
        XyScreen::P4 => XyTube::P4,
        _ => XyTube::P31,
    }
}

/// A spiral about the origin, a lap in `lap`, its radius rippled.
fn spiral(lap: Nanos<u64>) -> Result<XyPath, Box<dyn core::error::Error>> {
    let step = i64::try_from(lap.get())? / i64::from(LAP_SAMPLES);
    let mut path = XyPath::new(false);
    for k in 0..LAPS * LAP_SAMPLES {
        let turns = f64::from(k) / f64::from(LAP_SAMPLES);
        let angle = turns * core::f64::consts::TAU;
        let r = 0.3 + 0.2 * turns + 0.03 * (angle * 9.0).sin();
        path.push(Tick(i64::from(k) * step), r * angle.cos(), r * angle.sin(), None)?;
    }
    Ok(path)
}

/// A 16-QAM signal of 1.2 V that rests on one symbol after another, a little off each.
fn symbols() -> Result<XyPath, Box<dyn core::error::Error>> {
    let ideal = XyModulation::Qam16.points();
    // triangular numbers meet every one of sixteen
    let at = |k: usize| {
        let p = ideal.get(k * (k + 1) / 2 % ideal.len()).copied().unwrap_or_default();
        let off = (k as f64 * 2.4).sin_cos();
        [p[0] * 1.2 + 0.05 * off.0, p[1] * 1.2 + 0.05 * off.1]
    };
    let mut path = XyPath::new(false);
    for i in 0..SYMBOLS * (REST + HOP) {
        let (k, within) = (i / (REST + HOP), i % (REST + HOP));
        let ([x0, y0], [x1, y1]) = (at(k), at(k + 1));
        let gone = within.saturating_sub(REST) as f64 / HOP as f64;
        let along = |from: f64, to: f64| from + (to - from) * gone;
        path.push(Tick(i64::try_from(i)? * 1000), along(x0, x1), along(y0, y1), None)?;
    }
    Ok(path)
}

impl Page for TubesPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let halves = match &mut self.halves {
            Ok(h) => h,
            Err(e) => {
                ui.label(RichText::new(format!("No paths: {e}")).color(g.theme.colors.error));
                return;
            }
        };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let middle = rect.center().x;
        let sides = [
            Rect::from_min_max(rect.min, pos2(middle, rect.max.y)),
            Rect::from_min_max(pos2(middle, rect.min.y), rect.max),
        ];
        let mut lanes = g.lanes.as_ref().map(|l| l.borrow_mut());
        for ((mode, side), cells) in [Mode::Dark, Mode::Light].into_iter().zip(sides).zip(halves) {
            // the sizes of the page's own theme, the colours of this half's
            let theme = Theme { mode, colors: Theme::of(mode).colors, ..g.theme };
            ui.painter().rect_filled(side, 0.0, theme.colors.bg);
            let rows = cells.len().div_ceil(COLUMNS).max(1);
            let size = vec2(side.width() / COLUMNS as f32, side.height() / rows as f32);
            for (k, cell) in cells.iter_mut().enumerate() {
                let min = side.min + vec2((k % COLUMNS) as f32 * size.x, (k / COLUMNS) as f32 * size.y);
                let place = Rect::from_min_size(min, size).shrink(GAP_PX / 2.0);
                let beams = lanes.as_deref_mut().map(|l| l as &mut dyn BeamProvider);
                let mut child = ui.new_child(UiBuilder::new().id_salt((mode == Mode::Dark, k)).max_rect(place));
                show(&mut child, place, &theme, cell, beams);
            }
        }
    }
}

/// One view under its name; what the name means on hover.
fn show(ui: &mut Ui, place: Rect, theme: &Theme, cell: &mut Cell, beams: Option<&mut dyn BeamProvider>) {
    let (caption, view) = place.split_top_bottom_at_y(place.top() + CAPTION_PX);
    if view.height() <= 0.0 {
        return;
    }
    let text = RichText::new(&cell.name).font(theme.ui_font()).color(theme.colors.ink);
    ui.put(caption, egui::Label::new(text).truncate()).on_hover_text(cell.about);
    cell.xy.show(ui, view, (theme, beams), None);
}
