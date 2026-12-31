//! A packet lane's bodies (E14, frame v02) into the batch: each group's band, bracket and density bars, each row's
//! tick at its exact time, the fills of warning and error rows, the selected row's outline. Errors are drawn after
//! everything else, over the groups they stand in, on a fill of the background.

use egui::{Color32, Stroke};
use eventfull_timeline::frame::Frame;
use eventfull_timeline::theme::{CATEGORIES, Colors, Theme, VerdictThemes};
use eventfull_view::colour::LaneColour;
use eventfull_view::events::{BIN_PX, Severity};
use eventfull_view::filter::{Shading, Verdict};
use eventfull_view::packets::{BARS_PX, Group, PacketLane, ROW_PX, Row, TICK_PX};
use ve_gpu::Batch;

use crate::draw::{Slant, fill, hatch, hatch_anchor, line, rect};

/// Where a group's bars start across, in points.
const BARS_FROM_PX: f32 = 6.0;
/// A bar of one item reaches at least this share of [BARS_PX].
const BAR_MIN_SHARE: f64 = 0.25;
/// Where a group's bracket runs across, in points.
const BRACKET_AT_PX: f32 = 5.5;
/// Opacity of a group's bars.
const BAR_ALPHA: f32 = 0.5;
/// The warning strip down a group's or row's near edge, in points.
const WARN_STRIP_PX: f32 = 3.0;
/// A row's tick, in points.
const TICK_STROKE_PX: f32 = 1.5;
/// The selected row's outline, in points.
const SELECTED_STROKE_PX: f32 = 2.0;
/// Bands and fills keep this clear of the column's sides, in points.
const SIDE_PX: f32 = 1.0;

/// The colour of category `k`.
fn category(c: &Colors, k: u8) -> Color32 {
    c.cat.get(usize::from(k) % CATEGORIES).copied().unwrap_or(c.ink2)
}

/// Draws `lane`'s bodies over `f`'s body: the dropped stretch and the stretch past the read bound, the normal groups
/// and rows, then the errors over them. A lane in a colour of its own (TL-161) takes it as its accent: the ticks of rows
/// without a category, and its groups' bars and brackets. What its
/// `filter` leaves out is dimmed (TL-387), the outline of the selected row never.
pub(crate) fn draw(
    b: &mut Batch,
    f: &Frame,
    theme: &Theme,
    (lane, colour, filter): (&PacketLane, Option<LaneColour>, Option<&Shading>),
    ppp: f32,
) {
    let accent = |t: &Theme| colour.map_or(t.colors.ink2, |c| t.colors.lane(c));
    let ev = lane.events();
    if let Some(d) = &ev.dropped {
        crate::events::dropped(b, f, theme, d, ppp);
    }
    if let Some(at) = ev.truncated_at {
        let r = f.rect(at, f.len(), 0.0, f.thick());
        fill(b, r, 0.0, theme.colors.stripe);
        hatch(b, r, hatch_anchor(f, (at, f.len()), (0.0, f.thick()), ppp), Slant::Falling, theme.colors.ink4, ppp);
    }
    let themes = filter.map(|_| VerdictThemes::new(theme));
    let of = |v: Verdict| themes.as_ref().and_then(|t| t.of(v)).unwrap_or(theme);
    for error in [false, true] {
        for (i, g) in lane.groups.iter().enumerate().filter(|(_, g)| g.error == error) {
            let verdict = filter.map_or(Verdict::Match, |s| s.mark(i));
            let bars = filter.map_or(&[][..], |s| s.bars(&g.bars));
            let bar = |k: usize| {
                let t = bars.get(k).map_or(theme, |v| of(*v));
                if g.error { t.colors.error } else { accent(t) }
            };
            group(b, (f, ppp), (of(verdict), accent(of(verdict)), &bar), lane, g);
            if verdict == Verdict::NotJudged {
                crate::events::not_judged(b, f, theme, (g.along0, g.along1), (SIDE_PX, f.thick() - SIDE_PX));
            }
        }
        for (i, r) in lane.rows.iter().enumerate().filter(|(_, r)| r.error == error) {
            let verdict = filter.map_or(Verdict::Match, |s| s.row(i));
            row(b, f, (of(verdict), accent(of(verdict)), theme.colors.ink), r);
            if verdict == Verdict::NotJudged {
                let half = ROW_PX / 2.0;
                crate::events::not_judged(b, f, theme, (r.line - half + 1.0, r.last_line() + half - 1.0), (SIDE_PX, f.thick() - SIDE_PX));
            }
        }
    }
}

/// A row: its fill when it warns or errs, its tick at its exact time, its outline when selected; fill and outline over
/// its wrapped lines too.
fn row(b: &mut Batch, f: &Frame, (theme, accent, outlined): (&Theme, Color32, Color32), r: &Row) {
    let c = &theme.colors;
    let w = f.thick();
    let half = ROW_PX / 2.0;
    let fg = match (r.severity, r.category) {
        (Severity::Error, _) => c.error,
        (Severity::Warning, _) => c.warn,
        (Severity::Normal, Some(k)) => category(c, k),
        (Severity::Normal, None) => accent,
    };
    let last = r.last_line();
    let line_rect = f.rect(r.line - half + 1.0, last + half - 1.0, SIDE_PX, w - SIDE_PX);
    if r.error {
        // over whatever group it stands in
        fill(b, f.rect(r.line - half, last + half, SIDE_PX, w - SIDE_PX), 0.0, c.bg);
    }
    match r.severity {
        Severity::Error => fill(b, line_rect, theme.sizes.corner_px, c.error_bg),
        Severity::Warning => fill(b, line_rect, theme.sizes.corner_px, c.warn_bg),
        Severity::Normal => {}
    }
    let at = r.at.round() + 0.5;
    line(b, [f.pt(at, 0.0), f.pt(at, TICK_PX as f32)], Stroke::new(TICK_STROKE_PX, fg));
    if r.selected {
        let outline = f.rect(r.line - half, last + half, SIDE_PX, w - SIDE_PX);
        rect(b, outline, theme.sizes.corner_px, Color32::TRANSPARENT, Stroke::new(SELECTED_STROKE_PX, outlined));
    }
}

/// A group: its band over its extent, a bar across per bin whose length is its share, the bracket down its items'
/// extent, a warning strip, and a hatch where its items were not all read.
fn group(
    b: &mut Batch,
    (f, ppp): (&Frame, f32),
    (theme, accent, bar): (&Theme, Color32, &dyn Fn(usize) -> Color32),
    lane: &PacketLane,
    g: &Group,
) {
    let c = &theme.colors;
    let w = f.thick();
    let (fg, band, edge) = if g.error {
        (c.error, c.error_bg, c.error)
    } else {
        (accent, c.stripe, c.grid)
    };
    let r = f.rect(g.along0, g.along1, SIDE_PX, w - SIDE_PX);
    if g.error {
        fill(b, r, 0.0, c.bg);
    }
    rect(b, r, theme.sizes.corner_px, band, Stroke::new(theme.sizes.hairline_px, edge));
    let mut at = g.bars_from;
    for (k, share) in lane.bars(g).iter().enumerate() {
        let (a0, a1) = (at.max(g.at0), (at + g.bar_px).min(g.at1.max(g.at0 + BIN_PX)));
        if *share > 0.0 && a1 > a0 {
            let len = (share.max(BAR_MIN_SHARE) * BARS_PX) as f32;
            fill(b, f.rect(a0, a1, BARS_FROM_PX, BARS_FROM_PX + len), 0.0, bar(k).gamma_multiply(BAR_ALPHA));
        }
        at += g.bar_px;
    }
    let (a0, a1) = (g.at0, g.at1.max(g.at0 + 1.0));
    line(b, [f.pt(a0, BRACKET_AT_PX), f.pt(a1, BRACKET_AT_PX)], Stroke::new(theme.sizes.hairline_px, fg));
    if g.severity == Severity::Warning || !lane.text(g.warnings).is_empty() {
        fill(b, f.rect(g.along0, g.along1, SIDE_PX, SIDE_PX + WARN_STRIP_PX), 0.0, c.warn);
    }
    if g.unknown {
        hatch(b, r, hatch_anchor(f, (g.along0, g.along1), (0.0, w), ppp), Slant::Falling, c.ink4, ppp);
    }
}
