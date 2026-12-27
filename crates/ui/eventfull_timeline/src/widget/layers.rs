//! An overlay lane's bodies (TRK-18): where its host and each layer draw in the lane, and the chips of its head.
//!
//! A lane with a series among its tracks draws every track over the whole lane: series as channels of one lane, on the
//! range of their value type (a second type gets a scale of its own at the lane's far edge), event tracks as bands. A
//! lane of event tracks alone gives each a row, never interleaving their glyphs.

use std::collections::BTreeMap;

use egui::{Align2, Painter, Pos2, Rect, Stroke};
use eventfull_store::LaneTrack;
use eventfull_store::{TrackShape, Tracks};
use eventfull_view::Orientation;
use eventfull_view::absence::Absence;
use eventfull_view::colour::LaneHue;
use eventfull_view::events::EventLane;
use eventfull_view::holes::hole_at;
use eventfull_view::series::SeriesLane;
use eventfull_view::unrecorded::UnrecordedMark;

use crate::lane::layout::LaneBody;
use crate::scale_texts::texts_with_room;
use crate::surface::Layer;
use crate::theme::Theme;

/// One track of a lane: its host or a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Part {
    /// The track.
    pub track: LaneTrack,
    /// Whether it is drawn: a layer pinned to a run other than its track's current one is not read yet.
    pub drawn: bool,
    /// Its row across the lane, in points from the lane's start.
    pub across: (f32, f32),
    /// How it draws among the others.
    pub layer: Layer,
    /// The value range it draws on: 0 the first series' value type, 1 the other; none for event tracks and a lane alone.
    pub scale: Option<u8>,
}

impl Part {
    /// Its row of `body`, a lane's body drawn with time along `o`.
    pub(crate) fn rect(&self, body: Rect, o: Orientation) -> Rect {
        let (a0, a1) = self.across;
        match o {
            Orientation::Horizontal => {
                Rect::from_min_max(Pos2::new(body.left(), body.top() + a0), Pos2::new(body.right(), body.top() + a1))
            }
            Orientation::Vertical => {
                Rect::from_min_max(Pos2::new(body.left() + a0, body.top()), Pos2::new(body.left() + a1, body.bottom()))
            }
        }
    }
}

/// A layer of an overlay lane: its track, and whether it is drawn.
pub(crate) type Drawn = (LaneTrack, bool);

/// Each track's lane colour (TL-161): the layout's choice, else its producer's hint, else its name's hue.
pub(crate) type Colours = BTreeMap<LaneTrack, LaneHue>;

/// Fills `out` with the parts of `host`'s lane, drawn from `from` to `to` points across, drawing `layers` over it,
/// each in its colour of `colours`; a lane without layers is its host alone, as a lane is. Tracks the catalogue does
/// not list are left out. What lies before `from` is the lane's icon row, in a lane drawn as icons and data (TL-186).
pub(crate) fn plan((tracks, colours): (&Tracks, &Colours), host: LaneTrack, layers: &[Drawn], (from, to): (f32, f32), out: &mut Vec<Part>) {
    plan_rows((tracks, colours), host, layers, to - from, out);
    for p in out.iter_mut() {
        p.across = (p.across.0 + from, p.across.1 + from);
    }
}

/// Fills `out` as [plan] does, the parts `thick` points across from the lane's start.
fn plan_rows((tracks, colours): (&Tracks, &Colours), host: LaneTrack, layers: &[Drawn], thick: f32, out: &mut Vec<Part>) {
    out.clear();
    let members = || {
        core::iter::once((host, true))
            .chain(layers.iter().copied())
            .filter(|(t, _)| tracks.get(*t).is_some())
    };
    let series = |t: LaneTrack| match tracks.get(t).map(|f| &f.kind) {
        Some(TrackShape::Series { channels }) => Some(*channels),
        _ => None,
    };
    let n = members().filter(|(_, drawn)| *drawn).count();
    if n <= 1 {
        out.push(Part {
            track: host,
            drawn: true,
            across: (0.0, thick),
            layer: Layer { colour: colours.get(&host).copied(), ..Layer::default() },
            scale: None,
        });
        out.extend(layers.iter().map(|&(track, _)| Part {
            track,
            drawn: false,
            across: (0.0, thick),
            layer: Layer::default(),
            scale: None,
        }));
        return;
    }
    let any_series = members().any(|(t, drawn)| drawn && series(t).is_some());
    let first_values = members()
        .find(|(t, drawn)| *drawn && series(*t).is_some())
        .and_then(|(t, _)| tracks.get(t)?.values.as_ref());
    let row = if any_series { thick } else { thick / n as f32 };
    let (mut index, mut colour, mut lines) = (0_u8, 0_u8, 0_u8);
    for (track, drawn) in members() {
        let channels = series(track);
        let across = if any_series || !drawn {
            (0.0, thick)
        } else {
            (f32::from(index) * row, f32::from(index + 1) * row)
        };
        let layer = Layer {
            index,
            count: u8::try_from(n).unwrap_or(u8::MAX),
            colour_from: colour,
            lines_from: lines,
            bands: any_series && channels.is_none(),
            colour: colours.get(&track).copied(),
            heat_map: None,
        };
        let scale = channels.map(|_| u8::from(tracks.get(track).and_then(|f| f.values.as_ref()) != first_values));
        out.push(Part { track, drawn, across, layer, scale });
        if drawn {
            let c = channels.map_or(1, |c| u8::try_from(c).unwrap_or(u8::MAX));
            index = index.saturating_add(1);
            colour = colour.saturating_add(c);
            lines = lines.saturating_add(channels.map_or(0, |_| c));
        }
    }
}

/// The value of `body` at the cursor `along` the axis, for its chip: a series' first `channels`, an event track's items
/// under the cursor, or the kind of the hole there; empty without a cursor or a body, between two items, and with no
/// item there in one of the lane's `bands`, which says so itself. Only an events track that holds no item at all says
/// "no events" ([Absence::NoEvents]), with a cursor and without.
pub(crate) fn readout(body: Option<&LaneBody>, (along, bands): (Option<f64>, &[UnrecordedMark]), channels: usize, out: &mut String) {
    use core::fmt::Write as _;
    out.clear();
    match body {
        Some(LaneBody::Series(lane)) => series_readout(lane, channels, out),
        Some(LaneBody::Events(lane)) => {
            let Some(x) = along else {
                if lane.empty {
                    out.push_str(Absence::NoEvents.word());
                }
                return;
            };
            // a band ends on the first tick recorded, which may hold an item
            let banded = || bands.iter().any(|b| b.along.0 <= x && x <= b.along.1);
            match items_at(lane, x) {
                0 if banded() => {}
                0 => {
                    let none = lane.empty.then_some(Absence::NoEvents);
                    let why = hole_at(&lane.holes, x, 0.0).map(|h| Absence::Hole(h.kind())).or(none);
                    out.push_str(why.map_or("", |w| w.word()));
                }
                1 => out.push_str("1 item"),
                // a String takes every write
                n => write!(out, "{n} items").ok().unwrap_or_default(),
            }
        }
        _ => {}
    }
}

/// The cursor's values of `lane`'s first `channels` channels, one after the other.
fn series_readout(lane: &SeriesLane, channels: usize, out: &mut String) {
    let Some(c) = &lane.cursor else { return };
    for k in 0..channels {
        let Some(t) = lane.texts.nth(c.texts, k) else { break };
        if k > 0 {
            out.push(' ');
        }
        out.push_str(t);
    }
}

/// Channels a series' chip shows the cursor's value of.
pub(crate) const READOUT_CHANNELS_MAX: usize = 2;

/// Items of `lane`'s marks at `along`.
fn items_at(lane: &EventLane, along: f64) -> u64 {
    lane.marks
        .get(..lane.errors_from.min(lane.marks.len()))
        .unwrap_or_default()
        .iter()
        .filter(|m| m.along0 <= along && along <= m.along1.max(m.along0 + 1.0))
        .map(|m| m.count)
        .sum()
}

/// Opacity of the backing under a far scale's texts, over the traces.
const FAR_BACKING_ALPHA: f32 = 0.7;

/// Paints the value ticks of `drawn`, a layer on a range of its own, inside `body` at its far edge in `colour`: the
/// right edge with time across, the bottom with time down.
pub(crate) fn paint_far_axis(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, (drawn, colour): (&SeriesLane, egui::Color32)) {
    let stroke = Stroke::new(theme.sizes.hairline_px, colour);
    for l in &drawn.lanes {
        let place = |a: f32| {
            let (p, q, at, align) = match o {
                Orientation::Horizontal => {
                    let y = (body.top() + a).round() + 0.5;
                    let x = body.right();
                    (Pos2::new(x - 3.0, y), Pos2::new(x, y), Pos2::new(x - 5.0, y), Align2::RIGHT_CENTER)
                }
                Orientation::Vertical => {
                    let x = (body.left() + a).round() + 0.5;
                    let y = body.bottom();
                    (Pos2::new(x, y - 3.0), Pos2::new(x, y), Pos2::new(x, y - 5.0), Align2::CENTER_BOTTOM)
                }
            };
            ([p, q], at, align)
        };
        let room = texts_with_room(painter, theme, (drawn, l), |a| {
            let (_, at, align) = place(a);
            (at, align)
        });
        for (t, shows) in drawn.ticks_of(l).iter().zip(room) {
            let (tick, at, align) = place(t.across as f32);
            painter.line_segment(tick, stroke);
            if shows {
                let g = painter.layout_no_wrap(drawn.text(t.text).to_owned(), theme.tick_font(), colour);
                let r = align.anchor_size(at, g.size());
                painter.rect_filled(r.expand(1.0), theme.sizes.corner_px, theme.colors.bg.gamma_multiply(FAR_BACKING_ALPHA));
                painter.galley(r.min, g, colour);
            }
        }
    }
}
