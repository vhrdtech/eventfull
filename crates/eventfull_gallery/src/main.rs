//! `eventfull-gallery`: the gallery of eventfull's UI elements in a native window.
//!
//! The switches, the chosen page and the window's size and place are kept between runs (eframe's storage under the
//! app id `eventfull-gallery`).

use eventfull_gallery::{Gallery, Settings};

/// The version line: version, git SHA, commit time.
const VERSION: &str = concat!(
    "eventfull-gallery ",
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("GIT_SHA"),
    ", commit ",
    env!("BUILD_TIME"),
    ")"
);

/// The gallery in eframe, with its settings kept.
struct App {
    gallery: Gallery,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.gallery.ui(ui, frame.info().cpu_usage);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, self.gallery.settings());
    }

    fn on_exit(&mut self) {
        self.gallery.close();
    }
}

fn main() -> eframe::Result {
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            #[expect(clippy::print_stdout, reason = "the binary's --version")]
            "--version" | "-V" => println!("{VERSION}"),
            #[expect(clippy::print_stdout, reason = "the binary's --help")]
            "--help" | "-h" => println!(
                "{VERSION}\n\nA window with a page per UI element of eventfull, under switches for theme, orientation and UI \
                 scale.\n\nUsage: eventfull-gallery [--version | --help]"
            ),
            #[expect(clippy::print_stderr, reason = "the binary's usage line")]
            other => eprintln!("eventfull-gallery: unknown argument {other:?}; see --help"),
        }
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("eventfull gallery")
            .with_app_id("eventfull-gallery")
            .with_inner_size([1280.0, 860.0]),
        ..Default::default()
    };
    // spirit-level: allow(egui-shared-theme) the gallery shows eventfull_timeline's own theme, which a shared one would cover
    eframe::run_native(
        "eventfull-gallery",
        options,
        Box::new(|cc| {
            Ok(Box::new(App {
                gallery: Gallery::new(Settings::restore(cc.storage), cc.wgpu_render_state.clone()),
            }))
        }),
    )
}
