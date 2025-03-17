use eventfull_core::{Instant, Timeline, Track, TrackId, Ty};
use eventfull_timeline::{TimelineOptions, TimelineView};

struct TimelineViewBasicExample {
    timeline: Timeline,
    view: TimelineView,
    options: TimelineOptions,
}

impl Default for TimelineViewBasicExample {
    fn default() -> Self {
        let mut track = Track::new(TrackId("track_a".into()), Ty::ByteBuffer, 1024, 1024 * 1024);
        track.insert(Instant(0)..=Instant(5), b"data instant 0", 0);
        track.insert(Instant(10)..=Instant(15), b"data instant 10", 0);
        track.insert(Instant(20)..=Instant(25), b"data instant 20", 0);
        track.insert(Instant(30)..=Instant(35), b"data instant 30", 0);
        track.insert(Instant(100)..=Instant(105), b"data instant 100", 0);

        let mut timeline = Timeline::new();
        timeline.push_track(track);

        Self {
            timeline,
            view: Default::default(),
            options: Default::default(),
        }
    }
}

impl eframe::App for TimelineViewBasicExample {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("MenuBar").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.separator();
                egui::widgets::global_theme_preference_buttons(ui);
                ui.separator();
            })
        });
        egui::TopBottomPanel::bottom("BottomPanel").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("span:");
                if let Some(span) = self.view.range() {
                    ui.label(format!("{:#?}", span));
                }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.view.ui(&mut self.timeline, &mut self.options, ui);
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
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
