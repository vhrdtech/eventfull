//! `eventfull-scenarios`: eventfull's scenarios and UI elements in a window; `eventfull-scenarios-run` runs the
//! scenarios headless.

use std::process::ExitCode;

use clap::{CommandFactory as _, Parser};
use clap_complete::engine::ArgValueCompleter;
use eventfull_gallery::{Gallery, Settings};
use eventfull_scenarios_args::{OptionsArgs, chosen, complete_scenario};
use eventfull_scenarios_ui::{PAGE, Start, start_with};

const EXAMPLES: &str = "Examples:
  eventfull-scenarios                                     the window, on the page it showed last
  eventfull-scenarios crash-recovery                      the window, running crash-recovery
  eventfull-scenarios project-layers --size bench         the window, running project-layers at its measured size
  eventfull-scenarios-run --size bench --json report.json the same scenarios headless, with a report";

/// eventfull's demo in a window: each scenario a story in steps over the timeline widget, and a page per UI element
/// under theme, orientation and scale switches. `eventfull-scenarios-run` runs the scenarios headless.
#[derive(Parser, Debug)]
#[command(name = "eventfull-scenarios", version = vc_build::version!(), after_help = EXAMPLES)]
struct Cli {
    /// The scenario to open the window on and run at once.
    #[arg(add = ArgValueCompleter::new(complete_scenario))]
    scenario: Option<String>,
    #[command(flatten)]
    options: OptionsArgs,
    #[command(flatten)]
    color: vc_ui::ColorFlag,
}

fn main() -> ExitCode {
    vc_ui::restore_sigpipe();
    vc_complete::complete(Cli::command);
    let cli = vc_ui::parse::<Cli>();
    cli.color.apply();
    match window(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            #[expect(clippy::print_stderr, reason = "the binary's one error line")]
            {
                eprintln!("eventfull-scenarios: {e:#}");
            }
            ExitCode::FAILURE
        }
    }
}

/// The window: the gallery's frame; on the Scenarios page, running the scenario `cli` names.
fn window(cli: &Cli) -> anyhow::Result<()> {
    let named = match &cli.scenario {
        Some(name) => chosen(std::slice::from_ref(name))?.first().map(|e| e.name.to_owned()),
        None => None,
    };
    let run_now = named.is_some();
    start_with(Start {
        scenario: named.unwrap_or_default(),
        options: cli.options.options(),
        run_all: run_now,
    });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("eventfull scenarios")
            .with_app_id("eventfull-scenarios")
            .with_inner_size([1400.0, 900.0]),
        ..Default::default()
    };
    // spirit-level: allow(egui-shared-theme) the scenarios show eventfull_timeline's own theme, as the gallery does
    eframe::run_native(
        "eventfull-scenarios",
        options,
        Box::new(move |cc| {
            let mut settings = Settings::restore(cc.storage);
            if run_now || settings.page.is_empty() {
                PAGE.clone_into(&mut settings.page);
            }
            Ok(Box::new(App { gallery: Gallery::new(settings, cc.wgpu_render_state.clone()) }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("the window: {e}"))
}

/// The gallery's frame in eframe, its settings kept between runs.
struct App {
    gallery: Gallery,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.gallery.ui(ui, frame.info().cpu_usage.map(eventfull_gallery::FrameSecs::of));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, self.gallery.settings());
    }

    fn on_exit(&mut self) {
        self.gallery.close();
    }
}

#[cfg(test)]
mod choices_tests {
    use clap::CommandFactory as _;
    use std::path::{Path, PathBuf};

    #[test]
    fn usage_errors_list_the_choices() {
        // CARGO_BIN_EXE_* is set for integration tests only, which also make cargo build the binary
        let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
            || {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .ancestors()
                    .find(|dir| dir.join("Cargo.lock").is_file())
                    .expect("the workspace root")
                    .join("target")
            },
            PathBuf::from,
        );
        let bin = target.join("debug").join("eventfull-scenarios");
        vc_test::missing_choices_listed(&bin, &super::Cli::command());
    }
}
