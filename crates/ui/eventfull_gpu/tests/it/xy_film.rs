//! A film on the XY view (TL-374): a stereo signal that draws thousands of pictures one after another, each in 1/50 s.
//! The picture at the playhead shows, forwards, after a jump and backwards; light kept for ever and lines hold them all.

use egui::ColorImage;
use egui_kittest::Harness;
use eventfull_time::Tick;
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_view::xy::{XyLook, XyPath, XyStyle};
use exact_units::Nanos;

use crate::beams::{State, harness_of, image, light};

/// The pictures of the film.
const PICTURES: i64 = 3000;
/// The samples of a picture and the ticks between them: 24 kHz.
const SAMPLES: i64 = 480;
const STEP: i64 = 41_667;
/// The places a picture is drawn at, along the middle of the view, and the points between two.
const PLACES: i64 = 9;
const APART: f64 = 40.0;
/// Half the side of a picture, a square.
const HALF: f64 = 12.0;

/// The middle of picture `k`.
fn middle(k: i64) -> f64 {
    ((k * 4 % PLACES) - PLACES / 2) as f64 * APART
}

/// The time the last stroke of picture `k` ends.
fn shown_at(k: i64) -> Tick {
    Tick(((k + 1) * SAMPLES - 1) * STEP)
}

/// Each picture a square run round four times.
fn film() -> XyPath {
    let mut p = XyPath::new(false);
    for i in 0..PICTURES * SAMPLES {
        let (k, s) = (i / SAMPLES, i % SAMPLES);
        let way = (s * 4 % SAMPLES) as f64 / SAMPLES as f64 * 4.0;
        let along = way.fract() * 2.0 - 1.0;
        let [x, y] = match way as i64 {
            0 => [along, -1.0],
            1 => [1.0, along],
            2 => [-along, 1.0],
            _ => [-1.0, -along],
        };
        p.push(Tick(i * STEP), middle(k) + x * HALF, y * HALF, None).expect("ascending");
    }
    p
}

fn film_shown(style: XyStyle, persistence: Option<Nanos<u64>>) -> Harness<'static, State> {
    harness_of(film(), (Mode::Dark, 1.0), XyLook { style, persistence, ..XyLook::default() })
}

/// The light on the upper and the lower side of the square about `x`.
fn square(img: &ColorImage, x: f64) -> i32 {
    let theme = Theme::of(Mode::Dark);
    let side = |y: f64| light(img, &theme, (x as f32 + 0.5, y as f32));
    side(-HALF).min(side(HALF))
}

/// Puts the playhead at the end of picture `k` and sees it alone.
fn assert_shows(h: &mut Harness<'_, State>, k: i64, how: &str) {
    h.state().ctx.update(|s| s.cursor = Some(shown_at(k))).expect("updates");
    h.run_steps(2);
    let img = image(h);
    let here = square(&img, middle(k));
    assert!(here > 60, "picture {k} shows {how}: {here}");
    let long_ago = square(&img, middle(k - 4));
    assert!(long_ago < here / 4, "picture {} is gone {how}: {long_ago} beside {here}", k - 4);
}

#[test]
fn the_picture_at_the_playhead_shows_forwards_after_a_jump_and_backwards() {
    let mut h = film_shown(XyStyle::Phosphor, Some(Nanos::new(20_000_000)));
    for k in 1000..1012 {
        assert_shows(&mut h, k, "forwards");
    }
    for k in [2900, 40, 1777] {
        assert_shows(&mut h, k, "after a jump");
    }
    for k in (1765..1777).rev() {
        assert_shows(&mut h, k, "backwards");
    }
}

/// Light kept for ever and lines take the whole film, however long, and end with every picture in the view.
#[test]
fn every_picture_shows_in_light_kept_for_ever_and_in_lines() {
    for style in [XyStyle::Phosphor, XyStyle::Lines] {
        let mut h = film_shown(style, None);
        h.run_steps(200);
        let img = image(&mut h);
        for k in 0..PLACES {
            let lit = square(&img, middle(k));
            assert!(lit > 60, "the pictures about {} as {style:?}: {lit}", middle(k));
        }
        let theme = Theme::of(Mode::Dark);
        assert_eq!(light(&img, &theme, (0.0, 60.0)), 0, "nothing beside them as {style:?}");
    }
}
