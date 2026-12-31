//! The small drawings of a lane's menu: strokes in a box of points, drawn in the ink of the part they stand on. A host
//! gives its entries one of these or its own.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, vec2};
use ve_theme::menu::Picture;

/// The width of a stroke, of a heat map's cells and of a dot of a dotted line, in points.
const STROKE_PX: f32 = 1.4;
const BAR_PX: f32 = 2.4;
const DOTTED_PX: f32 = 0.8;
/// From a dot of a dotted line to the next, in points.
const DOTTED_STEP_PX: f32 = 4.0;
/// How much of the ink a second line keeps beside the first.
const FAINT: f32 = 0.5;

/// A place in a picture from its top left, along and down, in tenths of a point.
pub type PicturePoint = [i16; 2];

/// A small drawing of a lane menu's entry ([`LaneAction::picture`](super::super::LaneAction::picture)): its strokes in
/// a box, drawn in the entry's ink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanePicture {
    size: [u8; 2],
    parts: &'static [PicturePart],
}

/// A stroke or a fill of a [LanePicture]; places and sizes in tenths of a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PicturePart {
    /// A thin line through the points.
    Line(&'static [PicturePoint]),
    /// The same, fainter: what stands behind.
    Faint(&'static [PicturePoint]),
    /// The same as dots.
    Dots(&'static [PicturePoint]),
    /// A thick line, as a heat map's cells.
    Bar(&'static [PicturePoint]),
    /// A thin line in the cursor's colour.
    Cursor(&'static [PicturePoint]),
    /// A circle round a centre with a radius.
    Ring(PicturePoint, i16),
    /// The same, filled.
    Dot(PicturePoint, i16),
    /// A filled rectangle from its top left with a size.
    Block(PicturePoint, [i16; 2]),
}

use PicturePart::{Bar, Block, Cursor, Dot, Dots, Faint, Line, Ring};

impl LanePicture {
    /// A line through samples.
    pub const LINE: Self = Self::new([22, 12], &[Line(&[[10, 90], [60, 30], [100, 80], [150, 20], [210, 70]])]);
    /// Marks at events.
    pub const MARKS: Self = Self::new(
        [22, 12],
        &[
            Line(&[[30, 20], [30, 100]]),
            Line(&[[80, 20], [80, 100]]),
            Line(&[[110, 20], [110, 100]]),
            Line(&[[180, 20], [180, 100]]),
        ],
    );
    /// Bands of states.
    pub const BANDS: Self = Self::new(
        [22, 12],
        &[
            Line(&[[10, 30], [90, 30], [90, 90], [10, 90], [10, 30]]),
            Block([120, 30], [90, 60]),
        ],
    );
    /// Icons in a row.
    pub const ICONS: Self = Self::new(
        [22, 12],
        &[
            Ring([40, 60], 30),
            Line(&[[40, 60], [60, 40]]),
            Ring([160, 60], 30),
            Line(&[[160, 60], [160, 30]]),
        ],
    );
    /// Three axes with a nose.
    pub const TURN: Self = Self::new(
        [16, 16],
        &[
            Line(&[[60, 100], [60, 20]]),
            Line(&[[35, 20], [85, 20]]),
            Line(&[[60, 100], [140, 130]]),
            Line(&[[110, 145], [140, 130], [120, 100]]),
            Faint(&[[60, 100], [20, 135]]),
        ],
    );
    /// The cells of a heat map.
    pub const HEAT: Self = Self::new(
        [22, 12],
        &[
            Bar(&[[20, 20], [50, 20]]),
            Bar(&[[80, 20], [110, 20]]),
            Bar(&[[140, 20], [200, 20]]),
            Bar(&[[20, 60], [80, 60]]),
            Bar(&[[110, 60], [140, 60]]),
            Bar(&[[170, 60], [200, 60]]),
            Bar(&[[20, 100], [50, 100]]),
            Bar(&[[80, 100], [140, 100]]),
        ],
    );
    /// Two lines, one over the other.
    pub const OVERLAID: Self = Self::new(
        [22, 12],
        &[
            Line(&[[10, 90], [70, 30], [140, 90], [210, 40]]),
            Faint(&[[10, 40], [80, 90], [140, 30], [210, 90]]),
        ],
    );
    /// Two lines, each in its lane.
    pub const STACKED: Self = Self::new(
        [22, 14],
        &[
            Line(&[[10, 45], [60, 15], [110, 45], [160, 15], [210, 45]]),
            Faint(&[[10, 125], [60, 95], [110, 125], [160, 95], [210, 125]]),
        ],
    );
    /// A spectrogram.
    pub const SPECTROGRAM: Self = Self::new(
        [22, 16],
        &[
            Bar(&[[20, 130], [50, 130]]),
            Bar(&[[80, 130], [110, 130]]),
            Bar(&[[140, 130], [200, 130]]),
            Bar(&[[20, 80], [80, 80]]),
            Bar(&[[110, 80], [140, 80]]),
            Bar(&[[170, 80], [200, 80]]),
            Bar(&[[20, 30], [50, 30]]),
            Bar(&[[80, 30], [140, 30]]),
        ],
    );
    /// A spectrum's bars.
    pub const SPECTRUM: Self = Self::new(
        [22, 16],
        &[
            Line(&[[10, 140], [210, 140]]),
            Line(&[[30, 140], [30, 90]]),
            Line(&[[70, 140], [70, 30]]),
            Line(&[[110, 140], [110, 100]]),
            Line(&[[150, 140], [150, 60]]),
            Line(&[[190, 140], [190, 120]]),
        ],
    );
    /// A burst in a line.
    pub const BURSTS: Self = Self::new(
        [22, 16],
        &[Line(&[
            [10, 80],
            [50, 80],
            [60, 20],
            [80, 140],
            [100, 50],
            [110, 100],
            [120, 80],
            [150, 80],
            [160, 40],
            [180, 120],
            [190, 80],
            [210, 80],
        ])],
    );
    /// One value against another.
    pub const XY: Self = Self::new(
        [22, 16],
        &[
            Line(&[[40, 10], [40, 140], [200, 140]]),
            Line(&[
                [70, 110],
                [78, 72],
                [98, 49],
                [122, 39],
                [146, 41],
                [160, 55],
                [160, 80],
                [147, 102],
                [130, 110],
                [114, 106],
                [104, 93],
                [104, 74],
                [120, 50],
            ]),
        ],
    );
    /// One line split in two.
    pub const SPLIT: Self = Self::new(
        [22, 16],
        &[
            Line(&[[10, 80], [70, 80]]),
            Line(&[[70, 80], [110, 30], [200, 30]]),
            Line(&[[70, 80], [110, 130], [200, 130]]),
        ],
    );
    /// Steps of a rate.
    pub const RATE: Self = Self::new(
        [22, 16],
        &[Line(&[
            [10, 140],
            [40, 140],
            [40, 90],
            [80, 90],
            [80, 40],
            [120, 40],
            [120, 100],
            [160, 100],
            [160, 70],
            [210, 70],
        ])],
    );
    /// A table.
    pub const TABLE: Self = Self::new(
        [22, 16],
        &[
            Line(&[[20, 20], [200, 20], [200, 140], [20, 140], [20, 20]]),
            Line(&[[20, 60], [200, 60]]),
            Line(&[[20, 100], [200, 100]]),
            Line(&[[80, 20], [80, 140]]),
        ],
    );
    /// A histogram.
    pub const HISTOGRAM: Self = Self::new(
        [22, 16],
        &[
            Line(&[[20, 140], [200, 140]]),
            Line(&[[40, 140], [40, 110]]),
            Line(&[[80, 140], [80, 60]]),
            Line(&[[120, 140], [120, 20]]),
            Line(&[[160, 140], [160, 80]]),
        ],
    );
    /// A funnel.
    pub const FILTER: Self = Self::new([22, 16], &[Line(&[[40, 20], [180, 20], [130, 80], [130, 130], [90, 145], [90, 80], [40, 20]])]);
    /// A comment's bubble.
    pub const COMMENT: Self = Self::new(
        [22, 16],
        &[Line(&[
            [30, 20],
            [190, 20],
            [190, 110],
            [100, 110],
            [60, 140],
            [60, 110],
            [30, 110],
            [30, 20],
        ])],
    );
    /// A rectangular window.
    pub const WINDOW_RECTANGULAR: Self = Self::new([22, 12], &[Line(&[[20, 110], [20, 20], [200, 20], [200, 110]])]);
    /// A Hann window.
    pub const WINDOW_HANN: Self = Self::new(
        [22, 12],
        &[Line(&[
            [10, 110],
            [35, 103],
            [54, 87],
            [68, 65],
            [80, 43],
            [93, 27],
            [110, 20],
            [127, 27],
            [140, 43],
            [152, 65],
            [166, 87],
            [185, 103],
            [210, 110],
        ])],
    );
    /// A Blackman-Harris window.
    pub const WINDOW_BLACKMAN_HARRIS: Self = Self::new(
        [22, 12],
        &[Line(&[
            [10, 110],
            [44, 103],
            [67, 87],
            [82, 65],
            [93, 43],
            [101, 27],
            [110, 20],
            [119, 27],
            [127, 43],
            [138, 65],
            [153, 87],
            [176, 103],
            [210, 110],
        ])],
    );
    /// A bin.
    pub const TRASH: Self = Self::new(
        [14, 14],
        &[
            Line(&[[25, 40], [115, 40]]),
            Line(&[[55, 40], [55, 23], [85, 23], [85, 40]]),
            Line(&[[37, 40], [43, 120], [97, 120], [103, 40]]),
        ],
    );
    /// Play.
    pub const PLAY: Self = Self::new([14, 14], &[Line(&[[40, 25], [110, 70], [40, 115], [40, 25]])]);
    /// A flask.
    pub const FLASK: Self = Self::new(
        [18, 16],
        &[
            Line(&[[70, 20], [110, 20]]),
            Line(&[[80, 20], [80, 60], [35, 135], [145, 135], [100, 60], [100, 20]]),
        ],
    );
    /// Icons over a line.
    pub(super) const BOTH: Self = Self::new(
        [22, 14],
        &[
            Ring([40, 34], 22),
            Ring([110, 34], 22),
            Ring([180, 34], 22),
            Line(&[[10, 120], [60, 90], [110, 120], [160, 90], [210, 110]]),
        ],
    );
    /// The letter A: picked for you.
    pub(super) const AUTO: Self = Self::new(
        [22, 12],
        &[
            Line(&[[40, 100], [70, 20], [100, 100]]),
            Line(&[[50, 74], [90, 74]]),
            Line(&[[130, 90], [160, 40], [200, 70]]),
        ],
    );
    /// Two samples and the cursor, the first one held.
    pub(super) const CURSOR_HELD: Self = Self::new(
        [30, 14],
        &[
            Dots(&[[40, 100], [220, 100]]),
            Dot([40, 100], 20),
            Ring([270, 30], 16),
            Cursor(&[[160, 0], [160, 140]]),
        ],
    );
    /// Two samples and the cursor on the line between them.
    pub(super) const CURSOR_BETWEEN: Self = Self::new(
        [30, 14],
        &[
            Line(&[[40, 100], [270, 30]]),
            Ring([40, 100], 16),
            Ring([270, 30], 16),
            Cursor(&[[160, 0], [160, 140]]),
            Dot([160, 64], 20),
        ],
    );
    /// Two samples and the cursor, both read.
    pub(super) const CURSOR_BOTH: Self = Self::new([30, 14], &[Dot([40, 100], 20), Dot([270, 30], 20), Cursor(&[[160, 0], [160, 140]])]);
    /// An arrow up.
    pub(super) const UP: Self = Self::new([12, 14], &[Line(&[[60, 130], [60, 20]]), Line(&[[25, 55], [60, 20], [95, 55]])]);
    /// An arrow down.
    pub(super) const DOWN: Self = Self::new([12, 14], &[Line(&[[60, 10], [60, 120]]), Line(&[[25, 85], [60, 120], [95, 85]])]);
    /// A pin.
    pub(super) const PIN: Self = Self::new(
        [14, 14],
        &[
            Line(&[[45, 15], [95, 15]]),
            Line(&[[55, 15], [55, 55], [35, 85], [105, 85], [85, 55], [85, 15]]),
            Line(&[[70, 85], [70, 130]]),
        ],
    );
    /// Two arrows onto one line.
    pub(super) const FOLD: Self = Self::new(
        [14, 14],
        &[
            Line(&[[20, 70], [120, 70]]),
            Line(&[[70, 12], [70, 48]]),
            Line(&[[53, 33], [70, 50], [87, 33]]),
            Line(&[[70, 128], [70, 92]]),
            Line(&[[53, 107], [70, 90], [87, 107]]),
        ],
    );
    /// An eye struck out.
    pub(super) const HIDE: Self = Self::new(
        [16, 14],
        &[
            Line(&[
                [15, 70],
                [17, 67],
                [23, 59],
                [32, 49],
                [45, 39],
                [61, 31],
                [80, 28],
                [99, 31],
                [115, 39],
                [128, 49],
                [137, 59],
                [143, 67],
                [145, 70],
                [143, 73],
                [137, 81],
                [128, 91],
                [115, 101],
                [99, 109],
                [80, 112],
                [61, 109],
                [45, 101],
                [32, 91],
                [23, 81],
                [17, 73],
                [15, 70],
                [15, 70],
            ]),
            Line(&[[25, 125], [135, 15]]),
        ],
    );
    /// An eye.
    pub(super) const SHOW: Self = Self::new(
        [16, 14],
        &[
            Line(&[
                [15, 70],
                [17, 67],
                [23, 59],
                [32, 49],
                [45, 39],
                [61, 31],
                [80, 28],
                [99, 31],
                [115, 39],
                [128, 49],
                [137, 59],
                [143, 67],
                [145, 70],
                [143, 73],
                [137, 81],
                [128, 91],
                [115, 101],
                [99, 109],
                [80, 112],
                [61, 109],
                [45, 101],
                [32, 91],
                [23, 81],
                [17, 73],
                [15, 70],
                [15, 70],
            ]),
            Ring([80, 70], 18),
        ],
    );
    /// A lock.
    pub(super) const LOCK: Self = Self::new(
        [14, 14],
        &[
            Line(&[[25, 60], [115, 60], [115, 125], [25, 125], [25, 60]]),
            Line(&[
                [45, 60],
                [45, 40],
                [49, 26],
                [58, 18],
                [70, 15],
                [82, 18],
                [91, 26],
                [95, 40],
                [95, 60],
            ]),
        ],
    );
    /// Two edges and the way between them.
    pub(super) const SIZE: Self = Self::new(
        [14, 14],
        &[
            Line(&[[20, 20], [120, 20]]),
            Line(&[[20, 120], [120, 120]]),
            Line(&[[70, 40], [70, 100]]),
            Line(&[[53, 55], [70, 38], [87, 55]]),
            Line(&[[53, 85], [70, 102], [87, 85]]),
        ],
    );
    /// A count that goes up by one.
    pub(super) const COUNTERS: Self = Self::new(
        [14, 14],
        &[
            Line(&[[20, 120], [45, 120], [45, 90], [70, 90], [70, 60], [95, 60], [95, 30], [120, 30]]),
            Faint(&[[20, 20], [20, 60]]),
            Faint(&[[10, 40], [30, 40]]),
        ],
    );
    /// A value axis that stands on zero.
    pub(super) const WITH_ZERO: Self = Self::new(
        [14, 14],
        &[
            Line(&[[20, 120], [120, 120]]),
            Faint(&[[20, 20], [120, 20]]),
            Line(&[[70, 105], [70, 32]]),
            Line(&[[50, 50], [70, 30], [90, 50]]),
        ],
    );
    /// A value axis with zero in its middle.
    pub(super) const SYMMETRIC: Self = Self::new(
        [14, 14],
        &[
            Line(&[[20, 70], [120, 70]]),
            Faint(&[[20, 20], [120, 20]]),
            Faint(&[[20, 120], [120, 120]]),
            Line(&[[70, 35], [70, 105]]),
            Line(&[[50, 50], [70, 30], [90, 50]]),
            Line(&[[50, 90], [70, 110], [90, 90]]),
        ],
    );

    /// A picture of `parts` in a box of `size`, width and height in points: 22 by 16 for a tile, 22 by 12 for a choice.
    pub const fn new(size: [u8; 2], parts: &'static [PicturePart]) -> Self {
        Self { size, parts }
    }

    /// It for the menu's parts, the cursor drawn in `cursor`.
    pub(super) fn picture(self, cursor: Color32) -> Picture {
        let [w, h] = self.size.map(f32::from);
        Picture::painted(vec2(w, h), move |painter, rect, ink| self.paint(painter, rect, (ink, cursor)))
    }

    fn paint(self, painter: &Painter, rect: Rect, (ink, cursor): (Color32, Color32)) {
        let pt = |v: i16| f32::from(v) / 10.0;
        let at = |[x, y]: PicturePoint| rect.min + vec2(pt(x), pt(y));
        let line = |points: &[PicturePoint]| -> Vec<Pos2> { points.iter().copied().map(at).collect() };
        let thin = Stroke::new(STROKE_PX, ink);
        for part in self.parts {
            painter.add(match *part {
                Line(p) => Shape::line(line(p), thin),
                Faint(p) => Shape::line(line(p), Stroke::new(STROKE_PX, ink.gamma_multiply(FAINT))),
                Dots(p) => Shape::Vec(Shape::dotted_line(&line(p), ink, DOTTED_STEP_PX, DOTTED_PX)),
                Bar(p) => Shape::line(line(p), Stroke::new(BAR_PX, ink)),
                Cursor(p) => Shape::line(line(p), Stroke::new(STROKE_PX, cursor)),
                Ring(c, r) => Shape::circle_stroke(at(c), pt(r), thin),
                Dot(c, r) => Shape::circle_filled(at(c), pt(r), ink),
                Block(p, [w, h]) => Shape::rect_filled(Rect::from_min_size(at(p), vec2(pt(w), pt(h))), 1.0, ink),
            });
        }
    }
}
