//! Inspired by: https://github.com/EmbarkStudios/puffin.git

use std::ops::Range;

use egui::{
    pos2, remap_clamp, Align2, Color32, FontId, Frame, Id, LayerId, PointerButton, Rect, Response,
    Rgba, ScrollArea, Sense, Shape, Stroke, TextStyle, Ui,
};
use eventfull_core::segmentation::Segment;
use eventfull_core::{Duration, Instant, Timeline};
use human_repr::HumanDuration;
use serde::{Deserialize, Serialize};
use tracing::{debug, trace};

pub struct TimelineView {
    // pub options: Options,
    frame_number: u32,
}

impl Default for TimelineView {
    fn default() -> Self {
        TimelineView { frame_number: 0 }
    }
}

const ERROR_COLOR: Color32 = Color32::RED;
const HOVER_COLOR: Rgba = Rgba::from_rgb(0.8, 0.8, 0.8);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
// #[cfg_attr(feature = "serde", serde(default))]
pub struct TimelineOptions {
    // --------------------
    // View:
    /// Controls zoom
    pub canvas_width_ns: f64,

    /// How much we have panned sideways:
    pub sideways_pan_in_points: f64,

    // --------------------
    // Visuals:
    /// Events shorter than this many points aren't painted
    pub cull_width: f32,
    /// Draw each item with at least this width (only makes sense if [`Self::cull_width`] is 0)
    pub min_width: f32,

    pub rect_height: f32,
    pub spacing: f32,
    pub rounding: f32,

    pub frame_list_height: f32,
    /// Distance between subsequent frames in the frame view.
    pub frame_width: f32,

    /// Aggregate child scopes with the same id?
    pub merge_scopes: bool,

    /// Set when user clicks a scope.
    /// First part is `now()`, second is range.
    zoom_to_relative_ns_range: Option<(f64, (i64, i64))>,
}

impl Default for TimelineOptions {
    fn default() -> Self {
        Self {
            canvas_width_ns: 0.0,
            sideways_pan_in_points: 0.0,

            // cull_width: 0.5, // save some CPU?
            cull_width: 0.0, // no culling
            min_width: 1.0,

            rect_height: 16.0,
            spacing: 4.0,
            rounding: 4.0,

            frame_list_height: 48.0,
            frame_width: 10.,

            merge_scopes: false, // off, because it really only works well for single-threaded profiling

            zoom_to_relative_ns_range: None,
        }
    }
}

/// Context for painting a frame.
struct Info {
    ctx: egui::Context,
    /// Bounding box of canvas in points:
    canvas: Rect,
    /// Interaction with the profiler canvas
    response: Response,
    painter: egui::Painter,
    text_height: f32,
    /// Time of first event
    start_ns: i64,
    /// Time of last event
    stop_ns: i64,
    /// How many frames we are viewing
    // num_frames: usize,
    /// LayerId to use as parent for tooltips
    layer_id: LayerId,

    font_id: FontId,
    // scope_collection: &'a ScopeCollection,
}

impl Info {
    // fn point_from_ns(&self, options: &Options, ns: i64) -> f32 {
    //     self.canvas.min.x
    //         + options.sideways_pan_in_points
    //         + self.canvas.width() * ((ns - self.start_ns) as f32) / options.canvas_width_ns
    // }
    //
    fn point_from_ns(&self, options: &TimelineOptions, ns: i64) -> f64 {
        let canvas_min_x = self.canvas.min.x as f64;
        let sideways_pan_pt = options.sideways_pan_in_points;
        let canvas_width = self.canvas.width() as f64;
        let pt = canvas_min_x
            + sideways_pan_pt
            + canvas_width * ((ns - self.start_ns) as f64) / options.canvas_width_ns;
        pt
        // pt as f32
    }
    // fn point_from_ns(&self, options: &Options, ns: u64) -> f32 {
    //     self.canvas.min.x
    //         + options.sideways_pan_in_points
    //         + self.canvas.width() * ((ns - self.start_ns) as f32) / options.canvas_width_ns
    // }
}

impl TimelineOptions {
    fn span_ns(&self, info: &Info) -> Range<Instant> {
        let ns_per_pt = self.canvas_width_ns / info.canvas.width() as f64;
        let t1 = (ns_per_pt * (-self.sideways_pan_in_points)) as i64;
        let t2 = t1 + self.canvas_width_ns as i64;
        Instant(t1)..Instant(t2)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PaintResult {
    Culled,
    Hovered,
    Normal,
}

impl TimelineView {
    pub fn new() -> Self {
        Self {
            // options: Default::default(),
            frame_number: 0,
        }
    }

    pub fn ui(&mut self, timeline: &mut Timeline, options: &mut TimelineOptions, ui: &mut Ui) {
        timeline.process_events();

        Frame::dark_canvas(ui.style()).show(ui, |ui| {
            ui.visuals_mut().clip_rect_margin = 0.0;

            let available_height = ui.max_rect().bottom() - ui.min_rect().bottom();
            ScrollArea::vertical().show_viewport(ui, |ui, viewport| {
                let mut canvas = ui.available_rect_before_wrap();
                canvas.max.y = f32::INFINITY;
                let response = ui.interact(canvas, ui.id().with("canvas"), Sense::click_and_drag());

                // let (min_ns, max_ns) = if self.options.merge_scopes {
                //     frames.merged_range_ns
                // } else {
                //     frames.raw_range_ns
                // };
                let min_ns = 0i64;
                let max_ns = 1_000_000;

                let info = Info {
                    ctx: ui.ctx().clone(),
                    canvas,
                    response,
                    painter: ui.painter_at(canvas),
                    text_height: 15.0, // TODO
                    start_ns: 0,
                    stop_ns: 1_000_000,
                    // num_frames: frames.frames.len(),
                    layer_id: ui.layer_id(),
                    font_id: TextStyle::Body.resolve(ui.style()),
                    // scope_collection,
                };

                if self.frame_number % 6 == 0 {
                    // trace!("viewport: {viewport}");
                    trace!("sideways_pan: {}", options.sideways_pan_in_points);
                    trace!("canvas width: {}", info.canvas.width());
                    trace!("canvas_width_ns: {}", options.canvas_width_ns);
                    trace!("canvas min x: {}", info.canvas.min.x);
                    let range = options.span_ns(&info);
                    trace!(
                        "span ms: {} .. {}",
                        (range.start.0 as f32) / 1e6,
                        (range.end.0 as f32) / 1e6
                    );
                    // trace!("zoom_delta_2d: {:?}", ui.input(|i| i.multi_touch()));
                }
                //
                // if reset_view {
                //     options.zoom_to_relative_ns_range = Some((
                //         info.ctx.input(|i| i.time),
                //         (0, info.stop_ns - info.start_ns),
                //     ));
                // }

                interact_with_canvas(options, &info.response, &info);

                let where_to_put_timeline = info.painter.add(Shape::Noop);

                let paint_start = std::time::Instant::now();
                let max_y = ui_canvas(options, &info, timeline, (min_ns, max_ns));
                let _paint_took = std::time::Instant::now() - paint_start;
                // trace!("paint took: {}ms", _paint_took.as_millis());

                let mut used_rect = canvas;
                used_rect.max.y = max_y;

                // Fill out space that we don't use so that the `ScrollArea` doesn't collapse in height:
                used_rect.max.y = used_rect.max.y.max(used_rect.min.y + available_height);

                let timeline = paint_timeline(&info, used_rect, &options, min_ns);
                info.painter
                    .set(where_to_put_timeline, Shape::Vec(timeline));

                ui.allocate_rect(used_rect, Sense::hover());
            });
        });
    }
}

fn interact_with_canvas(options: &mut TimelineOptions, response: &Response, info: &Info) {
    if response.drag_delta().x != 0.0 {
        options.sideways_pan_in_points += response.drag_delta().x as f64;
        options.zoom_to_relative_ns_range = None;
    }

    if response.hovered() {
        // Sideways pan with e.g. a touch pad:
        if info.ctx.input(|i| i.smooth_scroll_delta.x != 0.0) {
            options.sideways_pan_in_points += info.ctx.input(|i| i.smooth_scroll_delta.x as f64);
            options.zoom_to_relative_ns_range = None;
        }

        let mut zoom_factor = info.ctx.input(|i| i.zoom_delta_2d().x as f64);

        if response.dragged_by(PointerButton::Secondary) {
            zoom_factor *= (response.drag_delta().y as f64 * 0.01).exp();
        }

        if zoom_factor != 1.0 {
            options.canvas_width_ns /= zoom_factor;

            if let Some(mouse_pos) = response.hover_pos() {
                let zoom_center = (mouse_pos.x - info.canvas.min.x) as f64;
                options.sideways_pan_in_points =
                    (options.sideways_pan_in_points - zoom_center) * zoom_factor + zoom_center;
            }
            options.zoom_to_relative_ns_range = None;
        }
    }

    if response.double_clicked() {
        // Reset view
        options.zoom_to_relative_ns_range = Some((
            info.ctx.input(|i| i.time),
            (0, info.stop_ns - info.start_ns),
        ));
    }

    // if let Some((start_time, (start_ns, end_ns))) = options.zoom_to_relative_ns_range {
    //     const ZOOM_DURATION: f32 = 0.75;
    //     let t = (info.ctx.input(|i| i.time - start_time) as f32 / ZOOM_DURATION).min(1.0);
    //
    //     let canvas_width = response.rect.width();
    //
    //     let target_canvas_width_ns = (end_ns - start_ns) as f32;
    //     let target_pan_in_points = -canvas_width * start_ns as f32 / target_canvas_width_ns;
    //
    //     options.canvas_width_ns = lerp(
    //         options.canvas_width_ns.recip()..=target_canvas_width_ns.recip(),
    //         t,
    //     )
    //         .recip();
    //     options.sideways_pan_in_points =
    //         lerp(options.sideways_pan_in_points..=target_pan_in_points, t);
    //
    //     if t >= 1.0 {
    //         options.zoom_to_relative_ns_range = None;
    //     }
    //
    //     info.ctx.request_repaint();
    // }
}

fn ui_canvas(
    options: &mut TimelineOptions,
    info: &Info,
    timeline: &Timeline,
    (min_ns, max_ns): (i64, i64),
) -> f32 {
    if options.canvas_width_ns <= 0.0 {
        options.canvas_width_ns = (max_ns - min_ns) as f64;
        options.zoom_to_relative_ns_range = None;
    }

    let visible_range = options.span_ns(info);
    let ns_per_pt = (visible_range.end - visible_range.start).0 as f32 / info.canvas.width();
    let minimum_width = Duration((ns_per_pt * 2.0) as u64);
    // let minimum_width = Duration(10_000_000);

    // We paint the threads top-down
    let mut cursor_y = info.canvas.top();
    cursor_y += info.text_height; // Leave room for time labels

    // let threads = frames.threads.keys().cloned().collect();
    // let threads = options.sorting.sort(threads);
    for track_id in timeline.tracks() {
        // Visual separator between tracks:
        cursor_y += 2.0;

        cursor_y += info.text_height; // ?

        // TODO: Do not paint tracks that are not visible
        // TODO: Do not paint events that are not visible
        if let Some(track) = timeline.get(track_id) {
            let track = track.blocking_read();
            // for (range, event) in track.iter(visible_range.clone()) {
            //     paint_event(info, options, range, event, 0, cursor_y);
            // }
            for segment in track.segmented_iter(minimum_width, visible_range.clone()) {
                let _ = paint_event(info, options, segment, 0, cursor_y);
            }
        }

        // let max_depth = frames.threads[&thread_info].max_depth;
        // let max_depth = 10;
        // cursor_y += max_depth as f32 * (options.rect_height + options.spacing);
        // }
        // cursor_y += info.text_height; // Extra spacing between threads
    }

    // for thread_info in 0..20 {
    // let thread_visualization = options
    //     .flamegraph_threads
    //     .entry(thread_info.name.clone())
    //     .or_default();
    //
    // if !thread_visualization.flamegraph_show {
    //     continue;
    // }

    // let text_pos = pos2(info.canvas.min.x, cursor_y);

    // paint_thread_info(
    //     info,
    //     &thread_info,
    //     text_pos,
    //     &mut thread_visualization.flamegraph_collapse,
    // );

    // draw on top of thread info background:
    // info.painter.line_segment(
    //     [
    //         pos2(info.canvas.min.x, line_y),
    //         pos2(info.canvas.max.x, line_y),
    //     ],
    //     Stroke::new(1.0, Rgba::from_white_alpha(0.5)),
    // );

    // if !thread_visualization.flamegraph_collapse {
    // let mut paint_streams = || -> Result<()> {
    // if options.merge_scopes {
    //     for merge in &frames.threads[&thread_info].merged_scopes {
    //         paint_merge_scope(info, options, 0, merge, 0, cursor_y);
    //     }
    // } else {
    //     for stream_info in &frames.threads[&thread_info].streams {
    //         let top_scopes = Reader::from_start(&stream_info.stream).read_top_scopes()?;
    // for scope in 1..500 {
    //     paint_track(info, options, (), scope, 0, cursor_y);
    // }
    // }
    // }
    //     Ok(())
    // };

    // if let Err(err) = paint_streams() {
    //     let text = format!("Profiler stream error: {err:?}");
    //     info.painter.text(
    //         pos2(info.canvas.min.x, cursor_y),
    //         Align2::LEFT_TOP,
    //         text,
    //         info.font_id.clone(),
    //         ERROR_COLOR,
    //     );
    // }

    // }

    cursor_y
}

fn paint_event(
    info: &Info,
    options: &mut TimelineOptions,
    // range: Range<Instant>,
    // event: &eventfull_core::Event,
    segment: Segment,
    depth: usize,
    min_y: f32,
) -> Result<PaintResult, &'static str> {
    let top_y = min_y + (depth as f32) * (options.rect_height + options.spacing);

    // let start = range.start.0;
    // let stop = range.end.0;
    let result = paint_event_inner(info, options, segment.clone(), top_y);

    if result != PaintResult::Culled {
        // let mut num_children = 0;
        // for child_scope in Reader::with_offset(stream, scope.child_begin_position)? {
        //     paint_scope(info, options, stream, &child_scope?, depth + 1, min_y)?;
        //     num_children += 1;
        // }

        if result == PaintResult::Hovered {
            // let Some(scope_details) = info.scope_collection.fetch_by_id(&scope.id) else {
            //     return Ok(PaintResult::Culled);
            // };
            egui::show_tooltip_at_pointer(
                &info.ctx,
                info.layer_id,
                Id::new("puffin_profiler_tooltip"),
                |ui| {
                    // paint_scope_details(ui, scope.id, scope.record.data, scope_details);
                    //
                    // ui.monospace(format!(
                    //     "duration: {:7.3} ms",
                    //     to_ms(scope.record.duration_ns)
                    // ));
                    // ui.monospace(format!("children: {num_children:3}"));
                    let text = match segment {
                        Segment::Single { .. } => "Event: single",
                        Segment::Group { .. } => "Event: group",
                    };
                    ui.monospace(text);
                },
            );
        }
    }

    Ok(result)
}

fn paint_event_inner(
    info: &Info,
    options: &mut TimelineOptions,
    // range: Range<Instant>,
    // event: &eventfull_core::Event,
    segment: Segment,
    top_y: f32,
) -> PaintResult {
    // let start_x = info.point_from_ns(options, scope_data.start_ns);
    // let stop_x = info.point_from_ns(options, scope_data.stop_ns());
    let range = segment.range();
    let start_x = info.point_from_ns(options, range.start().0);
    let stop_x = info.point_from_ns(options, range.end().0);

    if (info.canvas.max.x as f64) < start_x
        || stop_x < (info.canvas.min.x as f64)
        || stop_x - start_x < (options.cull_width as f64)
    {
        return PaintResult::Culled;
    }

    let bottom_y = top_y + options.rect_height;

    let rect = Rect::from_min_max(pos2(start_x as f32, top_y), pos2(stop_x as f32, bottom_y));

    let is_hovered = if let Some(mouse_pos) = info.response.hover_pos() {
        rect.contains(mouse_pos)
    } else {
        false
    };

    // let Some(scope_details) = info.scope_collection.fetch_by_id(&scope_id) else {
    //     return PaintResult::Culled;
    // };

    if info.response.double_clicked() {
        if let Some(mouse_pos) = info.response.interact_pointer_pos() {
            if rect.contains(mouse_pos) {
                // options
                //     .scope_name_filter
                //     .set_filter(scope_details.name().to_string());
                debug!("Set filter");
            }
        }
    } else if is_hovered && info.response.clicked() {
        // options.zoom_to_relative_ns_range = Some((
        //     info.ctx.input(|i| i.time),
        //     (
        //         scope_data.start_ns - info.start_ns,
        //         scope_data.stop_ns() - info.start_ns,
        //     ),
        // ));
        debug!("Highlight one");
    }

    let rect_color = if is_hovered {
        HOVER_COLOR
    } else {
        if matches!(segment, Segment::Single { .. }) {
            Rgba::from(Color32::RED)
        } else {
            // color_from_duration(scope_data.duration_ns)
            color_from_duration((range.end().0 - range.start().0) as u64)
        }
    };

    let min_width = options.min_width;

    // if !options.scope_name_filter.is_empty() {
    //     if options.scope_name_filter.include(scope_details.name()) {
    //         // keep full opacity
    //         min_width *= 2.0; // make it more visible even when thin
    //     } else {
    //         // fade to highlight others
    //         rect_color = lerp(Rgba::BLACK..=rect_color, 0.075);
    //     }
    // }

    if rect.width() <= min_width {
        // faster to draw it as a thin line
        info.painter.line_segment(
            [rect.center_top(), rect.center_bottom()],
            Stroke::new(min_width, rect_color),
        );
    } else {
        info.painter.rect_filled(rect, options.rounding, rect_color);
    }

    let wide_enough_for_text = stop_x - start_x > 32.0;
    if wide_enough_for_text {
        let painter = info.painter.with_clip_rect(rect.intersect(info.canvas));

        // let scope_name = scope_details.name();

        // let duration_ms = to_ms(scope_data.duration_ns);
        let text = match segment {
            Segment::Single { range, .. } => {
                format!("E: start: {} stop: {}", range.start().0, range.end().0)
            }
            Segment::Group { range, count, .. } => {
                format!(
                    "G: start: {} stop: {} count: {:?}",
                    range.start().0,
                    range.end().0,
                    count
                )
            }
        };
        let pos = pos2(
            start_x as f32 + 4.0,
            top_y + 0.5 * (options.rect_height - info.text_height),
        );
        let pos = painter.round_pos_to_pixels(pos);
        const TEXT_COLOR: Color32 = Color32::BLACK;
        painter.text(
            pos,
            Align2::LEFT_TOP,
            text,
            info.font_id.clone(),
            TEXT_COLOR,
        );
    }

    if is_hovered {
        PaintResult::Hovered
    } else {
        PaintResult::Normal
    }
}

fn paint_timeline(
    info: &Info,
    canvas: Rect,
    options: &TimelineOptions,
    start_ns: i64,
) -> Vec<Shape> {
    let mut shapes = vec![];

    if options.canvas_width_ns <= 0.0 {
        return shapes;
    }

    // let alpha_multiplier = if options.scope_name_filter.is_empty() {
    //     0.3
    // } else {
    //     0.1
    // };
    let alpha_multiplier = 0.3;

    // We show all measurements relative to start_ns

    let max_lines = canvas.width() as f64 / 4.0;
    // let mut grid_spacing_ns = (options.grid_spacing_micros * 1_000.) as i64;
    let mut grid_spacing_ns = 1;
    trace!("\n* max_lines: {max_lines}, grid_spacing_ns: {grid_spacing_ns}");
    while options.canvas_width_ns / (grid_spacing_ns as f64) > max_lines {
        grid_spacing_ns *= 10;
    }

    // We fade in lines as we zoom in:
    let num_tiny_lines = options.canvas_width_ns / (grid_spacing_ns as f64);
    let zoom_factor = remap_clamp(num_tiny_lines, (0.1 * max_lines)..=max_lines, 1.0..=0.0);
    let zoom_factor = zoom_factor * zoom_factor;
    let big_alpha = remap_clamp(zoom_factor, 0.0..=1.0, 0.5..=1.0);
    let medium_alpha = remap_clamp(zoom_factor, 0.0..=1.0, 0.1..=0.5);
    let tiny_alpha = remap_clamp(zoom_factor, 0.0..=1.0, 0.0..=0.1);

    trace!("* grid_spacing_ns adj: {grid_spacing_ns}, num_tiny_lines: {num_tiny_lines}");
    // trace!("* zoom_factor: {zoom_factor}, big_alpha: {big_alpha}, medium_alpha: {medium_alpha}, tiny_alpha: {tiny_alpha}");

    let mut grid_ns = 0i64;

    // let mut i = 0;
    let mut iters = 0;
    loop {
        let line_x = info.point_from_ns(options, start_ns + grid_ns);
        // if i < 5 {
        //     trace!("line_x: {line_x}");
        //     i += 1;
        // }
        if line_x > canvas.max.x as f64 {
            break;
        }

        if canvas.min.x as f64 <= line_x {
            let big_line = grid_ns % (grid_spacing_ns * 100) == 0;
            let medium_line = grid_ns % (grid_spacing_ns * 10) == 0;

            let line_alpha = if big_line {
                big_alpha
            } else if medium_line {
                medium_alpha
            } else {
                tiny_alpha
            };

            shapes.push(Shape::line_segment(
                [
                    pos2(line_x as f32, canvas.min.y),
                    pos2(line_x as f32, canvas.max.y),
                ],
                Stroke::new(
                    1.0,
                    Rgba::from_white_alpha((line_alpha * alpha_multiplier) as f32),
                ),
            ));

            let text_alpha = if big_line {
                medium_alpha
            } else if medium_line {
                tiny_alpha
            } else {
                0.0
            };

            if text_alpha > 0.0 {
                let text = grid_text(grid_ns);
                let text_x = line_x + 4.0;
                let text_color = Rgba::from_white_alpha((text_alpha as f32 * 2.0).min(1.0)).into();

                info.painter.fonts(|f| {
                    // Text at top:
                    shapes.push(Shape::text(
                        f,
                        pos2(text_x as f32, canvas.min.y),
                        Align2::LEFT_TOP,
                        &text,
                        info.font_id.clone(),
                        text_color,
                    ));
                });

                info.painter.fonts(|f| {
                    // Text at bottom:
                    shapes.push(Shape::text(
                        f,
                        pos2(text_x as f32, canvas.max.y - info.text_height),
                        Align2::LEFT_TOP,
                        &text,
                        info.font_id.clone(),
                        text_color,
                    ));
                });
            }
        }

        grid_ns += grid_spacing_ns;
        iters += 1;
    }
    trace!("* iters: {iters}, shapes: {}", shapes.len());

    shapes
}

fn grid_text(grid_ns: i64) -> String {
    let human_readable = std::time::Duration::from_nanos(grid_ns as u64)
        .human_duration()
        .to_string();
    human_readable
    // let grid_ms = grid_ns as f64 * 1e-6;
    // if grid_ns % 1_000_000 == 0 {
    //     format!("{grid_ms:.0} ms")
    // } else if grid_ns % 100_000 == 0 {
    //     // format!("{grid_ms:.1} ms")
    //     format!("{}.{} ms", grid_ns / 1_000_000, grid_ns % 1_000_000)
    // } else if grid_ns % 10_000 == 0 {
    //     format!("{grid_ms:.2} ms")
    // } else if grid_ns % 1_000 == 0 {
    //     format!("{} us", grid_ns / 1_000)
    // } else if grid_ns % 100 == 0 {
    //     format!("{} ns", grid_ns / 100)
    // } else {
    //     format!("C")
    // }
}

fn color_from_duration(ns: u64) -> Rgba {
    let ms = (ns / 1_000_000) as f32;
    // Brighter = more time.
    // So we start with dark colors (blue) and later bright colors (green).
    let b = remap_clamp(ms, 0.0..=5.0, 1.0..=0.3);
    let r = remap_clamp(ms, 0.0..=10.0, 0.5..=0.8);
    let g = remap_clamp(ms, 10.0..=33.0, 0.1..=0.8);
    let a = 0.9;
    Rgba::from_rgb(r, g, b) * a
}
