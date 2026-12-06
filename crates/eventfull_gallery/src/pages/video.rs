//! The video page (TL-38): generated frames played against the transport's cursor. The frame view shows the cursor's
//! frame, a picture lane above the timeline shows frames at zoom along the same window, and the timeline over the
//! sample store plays the cursor: Space, J, K and L as on the transport page.

use std::sync::Arc;
use std::time::Duration;

use egui::{RichText, Sense, Ui, UiBuilder, vec2};
use eventfull_gpu::pictures::paint_picture_lane;
use eventfull_sample_decoders::video::SampleVideo;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, SampleRate, Tick, TickSpan};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::frames::{FrameView, PictureLane, PictureLaneInput};
use eventfull_view::{IdleMode, LayoutOwned, NO_SPANS, Orientation, TimeAxis, ViewState, Viewport, Window};
use exact_units::Magnitude;

use super::ruler::view_orientation;
use super::transport::controls;
use super::viewer;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Video",
        group: "Assembly",
        element: "Video",
        order: 900,
        story: Story {
            problem: "A test bench records a camera next to the bus traffic. To see what the motor did when an error \
                      frame arrived, the video frame and the event must line up on one time axis.",
            setup: "Generated video frames played against the transport's cursor: a frame view of the cursor's frame, a \
                    picture lane of frames at zoom along the same window, and the timeline over the sample store.",
            try_it: "Click on the timeline to move the cursor: the frame view shows that instant's frame. Press Space to \
                     play, and zoom with Ctrl and the wheel to see the picture lane show more or fewer frames. Over the frame \
                     view the wheel zooms the picture, and F shows it fullscreen.",
            solution: "The video is a frame source on the same clock as the tracks. The frame view and the picture lane \
                       read frames by tick, so they follow the cursor and the window like any lane.",
        },
        make: || Box::new(VideoPage::new()),
    }
}

/// The seed of the sample store.
const SEED: u64 = 7;
/// The run's length: play stops at its ends, and the video lasts as long.
const RUN_NS: i64 = 2_000_000_000;
/// Frames a second of the video.
const FPS: u64 = 30;
/// The video's frames, pixels.
const SIZE: [u32; 2] = [640, 360];
/// The window shown first, in seconds.
const WINDOW_S: f64 = 0.5;
/// The picture lane's thickness, points.
const LANE_PX: f32 = 54.0;
/// The share of the page's height the frame view takes.
const FRAME_VIEW_SHARE: f32 = 0.4;

struct VideoPage {
    sample: Result<SampleStore, String>,
    video: Option<Arc<SampleVideo>>,
    timeline: Option<Result<Timeline, String>>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    frame_view: FrameView,
    lane: PictureLane,
    global: Option<Orientation>,
    error: Option<String>,
}

impl VideoPage {
    fn new() -> Self {
        let clock = eventfull_samples::ns_clock().ok();
        let view = clock.as_ref().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, WINDOW_S).ok()?;
            let mut v = ViewState::new(clock.clone(), w).ok()?;
            v.set_cursor(Some(Tick(0)));
            Some(v)
        });
        let frames = u64::try_from(RUN_NS).unwrap_or(0) * FPS / 1_000_000_000;
        let rate = SampleRate::new(Magnitude::ratio(FPS, 1));
        let video = clock.and_then(|c| SampleVideo::new(&c, Tick(0), rate, frames, SIZE)).map(Arc::new);
        Self {
            sample: SampleStore::new(SEED).map_err(|e| e.to_string()),
            video,
            timeline: None,
            view,
            layout: LayoutOwned::new("video"),
            frame_view: FrameView::new(),
            lane: PictureLane::default(),
            global: None,
            error: None,
        }
    }

    /// Lays out and paints the picture lane in `strip`, along the timeline's lanes as they were last frame.
    fn picture_lane(&mut self, ui: &Ui, g: &Globals, strip: egui::Rect, along: Option<egui::Rect>) {
        let (Some(view), Some(video), Some(pictures)) = (self.view.as_ref(), self.video.as_ref(), g.pictures.as_ref()) else {
            return;
        };
        let o = self.layout.arrangement.orientation;
        let body = match (o, along) {
            (Orientation::Horizontal, Some(a)) => egui::Rect::from_x_y_ranges(a.x_range(), strip.y_range()),
            (Orientation::Vertical, Some(a)) => egui::Rect::from_x_y_ranges(strip.x_range(), a.y_range()),
            (_, None) => strip,
        };
        let len = match o {
            Orientation::Horizontal => body.width(),
            Orientation::Vertical => body.height(),
        };
        let Some(vp) = Viewport::new(f64::from(len)) else { return };
        let axis = match TimeAxis::new(view.clock(), view.window(), vp, NO_SPANS, IdleMode::Folded) {
            Ok(a) => a,
            Err(e) => return self.error = Some(e.to_string()),
        };
        let input = PictureLaneInput {
            clock: view.clock(),
            map: None,
            axis: &axis,
            orientation: o,
            thickness: LANE_PX,
            pixels_per_point: ui.ctx().pixels_per_point(),
            cursor: view.cursor(),
        };
        if let Err(e) = self.lane.layout(&**video, &input) {
            return self.error = Some(e.to_string());
        }
        paint_picture_lane(ui.painter(), body, o, &g.theme, &mut pictures.borrow_mut(), &self.lane);
    }
}

impl Page for VideoPage {
    fn settle(&self, timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref(), timeout)
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        viewer::keys(ui, view);
        controls(ui, &g.theme, view, None);
        if g.pictures.is_none() {
            ui.label(RichText::new("Video frames draw with wgpu: run the gallery on eframe's wgpu renderer.").color(g.theme.colors.error));
        }
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
        let timeline = self
            .timeline
            .get_or_insert_with(|| Timeline::new(Arc::clone(&sample.store), ui.ctx(), view).map_err(|e| e.to_string()));
        let Ok(timeline) = timeline else { return };
        let area = ui.available_rect_before_wrap();
        let (top, rest) = area.split_top_bottom_at_y(area.top() + (area.height() * FRAME_VIEW_SHARE).round());
        let rest = rest.with_min_y(rest.min.y + 4.0);
        let (strip, lanes) = match self.layout.arrangement.orientation {
            Orientation::Horizontal => rest.split_top_bottom_at_y(rest.top() + LANE_PX),
            Orientation::Vertical => rest.split_left_right_at_x(rest.left() + LANE_PX * 16.0 / 9.0),
        };
        ui.allocate_rect(area, Sense::hover());
        let frame = Frame {
            title: "video",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN_NS)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(lanes));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        match timeline.show(&mut child, lanes, &g.theme, view, &mut self.layout, &frame, provider) {
            Ok(_) => self.error = None,
            Err(e) => self.error = Some(e.to_string()),
        }
        let along = timeline.bodies_rect();
        if let (Some(video), Some(pictures)) = (self.video.as_ref(), g.pictures.as_ref()) {
            self.frame_view.update(&**video, view.cursor());
            let fv = top.shrink2(vec2(0.0, 2.0));
            viewer::show(ui, fv, &g.theme, &mut pictures.borrow_mut(), &mut self.frame_view, view);
        }
        self.picture_lane(ui, g, strip, along);
    }
}
