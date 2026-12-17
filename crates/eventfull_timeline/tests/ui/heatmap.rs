//! A grid track's heat-map lane in the widget (TL-223): its raster drawn over the lane with the chirp's line where the
//! frequency axis puts it, the axis' ticks in the head, and the card under the pointer reading frequency and level.

use egui::pos2;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_datagen::spectrum::{SPECTRUM_BINS, bin_hz, chirp_hz};
use eventfull_samples::store::SampleStore;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;

use crate::widget::{State, harness_of, settle, state_of, until};

fn spectrogram(h: &egui_kittest::Harness<'_, State>) -> eventfull_core::TrackId {
    *h.state().sample.more.first().expect("the spectrogram's track")
}

fn timeline<'a>(h: &'a egui_kittest::Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("timeline")
}

/// How far up the lane frequency `hz` lies, 0 at its bottom to 1 at its top: the bins' cells from the lowest's low
/// edge to the highest's high edge.
fn up_of(hz: f64) -> f64 {
    (hz + bin_hz(1) / 2.0) / (bin_hz(SPECTRUM_BINS - 1) + bin_hz(1))
}

/// The lane is laid out as a heat map, and at a time the rendered lane's brightest pixel lies on the chirp's line.
#[test]
fn a_grid_track_draws_as_a_heat_map_following_the_chirp() {
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let t = timeline(&h);
    let Some(Body::Heatmap(lane)) = t.body(mic) else {
        panic!("a heat-map lane, not {:?}", t.body(mic).map(|_| ()))
    };
    assert!(lane.columns > 0 && lane.rows > 0, "a raster");
    let rect = t.lane_rect(mic).expect("the spectrogram on screen");
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let ppp = h.ctx.pixels_per_point();
    // the view spans 2 s over the lanes' width from tick 0
    for s in [0.5, 1.5] {
        let x = rect.min.x + rect.width() * (s / 2.0) as f32;
        let light = |y: u32| img.get_pixel((x * ppp) as u32, y).0.iter().take(3).map(|c| u32::from(*c)).sum::<u32>();
        let (y0, y1) = ((rect.min.y * ppp).ceil() as u32, (rect.max.y * ppp).floor() as u32);
        let brightest = (y0..y1).max_by_key(|y| light(*y)).expect("rows");
        let up = f64::from(y1 as f32 - brightest as f32) / f64::from(y1 - y0);
        let want = up_of(chirp_hz(s));
        assert!((up - want).abs() < 0.03, "at {s} s the line is {up} up the lane, the chirp {want}");
    }
    h.snapshot_options("heatmap_lane", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
}

/// The pointer on the chirp's line shows the card: the time, the frequency there and its level in dB.
#[test]
fn the_card_reads_frequency_and_level_under_the_pointer() {
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let rect = timeline(&h).lane_rect(mic).expect("the spectrogram on screen");
    let up = up_of(chirp_hz(1.0)) as f32;
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    h.hover_at(pos2(rect.center().x, rect.max.y - up * rect.height()));
    until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    let level = h.query_by_label_contains("level").expect("the level's line");
    // the chirp's line is 1e-2 over the floor: −20 dB
    let text = level.accesskit_node().value().unwrap_or_default();
    assert!(text.starts_with("level \u{2212}20") && text.ends_with(" dB"), "{text}");
    let frequency = h.query_by_label_contains("frequency").expect("the frequency's line");
    let text = frequency.accesskit_node().value().unwrap_or_default();
    assert!(text.ends_with(" kHz"), "{text}");
}

/// With time down, the lane runs down the window, the frequency axis from left to right and its ticks along the head's
/// bottom; at a time the brightest pixel across lies on the chirp's line.
#[test]
fn time_down_the_frequency_runs_across_from_the_left() {
    let mut st = state_of(SampleStore::with_spectrogram(3).expect("sample store"));
    st.layout.arrangement.orientation = eventfull_view::Orientation::Vertical;
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let rect = timeline(&h).lane_rect(mic).expect("the spectrogram on screen");
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let ppp = h.ctx.pixels_per_point();
    let s = 1.0;
    let y = rect.min.y + rect.height() * (s / 2.0) as f32;
    let light = |x: u32| img.get_pixel(x, (y * ppp) as u32).0.iter().take(3).map(|c| u32::from(*c)).sum::<u32>();
    let (x0, x1) = ((rect.min.x * ppp).ceil() as u32, (rect.max.x * ppp).floor() as u32);
    let brightest = (x0..x1).max_by_key(|x| light(*x)).expect("columns");
    let across = f64::from(brightest - x0) / f64::from(x1 - x0);
    let want = up_of(chirp_hz(s));
    assert!((across - want).abs() < 0.05, "at {s} s the line is {across} across the lane, the chirp {want}");
    h.snapshot_options("heatmap_lane_down", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
}
