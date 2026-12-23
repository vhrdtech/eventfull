//! A card's rows: what a tooltip and an info window show of an item or a track, as one shape (TL-144).
//!
//! A card has a title, a line under it and rows of name and value in groups under headings. A row's value may carry a
//! unit, drawn dimmer, and a [Mark]: the colour of the item's category beside it, or a bar of its size. A
//! [Tooltip](crate::decode::Tooltip) holds an item's rows in a kept buffer, a [Sheet](crate::sheet::Sheet) a track's
//! as strings; both read out as [Row]s, and `eventfull_timeline`'s card draws them.
//!
//! A [QuickCard] is what a tooltip over one item says at a glance (TL-55): at most [CARD_LINES_MAX] short lines in one
//! order, a line without content left out. [QuickCard::lines] reads them out.

use std::fmt;

use eventfull_time::{Tick, TickSpan};

/// What a row shows beside its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    /// Nothing.
    #[default]
    None,
    /// A swatch of colour category `n` (TL-40), the value in its colour: a frame type, a message.
    Category(u8),
    /// A bar filled to `fill_permille` thousandths of its length: a size against [size_fill_permille]'s scale.
    Bar {
        /// How much of the bar is filled, 0 to 1000.
        fill_permille: u16,
    },
}

/// One row of a card, as read out of a [Tooltip](crate::decode::Tooltip) or a [Sheet](crate::sheet::Sheet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    /// The heading of the group this row starts; None for a row that goes on the group before it.
    pub heading: Option<&'a str>,
    /// Its name, drawn dimmed.
    pub name: &'a str,
    /// Its value.
    pub value: &'a str,
    /// The value's unit, drawn dimmer after it; empty for none.
    pub unit: &'a str,
    /// What it shows beside its value.
    pub mark: Mark,
}

/// Fields a [QuickCard] shows at most.
pub const CARD_FIELDS_MAX: usize = 3;
/// Lines a [QuickCard]'s text wraps to at most.
pub const CARD_TEXT_LINES_MAX: usize = 4;
/// Lines a [QuickCard] takes at most: title, time, distance, its text wrapped, foot.
pub const CARD_LINES_MAX: usize = CARD_TEXT_LINES_MAX + 4;

/// How a key value reads: an outcome's colour beside its word, never the colour alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// In ink.
    #[default]
    Plain,
    /// In the warning colour.
    Warn,
    /// In the error colour.
    Error,
}

/// The value at the right of a [QuickCard]'s title: a size, a level, an outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyValue<'a> {
    /// The value.
    pub value: &'a str,
    /// Its unit; empty for none.
    pub unit: &'a str,
    /// How it reads.
    pub tone: Tone,
}

/// The item of the same kind before the one a card is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastOfKind<'a> {
    /// The kind, as people name it: `0x123`.
    pub kind: &'a str,
    /// Where it shows: its start, or its frame's presentation tick.
    pub at: Tick,
}

/// A card's last line: a key and what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Foot<'a> {
    /// The key's name, or a press: `P`, `click`.
    pub key: &'a str,
    /// What it shows or does.
    pub shows: &'a str,
}

/// A tooltip over one item as data (TL-55): what each line says, before any time is written.
///
/// [TooltipItem::quick](crate::decode::TooltipItem::quick) fills the title, key value, text and fields from the
/// decoder's rows; who shows the card adds the times and the foot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QuickCard<'a> {
    /// The mark before the title, in the item's colour.
    pub mark: Mark,
    /// What it is.
    pub title: &'a str,
    /// The value at the title's right.
    pub key: Option<KeyValue<'a>>,
    /// When it starts and ends; an instant has no duration.
    pub time: Option<TickSpan>,
    /// The cursor, which the start's distance is measured from.
    pub cursor: Option<Tick>,
    /// The last item of the same kind, which the start's distance is measured from.
    pub last: Option<LastOfKind<'a>>,
    /// A text, wrapped to at most [CARD_TEXT_LINES_MAX] lines in the fields' place.
    pub text: Option<&'a str>,
    /// Its fields, the decoder's main ones first, without headings.
    pub fields: [Option<Row<'a>>; CARD_FIELDS_MAX],
    /// The last line.
    pub foot: Option<Foot<'a>>,
}

/// One line of a [QuickCard]; its [Text](Self::Text) wraps to several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardLine<'a> {
    /// The mark, what it is, and at the right its key value.
    Title(Mark, &'a str, Option<KeyValue<'a>>),
    /// The start, and at the right the duration.
    Time(TickSpan),
    /// How far `start` is from the cursor and from the last item of its kind: one of the two at least.
    Distance {
        /// The item's start.
        start: Tick,
        /// The cursor.
        cursor: Option<Tick>,
        /// The last item of its kind.
        last: Option<LastOfKind<'a>>,
    },
    /// A text in the fields' place.
    Text(&'a str),
    /// A field.
    Field(Row<'a>),
    /// A key and what it shows.
    Foot(Foot<'a>),
}

impl<'a> QuickCard<'a> {
    /// Its lines in the one order every card has: title, time, distance, the text or else the fields, foot. A line
    /// without content is left out.
    pub fn lines(&self) -> impl Iterator<Item = CardLine<'a>> + use<'a> {
        let Self { mark, title, key, time, cursor, last, text, fields, foot } = *self;
        let measured = cursor.is_some() || last.is_some();
        let distance = time.filter(|_| measured).map(|t| CardLine::Distance { start: t.start(), cursor, last });
        let fields = fields.into_iter().flatten().filter(move |_| text.is_none());
        core::iter::once(CardLine::Title(mark, title, key))
            .chain(time.map(CardLine::Time))
            .chain(distance)
            .chain(text.map(CardLine::Text))
            .chain(fields.map(CardLine::Field))
            .chain(foot.map(CardLine::Foot))
    }
}

/// Bits of the largest size a size bar fills: 16 MiB.
const SIZE_BAR_BITS_MAX: u32 = 24;

/// How much of a size bar `bytes` fills, in thousandths: a step per doubling, from 1 byte to 16 MiB, so a 12 kB
/// keyframe stands out from its 2 kB predicted frames.
pub fn size_fill_permille(bytes: u64) -> u16 {
    let bits = bytes.bit_width().min(SIZE_BAR_BITS_MAX);
    // at most 1000 by the min above
    u16::try_from(bits * 1000 / SIZE_BAR_BITS_MAX).unwrap_or(1000)
}

/// A size in bytes as a value and its unit: `916 B`, `12.3 kB`, `4.1 MB`, `2.0 GB`, rounded down to a tenth; or to
/// significant digits ([Size::value_to]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size(pub u64);

impl Size {
    /// Its unit: `B`, `kB`, `MB` or `GB`.
    pub fn unit(self) -> &'static str {
        self.scale().0
    }

    /// Its value without the unit, written by [fmt::Display] as `12.3`: rounded down to a tenth.
    pub fn value(self) -> SizeValue {
        SizeValue { size: self, digits: None }
    }

    /// Its value without the unit to `digits` significant digits, a lane's (TL-45), rounded down: with 3, `12.3`,
    /// `4.19`; with 4, `12.34`. Bytes, and the digits left of the point, are written whole.
    pub fn value_to(self, digits: u8) -> SizeValue {
        SizeValue { size: self, digits: Some(digits) }
    }

    /// Its unit, the bytes in one and their decimal digits.
    fn scale(self) -> (&'static str, u64, u32) {
        match self.0 {
            0..1_000 => ("B", 1, 0),
            1_000..1_000_000 => ("kB", 1_000, 3),
            1_000_000..1_000_000_000 => ("MB", 1_000_000, 6),
            _ => ("GB", 1_000_000_000, 9),
        }
    }
}

impl fmt::Display for Size {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.value(), self.unit())
    }
}

/// A [Size]'s value without its unit: to a tenth, or to significant digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeValue {
    size: Size,
    /// Significant digits; None for a tenth.
    digits: Option<u8>,
}

impl fmt::Display for SizeValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let n = self.size.0;
        let (_, one, places) = self.size.scale();
        let whole = n / one;
        let decimals = match self.digits {
            _ if places == 0 => 0,
            None => 1,
            Some(d) => u32::from(d).saturating_sub(whole.checked_ilog10().map_or(1, |l| l + 1)).min(places),
        };
        if decimals == 0 {
            return write!(f, "{whole}");
        }
        let part = (n % one) / 10u64.pow(places - decimals);
        write!(f, "{whole}.{part:0w$}", w = decimals as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field named `name`.
    fn field(name: &str) -> Row<'_> {
        Row { heading: None, name, value: "1", unit: "", mark: Mark::None }
    }

    /// TL-55: a card with everything has its lines in the one order, a text in the fields' place, eight at most.
    #[test]
    fn a_full_card_reads_in_one_order() {
        let key = Some(KeyValue { value: "8", unit: "B", tone: Tone::Plain });
        let time = TickSpan::new(Tick(100), Tick(118)).expect("ordered");
        let last = Some(LastOfKind { kind: "0x123", at: Tick(90) });
        let foot = Foot { key: "P", shows: "flags" };
        let card = QuickCard {
            mark: Mark::Category(1),
            title: "0x123",
            key,
            time: Some(time),
            cursor: Some(Tick(40)),
            last,
            text: None,
            fields: [Some(field("speed")), Some(field("torque")), Some(field("data"))],
            foot: Some(foot),
        };
        let head = [
            CardLine::Title(Mark::Category(1), "0x123", key),
            CardLine::Time(time),
            CardLine::Distance { start: Tick(100), cursor: Some(Tick(40)), last },
        ];
        let fields = ["speed", "torque", "data"].map(|n| CardLine::Field(field(n)));
        let foot = [CardLine::Foot(foot)];
        assert_eq!(card.lines().collect::<Vec<_>>(), [&head[..], &fields[..], &foot[..]].concat());
        let texted = QuickCard { text: Some("motor stalled"), ..card };
        assert_eq!(
            texted.lines().collect::<Vec<_>>(),
            [&head[..], &[CardLine::Text("motor stalled")], &foot[..]].concat(),
            "a text takes the fields' place"
        );
        assert_eq!(texted.lines().count() - 1 + CARD_TEXT_LINES_MAX, CARD_LINES_MAX, "its text wrapped, the most lines");
        assert!(card.lines().count() <= CARD_LINES_MAX, "fields take fewer");
    }

    /// TL-55: a line without content is left out; a distance needs a time and something to measure from.
    #[test]
    fn a_card_leaves_out_lines_without_content() {
        let bare = QuickCard { title: "0x123", ..QuickCard::default() };
        let title = CardLine::Title(Mark::None, "0x123", None);
        assert_eq!(bare.lines().collect::<Vec<_>>(), [title]);
        let at = TickSpan::new(Tick(5), Tick(5)).expect("an instant");
        let timed = QuickCard { time: Some(at), ..bare };
        assert_eq!(timed.lines().collect::<Vec<_>>(), [title, CardLine::Time(at)], "nothing to measure from");
        let untimed = QuickCard { cursor: Some(Tick(3)), ..bare };
        assert_eq!(untimed.lines().collect::<Vec<_>>(), [title], "nothing to measure");
        let far = QuickCard { cursor: Some(Tick(3)), ..timed };
        let distance = CardLine::Distance { start: Tick(5), cursor: Some(Tick(3)), last: None };
        assert_eq!(far.lines().last(), Some(distance), "from the cursor alone");
    }

    #[test]
    fn sizes_read_in_their_unit_rounded_down() {
        let shown: Vec<String> = [916, 12_345, 4_199_999, 2_000_000_000].map(|n| Size(n).to_string()).to_vec();
        assert_eq!(shown, ["916 B", "12.3 kB", "4.1 MB", "2.0 GB"]);
        assert_eq!((Size(12_345).value().to_string(), Size(12_345).unit()), ("12.3".to_owned(), "kB"));
    }

    /// TL-45: a size takes a lane's significant digits, rounded down; bytes and whole units stay whole.
    #[test]
    fn sizes_read_to_a_lanes_digits() {
        let to = |n: u64, d: u8| Size(n).value_to(d).to_string();
        assert_eq!([to(916, 3), to(12_345, 3), to(4_199_999, 3), to(2_000_000_000, 3)], ["916", "12.3", "4.19", "2.00"]);
        assert_eq!([to(12_345, 4), to(12_345, 9), to(123_456, 2), to(999, 1)], ["12.34", "12.345", "123", "999"]);
        assert_eq!(to(1_234_567_890_123, 3), "1234", "a size past a thousand GB is whole GB");
    }

    #[test]
    fn a_size_bar_steps_per_doubling_and_stops_full() {
        assert_eq!(size_fill_permille(0), 0);
        assert!(size_fill_permille(12_000) > size_fill_permille(2_000), "a keyframe's bar is longer");
        assert_eq!(size_fill_permille(1 << 24), 1000);
        assert_eq!(size_fill_permille(u64::MAX), 1000);
    }
}
