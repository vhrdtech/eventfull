//! The zoom switch: relative to the display's native scale, right from the first frame, fresh or restored. The text
//! size switch, kept as its percentage.

use std::collections::HashMap;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Gallery, Scale, Settings, TextSize};

use crate::WINDOW;

/// The native pixels per point the tests run at: a plain and a HiDPI display.
const NATIVES: [f32; 2] = [1.0, 2.0];

/// eframe's storage in memory.
#[derive(Default)]
pub(crate) struct Memory(HashMap<String, String>);

impl eframe::Storage for Memory {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn flush(&mut self) {}
}

/// The gallery and the pixels per point of every frame painted, discarded passes left out.
struct Run {
    gallery: Gallery,
    painted_ppp: Vec<f32>,
}

/// The gallery started as the binary starts it, from `storage`, at `native` pixels per point; the harness has run
/// it until it settled.
fn start(native: f32, storage: Option<&Memory>) -> Harness<'static, Run> {
    let settings = Settings::restore(storage.map(|s| s as &dyn eframe::Storage));
    let (builder, render_state) = eventfull_headless::gpu_harness();
    let run = Run {
        gallery: Gallery::new(settings, Some(render_state)),
        painted_ppp: Vec::new(),
    };
    builder.with_size(WINDOW).with_pixels_per_point(native).build_ui_state(
        |ui, r: &mut Run| {
            r.gallery.ui(ui, None);
            if !ui.ctx().will_discard() {
                r.painted_ppp.push(ui.ctx().pixels_per_point());
            }
        },
        run,
    )
}

/// The pixels per point of the first frame painted.
fn first_painted(h: &Harness<'_, Run>) -> Option<f32> {
    h.state().painted_ppp.first().copied()
}

/// A storage holding `settings` as the binary saves them.
fn saved(settings: &Settings) -> Memory {
    let mut m = Memory::default();
    eframe::set_value(&mut m, eframe::APP_KEY, settings);
    m
}

/// A storage holding the settings as `ron` text.
fn saved_text(ron: &str) -> Memory {
    let mut m = Memory::default();
    eframe::Storage::set_string(&mut m, eframe::APP_KEY, ron.to_owned());
    m
}

#[test]
fn a_fresh_start_paints_at_native_scale_from_the_first_frame() {
    for native in NATIVES {
        let h = start(native, None);
        assert_eq!(h.state().gallery.settings().scale, Scale::Z100);
        assert_eq!(first_painted(&h), Some(native), "native {native}");
    }
}

#[test]
fn a_restored_zoom_paints_from_the_first_frame() {
    for native in NATIVES {
        for scale in Scale::ALL {
            let settings = Settings { page: "Pixel grid".to_owned(), scale, ..Settings::default() };
            let h = start(native, Some(&saved(&settings)));
            assert_eq!(h.state().gallery.settings().scale, scale);
            let want = native * scale.zoom_factor();
            assert_eq!(first_painted(&h), Some(want), "native {native}, {scale:?}");
            assert!(
                h.state().painted_ppp.iter().all(|p| *p == want),
                "native {native}, {scale:?}: {:?}",
                h.state().painted_ppp
            );
        }
    }
}

#[test]
fn a_restored_zoom_off_the_set_falls_back_to_100_percent() {
    for zoom in ["400", "0", "99", "-3", "1.5", "Native", "P200", "\"big\"", "(x: 1)"] {
        let ron = format!("(page: \"View model\", theme: Dark, scale: {zoom}, continuous: true)");
        for native in NATIVES {
            let h = start(native, Some(&saved_text(&ron)));
            let s = h.state().gallery.settings();
            assert_eq!(s.scale, Scale::Z100, "{ron}");
            assert_eq!((s.page.as_str(), s.continuous), ("View model", true), "the other settings stay: {ron}");
            assert_eq!(first_painted(&h), Some(native), "native {native}: {ron}");
        }
    }
}

#[test]
fn a_zoom_from_egui_memory_is_not_multiplied_in() {
    for native in NATIVES {
        let mut h = start(native, None);
        // what eframe's persisted egui memory, an older gallery's set_pixels_per_point, held at the next start
        h.ctx.options_mut(|o| o.zoom_factor = 2.0);
        h.state_mut().painted_ppp.clear();
        h.run_steps(3);
        assert_eq!(h.state().painted_ppp, vec![native; 3], "native {native}");
    }
}

#[test]
fn clicking_a_zoom_scales_the_native_pixels_per_point() {
    for native in NATIVES {
        let mut h = start(native, None);
        for scale in Scale::ALL.into_iter().rev() {
            h.get_by_label(&format!("{} %", scale.percent())).click();
            h.run_steps(2);
            assert_eq!(h.state().gallery.settings().scale, scale);
            assert_eq!(h.ctx.pixels_per_point(), native * scale.zoom_factor(), "native {native}, {scale:?}");
        }
    }
}

#[test]
fn the_zoom_follows_a_native_scale_that_changes() {
    let settings = Settings {
        page: "Pixel grid".to_owned(),
        scale: Scale::Z150,
        ..Settings::default()
    };
    let mut h = start(1.0, Some(&saved(&settings)));
    assert_eq!(h.ctx.pixels_per_point(), 1.5);
    // a Wayland display tells its own scale after the first frames
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.0);
    h.run_steps(2);
    assert_eq!(h.ctx.pixels_per_point(), 3.0);
}

#[test]
fn the_text_size_is_kept_as_a_percentage() {
    let kept = start(1.0, Some(&saved(&Settings { text: TextSize::T130, ..Settings::default() })));
    assert_eq!(kept.state().gallery.settings().text, TextSize::T130);
    for (text, want) in [("150", TextSize::T150), ("117", TextSize::default()), ("Big", TextSize::default())] {
        let ron = format!("(page: \"View model\", text: {text})");
        let h = start(1.0, Some(&saved_text(&ron)));
        let s = h.state().gallery.settings();
        assert_eq!((s.text, s.page.as_str()), (want, "View model"), "{ron}");
    }
    assert_eq!(Settings::default().text, TextSize::T115, "a little bigger than the design by default");
}
