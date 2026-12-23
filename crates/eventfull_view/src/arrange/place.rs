//! The fixed parts of a window per orientation, and its slots across.

use crate::axis::Orientation;
use crate::lanes::Entry;

use super::{Area, Arrangement, GROW_MAX, GroupHead, HeadStep, Input, OverviewPlace, Scroll, Slot, SlotKind, TINY_UNDER_PX, WIDE_FROM_PX};

/// The parts that do not scroll.
pub(super) struct Fixed {
    pub readout: Area,
    pub brand: Area,
    pub overview_head: Area,
    pub overview: Area,
    pub overview_down: bool,
    pub ruler_head: Area,
    pub ruler: Area,
    pub markers_head: Area,
    pub markers: Area,
    pub pinned_head: Area,
    pub pinned: Area,
    pub heads: Area,
    pub body: Area,
}

/// A slot before it is placed on screen: what it holds, across in content points.
struct Pending {
    kind: SlotKind,
    lane_group: usize,
    depth: u8,
    /// The room it takes across: its size, or the share of it that shows while it slides in or out (TL-269).
    across0: f32,
    across1: f32,
    /// Its whole size across.
    size: f32,
    /// The share of its size that shows, 1 for a row that does not move.
    share: f32,
    /// Its whole size's start across, while it slides: before the room it takes.
    whole0: Option<f32>,
    /// A folded group's column takes both tiers of the head band.
    whole_head: bool,
    /// A lane of default size, which grows into spare room.
    grows: bool,
    /// A track's lane: its default size, which it counts at while the room is shared.
    default_across: Option<f32>,
}

impl Pending {
    /// Its whole size's ends across, scrolled by `offset`: what shows of a row that slides, and what is hidden.
    fn whole(&self, offset: f32) -> (f32, f32) {
        match self.whole0 {
            Some(from) => (from - offset, from + self.size - offset),
            None => (self.across0 - offset, self.across1 - offset),
        }
    }

    /// Where a row that slides shows across, scrolled by `offset`, the lanes starting at `from`.
    fn shown(&self, offset: f32, from: f32) -> Option<(f32, f32)> {
        self.whole0.map(|_| (from + self.across0 - offset, from + self.across1 - offset))
    }
}

/// A group head before it is placed: its slots.
struct PendingGroup {
    head: GroupHead,
    first: usize,
    end: usize,
}

/// The slots across, before scrolling.
pub(super) struct Placed {
    /// The pinned lanes (TRK-20), across from the pinned area's start; [Self::pin_into] moves those that do not fit
    /// to the front of `slots`.
    pinned: Vec<Pending>,
    pinned_content: f32,
    slots: Vec<Pending>,
    groups: Vec<PendingGroup>,
    content: f32,
    /// Some lane needs the taller track tier.
    pub tall_head: bool,
}

/// The cell of an open group's chevron with time down over a strip (TL-314), before its first lane's head.
const CHEVRON_CELL_PX: f32 = 18.0;

/// Time across: overview, marker lane (while a marker exists), ruler and the pinned area (`pinned_px`, TRK-20) stacked on
/// top, the header column left of the lanes, as wide as `step` says (TL-314).
pub(super) fn across_frame(input: &Input, (ruler_px, pinned_px): (f32, f32), step: HeadStep) -> Fixed {
    let s = input.sizes;
    let [w, h] = input.size;
    let by_width = || {
        if w >= WIDE_FROM_PX {
            s.header[0]
        } else if w >= TINY_UNDER_PX {
            s.header[1]
        } else {
            s.header[2]
        }
    };
    let header = match step {
        HeadStep::Names => s.head_names,
        HeadStep::Icons => s.head_icons,
        _ => input.settings.dragged_head(w).unwrap_or_else(by_width),
    };
    let mut y = 0.0;
    let mut band = |thick: f32| {
        let (y0, y1) = (y, y + thick);
        y = y1;
        (Area::new(0.0, y0, header, y1), Area::new(header, y0, w, y1))
    };
    let (brand, overview) = band(s.overview);
    let (markers_head, markers) = band(if input.markers { s.marker_lane } else { 0.0 });
    let (ruler_head, ruler) = band(ruler_px);
    let (pinned_head, pinned) = band(pinned_px.max(0.0));
    let bottom = (h - s.readout).max(y);
    Fixed {
        readout: Area::new(0.0, bottom, w, h),
        brand,
        overview_head: Area::default(),
        overview,
        overview_down: false,
        ruler_head,
        ruler,
        markers_head,
        markers,
        pinned_head,
        pinned,
        heads: Area::new(0.0, y, header, bottom),
        body: Area::new(header, y, w, bottom),
    }
}

/// Time down: the ruler, the marker column (while a marker exists) and the pinned area (`pinned_px`, TRK-20) on the left,
/// the head band over the lanes, the overview strip down the right edge beside the lanes, its head cell beside the band,
/// or across the top; `head_band` is the band's height. Over a strip (TL-314), one row high, the pinned
/// lanes' heads stand beside the brand cell.
pub(super) fn down_frame(input: &Input, (ruler_px, marker_px, pinned_px): (f32, f32, f32), (head_band, step): (f32, HeadStep)) -> Fixed {
    let s = input.sizes;
    let [w, h] = input.size;
    let bottom = (h - s.readout).max(0.0);
    let pinned_x = ruler_px + marker_px;
    let fixed_w = pinned_x + pinned_px.max(0.0);
    let top = match input.settings.overview.known() {
        OverviewPlace::Top => s.overview,
        _ => 0.0,
    };
    let lanes_top = (top + head_band).min(bottom);
    // the brand cell sits at the top left in both orientations: on the overview's row, or over the ruler's and the
    // marker column's heads where the overview runs down the side
    let one_row = step != HeadStep::Full && top == 0.0;
    let brand_w = if one_row { pinned_x } else { fixed_w };
    let brand = Area::new(0.0, 0.0, brand_w, s.overview.min(lanes_top));
    let (overview_head, overview, right, overview_down) = match input.settings.overview.known() {
        OverviewPlace::Top => (Area::default(), Area::new(fixed_w, 0.0, w, s.overview), w, false),
        _ => (
            Area::new(w - s.overview, 0.0, w, lanes_top),
            Area::new(w - s.overview, lanes_top, w, bottom),
            w - s.overview,
            true,
        ),
    };
    let heads_top = brand.y1;
    Fixed {
        readout: Area::new(0.0, bottom, w, h),
        brand,
        overview_head,
        overview,
        overview_down,
        ruler_head: Area::new(0.0, heads_top, ruler_px, lanes_top),
        ruler: Area::new(0.0, lanes_top, ruler_px, bottom),
        markers_head: Area::new(ruler_px, heads_top, pinned_x, lanes_top),
        markers: Area::new(ruler_px, lanes_top, pinned_x, bottom),
        pinned_head: Area::new(pinned_x, if one_row { 0.0 } else { heads_top }, fixed_w, lanes_top),
        pinned: Area::new(pinned_x, lanes_top, fixed_w, bottom),
        heads: Area::new(fixed_w, top, right, lanes_top),
        body: Area::new(fixed_w, lanes_top, right, bottom),
    }
}

/// The slots of every lane group in order, across in content points.
pub(super) fn slots(input: &Input) -> Placed {
    let vertical = input.settings.orientation == Orientation::Vertical;
    let s = input.sizes;
    let mut out = Placed {
        pinned: Vec::new(),
        pinned_content: 0.0,
        slots: Vec::new(),
        groups: Vec::new(),
        content: 0.0,
        tall_head: false,
    };
    let lanes = input.motion.map_or(std::borrow::Cow::Borrowed(input.lanes), |m| m.with_leaving(input.lanes));
    let share = |e: &Entry| input.motion.map_or(1.0, |m| m.share(e));
    for (g, group) in lanes.groups.iter().enumerate() {
        if !group.main {
            out.push(SlotKind::Clock(group.clock), g, 0, (s.clock_comb, 1.0), false);
        }
        // when time runs down, the group tier shows the outermost group over all its columns
        let mut top: Option<usize> = None;
        for e in &group.pinned {
            if let Some((kind, depth, size)) = lane_of(input, e) {
                out.tall_head |= size.tall_head;
                out.pin(kind, g, depth, (size, share(e)));
            }
        }
        for e in &group.entries {
            match e {
                Entry::Track { .. } | Entry::View { .. } => {
                    let Some((kind, depth, size)) = lane_of(input, e) else { continue };
                    out.tall_head |= size.tall_head;
                    if depth == 0 {
                        top = None;
                    }
                    out.push(kind, g, depth, (size.across, share(e)), false);
                    if let Some(p) = out.slots.last_mut() {
                        p.grows = size.grows;
                        p.default_across = Some(size.default_across);
                    }
                }
                Entry::Group { key, label, depth, collapsed, members } => {
                    let kind = SlotKind::Group {
                        key: key.clone(),
                        label: label.clone(),
                        collapsed: *collapsed,
                        members: members.clone(),
                    };
                    let own = !vertical || *collapsed;
                    // a group head: every group across; down, the outermost ones on the tier and folded inner ones
                    // over their column
                    if !vertical || *depth == 0 || *collapsed {
                        let at = out.slots.len();
                        let area = Area::default();
                        out.groups.push(PendingGroup {
                            head: GroupHead {
                                key: key.clone(),
                                label: label.clone(),
                                collapsed: *collapsed,
                                depth: *depth,
                                area,
                                slots: at..at,
                            },
                            first: at,
                            end: at + usize::from(own),
                        });
                        if vertical && *depth == 0 {
                            top = Some(out.groups.len() - 1);
                        }
                    }
                    if own {
                        let across = if vertical { s.group_column } else { s.group_row };
                        out.push(kind, g, *depth, (across, share(e)), vertical && *depth == 0);
                    }
                }
            }
            // a vertical group spans every column up to the next one outside it; across, a group spans its row and
            // the rows of its members
            let end = out.slots.len();
            if let Some(pg) = top.and_then(|t| out.groups.get_mut(t)) {
                pg.end = end;
            }
        }
        if !vertical {
            span_rows(&mut out, g);
        }
    }
    out
}

/// A track's or a view's lane: its slot kind, depth and size; none for a group's header.
fn lane_of(input: &Input, e: &Entry) -> Option<(SlotKind, u8, super::LaneSize)> {
    match e {
        Entry::Track { track, depth, across_px, .. } => Some((SlotKind::Track(*track), *depth, (input.lane)(*track, *across_px))),
        Entry::View { view, depth, across_px } => Some((SlotKind::View(view.clone()), *depth, (input.view)(view, *across_px))),
        Entry::Group { .. } => None,
    }
}

/// When time runs across, a group's head row stands for its members too: its slots run to the next entry no deeper
/// than it.
fn span_rows(out: &mut Placed, lane_group: usize) {
    let n = out.slots.len();
    for pg in out
        .groups
        .iter_mut()
        .filter(|pg| out.slots.get(pg.first).is_some_and(|s| s.lane_group == lane_group))
    {
        let depth = out.slots.get(pg.first).map_or(0, |s| s.depth);
        let past = out.slots.iter().skip(pg.first + 1).position(|s| s.lane_group != lane_group || s.depth <= depth);
        pg.end = past.map_or(n, |p| pg.first + 1 + p);
    }
}

impl Placed {
    /// A pinned lane at the end of the pinned area (TRK-20).
    fn pin(&mut self, kind: SlotKind, lane_group: usize, depth: u8, (size, share): (super::LaneSize, f32)) {
        let across0 = self.pinned_content;
        self.pinned_content += size.across.max(0.0) * share;
        self.pinned.push(Pending {
            kind,
            lane_group,
            depth,
            across0,
            across1: self.pinned_content,
            size: size.across.max(0.0),
            share,
            whole0: None,
            whole_head: false,
            grows: false,
            default_across: Some(size.default_across),
        });
    }

    /// Keeps in the pinned area the pinned lanes that fit in `room` points across, in order, and moves the rest to the
    /// front of the scrolling lanes, so a pin never hides a lane (TRK-20). Returns the pinned area's size across.
    pub(super) fn pin_into(&mut self, room: f32) -> f32 {
        let fit = self.pinned.iter().position(|p| p.across1 > room).unwrap_or(self.pinned.len());
        let moved: Vec<Pending> = self.pinned.split_off(fit);
        self.pinned_content = self.pinned.last().map_or(0.0, |p| p.across1);
        if moved.is_empty() {
            return self.pinned_content;
        }
        let shift = moved.first().map_or(0.0, |p| p.across0);
        let len: f32 = moved.iter().map(|p| p.across1 - p.across0).sum();
        let n = moved.len();
        for p in &mut self.slots {
            p.across0 += len;
            p.across1 += len;
        }
        for g in &mut self.groups {
            g.first += n;
            g.end += n;
        }
        let moved = moved.into_iter().map(|mut p| {
            p.across0 -= shift;
            p.across1 -= shift;
            p
        });
        self.slots.splice(0..0, moved);
        self.content += len;
        self.pinned_content
    }

    fn push(&mut self, kind: SlotKind, lane_group: usize, depth: u8, (size, share): (f32, f32), whole_head: bool) {
        let across0 = self.content;
        self.content += size.max(0.0) * share;
        self.slots.push(Pending {
            kind,
            lane_group,
            depth,
            across0,
            across1: self.content,
            size: size.max(0.0),
            share,
            whole0: None,
            whole_head,
            grows: false,
            default_across: None,
        });
    }

    /// Grows the lanes of default size to share the room `view` leaves across, each at most [GROW_MAX] times its size
    /// and to whole points, so the lanes fill the window without overflowing it. A lane a person sized counts at its
    /// default size, as if it grew too: its own size moves no other lane, and the lanes may overflow or leave room.
    fn grow(&mut self, view: f32) {
        let lanes = || self.slots.iter().filter_map(|p| p.default_across.map(|d| (p, d * p.share)));
        let sized: f32 = lanes().filter(|(p, _)| !p.grows).map(|(p, d)| p.across1 - p.across0 - d).sum();
        let spare = view - (self.content - sized);
        let growing: f32 = lanes().map(|(_, d)| d).sum();
        if spare <= 0.0 || growing <= 0.0 {
            return;
        }
        let factor = ((growing + spare) / growing).min(GROW_MAX);
        let mut at = 0.0;
        for p in &mut self.slots {
            if p.grows {
                p.size = (p.size * factor).floor();
            }
            p.across0 = at;
            at += p.size * p.share;
            p.across1 = at;
        }
        self.content = at;
    }
}

/// Slides the rows of `slots` that show a share of their size: neighbours of one share move as one block at their whole
/// size, out from under the row before them or back under it, and take the room of what shows.
fn slide(slots: &mut [Pending]) {
    let mut from = 0;
    while let Some(first) = slots.get(from) {
        let (share, at, group) = (first.share, first.across0, first.lane_group);
        let n = slots.iter().skip(from).take_while(|p| p.share == share && p.lane_group == group).count();
        let block = slots.get_mut(from..from + n).unwrap_or_default();
        from += n;
        if share >= 1.0 {
            continue;
        }
        let whole: f32 = block.iter().map(|p| p.size).sum();
        let mut whole0 = at - whole * (1.0 - share);
        for p in block {
            p.whole0 = Some(whole0);
            p.across0 = whole0.max(at);
            whole0 += p.size;
            p.across1 = whole0.max(at);
        }
    }
}

/// Places the slots on screen, grown to fill the window and scrolled, and counts those past either edge.
pub(super) fn finish(out: &mut Arrangement, mut placed: Placed, input: &Input) {
    let vertical = out.orientation == Orientation::Vertical;
    let view = if vertical { out.body.width() } else { out.body.height() };
    let line = input.hidden.line.max(0.0);
    placed.grow(view - line);
    slide(&mut placed.pinned);
    slide(&mut placed.slots);
    let lanes_end = placed.content;
    placed.content += line + input.hidden.list.max(0.0);
    let max = (placed.content - view).max(0.0);
    let offset = if input.scroll.is_finite() {
        input.scroll.clamp(0.0, max)
    } else {
        0.0
    };
    out.scroll = Scroll { offset, max, content: placed.content, view };
    let (heads, body) = (out.heads, out.body);
    let strip = out.is_strip();
    let tier = if strip { 0.0 } else { input.sizes.group_tier };
    if line > 0.0 {
        let (from, to) = (lanes_end - offset, placed.content - offset);
        out.hidden = if vertical {
            Area::new(body.x0 + from, (heads.y0 + tier).min(heads.y1), body.x0 + to, heads.y1)
        } else {
            Area::new(heads.x0, body.y0 + from, heads.x1, body.y0 + to)
        };
    }
    let pinned_n = placed.pinned.len();
    let pinned = placed.pinned.into_iter().map(|p| pinned_slot(out, p, tier));
    let scrolled = placed.slots.into_iter().map(|p| {
        let (a0, a1) = p.whole(offset);
        let shown = p.shown(offset, if vertical { body.x0 } else { body.y0 });
        let (head, area) = if vertical {
            let head_top = if p.whole_head { heads.y0 } else { (heads.y0 + tier).min(heads.y1) };
            (
                Area::new(body.x0 + a0, head_top, body.x0 + a1, heads.y1),
                Area::new(body.x0 + a0, body.y0, body.x0 + a1, body.y1),
            )
        } else {
            (
                Area::new(heads.x0, body.y0 + a0, heads.x1, body.y0 + a1),
                Area::new(body.x0, body.y0 + a0, body.x1, body.y0 + a1),
            )
        };
        Slot {
            kind: p.kind,
            lane_group: p.lane_group,
            depth: p.depth,
            across0: p.across0,
            across1: p.across1,
            head,
            body: area,
            shown,
            pinned: false,
        }
    });
    out.slots = pinned.collect::<Vec<_>>().into_iter().chain(scrolled).collect();
    out.groups = placed
        .groups
        .into_iter()
        .map(|pg| {
            let mut head = pg.head;
            head.slots = pg.first + pinned_n..pg.end.max(pg.first) + pinned_n;
            head.area = group_area(out, &head, tier);
            head
        })
        .collect();
    if strip && vertical {
        chevron_cells(out);
    }
    out.before = out.slots.iter().filter(|s| !s.pinned && s.across1 <= offset).count();
    out.after = out.slots.iter().filter(|s| !s.pinned && s.across0 >= offset + view).count();
}

/// Puts each open group's chevron on the strip's one row with time down (TL-314): before its first lane's head, which
/// starts after it.
fn chevron_cells(out: &mut Arrangement) {
    let heads = out.heads;
    for g in out.groups.iter_mut().filter(|g| !g.collapsed) {
        // a first lane that slides keeps its head whole: it is cut to what shows of it
        let Some(first) = out.slots.get_mut(g.slots.start).filter(|s| !g.slots.is_empty() && s.shown.is_none()) else {
            continue;
        };
        let x1 = (first.head.x0 + CHEVRON_CELL_PX).min(first.head.x1);
        g.area = Area::new(first.head.x0, heads.y0, x1, heads.y1);
        first.head.x0 = x1;
    }
}

/// A pinned lane placed in the pinned area (TRK-20): its head beside it in the header column, or over it in the head
/// band's track tier.
fn pinned_slot(out: &Arrangement, p: Pending, tier: f32) -> Slot {
    let (heads, pinned, pinned_head) = (out.heads, out.pinned, out.pinned_head);
    let (a0, a1) = p.whole(0.0);
    let shown = p.shown(
        0.0,
        if out.orientation == Orientation::Vertical {
            pinned.x0
        } else {
            pinned.y0
        },
    );
    let (head, body) = match out.orientation {
        Orientation::Vertical => {
            let head_top = (heads.y0 + tier).max(pinned_head.y0).min(pinned_head.y1);
            (
                Area::new(pinned.x0 + a0, head_top, pinned.x0 + a1, pinned_head.y1),
                Area::new(pinned.x0 + a0, pinned.y0, pinned.x0 + a1, pinned.y1),
            )
        }
        Orientation::Horizontal => (
            Area::new(pinned_head.x0, pinned.y0 + a0, pinned_head.x1, pinned.y0 + a1),
            Area::new(pinned.x0, pinned.y0 + a0, pinned.x1, pinned.y0 + a1),
        ),
    };
    Slot {
        kind: p.kind,
        lane_group: p.lane_group,
        depth: p.depth,
        across0: p.across0,
        across1: p.across1,
        head,
        body,
        shown,
        pinned: true,
    }
}

/// A group head's cell: its own row's head across; the group tier over its columns down, all of the band when folded.
fn group_area(out: &Arrangement, g: &GroupHead, tier: f32) -> Area {
    let slots = out.slots.get(g.slots.clone()).unwrap_or_default();
    let (Some(first), Some(last)) = (slots.first(), slots.last()) else {
        return Area::default();
    };
    match out.orientation {
        Orientation::Horizontal => first.head,
        Orientation::Vertical if g.collapsed => first.head,
        Orientation::Vertical => Area::new(
            first.shown.map_or(first.body.x0, |s| s.0),
            out.heads.y0,
            last.shown.map_or(last.body.x1, |s| s.1),
            (out.heads.y0 + tier).min(out.heads.y1),
        ),
    }
}
