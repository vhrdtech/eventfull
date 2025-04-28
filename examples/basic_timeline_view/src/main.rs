use eframe::Frame;
use egui::Ui;
use eventfull_core::{Instant, Timeline, Track, TrackId, Ty};
use eventfull_timeline::{TimelineOptions, TimelineView};
use human_repr::HumanDuration;
use rand::random_range;

struct TimelineViewBasicExample {
    timeline: Timeline,
    view: TimelineView,
    options: TimelineOptions,
}

impl Default for TimelineViewBasicExample {
    fn default() -> Self {
        let create_track = |name: String| {
            let mut track = Track::new(TrackId(name.clone()), Ty::Utf8String, 1024, 1024 * 1024);
            let mut start = 0;
            for _ in 0..1000 {
                track.insert(
                    Instant(start)..=Instant(start + 5),
                    format!("track {name} data {start}").as_bytes(),
                    1 << random_range(0..=31),
                );
                start += random_range(10..100);
            }
            track.into_shared()
        };

        let mut timeline = Timeline::new();
        for i in 0..30 {
            timeline
                .try_push_track(create_track(format!("track_{}", i)))
                .unwrap();
        }

        Self {
            timeline,
            view: Default::default(),
            options: Default::default(),
        }
    }
}

impl eframe::App for TimelineViewBasicExample {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("MenuBar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.separator();
                egui::widgets::global_theme_preference_buttons(ui);
                ui.separator();
            })
        });
        egui::TopBottomPanel::bottom("BottomPanel").show(ctx, |ui| {
            ui.horizontal(|ui| {
                self.bottom_panel_stats(frame, ui);
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.view.ui(&mut self.timeline, &mut self.options, ui);
        });
    }
}

impl TimelineViewBasicExample {
    fn bottom_panel_stats(&self, frame: &mut Frame, ui: &mut Ui) {
        ui.label("span:");
        if let Some(span) = self.view.range() {
            ui.label(format!("{:#?}", span));
        }
        ui.separator();

        ui.label("render time:");
        let whole_frame = frame.info().cpu_usage;
        if let (Some(timeline), Some(whole_frame)) = (self.view.paint_duration(), whole_frame) {
            let timeline = timeline.as_micros() as f32 / 1e6;
            ui.label(format!(
                "P: {}({:.01}%) T: {}",
                timeline.human_duration(),
                (timeline / whole_frame) * 100.0,
                whole_frame.human_duration()
            ));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use tracing_subscriber::EnvFilter;
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    tracing_subscriber::registry()
        .with(EnvFilter::from_default_env())
        .init();

    use eframe::App;

    eframe::run_simple_native(
        "TimelineView basic example",
        eframe::NativeOptions {
            // default_theme: eframe::Theme::Dark,
            centered: true,

            ..Default::default()
        },
        {
            let mut app = TimelineViewBasicExample::default();
            move |ctx, frame| {
                app.update(ctx, frame);
            }
        },
    )
    .unwrap();
}

#[cfg(target_arch = "wasm32")]
fn main() {
    // Redirect `log` message to `console.log` and friends:
    eframe::WebLogger::init(log::LevelFilter::Debug).ok();

    let web_options = eframe::WebOptions::default();

    wasm_bindgen_futures::spawn_local(async {
        let start_result = eframe::WebRunner::new()
            .start(
                "the_canvas_id",
                web_options,
                Box::new(|_cc| Ok(Box::new(TimelineViewBasicExample::default()))),
            )
            .await;

        // Remove the loading text and spinner:
        let loading_text = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("loading_text"));
        if let Some(loading_text) = loading_text {
            match start_result {
                Ok(_) => {
                    loading_text.remove();
                }
                Err(e) => {
                    loading_text.set_inner_html(
                        "<p> The app has crashed. See the developer console for details. </p>",
                    );
                    panic!("Failed to start eframe: {e:?}");
                }
            }
        }
    });
}
