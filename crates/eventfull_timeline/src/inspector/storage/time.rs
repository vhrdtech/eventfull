//! The chunks along time: a strip for each run the track is made of, the levels of its summaries over them, and a grid's
//! chunks over its axis.

use egui::{
    Align2, Color32, CursorIcon, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, WidgetInfo, WidgetType, pos2, vec2,
};
use eventfull_store::{Residency, ResidencyColumn};
use eventfull_time::FloatSecs;
use eventfull_view::group_digits;
use eventfull_view::inspect::contents::TimeSpan;
use eventfull_view::inspect::made_from::run_short;
use eventfull_view::inspect::storage::{
    FilePicture, LevelBlock, LevelStrip, STRIPS_SHOWN, Storage, SummaryLevel, TILE_MAP_COLUMNS, TileMap, TimeBox, TimeStrip,
};

use super::super::parts;
use super::Page;
use super::figure::{self, LEFT_PX, Marks, Pen, Pointed, Sign, TimeScale, counted, size};
use super::file::chunk_lines;
use crate::head::HeadState;

/// A summary level's strip, and the step to the next.
const LEVEL_PX: f32 = 12.0;
const LEVEL_STEP_PX: f32 = 18.0;
/// The strip of a run where the track has several.
const STRIP_PX: f32 = 46.0;
/// The strip of its only run.
const LONE_STRIP_PX: f32 = 92.0;
/// Between two runs' strips.
const STRIP_GAP_PX: f32 = 8.0;
/// The least height of a chunk's box, however few its bytes.
const BOX_MIN_PX: f32 = 4.0;
/// The least width of a box with an edge, and of one with lines through it.
const EDGE_MIN_PX: f32 = 4.0;
const THROUGH_MIN_PX: f32 = 14.0;
/// The least width of a box with its chunk's number.
const NUMBER_MIN_PX: f32 = 26.0;
/// Boxes that start less than a point apart are drawn as one, no wider than this.
const JOIN_PX: f32 = 2.0;
/// How far from a narrow box the pointer still finds it.
const NEAR_PX: f32 = 3.0;
/// The height of a grid's chunks over its axis.
const TILES_PX: f32 = 128.0;

/// What a box or a stretch along time stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum BoxState {
    /// Decoded, in memory.
    Ram,
    /// In the file, and it read well.
    Disk,
    /// Nothing has read it yet.
    Unread,
    /// Its payloads are gone, its times stand.
    Pruned,
    /// Dropped from memory.
    Evicted,
    /// In no chunk yet.
    Open,
    /// It does not read.
    Damaged,
}

impl BoxState {
    /// The state `at` is drawn in, the worst of its chunks'; none for no chunk.
    pub(super) fn of(at: &ResidencyColumn, pruned: bool) -> Option<Self> {
        Some(match at.state() {
            Residency::NoData => return None,
            Residency::Damaged => Self::Damaged,
            Residency::Pruned => Self::Pruned,
            _ if pruned => Self::Pruned,
            Residency::Unread => Self::Unread,
            Residency::Disk => Self::Disk,
            Residency::Ram => Self::Ram,
        })
    }

    fn word(self) -> &'static str {
        match self {
            Self::Ram => "in memory",
            Self::Disk => "on disk",
            Self::Unread => "unread",
            Self::Pruned => "pruned",
            Self::Evicted => "evicted",
            Self::Open => "open",
            Self::Damaged => "damaged",
        }
    }

    fn sign(self, pen: &Pen<'_>) -> Sign {
        let c = &pen.theme.colors;
        let live = HeadState::Live.ink(pen.theme);
        match self {
            Self::Ram => Sign::Fill(pen.colour.gamma_multiply(0.75)),
            Self::Disk => Sign::Edge(pen.colour, pen.colour.gamma_multiply(0.28)),
            Self::Unread => Sign::Edge(pen.colour, pen.colour.gamma_multiply(0.08)),
            Self::Pruned | Self::Evicted => Sign::Slash(c.ink4),
            Self::Open => Sign::Dashed(live, live.gamma_multiply(0.2)),
            Self::Damaged => Sign::Cross(c.error, c.error.gamma_multiply(0.14)),
        }
    }
}

/// The states `s` has, each once.
pub(super) fn states(s: &Storage) -> Vec<BoxState> {
    let mut out: Vec<BoxState> = Vec::new();
    for strip in &s.strips {
        out.extend(strip.boxes.iter().filter_map(|b| BoxState::of(&b.states, strip.pruned)));
        out.extend(strip.open.map(|_| BoxState::Open));
        out.extend(strip.dropped.first().map(|_| BoxState::Evicted));
        out.sort_unstable();
        out.dedup();
    }
    out
}

/// What a level of the summaries is called.
pub(super) fn level_name(level: SummaryLevel) -> String {
    match level {
        SummaryLevel::Overview(l) => format!("overview {l}"),
        SummaryLevel::Along(l) => format!("summary {l}"),
    }
}

/// The axis of the strips and what their signs mean.
fn axis_and_legend(ui: &mut Ui, pen: &Pen<'_>, page: &Page, scale: &TimeScale) {
    scale.axis(ui, pen, page.time.as_ref());
    figure::legend(ui, pen.theme, page.states.iter().map(|s| (s.sign(pen), s.word().to_owned())));
}

/// Draws the chunks along time, those of the run whose file is shown with their numbers, and the chunk `lit` brought
/// out.
pub(super) fn show(ui: &mut Ui, pen: &Pen<'_>, page: &Page, lit: Option<usize>) -> Pointed {
    let s = &page.storage;
    let Some(extent) = page.extent else { return Pointed::default() };
    parts::heading(ui, pen.theme, "Along time", &beside(pen, s));
    let across = ui.available_rect_before_wrap().x_range();
    let scale = TimeScale::new(extent, (across.min + LEFT_PX, across.max));
    // under more strips than a page holds nobody would see it
    let above = s.strips.len() > STRIPS_SHOWN;
    if above {
        axis_and_legend(ui, pen, page, &scale);
        ui.add_space(STRIP_GAP_PX);
    }
    let strip_px = if s.strips.len() == 1 { LONE_STRIP_PX } else { STRIP_PX };
    let levels_px = s.levels.len() as f32 * LEVEL_STEP_PX;
    let strips_px = (s.strips.len() as f32 * (strip_px + STRIP_GAP_PX) - STRIP_GAP_PX).max(0.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), levels_px + strips_px), Sense::CLICK);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, "The chunks along time"));
    let row = |top: f32, high: f32| Rect::from_min_size(pos2(rect.min.x, rect.min.y + top), vec2(rect.width(), high));
    let mut pointed = Pointed::default();
    let mut lines = Vec::new();
    // the finest level lies next to the chunks
    for (i, level) in s.levels.iter().rev().enumerate() {
        let r = row(i as f32 * LEVEL_STEP_PX, LEVEL_PX);
        if ui.is_rect_visible(r) {
            level_strip(ui.painter(), pen, &scale, (level, r));
        }
        if let Some(at) = over(&resp, r) {
            (pointed, lines) = over_level(pen, &scale, level, at);
        }
    }
    for (i, strip) in s.strips.iter().enumerate() {
        let r = row(levels_px + i as f32 * (strip_px + STRIP_GAP_PX), strip_px);
        let name = (s.strips.len() > 1).then(|| format!("run {}", run_short(strip.run)));
        let file = (strip.run == s.run).then_some(&s.file);
        if ui.is_rect_visible(r) {
            run_strip(ui.painter(), pen, &scale, (strip, r), &Drawn { name, file, most: page.most, lit });
        }
        if let Some(at) = over(&resp, r) {
            (pointed, lines) = over_strip(pen, &scale, (strip, file), at);
        }
    }
    let clicked = resp.clicked();
    if !lines.is_empty() {
        let resp = if pointed.cursor.is_some() {
            resp.on_hover_cursor(CursorIcon::PointingHand)
        } else {
            resp
        };
        figure::tip(resp, pen.theme, &lines);
    }
    pointed.cursor = pointed.cursor.filter(|_| clicked);
    if !above {
        axis_and_legend(ui, pen, page, &scale);
    }
    pointed
}

/// What the figure shows, in words.
fn beside(pen: &Pen<'_>, s: &Storage) -> String {
    let Some(strip) = s.strips.iter().find(|strip| strip.run == s.run) else {
        return String::new();
    };
    let blocks: usize = strip.boxes.iter().map(|b| b.blocks).sum();
    if s.strips.len() > 1 {
        return format!("{} runs, the newest on top; each chunk as high as its bytes", s.strips.len());
    }
    match (strip.boxes.as_slice(), blocks) {
        ([], _) => String::new(),
        ([one], 1) => format!("{} in one chunk", pen.items(one.items)),
        (boxes, n) if boxes.len() == n => format!("{}, each as high as its bytes", counted(n as u64, "chunk")),
        (boxes, n) => format!(
            "{} of {}, each column as high as its bytes",
            counted(boxes.len() as u64, "column"),
            counted(n as u64, "chunk")
        ),
    }
}

/// Where the pointer is, when it is over `r`.
fn over(resp: &Response, r: Rect) -> Option<Pos2> {
    resp.hover_pos().filter(|p| r.contains(*p) && p.x >= r.min.x + LEFT_PX)
}

/// What stands left of a strip.
fn name_at(painter: &Painter, pen: &Pen<'_>, r: Rect, name: &str) {
    let look = (pen.theme.tick_font(), pen.theme.colors.ink3);
    figure::text(painter, (r.left_center(), Align2::LEFT_CENTER), name, look, LEFT_PX - 8.0);
}

fn level_strip(painter: &Painter, pen: &Pen<'_>, scale: &TimeScale, (level, r): (&LevelStrip, Rect)) {
    let mut marks = Marks::default();
    let fill = pen.colour.gamma_multiply(0.7);
    for b in &level.list {
        let (x0, x1) = (scale.x(b.ticks.0), scale.x(b.ticks.1));
        // a hair apart where they are wide enough to be told apart
        let x1 = if x1 - x0 > 3.0 { x1 - 1.0 } else { x1.max(x0 + 1.0) };
        marks.fill(Rect::from_min_max(pos2(x0, r.min.y), pos2(x1, r.max.y)), fill);
    }
    marks.paint(painter);
    name_at(painter, pen, r, &level_name(level.level));
}

fn over_level(pen: &Pen<'_>, scale: &TimeScale, level: &LevelStrip, at: Pos2) -> (Pointed, Vec<String>) {
    let tick = scale.tick(at.x);
    let whole = format!("{}, {} in all", counted(level.blocks, "block"), size(level.bytes));
    let found = level.list.iter().find(|b: &&LevelBlock| (b.ticks.0..=b.ticks.1).contains(&tick));
    let mut lines = vec![level_name(level.level)];
    lines.extend(found.map(|b| format!("{}, {}", pen.span(b.ticks), size(b.bytes))));
    lines.push(whole);
    let cursor = found.map_or(tick, |b| b.ticks.0);
    (Pointed { chunk: None, cursor: Some(cursor) }, lines)
}

/// How a run's strip is drawn.
struct Drawn<'a> {
    /// The run's name, where there are several.
    name: Option<String>,
    /// The file, for the strip of the run it is of.
    file: Option<&'a FilePicture>,
    /// The bytes of the highest box of any strip.
    most: u64,
    lit: Option<usize>,
}

/// Boxes too close to be told apart, drawn as one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bar {
    x: (f32, f32),
    bytes: u64,
    state: BoxState,
    /// The chunk of a box that stands alone.
    chunk: Option<usize>,
    /// Whether the chunk brought out is among them.
    lit: bool,
}

/// The boxes of `strip` as `scale` tells them apart: no more than it has points.
fn bars(strip: &TimeStrip, scale: &TimeScale, lit: Option<usize>) -> Vec<Bar> {
    let mut out: Vec<Bar> = Vec::new();
    for b in &strip.boxes {
        let Some(state) = BoxState::of(&b.states, strip.pruned) else {
            continue;
        };
        let x0 = scale.x(b.ticks.0);
        let x1 = scale.x(b.ticks.1).max(x0 + 1.0);
        let lit = lit.is_some() && b.chunk == lit;
        match out.last_mut() {
            Some(last) if x0 - last.x.0 < 1.0 && x1 - last.x.0 <= JOIN_PX => {
                last.x.1 = last.x.1.max(x1);
                last.bytes = last.bytes.max(b.bytes);
                last.state = last.state.max(state);
                last.chunk = None;
                last.lit |= lit;
            }
            last => {
                if let Some(last) = last.filter(|last| last.x.1 - last.x.0 <= JOIN_PX) {
                    // a thin bar ends where the next one starts, or their colours would add up
                    last.x.1 = last.x.1.min(x0).max(last.x.0 + 1.0);
                }
                out.push(Bar { x: (x0, x1), bytes: b.bytes, state, chunk: b.chunk, lit });
            }
        }
    }
    out
}

fn run_strip(painter: &Painter, pen: &Pen<'_>, scale: &TimeScale, (strip, r): (&TimeStrip, Rect), how: &Drawn<'_>) {
    let c = &pen.theme.colors;
    let hair = pen.theme.sizes.hairline_px;
    if let Some(name) = &how.name {
        name_at(painter, pen, r, name);
    }
    if let Some(why) = &strip.failed {
        let at = (pos2(r.min.x + LEFT_PX, r.center().y), Align2::LEFT_CENTER);
        figure::text(painter, at, why, (pen.theme.ui_font(), c.error), r.width() - LEFT_PX);
        return;
    }
    painter.hline(r.min.x + LEFT_PX..=r.max.x, r.max.y, Stroke::new(hair, c.line));
    let mut marks = Marks::default();
    let whole = |(from, to): (i64, i64)| {
        let x = scale.x(from).min(r.max.x - EDGE_MIN_PX);
        Rect::from_min_max(pos2(x, r.min.y), pos2(scale.x(to).max(x + EDGE_MIN_PX), r.max.y))
    };
    for gone in &strip.dropped {
        let at = whole(*gone);
        let through = at.width() >= THROUGH_MIN_PX;
        BoxState::Evicted.sign(pen).paint(&mut marks, at, (hair, through));
    }
    let mut numbers = Vec::new();
    for bar in bars(strip, scale, how.lit) {
        let high = BOX_MIN_PX + (r.height() - BOX_MIN_PX) * (bar.bytes as f64 / how.most as f64) as f32;
        let at = Rect::from_min_max(pos2(bar.x.0, r.max.y - high), pos2(bar.x.1, r.max.y));
        let wide = at.width();
        match bar.state.sign(pen) {
            // an edge alone would fill it
            Sign::Edge(edge, _) if wide < EDGE_MIN_PX => marks.fill(at, edge.gamma_multiply(0.6)),
            Sign::Cross(edge, _) if wide < EDGE_MIN_PX => marks.fill(at, edge),
            sign => sign.paint(&mut marks, at, (hair, wide >= THROUGH_MIN_PX)),
        }
        if bar.lit {
            marks.fill(at, c.ink.gamma_multiply(0.25));
            marks.edge(at, pen.theme.sizes.emphasis_px, c.ink);
        }
        let chunk = bar.chunk.and_then(|i| how.file?.chunks.get(i));
        numbers.extend(chunk.filter(|c| wide >= NUMBER_MIN_PX && c.chunks == 1).map(|c| (at, c.number, bar.state)));
    }
    if let Some(open) = strip.open {
        BoxState::Open.sign(pen).paint(&mut marks, whole(open.ticks), (hair, false));
    }
    marks.paint(painter);
    for (at, number, state) in numbers {
        let ink = match state {
            BoxState::Ram => c.bg,
            BoxState::Damaged => c.error,
            _ => c.ink2,
        };
        let galley = painter.layout_no_wrap(group_digits(number), pen.theme.tick_font(), ink);
        if galley.size().x + 6.0 <= at.width() {
            // a low box has its number over it
            let low = at.height() < galley.size().y + 2.0;
            let y = if low {
                at.min.y - galley.size().y
            } else {
                at.center().y - galley.size().y / 2.0
            };
            let ink = if low { c.ink3 } else { ink };
            painter.galley_with_override_text_color(pos2(at.center().x - galley.size().x / 2.0, y), galley, ink);
        }
    }
}

/// The box of `strip` at `x`, or the nearest one within reach.
fn box_at<'s>(strip: &'s TimeStrip, scale: &TimeScale, x: f32) -> Option<&'s TimeBox> {
    let tick = scale.tick(x);
    let after = strip.boxes.partition_point(|b| b.ticks.0 <= tick);
    let near = strip.boxes.get(after.saturating_sub(1)..(after + 1).min(strip.boxes.len()))?;
    let away = |b: &TimeBox| (scale.x(b.ticks.0) - x).max(x - scale.x(b.ticks.1)).max(0.0);
    near.iter().min_by(|a, b| away(a).total_cmp(&away(b))).filter(|b| away(b) <= NEAR_PX)
}

fn over_strip(pen: &Pen<'_>, scale: &TimeScale, (strip, file): (&TimeStrip, Option<&FilePicture>), at: Pos2) -> (Pointed, Vec<String>) {
    if let Some(why) = &strip.failed {
        // its strip has room for the start of it alone
        return (Pointed::default(), vec!["Does not read".to_owned(), why.clone()]);
    }
    let tick = scale.tick(at.x);
    let holds = |(from, to): (i64, i64)| scale.x(from) - NEAR_PX <= at.x && at.x <= scale.x(to) + NEAR_PX;
    let to = |tick, chunk| Pointed { chunk, cursor: Some(tick) };
    if let Some(open) = strip.open.filter(|o| holds(o.ticks) && box_holds_not(strip, tick)) {
        let lines = vec![
            "Open".to_owned(),
            pen.span(open.ticks),
            format!("{}, in no chunk yet", pen.items((0, open.items))),
        ];
        return (to(open.ticks.0, None), lines);
    }
    let Some(b) = box_at(strip, scale, at.x) else {
        let gone = strip.dropped.iter().find(|d| holds(**d));
        let lines = gone.map(|g| {
            vec![
                "Evicted".to_owned(),
                pen.span(*g),
                "Dropped to keep memory within its bound".to_owned(),
            ]
        });
        let start = gone.map_or(tick, |g| g.0);
        return (to(start, None), lines.unwrap_or_else(|| vec![pen.time(tick, scale.point(pen))]));
    };
    let chunk = file.zip(b.chunk).and_then(|(f, i)| f.chunks.get(i));
    // a box may show a part of a chunk joined with others, or several chunks
    let mut lines = match chunk.filter(|c| (c.items.start, c.items.end) == b.items) {
        Some(c) => chunk_lines(pen, c),
        None => vec![
            counted(b.blocks as u64, "chunk"),
            pen.span(b.ticks),
            format!("{}, {}", pen.items(b.items), size(b.bytes)),
        ],
    };
    lines.push(where_words(&b.states, strip.pruned));
    (to(b.ticks.0, b.chunk), lines)
}

/// Whether no box of `strip` holds `tick`.
fn box_holds_not(strip: &TimeStrip, tick: i64) -> bool {
    let after = strip.boxes.partition_point(|b| b.ticks.0 <= tick);
    let before = after.checked_sub(1).and_then(|i| strip.boxes.get(i));
    before.is_none_or(|b| b.ticks.1 < tick)
}

/// Where the chunks of `at` are: "on disk", "3 on disk, 1 unread".
fn where_words(at: &ResidencyColumn, pruned: bool) -> String {
    let all = [
        (at.ram, BoxState::Ram),
        (at.disk, BoxState::Disk),
        (at.unread, BoxState::Unread),
        (at.pruned, BoxState::Pruned),
        (at.damaged, BoxState::Damaged),
    ];
    let some: Vec<_> = all.into_iter().filter(|(n, _)| *n > 0).collect();
    let mut words = match some.as_slice() {
        [(_, one)] => one.word().to_owned(),
        several => several
            .iter()
            .map(|(n, s)| format!("{} {}", group_digits(u64::from(*n)), s.word()))
            .collect::<Vec<_>>()
            .join(", "),
    };
    if pruned && at.pruned == 0 {
        words.push_str(", payloads pruned");
    }
    words
}

/// The least and the most bytes a cell that a grid's chunks are shaded between.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shades {
    low: f32,
    high: f32,
}

impl Shades {
    /// Between the tenths at both ends of what `map` holds, so that one odd chunk leaves the others apart.
    pub(super) fn of(map: &TileMap) -> Self {
        let mut held: Vec<f32> = map.bytes_a_cell.iter().copied().filter(|b| *b > 0.0).collect();
        held.sort_unstable_by(f32::total_cmp);
        let at = |tenths: usize| held.get(held.len() * tenths / 10).copied().unwrap_or(0.0);
        Self { low: at(1), high: at(9) }
    }

    fn colour(self, bytes: f32, colour: Color32) -> Color32 {
        let part = if self.high > self.low {
            (bytes - self.low) / (self.high - self.low)
        } else {
            0.6
        };
        colour.gamma_multiply(0.18 + 0.82 * part.clamp(0.0, 1.0))
    }
}

/// What the pointer finds in a grid's chunks at `tick`, where they take `bytes` a cell: the chunk that holds it, whose
/// start a click goes to.
fn over_tiles(pen: &Pen<'_>, file: &FilePicture, (tick, point): (i64, Option<FloatSecs>), bytes: f32) -> (Pointed, [String; 2]) {
    let time = pen.time(tick, point);
    if bytes <= 0.0 {
        return (Pointed { chunk: None, cursor: Some(tick) }, [time, "no chunk".to_owned()]);
    }
    let chunk = file.index_when(tick);
    let start = chunk.and_then(|i| file.chunks.get(i)).map_or(tick, |c| c.ticks.0);
    (Pointed { chunk, cursor: Some(start) }, [time, format!("{bytes:.2} bytes a cell")])
}

/// Draws a grid's chunks over its axis and along `time`, a stronger colour for more bytes a cell; `file` holds them.
pub(super) fn tiles(
    ui: &mut Ui,
    pen: &Pen<'_>,
    (map, shades): (&TileMap, Shades),
    (file, time): (&FilePicture, Option<&TimeSpan>),
) -> Pointed {
    let beside = format!("the {}, a stronger colour for more bytes a cell", counted(map.chunks as u64, "chunk"));
    parts::heading(ui, pen.theme, &format!("Along {}", map.axis), &beside);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), TILES_PX), Sense::CLICK);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, format!("The chunks along {}", map.axis)));
    let area = rect.with_min_x((rect.min.x + LEFT_PX).min(rect.max.x));
    let scale = TimeScale::new(map.ticks, (area.min.x, area.max.x));
    let cell = vec2(area.width() / TILE_MAP_COLUMNS as f32, area.height() / map.rows.max(1) as f32);
    if ui.is_rect_visible(rect) {
        ui.painter().add(Shape::mesh(tile_mesh(pen, (map, shades), area, cell)));
        let look = || (pen.theme.tick_font(), pen.theme.colors.ink3);
        let [first, last] = &map.ends;
        // the first cells of the axis lie at the bottom, as in the lane
        figure::text(ui.painter(), (rect.left_top(), Align2::LEFT_TOP), last, look(), LEFT_PX - 8.0);
        figure::text(ui.painter(), (rect.left_bottom(), Align2::LEFT_BOTTOM), first, look(), LEFT_PX - 8.0);
    }
    let mut out = Pointed::default();
    if let Some(at) = resp.hover_pos().filter(|p| area.contains(*p)) {
        let column = (((at.x - area.min.x) / cell.x) as usize).min(TILE_MAP_COLUMNS - 1);
        let row = (((area.max.y - at.y) / cell.y) as usize).min(map.rows.saturating_sub(1));
        let bytes = map.bytes_a_cell.get(row * TILE_MAP_COLUMNS + column).copied().unwrap_or(0.0);
        let (found, lines) = over_tiles(pen, file, (scale.tick(at.x), scale.point(pen)), bytes);
        out = Pointed { cursor: found.cursor.filter(|_| resp.clicked()), ..found };
        figure::tip(resp.on_hover_cursor(CursorIcon::PointingHand), pen.theme, &lines);
    } else if resp.hover_pos().is_some() {
        // the ends of the axis are cut where they are long
        let [first, last] = &map.ends;
        figure::tip(resp, pen.theme, &[map.axis.clone(), format!("{first} to {last}")]);
    }
    scale.axis(ui, pen, time);
    out
}

fn tile_mesh(pen: &Pen<'_>, (map, shades): (&TileMap, Shades), area: Rect, cell: egui::Vec2) -> Mesh {
    let mut mesh = Mesh::default();
    for (row, cells) in map.bytes_a_cell.as_chunks::<TILE_MAP_COLUMNS>().0.iter().enumerate() {
        let y = area.max.y - row as f32 * cell.y;
        let mut at = 0;
        // neighbours of one chunk are one rectangle
        for run in cells.chunk_by(|a, b| a.total_cmp(b).is_eq()) {
            let (from, to) = (at, at + run.len());
            at = to;
            let Some(bytes) = run.first().copied().filter(|b| *b > 0.0) else {
                continue;
            };
            let x = |column: usize| area.min.x + column as f32 * cell.x;
            let r = Rect::from_min_max(pos2(x(from), y - cell.y), pos2(x(to), y));
            mesh.add_colored_rect(r, shades.colour(bytes, pen.colour));
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use eventfull_core::RunId;
    use eventfull_view::inspect::storage::FileChunk;

    use super::*;
    use crate::theme::{Mode, Theme};

    /// The pointer in a grid's chunks finds the one that holds its tick; a click goes to that one's start.
    #[test]
    fn the_pointer_over_the_axis_finds_the_chunk_of_its_tick() {
        let chunk = |number: u64, ticks| FileChunk {
            number,
            chunks: 1,
            blocks: 4,
            place: number * 100..number * 100 + 100,
            bytes: 100,
            items: 0..8,
            ticks,
            damaged: 0,
        };
        let file = FilePicture {
            bytes: 300,
            cell_bytes: 1,
            cells: Vec::new(),
            chunks: vec![chunk(1, (0, 99)), chunk(2, (100, 199))],
            chunk_count: 2,
        };
        let theme = Theme::of(Mode::Dark);
        let pen = Pen {
            theme: &theme,
            colour: Color32::WHITE,
            clock: None,
            item: "time step",
        };
        let at = |tick, bytes| over_tiles(&pen, &file, (tick, None), bytes).0;
        assert_eq!(at(150, 1.0), Pointed { chunk: Some(1), cursor: Some(100) });
        assert_eq!(at(99, 1.0), Pointed { chunk: Some(0), cursor: Some(0) });
        assert_eq!(at(150, 0.0), Pointed { chunk: None, cursor: Some(150) }, "no chunk lies there");
    }

    /// The whole error of a run that does not read stands at the pointer: its strip cuts it.
    #[test]
    fn a_failed_strip_says_the_whole_error_at_the_pointer() {
        let theme = Theme::of(Mode::Dark);
        let pen = Pen { theme: &theme, colour: Color32::WHITE, clock: None, item: "item" };
        let why = "a file of the run is gone";
        let s = TimeStrip {
            failed: Some(why.to_owned()),
            ..strip(0, ResidencyColumn::default())
        };
        let (pointed, lines) = over_strip(&pen, &TimeScale::new((0, 9), (0.0, 100.0)), (&s, None), pos2(5.0, 5.0));
        assert_eq!(pointed, Pointed::default());
        assert_eq!(lines.last().map(String::as_str), Some(why));
    }

    fn strip(boxes: i64, states: ResidencyColumn) -> TimeStrip {
        let boxes = (0..boxes).map(|i| TimeBox {
            items: (i as u64, i as u64 + 1),
            ticks: (i * 10, i * 10 + 9),
            blocks: 1,
            bytes: i as u64 % 7,
            states,
            chunk: Some(i as usize),
        });
        TimeStrip {
            run: RunId { record: [0; 16], nonce: 0 },
            boxes: boxes.collect(),
            open: None,
            until: None,
            dropped: Vec::new(),
            pruned: false,
            failed: None,
        }
    }

    /// However many boxes a strip has, it is drawn in no more bars than it has points, and the one brought out and a
    /// damaged one stay among them.
    #[test]
    fn a_long_strip_is_drawn_in_as_many_bars_as_it_has_points() {
        let disk = ResidencyColumn { disk: 1, ..ResidencyColumn::default() };
        let mut s = strip(4_096, disk);
        s.boxes.get_mut(2_000).expect("a box").states = ResidencyColumn { damaged: 1, ..ResidencyColumn::default() };
        let scale = TimeScale::new((0, 40_959), (0.0, 800.0));
        let drawn = bars(&s, &scale, Some(7));
        assert!((400..=801).contains(&drawn.len()), "{} bars over 800 points", drawn.len());
        assert_eq!(drawn.iter().filter(|b| b.lit).count(), 1);
        assert_eq!(drawn.iter().filter(|b| b.state == BoxState::Damaged).count(), 1);
        let few = bars(&strip(10, disk), &TimeScale::new((0, 99), (0.0, 800.0)), None);
        assert_eq!(few.iter().map(|b| b.chunk).collect::<Vec<_>>(), (0..10).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn the_pointer_finds_a_box_thinner_than_a_point() {
        let mut s = strip(3, ResidencyColumn { disk: 1, ..ResidencyColumn::default() });
        for (b, at) in s.boxes.iter_mut().zip([0, 5_000, 10_000]) {
            b.ticks = (at, at);
        }
        let scale = TimeScale::new((0, 10_000), (0.0, 100.0));
        let found = |x| box_at(&s, &scale, x).map(|b| b.ticks.0);
        assert_eq!(
            [found(1.0), found(48.0), found(52.0), found(99.0)],
            [Some(0), Some(5_000), Some(5_000), Some(10_000)]
        );
        assert_eq!(found(30.0), None, "nothing within reach");
    }

    #[test]
    fn the_worst_state_is_drawn_and_all_are_said() {
        let mixed = ResidencyColumn { disk: 3, unread: 1, ..ResidencyColumn::default() };
        assert_eq!(BoxState::of(&mixed, false), Some(BoxState::Unread));
        assert_eq!(where_words(&mixed, false), "3 on disk, 1 unread");
        assert_eq!(BoxState::of(&ResidencyColumn::default(), true), None);
        let one = ResidencyColumn { disk: 1, ..ResidencyColumn::default() };
        assert_eq!(BoxState::of(&one, true), Some(BoxState::Pruned));
        assert_eq!(where_words(&one, true), "on disk, payloads pruned");
    }
}
