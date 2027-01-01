//! What a run kept in memory dropped, painted: an event lane and a series lane over a run whose bound dropped its
//! oldest pieces draw the stretch up to the start of the last item dropped hatched on the stripe colour, never as the
//! bare background of a lane without items, and its open end fades out unhatched; time the run still holds is not
//! hatched.

use egui::{Rect, Ui, pos2, vec2};
use eventfull_samples::series::LiveSeries;
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::theme::Theme;

use eventfull_view::events::{CountScale, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::series::{Channels, SeriesLaneInput, SeriesTrack};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::{gpu_harness, with_lanes};

const LEN_PX: f32 = 600.0;
const LANE_PX: f32 = 40.0;
/// Seconds written: past the smallest bound several times.
const SECONDS: u64 = 600;

/// Lays out and paints the events lane in the top band and the first series lane under it, once the theme's fonts
/// are bound; where each lane's dropped stretch ends, 0 for none.
fn lanes(ui: &Ui, live: &LiveSeries, theme: &Theme) -> Option<(f64, f64)> {
    if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
        return None;
    }
    let clock = eventfull_samples::ns_clock().expect("the clock");
    #[expect(clippy::cast_precision_loss, reason = "a few hundred seconds")]
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(SECONDS as f64)).expect("a window");
    let axis =
        TimeAxis::new(&clock, w, Viewport::new(f64::from(LEN_PX)).expect("a length"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let r = live.memory_reader().expect("in memory").expect("a reader");
    let run = eventfull_core::RunId { record: [0; 16], nonce: 0 };
    let reads = eventfull_store::JoinedReads::new(run, r.event_reads(live.events()).expect("reads"), None);
    let (flags, width, look) = (
        FlagTable::default(),
        |s: &str| s.len() as f64 * 7.0,
        |_: u64, _: u32, _: &mut eventfull_view::Texts| {},
    );
    let ev = eventfull_view::events::layout(
        &reads,
        &EventLaneInput {
            axis: &axis,
            clock: &clock,
            map: None,
            orientation: Orientation::Horizontal,
            across_px: f64::from(LANE_PX),
            flags: &flags,
            glyph: GroupGlyph::default(),
            scale: CountScale::default(),
            labels: false,
            width: &width,
            line_px: 14.0,
            look: &look,
            shown_at: None,
            explain: false,
            rows: None,
        },
    )
    .expect("an event lane");
    let track = SeriesTrack::open(&r, *live.series().first().expect("a series")).expect("a track");
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: &axis,
        clock: &clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: f64::from(LANE_PX),
        channels: Channels::Overlay,
        unit: "".into(),
        names: &[],
        value: &Default::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    let se = eventfull_view::series::layout(&r, &track, &input).expect("a series lane");
    let p = ui.ctx().layer_painter(egui::LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let body = |k: f32| Rect::from_min_size(pos2(0.0, k * LANE_PX), vec2(LEN_PX, LANE_PX));
    crate::paint_events(&p, body(0.0), Orientation::Horizontal, theme, &ev);
    crate::paint_series(&p, body(1.0), Orientation::Horizontal, theme, &se);
    let end = |d: Option<eventfull_view::DroppedMark>| d.map_or(0.0, |d| d.along.1);
    Some((end(ev.dropped), end(se.dropped)))
}

/// Renders the two lanes of `live`; the picture and where each lane's dropped stretch ends.
fn render(live: LiveSeries, theme: &Theme) -> (egui::ColorImage, (f64, f64)) {
    let theme = *theme;
    let ends = std::sync::Arc::new(std::sync::Mutex::new((0.0, 0.0)));
    let out = std::sync::Arc::clone(&ends);
    let (builder, render_state) = gpu_harness();
    let mut h = builder.with_size(vec2(LEN_PX, 2.0 * LANE_PX)).build_ui(with_lanes(render_state, move |ui| {
        if let Some(ends) = lanes(ui, &live, &theme) {
            *out.lock().expect("one thread") = ends;
        }
    }));
    h.run();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let ends = *ends.lock().expect("one thread");
    let size = [img.width() as usize, img.height() as usize];
    (egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), ends)
}

/// Counts of the pixels of lane `lane` from `xs` (points) near the background, the stripe and the hatch's ink, and
/// all of them, its edges left out.
fn count(img: &egui::ColorImage, theme: &Theme, lane: u32, xs: std::ops::Range<u32>) -> (usize, usize, usize, usize) {
    let (bg, stripe, ink) = (theme.colors.bg.to_array(), theme.colors.stripe.to_array(), theme.colors.ink4.to_array());
    let near = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).take(3).all(|(x, y)| x.abs_diff(y) <= 2);
    let ys = (lane * LANE_PX as u32 + 2)..((lane + 1) * LANE_PX as u32 - 2);
    let (mut on_bg, mut striped, mut hatch, mut all) = (0, 0, 0, 0);
    for x in xs {
        for y in ys.clone() {
            let px = img[(x as usize, y as usize)].to_array();
            all += 1;
            on_bg += usize::from(near(px, bg));
            striped += usize::from(near(px, stripe));
            hatch += usize::from(near(px, ink));
        }
    }
    (on_bg, striped, hatch, all)
}

/// Points before a dropped stretch's end where its hatch stops: its open end fades out over 8.
const OPEN_END_PX: u32 = 10;

/// In both lanes the dropped stretch is hatched: its pixels are the stripe colour or the hatch's ink, and the lane's
/// background shows nowhere in it; its open end carries no hatch.
#[test]
fn dropped_stretches_are_hatched() {
    let mut live = LiveSeries::in_memory(MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a run in memory");
    for _ in 0..SECONDS {
        live.second().expect("a second");
    }
    let theme = Theme::LIGHT;
    let (img, (ev_end, se_end)) = render(live, &theme);
    assert_ne!(theme.colors.bg, theme.colors.stripe, "the stripe tells from the background");
    for (lane, end) in [(0u32, ev_end), (1, se_end)] {
        assert!(end > 40.0, "lane {lane}: a stretch dropped, to {end}");
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "points of a small window")]
        let end = end as u32;
        let (on_bg, striped, hatch, all) = count(&img, &theme, lane, 2..end - OPEN_END_PX);
        assert_eq!(on_bg, 0, "lane {lane}: no background pixel of {all}");
        assert!(striped * 2 > all, "lane {lane}: {striped} of {all} pixels the stripe");
        assert!(hatch * 20 > all, "lane {lane}: {hatch} of {all} pixels the hatch's ink");
        let (_, _, hatch, all) = count(&img, &theme, lane, end - 6..end);
        assert_eq!(hatch, 0, "lane {lane}: the open end unhatched, {all} pixels");
    }
}

/// A quiet events track whose items were all dropped, while the run holds the series' newer samples: its lane is
/// hatched up to the start of its last item dropped and nowhere over the time the run holds.
#[test]
fn a_quiet_track_wholly_dropped_is_hatched_only_where_it_dropped() {
    let mut live = LiveSeries::in_memory(MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a run in memory");
    for _ in 0..60 {
        live.second().expect("a second");
    }
    for _ in 60..SECONDS {
        live.second_without_events().expect("a second");
    }
    let theme = Theme::LIGHT;
    let (img, (ev_end, _)) = render(live, &theme);
    assert!(ev_end > 40.0 && ev_end < f64::from(LEN_PX) / 5.0, "the events' stretch ends early: {ev_end}");
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "points of a small window")]
    let end = ev_end as u32;
    let (_, _, hatch, all) = count(&img, &theme, 0, 2..end - OPEN_END_PX);
    assert!(hatch * 20 > all, "{hatch} of {all} pixels the hatch's ink");
    let (on_bg, striped, hatch, all) = count(&img, &theme, 0, end + 2..LEN_PX as u32 - 2);
    assert_eq!((striped, hatch), (0, 0), "the time held is neither striped nor hatched, {all} pixels");
    assert_eq!(on_bg, all, "the time held shows the lane's background");
}
