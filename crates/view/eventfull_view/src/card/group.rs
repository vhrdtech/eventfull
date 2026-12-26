//! The card over a group of items (TL-55, Q265): how many it holds of each kind, the most first; of one kind, how far
//! apart they are, or the strongest and the weakest.
//!
//! What a read of a part of the group cannot know for sure says "at least" or "at most".

use std::collections::{BTreeMap, BTreeSet};

use eventfull_time::{Clock, TickSpan};

use super::text::apart;
use super::{Mark, Tone};
use crate::amount::item_rate;
use crate::decode::{Group, GroupKind, SummaryRow};
use crate::digits::group_digits;
use crate::events::Severity;
use crate::time_text::duration_on;

/// Rows of kinds a group's card shows at most: those past them are counted together in the last one.
pub const GROUP_KINDS_MAX: usize = 4;

/// The row that counts the items without a kind and the kinds without a row.
const OTHER: &str = "other";

/// A kind in a group's card, with a bar of its share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindRow {
    /// The kind, an error or a warning in words after it: "0x7E8, error".
    pub name: String,
    /// The kind's colour.
    pub mark: Mark,
    /// The error's or the warning's colour.
    pub tone: Tone,
    /// How many items: "24", or "at least 24".
    pub count: String,
    /// How long its bar is beside the longest one's, 0 to 1000.
    pub fill_permille: u16,
}

/// A line of a group's card about all its items: its longest gap, its strongest item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupField {
    /// What it is.
    pub name: &'static str,
    /// Its value.
    pub value: String,
    /// The value's unit; empty for none.
    pub unit: String,
}

/// What the card over a group of items says, besides the item nearest the pointer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GroupCard {
    /// How many items it holds, and of what where all are of one kind: "38 items", "412 × burst".
    pub title: String,
    /// The colour of its one kind.
    pub mark: Mark,
    /// How many kinds, or how often the items of one kind come.
    pub key: String,
    /// From its first item's start to its latest end.
    pub time: Option<TickSpan>,
    /// Its kinds; empty for a group of one.
    pub kinds: Vec<KindRow>,
    /// The gaps or the levels of a group of one kind.
    pub fields: Vec<GroupField>,
    /// What the decoder says of the items together, of the whole group also where the card tells a part (TL-375).
    pub summary: Vec<SummaryRow>,
    /// The whole group, where the card tells the part of it at the pointer ([Self::lit]).
    pub whole: Option<WholeGroup>,
    /// How far the item nearest the pointer is, where none is in its reach: "3.2 ms earlier"; empty where one is.
    pub far: String,
}

/// The group a card tells a part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WholeGroup {
    /// How many items it holds and how long it is: "of 1 274 in 3 min 32 s".
    pub says: String,
    /// From its first item's start to its latest end.
    pub time: Option<TickSpan>,
}

impl GroupCard {
    /// The card of `group`, its ticks on `clock`.
    pub fn of(group: &Group, clock: &Clock) -> Self {
        let count = group_digits(group.count);
        let time = group.span;
        if let [one] = group.kinds.as_slice()
            && (group.complete() || one.name.is_empty())
            && one.severity == Severity::Normal
        {
            let title = if one.name.is_empty() {
                format!("{count} items")
            } else {
                format!("{count} \u{d7} {}", one.name)
            };
            return Self {
                title,
                mark: one.category.filter(|_| !one.name.is_empty()).map_or(Mark::None, Mark::Category),
                key: rate(group, clock).unwrap_or_default(),
                time,
                kinds: Vec::new(),
                fields: fields(group, clock),
                summary: group.summary.clone(),
                ..Self::default()
            };
        }
        let title = format!("{count} items");
        if group.kinds.is_empty() {
            let key = rate(group, clock).unwrap_or_default();
            return Self {
                title,
                key,
                time,
                fields: fields(group, clock),
                summary: group.summary.clone(),
                ..Self::default()
            };
        }
        Self {
            title,
            key: kinds_text(group),
            time,
            kinds: rows(&group.kinds, at_least(group), |k| k.count),
            summary: group.summary.clone(),
            ..Self::default()
        }
    }

    /// The card of `part`, the items of `whole` at the pointer, the ticks of both on `clock` (TL-55).
    ///
    /// Its rows are those of the whole group in their order, with the part's counts, 0 too, and a value missing is a
    /// dash: moving over the group changes what the rows say, not which there are.
    pub fn lit(part: &Group, whole: &Group, clock: &Clock) -> Self {
        let counts: BTreeMap<(&str, Severity), u64> = part.kinds.iter().map(|k| ((k.name.as_str(), k.severity), k.count)).collect();
        let mut kinds: Vec<GroupKind> = whole.kinds.clone();
        // a kind past what was read of the whole group: known by the part alone
        let known: BTreeSet<_> = whole.kinds.iter().map(|k| (k.name.as_str(), k.severity)).collect();
        let new = part.kinds.iter().filter(|k| !known.contains(&(k.name.as_str(), k.severity)));
        kinds.extend(new.map(|k| GroupKind { count: 0, ..k.clone() }));
        let count = group_digits(part.count);
        let one = match kinds.as_slice() {
            [] => Some(None),
            [k] if k.severity == Severity::Normal && (whole.complete() || k.name.is_empty()) => Some(Some(k)),
            _ => None,
        };
        let named = one.flatten().filter(|k| !k.name.is_empty());
        let long = whole.span.map(|t| i128::from(t.end().0) - i128::from(t.start().0)).filter(|long| *long > 0);
        let long = long.map_or_else(String::new, |long| format!(" in {}", duration_on(clock, long).brief()));
        Self {
            title: named.map_or_else(|| format!("{count} items"), |k| format!("{count} \u{d7} {}", k.name)),
            mark: named.and_then(|k| k.category).map_or(Mark::None, Mark::Category),
            key: rate(part, clock).unwrap_or_default(),
            time: part.span,
            kinds: if one.is_some() {
                Vec::new()
            } else {
                rows(&kinds, at_least(part), |k| counts.get(&(k.name.as_str(), k.severity)).copied().unwrap_or(0))
            },
            fields: if one.is_some() {
                lit_fields(part, whole, clock)
            } else {
                Vec::new()
            },
            whole: Some(WholeGroup {
                says: format!("of {}{long}", group_digits(whole.count)),
                time: whole.span,
            }),
            // of the whole group: an answer for each move of the pointer would come too late
            summary: whole.summary.clone(),
            far: String::new(),
        }
    }

    /// Says that no item is in the pointer's reach, the stretch `reach`, and that the nearest starts or ends `ticks` of
    /// `clock` from the pointer, before it where negative.
    pub fn set_far(&mut self, reach: Option<TickSpan>, (clock, ticks): (&Clock, i64)) {
        self.time = reach;
        let side = if ticks < 0 { "earlier" } else { "later" };
        self.far = format!("{} {side}", duration_on(clock, i128::from(ticks.unsigned_abs())).brief());
    }
}

/// The fields of `part`, a dash for each that `whole` has and it lacks: as many rows wherever the pointer is.
fn lit_fields(part: &Group, whole: &Group, clock: &Clock) -> Vec<GroupField> {
    let own = fields(part, clock);
    let names: &[&'static str] = if matches!(fields(whole, clock).as_slice(), [f, ..] if f.name == STRONGEST) {
        &[STRONGEST, WEAKEST]
    } else {
        &[LEAST_GAP, MEAN_GAP, MOST_GAP]
    };
    let even = own.iter().find(|f| f.name == GAP);
    let row = |name: &'static str| {
        let of = own.iter().find(|f| f.name == name).or(even);
        let (value, unit) = of.map_or_else(|| ("\u{2013}".to_owned(), String::new()), |f| (f.value.clone(), f.unit.clone()));
        GroupField { name, value, unit }
    };
    names.iter().map(|name| row(name)).collect()
}

/// "at least " before what only a part of `group` was read for.
fn at_least(group: &Group) -> &'static str {
    if group.complete() { "" } else { "at least " }
}

/// How many kinds `group` has: "3 kinds", "at least 3 kinds".
fn kinds_text(group: &Group) -> String {
    let mut names: Vec<&str> = group.kinds.iter().map(|k| k.name.as_str()).filter(|n| !n.is_empty()).collect();
    names.sort_unstable();
    names.dedup();
    match names.len() {
        0 => String::new(),
        n => format!("{}{} kind{}", at_least(group), group_digits(n as u64), if n == 1 { "" } else { "s" }),
    }
}

/// The rows of `kinds`: those with errors always, then the most first, the others in the last one. Each tells what
/// `counted` says of its kind, after `at_least`.
fn rows(kinds: &[GroupKind], at_least: &str, counted: impl Fn(&GroupKind) -> u64) -> Vec<KindRow> {
    let mut named: Vec<&GroupKind> = kinds.iter().filter(|k| !k.name.is_empty()).collect();
    let folded = named.len() < kinds.len() || named.len() > GROUP_KINDS_MAX;
    // the kinds are in order of their counts, and both sorts keep it
    named.sort_by_key(|k| k.severity != Severity::Error);
    named.truncate(GROUP_KINDS_MAX - usize::from(folded));
    named.sort_by_key(|k| core::cmp::Reverse(k.count));
    let others = || kinds.iter().filter(|k| !named.iter().any(|n| core::ptr::eq(*n, *k)));
    let rest: u64 = others().map(&counted).sum();
    let worst = others().map(|k| k.severity).max().unwrap_or(Severity::Normal);
    let longest = named.iter().map(|k| counted(k)).chain([rest]).max().unwrap_or(1).max(1);
    let row = |name: &str, mark: Mark, severity: Severity, count: u64| {
        let (said, tone) = match severity {
            Severity::Normal => ("", Tone::Plain),
            Severity::Warning => (", warning", Tone::Warn),
            Severity::Error => (", error", Tone::Error),
        };
        KindRow {
            name: format!("{name}{said}"),
            mark,
            tone,
            count: format!("{at_least}{}", group_digits(count)),
            // at most 1000: no count is above the longest; 0 only for none
            fill_permille: u16::try_from((u128::from(count) * 1000 / u128::from(longest)).max(u128::from(count.min(1)))).unwrap_or(1000),
        }
    };
    let mark = |k: &GroupKind| k.category.map_or(Mark::None, Mark::Category);
    let named = named.iter().map(|k| row(&k.name, mark(k), k.severity, counted(k)));
    named.chain(folded.then(|| row(OTHER, Mark::None, worst, rest))).collect()
}

/// How often the items of `group` come: their count over the time from the first start to the last.
fn rate(group: &Group, clock: &Clock) -> Option<String> {
    let (first, last) = group.starts?;
    item_rate(clock, group.count.checked_sub(1)?, i128::from(last.0) - i128::from(first.0))
}

/// The names of [fields].
const STRONGEST: &str = "strongest";
const WEAKEST: &str = "weakest";
const GAP: &str = "gap";
const LEAST_GAP: &str = "least gap";
const MEAN_GAP: &str = "mean gap";
const MOST_GAP: &str = "most gap";

/// The strongest and the weakest item of `group`, else the least, the mean and the most gap between its items.
fn fields(group: &Group, clock: &Clock) -> Vec<GroupField> {
    let part = !group.complete();
    let bound = |word: &str, text: &str| if part { format!("{word} {text}") } else { text.to_owned() };
    if let [Some(strongest), Some(weakest)] = &group.levels
        && !strongest.value.is_empty()
        && !weakest.value.is_empty()
    {
        return vec![
            GroupField {
                name: STRONGEST,
                value: bound("at least", &strongest.value),
                unit: strongest.unit.clone(),
            },
            GroupField {
                name: WEAKEST,
                value: bound("at most", &weakest.value),
                unit: weakest.unit.clone(),
            },
        ];
    }
    let length = |ticks: i128| apart(duration_on(clock, ticks).brief().to_string());
    let field = |name, bounded: Option<&str>, ticks: i128| {
        let (value, unit) = length(ticks);
        GroupField {
            name,
            value: bounded.map_or_else(|| value.clone(), |word| bound(word, &value)),
            unit,
        }
    };
    let intervals = i128::from(group.count.saturating_sub(1));
    let mean = group.starts.filter(|_| intervals > 0).map(|(first, last)| {
        // a tick is far under the digits a mean is written to
        (i128::from(last.0) - i128::from(first.0)) / intervals
    });
    match group.gaps {
        Some(g) if g.least == g.most && !part => vec![field(GAP, None, g.least.into())],
        gaps => {
            let least = gaps.map(|g| field(LEAST_GAP, Some("at most"), g.least.into()));
            let most = gaps.map(|g| field(MOST_GAP, Some("at least"), g.most.into()));
            least.into_iter().chain(mean.map(|m| field(MEAN_GAP, None, m))).chain(most).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::{ClockKey, ClockOrigin, Rate, Tick};
    use exact_units::Magnitude;

    use super::*;
    use crate::decode::Gaps;

    /// A clock of microseconds.
    fn clock() -> Clock {
        let rate = Rate::new(Magnitude::ratio(1_000_000, 1));
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "t".to_owned()).expect("a clock")
    }

    fn kind(name: &str, severity: Severity, count: u64) -> GroupKind {
        GroupKind { name: name.to_owned(), severity, count, category: Some(2) }
    }

    /// A group of `count` items of `kinds`, all read, 10 ms from the first start to the last.
    fn group(count: u64, kinds: Vec<GroupKind>) -> Group {
        Group {
            count,
            read: count,
            span: TickSpan::new(Tick(0), Tick(10_000)),
            starts: Some((Tick(0), Tick(10_000))),
            kinds,
            ..Group::default()
        }
    }

    fn said(card: &GroupCard) -> Vec<(&str, &str)> {
        card.kinds.iter().map(|k| (k.name.as_str(), k.count.as_str())).collect()
    }

    /// Q265: a group of several kinds counts each, the most first, a bar for its share.
    #[test]
    fn a_group_of_several_kinds_counts_each() {
        let kinds = vec![
            kind("0x0A0", Severity::Normal, 24),
            kind("0x123", Severity::Normal, 12),
            kind("0x123", Severity::Error, 2),
        ];
        let card = GroupCard::of(&group(38, kinds), &clock());
        assert_eq!((card.title.as_str(), card.key.as_str()), ("38 items", "2 kinds"), "a kind with errors is one kind");
        assert_eq!(said(&card), [("0x0A0", "24"), ("0x123", "12"), ("0x123, error", "2")]);
        assert_eq!(card.kinds.iter().map(|k| k.fill_permille).collect::<Vec<_>>(), [1000, 500, 83]);
        assert_eq!(card.kinds.iter().map(|k| k.tone).collect::<Vec<_>>(), [Tone::Plain, Tone::Plain, Tone::Error]);
        assert!(card.fields.is_empty(), "no gaps between items of different kinds");
    }

    /// Q265: a kind with errors has its row however few it holds; what has none is counted together, nothing is lost.
    #[test]
    fn a_kind_with_errors_is_always_listed() {
        let mut kinds: Vec<GroupKind> = ["a", "b", "c", "d", "e"]
            .into_iter()
            .zip((3..8).rev())
            .map(|(n, c)| kind(n, Severity::Normal, c))
            .collect();
        kinds.push(kind("", Severity::Normal, 2));
        kinds.push(kind("f", Severity::Error, 1));
        let card = GroupCard::of(&group(28, kinds), &clock());
        assert_eq!(said(&card), [("a", "7"), ("b", "6"), ("f, error", "1"), ("other", "14")]);
        assert_eq!(card.key, "6 kinds");
        let failing: Vec<GroupKind> = ["a", "b", "c", "d", "e"].map(|n| kind(n, Severity::Error, 1)).to_vec();
        let card = GroupCard::of(&group(5, failing), &clock());
        assert_eq!(said(&card).last(), Some(&("other, error", "2")), "errors without a row are told too");
    }

    /// Q265: counts of a part of the group say so.
    #[test]
    fn a_group_read_in_part_says_at_least() {
        let part = Group { read: 40, ..group(9_000, vec![kind("a", Severity::Normal, 40)]) };
        let card = GroupCard::of(&part, &clock());
        assert_eq!((card.title.as_str(), card.key.as_str()), ("9\u{2009}000 items", "at least 1 kind"));
        assert_eq!(said(&card), [("a", "at least 40")]);
    }

    fn values(card: &GroupCard) -> Vec<String> {
        card.fields.iter().map(|f| format!("{} {}{}", f.name, f.value, f.unit)).collect()
    }

    /// The part at the pointer has the whole group's rows in their order, whatever it holds itself (TL-55).
    #[test]
    fn a_part_keeps_the_rows_of_the_whole_group() {
        let normal = |name, n| kind(name, Severity::Normal, n);
        let whole = group(1_274, vec![normal("a", 900), normal("b", 300), normal("c", 70), kind("d", Severity::Error, 4)]);
        let part = group(30, vec![normal("c", 20), normal("a", 10)]);
        let card = GroupCard::lit(&part, &whole, &clock());
        assert_eq!((card.title.as_str(), card.key.as_str()), ("30 items", "2.9 kHz"), "its own count and rate");
        assert_eq!(said(&card), [("a", "10"), ("b", "0"), ("c", "20"), ("d, error", "0")]);
        assert_eq!(card.kinds.iter().map(|k| k.fill_permille).collect::<Vec<_>>(), [500, 0, 1000, 0]);
        assert_eq!(card.whole.expect("the group").says, "of 1\u{2009}274 in 10 ms");
        let none = GroupCard::lit(&Group::default(), &whole, &clock());
        assert_eq!(said(&none), [("a", "0"), ("b", "0"), ("c", "0"), ("d, error", "0")]);
    }

    /// Of one kind, the part has the same fields everywhere: a dash where it has no gap to tell (TL-55).
    #[test]
    fn a_part_of_one_kind_keeps_its_fields() {
        let gaps = |least, most| Some(Gaps { least, most });
        let whole = Group {
            gaps: gaps(100, 900),
            ..group(500, vec![kind("edge", Severity::Normal, 500)])
        };
        let part = |n: u64, gaps| Group { gaps, ..group(n, vec![kind("edge", Severity::Normal, n)]) };
        let card = GroupCard::lit(&part(11, gaps(1_000, 1_000)), &whole, &clock());
        assert_eq!((card.title.as_str(), card.key.as_str()), ("11 \u{d7} edge", "1 kHz"));
        assert_eq!(values(&card), ["least gap 1ms", "mean gap 1ms", "most gap 1ms"]);
        let mut empty = GroupCard::lit(&Group::default(), &whole, &clock());
        assert_eq!(empty.title, "0 \u{d7} edge");
        assert_eq!(values(&empty), ["least gap \u{2013}", "mean gap \u{2013}", "most gap \u{2013}"]);
        empty.set_far(None, (&clock(), -2_500));
        assert_eq!(empty.far, "2.5 ms earlier");
    }

    /// Q265: a group of one kind says how often its items come and how far apart they are.
    #[test]
    fn a_group_of_one_kind_says_its_rate_and_gaps() {
        let gaps = Some(Gaps { least: 150, most: 2_500 });
        let one = Group { gaps, ..group(11, vec![kind("edge", Severity::Normal, 11)]) };
        let card = GroupCard::of(&one, &clock());
        assert_eq!((card.title.as_str(), card.key.as_str(), card.mark), ("11 \u{d7} edge", "1 kHz", Mark::Category(2)));
        let fields = |c: &GroupCard| c.fields.iter().map(|f| format!("{}|{}|{}", f.name, f.value, f.unit)).collect::<Vec<_>>();
        assert_eq!(fields(&card), ["least gap|150|\u{b5}s", "mean gap|1|ms", "most gap|2.5|ms"]);
        let even = Group { gaps: Some(Gaps { least: 1_000, most: 1_000 }), ..one.clone() };
        assert_eq!(fields(&GroupCard::of(&even, &clock())), ["gap|1|ms"], "one gap for all");
        let part = Group { read: 5, kinds: vec![kind("", Severity::Normal, 5)], ..one };
        let card = GroupCard::of(&part, &clock());
        assert_eq!(card.title, "11 items", "without a kind");
        assert_eq!(fields(&card), ["least gap|at most 150|\u{b5}s", "mean gap|1|ms", "most gap|at least 2.5|ms"]);
    }
}
