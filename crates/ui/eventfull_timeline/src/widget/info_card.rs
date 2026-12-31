//! What a track's info window draws (TL-328): the track's state, its picture, three numbers, a line per section of
//! its inspector, the host's note, and what the file does not hold.

use std::sync::Arc;

use egui::{
    Align, Align2, Color32, CursorIcon, FontFamily, FontId, Galley, Layout, Mesh, Painter, Pos2, Rect, Response, RichText, Role, Sense,
    Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};
use eventfull_store::{LaneTrack, TrackShape};
use eventfull_view::Orientation;
use eventfull_view::card::{Mark, Row};
use eventfull_view::colour::LaneHue;
use eventfull_view::inspect::overview::{Line, Number, Overview, Picture, TrackState};
use eventfull_view::inspect::section::Section;
use eventfull_view::series::SeriesLane;
use eventfull_view::status::StateKind;
use ve_theme::shows_focus;

use super::head::shape_icon;
use super::heads::LaneNote;
use super::info_read::TrackInfo;
use crate::card::Card;
use crate::frame::{Frame, PixelGrid};
use crate::head::{HeadState, ICON_PX, LIGHT_PX};
use crate::kept::Kept;
use crate::lane::layout::LaneBody;
use crate::surface::{Body, Layer, Surface};
use crate::theme::{FAMILY_MONO_BOLD, Theme};

/// Between the window's parts, in points.
const GAP_PX: f32 = 8.0;
/// The room of the times under the picture.
const TIMES_PX: f32 = 18.0;
/// A number's text.
const NUMBER_PX: f32 = 19.0;
/// The least size of a number that has no room at [NUMBER_PX].
const NUMBER_MIN_PX: f32 = 9.0;
/// Between a number and its unit.
const UNIT_GAP_PX: f32 = 4.0;
/// A line's name.
const NAME_PX: f32 = 78.0;
/// The room of the mark at a line's end.
const CHEVRON_PX: f32 = 16.0;
/// Over and under a line's text.
const LINE_PAD_PX: f32 = 7.0;
/// Around a badge's text.
const BADGE_PAD_PX: Vec2 = vec2(5.0, 1.0);
/// The bar of a share: its thickness.
const SHARE_PX: f32 = 6.0;
/// The least of a share's bar that still shows.
const SHARE_MIN_PX: f32 = 2.0;
/// A series' line in the picture.
const TRACE_PX: f32 = 1.2;
/// Opacity of an envelope: channels over each other stay apart.
const ENVELOPE_ALPHA: f32 = 0.75;
/// The section the picture opens: what it draws is what the track contains.
const PICTURE_OPENS: Section = Section::Contents;

/// Where a track's info is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// In a window of its own: its foot leads to the inspector.
    Window,
    /// In the inspector, as its first page.
    Inspector,
}

/// A track to draw the info of: which, its shape, its colour, and what its windows keep between frames.
pub(crate) struct Of<'a> {
    pub(crate) track: LaneTrack,
    pub(crate) shape: TrackShape,
    /// Where its items come from, as its producer says.
    pub(crate) origin: &'a [(String, String)],
    pub(crate) hue: Option<LaneHue>,
    /// What the host says of the device it waits for: `For mic0 since 14:03:12`.
    pub(crate) waits: Option<String>,
    pub(crate) kept: &'a Kept,
    pub(crate) place: Place,
}

/// Draws `info` with the host's `note`: its line in place of the overview's, its rows and its text under the lines.
/// Gives the section a click opens.
pub(crate) fn show(ui: &mut Ui, theme: &Theme, of: &Of<'_>, info: &TrackInfo, note: Option<&LaneNote>) -> Option<Section> {
    let o = &info.overview;
    ui.style_mut().interaction.selectable_labels = false;
    ui.spacing_mut().item_spacing.y = 0.0;
    let line = note.and_then(|n| n.line.as_deref()).unwrap_or(&o.line);
    state(ui, theme, of, line, o.state);
    ui.add_space(GAP_PX);
    let mut to = None;
    if let Some((picture, body)) = &info.picture
        && picture_ui(ui, theme, of, (picture, body, info.size)).clicked()
    {
        to = Some(PICTURE_OPENS);
    }
    numbers(ui, theme, &o.numbers);
    ui.add_space(GAP_PX);
    for line in &o.lines {
        if line_ui(ui, theme, line).clicked() {
            to = Some(line.section);
        }
    }
    said(ui, theme, of.origin, note);
    foot(ui, theme, o, of.place).or(to)
}

/// The head: the track's kind and what it is, `line`, with its state at the right.
fn state(ui: &mut Ui, theme: &Theme, of: &Of<'_>, line: &str, state: TrackState) {
    let light = match state {
        TrackState::Damaged => Some(HeadState::Failed),
        TrackState::Stale => Some(HeadState::Stale),
        TrackState::Live => Some(HeadState::Live),
        TrackState::Empty => Some(HeadState::NoData),
        TrackState::Closed => None,
    };
    // a wait says more than whether the last run is open; lost or stale data is still the first thing to know
    let waits = of.waits.as_deref().filter(|_| !matches!(state, TrackState::Damaged | TrackState::Stale));
    let (light, word, meaning) = match waits {
        Some(waits) => (Some(HeadState::Waiting), StateKind::Waiting.word(), waits),
        None => (light, state.word(), state.meaning()),
    };
    let ink = light.map_or(theme.colors.ink3, |l| l.ink(theme));
    // a centred layout takes all the height it is given: here one row's
    let row = vec2(ui.available_width(), ICON_PX.max(theme.sizes.text_ui_px));
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        ui.label(RichText::new(word).font(theme.label_font()).color(ink)).on_hover_text(meaning);
        if let Some(light) = light {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(LIGHT_PX), Sense::hover());
            resp.on_hover_text(meaning);
            light.paint(ui.painter(), theme, r.center(), LIGHT_PX);
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(ICON_PX), Sense::hover());
            shape_icon(of.shape).paint(ui.painter(), icon, colour(theme, of, 0));
            ui.add(egui::Label::new(RichText::new(line).font(theme.ui_font()).color(theme.colors.ink3)).truncate());
        });
    });
}

/// The colour of channel `channel` of the track.
fn colour(theme: &Theme, of: &Of<'_>, channel: usize) -> Color32 {
    crate::series::layer_colour(theme, layer(of), channel, &[])
}

fn layer(of: &Of<'_>) -> Layer {
    // drawn as a layer over another: a picture has no lines of a lane's own
    Layer { index: 1, count: 2, colour: of.hue, ..Layer::default() }
}

/// The track over all of its time, laid out `wide` and `high`, with the times under it, over the width there is: while
/// that changes, what is laid out is cut at its edge.
fn picture_ui(ui: &mut Ui, theme: &Theme, of: &Of<'_>, (picture, body, (wide, high)): (&Picture, &LaneBody, (f32, f32))) -> Response {
    let c = &theme.colors;
    let size = vec2(ui.available_width(), high + TIMES_PX);
    let (all, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("All of its time; a click opens {}", PICTURE_OPENS.name()));
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "The track over all of its time"));
    let r = Rect::from_min_size(all.min, vec2(wide, high));
    let around = ui.painter().with_clip_rect(ui.clip_rect().intersect(all.expand(theme.sizes.hairline_px)));
    let painter = around.with_clip_rect(around.clip_rect().intersect(r));
    painter.rect_filled(r, 0.0, c.bg);
    lane(&painter, theme, of, r, body);
    let edge = if resp.hovered() || shows_focus(&resp) { c.ink3 } else { c.grid };
    around.rect_stroke(r, 0.0, Stroke::new(theme.sizes.hairline_px, edge), StrokeKind::Outside);
    let last = picture.ticks.len().saturating_sub(1);
    for (i, t) in picture.ticks.iter().enumerate() {
        let align = match i {
            _ if last == 0 => Align2::CENTER_TOP,
            0 => Align2::LEFT_TOP,
            _ if i == last => Align2::RIGHT_TOP,
            _ => Align2::CENTER_TOP,
        };
        let at = pos2(r.min.x + t.along as f32, r.max.y + 3.0);
        around.text(at, align, &t.text, theme.tick_font(), c.ink3);
    }
    resp
}

/// The laid out `body` in `r`.
fn lane(painter: &Painter, theme: &Theme, of: &Of<'_>, r: Rect, body: &LaneBody) {
    let frame = Frame {
        rect: r,
        o: Orientation::Horizontal,
        k: 1.0,
        pixels: PixelGrid::POINTS,
    };
    match body {
        LaneBody::Events(lane) => super::overview::events(painter, &frame, (theme, colour(theme, of, 0)), lane),
        LaneBody::Series(lane) => series(painter, theme, &frame, lane, &|n| colour(theme, of, n)),
        LaneBody::Heatmap(lane) => {
            let surface = Surface {
                track: of.track,
                rect: r,
                clip: painter.clip_rect(),
                orientation: Orientation::Horizontal,
                body: Body::Heatmap(lane),
                layer: layer(of),
                focus: None,
                highlight: None,
                filter: None,
                kept: of.kept,
            };
            crate::surface::paint_texts(painter, theme, &surface);
        }
        LaneBody::Failed(e) => {
            let text = painter.layout(e.to_string(), theme.ui_font(), theme.colors.error, r.width() - 2.0 * GAP_PX);
            painter.galley(r.min + Vec2::splat(GAP_PX), text, theme.colors.error);
        }
        LaneBody::Empty | LaneBody::Packets(_) | LaneBody::Icons(_) | LaneBody::Pictures(_) | LaneBody::Clips(_) => {}
    }
}

/// A series: its envelopes, its lines where the picture holds few samples, its bits, in `colour` of each channel.
fn series(painter: &Painter, theme: &Theme, f: &Frame, lane: &SeriesLane, colour: &dyn Fn(usize) -> Color32) {
    let mut mesh = Mesh::default();
    let across = |v: f64| v as f32;
    for e in &lane.envelopes {
        let c = colour(e.channel).gamma_multiply(ENVELOPE_ALPHA);
        for col in lane.columns_of(e) {
            let (top, bottom) = (across(e.map.across(col.max)), across(e.map.across(col.min)));
            let least = theme.sizes.hairline_px;
            mesh.add_colored_rect(f.rect(col.along - 0.5, col.along + 0.5, top, bottom.max(top + least)), c);
        }
    }
    for b in &lane.bits {
        let Some(l) = lane.lanes.get(b.lane) else { continue };
        let to = b.along1.max(b.along0 + 1.0);
        mesh.add_colored_rect(f.rect(b.along0, to, across(l.across0), across(l.across1)), colour(b.channel));
    }
    painter.add(mesh);
    for t in &lane.traces {
        let line: Vec<Pos2> = lane.points_of(t).iter().map(|p| f.pt(p.along, across(t.map.across(p.value)))).collect();
        painter.add(Shape::line(line, Stroke::new(TRACE_PX, colour(t.channel))));
    }
}

/// The size of a number's text `value` points wide at [NUMBER_PX], beside a unit `unit` wide in a column of `room`: a
/// number is never cut, since a part of it reads as another one. A long unit leaves it half the room.
fn number_px(value: f32, unit: f32, room: f32) -> f32 {
    let beside = if unit > 0.0 { (unit + UNIT_GAP_PX).min(room / 2.0) } else { 0.0 };
    let room = room - beside;
    if value <= room {
        return NUMBER_PX;
    }
    // half points: a text's width does not follow its size exactly
    ((NUMBER_PX * room / value * 2.0).floor() / 2.0).max(NUMBER_MIN_PX)
}

/// A share as a percentage: a small one is not called none, and a part not all.
fn percent(share: f32) -> String {
    let p = share * 100.0;
    match p {
        _ if p > 0.0 && p < 1.0 => "under 1 %".to_owned(),
        _ if p > 99.0 && p < 100.0 => "over 99 %".to_owned(),
        _ => format!("{p:.0} %"),
    }
}

/// The three numbers side by side, each over its caption.
fn numbers(ui: &mut Ui, theme: &Theme, numbers: &[Number; 3]) {
    let c = &theme.colors;
    let bold = FontId::new(NUMBER_PX, FontFamily::Name(FAMILY_MONO_BOLD.into()));
    ui.add_space(GAP_PX);
    ui.columns_const(|columns: &mut [Ui; 3]| {
        for (ui, n) in columns.iter_mut().zip(numbers) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = UNIT_GAP_PX;
                let wide = |text: &str, font: &FontId| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), c.ink).size().x;
                let (value, unit) = (wide(&n.value, &bold), wide(&n.unit, &theme.label_font()));
                let font = FontId::new(number_px(value, unit, ui.available_width()), bold.family.clone());
                ui.label(RichText::new(&n.value).font(font).color(c.ink));
                // whole under the pointer where it is cut
                ui.add(egui::Label::new(RichText::new(&n.unit).font(theme.label_font()).color(c.ink3)).truncate());
            });
            // a column justifies its texts, which spreads the words of a caption of two lines
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.label(RichText::new(&n.caption).font(theme.ui_font()).color(c.ink3));
            });
        }
    });
}

/// One line: its name, what it says, and a mark that it opens; the whole width takes the click.
fn line_ui(ui: &mut Ui, theme: &Theme, line: &Line) -> Response {
    let c = &theme.colors;
    let under = ui.painter().add(Shape::Noop);
    let top = ui.cursor().min;
    let wide = ui.available_width();
    let texts = Rect::from_min_size(pos2(top.x + NAME_PX, top.y + LINE_PAD_PX), vec2(wide - NAME_PX - CHEVRON_PX, f32::INFINITY));
    let said = ui.scope_builder(UiBuilder::new().max_rect(texts).layout(Layout::top_down(Align::Min)), |ui| {
        says(ui, theme, line);
    });
    let height = said.response.rect.height().max(theme.sizes.text_ui_px) + 2.0 * LINE_PAD_PX;
    let r = Rect::from_min_size(top, vec2(wide, height.ceil()));
    let resp = ui.interact(r, ui.scope_id().with(("eventfull-info-line", line.name)), Sense::click());
    ui.advance_cursor_after_rect(r);
    let mut resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if let Some(share) = line.share {
        // the line lies over its bar and takes the pointer there
        resp = resp.on_hover_text(format!("The bar: {} of what its runs take on disk", percent(share)));
    }
    resp.widget_info(|| {
        let badges = line.badges.join(", ");
        let said = [&badges, &line.value, &line.note, &line.trouble].map(String::as_str);
        let said: Vec<&str> = said.into_iter().filter(|s| !s.is_empty()).collect();
        WidgetInfo::labeled(Role::Button, true, format!("{}: {}", line.name, said.join(", ")))
    });
    let lit = resp.hovered() || shows_focus(&resp);
    if lit {
        ui.painter().set(under, Shape::rect_filled(r, 0.0, c.grid));
    }
    ui.painter().hline(r.x_range(), r.top(), Stroke::new(theme.sizes.hairline_px, c.grid));
    ui.painter().text(pos2(r.min.x, texts.min.y), Align2::LEFT_TOP, line.name, theme.ui_font(), c.ink3);
    let (tip, ink) = (pos2(r.max.x - 4.0, r.center().y), if lit { c.ink } else { c.ink4 });
    let arm = |dy: f32| [tip + vec2(-4.0, dy), tip];
    for dy in [-4.0, 4.0] {
        ui.painter().line_segment(arm(dy), Stroke::new(theme.sizes.hairline_px, ink));
    }
    resp
}

/// What `line` says, each part under the last: its badges, its value with its note, its share as a bar, its trouble.
fn says(ui: &mut Ui, theme: &Theme, line: &Line) {
    let c = &theme.colors;
    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
    ui.horizontal_wrapped(|ui| {
        if !line.value.is_empty() {
            ui.label(RichText::new(&line.value).font(theme.label_font()).color(c.ink));
        }
        for b in &line.badges {
            badge(ui, theme, b);
        }
        if !line.note.is_empty() {
            ui.label(RichText::new(&line.note).font(theme.ui_font()).color(c.ink3));
        }
    });
    if let Some(share) = line.share {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - GAP_PX, SHARE_PX), Sense::hover());
        ui.painter().rect_filled(r, 0.0, c.grid);
        let own = (r.width() * share.clamp(0.0, 1.0)).max(SHARE_MIN_PX);
        ui.painter().rect_filled(r.with_max_x(r.min.x + own), 0.0, c.ink3);
    }
    if !line.trouble.is_empty() {
        ui.label(RichText::new(&line.trouble).font(theme.ui_font()).color(c.error));
    }
}

/// A part's name in a thin frame.
fn badge(ui: &mut Ui, theme: &Theme, text: &str) {
    let c = &theme.colors;
    let galley: Arc<Galley> = ui.painter().layout_no_wrap(text.to_owned(), theme.label_font(), c.ink2);
    let (r, _) = ui.allocate_exact_size(galley.size() + 2.0 * BADGE_PAD_PX, Sense::hover());
    let stroke = Stroke::new(theme.sizes.hairline_px, c.line);
    ui.painter().rect_stroke(r, theme.sizes.corner_small_px, stroke, StrokeKind::Inside);
    ui.painter().galley(r.min + BADGE_PAD_PX, galley, c.ink2);
}

/// What others say of the track: its producer where its items come from, `origin`, and the host what wrote it, its own
/// rows under their headings, its text.
fn said(ui: &mut Ui, theme: &Theme, origin: &[(String, String)], note: Option<&LaneNote>) {
    let mut groups = vec![("Origin", origin)];
    if let Some(note) = note {
        groups.push(("Written by", note.written_by.as_slice()));
        groups.extend(note.groups.iter().map(|(g, rows)| (g.as_str(), rows.as_slice())));
    }
    let mut card = Card::new(ui, theme);
    for (group, rows) in groups {
        card.rows(rows.iter().enumerate().map(|(i, (name, value))| Row {
            heading: (i == 0).then_some(group),
            name,
            value,
            unit: "",
            mark: Mark::None,
        }));
    }
    if let Some(text) = note.map(|n| &n.text).filter(|t| !t.is_empty()) {
        card.heading("Note");
        card.text(text);
    }
}

/// The foot: what the file does not hold, and in a window of its own what a line does and the button that opens the
/// inspector.
fn foot(ui: &mut Ui, theme: &Theme, o: &Overview, place: Place) -> Option<Section> {
    let quiet = |text: &str| RichText::new(text).font(theme.ui_font()).color(theme.colors.ink3);
    ui.add_space(GAP_PX);
    for text in &o.absent {
        ui.label(quiet(text));
    }
    if place == Place::Inspector {
        return None;
    }
    ui.add_space(GAP_PX);
    ui.horizontal(|ui| {
        ui.label(quiet("A line opens the inspector there."));
        let button = ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.button("Inspect"));
        button.inner.clicked().then_some(Section::Overview)
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A count of 1 000 000 000 items is wider than its column: it is drawn smaller, not into the next one.
    #[test]
    fn a_wide_number_stays_in_its_column() {
        assert!(number_px(120.0, 0.0, 138.0) >= NUMBER_PX, "one that fits keeps its size");
        for (value, unit) in [(150.0, 0.0), (120.0, 40.0), (130.0, 300.0)] {
            let px = number_px(value, unit, 138.0);
            let beside = if unit > 0.0 { (unit + UNIT_GAP_PX).min(69.0) } else { 0.0 };
            assert!(px < NUMBER_PX && px > NUMBER_MIN_PX, "{value} beside {unit}: {px}");
            assert!(value * px / NUMBER_PX + beside <= 138.0, "{value} beside {unit}: {px}");
        }
    }

    #[test]
    fn a_small_share_is_not_none() {
        let said = [0.0, 0.004, 0.25, 0.996, 1.0].map(percent);
        assert_eq!(said, ["0 %", "under 1 %", "25 %", "over 99 %", "100 %"]);
    }
}
