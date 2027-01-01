//! The things of a keep rule (TL-395): the bar of a kept stretch, the edge of the rule's window, and the sign on a head.

use egui::Id;
use eventfull_store::LaneTrack;
use eventfull_time::{FloatSecs, TickSpan};
use eventfull_view::card::{CardClock, Tone};
use eventfull_view::card_place::Near;
use eventfull_view::keep::{KeptCard, KeptUnder};

use super::card::{Fact, Lead, Line, ThingCard};
use super::{Drawn, Thing};
use crate::card::value::area_of;
use crate::head::HeadIcon;
use crate::theme::Theme;
use crate::widget::Timeline;
use crate::widget::keep::KeepUnder;
use crate::window::rect;

impl Timeline {
    /// The bar of a kept stretch or the edge of a rule's window under the pointer.
    pub(super) fn keep_thing(&self, theme: &Theme, drawn: Drawn<'_>) -> Option<Thing> {
        let Drawn { origin, a, axis, window: w, view, .. } = drawn;
        let hit = w.hover.as_ref()?;
        let (lane, id, card, span) = match self.keep_under(a, axis, hit)? {
            KeepUnder::Kept(lane, kept) => {
                let id = Id::unique(("eventfull-thing-kept", lane, kept.of));
                (lane, id, self.kept_card(theme, kept)?, kept.span)
            }
            KeepUnder::Edge(lane, tick) => {
                let card = ThingCard {
                    title: "Edge of the window".to_owned(),
                    text: vec!["Older data goes next, unless a stretch keeps it or a judge has still to look at it.".to_owned()],
                    ..ThingCard::default()
                };
                (lane, Id::unique(("eventfull-thing-keep-edge", lane)), card, TickSpan::instant(tick))
            }
        };
        let own = self.shown.own_clock(&self.request, lane);
        let on = CardClock {
            clock: own.map_or(view.clock(), |own| &own.clock),
            point: Some(FloatSecs::of(axis.s_per_px())),
        };
        let slot = a.slots.iter().find(|s| s.track() == Some(lane))?;
        Some(Thing {
            id,
            near: Near::Lane(area_of(rect(origin, a.body_now(slot)))),
            card: ThingCard { time: Some(on.stretch(span)), ..card },
        })
    }

    /// Who asked for the stretch `kept`, for which item and why.
    fn kept_card(&self, theme: &Theme, kept: KeptUnder) -> Option<ThingCard> {
        let now = self.store.kept_stretch(kept.of)?;
        let named = self.editing.as_ref().and_then(|e| e.names.get(&now.actor).cloned());
        let person = named.or_else(|| self.store.actor_name(now.actor));
        let of = now.item.and_then(|i| self.shown.tracks.parts(i.track).next()).map(|f| f.display.as_str());
        let KeptCard { title, item, why, others } = KeptCard::new(&now, (person.as_deref(), of), kept.others);
        let goes_to = if item.is_some() { "goes to the item" } else { "goes to its start" };
        Some(ThingCard {
            lead: Lead::Icon(HeadIcon::Keep, theme.colors.ink2),
            title,
            text: why.into_iter().chain(others).collect(),
            facts: item.map(|item| Fact::new("for", item)).into_iter().collect(),
            foot: Some(("click", goes_to.to_owned())),
            ..ThingCard::default()
        })
    }

    /// The keep rule of `lane`: what is wrong first, then its settings, what it holds and how far its judges are.
    pub(super) fn sign_card(&self, theme: &Theme, lane: LaneTrack) -> Option<ThingCard> {
        let (sign, live) = (self.keeps.sign(lane)?, self.keeps.live(lane)?);
        let ink = if sign.warning.is_some() {
            theme.colors.warn
        } else {
            theme.colors.ink3
        };
        let rows = live.settings().into_iter().chain(live.numbers());
        let judges = live.judges().into_iter().map(|(name, value)| Line {
            lead: Lead::None,
            name: format!("judge {name}"),
            value,
            ink: theme.colors.ink3,
        });
        Some(ThingCard {
            lead: Lead::Icon(HeadIcon::Keep, ink),
            // the numbers change while it is up: they are no part of what the card is about
            title: "Keep rule".to_owned(),
            key: sign.warning.is_some().then(|| ("needs a look".to_owned(), Tone::Warn)),
            text: [sign.warning.clone(), Some(sign.text.clone()), live.no_judges()].into_iter().flatten().collect(),
            facts: rows.map(|(name, value)| Fact::new(name, value)).collect(),
            lines: judges.collect(),
            foot: Some(("click", "opens its menu".to_owned())),
            ..ThingCard::default()
        })
    }
}
