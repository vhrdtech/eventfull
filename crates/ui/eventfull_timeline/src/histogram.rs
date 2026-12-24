//! The distribution histogram (AX-2): one number of an events track's items binned, beside the timeline and linked to
//! it through a [ViewContext].
//!
//! The host reads the values ([TrackValues::catch_up], a frame's share at a time) and hands them to each frame. The
//! view bins them as its [Settings] say: linear or log bins, a linear or log height axis, counts or the complementary
//! cumulative distribution. It marks the settings' percentiles and draws the power law fitted over a range of values
//! with its exponent, error, range and count.
//!
//! | Input | Does |
//! |---|---|
//! | Drag across the bars | selects the bins it covers: their items are highlighted in every linked view |
//! | Click on a bar | selects its bin |
//! | Click off the bars, Clear | ends the selection and the highlight |
//! | Fit selection | fits a power law over the selected bins' values |
//! | Counts, CCDF, log x, log y, bins | change the settings |
//!
//! A frame costs `O(bins * log n)` to bin and lays out bins, never values; a fit walks the values in its range once
//! when the range or the values change.

use egui::{Align2, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};
use eventfull_view::decode::float;
use eventfull_view::histogram::{Bar, Bins, Measure, Plot, PowerLaw, Range, Scale, Settings, TrackValues};
use eventfull_view::{Highlight, ViewContext, ViewLink, group_digits};
use ve_theme::segments::{self, Segment, SegmentValue, Segments};

use crate::theme::Theme;

/// The height of a row of the toolbar.
pub const TOOLBAR_PX: f32 = 24.0;
/// Room left of the plot for the height axis' labels, under it for the value axis', above it for the fit's line.
const LEFT_PX: f32 = 48.0;
const BOTTOM_PX: f32 = 20.0;
const TOP_PX: f32 = 22.0;
const RIGHT_PX: f32 = 10.0;
/// The gap between bars, in points, where they are wider than twice it.
const BAR_GAP_PX: f32 = 1.0;
/// Significant digits of the fit's and the selection's numbers.
const DIGITS: u8 = 3;
/// The length of a tick mark.
const TICK_PX: f32 = 4.0;

/// What one frame of the view did.
#[derive(Debug, Clone)]
pub struct HistogramResponse {
    /// The plot's response.
    pub response: Response,
    /// The selected values: whole bins, snapped to their edges.
    pub selected: Option<Range>,
    /// Whether the selection changed this frame, by the person or by another view's highlight.
    pub selection_changed: bool,
    /// Where the plot is: its bars and axes' points are from its upper left.
    pub plot_rect: Rect,
    /// The plot drawn, None without bars.
    pub plot: Option<Plot>,
}

/// The fit kept between frames: the values' count and the range it was made for.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fitted {
    len: usize,
    range: Range,
    fit: Option<PowerLaw>,
}

/// The distribution histogram: keep it between frames.
#[derive(Debug)]
pub struct HistogramView {
    link: ViewLink,
    settings: Settings,
    /// The selected values, snapped to whole bins.
    selected: Option<Range>,
    /// The value a drag started at.
    drag_from: Option<f64>,
    /// The highlight this view last gave the context, and the values' count it was made from.
    pushed: Option<(Highlight, usize)>,
    fitted: Option<Fitted>,
}

impl HistogramView {
    /// A view linked to `ctx`, with `settings`, nothing selected.
    pub fn new(ctx: &ViewContext, settings: Settings) -> Self {
        Self {
            link: ViewLink::new(ctx),
            settings,
            selected: None,
            drag_from: None,
            pushed: None,
            fitted: None,
        }
    }

    /// Its settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Its settings, to change from the host; they take effect at the next frame.
    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// The selected values, snapped to whole bins.
    pub fn selected(&self) -> Option<Range> {
        self.selected
    }

    /// The fit over the settings' range as last made; None without a range or where it could not be fitted.
    pub fn fit(&self) -> Option<PowerLaw> {
        self.fitted.and_then(|f| f.fit)
    }

    /// Shows the view in `rect` over `values` and takes this frame's input.
    pub fn show(&mut self, ui: &mut Ui, rect: Rect, theme: &Theme, values: &TrackValues) -> HistogramResponse {
        let mut changed = self.take_shared();
        let (toolbar_changed, toolbar_bottom) = self.toolbar(ui, theme, rect, values);
        changed |= toolbar_changed;
        let area = Rect::from_min_max(pos2(rect.left(), toolbar_bottom.min(rect.bottom())), rect.max);
        let plot_rect = Rect::from_min_max(area.min + vec2(LEFT_PX, TOP_PX), area.max - vec2(RIGHT_PX, BOTTOM_PX));
        let response = ui.allocate_rect(area, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Histogram"));
        let d = values.distribution();
        let bins = Bins::new(d, &self.settings);
        self.refit(values);
        let plot = bins.as_ref().and_then(|b| {
            let size = [f64::from(plot_rect.width()), f64::from(plot_rect.height())];
            Plot::new(d, b, &self.settings, self.fit().as_ref(), size)
        });
        if let (Some(b), Some(p)) = (&bins, &plot) {
            changed |= self.input(ui, &response, plot_rect, (b, p), values);
        }
        self.follow_growth(values);
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, theme.colors.bg);
        match (&bins, &plot) {
            (Some(b), Some(p)) => self.paint(&painter, theme, plot_rect, (b, p), values),
            _ => empty(&painter, theme, plot_rect, values, &self.settings),
        }
        HistogramResponse {
            response,
            selected: self.selected,
            selection_changed: changed,
            plot_rect,
            plot,
        }
    }

    /// Takes in the context: a highlight another view set, or one cleared, ends this view's selection. True when it
    /// did.
    fn take_shared(&mut self) -> bool {
        let Some(s) = self.link.take() else { return false };
        let mine = self.pushed.as_ref().map(|(h, _)| h);
        if s.highlight.as_ref() == mine {
            return false;
        }
        self.pushed = None;
        self.drag_from = None;
        self.selected.take().is_some()
    }

    /// The fit over the settings' range, made again when the range or the values' count changed.
    fn refit(&mut self, values: &TrackValues) {
        let len = values.distribution().len();
        self.fitted = self.settings.fit.map(|range| match self.fitted {
            Some(f) if f.len == len && f.range == range => f,
            _ => Fitted { len, range, fit: values.distribution().fit(range) },
        });
    }

    /// A drag across the bars selects the bins it covers, a click a bar's bin, a click off them nothing; true when the
    /// selection changed.
    fn input(&mut self, ui: &Ui, response: &Response, plot_rect: Rect, (bins, plot): (&Bins, &Plot), values: &TrackValues) -> bool {
        let value_at = |p: Pos2| plot.x.value(f64::from(p.x - plot_rect.left()));
        if response.drag_started() {
            self.drag_from = ui.input(|i| i.pointer.press_origin()).map(value_at);
        }
        let wanted = if response.dragged() {
            let (Some(from), Some(at)) = (self.drag_from, response.interact_pointer_pos()) else {
                return false;
            };
            Range::new(from, value_at(at)).and_then(|r| bins.snap(r)).map(|(_, r)| r)
        } else if response.clicked() {
            let at = response.interact_pointer_pos().filter(|p| plot_rect.contains(*p));
            let edge = at
                .and_then(|p| plot.bin_at(bins, f64::from(p.x - plot_rect.left())))
                .and_then(|i| bins.edges().get(i));
            edge.and_then(|&e| bins.snap(Range { lo: e, hi: e })).map(|(_, r)| r)
        } else {
            self.drag_from = None;
            return false;
        };
        self.select(wanted, values)
    }

    /// Selects `range`, or nothing, and gives the context its items as the highlight; true when it changed.
    fn select(&mut self, range: Option<Range>, values: &TrackValues) -> bool {
        if range == self.selected {
            return false;
        }
        self.selected = range;
        self.push(values);
        true
    }

    /// Gives the context the selected bins' items, or no highlight without a selection.
    fn push(&mut self, values: &TrackValues) {
        let h = self.selected.map(|r| values.highlight(r));
        self.pushed = h.clone().map(|h| (h, values.distribution().len()));
        self.link.push(|s| s.highlight = h);
    }

    /// Gives the context the selection's items again when the values grew: new items in the range join it.
    fn follow_growth(&mut self, values: &TrackValues) {
        if self.selected.is_some() && self.pushed.as_ref().is_some_and(|(_, len)| *len != values.distribution().len()) {
            self.push(values);
        }
    }

    /// The toolbar at the top of `rect`, in rows of [TOOLBAR_PX] wrapped to its width: what the bars count, the scales,
    /// the bins, the fit and Clear. Whether the selection changed, and where the toolbar ends.
    fn toolbar(&mut self, ui: &mut Ui, theme: &Theme, rect: Rect, values: &TrackValues) -> (bool, f32) {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        let foot = Stroke::new(theme.sizes.hairline_px, theme.colors.line);
        let bar = segments::strip(&mut child, TOOLBAR_PX, (theme.colors.surface, foot), |ui| {
            let measure = self.measure_segments(theme).show(ui);
            (measure, self.scale_segments(theme).show(ui), self.fit_segments(theme).show(ui))
        });
        let (measure, scales, fit) = bar.inner;
        // within 1 and [BINS_MAX](eventfull_view::histogram::BINS_MAX): the segment keeps it there
        if let Some(n) = scales.value.and_then(|(_, bins)| core::num::NonZeroU16::new(bins as u16)) {
            self.settings.bins = n;
        }
        let picked = measure.picked.or(scales.picked).or(fit.picked);
        (picked.is_some_and(|tool| self.take(tool, values)), bar.response.rect.bottom())
    }

    /// Does what the toolbar's `tool` says; true when the selection changed.
    fn take(&mut self, tool: Tool, values: &TrackValues) -> bool {
        let s = &mut self.settings;
        match tool {
            Tool::Measure(m) => s.measure = m,
            Tool::LogX => s.value_scale = flipped(s.value_scale),
            Tool::LogY => s.height_scale = flipped(s.height_scale),
            Tool::Fit => s.fit = self.selected,
            Tool::NoFit => s.fit = None,
            Tool::Clear => return self.select(None, values),
            Tool::Bins => {}
        }
        false
    }

    /// What the bars count.
    fn measure_segments(&self, theme: &Theme) -> Segments<Tool> {
        let ccdf = "Bars show the share of values at or above each bin: a power law is a straight line on log-log axes";
        let items = [
            (Tool::Measure(Measure::Counts), Segment::text("Counts", "Bars count the values in each bin")),
            (Tool::Measure(Measure::Ccdf), Segment::text("CCDF", ccdf)),
        ];
        piece("measure", theme).choice(&Tool::Measure(self.settings.measure), items)
    }

    /// The scales of both axes and the number of bins.
    fn scale_segments(&self, theme: &Theme) -> Segments<Tool> {
        let s = &self.settings;
        let log_x = Segment::text("log x", "Bins of equal ratio; values not above 0 are left out");
        let log_y = Segment::text("log y", "A log height axis; empty bins draw no bar");
        let most = f64::from(eventfull_view::histogram::BINS_MAX.get());
        let bins = SegmentValue::whole(f64::from(s.bins.get()), 1.0..=most, " bins");
        piece("scales", theme)
            .toggles([
                (Tool::LogX, log_x, s.value_scale == Scale::Log),
                (Tool::LogY, log_y, s.height_scale == Scale::Log),
            ])
            .value(Tool::Bins, Segment::text("", "How many bins: drag or type").named("bins"), bins)
    }

    /// The fit and the selection.
    fn fit_segments(&self, theme: &Theme) -> Segments<Tool> {
        let none = |why: &'static str| self.selected.is_none().then_some(why);
        piece("fit", theme).actions([
            (
                Tool::Fit,
                Segment::text("Fit selection", "Fit a power law over the selected bins' values")
                    .off_because(none("Select bins first: drag across the bars")),
            ),
            (
                Tool::NoFit,
                Segment::text("No fit", "Remove the fitted law").off_because(self.settings.fit.is_none().then_some("No law is fitted")),
            ),
            (
                Tool::Clear,
                Segment::text("Clear", "End the selection and its highlight in the linked views").off_because(none("Nothing is selected")),
            ),
        ])
    }

    /// The bars, the selection over them, the axes, the percentiles and the fit.
    fn paint(&self, painter: &egui::Painter, theme: &Theme, rect: Rect, (bins, plot): (&Bins, &Plot), values: &TrackValues) {
        let c = &theme.colors;
        let to = |x: f64, y: f64| pos2(rect.left() + x as f32, rect.top() + y as f32);
        let selected = self.selected.and_then(|r| bins.snap(r)).map(|(b, _)| b);
        for bar in &plot.bars {
            let (l, r) = (bar.x.0 as f32, bar.x.1 as f32);
            let gap = if r - l > 2.0 * BAR_GAP_PX { BAR_GAP_PX / 2.0 } else { 0.0 };
            // a pick keeps its bars and fades the rest: the fit's ink line stays legible over both
            let is_faded = selected.as_ref().is_some_and(|s| !s.contains(&bar.bin));
            let fill = if is_faded { c.ink4 } else { c.ink3 };
            let r = Rect::from_min_max(to(f64::from(l + gap), bar.top), to(f64::from(r - gap), f64::from(rect.height())));
            painter.rect_filled(r, 0.0, fill);
        }
        axes(painter, theme, rect, plot);
        if let Some(picked) = &selected {
            pick_edge(painter, theme, rect, plot.bars.iter().filter(|b| picked.contains(&b.bin)));
        }
        for p in &plot.percentiles {
            let x = rect.left() + p.x as f32;
            let stroke = Stroke::new(theme.sizes.hairline_px, c.ink2);
            painter.add(Shape::dashed_line(&[pos2(x, rect.top()), pos2(x, rect.bottom())], stroke, 4.0, 3.0));
            let name = format!("p{}", float(p.q.get() * 100.0, DIGITS));
            painter.text(pos2(x + 2.0, rect.top() + 1.0), Align2::LEFT_TOP, name, theme.caption_font(), c.ink2);
        }
        if plot.fit.len() > 1 {
            let points: Vec<Pos2> = plot.fit.iter().map(|p| to(p[0], p[1])).collect();
            painter.add(Shape::line(points, Stroke::new(theme.sizes.emphasis_px, c.ink)));
        }
        let head = match (self.settings.fit, self.fit()) {
            (Some(_), Some(f)) => format!(
                "\u{3b1} = {} \u{b1} {} over {} \u{2013} {} (n = {})",
                float(f.alpha, DIGITS),
                float(f.sigma, 2),
                float(f.range.lo, DIGITS),
                float(f.range.hi, DIGITS),
                count(f.n)
            ),
            (Some(r), None) => format!(
                "no fit over {} \u{2013} {}: fewer than 2 distinct values above 0",
                float(r.lo, DIGITS),
                float(r.hi, DIGITS)
            ),
            (None, _) => format!(
                "{} of {} values, {}",
                values.quantity().name(),
                count(values.distribution().len() as u64),
                unit_text(values)
            ),
        };
        painter.text(pos2(rect.left(), rect.top() - 3.0), Align2::LEFT_BOTTOM, head, theme.caption_font(), c.ink2);
        if let Some(r) = self.selected {
            let n = count(values.distribution().count_in(r));
            let text = format!("{} \u{2013} {}: {n}", float(r.lo, DIGITS), float(r.hi, DIGITS));
            painter.text(pos2(rect.right(), rect.top() - 3.0), Align2::RIGHT_BOTTOM, text, theme.caption_font(), c.ink);
        }
    }
}

/// The thin accent edge under the `picked` bars, along the bottom of `rect`.
fn pick_edge<'b>(painter: &egui::Painter, theme: &Theme, rect: Rect, picked: impl Iterator<Item = &'b Bar>) {
    let ends = picked.fold(None, |ends: Option<(f64, f64)>, b| {
        let (l, r) = ends.unwrap_or(b.x);
        Some((l.min(b.x.0), r.max(b.x.1)))
    });
    if let Some((l, r)) = ends {
        let top = rect.bottom() - theme.sizes.selected_bar_px;
        let edge = Rect::from_min_max(pos2(rect.left() + l as f32, top), pos2(rect.left() + r as f32, rect.bottom()));
        painter.rect_filled(edge, 0.0, theme.colors.accent);
    }
}

/// A segment of the toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    /// What the bars count.
    Measure(Measure),
    /// A log value axis.
    LogX,
    /// A log height axis.
    LogY,
    /// The number of bins.
    Bins,
    /// Fits a law over the selection.
    Fit,
    /// Drops the fitted law.
    NoFit,
    /// Ends the selection.
    Clear,
}

/// A piece of the toolbar.
fn piece(name: &'static str, theme: &Theme) -> Segments<Tool> {
    Segments::new(("eventfull-histogram", name)).in_bar(TOOLBAR_PX).look(theme.segment_look())
}

/// The other scale.
fn flipped(scale: Scale) -> Scale {
    if scale == Scale::Log { Scale::Linear } else { Scale::Log }
}

/// A count of values, its digits in groups.
fn count(n: u64) -> String {
    group_digits(n)
}

/// The values' unit, or "no unit".
fn unit_text(values: &TrackValues) -> String {
    let symbol = values.quantity().unit().symbol();
    if symbol.is_empty() {
        "no unit".to_owned()
    } else {
        format!("in {symbol}")
    }
}

/// The axes' lines, ticks and labels.
fn axes(painter: &egui::Painter, theme: &Theme, rect: Rect, plot: &Plot) {
    let c = &theme.colors;
    let stroke = Stroke::new(theme.sizes.hairline_px, c.ink3);
    painter.line_segment([rect.left_bottom(), rect.right_bottom()], stroke);
    painter.line_segment([rect.left_top(), rect.left_bottom()], stroke);
    for (t, text) in plot.x.tick_texts() {
        let Some(px) = plot.x.px(t) else { continue };
        let x = rect.left() + px as f32;
        painter.line_segment([pos2(x, rect.bottom()), pos2(x, rect.bottom() + TICK_PX)], stroke);
        painter.text(pos2(x, rect.bottom() + TICK_PX), Align2::CENTER_TOP, text, theme.tick_font(), c.ink2);
    }
    for (t, text) in plot.y.tick_texts() {
        let Some(px) = plot.y.px(t) else { continue };
        let y = rect.bottom() - px as f32;
        painter.line_segment([pos2(rect.left() - TICK_PX, y), pos2(rect.left(), y)], stroke);
        painter.text(pos2(rect.left() - TICK_PX - 2.0, y), Align2::RIGHT_CENTER, text, theme.tick_font(), c.ink2);
    }
}

/// What the view says without bars: no values yet, or none a log value axis places.
fn empty(painter: &egui::Painter, theme: &Theme, rect: Rect, values: &TrackValues, settings: &Settings) {
    let d = values.distribution();
    let text = if d.is_empty() {
        format!("No {} values read yet", values.quantity().name())
    } else if settings.value_scale == Scale::Log {
        format!("None of the {} values lies above 0: a log x axis cannot place them", count(d.len() as u64))
    } else {
        format!("No bars for {} values", count(d.len() as u64))
    };
    painter.text(rect.center(), Align2::CENTER_CENTER, text, theme.ui_font(), theme.colors.ink2);
}
