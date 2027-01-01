//! What a lane shows, as the one icon its head starts with (TL-312): every icon is drawn in the same 14 px box with
//! the same stroke, so no kind moves a name.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

/// The side of an icon's box, in points.
pub const ICON_PX: f32 = 14.0;
/// The width of an icon's lines, in points.
const LINE_PX: f32 = 1.3;
/// The width of the bars of [HeadIcon::Packets], in points.
const BAR_PX: f32 = 1.8;
/// Points along a drawn wave, for a whole one.
const WAVE_POINTS: u8 = 16;
/// The teeth of [HeadIcon::Gear].
const GEAR_TEETH: u8 = 8;

/// An icon of a lane's head: what the lane shows, or one of the head's controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeadIcon {
    /// Items at instants or over spans.
    Events,
    /// A series' lines.
    Series,
    /// A series of bits.
    Bits,
    /// States, each held to the next.
    States,
    /// A grid's heat map.
    Heatmap,
    /// Packet rows, or a stream's packets.
    Packets,
    /// Pictures.
    Pictures,
    /// Icons of a track's value.
    Icons,
    /// An edit track's clips.
    Clips,
    /// Several tracks laid over each other.
    Layers,
    /// Comments.
    Comments,
    /// A view of the host's own.
    View,
    /// A lane group on a clock of its own.
    Clock,
    /// The lane's settings.
    Gear,
    /// The lane's info.
    Info,
    /// Open: a click folds.
    Fold,
    /// Folded: a click opens.
    Unfold,
    /// A keep rule is in force: a window, and a stretch kept beside it.
    Keep,
}

impl HeadIcon {
    /// The icons that say what a lane shows, in the order the design lists them.
    pub const KINDS: [Self; 13] = [
        Self::Events,
        Self::Series,
        Self::Bits,
        Self::States,
        Self::Heatmap,
        Self::Packets,
        Self::Pictures,
        Self::Icons,
        Self::Clips,
        Self::Layers,
        Self::Comments,
        Self::View,
        Self::Clock,
    ];

    /// What it stands for, for assistive tools and the gallery.
    pub fn name(self) -> &'static str {
        match self {
            Self::Events => "events",
            Self::Series => "series",
            Self::Bits => "bits",
            Self::States => "states",
            Self::Heatmap => "heat map",
            Self::Packets => "packets",
            Self::Pictures => "pictures",
            Self::Icons => "icons",
            Self::Clips => "clips",
            Self::Layers => "layers",
            Self::Comments => "comments",
            Self::View => "view",
            Self::Clock => "clock",
            Self::Gear => "settings",
            Self::Info => "info",
            Self::Fold => "fold",
            Self::Unfold => "open",
            Self::Keep => "keep rule",
        }
    }

    /// Paints it in the box `r` in `ink`.
    pub fn paint(self, painter: &Painter, r: Rect, ink: Color32) {
        let pen = Pen { painter, min: r.min, k: r.width() / ICON_PX, ink };
        match self {
            Self::Events => pen.fill(&[(7.0, 2.5), (11.5, 7.0), (7.0, 11.5), (2.5, 7.0)]),
            Self::Series => {
                let wave = |k: u8| {
                    let x = f32::from(k) / f32::from(WAVE_POINTS);
                    pen.at(1.5 + 11.0 * x, 7.0 - 4.4 * (x * std::f32::consts::TAU).sin())
                };
                painter.add(Shape::line((0..=WAVE_POINTS).map(wave).collect(), pen.stroke(LINE_PX)));
            }
            Self::Bits => pen.line(&[(1.5, 10.5), (4.5, 10.5), (4.5, 3.5), (8.5, 3.5), (8.5, 10.5), (12.5, 10.5)]),
            Self::States => {
                pen.fill_box((1.5, 4.5), (5.5, 9.5));
                pen.frame((1.5, 4.5), (12.5, 9.5));
            }
            Self::Heatmap => {
                pen.fill_box((2.0, 2.5), (5.0, 5.5));
                pen.fill_box((8.5, 5.5), (11.5, 8.5));
                pen.fill_box((5.0, 8.5), (8.5, 11.5));
                pen.frame((1.5, 2.0), (12.5, 12.0));
            }
            Self::Packets => {
                for (x, top) in [(2.5, 2.5), (6.0, 7.5), (9.0, 5.0), (12.0, 8.5)] {
                    painter.line_segment([pen.at(x, 11.5), pen.at(x, top)], pen.stroke(BAR_PX));
                }
            }
            Self::Pictures => {
                pen.frame((1.5, 3.0), (12.5, 11.0));
                pen.line(&[(2.0, 10.0), (5.0, 6.5), (7.5, 9.0), (9.0, 7.5), (12.0, 10.5)]);
            }
            Self::Icons => {
                pen.ring((7.0, 7.0), 5.0);
                pen.line(&[(7.0, 7.0), (10.0, 4.0)]);
            }
            Self::Clips => {
                pen.frame((1.5, 4.0), (12.5, 10.0));
                pen.line(&[(6.0, 4.0), (6.0, 10.0)]);
                pen.line(&[(9.0, 4.0), (9.0, 10.0)]);
            }
            Self::Layers => {
                pen.closed(&[(7.0, 2.0), (12.5, 5.0), (7.0, 8.0), (1.5, 5.0)]);
                pen.line(&[(1.5, 8.5), (7.0, 11.5), (12.5, 8.5)]);
            }
            Self::Comments => pen.closed(&[
                (2.0, 3.0),
                (12.0, 3.0),
                (12.0, 9.5),
                (7.0, 9.5),
                (4.5, 12.0),
                (4.5, 9.5),
                (2.0, 9.5),
            ]),
            Self::View => {
                pen.frame((2.0, 2.5), (12.0, 11.5));
                pen.line(&[(7.0, 2.5), (7.0, 11.5)]);
            }
            Self::Clock => {
                pen.ring((7.0, 7.0), 5.0);
                pen.line(&[(7.0, 4.0), (7.0, 7.0), (9.0, 8.5)]);
            }
            Self::Gear => pen.gear(),
            Self::Info => {
                pen.ring((7.0, 7.0), 5.0);
                pen.line(&[(7.0, 6.3), (7.0, 9.7)]);
                pen.line(&[(7.0, 4.1), (7.0, 5.0)]);
            }
            Self::Fold => pen.line(&[(4.0, 5.5), (7.0, 8.5), (10.0, 5.5)]),
            Self::Unfold => pen.line(&[(5.5, 4.0), (8.5, 7.0), (5.5, 10.0)]),
            Self::Keep => {
                pen.frame((6.5, 5.5), (12.5, 11.5));
                pen.fill_box((1.5, 2.0), (5.0, 4.0));
                pen.fill_box((7.5, 2.0), (10.5, 4.0));
            }
        }
    }
}

/// Draws in an icon's box, in the design's 14 px.
struct Pen<'a> {
    painter: &'a Painter,
    min: Pos2,
    /// Points on screen for one of the design.
    k: f32,
    ink: Color32,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.min + vec2(x, y) * self.k
    }

    fn stroke(&self, width: f32) -> Stroke {
        Stroke::new(width * self.k, self.ink)
    }

    fn points(&self, points: &[(f32, f32)]) -> Vec<Pos2> {
        points.iter().map(|&(x, y)| self.at(x, y)).collect()
    }

    fn line(&self, points: &[(f32, f32)]) {
        self.painter.add(Shape::line(self.points(points), self.stroke(LINE_PX)));
    }

    fn closed(&self, points: &[(f32, f32)]) {
        self.painter.add(Shape::closed_line(self.points(points), self.stroke(LINE_PX)));
    }

    /// A convex shape, filled.
    fn fill(&self, points: &[(f32, f32)]) {
        self.painter.add(Shape::convex_polygon(self.points(points), self.ink, Stroke::NONE));
    }

    fn fill_box(&self, min: (f32, f32), max: (f32, f32)) {
        self.painter
            .rect_filled(Rect::from_min_max(self.at(min.0, min.1), self.at(max.0, max.1)), 0.0, self.ink);
    }

    fn frame(&self, min: (f32, f32), max: (f32, f32)) {
        let r = Rect::from_min_max(self.at(min.0, min.1), self.at(max.0, max.1));
        self.painter.rect_stroke(r, 0.0, self.stroke(LINE_PX), StrokeKind::Middle);
    }

    fn ring(&self, centre: (f32, f32), radius: f32) {
        self.painter.circle_stroke(self.at(centre.0, centre.1), radius * self.k, self.stroke(LINE_PX));
    }

    fn gear(&self) {
        let centre = pos2(7.0, 7.0);
        self.ring((centre.x, centre.y), 3.0);
        for t in 0..GEAR_TEETH {
            let a = f32::from(t) * std::f32::consts::TAU / f32::from(GEAR_TEETH);
            let dir = vec2(a.cos(), a.sin());
            let (from, to) = (centre + dir * 3.2, centre + dir * 5.4);
            self.painter.line_segment([self.at(from.x, from.y), self.at(to.x, to.y)], self.stroke(BAR_PX));
        }
    }
}
