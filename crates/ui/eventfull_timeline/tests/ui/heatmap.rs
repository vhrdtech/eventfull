//! A grid track's heat-map lane in the widget (TL-223): its raster drawn over the lane with the chirp's line where the
//! frequency axis puts it, the axis' ticks in the head, and the card under the pointer reading frequency and level.

use egui::pos2;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_datagen::spectrum::{SPECTRUM_BINS, bin_hz, chirp_hz};
use eventfull_samples::store::SampleStore;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;

use eventfull_timeline::widget::TimelineOptions;

use crate::widget::{SIZE, State, harness_of, harness_themed, settle, state_of, until};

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

/// The lane is laid out as a heat map, and at a time the rendered lane's darkest pixel lies on the chirp's line: the
/// light theme's map runs pale to dark.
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
        let loudest = (y0..y1).min_by_key(|y| light(*y)).expect("rows");
        let up = f64::from(y1 as f32 - loudest as f32) / f64::from(y1 - y0);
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
    h.hover_at(pos2(rect.center().x, rect.max.y - up * rect.height()));
    until(&mut h, "the card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    // the chirp's line is 1e-2 over the floor: −20 dB, beside the track's name
    let level = h.query_by_label_contains(" dB").expect("the level");
    let text = level.accesskit_node().value().unwrap_or_default();
    assert!(text.starts_with("\u{2212}20"), "{text}");
    assert!(h.query_by_label("frequency").is_some(), "the coordinate's row");
    assert!(h.query_all_by_label("kHz").next().is_some(), "its unit");
}

/// With time down, the lane runs down the window, the frequency axis from left to right and its ticks along the head's
/// bottom; at a time the darkest pixel across lies on the chirp's line.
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
    let loudest = (x0..x1).min_by_key(|x| light(*x)).expect("columns");
    let across = f64::from(loudest - x0) / f64::from(x1 - x0);
    let want = up_of(chirp_hz(s));
    assert!((across - want).abs() < 0.05, "at {s} s the line is {across} across the lane, the chirp {want}");
    h.snapshot_options("heatmap_lane_down", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
}

/// Each theme draws the lane in its own colour map: on the light theme the quiet floor is pale, near the white
/// background, and the chirp dark; on the dark theme the floor is dark and the chirp bright. The light theme's
/// snapshot is `heatmap_lane`'s.
#[test]
fn each_theme_draws_the_lane_in_its_own_colour_map() {
    for (egui_theme, name) in [(egui::Theme::Light, "heatmap_lane"), (egui::Theme::Dark, "heatmap_lane_dark")] {
        let state = state_of(SampleStore::with_spectrogram(3).expect("sample store"));
        let mut h = harness_themed(state, (TimelineOptions::default(), SIZE), Some(egui_theme));
        settle(&mut h, 8);
        let mic = spectrogram(&h);
        let rect = timeline(&h).lane_rect(mic).expect("the spectrogram on screen");
        let img = h.render().expect("render with wgpu (software renderer is fine)");
        let ppp = h.ctx.pixels_per_point();
        let light = |p: egui::Pos2| {
            img.get_pixel((p.x * ppp) as u32, (p.y * ppp) as u32)
                .0
                .iter()
                .take(3)
                .map(|c| u32::from(*c))
                .sum::<u32>()
        };
        // at 1 s: the chirp's line, and the floor halfway between it and the top
        let x = rect.min.x + rect.width() / 2.0;
        let chirp = rect.max.y - up_of(chirp_hz(1.0)) as f32 * rect.height();
        let (line, floor) = (light(pos2(x, chirp)), light(pos2(x, f32::midpoint(chirp, rect.min.y))));
        match egui_theme {
            egui::Theme::Light => assert!(floor > 600 && line < floor, "{name}: a pale floor {floor}, a darker line {line}"),
            egui::Theme::Dark => assert!(floor < 150 && line > floor, "{name}: a dark floor {floor}, a brighter line {line}"),
        }
        if egui_theme == egui::Theme::Dark {
            h.snapshot_options(name, &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
        }
    }
}

/// A grid track's info names it a grid of its frequency cells a time step and counts its time steps, not a series of
/// one channel.
#[test]
fn a_grid_tracks_info_names_it_a_grid() {
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(mic);
    crate::info::read(&mut h, mic);
    let o = timeline(&h).overview(mic).expect("the overview");
    assert!(o.line.starts_with("grid · frequency × time"), "{}", o.line);
    let [steps, cells, mean] = &o.numbers;
    assert!(steps.caption.ends_with(" time steps"), "{steps:?}");
    let bins: String = cells.value.chars().filter(char::is_ascii_digit).collect();
    assert_eq!(bins, SPECTRUM_BINS.to_string(), "{cells:?}");
    assert!(mean.caption.starts_with("mean of "), "{mean:?}");
}

/// A grid track without a time step and with the producer's note draws the note over its span, from 0.5 s to 1 s:
/// its text across the middle of the span, nothing after it.
#[test]
fn a_noted_empty_grid_draws_its_note_over_its_span() {
    let mut h = harness_of(state_of(SampleStore::with_noted_grid(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let t = timeline(&h);
    let Some(Body::Heatmap(lane)) = t.body(mic) else {
        panic!("a heat-map lane, not {:?}", t.body(mic).map(|_| ()))
    };
    let note = lane.note.as_ref().expect("the note laid out");
    assert_eq!(note.text, eventfull_samples::grid::NOTED_TEXT);
    let rect = t.lane_rect(mic).expect("the lane on screen");
    // the view spans 2 s over the lanes' width from tick 0
    let want = (f64::from(rect.width()) / 4.0, f64::from(rect.width()) / 2.0);
    assert!(
        (note.along.0 - want.0).abs() < 1.0 && (note.along.1 - want.1).abs() < 1.0,
        "{:?}, not {want:?}",
        note.along
    );
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let ppp = h.ctx.pixels_per_point();
    h.snapshot_options("heatmap_noted", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
    // the pixels darker than the lane's background in a band across its middle
    let ys = ((rect.center().y - 12.0) * ppp) as u32..((rect.center().y + 12.0) * ppp) as u32;
    let dark = |s: (f32, f32)| {
        let x = |s: f32| ((rect.min.x + rect.width() * s / 2.0) * ppp) as u32;
        let dark = |x: u32, y: u32| img.get_pixel(x, y).0.iter().take(3).all(|c| *c < 200);
        (x(s.0)..x(s.1)).flat_map(|x| ys.clone().map(move |y| (x, y))).filter(|(x, y)| dark(*x, *y)).count()
    };
    assert!(dark((0.55, 0.95)) > 10, "the note's text across the middle of its span");
    assert_eq!(dark((1.05, 1.95)), 0, "nothing after the span");
}

/// A heat-map lane's menu offers the colour maps, the theme's marked, and no lane colour: a heat map draws its levels
/// in its map (TL-258). A choice is kept in the lane's settings, and the theme's own drops it.
#[test]
fn a_heat_map_lane_s_menu_offers_colour_maps_not_a_lane_colour() {
    use eventfull_view::heatmap::ColourMap;
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    crate::widget::open_menu(&mut h, mic);
    assert!(h.query_by_label("purple").is_none(), "no lane colour on a heat map");
    assert!(h.query_by_label("red-purple").is_some(), "the light theme's map");
    for map in ColourMap::ALL.into_iter().filter(|m| *m != ColourMap::RedPurple) {
        assert!(h.query_by_label(map.name()).is_some(), "{} offered", map.name());
    }
    let chosen = |h: &egui_kittest::Harness<'_, State>| h.state().layout.lane(mic).and_then(|d| d.heat_map);
    crate::widget::menu_click(&mut h, "viridis");
    assert_eq!(chosen(&h), Some(ColourMap::Viridis), "kept with the lane's settings");
    crate::widget::menu_click(&mut h, "red-purple");
    assert_eq!(chosen(&h), None, "back to the theme's");
}

/// Each colour map draws the lane in its own colours: the quiet floor at its low end, the chirp's line toward its high
/// end, lighter on every map but red-purple, which runs pale to dark (TL-258).
#[test]
fn each_colour_map_draws_the_lane_in_its_colours() {
    use eventfull_view::heatmap::{ColourMap, LevelsShown};
    let mut failed = Vec::new();
    for map in ColourMap::ALL {
        let mut st = state_of(SampleStore::with_spectrogram(3).expect("sample store"));
        let mic = *st.sample.more.first().expect("the spectrogram's track");
        let lane = st.layout.lane_mut(mic);
        lane.heat_map = Some(map);
        // the noise at the map's low end
        lane.set_levels(Some(LevelsShown::Quietest));
        let mut h = harness_of(st);
        settle(&mut h, 8);
        let rect = timeline(&h).lane_rect(mic).expect("the spectrogram on screen");
        let img = h.render().expect("render with wgpu (software renderer is fine)");
        let ppp = h.ctx.pixels_per_point();
        let pixel = |p: egui::Pos2| {
            let [r, g, b, _] = img.get_pixel((p.x * ppp) as u32, (p.y * ppp) as u32).0;
            [r, g, b]
        };
        let x = rect.min.x + rect.width() / 2.0;
        let chirp = rect.max.y - up_of(chirp_hz(1.0)) as f32 * rect.height();
        let (line, floor) = (pixel(pos2(x, chirp)), pixel(pos2(x, f32::midpoint(chirp, rect.min.y))));
        let low = map.colour(0.0).expect("a colour");
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 40);
        assert!(near(floor, low), "{}: the floor {floor:?} near the map's low end {low:?}", map.name());
        let light = |c: [u8; 3]| c.iter().map(|c| u32::from(*c)).sum::<u32>();
        if map == ColourMap::RedPurple {
            assert!(light(line) < light(floor), "{}: a darker line {line:?} over {floor:?}", map.name());
        } else {
            assert!(light(line) > light(floor), "{}: a lighter line {line:?} over {floor:?}", map.name());
        }
        let name = format!("heatmap_lane_{}", map.name().replace('-', "_"));
        if let Err(e) = h.try_snapshot_options(&name, &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400)) {
            failed.push(e.to_string());
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// A falling lane draws its fixed axis from the top (TL-270): at a time the darkest pixel lies as far down the lane as
/// the chirp's frequency lies up the axis.
#[test]
fn a_falling_lane_draws_the_low_end_on_top() {
    use eventfull_view::heatmap::AxisDirection;
    let mut st = state_of(SampleStore::with_spectrogram(3).expect("sample store"));
    let mic = *st.sample.more.first().expect("the spectrogram's track");
    st.layout.lane_mut(mic).fixed_axis = AxisDirection::Falling;
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let t = timeline(&h);
    let Some(Body::Heatmap(lane)) = t.body(mic) else {
        panic!("a heat-map lane, not {:?}", t.body(mic).map(|_| ()))
    };
    assert_eq!(lane.direction, AxisDirection::Falling);
    let rect = t.lane_rect(mic).expect("the spectrogram on screen");
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let ppp = h.ctx.pixels_per_point();
    for s in [0.5, 1.5] {
        let x = rect.min.x + rect.width() * (s / 2.0) as f32;
        let light = |y: u32| img.get_pixel((x * ppp) as u32, y).0.iter().take(3).map(|c| u32::from(*c)).sum::<u32>();
        let (y0, y1) = ((rect.min.y * ppp).ceil() as u32, (rect.max.y * ppp).floor() as u32);
        let loudest = (y0..y1).min_by_key(|y| light(*y)).expect("rows");
        let down = f64::from(loudest - y0) / f64::from(y1 - y0);
        let want = up_of(chirp_hz(s));
        assert!((down - want).abs() < 0.03, "at {s} s the line is {down} down the lane, the chirp {want}");
    }
    h.snapshot_options("heatmap_lane_falling", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
}

/// The heat-map lane's menu turns the fixed axis' low end to the top and back, kept with the lane's settings (TL-270).
#[test]
fn the_menu_puts_the_low_end_on_top() {
    use eventfull_view::heatmap::AxisDirection;
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let direction = |h: &egui_kittest::Harness<'_, State>| h.state().layout.lane(mic).map(|d| d.fixed_axis);
    crate::widget::open_menu(&mut h, mic);
    crate::widget::menu_click(&mut h, "Top");
    assert_eq!(direction(&h), Some(AxisDirection::Falling), "kept with the lane's settings");
    crate::widget::menu_click(&mut h, "Bottom");
    assert_eq!(direction(&h), Some(AxisDirection::Rising), "back to rising");
}

/// Clicks the name `level` under the open menu's bar of levels.
fn pick_level(h: &mut egui_kittest::Harness<'_, State>, level: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, level).click();
    h.run_steps(3);
}

/// A heat-map lane in decibels takes the levels it shows from its menu (TL-294): 60 dB starts its range that far below
/// its top, the quietest area's average leaves out what is fainter, and picking what the host set for every lane drops
/// the choice. A choice is kept with the lane's settings.
#[test]
fn a_heat_map_lane_s_menu_sets_the_levels_it_shows() {
    use eventfull_view::heatmap::{LevelSpan, LevelsShown};
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let range = |h: &egui_kittest::Harness<'_, State>| match timeline(h).body(mic) {
        Some(Body::Heatmap(lane)) => lane.range,
        _ => panic!("the spectrogram laid out"),
    };
    let own = |h: &egui_kittest::Harness<'_, State>| h.state().layout.lane(mic).and_then(eventfull_view::LaneDef::levels);
    let all = range(&h);
    crate::widget::open_menu(&mut h, mic);
    pick_level(&mut h, "60");
    let sixty = LevelsShown::Span(LevelSpan::new(60));
    assert_eq!(own(&h), Some(sixty), "kept with the lane's settings");
    settle(&mut h, 8);
    let r = range(&h);
    assert!((r.lo - (r.hi - 60.0)).abs() < 1e-9, "sixty below the top: {r:?}");
    crate::widget::menu_click(&mut h, "Quietest area");
    assert_eq!(own(&h), Some(LevelsShown::Quietest));
    settle(&mut h, 8);
    let quietest = range(&h);
    assert!(quietest.lo > all.lo + 1.0 && quietest.lo < r.lo, "over the lowest level: {quietest:?} of {all:?}");
    crate::widget::menu_click(&mut h, "Below top");
    assert_eq!(own(&h), None, "the host's default kept as none");
    settle(&mut h, 8);
    assert_eq!(range(&h), all, "every level again");

    let timeline = h.state_mut().timeline.as_mut().expect("timeline");
    timeline.set_levels_default(LevelsShown::Quietest);
    settle(&mut h, 8);
    assert_eq!(range(&h), quietest, "a lane without a choice of its own follows the host");
    pick_level(&mut h, "all");
    settle(&mut h, 8);
    assert_eq!((own(&h), range(&h)), (Some(LevelsShown::All), all), "a lane's own choice over the host's");
    crate::widget::menu_click(&mut h, "Quietest area");
    settle(&mut h, 8);
    assert_eq!((own(&h), range(&h)), (None, quietest), "back to the host's");
}

/// A host sets how wide a heat-map lane's colours span at least (TL-368); a lane with levels of its own choice shows
/// those alone.
#[test]
fn a_host_sets_the_least_span_of_a_lane_without_a_choice() {
    use eventfull_view::heatmap::{LevelSpan, LevelsShown};
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let range = |h: &egui_kittest::Harness<'_, State>| match timeline(h).body(mic) {
        Some(Body::Heatmap(lane)) => lane.range,
        _ => panic!("the spectrogram laid out"),
    };
    let own = range(&h);
    let timeline = h.state_mut().timeline.as_mut().expect("timeline");
    timeline.set_least_level_span(Some(LevelSpan::new(200)));
    settle(&mut h, 8);
    let wide = range(&h);
    assert_eq!((wide.lo, wide.hi), (own.lo, own.lo + 200.0), "up from the same low end");
    h.state_mut().layout.lane_mut(mic).set_levels(Some(LevelsShown::All));
    settle(&mut h, 8);
    assert_eq!(range(&h), own, "the levels held alone");
}

/// "Start at" and "Low end", one under the other in a spectrogram's menu, have buttons of one width (TL-333).
#[test]
fn the_buttons_of_start_at_and_low_end_are_equally_wide() {
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    crate::widget::open_menu(&mut h, mic);
    let rect = |label: &str| h.get_by_role_and_label(egui::accesskit::Role::RadioButton, label).rect();
    let (start, low) = (rect("Below top"), rect("Bottom"));
    assert!((start.width() - low.width()).abs() <= 1.0, "{start:?} {low:?}");
    assert!((start.right() - low.right()).abs() <= 1.0, "{start:?} {low:?}");
}

/// A heat map slides under a view that moves by parts of a pixel, as while playing (TL-299): each frame is the last
/// one moved by whole pixels, no column changing its colours on the way.
#[test]
fn a_heat_map_slides_without_walking() {
    let mut h = harness_of(state_of(SampleStore::with_spectrogram(3).expect("sample store")));
    settle(&mut h, 8);
    let mic = spectrogram(&h);
    let rect = timeline(&h).lane_rect(mic).expect("the spectrogram on screen");
    let px_s = 2.0 / f64::from(rect.width());
    let ppp = h.ctx.pixels_per_point();
    let (y0, y1) = ((rect.min.y * ppp).ceil() as u32 + 2, (rect.max.y * ppp).floor() as u32 - 2);
    let mut last = h.render().expect("render with wgpu (software renderer is fine)");
    // the lane may reach past the window's edge
    let (x0, x1) = ((rect.min.x * ppp).ceil() as u32 + 2, ((rect.max.x * ppp).floor() as u32).min(last.width()) - 2);
    for frame in 0..6 {
        h.state_mut().view.pan(eventfull_time::FloatSecs::of(2.4 * px_s)).expect("panned");
        settle(&mut h, 8);
        let now = h.render().expect("render with wgpu (software renderer is fine)");
        let differing = |shift: u32| {
            let cells = (y0..y1).flat_map(|y| (x0..x1 - shift).map(move |x| (x, y)));
            cells.filter(|(x, y)| last.get_pixel(x + shift, *y) != now.get_pixel(*x, *y)).count()
        };
        let least = (1..=4).map(differing).min().expect("shifts");
        assert_eq!(least, 0, "frame {frame}: pixels changed besides the move");
        last = now;
    }
}
