//! The dashed zero line of a series lane's rows (TL-308): the same colour in every row, on whole pixels.

use egui::{Color32, LayerId, Rect, pos2, vec2};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{Theme, contrast};
use eventfull_view::Orientation;
use eventfull_view::series::{Lane, SeriesLane, Zero};

use crate::{body_shape, gpu_harness, with_lanes};

const BODY: Rect = Rect::from_min_max(pos2(10.0, 10.0), pos2(210.0, 130.0));

/// Four rows 30 points thick: zero in the middle, at either edge, and past the range.
fn rows() -> SeriesLane {
    let mut lane = SeriesLane::default();
    for (k, zero) in [Zero::At(14.3), Zero::At(33.0), Zero::Under, Zero::At(116.7)].into_iter().enumerate() {
        lane.lanes.push(Lane {
            across0: k as f64 * 30.0,
            across1: k as f64 * 30.0 + 30.0,
            channels: k..k + 1,
            name: None,
            ticks: 0..0,
            zero: Some(zero),
        });
    }
    lane
}

/// Each row that holds zero draws its line in the theme's colour, one row of whole pixels thick, first, last and at a
/// bound; the row that does not draws none.
#[test]
fn every_row_that_holds_zero_draws_its_line() {
    for theme in [Theme::LIGHT, Theme::DARK] {
        for ppp in [1.0, 1.25, 2.0] {
            let (builder, render_state) = gpu_harness();
            let ui = with_lanes(render_state, move |ui| {
                let p = ui.ctx().layer_painter(LayerId::background());
                p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
                let shape = body_shape(&p, &theme, (BODY, Orientation::Horizontal), (Body::Series(&rows()), None));
                p.add(shape.expect("lines to draw"));
            });
            let mut h = builder.with_size(vec2(220.0, 140.0)).with_pixels_per_point(ppp).build_ui(ui);
            h.run();
            let image = h.render().expect("a picture");
            let near = |p: &image::Rgba<u8>, c: Color32| p.0.iter().zip(c.to_array()).all(|(a, b)| a.abs_diff(b) <= 2);
            let lines = |row: u32| {
                let px = |v: f32| (v * ppp).round() as u32;
                let from = BODY.top() + row as f32 * 30.0;
                (px(from)..px(from + 30.0))
                    .filter(|y| (0..image.width()).any(|x| near(image.get_pixel(x, *y), theme.colors.zero_line)))
                    .count()
            };
            let thick = ppp.floor() as usize;
            assert_eq!([0, 1, 2, 3].map(lines), [thick, thick, 0, thick], "{ppp} pixels per point");
        }
    }
}

/// The zero line stands out more than the grid in both themes, and less than the ink of texts.
#[test]
fn the_zero_line_is_a_step_stronger_than_the_grid() {
    for c in [Theme::LIGHT.colors, Theme::DARK.colors] {
        let on = |line| contrast(line, c.bg);
        assert!(on(c.line) < on(c.zero_line) && on(c.zero_line) < on(c.ink4));
        assert!(on(c.grid) < on(c.zero_line));
    }
}
