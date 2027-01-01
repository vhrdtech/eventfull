//! The distribution histogram page (AX-2): a microphone's bursts beside the timeline, one of their numbers binned,
//! the bins a drag selects highlighted on the bursts' lane through a `ViewContext`.

use std::sync::Arc;
use std::time::Duration;

use egui::{Rect, RichText, Sense, Stroke, Ui, UiBuilder, pos2};
use eventfull_core::{RunId, TrackId};
use eventfull_samples::bursts::ENERGY_LO;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::histogram::HistogramView;
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::decode::{Decoders, NumberField, TrackDecoder};
use eventfull_view::histogram::{Measure, Quantity, Range, Settings, TrackValues};
use eventfull_view::{LayoutOwned, ViewContext, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "Distribution of a field",
        group: "Assembly",
        element: "Histogram",
        order: 985,
        story: Story {
            problem: "A microphone on a sheet of ice records thousands of cracks. On the timeline each is a mark; \
                      whether their energies follow a power law, which slope it has, and where the rare large ones \
                      are, takes counting them by value, not by time.",
            setup: "A minute of a microphone's bursts, energies drawn from a power law of exponent 1.8, beside the \
                    timeline of their run. The histogram bins one number of the bursts' items: any number a decoder \
                    lists for an events track, or its items' durations or the gaps between them.",
            try_it: "Drag across the bars: the bursts in those bins are outlined on the timeline. Fit selection fits a \
                     power law over the selected values and draws it with its exponent. Switch to CCDF with log x \
                     and log y: a power law is a straight line. Pick another field, or the gaps between bursts.",
            solution: "TrackValues reads the track's items once, through the track's decoder, keeping each value's \
                       ordinal. The view bins the sorted values each frame, O(bins log n); a drag's bins become a \
                       Highlight of ordinals in the shared context, and an event lane outlines its marks holding any.",
        },
        make: || Box::new(HistogramPage::new()),
    }
}

/// The window shown first: the run's first 20 s.
const SHOWN: FloatSecs = FloatSecs::of(20.0);
/// The run's length the frame shows.
const RUN: exact_units::Nanos<i64> = exact_units::Nanos::new(70_000_000_000);
/// The top of the energies the page fits a law over at first, in FS²·s: above it the bursts are too few.
const FIT_HI: f64 = 1e-3;
/// The histogram's share of the page's width.
const SHARE: f32 = 0.45;

struct HistogramPage {
    data: Result<Data, String>,
}

/// The store, the context, the timeline and the histogram linked to it.
struct Data {
    sample: SampleStore,
    track: TrackId,
    view: ViewState,
    timeline: Option<Timeline>,
    layout: LayoutOwned,
    histogram: HistogramView,
    decoder: TrackDecoder,
    /// What the histogram can show: the numbers the decoder lists, then durations and gaps.
    choices: Vec<Quantity>,
    chosen: usize,
    values: TrackValues,
    global: Option<eventfull_view::Orientation>,
    error: Option<String>,
}

impl HistogramPage {
    fn new() -> Self {
        Self { data: Data::new().map_err(|e| e.to_string()) }
    }

    fn controls(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.label(
            RichText::new("drag across the bars to highlight their bursts · Fit selection · CCDF, log x, log y")
                .font(theme.ui_font())
                .color(theme.colors.ink2),
        );
        let Ok(d) = &mut self.data else { return };
        let mut chosen = d.chosen;
        ui.horizontal(|ui| {
            egui::ComboBox::from_label("of the bursts")
                .selected_text(d.choices.get(chosen).map_or("", Quantity::name))
                .show_ui(ui, |ui| {
                    for (k, q) in d.choices.iter().enumerate() {
                        ui.selectable_value(&mut chosen, k, q.name());
                    }
                });
        });
        if chosen != d.chosen
            && let Some(q) = d.choices.get(chosen)
        {
            d.chosen = chosen;
            match read(&d.sample, d.track, q.clone(), d.decoder.clone()) {
                Ok(v) => d.values = v,
                Err(e) => d.error = Some(e),
            }
            d.histogram.settings_mut().fit = None;
        }
        if let Some(e) = &d.error {
            ui.label(RichText::new(e).color(theme.colors.error));
        }
    }
}

impl Data {
    fn new() -> Result<Self, Box<dyn core::error::Error>> {
        let sample = SampleStore::with_bursts(7)?;
        let track = *sample.more.last().ok_or("no bursts track")?;
        let items = sample.store.described(sample.run)?.track_by_id(track).ok_or("no bursts track")?.items.clone();
        let decoder = Decoders::default().for_track(&items);
        let clock = eventfull_samples::ns_clock()?;
        let ctx = ViewContext::new(clock.key());
        let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), SHOWN)?;
        let mut view = ViewState::new(clock, window)?;
        view.link(&ctx)?;
        let mut choices = first_numbers(&sample, track, &decoder)?.into_iter().map(Quantity::Field).collect::<Vec<_>>();
        let chosen = choices.iter().position(|q| q.name() == "energy").unwrap_or(0);
        choices.extend([Quantity::Duration, Quantity::Gap]);
        let quantity = choices.get(chosen).cloned().unwrap_or(Quantity::Duration);
        let values = read(&sample, track, quantity, decoder.clone())?;
        let fit = Range::new(ENERGY_LO, FIT_HI);
        let settings = Settings { measure: Measure::Ccdf, fit, ..Settings::log_log() };
        Ok(Self {
            histogram: HistogramView::new(&ctx, settings),
            sample,
            track,
            view,
            timeline: None,
            layout: LayoutOwned::new("histogram"),
            decoder,
            choices,
            chosen,
            values,
            global: None,
            error: None,
        })
    }
}

/// The numbers the track's first item lists.
fn first_numbers(sample: &SampleStore, track: TrackId, decoder: &TrackDecoder) -> Result<Vec<NumberField>, String> {
    let held = sample.store.read_run(sample.run).map_err(|e| e.to_string())?;
    let reads = held.events.event_reads(track).map_err(|e| e.to_string())?;
    let first = reads.iter_items(0..1).next().transpose().map_err(|e| e.to_string())?;
    Ok(first.map(|it| decoder.numbers(&it.payload, it.flags)).unwrap_or_default())
}

/// `quantity` of every item of the track.
fn read(sample: &SampleStore, track: TrackId, quantity: Quantity, decoder: TrackDecoder) -> Result<TrackValues, String> {
    let run: RunId = sample.run;
    let held = sample.store.read_run(run).map_err(|e| e.to_string())?;
    let reads = eventfull_store::JoinedReads::alone(&held, track).map_err(|e| e.to_string())?;
    let clock = eventfull_samples::ns_clock().map_err(|e| e.to_string())?;
    let mut v = TrackValues::new((run, track), quantity, decoder, &clock);
    while !v.catch_up(&reads, u64::MAX).map_err(|e| e.to_string())? {}
    Ok(v)
}

impl Page for HistogramPage {
    fn settle(&self, _timeout: Duration) -> bool {
        match &self.data {
            Ok(d) => super::store::settled(d.timeline.as_ref()),
            Err(_) => true,
        }
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        self.controls(ui, &g.theme);
        let d = match &mut self.data {
            Ok(d) => d,
            Err(e) => {
                ui.label(RichText::new(format!("No bursts store: {e}")).color(g.theme.colors.error));
                return;
            }
        };
        let global = view_orientation(g.orientation);
        if d.global != Some(global) {
            d.layout.arrangement.orientation = global;
            d.global = Some(global);
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let split = rect.left() + rect.width() * (1.0 - SHARE);
        let left = Rect::from_min_max(rect.min, pos2(split - 4.0, rect.max.y));
        let right = Rect::from_min_max(pos2(split + 4.0, rect.min.y), rect.max);
        let mut child = ui.new_child(UiBuilder::new().max_rect(right));
        d.histogram.show(&mut child, right, &g.theme, &d.values);
        ui.painter()
            .rect_stroke(right, 0.0, Stroke::new(g.theme.sizes.hairline_px, g.theme.colors.line), egui::StrokeKind::Inside);
        d.view.sync();
        let timeline = d.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&d.sample.store), ui.ctx(), &d.view));
        let frame = Frame {
            title: "ice microphone",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.get())),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(left));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        d.error = timeline
            .show(&mut child, left, &g.theme, &mut d.view, &mut d.layout, &frame, provider)
            .err()
            .map(|e| e.to_string());
    }
}
