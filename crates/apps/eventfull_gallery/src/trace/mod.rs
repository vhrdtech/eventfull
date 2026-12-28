//! The Trace switch (TL-382): the gallery's own work, live, under any page.
//!
//! On, the marks of the whole process go through logweaver's writer into a run of a store in memory, which the
//! timeline's trace panel shows. The writer comes with the feature `trace` alone: logweaver takes this repository by git,
//! so a build without it holds when a change here breaks logweaver. Without it the switch is disabled and says why.

use egui::{Checkbox, Context, RichText, Sense, Ui};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::trace_panel::TracePanel;

use crate::{Globals, Settings};

#[cfg(feature = "trace")]
mod recording;
#[cfg(not(feature = "trace"))]
#[path = "none.rs"]
mod recording;

use recording::Recording;

/// The panel's height at first, in points.
pub(crate) const PANEL_PT: f32 = 280.0;

/// The switch of the setting `on`; disabled, with its reason, in a build without the writer.
pub(crate) fn switch(ui: &mut Ui, on: &mut bool) {
    if recording::AVAILABLE {
        ui.checkbox(on, "Trace").on_hover_text(
            "Record what the gallery's own threads do and show it live under the page, in memory, a new trace each time it goes on",
        );
    } else {
        // the setting stays as saved for a build that has the writer
        ui.add_enabled(false, Checkbox::new(&mut false, "Trace")).on_disabled_hover_text(
            "This build has no trace writer. Build the gallery with the feature trace, as `just scenarios` does, to turn it on.",
        );
    }
}

/// The trace while the switch is on, and why it stopped.
#[derive(Default)]
pub(crate) struct TraceState {
    on: Option<(Recording, TracePanel)>,
    /// Why there is none, shown until the switch is turned off.
    error: Option<String>,
}

impl TraceState {
    /// Starts or stops the trace as `settings` say, and stops one whose writer failed.
    pub(crate) fn follow(&mut self, settings: &Settings, ctx: &Context) {
        let wanted = settings.trace && recording::AVAILABLE;
        match (wanted, &self.on) {
            (true, None) if self.error.is_none() => match Recording::start(settings, ctx) {
                Ok(on) => self.on = Some(on),
                Err(e) => self.error = Some(e),
            },
            (true, Some((recording, _))) => {
                if let Some(e) = recording.failure() {
                    self.stop();
                    self.error = Some(e);
                }
            }
            (false, Some(_)) => self.stop(),
            (false, None) => self.error = None,
            _ => {}
        }
    }

    /// Ends the trace, which goes with its panel.
    pub(crate) fn stop(&mut self) {
        if let Some((recording, panel)) = self.on.take() {
            drop(panel);
            self.error = recording.stop().err();
        }
    }

    pub(crate) fn panel(&self) -> Option<&TracePanel> {
        self.on.as_ref().map(|(_, panel)| panel)
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The panel under its line of controls, over the whole of `ui`.
    pub(crate) fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let Some((recording, panel)) = &mut self.on else { return };
        ui.horizontal(|ui| {
            ui.label(RichText::new("Trace").strong());
            let mut follow = panel.follows();
            if ui
                .checkbox(&mut follow, "Follow now")
                .on_hover_text("Keep the newest time in view; a pan stops it")
                .changed()
            {
                panel.set_follow(follow);
            }
            ui.label(RichText::new(recording.status()).monospace()).on_hover_text(
                "What the trace holds of its bound (the setting trace_bound_mib), what the bound dropped, and the marks lost",
            );
        });
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let mut lanes = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = lanes.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        let shown = panel.show(ui, rect, &g.theme, recording.now(), provider);
        self.error = shown.err().map(|e| e.to_string());
    }
}
