//! The things of time (TL-55): the cursor's flag, the playhead, the selection, the markers and the ends of the project.

use egui::{Id, Pos2, Rect, Ui};
use eventfull_time::{FloatSecs, Tick, TickSpan};
use eventfull_view::card::{CardClock, Tone, WhenText};
use eventfull_view::card_place::Near;
use eventfull_view::ruler::FLAG_LOOP;
use eventfull_view::{Orientation, TimeAxis};

use super::card::{Away, Fact, Lead, Line, ThingCard};
use super::{Drawn, Thing};
use crate::card::items_text;
use crate::card::value::area_of;
use crate::ruler::FLAG_PX;
use crate::theme::Theme;
use crate::widget::Timeline;
use crate::widget::edit::along_in;
use crate::window::{self, Marker, rect};

/// How near the pointer is to an end of the project to mean it, in points.
const END_REACH_PX: f64 = 4.0;
/// The markers a card lists at most.
const MARKERS_MAX: usize = 6;

impl Timeline {
    /// The flag on the ruler, the marker or the end of the project at `p`.
    pub(super) fn time_thing(&self, ui: &Ui, theme: &Theme, (p, drawn): (Pos2, Drawn<'_>)) -> Option<Thing> {
        let ruler = rect(drawn.origin, drawn.a.ruler);
        let markers = rect(drawn.origin, drawn.a.markers);
        if ruler.contains(p) {
            self.cursor_thing(ui, theme, (p, ruler), drawn)
                .or_else(|| self.end_thing((p, ruler), drawn))
                .or_else(|| selection_thing(theme, (p, ruler), drawn))
        } else if markers.contains(p) {
            markers_thing(ui, theme, p, drawn).or_else(|| self.end_thing((p, markers), drawn))
        } else {
            // the pinned lanes have an area of their own (TRK-20)
            let lanes = [drawn.a.pinned, drawn.a.body].map(|part| rect(drawn.origin, part));
            let over = lanes.into_iter().find(|part| part.contains(p))?;
            self.end_thing((p, over), drawn)
        }
    }

    /// The cursor's flag, or the playhead's while it plays (TL-237).
    fn cursor_thing(&self, ui: &Ui, theme: &Theme, (p, ruler): (Pos2, Rect), drawn: Drawn<'_>) -> Option<Thing> {
        let Drawn { a, view, window: w, .. } = drawn;
        let flag = w.ruler.cursor.as_ref()?;
        let at = view.cursor_moment()?;
        let k = w.ruler.scale as f32;
        let text = ui.painter().layout_no_wrap(flag.text.clone(), theme.tick_bold_font(), theme.colors.ink).size();
        let mark = if flag.looping { FLAG_LOOP as f32 * k } else { 0.0 };
        let wide = text.x + 10.0 * k + mark;
        let along = flag.along as f32;
        // where the ruler's painter puts it
        let place = match a.orientation {
            Orientation::Horizontal => {
                let half = wide / 2.0;
                let mid = along.clamp(half, (ruler.width() - half).max(half));
                let x = ruler.left() + mid;
                Rect::from_x_y_ranges(x - half..=x + half, ruler.top()..=ruler.top() + 2.0 + FLAG_PX * k)
            }
            Orientation::Vertical => {
                let half = (FLAG_PX * k).max(text.y + 4.0) / 2.0;
                let y = ruler.top() + along;
                Rect::from_x_y_ranges(ruler.left()..=ruler.left() + 2.0 + wide, y - half..=y + half)
            }
        };
        if !place.contains(p) {
            return None;
        }
        let on = card_clock(drawn);
        let mut card = ThingCard {
            lead: Lead::Swatch(theme.colors.accent),
            title: "Cursor".to_owned(),
            time: Some(on.moment(at)),
            foot: Some(("drag", "moves it".to_owned())),
            ..ThingCard::default()
        };
        if let Some(speed) = view.transport().playing() {
            card.title = "Playhead".to_owned();
            let text = speed.whole().map_or_else(|| speed.to_string(), |times| format!("{times}\u{d7}"));
            card.key = Some((text, Tone::Plain));
            if let Some(from) = view.played_from_moment() {
                card.facts.push(Fact::new("started at", on.moment(from).when));
            }
            if let Some(span) = view.loop_span().and(view.loop_moments()) {
                card.facts.push(Fact::new("loops", on.stretch_moments(span).when));
            }
            card.foot = self.transport_keys.then(|| ("Space", "pauses".to_owned()));
        }
        Some(Thing {
            id: Id::unique(("eventfull-thing-cursor", view.transport().playing().is_some())),
            near: Near::Lane(area_of(ruler)),
            card,
        })
    }

    /// Whether `along` lies within reach of an end of the project, whose own card shows there.
    pub(in crate::widget) fn at_an_end(&self, axis: &TimeAxis, along: f64) -> bool {
        self.tape_ends(axis).is_some_and(|t| near_to(t.start, along) || (near_to(t.end, along) && !t.live))
    }

    /// The end of the project within reach of `p` in `strip`, a part of the window along time (TL-311); none for the live
    /// edge, where it goes on.
    fn end_thing(&self, (p, strip): (Pos2, Rect), drawn: Drawn<'_>) -> Option<Thing> {
        let Drawn { a, axis, .. } = drawn;
        let (ends, tape) = (self.tape_ends(axis)?, self.tape()?);
        let along = along_in(a.orientation, strip, p);
        let (word, at, title, text) = if near_to(ends.start, along) {
            ("start", tape.from, "Start of the project", "Nothing was recorded before it.")
        } else if near_to(ends.end, along) && !ends.live {
            ("end", tape.to, "End of the project", "Nothing was recorded after it.")
        } else {
            return None;
        };
        let on = card_clock(drawn);
        let length = TickSpan::new(tape.from, tape.to).and_then(|s| on.stretch(s).lasts);
        Some(Thing {
            id: Id::unique(("eventfull-thing-end", word)),
            near: Near::Lane(area_of(strip)),
            card: ThingCard {
                title: title.to_owned(),
                time: Some(instant(&on, at)),
                text: vec![text.to_owned()],
                facts: length.map(|l| Fact::new("project", l.to_string())).into_iter().collect(),
                ..ThingCard::default()
            },
        })
    }
}

/// Whether `along` lies within [END_REACH_PX] of `end`.
fn near_to(end: Option<f64>, along: f64) -> bool {
    end.is_some_and(|e| (e - along).abs() <= END_REACH_PX)
}

/// The selected stretch where it runs along the ruler (IX-2).
fn selection_thing(theme: &Theme, (p, ruler): (Pos2, Rect), drawn: Drawn<'_>) -> Option<Thing> {
    let Drawn { a, view, window: w, .. } = drawn;
    let mark = w.ruler.selection.as_ref()?;
    let along = along_in(a.orientation, ruler, p);
    if along < mark.along0 || along > mark.along1 {
        return None;
    }
    let selection = view.selection();
    let WhenText { when, lasts } = card_clock(drawn).stretch_moments(selection.range_moments()?);
    let items = selection.items().len() as u64;
    let mut facts = Vec::new();
    if items > 0 {
        facts.push(Fact::new("holds", items_text(items)));
    }
    if mark.looping {
        facts.push(Fact::new("play", "loops it"));
    }
    Some(Thing {
        id: Id::unique("eventfull-thing-selection"),
        near: Near::Lane(area_of(ruler)),
        card: ThingCard {
            lead: Lead::Swatch(theme.colors.accent),
            title: "Selection".to_owned(),
            key: lasts.map(|l| (l.to_string(), Tone::Plain)),
            time: Some(WhenText { when, lasts: None }),
            facts,
            ..ThingCard::default()
        },
    })
}

/// The marker at `p` in the marker column; several where their boxes lie over each other.
fn markers_thing(ui: &Ui, theme: &Theme, p: Pos2, drawn: Drawn<'_>) -> Option<Thing> {
    let Drawn { origin, a, axis, view, markers, .. } = drawn;
    let area = rect(origin, a.markers);
    let at_p = |m: &&Marker<'_>| {
        window::marker_box(ui.painter(), theme, (area, a), (axis, view.clock()), m).is_some_and(|b| {
            let named = a.marker_names || a.orientation == Orientation::Horizontal;
            let name = if named {
                ui.painter().layout_no_wrap(m.name.to_owned(), theme.label_font(), theme.colors.ink).size().x + window::MARKER_NAME_GAP_PX
            } else {
                0.0
            };
            b.with_max_x(b.right() + name).contains(p)
        })
    };
    let hit: Vec<&Marker<'_>> = markers.iter().filter(at_p).collect();
    let on = card_clock(drawn);
    let card = match hit.as_slice() {
        [] => return None,
        [m] => {
            let before = markers.iter().filter(|o| o.tick < m.tick).max_by_key(|o| o.tick);
            let from = before.map(name);
            let last = before
                .zip(from.as_deref())
                .map(|(b, from)| eventfull_view::no_data::Near { name: from, at: b.tick });
            let [after, _] = on.neighbours(m.tick, (last, None));
            let [cursor, _] = on.distances(m.tick, view.cursor_moment(), None);
            ThingCard {
                title: name(m),
                key: Some((m.number.to_string(), Tone::Plain)),
                time: Some(instant(&on, m.tick)),
                away: after.iter().chain(&cursor).map(Away::of).collect(),
                ..ThingCard::default()
            }
        }
        many => {
            let line = |m: &&Marker<'_>| Line {
                lead: Lead::None,
                name: name(m),
                value: instant(&on, m.tick).when,
                ink: theme.colors.ink2,
            };
            let mut lines: Vec<Line> = many.iter().take(MARKERS_MAX).map(line).collect();
            if many.len() > MARKERS_MAX {
                lines.push(Line {
                    lead: Lead::None,
                    name: format!("{} more", many.len() - MARKERS_MAX),
                    value: String::new(),
                    ink: theme.colors.ink3,
                });
            }
            ThingCard {
                title: format!("{} markers", many.len()),
                lines,
                ..ThingCard::default()
            }
        }
    };
    let first = hit.first().map(|m| m.number);
    Some(Thing {
        id: Id::unique(("eventfull-thing-marker", first, hit.len())),
        near: Near::Lane(area_of(area)),
        card,
    })
}

/// `m`'s name; its number where it has none.
fn name(m: &Marker<'_>) -> String {
    if m.name.is_empty() {
        format!("Marker {}", m.number)
    } else {
        m.name.to_owned()
    }
}

/// The clock the cards write their times on, to the digits the zoom tells apart.
fn card_clock(drawn: Drawn<'_>) -> CardClock<'_> {
    CardClock {
        clock: drawn.view.clock(),
        point: Some(FloatSecs::of(drawn.axis.s_per_px())),
    }
}

/// The instant `at` as a card's time.
fn instant(on: &CardClock<'_>, at: Tick) -> WhenText {
    WhenText { when: on.item(TickSpan::instant(at)).when, lasts: None }
}
