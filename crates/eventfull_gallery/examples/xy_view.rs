//! The XY view beside the timeline (TL-150): the gallery's window on its page "Path beside the timeline".
//!
//! ```sh
//! cargo run --release -p eventfull_gallery --example xy_view
//! ```

use eventfull_gallery::{Gallery, Settings};

/// The page the window opens on.
const PAGE: &str = "Path beside the timeline";

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("eventfull XY view")
            .with_app_id("eventfull-xy-view")
            .with_inner_size([1400.0, 900.0]),
        ..Default::default()
    };
    eframe::run_native(
        "eventfull-xy-view",
        options,
        Box::new(|cc| {
            let settings = Settings { page: PAGE.to_owned(), ..Settings::default() };
            Ok(Box::new(App { gallery: Gallery::new(settings, cc.wgpu_render_state.clone()) }))
        }),
    )
}

/// The gallery's frame in eframe, nothing kept between runs.
struct App {
    gallery: Gallery,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.gallery.ui(ui, frame.info().cpu_usage.map(eventfull_gallery::FrameSecs::of));
    }

    fn on_exit(&mut self) {
        self.gallery.close();
    }
}
