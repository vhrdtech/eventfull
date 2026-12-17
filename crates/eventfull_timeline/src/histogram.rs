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
use eventfull_view::histogram::{Bins, Measure, Plot, PowerLaw, Range, Scale, Settings, TrackValues};
use eventfull_view::{Highlight, ViewContext, ViewLink};

use crate::theme::Theme;

/// The height of a row of the toolbar.
pub const TOOLBAR_PX: f32 = 24.0;
/// Room left of the plot for the height axis' labels, under it for the value axis', above it for the fit's line.
const LEFT_PX: f32 = 48.0;
const BOTTOM_PX: f32 = 20.0;
const TOP_PX: f32 = 18.0;
const RIGHT_PX: f32 = 10.0;
/// The gap between bars, in points, where they are wider than twice it.
const BAR_GAP_PX: f32 = 1.0;
/// Significant digits of the axes' labels and of the fit's numbers.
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
        let layout = egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true);
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(4.0, 2.0))).layout(layout));
        let ui = &mut child;
        ui.style_mut().override_font_id = Some(theme.ui_font());
        ui.set_row_height(TOOLBAR_PX - 4.0);
        let s = &mut self.settings;
        ui.selectable_value(&mut s.measure, Measure::Counts, "Counts")
            .on_hover_text("Bars count the values in each bin");
        ui.selectable_value(&mut s.measure, Measure::Ccdf, "CCDF")
            .on_hover_text("Bars show the share of values at or above each bin: a power law is a straight line on log-log axes");
        ui.separator();
        toggle_scale(ui, &mut s.value_scale, "log x", "Bins of equal ratio; values not above 0 are left out");
        toggle_scale(ui, &mut s.height_scale, "log y", "A log height axis; empty bins draw no bar");
        ui.separator();
        let mut bins = s.bins.get();
        let r = ui.add(egui::DragValue::new(&mut bins).range(1..=eventfull_view::histogram::BINS_MAX.get()).suffix(" bins"));
        if r.changed()
            && let Some(n) = core::num::NonZeroU16::new(bins)
        {
            s.bins = n;
        }
        ui.separator();
        let fit = ui
            .add_enabled(self.selected.is_some(), egui::Button::new("Fit selection"))
            .on_hover_text("Fit a power law over the selected bins' values")
            .on_disabled_hover_text("Select bins first: drag across the bars");
        if fit.clicked() {
            s.fit = self.selected;
        }
        let unfit = ui
            .add_enabled(s.fit.is_some(), egui::Button::new("No fit"))
            .on_hover_text("Remove the fitted law")
            .on_disabled_hover_text("No law is fitted");
        if unfit.clicked() {
            s.fit = None;
        }
        let clear = ui
            .add_enabled(self.selected.is_some(), egui::Button::new("Clear"))
            .on_hover_text("End the selection and its highlight in the linked views")
            .on_disabled_hover_text("Nothing is selected");
        let bottom = ui.min_rect().bottom() + 2.0;
        (clear.clicked() && self.select(None, values), bottom)
    }

    /// The bars, the selection over them, the axes, the percentiles and the fit.
    fn paint(&self, painter: &egui::Painter, theme: &Theme, rect: Rect, (bins, plot): (&Bins, &Plot), values: &TrackValues) {
        let c = &theme.colors;
        let to = |x: f64, y: f64| pos2(rect.left() + x as f32, rect.top() + y as f32);
        let selected = self.selected.and_then(|r| bins.snap(r)).map(|(b, _)| b);
        for bar in &plot.bars {
            let (l, r) = (bar.x.0 as f32, bar.x.1 as f32);
            let gap = if r - l > 2.0 * BAR_GAP_PX { BAR_GAP_PX / 2.0 } else { 0.0 };
            let on = selected.as_ref().is_some_and(|s| s.contains(&bar.bin));
            let fill = if on { c.accent } else { c.ink3 };
            let r = Rect::from_min_max(to(f64::from(l + gap), bar.top), to(f64::from(r - gap), f64::from(rect.height())));
            painter.rect_filled(r, 0.0, fill);
        }
        axes(painter, theme, rect, plot);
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
                f.n
            ),
            (Some(r), None) => format!(
                "no fit over {} \u{2013} {}: fewer than 2 distinct values above 0",
                float(r.lo, DIGITS),
                float(r.hi, DIGITS)
            ),
            (None, _) => format!("{} of {} values, {}", values.quantity().name(), values.distribution().len(), unit_text(values)),
        };
        painter.text(pos2(rect.left(), rect.top() - 3.0), Align2::LEFT_BOTTOM, head, theme.caption_font(), c.ink2);
        if let Some(r) = self.selected {
            let n = values.distribution().count_in(r);
            let text = format!("{} \u{2013} {}: {n}", float(r.lo, DIGITS), float(r.hi, DIGITS));
            painter.text(pos2(rect.right(), rect.top() - 3.0), Align2::RIGHT_BOTTOM, text, theme.caption_font(), c.accent);
        }
    }
}

/// A switch between a linear and a log scale.
fn toggle_scale(ui: &mut Ui, scale: &mut Scale, name: &str, hint: &str) {
    let mut log = *scale == Scale::Log;
    if ui.toggle_value(&mut log, name).on_hover_text(hint).changed() {
        *scale = if log { Scale::Log } else { Scale::Linear };
    }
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
    for t in plot.x.ticks() {
        let Some(px) = plot.x.px(t) else { continue };
        let x = rect.left() + px as f32;
        painter.line_segment([pos2(x, rect.bottom()), pos2(x, rect.bottom() + TICK_PX)], stroke);
        painter.text(
            pos2(x, rect.bottom() + TICK_PX),
            Align2::CENTER_TOP,
            float(t, DIGITS).to_string(),
            theme.tick_font(),
            c.ink2,
        );
    }
    for t in plot.y.ticks() {
        let Some(px) = plot.y.px(t) else { continue };
        let y = rect.bottom() - px as f32;
        painter.line_segment([pos2(rect.left() - TICK_PX, y), pos2(rect.left(), y)], stroke);
        painter.text(
            pos2(rect.left() - TICK_PX - 2.0, y),
            Align2::RIGHT_CENTER,
            float(t, DIGITS).to_string(),
            theme.tick_font(),
            c.ink2,
        );
    }
}

/// What the view says without bars: no values yet, or none a log value axis places.
fn empty(painter: &egui::Painter, theme: &Theme, rect: Rect, values: &TrackValues, settings: &Settings) {
    let d = values.distribution();
    let text = if d.is_empty() {
        format!("No {} values read yet", values.quantity().name())
    } else if settings.value_scale == Scale::Log {
        format!("None of the {} values lies above 0: a log x axis cannot place them", d.len())
    } else {
        format!("No bars for {} values", d.len())
    };
    painter.text(rect.center(), Align2::CENTER_CENTER, text, theme.ui_font(), theme.colors.ink2);
}
