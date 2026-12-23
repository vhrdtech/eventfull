//! What the card over a lane of values says (TL-350): a series, a digital line, a heat map, a histogram over time.
//!
//! The value under the pointer stands beside the title, a row per channel where there are several, and the least, mean
//! and most under a point where many samples share it. A layout writes the texts; the widget adds what it alone knows:
//! the track's name, its colours and the cursor.

use eventfull_time::{Tick, TickSpan};

use crate::colour::{Axis, LaneColour, LaneHue};
use crate::time_text::TimeText;

/// Rows a card shows at most; it says how many there are in all where there are more.
pub const LANE_ROWS_MAX: usize = 4;

/// The card over a lane of values.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneCard {
    /// The track's name, and the channel's where the card is about one of several.
    pub title: String,
    /// The value the card is about, at the title's right; its number may be empty and leave a unit alone.
    pub key: Option<LaneNumber>,
    /// The channel the card is about; the first where its rows are of several.
    pub channel: usize,
    /// That channel's colour, before the title; none where each row has its own.
    pub colour: Option<LaneColour>,
    /// When.
    pub time: LaneTime,
    /// At the time's right: what a point covers, or how wide a cell or a window is.
    pub beside: Option<String>,
    /// The cursor, which the time's distance is measured from.
    pub cursor: Option<Tick>,
    /// How far the value is from the one at the cursor, with its sign and unit.
    pub since_cursor: Option<String>,
    /// The rows shown.
    pub rows: Vec<LaneRow>,
    /// The rows there are, [Self::rows] among them.
    pub rows_all: usize,
}

/// A number and its unit, each as the lane writes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaneNumber {
    /// The number; a dash for none. Spaces before it keep it as wide as the lane's others.
    pub value: String,
    /// The unit with its prefix; empty for none.
    pub unit: String,
}

/// When a lane's card is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaneTime {
    /// No time.
    #[default]
    None,
    /// A point in time, written as finely as the screen tells two apart.
    At(Tick),
    /// From a start written in full, with how long it lasts.
    From(TickSpan),
}

impl LaneTime {
    /// The point or the start.
    pub fn start(self) -> Option<Tick> {
        match self {
            Self::None => None,
            Self::At(t) => Some(t),
            Self::From(span) => Some(span.start()),
        }
    }
}

/// A row of a lane's card.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneRow {
    /// Its name: a channel's, or what the number is.
    pub name: String,
    /// Its value.
    pub value: LaneValue,
    /// The unit of its value, with its prefix; empty for none.
    pub unit: String,
    /// The channel it is of; none for a row about the whole card.
    pub channel: Option<usize>,
    /// The channel's colour.
    pub colour: Option<LaneColour>,
    /// The pointer is on this row's line, one of several drawn beside each other.
    pub pointed: bool,
}

/// What a row of a lane's card says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaneValue {
    /// One number or word.
    One(String),
    /// The values of the samples under a point.
    Spread {
        /// The least.
        least: String,
        /// The mean.
        mean: String,
        /// The most.
        most: String,
    },
}

impl Default for LaneValue {
    fn default() -> Self {
        Self::One(String::new())
    }
}

/// One of several tracks drawn in one lane, for their card ([LaneCard::together]).
#[derive(Debug, Clone, PartialEq)]
pub struct LanePart {
    /// The track's name.
    pub name: String,
    /// Its card alone.
    pub card: LaneCard,
    /// A row per channel, the one whose line is nearest the pointer marked.
    pub rows: Vec<LaneRow>,
    /// How far its line is from the pointer across the lane, in points.
    pub gap: f64,
}

impl LaneNumber {
    /// A length of time: its number and unit apart, or whole where it has two units.
    pub fn length(length: TimeText) -> Self {
        let text = length.to_string();
        match text.split_once(' ') {
            Some((value, unit)) if !unit.contains(' ') => Self { value: value.to_owned(), unit: unit.to_owned() },
            _ => Self { value: text, unit: String::new() },
        }
    }
}

impl LaneRow {
    /// A row `name` of one number with its unit.
    pub fn one(name: impl Into<String>, number: LaneNumber) -> Self {
        Self {
            name: name.into(),
            value: LaneValue::One(number.value),
            unit: number.unit,
            ..Self::default()
        }
    }
}

impl LaneCard {
    /// Names the card after `track`, the channel it is about after it.
    #[must_use]
    pub fn titled(mut self, track: &str) -> Self {
        self.title = match self.title.as_str() {
            "" => track.to_owned(),
            channel => format!("{track} {channel}"),
        };
        self
    }

    /// Gives the card the lane's colour `hue`: its rows each their channel's, where they are of channels that name
    /// `axes`, else the card itself.
    #[must_use]
    pub fn coloured(mut self, hue: Option<LaneHue>, axes: &[Option<Axis>]) -> Self {
        let Some(hue) = hue else { return self };
        colour_rows(&mut self.rows, hue, axes);
        if self.rows.iter().all(|r| r.channel.is_none()) {
            self.colour = Some(hue.channel(self.channel, axes));
        }
        self
    }

    /// The card with the cursor at `cursor`.
    #[must_use]
    pub fn from_cursor(mut self, cursor: Option<Tick>) -> Self {
        self.cursor = cursor;
        self
    }

    /// One card of the tracks of `parts` drawn in one lane, None for none. Its rows keep the order of `parts` and each its
    /// own unit; the line nearest the pointer gives the time and has the only mark.
    pub fn together(mut parts: Vec<LanePart>) -> Option<Self> {
        if parts.len() < 2 {
            return parts.pop().map(|p| p.card);
        }
        let (nearest, _) = parts.iter().enumerate().min_by(|(_, a), (_, b)| a.gap.total_cmp(&b.gap))?;
        let title = parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ");
        let (time, beside, cursor) = parts.get(nearest).map(|p| (p.card.time, p.card.beside.clone(), p.card.cursor))?;
        let rows: Vec<LaneRow> = parts
            .into_iter()
            .enumerate()
            .flat_map(|(i, p)| {
                let name = p.name;
                p.rows.into_iter().map(move |r| LaneRow {
                    name: match r.name.as_str() {
                        "" => name.clone(),
                        channel => format!("{name} {channel}"),
                    },
                    pointed: r.pointed && i == nearest,
                    ..r
                })
            })
            .collect();
        let at = rows.iter().position(|r| r.pointed).unwrap_or(0);
        Some(Self { title, time, beside, cursor, ..Self::default() }.with_rows(rows, at))
    }

    /// The card with `rows`, at most [LANE_ROWS_MAX] of them, row `at` among them. More are shown a page at a time, so the
    /// rows stand still while `at` stays on one.
    #[must_use]
    pub fn with_rows(mut self, rows: Vec<LaneRow>, at: usize) -> Self {
        self.rows_all = rows.len();
        let page = at / LANE_ROWS_MAX * LANE_ROWS_MAX;
        let from = page.min(rows.len().saturating_sub(LANE_ROWS_MAX));
        self.rows = rows.into_iter().skip(from).take(LANE_ROWS_MAX).collect();
        self
    }
}

/// Gives each row of a channel its colour in `hue`, the lane's channels naming `axes`.
pub fn colour_rows(rows: &mut [LaneRow], hue: LaneHue, axes: &[Option<Axis>]) {
    for r in rows {
        r.colour = r.channel.map(|c| hue.channel(c, axes));
    }
}

#[cfg(test)]
mod tests {
    use super::{LANE_ROWS_MAX, LaneCard, LaneNumber, LanePart, LaneRow};

    fn rows(n: usize) -> Vec<LaneRow> {
        (0..n).map(|i| LaneRow::one(i.to_string(), LaneNumber::default())).collect()
    }

    /// A card of many channels keeps the pointer's row and says how many there are.
    #[test]
    fn many_rows_keep_the_one_pointed_at() {
        let names = |c: &LaneCard| c.rows.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        let first = LaneCard::default().with_rows(rows(12), 0);
        assert_eq!(names(&first), ["0", "1", "2", "3"]);
        let last = LaneCard::default().with_rows(rows(12), 11);
        assert_eq!(names(&last), ["8", "9", "10", "11"]);
        assert_eq!((last.rows.len(), last.rows_all), (LANE_ROWS_MAX, 12));
    }

    /// The rows stand still while the pointer goes over those of one page.
    #[test]
    fn a_page_of_rows_stands_still() {
        let first = |at| LaneCard::default().with_rows(rows(12), at).rows.first().map(|r| r.name.clone());
        assert_eq!([4, 5, 6, 7].map(first), [(); 4].map(|()| Some("4".to_owned())));
    }

    /// The tracks of one lane keep their order whichever line the pointer is near; only that one is marked and gives the
    /// time.
    #[test]
    fn tracks_together_keep_their_order() {
        let part = |name: &str, gap: f64| LanePart {
            name: name.to_owned(),
            card: LaneCard { beside: Some(name.to_owned()), ..LaneCard::default() },
            rows: vec![LaneRow { pointed: true, ..LaneRow::one("", LaneNumber::default()) }],
            gap,
        };
        for (gaps, near) in [([1.0, 9.0], "a"), ([9.0, 1.0], "b")] {
            let c = LaneCard::together(vec![part("a", gaps[0]), part("b", gaps[1])]).expect("a card");
            let names: Vec<&str> = c.rows.iter().map(|r| r.name.as_str()).collect();
            assert_eq!((c.title.as_str(), names), ("a, b", vec!["a", "b"]), "{near} nearest");
            let marked: Vec<&str> = c.rows.iter().filter(|r| r.pointed).map(|r| r.name.as_str()).collect();
            assert_eq!((marked, c.beside.as_deref()), (vec![near], Some(near)));
        }
    }

    /// A card about one channel of several names both.
    #[test]
    fn the_title_names_the_channel_after_its_track() {
        let of = |title: &str| LaneCard { title: title.to_owned(), ..LaneCard::default() }.titled("port.a").title;
        assert_eq!([of(""), of("D1")], ["port.a", "port.a D1"]);
    }
}
