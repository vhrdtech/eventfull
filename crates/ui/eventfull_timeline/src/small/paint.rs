//! What a small lane draws: the timeline's lane body, and beside or over it the two values, a limit, the pointer's line
//! and card, and words where there is no graph.

use egui::{
    Align2, Color32, Label, Painter, Pos2, Rect, Response, RichText, Shape, Stroke, StrokeKind, TextWrapMode, Tooltip, Ui, pos2, vec2,
};
use eventfull_time::Tick;
use eventfull_view::Orientation;
use eventfull_view::colour::{LaneColour, LaneHue};

use super::memory::Memory;
use super::{LaneState, SmallLane, points, range};
use crate::card;
use crate::cut;
use crate::lane::layout::LaneBody;
use crate::lane::refine::coarse_of;
use crate::lane::shade::Filtered;
use crate::surface::{Body, Layer, Surface, SurfaceProvider, paint_lane};
use crate::theme::Theme;

/// Stands for words that do not fit; the card says them.
const DASH: &str = "\u{2013}";
/// Between the words and the lane's edges.
const WORDS_INSET_PX: f32 = 4.0;
/// A limit's dashes and the gaps between them.
const LIMIT_DASH_PX: (f32, f32) = (4.0, 3.0);
/// Between the lane and its card.
const CARD_GAP_PX: f32 = 4.0;

/// The longest line of a card kept on one row.
const WHOLE_LINE_BYTES_MAX: usize = 40;

/// The body of `memory` as a painter takes it; none where there is nothing a small lane draws.
fn body_of(body: &LaneBody) -> Option<Body<'_>> {
    match body {
        LaneBody::Events(lane) => Some(Body::Events(lane)),
        LaneBody::Series(lane) => Some(Body::Series(lane)),
        LaneBody::Packets(lane) => Some(Body::Packets(lane)),
        LaneBody::Icons(lane) => Some(Body::Icons(lane)),
        LaneBody::Heatmap(lane) => Some(Body::Heatmap(lane)),
        LaneBody::Pictures(_) | LaneBody::Clips(_) | LaneBody::Empty | LaneBody::Failed(_) => None,
    }
}

/// Draws the graph of `lane` as `memory` laid it out, and the two values beside it.
pub(super) fn graph(
    ui: &Ui,
    (painter, theme): (&Painter, &Theme),
    provider: &mut dyn SurfaceProvider,
    (lane, memory): (&SmallLane<'_>, &Memory),
) {
    let room = &memory.room;
    if !room.has_numbers && memory.extremes.is_some() {
        painter.text(room.body.center(), Align2::CENTER_CENTER, DASH, theme.tick_font(), theme.colors.ink2);
    } else {
        memory.strip.paint(painter, theme, room);
    }
    if !room.has_line {
        return;
    }
    let clip = room.body.intersect(painter.clip_rect());
    let inside = painter.with_clip_rect(clip);
    if let (Some(body), Some(track)) = (body_of(&memory.body), memory.track()) {
        let picked = lane.colour.map(|c| LaneHue { colour: LaneColour::rgb(c.r(), c.g(), c.b()), axes: false });
        let surface = Surface {
            track,
            rect: room.body,
            clip,
            orientation: Orientation::Horizontal,
            body,
            layer: Layer { colour: picked.or(memory.hue), ..Layer::default() },
            focus: None,
            highlight: None,
            filter: memory.filtered.as_ref().and_then(Filtered::of_body),
            kept: &memory.painted,
        };
        cut::show(ui, &paint_lane(&inside, provider, theme, &surface));
    }
    if let Some(lacking) = &memory.lacking {
        crate::away::paint(&inside, (room.body, Orientation::Horizontal), theme, lacking);
    }
    crate::away::paint_coarse(&inside, (room.body, Orientation::Horizontal), theme, coarse_of(&memory.body));
    limit(&inside, theme, room.body, (lane, memory));
    if let Some(along) = memory.pointed.and_then(|tick| memory.along(tick)) {
        let x = room.body.left() + along as f32;
        inside.vline(x, room.body.y_range(), Stroke::new(theme.sizes.hover_line_px, theme.colors.hover_line));
    }
}

/// The dashed line at the limit of `lane`.
fn limit(painter: &Painter, theme: &Theme, body: Rect, (lane, memory): (&SmallLane<'_>, &Memory)) {
    let LaneBody::Series(series) = &memory.body else { return };
    let Some((limit, map)) = lane.limit.filter(|l| l.is_finite()).zip(range::map(series)) else {
        return;
    };
    let y = body.top() + map.across(limit) as f32;
    let line = [pos2(body.left(), y), pos2(body.right(), y)];
    let (dash, gap) = LIMIT_DASH_PX;
    painter.extend(Shape::dashed_line(&line, Stroke::new(theme.sizes.hairline_px, theme.colors.warn), dash, gap));
}

/// What `memory` says in place of its graph: before its first value that its bytes are on another PC, else [words].
pub(super) fn instead(memory: &Memory, field: Option<&str>) -> Option<String> {
    match (&memory.state, &memory.lacking) {
        (LaneState::Waiting, Some(lacking)) => Some(eventfull_view::away::words(lacking.why).to_owned()),
        (state, _) => words(state, field),
    }
}

/// What a lane without a graph says; none for one that has one.
pub(super) fn words(state: &LaneState, field: Option<&str>) -> Option<String> {
    let field = field.unwrap_or_default();
    match state {
        LaneState::Waiting => Some("Not read yet".to_owned()),
        LaneState::Live | LaneState::Quiet => None,
        LaneState::NoField => Some(format!("This item has no field `{field}`.")),
        LaneState::NotANumber if field.is_empty() => Some("The item is not a number: it has no graph.".to_owned()),
        LaneState::NotANumber => Some(format!("`{field}` is not a number: it has no graph.")),
        LaneState::Refused(why) | LaneState::Failed(why) => Some(why.clone()),
    }
}

/// Draws `words` in the middle of the lane, a dash where they have no room; whether they are whole.
pub(super) fn say(painter: &Painter, theme: &Theme, rect: Rect, words: &str) -> bool {
    let (font, ink) = (theme.ui_font(), theme.colors.ink3);
    let text = painter.layout_no_wrap(words.to_owned(), font.clone(), ink);
    let room = rect.shrink2(vec2(WORDS_INSET_PX, 0.0)).size();
    if text.size().x <= room.x && text.size().y <= room.y {
        painter.galley(rect.center() - text.size() / 2.0, text, ink);
        return true;
    }
    painter.text(rect.center(), Align2::CENTER_CENTER, DASH, font, ink);
    false
}

/// The ring of a lane the keyboard is on.
pub(super) fn focus(painter: &Painter, theme: &Theme, response: &Response) {
    if ve_theme::shows_focus(response) {
        let edge = Stroke::new(theme.sizes.hairline_px, theme.colors.accent);
        painter.rect_stroke(response.rect, theme.sizes.corner_px, edge, StrokeKind::Inside);
    }
}

/// The lines of the card at the pointer: the value and its age, `about` under it, then what the lane has no room for.
pub(super) fn card_lines(memory: &Memory, (now, why_not_shown): (Option<Tick>, Option<String>), about: Option<&str>) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(p) = &memory.pointer {
        let age = now.map(|now| points::age(memory.clock(), (p.tick, now), memory.s_per_px())).unwrap_or_default();
        // why there is no value is a sentence of its own
        lines.push(match (&p.value, p.text.is_empty()) {
            (Some(_), _) => format!("{}, {age}", p.text),
            (None, false) => p.text.clone(),
            (None, true) => age,
        });
        lines.extend(about.map(str::to_owned));
    }
    if let Some(extremes) = memory.extremes.as_ref().filter(|_| !memory.room.has_numbers) {
        lines.push(extremes.text.clone());
    }
    lines.extend(why_not_shown);
    lines
}

/// Shows `lines` in a card above or below the lane, at the pointer's place along it.
pub(super) fn card(ui: &Ui, theme: &Theme, response: &Response, (at, lines): (Pos2, &[String])) {
    if lines.is_empty() {
        return;
    }
    let about = Rect::from_x_y_ranges(at.x..=at.x, response.rect.y_range());
    let mut tip = Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), response.id.with("small-lane-card"), about);
    tip.popup = tip.popup.gap(CARD_GAP_PX).frame(card::frame(theme));
    tip.show(|ui| {
        crate::theme::compact(ui);
        for (i, line) in lines.iter().enumerate() {
            let ink: Color32 = if i == 0 { theme.colors.ink } else { theme.colors.ink2 };
            let text = RichText::new(line).font(theme.ui_font()).color(ink);
            // a value holds its line; a sentence may take several
            let wrap = if line.len() < WHOLE_LINE_BYTES_MAX {
                TextWrapMode::Extend
            } else {
                TextWrapMode::Wrap
            };
            ui.add(Label::new(text).wrap_mode(wrap));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lane_without_a_graph_names_the_field_it_lacks() {
        let said = |state| words(&state, Some("current")).unwrap_or_default();
        assert_eq!(said(LaneState::NoField), "This item has no field `current`.");
        assert_eq!(said(LaneState::NotANumber), "`current` is not a number: it has no graph.");
        assert_eq!(said(LaneState::Refused("No room.".to_owned())), "No room.");
        assert_eq!(words(&LaneState::Live, None), None);
    }
}
