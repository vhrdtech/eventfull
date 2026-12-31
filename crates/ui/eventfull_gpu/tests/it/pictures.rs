//! Video frames on the GPU (TL-38): YUV planes turned into RGB by each matrix and range in I420 and NV12, the frame
//! view at the cursor and the picture lane at zoom over generated frames, in both orientations. Rendered on a CPU
//! rasteriser; the colours are read back.

use std::sync::{Arc, Mutex};

use egui::{Painter, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_core::TrackId;
use eventfull_gpu::pictures::{fit, paint_frame_view, paint_picture_lane};
use eventfull_gpu::{GpuLanes, GpuPictures};
use eventfull_picture::{Matrix, Picture, PixelFormat, Plane, Range, YuvColour};
use eventfull_sample_decoders::video::SampleVideo;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, Clock, FloatSecs, SampleRate, Tick};
use eventfull_timeline::surface::{Body, Layer, Surface, paint_lane};
use eventfull_timeline::theme::Theme;
use eventfull_view::frames::{FrameView, PictureLane, PictureLaneInput};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

use crate::gpu_harness;

const S: i64 = 1_000_000_000;

fn clock() -> Clock {
    eventfull_samples::ns_clock().expect("the clock")
}

/// 30 frames a second for a minute, 320 × 180.
fn video() -> Arc<SampleVideo> {
    let rate = SampleRate::new(Magnitude::ratio(30, 1));
    Arc::new(SampleVideo::new(&clock(), Tick(0), rate, 1_800, [320, 180]).expect("an exact period"))
}

/// Runs `scene` in a harness of `size` with pictures of its own; the image rendered, unmultiplied, and the harness.
fn render(
    size: [f32; 2],
    theme: &Theme,
    mut scene: impl FnMut(&Painter, &mut GpuPictures) + 'static,
) -> (egui::ColorImage, egui_kittest::Harness<'static>) {
    let theme = *theme;
    let (builder, render_state) = gpu_harness();
    let mut own: Option<GpuPictures> = None;
    let mut h = builder.with_size(vec2(size[0], size[1])).build_ui(move |ui: &mut Ui| {
        if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
            return;
        }
        let p = ui.ctx().layer_painter(egui::LayerId::background());
        p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
        let pictures = own.get_or_insert_with(|| GpuPictures::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
        scene(&p, pictures);
    });
    h.run();
    let img = h.render().expect("render with wgpu");
    let px = [img.width() as usize, img.height() as usize];
    (egui::ColorImage::from_rgba_unmultiplied(px, img.as_raw()), h)
}

/// Y, Cb, Cr in 0..255 of `rgb` by `colour`'s matrix and range.
fn encode(rgb: [f64; 3], colour: YuvColour) -> [u8; 3] {
    let (kr, kb) = match colour.matrix {
        Matrix::Bt601 => (0.299, 0.114),
        Matrix::Bt709 => (0.2126, 0.0722),
        Matrix::Bt2020 => (0.2627, 0.0593),
    };
    let [r, g, b] = rgb;
    let y = kr * r + (1.0 - kr - kb) * g + kb * b;
    let (cb, cr) = ((b - y) / (2.0 - 2.0 * kb), (r - y) / (2.0 - 2.0 * kr));
    let (ys, yo, cs) = match colour.range {
        Range::Limited => (219.0, 16.0, 224.0),
        Range::Full => (255.0, 0.0, 255.0),
    };
    let q = |v: f64| v.round().clamp(0.0, 255.0) as u8;
    [q(yo + ys * y), q(128.0 + cs * cb), q(128.0 + cs * cr)]
}

/// A 16 × 8 picture of one colour.
fn solid(rgb: [f64; 3], colour: YuvColour, format: PixelFormat) -> Arc<Picture> {
    let [y, u, v] = encode(rgb, colour);
    let plane = |w: u32, h: u32, bytes: &[u8]| Plane {
        data: bytes.repeat((w * h) as usize),
        stride: w * bytes.len() as u32,
    };
    let planes = match format {
        PixelFormat::I420 => vec![plane(16, 8, &[y]), plane(8, 4, &[u]), plane(8, 4, &[v])],
        PixelFormat::Nv12 => vec![plane(16, 8, &[y]), plane(8, 4, &[u, v])],
        other => panic!("{other:?} is not YUV"),
    };
    Arc::new(Picture::new(16, 8, format, colour, planes).expect("valid"))
}

#[test]
fn each_matrix_range_and_layout_turns_into_the_colour_encoded() {
    let rgb = [0.75, 0.25, 0.5];
    let mut cases = Vec::new();
    for matrix in [Matrix::Bt601, Matrix::Bt709, Matrix::Bt2020] {
        for range in [Range::Limited, Range::Full] {
            for format in [PixelFormat::I420, PixelFormat::Nv12] {
                cases.push(solid(rgb, YuvColour { matrix, range }, format));
            }
        }
    }
    let n = cases.len();
    let drawn = cases.clone();
    let (img, _) = render([40.0 * n as f32, 40.0], &Theme::LIGHT, move |p, pictures| {
        pictures.begin();
        for (i, pic) in drawn.iter().enumerate() {
            let r = Rect::from_min_size(pos2(40.0 * i as f32, 0.0), vec2(40.0, 40.0));
            pictures.picture(r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), pic);
        }
        if let Some(s) = pictures.finish() {
            p.add(s);
        }
    });
    let want = rgb.map(|c| (c * 255.0).round() as i32);
    for i in 0..n {
        let px = img[(40 * i + 20, 20)].to_array();
        let got = [px[0], px[1], px[2]].map(i32::from);
        assert!(
            got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 3),
            "case {i} ({:?}): {got:?} for {want:?}",
            cases[i].colour()
        );
    }
}

#[test]
fn a_picture_is_uploaded_once_and_kept_by_its_arc() {
    let pic = solid([0.5; 3], YuvColour::default(), PixelFormat::I420);
    let kept = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&kept);
    let (_, mut h) = render([40.0, 40.0], &Theme::LIGHT, move |p, pictures| {
        seen.lock().expect("one thread").push(pictures.kept());
        pictures.begin();
        pictures.picture(
            Rect::from_min_size(pos2(0.0, 0.0), vec2(40.0, 40.0)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            &pic,
        );
        if let Some(s) = pictures.finish() {
            p.add(s);
        }
    });
    for _ in 0..3 {
        h.run();
        h.render().expect("render");
    }
    let kept = kept.lock().expect("one thread");
    let last = *kept.last().expect("frames ran");
    assert_eq!(last.0, 1, "one picture, uploaded once: {kept:?}");
    assert_eq!(last.1, 16 * 8 + 2 * 8 * 4, "its three planes' bytes");
}

/// A 16 × 8 picture of `format` filled with `texel`, its rows `pad` bytes apart beyond their width.
fn filled(format: PixelFormat, texel: &[u8], pad: u32) -> Arc<Picture> {
    let stride = 16 * texel.len() as u32 + pad;
    let row: Vec<u8> = texel.repeat(16).into_iter().chain(std::iter::repeat_n(0, pad as usize)).collect();
    let plane = Plane { data: row.repeat(8), stride };
    Arc::new(Picture::new(16, 8, format, YuvColour::default(), vec![plane]).expect("valid"))
}

/// Draws `pictures` in 40-point cells from the left; the image.
fn draw_row(pictures: Vec<Arc<Picture>>) -> egui::ColorImage {
    let n = pictures.len();
    let (img, _) = render([40.0 * n as f32, 40.0], &Theme::LIGHT, move |p, gpu| {
        gpu.begin();
        for (i, pic) in pictures.iter().enumerate() {
            let r = Rect::from_min_size(pos2(40.0 * i as f32, 0.0), vec2(40.0, 40.0));
            gpu.picture(r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), pic);
        }
        if let Some(s) = gpu.finish() {
            p.add(s);
        }
    });
    img
}

fn close(px: [u8; 4], want: [u8; 3]) -> bool {
    px.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 3)
}

#[test]
fn gray_rgb_and_rgba_pictures_show_their_colours() {
    let img = draw_row(vec![
        filled(PixelFormat::Gray, &[128], 0),
        // rows padded: the stride is read, not the width
        filled(PixelFormat::Rgb, &[200, 100, 50], 5),
        filled(PixelFormat::Rgba, &[10, 200, 30, 255], 0),
        filled(PixelFormat::Rgba, &[255, 0, 0, 0], 0),
    ]);
    let at = |i: usize| img[(40 * i + 20, 20)].to_array();
    assert!(close(at(0), [128; 3]), "gray: {:?}", at(0));
    assert!(close(at(1), [200, 100, 50]), "rgb: {:?}", at(1));
    assert!(close(at(2), [10, 200, 30]), "rgba: {:?}", at(2));
    let bg = Theme::LIGHT.colors.bg.to_array();
    assert!(
        close(at(3), [bg[0], bg[1], bg[2]]),
        "fully transparent shows the background: {:?} for {bg:?}",
        at(3)
    );
}

#[test]
fn gray_and_rgb_pictures_are_kept_by_their_arc_with_their_texture_bytes() {
    let pics = [
        filled(PixelFormat::Gray, &[1], 0),
        filled(PixelFormat::Rgb, &[1, 2, 3], 0),
        filled(PixelFormat::Rgba, &[1, 2, 3, 4], 0),
    ];
    let kept = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&kept);
    let (_, mut h) = render([120.0, 40.0], &Theme::LIGHT, move |p, gpu| {
        seen.lock().expect("one thread").push(gpu.kept());
        gpu.begin();
        for (i, pic) in pics.iter().enumerate() {
            let r = Rect::from_min_size(pos2(40.0 * i as f32, 0.0), vec2(40.0, 40.0));
            gpu.picture(r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), pic);
        }
        if let Some(s) = gpu.finish() {
            p.add(s);
        }
    });
    for _ in 0..3 {
        h.run();
        h.render().expect("render");
    }
    let kept = kept.lock().expect("one thread");
    // gray one byte a texel; RGB is uploaded as RGBA, four
    assert_eq!(*kept.last().expect("frames ran"), (3, 128 + 128 * 4 + 128 * 4), "{kept:?}");
}

/// Stills as a host's frame source: one frame a second, the pictures decoded by `eventfull_image`.
struct StillsSource {
    clock: eventfull_time::ClockKey,
    index: eventfull_picture::FixedRate,
    stills: Mutex<eventfull_image::Stills>,
}

impl eventfull_view::frames::FrameSource for StillsSource {
    fn clock(&self) -> eventfull_time::ClockKey {
        self.clock
    }
    fn index(&self) -> &dyn eventfull_picture::FrameIndex {
        &self.index
    }
    fn size(&self) -> [u32; 2] {
        [16, 8]
    }
    fn picture(&self, ordinal: u64, _: eventfull_view::frames::PictureSize) -> Option<Arc<Picture>> {
        use eventfull_picture::{FrameShape, VideoRead};
        let t = self.index.frame(ordinal)?.span.start();
        let f = self.stills.lock().expect("one thread").frame_at(t, FrameShape::Planes).ok()??;
        Some(f.picture)
    }
}

/// A PNG and a JPEG on disk, read as stills by `eventfull_image`, show in the frame view with their colours: the
/// PNG's red, the JPEG's green.
#[test]
fn a_png_and_a_jpeg_show_in_the_frame_view_with_their_colours() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let solid = |c: [u8; 3]| filled(PixelFormat::Rgb, &c, 0);
    let mut png = Vec::new();
    let red = solid([255, 0, 0]);
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut png),
        &red.planes()[0].data,
        16,
        8,
        image::ExtendedColorType::Rgb8,
    )
    .expect("png");
    std::fs::write(dir.path().join("1.png"), png).expect("write");
    std::fs::write(dir.path().join("2.jpg"), eventfull_image::encode_jpeg(&solid([0, 255, 0]), 100).expect("jpeg")).expect("write");
    let c = clock();
    let period = eventfull_time::Period::of_rate(&c, SampleRate::new(Magnitude::ratio(1, 1))).expect("an exact period");
    let source = Arc::new(StillsSource {
        clock: c.key(),
        index: eventfull_picture::FixedRate {
            timing: eventfull_time::SeriesTiming { start: Tick(0), period },
            len: 2,
            keyframe_every: 1,
        },
        stills: Mutex::new(eventfull_image::Stills::open(dir.path(), eventfull_time::Ticks(S)).expect("opens")),
    });
    for (t, want) in [(Tick(S / 2), [255, 0, 0]), (Tick(S + S / 2), [0, 255, 0])] {
        let theme = Theme::DARK;
        let source = Arc::clone(&source);
        let mut fv = FrameView::new();
        let (img, _) = render([160.0, 80.0], &theme, move |p, pictures| {
            fv.update(&*source, Some(t));
            paint_frame_view(p, Rect::from_min_size(pos2(0.0, 0.0), vec2(160.0, 80.0)), &theme, pictures, &fv);
        });
        assert!(close(img[(80, 40)].to_array(), want), "at {t:?}: {:?} for {want:?}", img[(80, 40)]);
    }
}

/// The frame view at `cursor` over the sample video, in `size`.
fn frame_view(theme: &Theme, size: [f32; 2], cursor: Option<Tick>) -> (egui::ColorImage, egui_kittest::Harness<'static>) {
    let (video, theme) = (video(), *theme);
    let mut fv = FrameView::new();
    render(size, &theme, move |p, pictures| {
        fv.update(&*video, cursor);
        paint_frame_view(p, Rect::from_min_size(pos2(0.0, 0.0), vec2(size[0], size[1])), &theme, pictures, &fv);
    })
}

fn snapshot(mut h: egui_kittest::Harness<'static>, name: &str) {
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// The frame view at 1.5 s, frame 45, fitted 16:9 with a letterbox; its first bar is 75 % white.
fn the_frame_view_shows_the_cursors_frame_fitted(theme: &Theme, name: &str) {
    let (img, h) = frame_view(theme, [400.0, 260.0], Some(Tick(S + S / 2)));
    let shown = fit(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 260.0)), [320, 180]);
    assert_eq!((shown.width(), shown.height()), (400.0, 225.0), "16:9 letterboxed");
    let px = img[(10, shown.min.y as usize + 10)].to_array();
    assert!(px.iter().take(3).all(|c| c.abs_diff(191) <= 3), "75 % white: {px:?}");
    assert_eq!(img[(200, 5)].to_array(), [0, 0, 0, 255], "the letterbox");
    snapshot(h, name);
}

#[test]
fn frame_view_light() {
    the_frame_view_shows_the_cursors_frame_fitted(&Theme::LIGHT, "frame_view_light");
}

#[test]
fn frame_view_dark() {
    the_frame_view_shows_the_cursors_frame_fitted(&Theme::DARK, "frame_view_dark");
}

#[test]
fn frame_view_off_the_frames_says_so() {
    let (_, h) = frame_view(&Theme::LIGHT, [400.0, 260.0], Some(Tick(-1)));
    snapshot(h, "frame_view_none");
}

/// Lays `lane` out of `video` over `window` seconds, `cursor` marked, for a body of `size` with time along `o`.
fn lay(lane: &mut PictureLane, video: &SampleVideo, p: &Painter, (o, size): (Orientation, [f32; 2]), window: (f64, f64), cursor: Tick) {
    let c = clock();
    let w = Window::new(AxisAnchor::new(c.key(), Tick(0)), FloatSecs::of(window.0), FloatSecs::of(window.1)).expect("a window");
    let (along, across) = match o {
        Orientation::Horizontal => (size[0], size[1]),
        Orientation::Vertical => (size[1], size[0]),
    };
    let axis = TimeAxis::new(&c, w, Viewport::new(f64::from(along)).expect("a length"), NO_SPANS, IdleMode::Folded).expect("an axis");
    let input = PictureLaneInput {
        clock: &c,
        map: None,
        axis: &axis,
        orientation: o,
        thickness: across,
        pixels_per_point: p.ctx().pixels_per_point(),
        cursor: Some(cursor),
    };
    lane.layout(video, &input).expect("laid out");
}

/// The picture lane over `window` seconds, `cursor` marked, in a body of `size`.
fn lane(
    theme: &Theme,
    o: Orientation,
    size: [f32; 2],
    window: (f64, f64),
    cursor: Tick,
) -> (egui::ColorImage, egui_kittest::Harness<'static>) {
    let (video, theme) = (video(), *theme);
    let mut lane = PictureLane::default();
    render(size, &theme, move |p, pictures| {
        lay(&mut lane, &video, p, (o, size), window, cursor);
        let body = Rect::from_min_size(pos2(0.0, 0.0), vec2(size[0], size[1]));
        paint_picture_lane(p, body, o, &theme, pictures, &lane);
    })
}

/// The picture lane of [lane] as the widget draws it (TL-38): its body handed to [GpuLanes] as a surface, its marks
/// painted over it.
fn lane_in_provider(theme: &Theme, o: Orientation, size: [f32; 2], window: (f64, f64), cursor: Tick) -> egui::ColorImage {
    let (video, theme) = (video(), *theme);
    let mut lane = PictureLane::default();
    let (builder, render_state) = gpu_harness();
    let mut lanes: Option<GpuLanes> = None;
    let mut h = builder.with_size(vec2(size[0], size[1])).build_ui(move |ui: &mut Ui| {
        if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
            return;
        }
        let p = ui.ctx().layer_painter(egui::LayerId::background());
        p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
        let provider = lanes.get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
        lay(&mut lane, &video, &p, (o, size), window, cursor);
        let body = Rect::from_min_size(pos2(0.0, 0.0), vec2(size[0], size[1]));
        p.rect_filled(body, 0.0, theme.colors.surface);
        let surface = Surface {
            track: LaneTrack::of(TrackId(1)),
            rect: body,
            clip: body,
            orientation: o,
            body: Body::Pictures(&lane),
            layer: Layer::default(),
            focus: None,
            highlight: None,
            filter: None,
            kept: &eventfull_timeline::kept::Kept::default(),
        };
        paint_lane(&p, provider, &theme, &surface);
    });
    h.run();
    let img = h.render().expect("render with wgpu");
    let px = [img.width() as usize, img.height() as usize];
    egui::ColorImage::from_rgba_unmultiplied(px, img.as_raw())
}

/// The widget's picture lane, drawn by [GpuLanes], shows what [paint_picture_lane] draws: the same pictures and the
/// cursor's outline, pixel for pixel.
#[test]
fn gpu_lanes_draw_a_picture_lane_as_its_painter_does() {
    let at = (Orientation::Horizontal, [600.0, 36.0], (1.0, 0.25), Tick(S + S / 10));
    let (alone, _) = lane(&Theme::LIGHT, at.0, at.1, at.2, at.3);
    let through = lane_in_provider(&Theme::LIGHT, at.0, at.1, at.2, at.3);
    assert_eq!(alone.resolution(), through.resolution());
    let differ = alone.pixels().iter().zip(through.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differ, 0, "{differ} pixels differ");
    let lit = through.pixels().iter().filter(|c| **c != Theme::LIGHT.colors.surface).count();
    assert!(lit > through.pixels().len() / 2, "pictures drawn: {lit} pixels off the surface colour");
}

/// Zoomed in: a quarter second over 600 points, 80 a frame, tiles of 64: each frame its own tile; the cursor's frame
/// 33 outlined.
#[test]
fn picture_lane_in_h_light() {
    let (img, h) = lane(&Theme::LIGHT, Orientation::Horizontal, [600.0, 36.0], (1.0, 0.25), Tick(S + S / 10));
    let accent = Theme::LIGHT.colors.accent.to_array();
    let outline = img[(3 * 80 + 30, 0)].to_array();
    assert!(
        outline.iter().zip(accent).take(3).all(|(a, b)| a.abs_diff(b) <= 3),
        "frame 33's tile outlined: {outline:?}"
    );
    snapshot(h, "picture_lane_in_h_light");
}

/// Zoomed out: a minute over 600 points, a key a second: a tile for each 8 keys, placed from the keys.
#[test]
fn picture_lane_out_h_dark() {
    let (_, h) = lane(&Theme::DARK, Orientation::Horizontal, [600.0, 36.0], (0.0, 60.0), Tick(30 * S));
    snapshot(h, "picture_lane_out_h_dark");
}

/// Time down: tiles as long as the picture is high.
#[test]
fn picture_lane_v_light() {
    let (_, h) = lane(&Theme::LIGHT, Orientation::Vertical, [96.0, 400.0], (2.0, 2.0), Tick(3 * S));
    snapshot(h, "picture_lane_v_light");
}

/// The frame number the frame view shows in `img` (400 × 260), read from the counter along the picture's bottom.
fn counter(img: &egui::ColorImage) -> u64 {
    let bits = eventfull_datagen::video::COUNTER_BITS;
    (0..bits).fold(0, |n, i| {
        let x = ((f64::from(i) + 0.5) * 400.0 / f64::from(bits)) as usize;
        let on = img[(x, 230)].to_array()[0] > 128;
        (n << 1) | u64::from(on)
    })
}

/// Playing on the transport's own clock moves the cursor, and the frame view shows the frame under it: half a second
/// at a time is 15 frames at 30 a second, and at 2× 30.
#[test]
fn the_frame_view_plays_with_the_transport() {
    let play = eventfull_view::ManualPlayClock::new();
    let clocked: std::sync::Arc<dyn eventfull_view::PlayClock> = std::sync::Arc::new(play.clone());
    let w = Window::new(AxisAnchor::new(clock().key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(4.0)).expect("a window");
    let mut view = eventfull_view::ViewState::new(clock(), w).expect("a view");
    view.set_cursor(Some(Tick(0)));
    view.transport_mut().forward();
    view.advance(&clocked, None).expect("play starts");
    let mut shown = Vec::new();
    for k in 0..4 {
        if k == 2 {
            view.transport_mut().forward();
            view.advance(&clocked, None).expect("2x from here");
        }
        play.step(FloatSecs::of(0.5));
        view.advance(&clocked, None).expect("played");
        let (img, _) = frame_view(&Theme::DARK, [400.0, 260.0], view.cursor());
        shown.push(counter(&img));
    }
    assert_eq!(shown, [15, 30, 60, 90]);
}
