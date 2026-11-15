//! The small example app the tests drive: a `Timeline` of synthetic tracks (made with
//! `eventfull_legacy::event_generator::fill_track`, CORE-8) shown by a `TimelineView`.
//!
//! Hooks are plain `fn` pointers, so they log into a thread-local [`LOG`] (each test runs on its own thread).

use std::cell::RefCell;

use egui::{Color32, Id, Painter, Pos2, Vec2, pos2};
use egui_kittest::{Harness, HarnessBuilder};
use eventfull_legacy::event_generator::{Delay, Settings, fill_track};
use eventfull_legacy::track::SharedTrack;
use eventfull_legacy::ty::BinaryFormat;
use eventfull_legacy::{Duration, Instant, Timeline, Track, TrackId, Ty};
use eventfull_timeline::{TimelineOptions, TimelineView};

/// Tracks of this format go through the `BinaryFormat`-keyed hooks (tooltip, event paint, colorizer).
pub const FORMAT: BinaryFormat = BinaryFormat::User { ty: "synthetic" };
/// Unit tracks with this `user_type_id` go through the newer id-keyed colorizer (TL-4).
pub const USER_TYPE_ID: &str = "synthetic_unit";

/// Colors the colorizers return, none of them in the standard palette, so a pixel tells which hook painted it.
pub const COLOR_FLAG1: Color32 = Color32::from_rgb(200, 0, 200);
pub const COLOR_OTHER: Color32 = Color32::from_rgb(0, 200, 200);
pub const COLOR_UNIT: Color32 = Color32::from_rgb(220, 120, 0);

pub const CANVAS_NS: f64 = 1_000_000.0;

#[derive(Clone, Debug)]
pub struct EventCall {
    pub track: String,
    pub pos: Pos2,
    pub start_ns: i64,
}

#[derive(Clone, Debug)]
pub struct ColorCall {
    pub flags: u32,
    pub has_data: bool,
    pub track: String,
}

#[derive(Default)]
pub struct Log {
    pub events: Vec<EventCall>,
    pub colors: Vec<ColorCall>,
}

thread_local! {
    pub static LOG: RefCell<Log> = RefCell::new(Log::default());
}

pub fn clear_log() {
    LOG.with(|l| *l.borrow_mut() = Log::default());
}

pub fn event_calls() -> Vec<EventCall> {
    LOG.with(|l| l.borrow().events.clone())
}

pub fn color_calls() -> Vec<ColorCall> {
    LOG.with(|l| l.borrow().colors.clone())
}

fn track_name(user_data: &Option<Box<dyn std::any::Any + Send + Sync>>) -> String {
    user_data.as_ref().and_then(|d| d.downcast_ref::<String>()).cloned().unwrap_or_default()
}

fn tooltip(
    range: std::ops::RangeInclusive<Instant>,
    _bytes: &[u8],
    flags: u32,
    user_data: &Option<Box<dyn std::any::Any + Send + Sync>>,
    ui: &mut egui::Ui,
) {
    ui.label(format!("synthetic {} at {}ns flags {flags}", track_name(user_data), range.start().0));
}

fn paint_event(
    range: std::ops::RangeInclusive<Instant>,
    _bytes: &[u8],
    _flags: u32,
    user_data: &Option<Box<dyn std::any::Any + Send + Sync>>,
    painter: &Painter,
    pos: Pos2,
    font_id: egui::FontId,
) {
    LOG.with(|l| {
        l.borrow_mut()
            .events
            .push(EventCall { track: track_name(user_data), pos, start_ns: range.start().0 })
    });
    painter.text(pos, egui::Align2::LEFT_TOP, "ev", font_id, Color32::BLACK);
}

fn colorize(bytes: Option<&[u8]>, flags: u32, user_data: &Option<Box<dyn std::any::Any + Send + Sync>>) -> Color32 {
    LOG.with(|l| {
        l.borrow_mut()
            .colors
            .push(ColorCall { flags, has_data: bytes.is_some(), track: track_name(user_data) })
    });
    if flags & 1 != 0 { COLOR_FLAG1 } else { COLOR_OTHER }
}

fn colorize_unit(bytes: Option<&[u8]>, flags: u32, user_data: &Option<Box<dyn std::any::Any + Send + Sync>>) -> Color32 {
    LOG.with(|l| {
        l.borrow_mut()
            .colors
            .push(ColorCall { flags, has_data: bytes.is_some(), track: track_name(user_data) })
    });
    COLOR_UNIT
}

/// What a synthetic track looks like.
#[derive(Clone)]
pub struct Spec {
    pub name: &'static str,
    pub ty: Ty,
    pub user_type_id: Option<&'static str>,
    pub flags: u32,
    pub count: u32,
    pub start_ns: i64,
    pub step_ns: u64,
    /// `None` makes instants, `Some` spans.
    pub duration_ns: Option<u64>,
    pub segmentation: bool,
}

impl Spec {
    /// Spans of 200 µs every 500 µs from 100 µs, `flags` 1: wide enough at 1 ms per window for the event hook.
    pub fn bus() -> Self {
        Spec {
            name: "bus",
            ty: Ty::ByteBuffer { format: FORMAT },
            user_type_id: None,
            flags: 1,
            count: 2,
            start_ns: 100_000,
            step_ns: 500_000,
            duration_ns: Some(200_000),
            segmentation: false,
        }
    }

    pub fn errors() -> Self {
        Spec { name: "errors", flags: 2, start_ns: 50_000, ..Self::bus() }
    }

    pub fn unit() -> Self {
        Spec {
            name: "unit",
            ty: Ty::Unit,
            user_type_id: Some(USER_TYPE_ID),
            start_ns: 150_000,
            ..Self::bus()
        }
    }

    pub fn build(&self) -> SharedTrack {
        let mut track = Track::new(TrackId(self.name.into()), self.ty.clone(), 0, 1024);
        if let Some(id) = self.user_type_id {
            track.set_user_type_id(id);
        }
        *track.user_data_mut() = Some(Box::new(self.name.to_string()));
        if self.segmentation {
            track.enable_segmentation([Duration::us(10), Duration::us(100), Duration::ms(1), Duration::ms(10)]);
        }
        let settings = Settings {
            paused: false,
            generator_step: std::time::Duration::ZERO,
            start_from: Instant(self.start_ns),
            event_step: Delay::Constant(Duration(self.step_ns)),
            event_duration: self.duration_ns.map(Duration),
            batch: None,
        };
        fill_track(&mut track, &settings, self.count, self.flags);
        track.into_shared()
    }
}

pub struct App {
    pub timeline: Timeline,
    pub view: TimelineView,
    pub options: TimelineOptions,
}

impl App {
    /// No hooks registered: everything is drawn with the built-in fallbacks.
    pub fn bare(specs: &[Spec]) -> Self {
        let mut timeline = Timeline::new();
        timeline.insert_many_blocking(specs.iter().map(Spec::build).collect());
        let mut options = TimelineOptions::default();
        options.canvas_width_ns = CANVAS_NS;
        App { timeline, view: TimelineView::new(), options }
    }

    /// All hooks registered (tooltip, event paint, colorizers).
    pub fn new(specs: &[Spec]) -> Self {
        let mut app = Self::bare(specs);
        let view = &mut app.view;
        view.add_binary_tooltip_decoder(FORMAT, tooltip);
        view.add_binary_event_decoder(FORMAT, paint_event);
        view.add_binary_colorizer(FORMAT, colorize);
        view.add_binary_colorizer2(USER_TYPE_ID, colorize_unit);
        app
    }
}

pub const SIZE: Vec2 = Vec2::new(800.0, 300.0);

pub fn builder() -> HarnessBuilder<App> {
    Harness::builder().with_size(SIZE)
}

/// The harness already stepped to a settled first frame.
pub fn harness(specs: &[Spec]) -> Harness<'static, App> {
    harness_with(builder(), specs)
}

pub fn harness_with(builder: HarnessBuilder<App>, specs: &[Spec]) -> Harness<'static, App> {
    harness_app(builder, App::new(specs))
}

pub fn harness_app(builder: HarnessBuilder<App>, app: App) -> Harness<'static, App> {
    clear_log();
    let mut h = builder.build_ui_state(
        |ui, app: &mut App| {
            app.view.ui(&mut app.timeline, &mut app.options, |_, _| {}, Id::new("timeline"), ui);
        },
        app,
    );
    h.run();
    h
}

/// Where the event hook was last called for `track`, for the first event at or after `start_ns`.
pub fn event_at(track: &str, start_ns: i64) -> Option<EventCall> {
    event_calls().into_iter().rev().find(|c| c.track == track && c.start_ns == start_ns)
}

/// Center of the colored rect of an event whose hook position is `pos` (rect height 16, text offset 4, 0.5).
pub fn rect_point(pos: Pos2, dx: f32) -> Pos2 {
    pos2(pos.x - 4.0 + dx, pos.y - 0.5 + 8.0)
}

/// Thin wrapper so the tests don't depend on the `image` crate directly.
pub mod image_like {
    use egui::{Color32, Pos2};

    pub struct Rgba(pub Vec<u8>, pub u32);

    impl Rgba {
        pub fn at(&self, p: Pos2) -> Color32 {
            let (x, y) = (p.x as u32, p.y as u32);
            let i = ((y * self.1 + x) * 4) as usize;
            Color32::from_rgba_premultiplied(self.0[i], self.0[i + 1], self.0[i + 2], self.0[i + 3])
        }

        /// How many pixels satisfy `f`.
        pub fn count(&self, f: impl Fn(Color32) -> bool) -> usize {
            self.0
                .chunks_exact(4)
                .filter(|p| f(Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])))
                .count()
        }
    }
}

pub fn render(h: &mut Harness<'static, App>) -> image_like::Rgba {
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let w = img.width();
    image_like::Rgba(img.into_raw(), w)
}

/// True when two colors are within `tol` per channel.
pub fn near(a: Color32, b: Color32, tol: u8) -> bool {
    a.to_array().iter().zip(b.to_array()).all(|(x, y)| x.abs_diff(y) <= tol)
}
