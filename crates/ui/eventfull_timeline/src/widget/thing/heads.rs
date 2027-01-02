//! The things of the lanes' heads and the groups (TL-55): a lane's light, its name, its facts, a chip, its scale, a text
//! drawn cut, a group's head and a folded group's strips.

use egui::{Id, Pos2, Rect, Ui};
use eventfull_store::LaneTrack;
use eventfull_view::Orientation;
use eventfull_view::arrange::SlotKind;
use eventfull_view::card::Tone;
use eventfull_view::card_place::Near;
use eventfull_view::inspect::words::origin_line;

use super::card::{Fact, Lead, Line, ThingCard};
use super::{Drawn, Thing};
use crate::card::value::area_of;
use crate::head::{HeadIcon, HeadState};
use crate::lane::layout::LaneBody;
use crate::lane_view::COMMENTS_VIEW;
use crate::theme::Theme;
use crate::widget::applies::NO_ICON_WHY;
use crate::widget::banks::{ROWS_MAX, SCOPE_SIGNALS_MAX, SIGNALS_MAX, ScopeFacts};
use crate::widget::expected::NO_DATA;
use crate::widget::head::NO_ICON;
use crate::widget::head_facts::HeadFacts;
use crate::widget::heads::{HeadPlace, HeadRow, LaneNote, VIEW_KIND};
use crate::widget::lane_id::LaneId;
use crate::widget::overview::StripCell;
use crate::widget::{Timeline, layers};
use crate::window;

/// The lanes a group's card lists at most.
const GROUP_LANES_MAX: usize = 6;

impl Timeline {
    /// The part of a head, or the group, at `p`; none over a part with a tooltip of its own.
    pub(super) fn head_thing(&self, ui: &Ui, theme: &Theme, (p, drawn): (Pos2, Drawn<'_>)) -> Option<Thing> {
        let Drawn { origin, a, window: w, layout, .. } = drawn;
        if let Some(thing) = self.light_thing(theme, p) {
            return Some(thing);
        }
        // the full head open beside a strip lies over the lanes and takes the pointer there (TL-314)
        let covered = w.raised.as_ref().is_some_and(|r| r.response.rect.contains(p));
        let found = if covered {
            a.raised_slot().filter(|(i, s)| HeadPlace::of(origin, a, (*i, *s)).shown.contains(p))
        } else if a.is_strip() {
            None
        } else {
            a.visible_slots().find(|(i, s)| HeadPlace::of(origin, a, (*i, *s)).shown.contains(p))
        };
        if let Some((i, slot)) = found
            && let Some(lane) = LaneId::of(slot)
        {
            let place = HeadPlace::of(origin, a, (i, slot));
            let across = f64::from(match a.orientation {
                Orientation::Horizontal => p.y - place.head.top(),
                Orientation::Vertical => p.x - place.head.left(),
            });
            let (part, card) = match &lane {
                LaneId::Track(t) => self.track_part(theme, (p, across, &place), *t)?,
                LaneId::View(_) if self.on_button(p) => return None,
                LaneId::View(id) => ("view", self.view_card(theme, id)?),
            };
            let folded = matches!(part, "name" | "view") && lane.folded(layout);
            let foot = folded.then(|| ("click", "on the arrow opens the lane".to_owned()));
            // a head has several chips and several cut texts
            let which = (&card.title, card.text.first().filter(|_| part == "cut"));
            return Some(Thing {
                id: lane.key("eventfull-thing").with((part, which)),
                near: Near::Head(area_of(place.head)),
                card: ThingCard { foot: card.foot.or(foot), ..card },
            });
        }
        if covered {
            return None;
        }
        self.group_thing(ui, theme, (p, drawn))
            .or_else(|| self.strip_thing(theme, (p, drawn)))
            .or_else(|| self.scope_thing((p, drawn)))
    }

    /// Whether a button of a head lies at `p`: each has a tooltip of its own.
    fn on_button(&self, p: Pos2) -> bool {
        let mut rects = self.gears.iter().chain(&self.info_buttons).map(|(_, r)| r);
        rects.any(|r| r.contains(p)) || self.lane_folds.over(p) || self.folds.iter().any(|(_, r)| r.contains(p))
    }

    /// The part of `t`'s head at `p`, `across` points across it, and its card: the part's word tells the card from the
    /// other parts' cards.
    fn track_part(&self, theme: &Theme, (p, across, place): (Pos2, f64, &HeadPlace), t: LaneTrack) -> Option<(&'static str, ThingCard)> {
        // a strip's cell and the full head beside it each have a row
        let row = self.head_rows.iter().find(|r| r.track == t && place.shown.intersects(r.name));
        let at = |r: &Rect| r.contains(p);
        if self.on_button(p) || row.is_some_and(|r| r.extras.iter().chain(&r.own).any(at)) {
            return None;
        }
        if let Some(chip) = self.chips.iter().find(|c| c.host == t && at(&c.rect)) {
            let card = ThingCard {
                lead: Lead::Swatch(chip.colour),
                title: self.lane_name(&LaneId::Track(chip.track)),
                facts: value_fact(&chip.value),
                foot: (self.active_layer(t) != chip.track).then(|| ("click", "the lane's pointer reads it".to_owned())),
                ..ThingCard::default()
            };
            return Some(("chip", card));
        }
        if row.and_then(|r| r.keep.as_ref()).is_some_and(at)
            && let Some(card) = self.sign_card(theme, t)
        {
            return Some(("keep", card));
        }
        if let Some(row) = row {
            let host = self.head_facts.get(&t).filter(|f| !f.is_empty());
            if (row.no_icon || host.is_some()) && row.facts.as_ref().is_some_and(at) {
                return Some(("facts", facts_card(host, row.no_icon)));
            }
            if let Some(cut) = row.cuts.iter().find(|c| c.shown != c.full && at(&c.rect)) {
                return Some(("cut", ThingCard::whole(cut.full.as_str())));
            }
            if row.scale.as_ref().is_some_and(at)
                && let Some(card) = self.scale_card(t, across)
            {
                return Some(("scale", card));
            }
        }
        Some(("name", self.name_card(theme, t, row)))
    }

    /// What `t` is: its name, its kind or the host's line for it, where its items come from and the host's note
    /// (TL-134, TL-143); the host's facts where the head has no line for them (TL-319).
    fn name_card(&self, theme: &Theme, t: LaneTrack, row: Option<&HeadRow>) -> ThingCard {
        let facts = self.shown.tracks.get(t);
        let unsaid = self.head_facts.get(&t).filter(|f| !f.is_empty() && row.is_some_and(|r| r.facts.is_none()));
        let note = facts.zip(self.notes.as_ref()).and_then(|(f, notes)| notes(f));
        let kind = match (unsaid, note.as_ref().and_then(|n| n.line.as_deref())) {
            (Some(host), _) => Some(host.text.as_str()),
            (None, Some(line)) => Some(line),
            (None, None) => self.shown.words.get(&t).map(|w| w.kind.as_str()),
        };
        let kind = kind.or_else(|| facts.is_none().then_some(NO_DATA));
        // a head too narrow for the sign of its keep rule says it here
        let unsigned = self.keeps.sign(t).filter(|_| row.is_none_or(|r| r.keep.is_none()));
        let ink = self.colours.get(&t).map_or(theme.colors.ink3, |h| theme.colors.lane(h.colour));
        ThingCard {
            lead: row.map_or(Lead::None, |r| Lead::Icon(r.kind, ink)),
            title: self.lane_name(&LaneId::Track(t)),
            text: [
                kind.map(str::to_owned),
                facts.and_then(origin_line),
                note.as_ref().map(|n| LaneNote::summary(n).to_owned()),
                unsigned.map(|sign| format!("keep rule: {}", sign.text)),
                unsigned.and_then(|sign| sign.warning.clone()),
            ]
            .into_iter()
            .flatten()
            .collect(),
            facts: unsaid.map(rows).unwrap_or_default(),
            ..ThingCard::default()
        }
    }

    /// What view lane `id` is; its own words follow (TL-214). None before it is measured.
    fn view_card(&self, theme: &Theme, id: &str) -> Option<ThingCard> {
        let m = self.views.measured(id)?;
        let icon = if id == COMMENTS_VIEW { HeadIcon::Comments } else { HeadIcon::View };
        Some(ThingCard {
            lead: Lead::Icon(icon, theme.colors.ink3),
            title: m.name.clone(),
            text: vec![VIEW_KIND.to_owned()],
            view: Some(id.to_owned()),
            ..ThingCard::default()
        })
    }

    /// The ends of the scale of `t`'s lane, none for a lane that draws no values. Of several rows it is the one `across`
    /// points across, named.
    fn scale_card(&self, t: LaneTrack, across: f64) -> Option<ThingCard> {
        let (title, lo, hi) = match self.shown.lanes.get(&t)? {
            LaneBody::Series(lane) => {
                let across = across - f64::from(self.lane_ask(t)?.at_px);
                let (lo, hi) = lane.scale_ends(across)?;
                let title = lane.row_name(across).map_or_else(|| "Scale".to_owned(), |row| format!("Scale of {row}"));
                (title, lo.to_owned(), hi.to_owned())
            }
            LaneBody::Heatmap(lane) => {
                let (lo, hi) = lane.range_texts();
                ("Scale".to_owned(), lo, hi)
            }
            _ => return None,
        };
        Some(ThingCard {
            title,
            facts: vec![Fact::new("from", lo), Fact::new("to", hi)],
            ..ThingCard::default()
        })
    }

    /// The light at `p`: the state it stands for, why, and what a click does about it (TL-243, TL-338).
    fn light_thing(&self, theme: &Theme, p: Pos2) -> Option<Thing> {
        let light = self.lights.at(p)?;
        let mut card = light.card();
        if light.group {
            card.lines.push(Line {
                lead: Lead::None,
                name: self.lane_name(&LaneId::Track(light.track)),
                value: String::new(),
                ink: theme.colors.ink3,
            });
        } else if light.stale()
            && let Some(again) = self.actions.as_ref().and_then(|f| f(light.track).into_iter().find(|a| a.recompute))
        {
            match again.off {
                None => card.foot = Some(("click", again.label)),
                Some(why) => card.text.push(why),
            }
        }
        Some(Thing {
            id: Id::unique(("eventfull-thing-light", light.track, light.group)),
            near: Near::Head(area_of(light.rect)),
            card,
        })
    }

    /// The head of the group at `p`: its lanes, each with its state while it is folded (TL-313).
    fn group_thing(&self, ui: &Ui, theme: &Theme, (p, drawn): (Pos2, Drawn<'_>)) -> Option<Thing> {
        let Drawn { origin, a, .. } = drawn;
        let (g, shown) = a
            .groups
            .iter()
            .map(|g| (g, window::group_shown(origin, a, g).0))
            .find(|(_, shown)| shown.is_positive() && shown.contains(p) && ui.clip_rect().contains(p))?;
        let slots = a.slots.get(g.slots.clone()).unwrap_or_default();
        let count: usize = if g.collapsed {
            slots.first().map_or(0, |s| s.tracks().len())
        } else {
            let lanes = |s: &eventfull_view::arrange::Slot| match &s.kind {
                SlotKind::Group { collapsed: true, members, .. } => members.len(),
                _ => usize::from(LaneId::of(s).is_some()),
            };
            slots.iter().map(lanes).sum()
        };
        let all = self.lights.folded(&g.key).filter(|_| g.collapsed).unwrap_or_default();
        let mut lines: Vec<Line> = all
            .iter()
            .take(GROUP_LANES_MAX)
            .map(|&(t, state)| Line {
                lead: state.map_or(Lead::None, Lead::Light),
                name: self.lane_name(&LaneId::Track(t)),
                value: state.and_then(HeadState::short).unwrap_or_default(),
                ink: state.map_or(theme.colors.ink3, |s| s.ink(theme)),
            })
            .collect();
        if all.len() > GROUP_LANES_MAX {
            lines.push(more(theme, format!("{} more", all.len() - GROUP_LANES_MAX)));
        }
        let scope = self.banks.facts(&g.key).filter(|_| g.collapsed);
        let count = scope.map_or(count, |s| count + s.signals);
        let mut text = scope.map(scope_text).unwrap_or_default();
        text.extend(left_text(self.banks.left_out(&g.key)));
        let (icon, does) = if g.collapsed {
            (HeadIcon::Unfold, "opens the group")
        } else {
            (HeadIcon::Fold, "folds the group")
        };
        Some(Thing {
            id: Id::unique(("eventfull-thing-group", &g.key)),
            near: Near::Head(area_of(shown)),
            card: ThingCard {
                lead: Lead::Icon(icon, theme.colors.ink3),
                title: g.label.clone(),
                text,
                key: Some((lanes_text(count), Tone::Plain)),
                lines,
                foot: Some(("click", does.to_owned())),
                ..ThingCard::default()
            },
        })
    }

    /// The strip of a folded group at `p`: its lanes, each with its value at the cursor.
    fn strip_thing(&self, theme: &Theme, (p, drawn): (Pos2, Drawn<'_>)) -> Option<Thing> {
        let Drawn { origin, a, axis, view, .. } = drawn;
        let strip = self.overviews.cells(origin, a).into_iter().find(|c| c.rect.contains(p))?;
        let StripCell { key, label, members, place, tracks, more: left, rect } = strip;
        let clock = view.clock();
        let cursor = view.cursor_moment().and_then(|m| axis.along_at(axis.offset_of_moment(clock, m)?));
        let mut lines: Vec<Line> = tracks
            .iter()
            .take(GROUP_LANES_MAX)
            .map(|t| Line {
                lead: self.colours.get(t).map_or(Lead::None, |h| Lead::Swatch(theme.colors.lane(h.colour))),
                name: self.lane_name(&LaneId::Track(*t)),
                value: self.value_at(*t, cursor),
                ink: theme.colors.ink,
            })
            .collect();
        let left = left + tracks.len().saturating_sub(GROUP_LANES_MAX);
        if left > 0 {
            lines.push(more(theme, format!("{left} more")));
        }
        let first = tracks.first().map(|t| self.lane_name(&LaneId::Track(*t))).unwrap_or_default();
        Some(Thing {
            id: Id::unique(("eventfull-thing-strip", key, place)),
            near: Near::Lane(area_of(rect)),
            card: ThingCard {
                title: label.to_owned(),
                key: Some((lanes_text(members), Tone::Plain)),
                lines,
                foot: Some(("click", format!("opens the group and selects {first}"))),
                ..ThingCard::default()
            },
        })
    }

    /// The row of a folded scope of signals at `p` (TL-394): how many it has and what the row tells of them.
    fn scope_thing(&self, (p, drawn): (Pos2, Drawn<'_>)) -> Option<Thing> {
        let Drawn { origin, a, .. } = drawn;
        a.visible_slots().find_map(|(_, slot)| {
            let SlotKind::Group { key, label, collapsed: true, .. } = &slot.kind else {
                return None;
            };
            let row = window::rect(origin, slot.body).intersect(window::rect(origin, a.clip_of(slot)));
            let facts = self.banks.facts(key).filter(|_| row.contains(p))?;
            let mut text = vec!["A block where a signal changes, marked below where one is unknown or has a gap.".to_owned()];
            text.extend(scope_text(facts));
            Some(Thing {
                id: Id::unique(("eventfull-thing-scope", key)),
                near: Near::Lane(area_of(row)),
                card: ThingCard {
                    title: label.clone(),
                    key: Some((lanes_text(facts.signals), Tone::Plain)),
                    text,
                    foot: Some(("click", "opens the group".to_owned())),
                    ..ThingCard::default()
                },
            })
        })
    }

    /// What `t`'s lane reads at the cursor, `along` the axis, as its head would say it.
    fn value_at(&self, t: LaneTrack, along: Option<f64>) -> String {
        let marks = self.shown.unrecorded.get(&t).map_or(&[][..], Vec::as_slice);
        let bands: Vec<_> = eventfull_view::unrecorded::up_to(marks, self.marks_to()).collect();
        let mut out = String::new();
        layers::readout(self.shown.lanes.get(&t), (along, &bands), 1, &mut out);
        out
    }
}

/// The last line of a list that leaves some out.
fn more(theme: &Theme, name: String) -> Line {
    Line {
        lead: Lead::None,
        name,
        value: String::new(),
        ink: theme.colors.ink3,
    }
}

/// What limits the row of a folded scope, in words.
fn scope_text(facts: ScopeFacts) -> Vec<String> {
    let mut out = Vec::new();
    if facts.is_overfull {
        out.push(format!("Folded for room: at most {ROWS_MAX} signals are open at once. Opening it folds others."));
    }
    if facts.left > 0 {
        out.push(format!("Its row tells of the first {SCOPE_SIGNALS_MAX} signals, not of the other {}.", facts.left));
    }
    if facts.failed > 0 {
        out.push(format!("{} of its signals do not read.", facts.failed));
    }
    out
}

/// That a bank has `left` signals without a lane, in words.
fn left_text(left: usize) -> Option<String> {
    (left > 0).then(|| format!("{left} more signals of the bank have no lane: it has over {SIGNALS_MAX}."))
}

/// `n` lanes in words.
fn lanes_text(n: usize) -> String {
    if n == 1 { "1 lane".to_owned() } else { format!("{n} lanes") }
}

/// A chip's value at the cursor as a fact; none where it has none.
fn value_fact(value: &str) -> Vec<Fact> {
    if value.is_empty() {
        Vec::new()
    } else {
        vec![Fact::new("at the cursor", value)]
    }
}

/// The host's facts as the card's.
fn rows(facts: &HeadFacts) -> Vec<Fact> {
    let fact = |f: &crate::widget::HeadFact| Fact {
        name: f.name.clone(),
        value: f.value.clone(),
        unit: f.unit.clone(),
    };
    facts.rows.iter().map(fact).collect()
}

/// The card of a head's facts line: the host's facts, and why no icon fits where the line says so.
fn facts_card(host: Option<&HeadFacts>, no_icon: bool) -> ThingCard {
    let title = host.map_or_else(|| NO_ICON.to_owned(), |f| if f.title.is_empty() { f.text.clone() } else { f.title.clone() });
    let mut text = Vec::new();
    text.extend(no_icon.then(|| NO_ICON_WHY.to_owned()));
    text.extend(host.map(|f| f.note.clone()));
    ThingCard {
        title,
        text,
        facts: host.map(rows).unwrap_or_default(),
        ..ThingCard::default()
    }
}
