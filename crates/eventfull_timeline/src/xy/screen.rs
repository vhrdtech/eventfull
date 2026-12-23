//! What an XY view draws with on its screen (TL-361): the ground, and light and inks that stay readable on it.

use egui::Color32;
use eventfull_view::xy::{TubeLight, XyLook, XyScreen, XyStyle};

use crate::theme::{Colors, Mode, Theme, contrast};

/// The least contrast of a trace's glow and of its core with a dark ground, and with a light one, where a fainter trace
/// is a paler one.
const ON_DARK: [f32; 2] = [3.0, 4.5];
const ON_LIGHT: [f32; 2] = [4.5, 9.0];
/// The most contrast an ink keeps of its theme's: a grey face leaves less room than black.
const INK_CONTRAST_MAX: f32 = 7.0;
/// Steps a colour is moved in towards black or white until it is readable.
const STEPS: u8 = 32;

/// The theme the screen of `look` is drawn in, in a host of `theme`; `can_glow` is whether there is a GPU to draw light.
pub(super) fn theme_of(look: &XyLook, theme: &Theme, can_glow: bool) -> Theme {
    let glows = can_glow && look.style.known() == XyStyle::Phosphor;
    let light = look.tube.known().light().filter(|_| glows);
    let screen = look.screen.known();
    let mut out = match (screen, screen.ground()) {
        (XyScreen::AsTube, _) if light.is_some() => Theme { mode: Mode::Dark, colors: Theme::of(Mode::Dark).colors, ..*theme },
        (_, Some(ground)) => on_ground(theme, rgb(ground)),
        _ => *theme,
    };
    if let Some(light) = light {
        [out.colors.beam, out.colors.beam_hot] = light_on(light, out.colors.bg);
    } else if screen.ground().is_some() {
        let own = [out.colors.beam, out.colors.beam_hot];
        [out.colors.beam, out.colors.beam_hot] = readable_light(own, out.colors.bg);
    }
    out
}

/// The glow and the core of `light` on `ground`: its own colours on a dark one, darker shades of its glow on a light one.
pub(super) fn light_on(light: TubeLight, ground: Color32) -> [Color32; 2] {
    readable_light([rgb(light.glow), rgb(light.hot)], ground)
}

fn readable_light([glow, hot]: [Color32; 2], ground: Color32) -> [Color32; 2] {
    if is_dark(ground) {
        [readable(glow, ground, ON_DARK[0]), readable(hot, ground, ON_DARK[1])]
    } else {
        [readable(glow, ground, ON_LIGHT[0]), readable(glow, ground, ON_LIGHT[1])]
    }
}

/// Whether white stands out from `ground` more than black does.
pub(super) fn is_dark(ground: Color32) -> bool {
    contrast(Color32::WHITE, ground) > contrast(Color32::BLACK, ground)
}

/// `theme` on `ground`: the colours of the dark or the light theme, whichever suits it, each standing out from the ground
/// as it does from its theme's.
fn on_ground(theme: &Theme, ground: Color32) -> Theme {
    let mode = if is_dark(ground) { Mode::Dark } else { Mode::Light };
    let from = Theme::of(mode).colors;
    let ink = |c: Color32| readable(c, ground, contrast(c, from.bg).min(INK_CONTRAST_MAX));
    let colors = Colors {
        bg: ground,
        grid: ink(from.grid),
        zero_line: ink(from.zero_line),
        line: ink(from.line),
        ink: ink(from.ink),
        ink2: ink(from.ink2),
        ink3: ink(from.ink3),
        ink4: ink(from.ink4),
        accent: ink(from.accent),
        hover_line: ink(from.hover_line),
        error: ink(from.error),
        warn: ink(from.warn),
        ..from
    };
    Theme { mode, colors, ..*theme }
}

/// `c` moved towards white on a dark `ground`, black on a light one, until its contrast is `least`.
fn readable(c: Color32, ground: Color32, least: f32) -> Color32 {
    let end = if is_dark(ground) { Color32::WHITE } else { Color32::BLACK };
    (0..=STEPS)
        .map(|i| c.lerp_to_gamma(end, f32::from(i) / f32::from(STEPS)))
        .find(|c| contrast(*c, ground) >= least)
        .unwrap_or(end)
}

/// An opaque colour from its sRGB bytes.
pub(super) fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}
