//! The gallery as a host of the viewer: F shows it fullscreen and back (IX-24), and the wheel switch picks the preset
//! for every view (IX-23).

use egui::Key;
use egui_kittest::kittest::Queryable as _;
use eventfull_gallery::Settings;
use eventfull_gpu::pictures::{EXIT_FULLSCREEN_LABEL, VIEWER_LABEL};
use eventfull_timeline::input::input_map;
use eventfull_view::WheelPreset;

use crate::gallery;
use crate::panel::H;

fn video() -> H {
    let mut h = gallery(Settings { page: "Video".to_owned(), ..Settings::default() });
    h.run_steps(4);
    h
}

fn fullscreen(h: &H) -> bool {
    h.query_by_label(EXIT_FULLSCREEN_LABEL).is_some()
}

fn press(h: &mut H, key: Key) {
    h.key_press(key);
    h.run_steps(3);
}

#[test]
fn f_shows_the_video_page_s_viewer_fullscreen_and_f_or_escape_puts_it_back() {
    let mut h = video();
    assert!(h.query_by_label(VIEWER_LABEL).is_some(), "the viewer is on the page");
    for back in [Key::F, Key::Escape] {
        assert!(!fullscreen(&h));
        press(&mut h, Key::F);
        assert!(fullscreen(&h), "F shows it fullscreen");
        press(&mut h, back);
        assert!(!fullscreen(&h), "{back:?} puts it back");
    }
}

#[test]
fn the_wheel_switch_picks_the_preset_for_the_window_s_views() {
    let mut h = video();
    assert_eq!(input_map(&h.ctx).wheel.preset(), Some(WheelPreset::Eventfull));
    h.get_by_label_contains("Wheel: eventfull").click();
    h.run_steps(3);
    h.get_by_label("DaVinci Resolve").click();
    h.run_steps(3);
    assert_eq!(h.state().settings().wheel, "resolve", "kept with the switches");
    assert_eq!(input_map(&h.ctx).wheel.preset(), Some(WheelPreset::Resolve));
}
