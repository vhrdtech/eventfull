//! Lanes in a colour family (TL-161): a state lane's bands take the shade of their value's category in the lane's
//! family, read back from the rendered frame.

use egui::{Rect, Ui, pos2, vec2};
use eventfull_core::ColourFamily;
use eventfull_samples::{Item, events_run, ns_clock};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_view::colour::{LaneColour, SHADES};
use eventfull_view::events::{EventLane, EventLayers, StateLaneInput, layout_states_into, value_category};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Texts, TimeAxis, Viewport, Window};

use crate::{gpu_harness, with_lanes};

const LEN_PX: f32 = 600.0;
const LANE_PX: f32 = 40.0;
const S: i64 = 1_000_000_000;
/// The states, one a second from 0, and the run's end.
const MODES: [&str; 4] = ["idle", "run", "stop", "fault"];
const END_S: i64 = 4;
/// Opacity of the fill of a mark drawn in its lane's colour, as the painter's.
const FILL_ALPHA: f32 = 0.18;

/// Renders `board` at `size`, as the frame reads back.
pub(crate) fn render(size: egui::Vec2, board: impl FnMut(&mut Ui) + 'static) -> egui::ColorImage {
    let (builder, render_state) = gpu_harness();
    let mut h = builder.with_size(size).build_ui(with_lanes(render_state, board));
    h.run();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let size = [img.width() as usize, img.height() as usize];
    egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw())
}

/// Lays out the modes' state lane across [LEN_PX] and paints it in `colour`, once the theme's fonts are bound.
fn states(ui: &Ui, theme: &Theme, colour: LaneColour) {
    if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
        return;
    }
    let clock = ns_clock().expect("a clock");
    let items = MODES.iter().zip(0..).map(|(m, k)| Item {
        start: Tick(k * S),
        end: Tick(k * S),
        flags: 0,
        payload: m.as_bytes().to_vec(),
    });
    let run = events_run(clock.clone(), "mode", items).expect("the modes' run");
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, END_S as f64).expect("a window");
    let axis =
        TimeAxis::new(&clock, w, Viewport::new(f64::from(LEN_PX)).expect("a length"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let reads = run.reads().expect("reads");
    let input = StateLaneInput {
        axis: &axis,
        clock: &clock,
        across_px: f64::from(LANE_PX),
        labels: false,
        width: &|s: &str| s.len() as f64 * 7.0,
        line_px: 14.0,
        look: &|_: u64, _: u32, _: &mut Texts| {},
        category: &|_| None,
        end: Some(Tick(END_S * S)),
    };
    let mut lane = EventLane::default();
    layout_states_into(EventLayers::One(&reads), &input, &mut lane).expect("a state lane");
    let p = ui.ctx().layer_painter(egui::LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let body = Rect::from_min_size(pos2(0.0, 0.0), vec2(LEN_PX, LANE_PX));
    crate::paint_coloured(&p, theme, (body, Orientation::Horizontal), (Body::Events(&lane), Some(colour)));
}

/// `fill`, premultiplied, over the opaque `under`, as the renderer blends.
fn over(fill: egui::Color32, under: egui::Color32) -> [u8; 3] {
    let keep = 255 - u16::from(fill.a());
    let ch = |f: u8, u: u8| u8::try_from(u16::from(f) + (u16::from(u) * keep + 127) / 255).expect("at most 255");
    [ch(fill.r(), under.r()), ch(fill.g(), under.g()), ch(fill.b(), under.b())]
}

/// A state lane hinted a family (Q171) fills each state's band in its value's shade of that family, the same whatever
/// the lane's own shade, in both themes.
#[test]
fn a_state_lane_takes_its_values_shades_of_its_family() {
    let far = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).map(|(x, y)| u32::from(x.abs_diff(y))).max().unwrap_or(0);
    for theme in [Theme::LIGHT, Theme::DARK] {
        // each shade's band fill over the lane's background
        let fills: Vec<[u8; 3]> = (0..usize::from(SHADES))
            .map(|s| over(theme.colors.shade(ColourFamily::States, s).gamma_multiply(FILL_ALPHA), theme.colors.bg))
            .collect();
        for own in [0, 2] {
            let colour = LaneColour::Shade { family: ColourFamily::States, shade: own };
            let img = render(vec2(LEN_PX, LANE_PX), move |ui| states(ui, &theme, colour));
            let px_per_s = LEN_PX as usize / MODES.len();
            for (k, mode) in MODES.iter().enumerate() {
                let shade = usize::from(value_category(mode.as_bytes()) % SHADES);
                let [r, g, b, _] = img[(k * px_per_s + px_per_s / 2, LANE_PX as usize / 2)].to_array();
                let nearest = (0..fills.len()).min_by_key(|s| far([r, g, b], fills[*s]));
                assert_eq!(nearest, Some(shade), "{mode}: shade {shade}'s fill {:?}, got {:?}", fills[shade], [r, g, b]);
                assert!(far([r, g, b], fills[shade]) <= 1, "{mode}: {:?} is its fill {:?}", [r, g, b], fills[shade]);
            }
        }
    }
}
