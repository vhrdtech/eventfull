//! Pictures, read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

use std::io::Cursor;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use egui::PaintCallbackInfo;
use egui::emath::TSTransform;
use egui::epaint::{BandPoint, BandShape, ClippedShape, PaintCallback, PathShape, PathStroke};
use egui::text::FontDefinitions;
use egui::{Align2, Color32, Context, FontId, Mesh, Painter, Pos2, RawInput, Rect, Shape, Stroke, StrokeKind, Theme, Ui, Vec2, pos2, vec2};
use egui_wgpu::{Callback, CallbackResources, CallbackTrait, ScreenDescriptor, wgpu};
use eventfull_export_picture::{
    Drawing, ExportError, FrameRing, MissingPixels, Offscreen, PICTURE_REGIONS_MAX, PICTURE_SIDE_MAX, PictureError, PictureFact,
    PictureSize, Pictured, Pixels, Progress, Readiness, SVG_SHAPES_MAX, save_png, write_png, write_svg,
};
use usvg::roxmltree::Document;

/// A name that would break out of its place if it were not escaped.
const TRACK: &str = r#"<b>&""#;

const PAGE: Vec2 = vec2(200.0, 100.0);

fn go_on(_: Progress) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

fn size(points: Vec2, scale: f32) -> PictureSize {
    PictureSize::new(points, scale).expect("a small picture")
}

fn facts() -> Vec<PictureFact> {
    let fact = |name: &str, value: &str| PictureFact { name: name.to_owned(), value: value.to_owned() };
    vec![fact("Track", TRACK), fact("Größe → Ω", "3 µs\nand more"), fact("", "nameless")]
}

/// What `paint` paints on a page, with the fonts it is painted with.
fn painted(paint: impl Fn(&Painter)) -> (Vec<ClippedShape>, FontDefinitions) {
    let ctx = Context::default();
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, PAGE)),
        ..RawInput::default()
    };
    let mut output = ctx.run_ui(input, |ui| paint(ui.painter()));
    let shapes = std::mem::take(&mut output.shapes);
    output.drop_without_applying_deltas();
    (shapes, ctx.fonts(|fonts| fonts.definitions().clone()))
}

fn drawing(paint: impl Fn(&Painter)) -> Result<Drawing, PictureError> {
    let (shapes, fonts) = painted(paint);
    Drawing::new(shapes, size(PAGE, 2.0), Color32::WHITE, &fonts)
}

/// A lane with its name, an axis with ticks, and a curve cut to the lane.
fn timeline(painter: &Painter) {
    let ink = Stroke::new(1.0, Color32::BLACK);
    let lane = Rect::from_min_max(pos2(50.0, 10.0), pos2(190.0, 70.0));
    painter.rect(lane, 4.0, Color32::from_gray(240), ink, StrokeKind::Inside);
    painter.text(pos2(4.0, 12.0), Align2::LEFT_TOP, TRACK, FontId::proportional(12.0), Color32::BLACK);
    painter.line_segment([pos2(50.0, 80.0), pos2(190.0, 80.0)], ink);
    for tick in 0u8..3 {
        let x = 50.0 + 70.0 * f32::from(tick);
        painter.line_segment([pos2(x, 80.0), pos2(x, 84.0)], ink);
        painter.text(pos2(x, 86.0), Align2::CENTER_TOP, format!("{tick} ms"), FontId::monospace(9.0), Color32::DARK_GRAY);
    }
    let curve = (0u8..=16).map(|at| pos2(40.0 + 10.0 * f32::from(at), if at % 4 < 2 { 20.0 } else { 60.0 }));
    painter.with_clip_rect(lane).line(curve.collect(), Stroke::new(1.5, Color32::from_rgb(0, 90, 200)));
    painter.circle(pos2(120.0, 40.0), 5.0, Color32::from_rgba_unmultiplied(255, 0, 0, 128), Stroke::NONE);
}

fn svg(drawing: &Drawing, pixels: Option<&Pixels>) -> String {
    let mut out = Vec::new();
    write_svg(&mut out, drawing, pixels, (TRACK, &facts()), &go_on).expect("the picture is written");
    String::from_utf8(out).expect("an SVG is UTF-8")
}

/// Pixels of one colour, as large as [PAGE] at a scale of 2.
fn plain(color: [u8; 4]) -> Pixels {
    Pixels::from_premultiplied([400, 200], color.repeat(400 * 200)).expect("as many as the size says")
}

/// How many paths and pictures `group` holds.
fn count(group: &usvg::Group) -> (usize, usize) {
    group.children().iter().fold((0, 0), |(paths, images), node| match node {
        usvg::Node::Group(inner) => {
            let (more_paths, more_images) = count(inner);
            (paths + more_paths, images + more_images)
        }
        usvg::Node::Path(_) => (paths + 1, images),
        usvg::Node::Image(_) => (paths, images + 1),
        usvg::Node::Text(_) => (paths, images),
    })
}

fn parsed(svg: &str) -> usvg::Tree {
    usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default()).expect("usvg reads the SVG")
}

#[test]
fn a_small_timeline_is_the_golden_svg() {
    let drawing = drawing(timeline).expect("a few shapes");
    assert!(!drawing.needs_pixels(), "a timeline of lines and text holds no picture");
    let svg = svg(&drawing, None);
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/timeline.svg");
    eventfull_export_testkit::golden(golden, svg.as_bytes());
    let tree = parsed(&svg);
    assert_eq!((tree.size().width(), tree.size().height()), (PAGE.x, PAGE.y));
    // The ground, the lane with its edge, the axis, three ticks, the curve and the circle.
    assert_eq!(count(tree.root()), (9, 0));
}

#[test]
fn a_name_of_signs_stays_the_text_it_is() {
    let svg = svg(&drawing(timeline).expect("a few shapes"), None);
    let document = Document::parse(&svg).expect("the SVG is XML");
    let texts = |tag: &str| -> Vec<&str> {
        let of_tag = document.descendants().filter(|node| node.has_tag_name(tag));
        of_tag.filter_map(|node| node.text()).collect()
    };
    assert_eq!(texts("title"), [TRACK]);
    assert_eq!(texts("text"), [TRACK, "0 ms", "1 ms", "2 ms"], "text can be searched, spaces and all");
    assert!(texts("desc").concat().contains("Track: <b>&\""), "the description names the track");
    assert!(texts("b").is_empty(), "no name became an element");
}

#[test]
fn text_stands_where_the_view_put_it() {
    let at = pos2(20.0, 30.0);
    let drawing = drawing(|painter| {
        painter.text(at, Align2::LEFT_TOP, "wide", FontId::monospace(10.0), Color32::RED);
    });
    let svg = svg(&drawing.expect("one text"), None);
    let document = Document::parse(&svg).expect("the SVG is XML");
    let text = document.descendants().find(|node| node.has_tag_name("text")).expect("the text is an element");
    let number = |name: &str| text.attribute(name).and_then(|value| value.parse::<f32>().ok()).expect("a number");
    assert_eq!(number("x"), at.x);
    assert!(
        (at.y + 5.0..at.y + 14.0).contains(&number("y")),
        "y is the baseline, below the top: {}",
        number("y")
    );
    assert!(
        (20.0..30.0).contains(&number("textLength")),
        "four characters of 10 points: {}",
        number("textLength")
    );
    assert_eq!(text.attribute("fill"), Some("#ff0000"));
    assert!(
        text.attribute("font-family").is_some_and(|family| family.ends_with("monospace")),
        "a PC without the font finds one"
    );
}

#[test]
fn a_curve_keeps_only_the_points_that_differ() {
    let points: Vec<Pos2> = (0u16..1000).map(|at| pos2(10.0 + f32::from(at / 100), 20.0)).collect();
    let drawing = drawing(move |painter| {
        painter.add(PathShape {
            points: points.clone(),
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke: PathStroke::new(1.0, Color32::BLACK),
        });
    });
    let svg = svg(&drawing.expect("one curve"), None);
    let document = Document::parse(&svg).expect("the SVG is XML");
    let path = document.descendants().find(|node| node.has_tag_name("path")).and_then(|node| node.attribute("d"));
    assert_eq!(path.map(|path| path.matches('L').count()), Some(9), "ten places, a thousand points");
}

/// What the GPU draws.
fn callback(rect: Rect) -> Shape {
    Shape::Callback(PaintCallback { rect, callback: Arc::new(()) })
}

#[test]
fn what_has_no_shape_is_embedded_and_named() {
    let mut drawing = drawing(|painter| {
        painter.add(callback(Rect::from_min_size(pos2(10.0, 10.0), vec2(40.0, 20.0))));
        // Over the first: both are one picture, or the one above would lie beside it.
        let mut shaded = Mesh::default();
        shaded.colored_vertex(pos2(30.0, 20.0), Color32::RED);
        shaded.colored_vertex(pos2(60.0, 20.0), Color32::GREEN);
        shaded.colored_vertex(pos2(60.0, 40.0), Color32::BLUE);
        shaded.add_triangle(0, 1, 2);
        painter.add(shaded);
        painter.add(callback(Rect::from_min_size(pos2(120.0, 60.0), vec2(30.0, 20.0))));
    })
    .expect("three shapes");
    assert_eq!(drawing.pictured().collect::<Vec<_>>(), [Pictured::Drawn, Pictured::Shading]);
    assert_eq!(drawing.take_raster().len(), 3, "each is rendered");
    let mut out = Vec::new();
    let error = write_svg(&mut out, &drawing, None, ("", &[]), &go_on).expect_err("the pictures are missing");
    let ExportError::Write(error) = error else { panic!("{error}") };
    assert!(error.get_ref().is_some_and(|source| source.is::<MissingPixels>()), "{error}");
    let svg = svg(&drawing, Some(&plain([0, 0, 128, 128])));
    assert_eq!(count(parsed(&svg).root()), (1, 2), "the ground and two pictures");
    let document = Document::parse(&svg).expect("the SVG is XML");
    let image = document.descendants().find(|node| node.has_tag_name("image")).expect("the first picture");
    let sides = ["x", "y", "width", "height"].map(|name| image.attribute(name).unwrap_or_default());
    assert_eq!(sides, ["9.5", "9.5", "51", "31"], "both places, and a pixel around them");
}

#[test]
fn many_places_become_few_pictures() {
    let drawing = drawing(|painter| {
        for (row, column) in (0u8..20).flat_map(|row| (0u8..40).map(move |column| (row, column))) {
            let min = pos2(f32::from(column) * 5.0, f32::from(row) * 5.0);
            painter.add(callback(Rect::from_min_size(min + vec2(1.0, 1.0), vec2(1.0, 1.0))));
        }
    });
    let svg = svg(&drawing.expect("800 places"), Some(&plain([0, 0, 0, 255])));
    let (_, images) = count(parsed(&svg).root());
    assert!((1..=PICTURE_REGIONS_MAX).contains(&images), "{images} pictures");
}

#[test]
fn a_mesh_of_one_colour_is_a_shape() {
    let drawing = drawing(|painter| {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_size(pos2(10.0, 10.0), vec2(20.0, 20.0)), Color32::GOLD);
        painter.add(mesh);
    })
    .expect("one mesh");
    assert!(!drawing.needs_pixels());
    assert_eq!(count(parsed(&svg(&drawing, None)).root()), (2, 0), "the ground and the mesh");
}

/// A band of changing width is a path, moved by the transform its shape carries; a cleared place shows the ground.
#[test]
fn a_band_and_a_cleared_place_are_shapes() {
    let points = vec![BandPoint::new(10.0, 20.0..=30.0), BandPoint::new(30.0, 10.0..=40.0)];
    let clip_rect = Rect::from_min_size(Pos2::ZERO, PAGE);
    let mut band = ClippedShape::new(clip_rect, Shape::Band(BandShape::filled(points, Color32::GOLD)));
    band.transform_after_tessellation = TSTransform::from_translation(vec2(100.0, 0.0));
    let cleared = Rect::from_min_size(pos2(5.0, 50.0), vec2(20.0, 10.0));
    let shapes = vec![band, ClippedShape::new(clip_rect, Shape::Clear(cleared))];
    let drawing = Drawing::new(shapes, size(PAGE, 1.0), Color32::WHITE, &FontDefinitions::empty()).expect("two shapes");
    assert!(!drawing.needs_pixels());
    let tree = parsed(&svg(&drawing, None));
    let boxes = tree.root().children().iter().filter_map(|node| node.abs_bounding_box());
    let boxes: Vec<_> = boxes.map(|b| [b.left(), b.top(), b.right(), b.bottom()]).collect();
    let page = [0.0, 0.0, PAGE.x, PAGE.y];
    assert_eq!(
        boxes,
        [page, [110.0, 10.0, 130.0, 40.0], [5.0, 50.0, 25.0, 60.0]],
        "the ground, the band, the cleared place"
    );
}

#[test]
fn too_many_shapes_name_the_way_out() {
    let shape = Shape::line_segment([pos2(1.0, 1.0), pos2(9.0, 9.0)], Stroke::new(1.0, Color32::BLACK));
    let clip_rect = Rect::from_min_size(Pos2::ZERO, PAGE);
    let shapes = vec![ClippedShape::new(clip_rect, shape); SVG_SHAPES_MAX + 1];
    let error = Drawing::new(shapes, size(PAGE, 1.0), Color32::WHITE, &FontDefinitions::empty()).expect_err("one too many");
    assert!(matches!(error, PictureError::TooManyShapes), "{error}");
    assert!(error.to_string().contains("PNG"), "{error}");
}

#[test]
fn a_size_over_a_limit_is_refused() {
    let side = PICTURE_SIDE_MAX as f32;
    assert!(PictureSize::new(vec2(side, 10.0), 1.0).is_ok(), "the limit itself fits");
    let wide = PictureSize::new(vec2(side / 2.0, 10.0), 2.5).expect_err("the scale counts");
    assert!(matches!(wide, PictureError::TooLarge { pixels: [20_480, 25] }), "{wide}");
    for (points, scale) in [(vec2(0.0, 10.0), 1.0), (PAGE, 0.0), (PAGE, -1.0), (PAGE, f32::NAN), (-PAGE, -1.0)] {
        assert!(matches!(PictureSize::new(points, scale), Err(PictureError::Empty)), "{points:?} at {scale}");
    }
    let limits = wgpu::Limits {
        max_texture_dimension_2d: 8_192,
        max_buffer_size: 1 << 20,
        ..wgpu::Limits::default()
    };
    let side = size(vec2(9_000.0, 10.0), 1.0).fits(&limits).expect_err("over the GPU's side");
    assert!(matches!(side, PictureError::GpuSide { side_max: 8_192, .. }), "{side}");
    let memory = size(vec2(1_000.0, 1_000.0), 1.0).fits(&limits).expect_err("over the GPU's memory");
    assert!(matches!(memory, PictureError::GpuMemory { .. }), "{memory}");
    assert!(size(PAGE, 1.0).fits(&limits).is_ok());
}

#[test]
fn a_png_tells_where_it_is_from() {
    let pixels = Pixels::from_premultiplied([2, 1], vec![128, 0, 0, 128, 0, 0, 255, 255]).expect("two pixels");
    let mut out = Vec::new();
    write_png(&mut out, &pixels, 2.0, &facts(), &go_on).expect("the picture is written");
    let mut reader = png::Decoder::new(Cursor::new(out)).read_info().expect("the PNG is read");
    let mut colours = vec![0; reader.output_buffer_size().expect("a small picture")];
    reader.next_frame(&mut colours).expect("the pixels are read");
    assert_eq!(colours, [255, 0, 0, 128, 0, 0, 255, 255], "the colours are not premultiplied");
    let info = reader.info();
    let texts = info.utf8_text.iter().map(|chunk| {
        let text = chunk.get_text().expect("the text is read");
        (chunk.keyword.as_str(), chunk.translated_keyword.as_str(), text)
    });
    let texts: Vec<_> = texts.collect();
    let want = [
        ("Track", "", TRACK),
        ("Größe ? ?", "Größe → Ω", "3 µs\nand more"),
        ("Comment", "", "nameless"),
    ];
    assert_eq!(texts, want.map(|(keyword, whole, text)| (keyword, whole, text.to_owned())));
    let dims = info.pixel_dims.expect("the scale is told");
    // 96 points to an inch, two pixels to a point.
    assert_eq!((dims.xppu, dims.yppu), (7_559, 7_559));
    assert!(matches!(dims.unit, png::Unit::Meter));
}

#[test]
fn a_stopped_picture_leaves_no_file() {
    let folder = std::env::temp_dir().join(format!("eventfull_export_picture-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder for the test");
    let path = folder.join("stopped.png");
    let stop = |progress: Progress| {
        if progress.rows > 0 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let stopped = save_png(&path, &plain([1, 2, 3, 255]), 1.0, &[], &stop);
    let left = std::fs::read_dir(&folder).expect("the folder is read").count();
    std::fs::remove_dir_all(&folder).expect("the folder is the test's own");
    assert!(matches!(stopped, Err(ExportError::Stopped)), "{stopped:?}");
    assert_eq!(left, 0, "neither the file nor a part of it stays");
}

/// Counts how often the GPU gets it ready.
struct Prepared(Arc<AtomicU32>);

impl CallbackTrait for Prepared {
    fn prepare(
        &self,
        _: &wgpu::Device,
        _: &wgpu::Queue,
        _: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        _: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Vec::new()
    }

    fn paint(&self, _: PaintCallbackInfo, _: &mut wgpu::RenderPass<'static>, _: &CallbackResources) {}
}

/// A light that is lit over several passes gets ready on the GPU in each, not in the last alone (TL-374).
#[test]
fn what_the_gpu_draws_gets_ready_in_every_pass() {
    let (_, state) = eventfull_headless::gpu_harness::<()>();
    let app = Context::default();
    app.run_ui(RawInput::default(), |_| {}).drop_without_applying_deltas();
    let mut offscreen = Offscreen::new(&app, &state, size(PAGE, 1.0), None, String::new()).expect("a small picture");
    let prepared = Arc::new(AtomicU32::new(0));
    let mut passes = 0;
    let mut view = |ui: &mut Ui, _: &egui_wgpu::RenderState| {
        assert_eq!(prepared.load(Ordering::Relaxed), passes, "those of the passes before are ready");
        passes += 1;
        let light = Callback::new_paint_callback(ui.max_rect(), Prepared(Arc::clone(&prepared)));
        ui.painter().add(light);
        if passes < 5 { Readiness::Waiting } else { Readiness::Ready }
    };
    let painted = (0u8..10).find_map(|at| offscreen.layout(Duration::from_secs(u64::from(at)), &mut view).expect("the view is laid out"));
    assert!(painted.is_some(), "the view gets ready");
    assert_eq!(prepared.load(Ordering::Relaxed), 4, "the last is left to the drawing");
}

/// A film goes on with one context and one ring, and each frame shows its own moment.
#[test]
fn a_film_goes_on_from_frame_to_frame() {
    const FRAMES: u8 = 8;
    let (_, state) = eventfull_headless::gpu_harness::<()>();
    let app = Context::default();
    app.run_ui(RawInput::default(), |_| {}).drop_without_applying_deltas();
    let mut offscreen = Offscreen::new(&app, &state, size(PAGE, 1.0), None, String::new()).expect("a small picture");
    let mut ring = FrameRing::new();
    let mut seen = Vec::new();
    let mut bytes = Vec::new();
    let mut take = |ring: &mut FrameRing| {
        while ring.take(|pixels| pixels.copy_to(&mut bytes)).expect("the frame is drawn").is_none() {
            ring.wait(Duration::from_secs(1)).expect("the GPU is there");
        }
        assert_eq!(bytes.len(), (PAGE.x * PAGE.y) as usize * 4, "no gaps between the rows");
        seen.push(*bytes.first().expect("a pixel"));
    };
    let mut passes = Vec::new();
    for number in 0..FRAMES {
        let mut of_frame = 0;
        let mut view = |ui: &mut Ui, _: &egui_wgpu::RenderState| {
            of_frame += 1;
            ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::from_gray(number * 20));
            Readiness::Ready
        };
        let since = Duration::from_millis(u64::from(number) * 40);
        let painted = (0..5).find_map(|_| offscreen.layout(since, &mut view).expect("laid out")).expect("ready");
        passes.push(of_frame);
        if !ring.has_room() {
            let refused = offscreen.render_into(&mut ring, Vec::new(), Color32::BLACK);
            assert!(refused.is_err(), "a full ring takes no frame");
            take(&mut ring);
        }
        offscreen.render_into(&mut ring, painted.shapes, painted.ground).expect("there is room");
        offscreen.next_frame();
    }
    while !ring.is_empty() {
        take(&mut ring);
    }
    assert_eq!(seen, (0..FRAMES).map(|number| number * 20).collect::<Vec<_>>(), "in their order, none twice");
    assert_eq!(passes, [3, 1, 1, 1, 1, 1, 1, 1], "a frame that is ready takes one pass");
}

#[test]
fn a_view_is_laid_out_again_and_read_back() {
    let (_, state) = eventfull_headless::gpu_harness::<()>();
    let app = Context::default();
    app.run_ui(RawInput::default(), |_| {}).drop_without_applying_deltas();
    let asked = size(PAGE, 1.5);
    let caption = "Bench run, 24 Dec 2026".to_owned();
    let mut offscreen = Offscreen::new(&app, &state, asked, Some(Theme::Light), caption).expect("a small picture");
    let (mut passes, mut body) = (0, Rect::NOTHING);
    let mut view = |ui: &mut Ui, _: &egui_wgpu::RenderState| {
        passes += 1;
        body = ui.max_rect();
        ui.painter()
            .rect_filled(Rect::from_min_size(Pos2::ZERO, vec2(20.0, 20.0)), 0.0, Color32::from_rgb(200, 10, 30));
        if passes < 5 { Readiness::Waiting } else { Readiness::Ready }
    };
    let painted = (0u8..10).find_map(|at| offscreen.layout(Duration::from_secs(u64::from(at)), &mut view).expect("the view is laid out"));
    let painted = painted.expect("the view gets ready");
    assert_eq!(passes, 5, "it is asked until it is ready, and no longer");
    assert!(body.height() < PAGE.y, "the line below the view has room: {body:?}");
    assert!((body.width() - PAGE.x).abs() < f32::EPSILON, "the view keeps its width: {body:?}");
    let mut readback = offscreen.render(painted.shapes, painted.ground);
    let pixels = (0u16..2_000).find_map(|_| {
        let pixels = readback.poll().expect("the GPU draws the picture");
        if pixels.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        pixels
    });
    let pixels = pixels.expect("the GPU answers within ten seconds");
    assert_eq!(pixels.size(), [300, 150]);
    let mut out = Vec::new();
    write_png(&mut out, &pixels, asked.scale(), &[], &go_on).expect("the picture is written");
    let mut reader = png::Decoder::new(Cursor::new(out)).read_info().expect("the PNG is read");
    let mut colours = vec![0; reader.output_buffer_size().expect("a small picture")];
    reader.next_frame(&mut colours).expect("the pixels are read");
    let at = |x: usize, y: usize| colours.get((y * 300 + x) * 4..).and_then(|rest| rest.first_chunk::<4>()).copied();
    assert_eq!(at(10, 10), Some([200, 10, 30, 255]), "the view's colour, not changed on the way");
    assert_eq!(at(290, 10), Some(painted.ground.to_array()), "the ground of the light theme");
}

#[test]
fn a_picture_shows_in_egui_with_its_transparency() {
    let pixels = Pixels::from_premultiplied([2, 1], vec![128, 0, 0, 128, 0, 0, 255, 255]).expect("two pixels");
    let image = pixels.image();
    assert_eq!(image.resolution(), [2, 1]);
    let colours = [
        egui::Color32::from_rgba_premultiplied(128, 0, 0, 128),
        egui::Color32::from_rgb(0, 0, 255),
    ];
    assert_eq!(image.pixels(), colours);
}
