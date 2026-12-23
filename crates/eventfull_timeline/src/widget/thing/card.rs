//! What a card over a thing says, and its drawing: the title with its mark and its key word, a time, how far that is from
//! what stands near, a few lines of text or facts, a line per lane, and what a click or a drag does (TL-55).

use egui::{Color32, Rect, RichText, Sense, StrokeKind, Ui, vec2};
use eventfull_view::card::{CARD_TEXT_LINES_MAX, Distance, Foot, Mark, Row, Tone, WhenText};
use eventfull_view::time_text::TimeText;

use crate::card::{QUICK_WIDTH_PX_MAX, Quick, SWATCH_PX, VALUE_GAP_PX};
use crate::cut::fit;
use crate::head::{HeadIcon, HeadState, ICON_PX, LIGHT_PX};
use crate::theme::Theme;

/// The widest title that shows whole on its line, a mark and a key word beside it; a wider one is said again below it.
const TITLE_WIDTH_PX_MAX: f32 = 200.0;

/// What stands before a title or a line's name.
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::widget) enum Lead {
    /// Nothing.
    #[default]
    None,
    /// The head's icon in an ink.
    Icon(HeadIcon, Color32),
    /// A lane's light.
    Light(HeadState),
    /// A square of a colour: a layer's, the cursor's.
    Swatch(Color32),
}

/// A fact: its name, its value and the value's unit, empty for none.
#[derive(Debug, Clone, Default)]
pub(in crate::widget) struct Fact {
    pub(in crate::widget) name: String,
    pub(in crate::widget) value: String,
    pub(in crate::widget) unit: String,
}

impl Fact {
    /// `value`, named `name`, without a unit of its own.
    pub(in crate::widget) fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self { name: name.into(), value: value.into(), unit: String::new() }
    }
}

/// One lane's or marker's line: its mark, its name, and at the right its value in an ink.
#[derive(Debug, Clone)]
pub(in crate::widget) struct Line {
    pub(in crate::widget) lead: Lead,
    pub(in crate::widget) name: String,
    pub(in crate::widget) value: String,
    pub(in crate::widget) ink: Color32,
}

/// How far a card's time is from something near it.
#[derive(Debug, Clone)]
pub(in crate::widget) struct Away {
    length: TimeText,
    side: &'static str,
    from: String,
}

impl Away {
    /// `d` with the name it borrows.
    pub(in crate::widget) fn of(d: &Distance<'_>) -> Self {
        Self { length: d.length, side: d.side, from: d.from.to_owned() }
    }
}

/// What the card over a thing says; its parts in the order they are drawn.
#[derive(Debug, Clone, Default)]
pub(in crate::widget) struct ThingCard {
    pub(in crate::widget) lead: Lead,
    /// What the thing is.
    pub(in crate::widget) title: String,
    /// The word or number that matters most, at the title's right.
    pub(in crate::widget) key: Option<(String, Tone)>,
    pub(in crate::widget) time: Option<WhenText>,
    /// At most two.
    pub(in crate::widget) away: Vec<Away>,
    /// Paragraphs; an empty one is left out.
    pub(in crate::widget) text: Vec<String>,
    pub(in crate::widget) facts: Vec<Fact>,
    pub(in crate::widget) lines: Vec<Line>,
    /// The click, drag or key, and what it does.
    pub(in crate::widget) foot: Option<(&'static str, String)>,
    /// The view lane whose own words follow (TL-214).
    pub(in crate::widget) view: Option<String>,
}

impl ThingCard {
    /// A card that says `text` alone: what a part drawn cut says in full.
    pub(in crate::widget) fn whole(text: impl Into<String>) -> Self {
        Self { text: vec![text.into()], ..Self::default() }
    }

    /// Draws the card, a view lane's own words through `tip`.
    pub(in crate::widget) fn draw(&self, ui: &mut Ui, theme: &Theme, tip: &dyn Fn(&str, &mut Ui)) {
        let title = ui.painter().layout_no_wrap(self.title.clone(), theme.caption_font(), theme.colors.ink);
        let long = title.size().x > TITLE_WIDTH_PX_MAX;
        Quick::show(ui, theme, |card| {
            if !self.title.is_empty() {
                card.title(&self.title, self.key.clone(), |ui, theme| self.lead.draw(ui, theme));
                // a long title is cut to its line
                if long {
                    card.text(&self.title, CARD_TEXT_LINES_MAX);
                }
            }
            if let Some(time) = &self.time {
                card.time(time.clone());
            }
            if !self.away.is_empty() {
                let mut all = self.away.iter().map(|a| Distance { length: a.length, side: a.side, from: &a.from });
                card.distances([all.next(), all.next()]);
            }
            for text in self.text.iter().filter(|t| !t.is_empty()) {
                card.text(text, CARD_TEXT_LINES_MAX);
            }
            let rows: Vec<Row<'_>> = self.facts.iter().map(row).collect();
            card.fields(&rows);
            for line in &self.lines {
                card.parts(Some((line.value.clone(), theme.label_font(), line.ink)), |ui, theme, room| {
                    let left = ui.cursor().min.x;
                    line.lead.draw(ui, theme);
                    let room = room - (ui.cursor().min.x - left);
                    let (name, _) = fit(ui.painter(), &line.name, &theme.ui_font(), room);
                    ui.label(RichText::new(name).font(theme.ui_font()).color(theme.colors.ink2));
                });
            }
            if let Some((key, shows)) = &self.foot {
                card.foot(Foot { key: Some(key), shows });
            }
        });
        if let Some(view) = &self.view {
            ui.scope(|ui| {
                ui.set_max_width(QUICK_WIDTH_PX_MAX);
                tip(view, ui);
            });
        }
    }
}

/// `fact` as a row of the card.
fn row(fact: &Fact) -> Row<'_> {
    Row {
        heading: None,
        name: &fact.name,
        value: &fact.value,
        unit: &fact.unit,
        mark: Mark::None,
    }
}

impl Lead {
    /// Draws it and the gap after it.
    fn draw(self, ui: &mut Ui, theme: &Theme) {
        let place = |ui: &mut Ui, px: f32| -> Rect {
            let (r, _) = ui.allocate_exact_size(vec2(px, px), Sense::hover());
            ui.add_space(VALUE_GAP_PX);
            r
        };
        match self {
            Self::None => {}
            Self::Icon(icon, ink) => {
                let r = place(ui, ICON_PX);
                icon.paint(ui.painter(), r, ink);
            }
            Self::Light(state) => {
                let r = place(ui, LIGHT_PX);
                state.paint(ui.painter(), theme, r.center(), LIGHT_PX);
            }
            Self::Swatch(colour) => {
                let r = place(ui, SWATCH_PX);
                ui.painter().rect_filled(r, theme.sizes.corner_px, colour);
                let edge = egui::Stroke::new(theme.sizes.hairline_px, theme.colors.line);
                ui.painter().rect_stroke(r, theme.sizes.corner_px, edge, StrokeKind::Inside);
            }
        }
    }
}
