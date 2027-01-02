//! The view lane page (TL-202): two lanes the host draws, not one track each through its decoder. "Bus load" reads the
//! CAN frames and their errors, both tracks, and stands pinned above the scrolling lanes (TRK-20); "Error bursts" reads
//! the errors alone and stands among the lanes, after the motor's phase. The page "View lanes in a group" puts "Error
//! bursts" in a group of the layout with the errors' track, which folds both under one head.

use std::sync::Arc;
use std::time::Duration;

use egui::{Painter, Rect, RichText, Sense, Ui, UiBuilder, pos2};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan, Ticks};
use eventfull_timeline::lane_view::{LaneView, ViewAt, ViewCx, ViewHit, ViewPlace};
use eventfull_timeline::surface::SurfaceProvider;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{GroupDefOwned, LayoutOwned, Orientation, ViewState, Window};

use super::ruler::view_orientation;
use crate::{Globals, Page, PageEntry, Story};

inventory::submit! {
    PageEntry {
        name: "View lanes",
        group: "Assembly",
        element: "View lane",
        order: 966,
        story: Story {
            problem: "Some lanes are no one track: a bus's load reads its frames and its errors together, a screen's \
                      strip reads what a run showed. Drawn track by track, the picture a person needs is not there.",
            setup: "The CAN frames, their errors and a motor's phase, with two lanes the page draws: \"Bus load\" from \
                    the frames and the errors, pinned above the lanes, and \"Error bursts\" from the errors, after the \
                    phase.",
            try_it: "Rest on a bar: its counts. Click one: its stretch selected over the view's tracks. Turn the wheel \
                     over the pinned lane: time zooms, as over the ruler. Drag a view's lower edge to size it; right-click \
                     its head or click its gear to pin or unpin it. Switch the orientation: both run down too.",
            solution: "A host implements LaneView and registers it by an id the layout keeps. The widget places it among \
                       the lanes or in the pinned area, sizes it, and hands it a Ui over its body each frame: the view \
                       paints what it reads, names what lies under the pointer, and gets the card, the click's selection, \
                       the cursor, the wheel and the head's menu as a track lane does.",
        },
        make: || Box::new(ViewLanePage::new(false)),
    }
}

inventory::submit! {
    PageEntry {
        name: "View lanes in a group",
        group: "Assembly",
        element: "View lane",
        order: 967,
        story: Story {
            problem: "A view lane belongs with tracks of one kind: error bursts with the errors. When a person folds \
                      that kind away, a view left outside its group still takes room and says nothing of the rest.",
            setup: "The page \"View lanes\" with a group of the layout, \"Errors: bursts and frames\", that holds the \
                    errors' track and the \"Error bursts\" view.",
            try_it: "Click the group's head: the view folds away with the errors' lane, and the head's summary lane \
                     stands for both. Click it again: the view leads the group's lanes. Pinning it changes nothing \
                     while the group holds it.",
            solution: "The layout's group names the view by its id beside its tracks. Placing the views, the widget \
                       puts a view a group names first among the group's lanes, and nowhere while the group is folded; \
                       a group with no track here still gets its head.",
        },
        make: || Box::new(ViewLanePage::new(true)),
    }
}

/// The seed of the sample store.
const SEED: u64 = 23;
/// The run, ns: what a double-click fits and what the bars cover.
const RUN: Ticks = Ticks(2_000_000_000);
/// Bars over the run: drawn whatever the zoom, a bounded number of shapes.
const BARS: i64 = 200;
/// The ids the layout keeps the two views under.
const BUS_LOAD: &str = "gallery.bus_load";
const ERROR_BURSTS: &str = "gallery.error_bursts";
/// The group of the errors' track and "Error bursts" on the page "View lanes in a group".
const ERRORS_GROUP: &str = "Errors: bursts and frames";

/// A view of item counts per stretch of the run, one bar per stretch: the first source's from the lane's far edge, the
/// second's in the error colour over it.
struct Counts {
    name: &'static str,
    sources: Vec<LaneTrack>,
    place: ViewPlace,
    /// Each source's items per bar, read once from the store.
    bars: Vec<Vec<u64>>,
    /// Each source's highest bar.
    max: Vec<u64>,
    /// What each source's count is called on the card.
    nouns: &'static [&'static str],
}

impl Counts {
    /// Reads `sources`' items per bar from `sample`'s run.
    fn read(
        sample: &SampleStore,
        (name, nouns): (&'static str, &'static [&'static str]),
        sources: Vec<TrackId>,
        place: ViewPlace,
    ) -> Result<Self, String> {
        let held = sample.store.read_run(sample.run).map_err(|e| e.to_string())?;
        let mut bars = Vec::with_capacity(sources.len());
        for &t in &sources {
            let reads = held.events.event_reads(t).map_err(|e| e.to_string())?;
            let counts = (0..BARS)
                .map(|i| {
                    let span = bar(i).ok_or("an empty bar")?;
                    reads.count(span).map(|c| c.items).map_err(|e| e.to_string())
                })
                .collect::<Result<Vec<u64>, String>>()?;
            bars.push(counts);
        }
        let max = bars.iter().map(|b| b.iter().copied().max().unwrap_or(0).max(1)).collect();
        let sources = sources.into_iter().map(LaneTrack::of).collect();
        Ok(Self { name, sources, place, bars, max, nouns })
    }
}

/// The span of bar `i` of the run.
fn bar(i: i64) -> Option<TickSpan> {
    let step = RUN.0 / BARS;
    TickSpan::new(Tick(i * step), Tick((i + 1) * step))
}

/// The rectangle from `along` and `across`, points from `r`'s near corner, time running as `o` says.
fn piece(r: Rect, o: Orientation, (a0, a1): (f32, f32), (c0, c1): (f32, f32)) -> Rect {
    match o {
        Orientation::Horizontal => Rect::from_min_max(pos2(r.left() + a0, r.bottom() - c1), pos2(r.left() + a1, r.bottom() - c0)),
        Orientation::Vertical => Rect::from_min_max(pos2(r.right() - c1, r.top() + a0), pos2(r.right() - c0, r.top() + a1)),
    }
}

impl LaneView for Counts {
    fn name(&self) -> &str {
        self.name
    }

    fn sources(&self) -> &[LaneTrack] {
        &self.sources
    }

    fn place(&self) -> ViewPlace {
        self.place
    }

    fn across_px(&self, _theme: &Theme, _o: Orientation) -> f32 {
        44.0
    }

    fn paint(&mut self, ui: &mut Ui, cx: &ViewCx<'_>, view: &mut ViewState) {
        let painter = ui.painter();
        let o = cx.orientation;
        let room = match o {
            Orientation::Horizontal => cx.rect.height(),
            Orientation::Vertical => cx.rect.width(),
        } - 6.0;
        let along = |t: Tick| cx.axis.offset_of(view.clock(), t).and_then(|s| cx.axis.along_at(s)).map(|x| x as f32);
        let inks = [cx.theme.colors.ink3, cx.theme.colors.error];
        for i in 0..BARS {
            let Some(span) = bar(i) else { continue };
            let (Some(a0), Some(a1)) = (along(span.start()), along(span.end())) else {
                continue;
            };
            let (a0, a1) = (a0, (a1 - 1.0).max(a0 + 0.5));
            for (k, (counts, max)) in self.bars.iter().zip(&self.max).enumerate() {
                let n = counts.get(usize::try_from(i).unwrap_or(usize::MAX)).copied().unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let h = room * (n as f32 / *max as f32).max(0.05);
                let ink = inks.get(k).copied().unwrap_or(cx.theme.colors.ink);
                painter.rect_filled(piece(cx.rect, o, (a0, a1), (3.0, 3.0 + h)), 0.0, ink);
            }
        }
    }

    fn hit(&self, _cx: &ViewCx<'_>, at: ViewAt) -> Option<ViewHit> {
        let t = at.tick?;
        let i = t.0.checked_div(RUN.0 / BARS)?;
        let span = bar(i).filter(|_| (0..BARS).contains(&i))?;
        let at = usize::try_from(i).ok()?;
        let lines = self
            .bars
            .iter()
            .zip(self.nouns)
            .map(|(b, noun)| format!("{} {noun}", b.get(at).copied().unwrap_or(0)))
            .collect();
        Some(ViewHit {
            span: Some(span),
            span_moment: None,
            items: Vec::new(),
            title: format!("{} · {} ms", self.name, i * (RUN.0 / BARS) / 1_000_000),
            lines,
        })
    }

    fn overview(&mut self, painter: &Painter, theme: &Theme, (rect, o): (Rect, Orientation), run: TickSpan) {
        let (Some(counts), Some(max)) = (self.bars.first(), self.max.first()) else {
            return;
        };
        let Some(len) = run.len() else { return };
        let len = len.0 as f32;
        let (along, across) = match o {
            Orientation::Horizontal => (rect.width(), rect.height()),
            Orientation::Vertical => (rect.height(), rect.width()),
        };
        for (i, n) in (0..BARS).zip(counts) {
            let Some(span) = bar(i) else { continue };
            let share = |t: Tick| (t.0 - run.start().0) as f32 / len * along;
            let h = across * 0.5 * (*n as f32 / *max as f32);
            painter.rect_filled(piece(rect, o, (share(span.start()), share(span.end())), (0.0, h)), 0.0, theme.colors.ink4);
        }
    }
}

struct ViewLanePage {
    sample: Result<SampleStore, String>,
    timeline: Option<Timeline>,
    view: Option<ViewState>,
    layout: LayoutOwned,
    /// The gallery's orientation last frame: when it turns, the window follows.
    global: Option<Orientation>,
    error: Option<String>,
}

impl ViewLanePage {
    /// The page; `grouped` puts "Error bursts" and the errors' track in [ERRORS_GROUP].
    fn new(grouped: bool) -> Self {
        let view = eventfull_samples::ns_clock().ok().and_then(|clock| {
            let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).ok()?;
            ViewState::new(clock, w).ok()
        });
        let sample = SampleStore::new(SEED).map_err(|e| e.to_string());
        let mut layout = LayoutOwned::new("view lanes");
        if let (true, Ok(sample)) = (grouped, &sample) {
            let [_, errors, _] = sample.tracks;
            layout.groups.push(GroupDefOwned {
                name: ERRORS_GROUP.to_owned(),
                members: vec![errors],
                views: vec![ERROR_BURSTS.to_owned()],
            });
        }
        Self { sample, timeline: None, view, layout, global: None, error: None }
    }

    fn controls(&mut self, ui: &mut Ui, g: &Globals) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("rest on a bar: its counts · click: select its stretch · wheel over the ruler: zoom")
                    .font(g.theme.ui_font())
                    .color(g.theme.colors.ink2),
            );
            let def = self.layout.view(BUS_LOAD).and_then(|d| d.pinned);
            let mut pinned = def.unwrap_or(true);
            if ui.checkbox(&mut pinned, "Bus load pinned").changed() {
                self.layout.view_mut(BUS_LOAD).pinned = Some(pinned);
            }
        });
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(g.theme.colors.error));
        }
    }
}

/// The page's two views over `sample`.
fn views(sample: &SampleStore) -> Result<[(&'static str, Counts); 2], String> {
    let [frames, errors, phase] = sample.tracks;
    let load = Counts::read(
        sample,
        ("Bus load", &["frames", "errors"]),
        vec![frames, errors],
        ViewPlace { pinned: true, ..ViewPlace::default() },
    )?;
    let bursts = Counts::read(
        sample,
        ("Error bursts", &["errors"]),
        vec![errors],
        ViewPlace { after: Some(phase), ..ViewPlace::default() },
    )?;
    Ok([(BUS_LOAD, load), (ERROR_BURSTS, bursts)])
}

impl Page for ViewLanePage {
    fn settle(&self, _timeout: Duration) -> bool {
        super::store::settled(self.timeline.as_ref())
    }

    fn ui(&mut self, ui: &mut Ui, g: &Globals) {
        let global = view_orientation(g.orientation);
        if self.global != Some(global) {
            self.layout.arrangement.orientation = global;
            self.global = Some(global);
        }
        self.controls(ui, g);
        let (Ok(sample), Some(view)) = (&self.sample, self.view.as_mut()) else {
            ui.label("No sample store.");
            return;
        };
        if self.timeline.is_none() {
            let mut t = Timeline::new(Arc::clone(&sample.store), ui.ctx(), view);
            match views(sample) {
                Ok(vs) => {
                    for (id, v) in vs {
                        t.set_view(id, Some(Box::new(v)));
                    }
                }
                Err(e) => self.error = Some(e),
            }
            self.timeline = Some(t);
        }
        let Some(timeline) = self.timeline.as_mut() else { return };
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let frame = Frame {
            title: "view lanes",
            clock_name: "host · 1 ns",
            markers: &[],
            run: TickSpan::new(Tick(0), Tick(RUN.0)),
            narrow_ruler: NarrowRuler::AsSet,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let mut provider = g.lanes.as_ref().map(|l| l.borrow_mut());
        let provider = provider.as_deref_mut().map(|l| l as &mut dyn SurfaceProvider);
        if let Err(e) = timeline.show(&mut child, rect, &g.theme, view, &mut self.layout, &frame, provider) {
            self.error = Some(e.to_string());
        }
    }
}
