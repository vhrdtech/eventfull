//! The XY view page (TL-150): a robot's path beside the timeline over a store of its runs, linked through a
//! `ViewContext`, over a maze grid the page draws as the host's background.

use std::sync::Arc;
use std::time::Duration;

use egui::{Painter, Pos2, Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use eventfull_samples::xy::{POSE_LABELS, PoseStore};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::phosphor::BeamProvider;
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_timeline::xy::{XyFrame, XyLayer, XyView};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::decode::Decoders;
use eventfull_view::series::{SeriesLook, Wrap};
use eventfull_view::xy::{XyChannel, XyTracks, read_path};
use eventfull_view::{LayoutOwned, Selection, ViewContext, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Path beside the timeline",
        group: "Assembly",
        element: "XY view",
        order: 980,
        story: Story {
            problem: "A robot logs its position and heading a thousand times a second. On the timeline the x, y and \
                      heading series are three curves, and where the robot was when a value spiked takes mental \
                      geometry. Another run of the same course is only comparable side by side.",
            setup: "Three runs of a robot driving figure-eights over a maze grid, a minute each at 1 kHz, beside the \
                    timeline of the current run. The XY view draws the current run's path and the other two dimmed \
                    as ghosts; the page draws the grid through the view's transform.",
            try_it: "Hover the path: the timeline shows that time as a dashed line. Click or drag along the path: the \
                     cursor follows, through the crossing on the branch you came along. Move the cursor on the timeline \
                     and the arrow moves. Select two seconds from the cursor to light up their stretch of path. \
                     Wheel to zoom, drag off the path to pan, Fit to see it all. Switch Phosphor on: slow turns and \
                     crossings glow, and a persistence of 1 s leaves a tail behind the cursor.",
            solution: "The view and the timeline share cursor, skim and selection through a ViewContext. The path \
                       keeps a hierarchy of boxes over its samples: a frame draws one point per point of screen it \
                       covers, at most 16 384 a path, and finds the sample under the pointer without a scan. \
                       Phosphor adds the light of each stretch on the GPU, by the time the robot spent there.",
        },
        make: || Box::new(XyPage::new()),
    }
}

/// Runs in the store: the current one and two ghosts.
const RUNS: u32 = 3;
/// Poses per run: a minute at 1 kHz.
const SAMPLES: usize = 60_000;
/// The run's length and the window shown first: one lap.
const RUN: Ticks = Ticks(60_000_000_000);
const LAP: FloatSecs = FloatSecs::of(8.0);
/// The cursor the page starts with.
const CURSOR: Tick = Tick(1_500_000_000);
/// The selection the page's button makes, from the cursor.
const SELECT: Ticks = Ticks(2_000_000_000);
/// The maze's cell, as a micromouse maze's.
const CELL_M: f64 = 0.18;
/// The most grid lines the background draws each way; past them it draws none.
const GRID_LINES_MAX: f64 = 400.0;
/// The most posts the background draws; past them it draws the lines alone.
const POSTS_MAX: i64 = 10_000;
/// The XY view's name in the layout: its look is kept under it.
const XY_VIEW: &str = "path";
/// The XY view's share of the page's width.
const XY_SHARE: f32 = 0.42;

struct XyPage {
    data: Result<Data, String>,
    ghosts_on: bool,
}

/// The store, the context and the two views linked to it.
struct Data {
    pose: PoseStore,
    view: ViewState,
    timeline: Option<Timeline>,
    layout: LayoutOwned,
    xy: XyView,
    ghosts: Vec<XyLayer>,
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl XyPage {
    fn new() -> Self {
        Self { data: Data::new().map_err(|e| e.to_string()), ghosts_on: true }
    }

    fn controls(&mut self, ui: &mut Ui, theme: &Theme, timings: bool) {
        ui.label(
            RichText::new("path: hover, click or drag to put the cursor · wheel: zoom · drag off the path: pan · Fit")
                .font(theme.ui_font())
                .color(theme.colors.ink2),
        );
        let Ok(d) = &mut self.data else { return };
        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.ghosts_on, "other runs as ghosts").changed() {
                d.xy.set_ghosts(if self.ghosts_on { d.ghosts.clone() } else { Vec::new() });
            }
            let from = d.view.cursor().unwrap_or(Tick(0));
            if ui.button("Select 2 s from the cursor").clicked()
                && let Some(span) = TickSpan::new(from, Tick(from.0.saturating_add(SELECT.0)))
            {
                d.view.select(Selection::range_only(span));
            }
            if ui.button("Clear the selection").clicked() {
                d.view.select(Selection::default());
            }
            let cost = d.xy.cost();
            let took = if timings {
                format!(", {:.2} ms", cost.took.as_secs_f64() * 1e3)
            } else {
                String::new()
            };
            let text = format!("paths: {} points at {:.2} pt a step{took}", cost.points, cost.step_px);
            ui.label(RichText::new(text).font(theme.ui_font()).color(theme.colors.ink2));
        });
        if let Some(e) = &d.error {
            ui.label(RichText::new(e).color(theme.colors.error));
        }
    }
}

impl Data {
    fn new() -> Result<Self, Box<dyn core::error::Error>> {
        let pose = PoseStore::new(RUNS, SAMPLES)?;
        let clock = eventfull_samples::ns_clock()?;
        let ctx = ViewContext::new(clock.key());
        let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), LAP)?;
        let mut view = ViewState::new(clock.clone(), window)?;
        view.link(&ctx)?;
        view.set_cursor(Some(CURSOR));
        let [x, y, heading] = pose.tracks.map(XyChannel::of);
        let tracks = XyTracks { x, y, heading: Some(heading) };
        let mut layers = Vec::new();
        for (k, run) in pose.runs.iter().enumerate() {
            let path = read_path(&pose.store, *run, &tracks, clock.key())?;
            let name = if *run == pose.current() {
                format!("run {} (current)", k + 1)
            } else {
                format!("run {}", k + 1)
            };
            layers.push(XyLayer { name, path: Arc::new(path) });
        }
        let current = layers.pop();
        let mut xy = XyView::new(&ctx, &clock);
        xy.set_path(current);
        xy.set_ghosts(layers.clone());
        Ok(Self {
            pose,
            view,
            timeline: None,
            layout: LayoutOwned::new("xy"),
            xy,
            ghosts: layers,
            global: None,
            error: None,
        })
    }
}

impl Page for XyPage {
    fn settle(&self, _timeout: Duration) -> bool {
        match &self.data {
            Ok(d) => super::store::settled(d.timeline.as_ref()),
            Err(_) => true,
        }
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, &g.theme, g.timings);
        let d = match &mut self.data {
            Ok(d) => d,
            Err(e) => {
                ui.label(RichText::new(format!("No pose store: {e}")).color(g.theme.colors.error));
                return;
            }
        };
        let global = view_orientation(g.orientation);
        if d.global != Some(global) {
            d.layout.arrangement.orientation = global;
            d.global = Some(global);
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let split = rect.left() + rect.width() * (1.0 - XY_SHARE);
        let left = Rect::from_min_max(rect.min, pos2(split - 4.0, rect.max.y));
        let right = Rect::from_min_max(pos2(split + 4.0, rect.min.y), rect.max);
        d.view.sync();
        let timeline = d.timeline.get_or_insert_with(|| {
            let mut t = Timeline::new(Arc::clone(&d.pose.store), ui.ctx(), &d.view);
            t.set_decoders(Arc::new(pose_looks()));
            t
        });
        {
            let frame = Frame {
                title: "robot pose",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(RUN.0)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let mut child = ui.new_child(UiBuilder::new().max_rect(left));
            let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
            let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
            d.error = timeline
                .show(&mut child, left, &g.theme, &mut d.view, &mut d.layout, &frame, provider)
                .err()
                .map(|e| e.to_string());
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(right));
        let mut beams = g.lanes.as_ref().map(|l| l.borrow_mut());
        let beams = beams.as_deref_mut().map(|l| l as &mut dyn BeamProvider);
        d.xy.set_look(d.layout.xy_look(XY_VIEW));
        let screen = d.xy.screen_theme(&g.theme, beams.is_some());
        let mut grid = |p: &Painter, f: &XyFrame| maze_grid(p, f, &screen);
        let shown = d.xy.show(&mut child, right, (&g.theme, beams), Some(&mut grid));
        if let Some(look) = shown.look_changed {
            d.layout.set_xy_look(XY_VIEW, look);
        }
        ui.painter()
            .rect_stroke(right, 0.0, Stroke::new(g.theme.sizes.hairline_px, g.theme.colors.line), egui::StrokeKind::Inside);
    }
}

/// The pose's looks on the timeline: x and y in metres, the heading in radians wrapping at ±π (TL-20).
fn pose_looks() -> Decoders {
    let look = |unit: &str, wrap| Arc::new(SeriesLook { unit: unit.to_owned(), wrap, ..SeriesLook::default() });
    let (metres, heading) = (look("m", None), look("rad", Some(Wrap::PlusMinusPi)));
    let [x, y, h] = POSE_LABELS;
    let mut d = Decoders::default();
    d.set_series_looks(Arc::new(move |label: &str| match label {
        l if l == h => Some(Arc::clone(&heading)),
        l if l == x || l == y => Some(Arc::clone(&metres)),
        _ => None,
    }));
    d
}

/// The maze's grid under the paths: lines at each cell edge and a post where they meet, none when too many would show.
fn maze_grid(painter: &Painter, f: &XyFrame, theme: &Theme) {
    let seen = f.visible();
    let cells = |a: f64, b: f64| ((a / CELL_M).floor() as i64, (b / CELL_M).ceil() as i64);
    let (x0, x1) = cells(seen.min[0], seen.max[0]);
    let (y0, y1) = cells(seen.min[1], seen.max[1]);
    if (x1 - x0) as f64 > GRID_LINES_MAX || (y1 - y0) as f64 > GRID_LINES_MAX {
        return;
    }
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.grid);
    let at = |i: i64, j: i64| f.to_screen([i as f64 * CELL_M, j as f64 * CELL_M]);
    for i in x0..=x1 {
        painter.line_segment([at(i, y0), at(i, y1)], stroke);
    }
    for j in y0..=y1 {
        painter.line_segment([at(x0, j), at(x1, j)], stroke);
    }
    let post_px = (f.transform.px_per_unit() * CELL_M * 0.06).clamp(1.0, 4.0) as f32;
    if (x1 - x0) * (y1 - y0) > POSTS_MAX {
        return;
    }
    for i in x0..=x1 {
        for j in y0..=y1 {
            let p: Pos2 = at(i, j);
            painter.rect_filled(Rect::from_center_size(p, vec2(post_px, post_px) * 2.0), 0.0, theme.colors.line);
        }
    }
}
