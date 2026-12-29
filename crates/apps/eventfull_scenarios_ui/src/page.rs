//! The Scenarios page: a scenario's steps on the left, its stage in the timeline widget on the right.

use std::sync::{Arc, OnceLock};

use egui::{Color32, RichText, Sense, Ui, UiBuilder};
use eventfull_gallery::{Globals, Page, PageEntry, Story};
use eventfull_scenario::{Command, Event, Options, ScenarioEntry, Size, Stage, StepInfo, StepRun, Worker, entries, find};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::comments::CommentView;
use eventfull_view::numbers::LaneNumbers;
use eventfull_view::{LayoutOwned, ViewState, Window};

// Linked so its scenarios register.
use eventfull_scenarios as _;

/// The page's name in the gallery's list.
pub const PAGE: &str = "Scenarios";

inventory::submit! {
    PageEntry {
        name: PAGE,
        group: "Scenarios",
        element: "Scenarios",
        order: 1200,
        story: Story {
            problem: "Unit tests show that each part works alone. Whether a crash in the middle of a write, an undo of a \
                      rerun, or a reopen of the file leaves the project as a user expects is a question about the whole \
                      store, step by step.",
            setup: "A scenario chosen from the list, its steps on the left and its stage, the store it builds, in the \
                    timeline widget on the right. The same scenarios run headless with a report (just scenarios-run).",
            try_it: "Pick a scenario and press Step to run its next step: the stage shows what the store holds after it. \
                     Run all runs every step; Reset makes the scenario again.",
            solution: "A scenario is a seeded sequence of steps over a real project file, shared by this window and the \
                       headless runner, so what you watch here is what the report measures.",
        },
        make: || Box::new(ScenariosPage::new(start())),
    }
}

/// Width of the steps column, in points.
const STEPS_W_PT: f32 = 320.0;

/// The scenario the page opens on, and whether it runs every step at once.
#[derive(Debug, Clone)]
pub struct Start {
    /// The scenario's name; the first registered one when unknown.
    pub scenario: String,
    pub options: Options,
    /// Run every step as soon as the scenario is made.
    pub run_all: bool,
}

/// What [start_with] set: one owner, the binary, before the gallery makes the page.
static START: OnceLock<Start> = OnceLock::new();

/// Opens the page on `start`; refused (false) once set or once the page was made.
pub fn start_with(start: Start) -> bool {
    START.set(start).is_ok()
}

fn start() -> Start {
    START.get().cloned().unwrap_or_else(|| Start {
        scenario: String::new(),
        options: Options::default(),
        run_all: false,
    })
}

/// Where a step is.
#[derive(Debug, Clone, PartialEq)]
enum StepState {
    Waiting,
    Running,
    Done(StepRun),
    Failed(String),
}

/// The scenario as run so far on its worker.
struct Running {
    worker: Worker,
    /// Its steps, once made.
    steps: &'static [StepInfo],
    states: Vec<StepState>,
    /// Why it could not be made.
    not_made: Option<String>,
    finished: bool,
    run_all_when_made: bool,
}

/// The timeline over one store, with its view.
struct Shown {
    store: Arc<eventfull_store::Store>,
    timeline: Timeline,
    view: ViewState,
    layout: LayoutOwned,
}

/// The page: the chosen scenario, its options, its run, its stage.
pub(crate) struct ScenariosPage {
    entry: Option<&'static ScenarioEntry>,
    options: Options,
    running: Option<Running>,
    stage: Stage,
    shown: Option<Shown>,
    error: Option<String>,
    start_run_all: bool,
}

impl ScenariosPage {
    /// The page opening on `start`.
    pub fn new(start: Start) -> Self {
        let entry = find(&start.scenario).or_else(|| entries().first().copied());
        Self {
            entry,
            options: start.options,
            running: None,
            stage: Stage::default(),
            shown: None,
            error: None,
            start_run_all: start.run_all,
        }
    }

    /// Whether every step ran and every check passed.
    pub fn passed(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|r| r.finished && r.states.iter().all(|s| matches!(s, StepState::Done(run) if run.passed())))
    }

    /// A new worker for the chosen scenario; the stage and the timeline go.
    fn restart(&mut self, ctx: &egui::Context, run_all: bool) {
        self.running = None;
        self.stage = Stage::default();
        self.shown = None;
        let Some(entry) = self.entry else { return };
        let ctx = ctx.clone();
        match Worker::spawn(entry, self.options.clone(), Arc::new(move || ctx.request_repaint())) {
            Ok(worker) => {
                self.running = Some(Running {
                    worker,
                    steps: &[],
                    states: Vec::new(),
                    not_made: None,
                    finished: false,
                    run_all_when_made: run_all,
                });
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// Takes the worker's events.
    fn poll(&mut self) {
        let Some(r) = self.running.as_mut() else { return };
        for e in r.worker.poll() {
            match e {
                Event::Made { steps, stage } => {
                    r.steps = steps;
                    r.states = vec![StepState::Waiting; steps.len()];
                    self.stage = stage;
                    if r.run_all_when_made
                        && let Err(e) = r.worker.send(Command::RunAll)
                    {
                        self.error = Some(e.to_string());
                    }
                }
                Event::NotMade(why) => r.not_made = Some(why),
                Event::Started(i) => set(&mut r.states, i, StepState::Running),
                Event::Done { step, stage } => {
                    if let Some(i) = r.states.iter().position(|s| *s == StepState::Running) {
                        set(&mut r.states, i, StepState::Done(step));
                    }
                    self.stage = stage;
                }
                Event::Failed { step, why } => set(&mut r.states, step, StepState::Failed(why)),
                Event::Finished => r.finished = true,
            }
        }
    }

    /// Why Step and Run all cannot be used now; None when they can.
    fn why_not_step(&self) -> Option<String> {
        let Some(r) = &self.running else {
            return Some("no scenario is running: Reset starts one".to_owned());
        };
        if let Some(why) = &r.not_made {
            return Some(format!("the scenario was not made: {why}"));
        }
        if r.steps.is_empty() {
            return Some("the scenario is being made".to_owned());
        }
        if let Some(i) = r.states.iter().position(|s| *s == StepState::Running) {
            return Some(format!("step {} is running", r.steps.get(i).map_or("?", |s| s.name)));
        }
        if r.states.iter().any(|s| matches!(s, StepState::Failed(_))) {
            return Some("a step failed: Reset runs the scenario again".to_owned());
        }
        if r.finished {
            return Some("every step ran: Reset runs the scenario again".to_owned());
        }
        None
    }

    /// The scenario, size and seed pickers; a change restarts the run.
    fn pickers(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        let name = self.entry.map_or("none", |e| e.name);
        egui::ComboBox::from_label("scenario").selected_text(name).show_ui(ui, |ui| {
            for e in entries() {
                let r = ui.selectable_label(self.entry.is_some_and(|c| c.name == e.name), e.name).on_hover_text(e.about);
                if r.clicked() {
                    self.entry = Some(e);
                    changed = true;
                }
            }
        });
        ui.horizontal(|ui| {
            for s in Size::ALL {
                changed |= ui.radio_value(&mut self.options.size, s, s.as_str()).changed();
            }
            let label = ui.label("seed");
            changed |= ui.add(egui::DragValue::new(&mut self.options.seed)).labelled_by(label.id).changed();
        });
        changed
    }

    /// The buttons: Step, Run all, Reset.
    fn buttons(&mut self, ui: &mut Ui) {
        let why = self.why_not_step();
        let mut command = None;
        let mut reset = false;
        ui.horizontal(|ui| {
            for (label, c) in [("Step", Command::Step), ("Run all", Command::RunAll)] {
                let r = ui.add_enabled(why.is_none(), egui::Button::new(label));
                let r = match &why {
                    Some(w) => r.on_disabled_hover_text(w.as_str()),
                    None => r,
                };
                if r.clicked() {
                    command = Some(c);
                }
            }
            // spirit-level: allow(ui-destructive-unconfirmed) a scenario run is made again from its seed: nothing is lost
            reset = ui.button("Reset").on_hover_text("make the scenario again and run nothing yet").clicked();
        });
        if reset {
            self.restart(ui.ctx(), false);
        } else if let (Some(c), Some(r)) = (command, &self.running)
            && let Err(e) = r.worker.send(c)
        {
            self.error = Some(e.to_string());
        }
    }

    /// The left column: what the scenario is, the controls, the steps.
    fn controls(&mut self, ui: &mut Ui, theme: &Theme) {
        if self.pickers(ui) {
            self.restart(ui.ctx(), false);
        }
        if let Some(e) = self.entry {
            ui.label(RichText::new(e.title).strong());
            ui.label(RichText::new(e.about).color(theme.colors.ink2));
        }
        self.buttons(ui);
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(theme.colors.error));
        }
        ui.separator();
        if let Some(r) = &self.running {
            steps_list(ui, r, theme);
            ui.label(status(r, self.passed()));
        }
    }

    /// The right column: the stage's notes and the timeline over its store.
    fn stage(&mut self, ui: &mut Ui, theme: &Theme) {
        for n in &self.stage.notes {
            ui.label(RichText::new(n).monospace());
        }
        let Some(store) = self.stage.store.clone() else {
            ui.label(RichText::new("No store yet: Step runs the first step.").color(theme.colors.ink2));
            return;
        };
        if self.shown.as_ref().is_none_or(|s| !Arc::ptr_eq(&s.store, &store)) {
            match shown(store, &self.stage, ui.ctx()) {
                Ok(s) => self.shown = Some(s),
                Err(e) => {
                    self.error = Some(e);
                    return;
                }
            }
        }
        let Some(s) = self.shown.as_mut() else { return };
        let timeline = &mut s.timeline;
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: self.entry.map_or("scenario", |e| e.name),
            clock_name: "host · 1 ns",
            markers: &[],
            run: self.stage.span,
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        if let Err(e) = timeline.show(&mut child, rect, theme, &mut s.view, &mut s.layout, &frame, None) {
            self.error = Some(e.to_string());
        }
    }
}

/// The timeline over `store`, its window on the stage's span.
fn shown(store: Arc<eventfull_store::Store>, stage: &Stage, ctx: &egui::Context) -> Result<Shown, String> {
    let clock = eventfull_samples::ns_clock().map_err(|e| e.to_string())?;
    let (start_s, span_s) = stage
        .span
        .map_or((0.0, 2.0), |s| (s.start().0 as f64 * 1e-9, (s.end().0 - s.start().0) as f64 * 1e-9));
    let window =
        Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).map_err(|e| e.to_string())?;
    let view = ViewState::new(clock, window).map_err(|e| e.to_string())?;
    let mut timeline = Timeline::new(Arc::clone(&store), ctx, &view);
    if stage.comments {
        timeline.set_comments(Some(CommentView::new(view.clock().key())));
    }
    let layout = LayoutOwned { numbers: LaneNumbers::Graphs, ..LayoutOwned::new("scenario") };
    Ok(Shown { store, timeline, view, layout })
}

fn set(states: &mut [StepState], i: usize, s: StepState) {
    if let Some(slot) = states.get_mut(i) {
        *slot = s;
    }
}

/// One line per step: its state, name and time; its failed checks under it; its metrics on hover.
fn steps_list(ui: &mut Ui, r: &Running, theme: &Theme) {
    if let Some(why) = &r.not_made {
        ui.label(RichText::new(format!("not made: {why}")).color(theme.colors.error));
    }
    for (info, state) in r.steps.iter().zip(&r.states) {
        let (mark, color, time) = match state {
            StepState::Waiting => ("○", theme.colors.ink2, String::new()),
            StepState::Running => ("▶", theme.colors.ink, String::new()),
            StepState::Done(run) if run.passed() => ("✔", theme.colors.ink, format!("{:.1} ms", run.wall.as_secs_f64() * 1e3)),
            StepState::Done(run) => ("✖", theme.colors.error, format!("{:.1} ms", run.wall.as_secs_f64() * 1e3)),
            StepState::Failed(_) => ("✖", theme.colors.error, "failed".to_owned()),
        };
        let line = ui.label(RichText::new(format!("{mark} {:<10} {time}", info.name)).monospace().color(color));
        let hover = match state {
            StepState::Done(run) => metrics_text(info, run),
            _ => info.about.to_owned(),
        };
        line.on_hover_text(hover);
        failures(ui, state, theme.colors.error);
    }
}

/// The failed checks of a done step, or why a step failed.
fn failures(ui: &mut Ui, state: &StepState, color: Color32) {
    match state {
        StepState::Done(run) => {
            for c in run.checks.iter().filter(|c| !c.passed) {
                ui.label(RichText::new(format!("   {}: {}", c.name, c.detail)).color(color));
            }
        }
        StepState::Failed(why) => {
            ui.label(RichText::new(format!("   {why}")).color(color));
        }
        StepState::Waiting | StepState::Running => {}
    }
}

/// A done step's text on hover: what it does, its metrics and checks.
fn metrics_text(info: &StepInfo, run: &StepRun) -> String {
    let metrics = run.metrics.iter().map(|m| format!("{}: {:.3} {}", m.name, m.value, m.unit));
    let checks = run.checks.iter().map(|c| format!("{} {}", if c.passed { "passed" } else { "failed" }, c.name));
    let lines: Vec<String> = metrics.chain(checks).collect();
    format!("{}\n\n{}", info.about, lines.join("\n"))
}

/// The run's status line.
fn status(r: &Running, passed: bool) -> String {
    let done = r.states.iter().filter(|s| matches!(s, StepState::Done(_))).count();
    if passed {
        "passed: every step ran, every check passed".to_owned()
    } else if r.finished {
        "every step ran; some checks failed".to_owned()
    } else {
        format!("{done} of {} steps done", r.steps.len())
    }
}

impl Page for ScenariosPage {
    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        if self.running.is_none() && self.error.is_none() {
            let run_all = std::mem::take(&mut self.start_run_all);
            self.restart(ui.ctx(), run_all);
        }
        self.poll();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(STEPS_W_PT);
                self.controls(ui, &g.theme);
            });
            ui.separator();
            ui.vertical(|ui| self.stage(ui, &g.theme));
        });
    }
}
