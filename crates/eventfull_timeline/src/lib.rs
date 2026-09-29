//! Inspired by: https://github.com/EmbarkStudios/puffin.git

pub mod colorizer;
pub use colorizer::GenericTrackFlags;

use std::any::Any;
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};

use egui::emath::GuiRounding;
use egui::{
    Align2, Color32, FontId, Frame, Id, Label, LayerId, Painter, PointerButton, PopupAnchor, Pos2, Rect, Response, Rgba, ScrollArea, Sense,
    Shape, Stroke, TextStyle, TextWrapMode, Ui, Vec2, pos2, remap_clamp,
};
use eventfull_core::segmentation::Segment;
use eventfull_core::track::TrackIter;
use eventfull_core::ty::BinaryFormat;
use eventfull_core::{Duration, Instant, Timeline, Track, TrackId, Ty};
use human_repr::HumanDuration;
use serde::{Deserialize, Serialize};
use tracing::{debug, error, trace};

pub struct TimelineView {
    tracks: Vec<TrackId>,
    // pub options: Options,
    frame_number: u32,
    _panel_expanded: bool,

    last_range: Option<Range<Instant>>,
    paint_took: Option<core::time::Duration>,
    window_size: Duration,

    // TODO: retire old decoders and use user type id
    tooltip_decoders: HashMap<BinaryFormat, TooltipDecoder>,
    event_decoders: HashMap<BinaryFormat, EventDecoder>,
    colorizers: HashMap<BinaryFormat, Colorizer>,

    colorizers_new: HashMap<&'static str, Colorizer>,
}

pub type TooltipDecoder =
    fn(range: RangeInclusive<Instant>, bytes: &[u8], flags: u32, user_data: &Option<Box<dyn Any + Send + Sync>>, ui: &mut Ui);
pub type EventDecoder = fn(
    range: RangeInclusive<Instant>,
    bytes: &[u8],
    flags: u32,
    user_data: &Option<Box<dyn Any + Send + Sync>>,
    painter: &Painter,
    pos: Pos2,
    font_id: FontId,
);
pub type Colorizer = fn(bytes: Option<&[u8]>, flags: u32, user_data: &Option<Box<dyn Any + Send + Sync>>) -> Color32;

impl Default for TimelineView {
    fn default() -> Self {
        TimelineView {
            tracks: vec![],
            frame_number: 0,
            _panel_expanded: true,

            last_range: None,
            paint_took: None,
            window_size: Duration::ns(0),
            tooltip_decoders: Default::default(),
            event_decoders: Default::default(),
            colorizers: Default::default(),
            colorizers_new: Default::default(),
        }
    }
}

// const ERROR_COLOR: Color32 = Color32::RED;
// const HOVER_COLOR: Rgba = Rgba::from_rgb(0.8, 0.8, 0.8);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
// #[cfg_attr(feature = "serde", serde(default))]
pub struct TimelineOptions {
    /// Controls zoom
    pub canvas_width_ns: f64,

    /// How much we have panned sideways:
    pub sideways_pan_points: f64,

    /// Events shorter than this many points aren't painted
    pub cull_width: f32,
    /// Draw each item with at least this width (only makes sense if [`Self::cull_width`] is 0)
    pub min_width: f32,

    pub rect_height: f32,
    pub spacing: f32,
    pub rounding: f32,

    pub frame_list_height: f32,
    /// Distance between later frames in the frame view.
    pub frame_width: f32,

    /// Set when user clicks a scope.
    /// The First part is `now()`, the second is range.
    zoom_to_relative_ns_range: Option<(f64, (i64, i64))>,
}

impl Default for TimelineOptions {
    fn default() -> Self {
        Self {
            canvas_width_ns: 0.0,
            sideways_pan_points: 0.0,

            // cull_width: 0.5, // save some CPU?
            cull_width: 0.0, // no culling
            min_width: 1.0,

            rect_height: 16.0,
            spacing: 4.0,
            rounding: 4.0,

            frame_list_height: 48.0,
            frame_width: 10.,

            zoom_to_relative_ns_range: None,
        }
    }
}

/// Context for painting a frame.
struct PaintContext {
    ctx: egui::Context,
    /// Bounding box of canvas in points:
    canvas: Rect,
    /// Interaction with the profiler canvas
    response: Response,
    painter: Painter,
    text_height: f32,
    /// How many frames we are viewing
    // num_frames: usize,
    /// LayerId to use as parent for tooltips
    layer_id: LayerId,

    font_id: FontId,
    // scope_collection: &'a ScopeCollection,
}

impl PaintContext {
    // fn point_from_ns(&self, options: &Options, ns: i64) -> f32 {
    //     self.canvas.min.x
    //         + options.sideways_pan_in_points
    //         + self.canvas.width() * ((ns - self.start_ns) as f32) / options.canvas_width_ns
    // }
    //
    fn point_from_ns(&self, options: &TimelineOptions, ns: i64) -> f64 {
        let canvas_min_x = self.canvas.min.x as f64;
        let sideways_pan_pt = options.sideways_pan_points;
        let canvas_width = self.canvas.width() as f64;
        let pt = canvas_min_x + sideways_pan_pt + canvas_width * ((ns - /*self.start_ns*/0) as f64) / options.canvas_width_ns;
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
    fn span_ns(&self, info: &PaintContext) -> Range<Instant> {
        let info_canvas_width = info.canvas.width() as f64;
        let info_canvas_width = if info_canvas_width > 0.0 {
            info_canvas_width
        } else {
            println!("weird canvas width");
            1.0
        };
        let ns_per_pt = self.canvas_width_ns / info_canvas_width;
        let t1 = (ns_per_pt * (-self.sideways_pan_points)) as i64;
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
        Default::default()
    }

    pub fn range(&self) -> &Option<Range<Instant>> {
        &self.last_range
    }

    pub fn paint_duration(&self) -> Option<core::time::Duration> {
        self.paint_took
    }

    pub fn window_size(&self) -> Duration {
        self.window_size
    }

    pub fn ui<M>(&mut self, timeline: &mut Timeline, options: &mut TimelineOptions, _menu: M, _id: Id, ui: &mut Ui)
    where
        M: FnMut(&TrackId, &mut Ui),
    {
        timeline.sync_blocking();
        for track_id in timeline.iter_random() {
            if !self.tracks.contains(&track_id) {
                println!("TimelineView: got track: {}", track_id.0);
                self.tracks.push(track_id);
            }
        }

        Frame::dark_canvas(ui.style()).show(ui, |ui| {
            ui.visuals_mut().clip_rect_margin = 0.0;

            let available_height = ui.max_rect().bottom() - ui.min_rect().bottom();

            // crashes on 0.32, canvas width becomes 0
            // SidePanel::left(id.with("timeline_view_side_panel"))
            //     .resizable(false)
            //     // .default_width(100.0)
            //     .width_range(10.0..=200.0)
            //     .show_inside(ui, |ui| {
            //         ui.toggle_value(&mut self.panel_expanded, "E");
            //         // if self.panel_expanded {
            //         //     let mut r = ui.max_rect();
            //         //     r.set_width(100.0);
            //         //     r.set_height(20.0);
            //         //     ui.allocate_rect(r, Sense::empty());
            //         //     ui.label("Panel expanded");
            //         // } else {
            //         //     ui.label("P");
            //         // }
            //
            //         for track_id in timeline.track_ids_iter_stable() {
            //             let r = ui.add(Label::new(track_id.0.as_str()).wrap_mode(TextWrapMode::Extend));
            //             r.context_menu(|ui| {
            //                 if ui.button("Repeating sequences").clicked() {
            //                     // TODO: run from user code?
            //                     let timeline_clone = timeline.clone();
            //                     let src = track_id.clone();
            //                     let dst = TrackId(format!("{}_RSEQ2", track_id.0));
            //                     tokio::spawn(async move {
            //                         eventfull_core::repeating_sequences::repeating_sequences_worker(timeline_clone, src, dst, 2).await;
            //                     });
            //                     ui.close_kind(UiKind::Menu);
            //                 }
            //                 menu(track_id, ui);
            //             });
            //             r.on_hover_ui(|ui| {
            //                 if let Some(track) = timeline.get(track_id) {
            //                     let track = track.blocking_read();
            //                     ui.label(format!("{:?}", track.stats()));
            //                     ui.label(format!("{:?}", track.range()));
            //                 }
            //             });
            //         }
            //     });

            ScrollArea::vertical().show_viewport(ui, |ui, _viewport| {
                let mut canvas = ui.available_rect_before_wrap();
                canvas.max.y = f32::INFINITY;
                let response = ui.interact(canvas, ui.id().with("canvas"), Sense::click_and_drag());

                let paint_cx = PaintContext {
                    ctx: ui.ctx().clone(),
                    canvas,
                    response,
                    painter: ui.painter_at(canvas),
                    text_height: 15.0, // TODO
                    layer_id: ui.layer_id(),
                    font_id: TextStyle::Body.resolve(ui.style()),
                };

                self.last_range = Some(options.span_ns(&paint_cx));
                // if self.frame_number % 6 == 0 {
                // trace!("viewport: {viewport}");
                // trace!("sideways_pan: {}", options.sideways_pan_points);
                // trace!("canvas width: {}", paint_cx.canvas.width());
                // trace!("canvas_width_ns: {}", options.canvas_width_ns);
                // trace!("canvas min x: {}", paint_cx.canvas.min.x);
                // trace!("zoom_delta_2d: {:?}", ui.input(|i| i.multi_touch()));
                // }
                //
                // if reset_view {
                //     options.zoom_to_relative_ns_range = Some((
                //         info.ctx.input(|i| i.time),
                //         (0, info.stop_ns - info.start_ns),
                //     ));
                // }

                interact_with_canvas(options, &paint_cx.response, &paint_cx);

                let where_to_put_grid = paint_cx.painter.add(Shape::Noop);

                let paint_start = std::time::Instant::now();
                let max_y = paint_tracks(
                    options,
                    &paint_cx,
                    &self.tracks,
                    timeline,
                    &self.tooltip_decoders,
                    &self.event_decoders,
                    &self.colorizers,
                    &self.colorizers_new,
                    &mut self.window_size,
                );
                self.paint_took = Some(std::time::Instant::now() - paint_start);
                // trace!("paint took: {}ms", _paint_took.as_millis());

                let mut used_rect = canvas;
                used_rect.max.y = max_y;

                // Fill out space that we don't use so that the `ScrollArea` doesn't collapse in height:
                used_rect.max.y = used_rect.max.y.max(used_rect.min.y + available_height);

                let grid = paint_grid(&paint_cx, used_rect, &options);
                paint_cx.painter.set(where_to_put_grid, Shape::Vec(grid));

                ui.allocate_rect(used_rect, Sense::hover());
            });
        });

        self.frame_number += 1;
    }

    pub fn add_binary_tooltip_decoder(&mut self, format: BinaryFormat, decoder: TooltipDecoder) {
        if self.tooltip_decoders.contains_key(&format) {
            error!("Replacing tooltip decoder with {format:?} (id collision)");
        }
        self.tooltip_decoders.insert(format, decoder);
    }

    pub fn add_binary_event_decoder(&mut self, format: BinaryFormat, decoder: EventDecoder) {
        if self.event_decoders.contains_key(&format) {
            error!("Replacing binary event decoder with {format:?} (id collision)");
        }
        self.event_decoders.insert(format, decoder);
    }

    pub fn add_binary_colorizer(&mut self, format: BinaryFormat, colorizer: Colorizer) {
        if self.colorizers.contains_key(&format) {
            error!("Replacing binary event colorizer with {format:?} (id collision)");
        }
        self.colorizers.insert(format, colorizer);
    }

    pub fn add_binary_colorizer2(&mut self, user_track_id: &'static str, colorizer: Colorizer) {
        if self.colorizers_new.contains_key(user_track_id) {
            error!("Replacing custom colorizer {user_track_id} (id collision)");
        }
        self.colorizers_new.insert(user_track_id, colorizer);
    }
}

fn interact_with_canvas(options: &mut TimelineOptions, response: &Response, info: &PaintContext) {
    if response.drag_delta().x != 0.0 {
        options.sideways_pan_points += response.drag_delta().x as f64;
        options.zoom_to_relative_ns_range = None;
    }

    if response.hovered() {
        // Sideways pan with e.g. a touchpad:
        if info.ctx.input(|i| i.smooth_scroll_delta.x != 0.0) {
            options.sideways_pan_points += info.ctx.input(|i| i.smooth_scroll_delta.x as f64);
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
                options.sideways_pan_points = (options.sideways_pan_points - zoom_center) * zoom_factor + zoom_center;
            }
            options.zoom_to_relative_ns_range = None;
        }
    }

    if response.double_clicked() {
        // Reset view
        options.zoom_to_relative_ns_range = Some((info.ctx.input(|i| i.time), (0, 0)));
    }
}

fn paint_tracks(
    options: &mut TimelineOptions,
    paint_cx: &PaintContext,
    tracks: &[TrackId],
    timeline: &Timeline,
    tooltip_ui: &HashMap<BinaryFormat, TooltipDecoder>,
    event_ui: &HashMap<BinaryFormat, EventDecoder>,
    colorizers: &HashMap<BinaryFormat, Colorizer>,
    colorizers_new: &HashMap<&'static str, Colorizer>,
    window_size: &mut Duration,
) -> f32 {
    if options.canvas_width_ns <= 0.0 {
        options.canvas_width_ns = 1000.0; // TODO: Remove??
        options.zoom_to_relative_ns_range = None;
    }

    let visible_range = options.span_ns(paint_cx);
    let ns_per_pt = (visible_range.end - visible_range.start).0 as f32 / paint_cx.canvas.width();
    *window_size = Duration((ns_per_pt * 2.0) as u64);

    let mut cursor_y = paint_cx.canvas.top();
    cursor_y += paint_cx.text_height; // Leave room for time labels

    for track_id in tracks {
        cursor_y += 2.0;
        cursor_y += paint_cx.text_height; // ?

        // TODO: Do not paint tracks that are not visible
        if let Some(track) = timeline.get_by_id(track_id) {
            let track = track.blocking_read();
            if matches!(track.ty(), Ty::FloatingPoint { .. }) {
                let iter = track.iter(visible_range.clone());
                paint_plot(paint_cx, options, iter);
            } else {
                for segment in track.segmented_iter(*window_size, visible_range.clone()) {
                    let _ = paint_event(paint_cx, options, &track, segment, 0, cursor_y, tooltip_ui, event_ui, colorizers, colorizers_new);
                }
            }
        }
    }
    cursor_y
}

fn paint_plot(paint_cx: &PaintContext, options: &TimelineOptions, iter: TrackIter<'_>) {
    const HEIGHT: f32 = 120.0; // TODO: un-hardcode
    let mut clip = paint_cx.painter.clip_rect();
    clip.set_height(HEIGHT);
    let painter = paint_cx.painter.with_clip_rect(clip);

    let mid = clip.y_range().center();
    let mut prev_point = None;
    for (range, _key, sample, _flags) in iter {
        // TODO: support f16 and f64
        let sample: Result<[u8; 4], _> = sample.try_into();
        let sample = sample.map(|s| f32::from_be_bytes(s)).unwrap_or(0.0); // TODO: render error somehow instead of assuming 0.0
        let y = mid + sample;

        let x = paint_cx.point_from_ns(options, range.start().0) as f32;
        let current_point = Pos2::new(x, y);
        if let Some(prev_point) = prev_point {
            painter.line_segment([prev_point, current_point], Stroke::new(1.0f32, Color32::LIGHT_GREEN));
        }
        prev_point = Some(current_point);
    }
}

fn paint_event(
    info: &PaintContext,
    options: &mut TimelineOptions,
    track: &Track,
    segment: Segment,
    depth: usize,
    min_y: f32,
    tooltip_decoders: &HashMap<BinaryFormat, TooltipDecoder>,
    event_ui: &HashMap<BinaryFormat, EventDecoder>,
    colorizers: &HashMap<BinaryFormat, Colorizer>,
    colorizers_new: &HashMap<&'static str, Colorizer>,
) -> Result<PaintResult, &'static str> {
    let top_y = min_y + (depth as f32) * (options.rect_height + options.spacing);

    let result = paint_event_inner(info, options, track, &segment, top_y, event_ui, colorizers, colorizers_new);

    if result != PaintResult::Culled {
        if result == PaintResult::Hovered {
            // let Some(scope_details) = info.scope_collection.fetch_by_id(&scope.id) else {
            //     return Ok(PaintResult::Culled);
            // };
            egui::Tooltip::always_open(info.ctx.clone(), info.layer_id, Id::new("eventfull_tooltip"), PopupAnchor::Pointer).show(|ui| {
                // });
                // egui::show_tooltip_at_pointer(&info.ctx, info.layer_id, Id::new("eventfull_tooltip"), |ui| {
                let weak = ui.visuals().weak_text_color();
                match segment {
                    Segment::Single { key, flags, .. } => {
                        ui.colored_label(weak, format!("{key:?}"));
                        ui.colored_label(weak, format!("flags: {:032b}", flags));
                        ui.add_space(8.0);
                        let (range, data, _flags) = track.get(key).unwrap();
                        tooltip_ui(track, tooltip_decoders, ui, flags, range, data);
                    }
                    Segment::Group { range, count, flags } => {
                        ui.colored_label(weak, format!("Event group {}", count));
                        ui.colored_label(weak, format!("flags: {:032b}", flags));
                        ui.add_space(8.0);
                        if count <= 16 {
                            for (range, _ek, bytes, flags) in track.iter(range) {
                                tooltip_ui(track, tooltip_decoders, ui, flags, range, bytes);
                            }
                        }
                    }
                };
                // ui.monospace(text);
            });
        }
    }

    Ok(result)
}

fn tooltip_ui(
    track: &Track,
    tooltip_ui: &HashMap<BinaryFormat, TooltipDecoder>,
    ui: &mut Ui,
    flags: u32,
    range: RangeInclusive<Instant>,
    data: &[u8],
) {
    match track.ty() {
        Ty::Unit => {}
        Ty::Number { .. } => {}
        Ty::Utf8String => {
            if let Ok(s) = core::str::from_utf8(data) {
                ui.add(Label::new(s).wrap_mode(TextWrapMode::Extend));
            } else {
                ui.colored_label(Color32::ORANGE, "Invalid UTF-8");
            }
        }
        Ty::ByteBuffer { format } => match format {
            BinaryFormat::Raw => {
                let s = format!("bytes: {} {data:02x?}", data.len());
                ui.add(Label::new(s).wrap_mode(TextWrapMode::Extend));
            }
            BinaryFormat::ShrinkWrap { .. } | BinaryFormat::User { .. } => {
                if let Some(tooltip_ui) = tooltip_ui.get(&format) {
                    tooltip_ui(range, data, flags, track.user_data(), ui);
                }
            }
        },
        Ty::FloatingPoint { .. } => {}
    }
}

fn paint_event_inner(
    paint_cx: &PaintContext,
    options: &mut TimelineOptions,
    track: &Track,
    segment: &Segment,
    top_y: f32,
    event_ui: &HashMap<BinaryFormat, EventDecoder>,
    colorizers: &HashMap<BinaryFormat, Colorizer>,
    colorizers_new: &HashMap<&'static str, Colorizer>,
) -> PaintResult {
    let range = segment.range();
    let start_x = paint_cx.point_from_ns(options, range.start().0);

    // TODO: render delta events as a triangle or arrow _|_
    // TODO: remove this and improve hover by considering space gap to previous event?
    // let range_end = if (range.end().0 - range.start().0) < 1_000_000 {
    //     range.start().0 + 1_000_000
    // } else {
    //     range.end().0
    // };
    let range_end = range.end().0;
    let stop_x = paint_cx.point_from_ns(options, range_end);

    if (paint_cx.canvas.max.x as f64) < start_x || stop_x < (paint_cx.canvas.min.x as f64) || stop_x - start_x < (options.cull_width as f64)
    {
        return PaintResult::Culled;
    }

    let bottom_y = top_y + options.rect_height;

    let rect = Rect::from_min_max(pos2(start_x as f32, top_y), pos2(stop_x as f32, bottom_y));

    const MIN_HOVER_WIDTH_WINDOW: f32 = 8.0;
    let is_hovered = if let Some(mouse_pos) = paint_cx.response.hover_pos() {
        let hover_rect = if rect.width() < MIN_HOVER_WIDTH_WINDOW {
            let r = rect.expand2(Vec2::new((MIN_HOVER_WIDTH_WINDOW - rect.width()) / 2., 0.0));
            // paint_cx.painter.rect_filled(r, CornerRadius::same(0), Color32::RED.gamma_multiply(0.25));
            r
        } else {
            rect
        };
        hover_rect.contains(mouse_pos)
    } else {
        false
    };

    // let Some(scope_details) = info.scope_collection.fetch_by_id(&scope_id) else {
    //     return PaintResult::Culled;
    // };

    if paint_cx.response.double_clicked() {
        if let Some(mouse_pos) = paint_cx.response.interact_pointer_pos() {
            if rect.contains(mouse_pos) {
                // options
                //     .scope_name_filter
                //     .set_filter(scope_details.name().to_string());
                debug!("Set filter");
            }
        }
    } else if is_hovered && paint_cx.response.clicked() {
        // options.zoom_to_relative_ns_range = Some((
        //     info.ctx.input(|i| i.time),
        //     (
        //         scope_data.start_ns - info.start_ns,
        //         scope_data.stop_ns() - info.start_ns,
        //     ),
        // ));
        debug!("Highlight one");
    }

    let min_width = options.min_width;
    let (flags, data) = match segment {
        Segment::Single { key, flags, .. } => (*flags, track.get(*key).map(|(_, data, _)| data)),
        Segment::Group { range: _, count: _, flags } => (*flags, None),
    };
    let rect_color = if let Ty::ByteBuffer { format } = track.ty() {
        if let BinaryFormat::ShrinkWrap { .. } | BinaryFormat::User { .. } = format {
            if let Some(colorize_fn) = colorizers.get(&format) {
                colorize_fn(data, flags, track.user_data())
            } else {
                colorizer::standard_track_colors(flags)
            }
        } else {
            colorizer::standard_track_colors(flags)
        }
    } else if let Some(user_type_id) = track.user_type_id() {
        if let Some(colorize_fn) = colorizers_new.get(&user_type_id) {
            colorize_fn(data, flags, track.user_data())
        } else {
            colorizer::standard_track_colors(flags)
        }
    } else {
        colorizer::standard_track_colors(flags)
    };
    let rect_color = if is_hovered { rect_color.gamma_multiply(0.7) } else { rect_color };
    if rect.width() <= min_width {
        // faster to draw it as a thin line
        paint_cx
            .painter
            .line_segment([rect.center_top(), rect.center_bottom()], Stroke::new(min_width, rect_color));
    } else {
        paint_cx.painter.rect_filled(rect, options.rounding, rect_color);
    }

    let wide_enough_for_text = stop_x - start_x > 32.0;
    if wide_enough_for_text {
        let painter = paint_cx.painter.with_clip_rect(rect.intersect(paint_cx.canvas));
        let pos = pos2(start_x as f32 + 4.0, top_y + 0.5 * (options.rect_height - paint_cx.text_height));
        let pos = pos.round_to_pixels(painter.pixels_per_point());

        // let duration_ms = to_ms(scope_data.duration_ns);
        let text = match segment {
            Segment::Single { range, key: _, .. } => {
                if let Some(data) = data {
                    match track.ty() {
                        Ty::Unit => Some("()".into()),
                        Ty::Number { .. } => Some("number todo".into()),
                        Ty::Utf8String => {
                            if let Ok(s) = core::str::from_utf8(data) {
                                Some(s.to_string())
                            } else {
                                Some("non-utf8 string".into())
                            }
                        }
                        Ty::ByteBuffer { format } => match format {
                            BinaryFormat::Raw => Some(format!("{data:02X?}")),
                            BinaryFormat::ShrinkWrap { .. } | BinaryFormat::User { .. } => {
                                if let Some(event_ui) = event_ui.get(&format) {
                                    event_ui(range.clone(), data, flags, track.user_data(), &painter, pos, paint_cx.font_id.clone());
                                    None
                                } else {
                                    Some(format!("Missing decoder for type id: {:?}: {data:02X?}", track.ty()))
                                }
                            }
                        },
                        Ty::FloatingPoint { .. } => None,
                    }
                } else {
                    Some(format!("Internal error? start: {} stop: {}", range.start().0, range.end().0))
                }
            }
            Segment::Group { range, count, .. } => {
                Some(format!("G: start: {} stop: {} count: {:?}", range.start().0, range.end().0, count))
            }
        };
        const TEXT_COLOR: Color32 = Color32::BLACK;
        if let Some(text) = text {
            painter.text(pos, Align2::LEFT_TOP, text, paint_cx.font_id.clone(), TEXT_COLOR);
        }
    }

    if is_hovered { PaintResult::Hovered } else { PaintResult::Normal }
}

fn paint_grid(paint_cx: &PaintContext, canvas: Rect, options: &TimelineOptions) -> Vec<Shape> {
    let mut shapes = vec![];
    if options.canvas_width_ns <= 0.0 {
        return shapes;
    }
    let span = options.span_ns(paint_cx);
    let start_ns = span.start.0;

    let alpha_multiplier = 0.3;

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
        let line_x = paint_cx.point_from_ns(options, start_ns + grid_ns);
        // if i < 5 {
        //     trace!("line_x: {line_x}");
        //     i += 1;
        // }

        if line_x > canvas.max.x as f64 {
            break;
        }

        if canvas.min.x as f64 <= line_x {
            let big_line = grid_ns % (grid_spacing_ns * 100) == 0; // TODO: panics: attempt to multiply with overflow
            let medium_line = grid_ns % (grid_spacing_ns * 10) == 0;

            let line_alpha = if big_line {
                big_alpha
            } else if medium_line {
                medium_alpha
            } else {
                tiny_alpha
            };

            shapes.push(Shape::line_segment(
                [pos2(line_x as f32, canvas.min.y), pos2(line_x as f32, canvas.max.y)],
                Stroke::new(1.0f32, Rgba::from_white_alpha((line_alpha * alpha_multiplier) as f32)),
            ));

            let text_alpha = if big_line {
                medium_alpha
            } else if medium_line {
                tiny_alpha
            } else {
                0.0
            };

            if text_alpha > 0.0 {
                let text = grid_text(start_ns + grid_ns);
                let text_x = line_x + 4.0;
                let text_color = Rgba::from_white_alpha((text_alpha as f32 * 2.0).min(1.0)).into();

                paint_cx.painter.fonts_mut(|f| {
                    // Text at top:
                    shapes.push(Shape::text(
                        f,
                        pos2(text_x as f32, canvas.min.y),
                        Align2::LEFT_TOP,
                        &text,
                        paint_cx.font_id.clone(),
                        text_color,
                    ));
                });

                paint_cx.painter.fonts_mut(|f| {
                    // Text at bottom:
                    shapes.push(Shape::text(
                        f,
                        pos2(text_x as f32, canvas.max.y - paint_cx.text_height),
                        Align2::LEFT_TOP,
                        &text,
                        paint_cx.font_id.clone(),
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
    if grid_ns >= 0 {
        let human_readable = std::time::Duration::from_nanos(grid_ns as u64).human_duration().to_string();
        human_readable
    } else {
        let human_readable = std::time::Duration::from_nanos((-grid_ns) as u64).human_duration();
        format!("-{human_readable}")
    }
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

#[allow(dead_code)]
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
