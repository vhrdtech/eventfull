//! What a series lane's card says of the pointer's tick (TL-350): the value there, a row per channel where there are
//! several, the least, mean and most of the samples under a point zoomed out, and the level a line of bits holds.

use eventfull_store::{LayerStretch, PieceSources};
use eventfull_time::{Tick, TickSpan};

use super::cursor::{self, CursorSample};
use super::{Column, LaneDigits, SeriesChains, SeriesLane, SeriesLaneError, SeriesLaneInput, SeriesTrack};
use super::{chain_of, column_width, edges, parts_of, through, value_name};
use crate::group_digits;
use crate::lane_card::{LaneCard, LaneNumber, LanePart, LaneRow, LaneTime, LaneValue};
use crate::time_text::duration_on;

/// What stands for a level that is not known, or is no one level.
const DASH: &str = "\u{2013}";
/// The levels of a line whose point covers samples of both.
const BOTH: &str = "low \u{2026} high";
/// Lines of bits one row of a card holds.
const BITS_MAX: usize = 12;
/// Digits of a duty in percent.
const DUTY_DIGITS: u8 = 3;

/// What a lane's card says of the pointer's tick, whichever of its channels the pointer is on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Pointed {
    /// The pointer's tick, on the axis' clock.
    tick: Tick,
    /// What a point covers, where one covers many samples.
    beside: Option<String>,
    /// The samples under the pointer's point, zoomed out.
    samples: Option<u64>,
    /// How far the value is from the cursor's: of a lane of one channel.
    since_cursor: Option<String>,
    /// A row per channel.
    rows: Vec<LaneRow>,
    /// Where each channel's line lies across the lane.
    lines: Vec<Option<f64>>,
    /// Each channel's level on a lane of bits; empty on another lane.
    levels: Vec<Held>,
}

/// The level a line of bits holds under the pointer.
#[derive(Debug, Clone, PartialEq, Default)]
struct Held {
    /// The line is set there.
    set: bool,
    /// From when to when; none where its ends are not found near or the lane is on another clock.
    span: Option<TickSpan>,
    /// The period and the duty of a line that repeats.
    repeats: Option<[LaneNumber; 2]>,
}

/// What the card of the lane `out` says at `out.hover`, `zoomed_out` where the lane draws envelopes; None without a
/// pointer over data.
pub(super) fn pointed<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    (track, input): (&SeriesTrack, &SeriesLaneInput<'_>),
    zoomed_out: bool,
    out: &SeriesLane,
) -> Result<Option<Pointed>, SeriesLaneError> {
    let Some(hover) = &out.hover else { return Ok(None) };
    let Some(t) = through::track_tick(input, hover.tick) else {
        return Ok(None);
    };
    let (at, ls) = cursor::locate(track, t.0, input.end.map(|e| e.0));
    let mut p = Pointed {
        tick: hover.tick,
        beside: None,
        samples: None,
        since_cursor: None,
        rows: Vec::new(),
        lines: Vec::new(),
        levels: Vec::new(),
    };
    let reads = &out.scratch.at_pointer;
    let channels = (track.channels, parts_of(track.element));
    let name = |c: usize| match reads.len() {
        1 => String::new(),
        _ => value_name(c, channels, input.names.get(c).map(String::as_str)).to_string(),
    };
    if out.digital {
        bits(chains, (track, input), (at, ls, hover.along, zoomed_out), out, &mut p)?;
        for (c, row) in p.rows.iter_mut().enumerate() {
            row.name = name(c);
            row.channel = Some(c);
        }
        return Ok(Some(p));
    }
    for (c, r) in reads.iter().enumerate() {
        let Some((digits, mean_digits)) = r.digits else { continue };
        let column = zoomed_out.then(|| column_at(out, c, hover.along)).flatten();
        let number = |d: LaneDigits, v: Option<f64>| d.number(v, input.unit).value;
        let value = match column {
            Some(m) => LaneValue::Spread {
                least: number(digits, Some(m.min)),
                mean: number(mean_digits, Some(m.mean)),
                most: number(digits, Some(m.max)),
            },
            None => LaneValue::One(number(digits, r.value)),
        };
        if let Some(m) = column.filter(|_| p.samples.is_none()) {
            p.samples = Some(m.last.saturating_sub(m.first) + 1);
            p.beside = ls.and_then(|ls| a_point(input, ls, m.first..m.last.saturating_add(1)));
        }
        p.rows.push(LaneRow {
            name: name(c),
            value,
            unit: digits.unit_alone(input.unit).to_string(),
            channel: Some(c),
            ..LaneRow::default()
        });
        let map = out.scratch.maps.get(c).or_else(|| out.scratch.maps.first());
        let line = column.map(|m| m.mean).or(r.value);
        p.lines.push(map.zip(line).map(|(m, v)| m.across(v)).filter(|a| a.is_finite()));
    }
    p.since_cursor = since_cursor(input, out, p.samples.is_some());
    Ok(Some(p))
}

/// What the card of the graph `out` of one number of a track's items says at `out.hover`; None without a pointer over
/// data.
pub(super) fn pointed_item(input: &SeriesLaneInput<'_>, zoomed_out: bool, out: &SeriesLane) -> Option<Pointed> {
    let hover = out.hover.as_ref()?;
    let r = out.scratch.at_pointer.first()?;
    let (digits, mean_digits) = r.digits?;
    let column = zoomed_out.then(|| column_at(out, 0, hover.along)).flatten();
    let number = |d: LaneDigits, v: Option<f64>| d.number(v, input.unit).value;
    let value = match column {
        Some(m) => LaneValue::Spread {
            least: number(digits, Some(m.min)),
            mean: number(mean_digits, Some(m.mean)),
            most: number(digits, Some(m.max)),
        },
        None => LaneValue::One(number(digits, r.value)),
    };
    let line = column.map(|m| m.mean).or(r.value);
    let across = out.scratch.maps.first().zip(line).map(|(m, v)| m.across(v)).filter(|a| a.is_finite());
    Some(Pointed {
        tick: hover.tick,
        beside: None,
        samples: column.map(|m| m.last.saturating_sub(m.first) + 1),
        since_cursor: since_cursor(input, out, column.is_some()),
        rows: vec![LaneRow {
            value,
            unit: digits.unit_alone(input.unit).to_string(),
            channel: Some(0),
            ..LaneRow::default()
        }],
        lines: vec![across],
        levels: Vec::new(),
    })
}

/// How far a lane of one channel's value at the pointer is from its value at the cursor: "+0.112 A". None zoomed out,
/// for an angle that wraps, and without a cursor over data.
fn since_cursor(input: &SeriesLaneInput<'_>, out: &SeriesLane, zoomed_out: bool) -> Option<String> {
    let ([here], [there]) = (out.scratch.at_pointer.as_slice(), out.scratch.at_cursor.as_slice()) else {
        return None;
    };
    if zoomed_out || input.wrap.is_some() || out.cursor.is_none() {
        return None;
    }
    let far = here.value? - there.value?;
    let digits = here.digits?.0;
    let text = digits.tick_shown(far, input.unit).to_string();
    // a distance under the last digit has no side
    let shows = digits.number(Some(far), input.unit).value.contains(|c: char| ('1'..='9').contains(&c));
    Some(if far > 0.0 && shows { format!("+{text}") } else { text })
}

/// The column of channel `c`'s envelope at `along`.
fn column_at(out: &SeriesLane, c: usize, along: f64) -> Option<Column> {
    let columns = out.envelopes.iter().filter(|e| e.channel == c).flat_map(|e| out.columns_of(e));
    let nearest = columns.min_by(|a, b| (a.along - along).abs().total_cmp(&(b.along - along).abs()))?;
    #[expect(clippy::cast_precision_loss, reason = "a column's samples")]
    let wide_px = (nearest.last.saturating_sub(nearest.first) + 1) as f64 / out.samples_per_px;
    ((nearest.along - along).abs() <= wide_px / 2.0 + 1.0).then_some(*nearest)
}

/// How long `samples` of stretch `ls` last, as a card says it of a point: "204.8 ms a point".
fn a_point(input: &SeriesLaneInput<'_>, ls: &LayerStretch, samples: std::ops::Range<u64>) -> Option<String> {
    let (a, b) = (ls.tick(samples.start)?, ls.tick(samples.end)?);
    Some(format!("{} a point", duration_on(input.clock, i128::from(b) - i128::from(a))))
}

/// The level of each line of bits at the pointer, `along` the axis, sample `at` of stretch `ls`, into `p`. Where a
/// point covers samples of both levels it says both.
fn bits<P: PieceSources, C: SeriesChains<P> + ?Sized>(
    chains: &C,
    (track, input): (&SeriesTrack, &SeriesLaneInput<'_>),
    (at, ls, along, zoomed_out): (CursorSample, Option<&LayerStretch>, f64, bool),
    out: &SeriesLane,
    p: &mut Pointed,
) -> Result<(), SeriesLaneError> {
    let sample = match at {
        CursorSample::Exact(i) | CursorSample::Past(i) | CursorSample::Between(i, _) => Some(i),
        CursorSample::NoData => None,
    };
    let here = ls.zip(sample);
    let found = match here {
        Some((ls, i)) => edges::levels(chain_of(chains, ls.source)?, (track, ls), i)?,
        None => Vec::new(),
    };
    for (c, r) in out.scratch.at_pointer.iter().enumerate() {
        let set = r.value.is_some_and(|v| v != 0.0);
        let mixed = zoomed_out && out.bits.iter().any(|b| b.channel == c && b.mixed && (b.along0..b.along1).contains(&along));
        let level = found.get(c).copied().flatten().filter(|_| !mixed && input.map.is_none());
        let held = level.zip(ls).map_or_else(Held::default, |(level, ls)| held(input, ls, level, set));
        let word = match r.value {
            None => DASH,
            Some(_) if mixed => BOTH,
            Some(_) if set => "high",
            Some(_) => "low",
        };
        if let Some((ls, i)) = here.filter(|_| mixed && p.beside.is_none()) {
            p.beside = a_point(input, ls, i..i.saturating_add(column_width(out.samples_per_px).get()));
        }
        p.levels.push(Held { set, ..held });
        p.rows.push(LaneRow { value: LaneValue::One(word.to_owned()), ..LaneRow::default() });
    }
    Ok(())
}

/// What the card says of `level` of a line of bits in stretch `ls`, `set` or clear.
fn held(input: &SeriesLaneInput<'_>, ls: &LayerStretch, level: edges::Level, set: bool) -> Held {
    let tick = |i: u64| ls.tick(i);
    let span = tick(level.from).zip(tick(level.to)).and_then(|(a, b)| TickSpan::new(Tick(a), Tick(b)));
    let repeats = level.repeats_at.and_then(|end| {
        let period = duration_on(input.clock, i128::from(tick(end)?) - i128::from(tick(level.from)?));
        let high = if set { level.to - level.from } else { end - level.to };
        #[expect(clippy::cast_precision_loss, reason = "a share of a period's samples")]
        let duty = 100.0 * high as f64 / (end - level.from) as f64;
        let duty = LaneDigits::of_value(duty, DUTY_DIGITS, "").value_text(duty, "");
        Some([LaneNumber::length(period), LaneNumber { value: duty, unit: "%".to_owned() }])
    });
    Held { set, span, repeats }
}

impl Pointed {
    /// The card with the pointer on channel `at`, None where the channels share the lane.
    fn card(&self, at: Option<usize>) -> LaneCard {
        let card = LaneCard {
            time: LaneTime::At(self.tick),
            beside: self.beside.clone(),
            since_cursor: self.since_cursor.clone(),
            ..LaneCard::default()
        };
        if !self.levels.is_empty() {
            return self.bits(card, at.unwrap_or(0));
        }
        if let ([row], None) = (self.rows.as_slice(), self.samples) {
            let LaneValue::One(value) = &row.value else { return card };
            let key = LaneNumber { value: value.clone(), unit: row.unit.clone() };
            return LaneCard { key: Some(key), ..card };
        }
        if let ([row], Some(samples)) = (self.rows.as_slice(), self.samples) {
            let LaneValue::Spread { least, mean, most } = &row.value else {
                return card;
            };
            let one = |name: &str, value: &String| LaneRow::one(name, LaneNumber { value: value.clone(), unit: row.unit.clone() });
            let key = LaneNumber {
                value: group_digits(samples),
                unit: if samples == 1 { "sample" } else { "samples" }.to_owned(),
            };
            return LaneCard { key: Some(key), ..card }.with_rows(vec![one("most", most), one("mean", mean), one("least", least)], 0);
        }
        let pointed = |r: &LaneRow| at.is_some() && r.channel == at;
        let rows = self.rows.iter().map(|r| LaneRow { pointed: pointed(r), ..r.clone() }).collect();
        card.with_rows(rows, at.unwrap_or(0))
    }

    /// The card of a lane of bits with the pointer on line `at`: its level leads, the others follow in one row.
    fn bits(&self, mut card: LaneCard, at: usize) -> LaneCard {
        let (Some(held), Some(row)) = (self.levels.get(at), self.rows.get(at)) else {
            return card;
        };
        let LaneValue::One(word) = &row.value else { return card };
        card.title.clone_from(&row.name);
        card.channel = at;
        card.key = Some(LaneNumber { value: word.clone(), unit: String::new() });
        if let Some(span) = held.span {
            card.time = LaneTime::From(span);
            card.beside = None;
        }
        let mut rows = Vec::new();
        if let Some([period, duty]) = &held.repeats {
            rows.push(LaneRow::one("period", period.clone()));
            rows.push(LaneRow::one("duty", duty.clone()));
        }
        if self.rows.len() > 1 {
            let from = (at + 1).saturating_sub(BITS_MAX);
            let shown = from..(from + BITS_MAX).min(self.rows.len());
            let name = |c: usize| self.rows.get(c).map_or("", |r| r.name.as_str());
            let level = |c: usize| match (self.rows.get(c).map(|r| &r.value), self.levels.get(c)) {
                (Some(LaneValue::One(word)), _) if word == DASH || word == BOTH => DASH,
                (_, Some(held)) if held.set => "1",
                _ => "0",
            };
            let levels: Vec<&str> = shown.clone().map(level).collect();
            let names = format!("{} \u{2026} {}", name(shown.start), name(shown.end - 1));
            rows.push(LaneRow::one(names, LaneNumber { value: levels.join(" "), unit: String::new() }));
        }
        card.with_rows(rows, 0)
    }
}

impl SeriesLane {
    /// What the lane's card says with the pointer `across` points across it, [SeriesLaneInput::hover] along it; None
    /// without a pointer over the lane's data. The title names the line of bits the pointer is on, else nothing.
    pub fn card(&self, across: f64) -> Option<LaneCard> {
        Some(self.pointed.as_ref()?.card(self.channel_at(across)))
    }

    /// The card's part for a lane it shares with other tracks, this one's called `name`.
    pub fn card_part(&self, name: &str, across: f64) -> Option<LanePart> {
        let p = self.pointed.as_ref()?;
        let gaps = p.lines.iter().enumerate().filter_map(|(i, l)| Some((i, (l.as_ref()? - across).abs())));
        let nearest = gaps.min_by(|a, b| a.1.total_cmp(&b.1));
        let row = |(i, r): (usize, &LaneRow)| LaneRow { pointed: nearest.is_some_and(|(n, _)| n == i), ..r.clone() };
        Some(LanePart {
            name: name.to_owned(),
            card: self.card(across)?,
            rows: p.rows.iter().enumerate().map(row).collect(),
            gap: nearest.map_or(f64::INFINITY, |(_, gap)| gap),
        })
    }

    /// The lowest and the highest value ticked on the row `across` points across, or nearest to it, as written there:
    /// "\u{2212}250", "250 mm". None where that row is too thin for ticks.
    pub fn scale_ends(&self, across: f64) -> Option<(&str, &str)> {
        let row = self.row_at(across)?;
        let map = self.scratch.maps.get(row)?;
        let end = |at: f64| {
            let ticks = self.ticks_of(self.lanes.get(row)?).iter().map(|t| (t.across, self.text(t.text)));
            let named = ticks.filter(|(_, text)| !text.is_empty());
            named.min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs())).map(|(_, text)| text)
        };
        Some((end(map.across_lo())?, end(map.across_hi())?))
    }

    /// The name of the row `across` points across, or nearest to it; None where the lane has one.
    pub fn row_name(&self, across: f64) -> Option<&str> {
        self.name(self.lanes.get(self.row_at(across)?)?)
    }

    /// The channel whose lane lies `across` points across, or nearest to it; None where the channels share one lane.
    fn channel_at(&self, across: f64) -> Option<usize> {
        let nearest = self.lanes.get(self.row_at(across)?)?;
        (self.lanes.len() > 1).then_some(nearest.channels.start)
    }

    /// The index of the row `across` points across, or nearest to it.
    fn row_at(&self, across: f64) -> Option<usize> {
        let gap = |l: &super::Lane| (l.across0 - across).max(across - l.across1).max(0.0);
        let rows = self.lanes.iter().enumerate();
        rows.min_by(|(_, a), (_, b)| gap(a).total_cmp(&gap(b))).map(|(i, _)| i)
    }
}
