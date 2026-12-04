//! The fixed parts of a window per orientation, and its slots across.

use crate::axis::Orientation;
use crate::lanes::Entry;

use super::{Area, Arrangement, GROW_MAX, GroupHead, Input, OverviewPlace, Scroll, Slot, SlotKind, TINY_UNDER_PX, WIDE_FROM_PX};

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
    pub comments_head: Area,
    pub comments: Area,
    pub heads: Area,
    pub body: Area,
}

/// A slot before it is placed on screen: what it holds, across in content points.
struct Pending {
    kind: SlotKind,
    lane_group: usize,
    depth: u8,
    across0: f32,
    across1: f32,
    /// A folded group's column takes both tiers of the head band.
    whole_head: bool,
    /// A lane of default size, which grows into spare room.
    grows: bool,
    /// A track's lane: its default size, which it counts at while the room is shared.
    default_across: Option<f32>,
}

/// A group head before it is placed: its slots.
struct PendingGroup {
    head: GroupHead,
    first: usize,
    end: usize,
}

/// The slots across, before scrolling.
pub(super) struct Placed {
    slots: Vec<Pending>,
    groups: Vec<PendingGroup>,
    content: f32,
    /// Some lane needs the taller track tier.
    pub tall_head: bool,
}

/// Time across: overview, marker lane (while a marker exists), ruler and commentary lane (while shown) stacked on top, the
/// header column left of the lanes.
pub(super) fn across_frame(input: &Input, ruler_px: f32) -> Fixed {
    let s = input.sizes;
    let [w, h] = input.size;
    let header = if w >= WIDE_FROM_PX {
        s.header[0]
    } else if w >= TINY_UNDER_PX {
        s.header[1]
    } else {
        s.header[2]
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
    let (comments_head, comments) = band(input.comments.max(0.0));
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
        comments_head,
        comments,
        heads: Area::new(0.0, y, header, bottom),
        body: Area::new(header, y, w, bottom),
    }
}

/// Time down: the ruler, the marker column (while a marker exists) and the commentary lane (while shown) on the left, the head band over the lanes, the
/// overview strip down the right edge beside the lanes, its head cell beside the band, or across the top; `head_band`
/// is the band's height.
pub(super) fn down_frame(input: &Input, (ruler_px, marker_px): (f32, f32), head_band: f32) -> Fixed {
    let s = input.sizes;
    let [w, h] = input.size;
    let bottom = (h - s.readout).max(0.0);
    let comments_x = ruler_px + marker_px;
    let fixed_w = comments_x + input.comments.max(0.0);
    let top = match input.settings.overview.known() {
        OverviewPlace::Top => s.overview,
        _ => 0.0,
    };
    let lanes_top = (top + head_band).min(bottom);
    // the brand cell sits at the top left in both orientations: on the overview's row, or over the ruler's and the
    // marker column's heads where the overview runs down the side
    let brand = Area::new(0.0, 0.0, fixed_w, s.overview.min(lanes_top));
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
        markers_head: Area::new(ruler_px, heads_top, comments_x, lanes_top),
        markers: Area::new(ruler_px, lanes_top, comments_x, bottom),
        comments_head: Area::new(comments_x, heads_top, fixed_w, lanes_top),
        comments: Area::new(comments_x, lanes_top, fixed_w, bottom),
        heads: Area::new(fixed_w, top, right, lanes_top),
        body: Area::new(fixed_w, lanes_top, right, bottom),
    }
}

/// The slots of every lane group in order, across in content points.
pub(super) fn slots(input: &Input) -> Placed {
    let vertical = input.settings.orientation == Orientation::Vertical;
    let s = input.sizes;
    let mut out = Placed {
        slots: Vec::new(),
        groups: Vec::new(),
        content: 0.0,
        tall_head: false,
    };
    for (g, group) in input.lanes.groups.iter().enumerate() {
        if !group.main {
            out.push(SlotKind::Clock(group.clock), g, 0, s.clock_comb, false);
        }
        // when time runs down, the group tier shows the outermost group over all its columns
        let mut top: Option<usize> = None;
        for e in group.pinned.iter().chain(&group.entries) {
            match e {
                Entry::Track { track, depth, across_px, .. } => {
                    let size = (input.lane)(*track, *across_px);
                    out.tall_head |= size.tall_head;
                    if *depth == 0 {
                        top = None;
                    }
                    out.push(SlotKind::Track(*track), g, *depth, size.across, false);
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
                        out.push(kind, g, *depth, across, vertical && *depth == 0);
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
    fn push(&mut self, kind: SlotKind, lane_group: usize, depth: u8, across: f32, whole_head: bool) {
        let across0 = self.content;
        self.content += across.max(0.0);
        self.slots.push(Pending {
            kind,
            lane_group,
            depth,
            across0,
            across1: self.content,
            whole_head,
            grows: false,
            default_across: None,
        });
    }

    /// Grows the lanes of default size to share the room `view` leaves across, each at most [GROW_MAX] times its size
    /// and to whole points, so the lanes fill the window without overflowing it. A lane a person sized counts at its
    /// default size, as if it grew too: its own size moves no other lane, and the lanes may overflow or leave room.
    fn grow(&mut self, view: f32) {
        let lanes = || self.slots.iter().filter_map(|p| p.default_across.map(|d| (p, d)));
        let sized: f32 = lanes().filter(|(p, _)| !p.grows).map(|(p, d)| p.across1 - p.across0 - d).sum();
        let spare = view - (self.content - sized);
        let growing: f32 = lanes().map(|(_, d)| d).sum();
        if spare <= 0.0 || growing <= 0.0 {
            return;
        }
        let factor = ((growing + spare) / growing).min(GROW_MAX);
        let mut at = 0.0;
        for p in &mut self.slots {
            let size = p.across1 - p.across0;
            let size = if p.grows { (size * factor).floor() } else { size };
            p.across0 = at;
            at += size;
            p.across1 = at;
        }
        self.content = at;
    }
}

/// Places the slots on screen, grown to fill the window and scrolled, and counts those past either edge.
pub(super) fn finish(out: &mut Arrangement, mut placed: Placed, input: &Input) {
    let vertical = out.orientation == Orientation::Vertical;
    let view = if vertical { out.body.width() } else { out.body.height() };
    placed.grow(view);
    let max = (placed.content - view).max(0.0);
    let offset = if input.scroll.is_finite() {
        input.scroll.clamp(0.0, max)
    } else {
        0.0
    };
    out.scroll = Scroll { offset, max, content: placed.content, view };
    let (heads, body) = (out.heads, out.body);
    let tier = input.sizes.group_tier;
    out.slots = placed
        .slots
        .into_iter()
        .map(|p| {
            let (a0, a1) = (p.across0 - offset, p.across1 - offset);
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
            }
        })
        .collect();
    out.groups = placed
        .groups
        .into_iter()
        .map(|pg| {
            let mut head = pg.head;
            head.slots = pg.first..pg.end.max(pg.first);
            head.area = group_area(out, &head, tier);
            head
        })
        .collect();
    out.before = out.slots.iter().filter(|s| s.across1 <= offset).count();
    out.after = out.slots.iter().filter(|s| s.across0 >= offset + view).count();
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
        Orientation::Vertical => Area::new(first.body.x0, out.heads.y0, last.body.x1, (out.heads.y0 + tier).min(out.heads.y1)),
    }
}
