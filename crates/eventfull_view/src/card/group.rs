//! The card over a group of items (TL-55, Q265): how many it holds of each kind, the most first; of one kind, how far
//! apart they are, or the strongest and the weakest.
//!
//! What a read of a part of the group cannot know for sure says "at least" or "at most".

use eventfull_time::{Clock, TickSpan};

use super::{Mark, Tone};
use crate::amount::item_rate;
use crate::decode::{Group, GroupKind};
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
                ..Self::default()
            };
        }
        Self {
            title,
            key: kinds_text(group),
            time,
            kinds: rows(group),
            ..Self::default()
        }
    }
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

/// The rows of the kinds of `group`: those with errors always, then the most first, the others counted in the last one.
fn rows(group: &Group) -> Vec<KindRow> {
    let mut named: Vec<&GroupKind> = group.kinds.iter().filter(|k| !k.name.is_empty()).collect();
    let folded = named.len() < group.kinds.len() || named.len() > GROUP_KINDS_MAX;
    // the kinds are in order of their counts, and both sorts keep it
    named.sort_by_key(|k| k.severity != Severity::Error);
    named.truncate(GROUP_KINDS_MAX - usize::from(folded));
    named.sort_by_key(|k| core::cmp::Reverse(k.count));
    let others = || group.kinds.iter().filter(|k| !named.iter().any(|n| core::ptr::eq(*n, *k)));
    let rest: u64 = others().map(|k| k.count).sum();
    let worst = others().map(|k| k.severity).max().unwrap_or(Severity::Normal);
    let longest = named.iter().map(|k| k.count).chain([rest]).max().unwrap_or(1).max(1);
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
            count: format!("{}{}", at_least(group), group_digits(count)),
            // at most 1000: no count is above the longest
            fill_permille: u16::try_from(u128::from(count) * 1000 / u128::from(longest)).unwrap_or(1000),
        }
    };
    let mark = |k: &GroupKind| k.category.map_or(Mark::None, Mark::Category);
    let named = named.iter().map(|k| row(&k.name, mark(k), k.severity, k.count));
    named.chain((rest > 0).then(|| row(OTHER, Mark::None, worst, rest))).collect()
}

/// How often the items of `group` come: their count over the time from the first start to the last.
fn rate(group: &Group, clock: &Clock) -> Option<String> {
    let (first, last) = group.starts?;
    item_rate(clock, group.count.checked_sub(1)?, i128::from(last.0) - i128::from(first.0))
}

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
                name: "strongest",
                value: bound("at least", &strongest.value),
                unit: strongest.unit.clone(),
            },
            GroupField {
                name: "weakest",
                value: bound("at most", &weakest.value),
                unit: weakest.unit.clone(),
            },
        ];
    }
    let length = |ticks: i128| {
        let text = duration_on(clock, ticks).brief().to_string();
        // a length of two units keeps its first in the value: "3 min 20" and "s"
        match text.rsplit_once(' ') {
            Some((value, unit)) => (value.to_owned(), unit.to_owned()),
            None => (text, String::new()),
        }
    };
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
        Some(g) if g.least == g.most && !part => vec![field("gap", None, g.least.into())],
        gaps => {
            let least = gaps.map(|g| field("least gap", Some("at most"), g.least.into()));
            let most = gaps.map(|g| field("most gap", Some("at least"), g.most.into()));
            least.into_iter().chain(mean.map(|m| field("mean gap", None, m))).chain(most).collect()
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
