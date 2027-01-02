//! What the calls of keep rules (CORE-277) make of a run: its rules, kept stretches, holes and counts.

use std::collections::{BTreeMap, BTreeSet};
use std::string::String;
use std::vec::Vec;

use exact_units::Bytes;

use crate::entry::{CallOwned, EntryRef, FactRef};
use crate::ids::{RunId, TrackId};
use crate::keep::{
    AroundWhat, DROPPED_SPANS_MAX, DropWhyOwned, DroppedOwned, DroppedSpan, HeldInMemory, HoldKept, HoleOwned, InMemory, JUDGES_MAX,
    JudgeMarksOwned, KEEP_MARGIN_MAX, KEEP_NAME_BYTES_MAX, KEEP_RULES_MAX, KEEP_WHY_BYTES_MAX, KEPT_SPANS_MAX, KEPT_STRETCHES_MAX,
    KeepOnDisk, KeepRefusal, KeepRule, KeepRuleFrom, KeepSetting, KeptNowOwned, KeptSpan, KeptStretchOwned, MarkOfJudgeOwned,
    NOT_KEPT_COUNTS_MAX, NamedByOwned, NotKeptCountOwned, NotKeptOwned, NotKeptWhy, NotOnDisk, OnHungJudge, OnKeptFull, RuleSince,
    SetKeepRule,
};
use crate::keep_holes::{HoleAt, Holes, joined};
use crate::keep_overview::{OVERVIEW_PARTS_MAX, OverviewChangeOwned, OverviewPartOwned};
use crate::model::{Applied, ProjectModel, RunState};
use crate::project::{Missing, Refusal, UserRefusal};
use crate::slots::{JudgesSlotOwned, KeepRulesSlotOwned, NotKeptSlotOwned, OverviewKey, RunTrackKey, SlotKey, SlotOwned};
use eventfull_time::{Tick, TickSpan};

/// What keep rules did to a run ([SetKeepRule]): empty for a run whose tracks never had one.
///
/// What went is in order and apart by item number alone; stretches without an item, which have the number of the next one, are
/// apart by their ticks. Nothing here promises an order of ticks: holes may overlap in time,
/// and a hole does not say that no item at its ticks is left. For an ordered track its writer gives spans in order of tick
/// that follow each other, which makes both true there. Late items, in a backfill run, have neither.
///
/// So this state alone never says that a kept stretch holds nothing any more: late items at its ticks may be left. A writer that
/// needs the place of one ([KEPT_STRETCHES_MAX]) looks at the late items it holds too, and names the one that
/// gives way ([KeptStretch::instead_of](crate::KeptStretch::instead_of)). Without a name the oldest by the ticks alone goes, and
/// a late item kept by it with it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeepState {
    /// The rules of each track that data still there may be under, oldest first: the last is in force. None for a track
    /// without a rule.
    pub rules: BTreeMap<TrackId, Vec<RuleSince>>,
    /// The kept stretches, those let go too, by the entry that named them.
    pub kept: BTreeMap<FactRef, KeptNowOwned>,
    /// What is gone of each track.
    pub holes: BTreeMap<TrackId, Holes>,
    /// What was asked for and not kept of each track.
    pub not_kept: BTreeMap<TrackId, Vec<NotKeptCountOwned>>,
    /// How far the judges of each track got when it was last written down. None for a track without one.
    pub judges: BTreeMap<TrackId, Vec<MarkOfJudgeOwned>>,
    /// The overview of what is gone of each track, its parts by their first item. None for a track without one.
    pub overviews: BTreeMap<TrackId, BTreeMap<u64, OverviewPartOwned>>,
    /// What of each track is held in memory only. None for a track whose data is all in files, or in a project that is itself
    /// in memory.
    pub in_memory: BTreeMap<TrackId, InMemory>,
}

impl KeepState {
    /// Whether no call of keep rules changed the run.
    pub fn is_empty(&self) -> bool {
        let nothing_gone = self.holes.is_empty() && self.not_kept.is_empty();
        let nothing_gone = nothing_gone && self.overviews.is_empty();
        self.rules.is_empty() && self.kept.is_empty() && nothing_gone && self.judges.is_empty() && self.in_memory.is_empty()
    }

    /// The rule of `track` in force.
    pub fn rule(&self, track: TrackId) -> Option<&RuleSince> {
        self.rules.get(&track)?.last()
    }

    /// The rules item `number` of `track` is under, the one it was recorded under first: it goes only when each of them
    /// lets it go. None for an item recorded before any rule, or before the rule was last turned on.
    pub fn rules_over(&self, track: TrackId, number: u64) -> &[RuleSince] {
        let rules = self.rules.get(&track).map_or(&[][..], Vec::as_slice);
        let first = rules.iter().rposition(|r| r.next.is_some_and(|n| n <= number));
        first.and_then(|i| rules.get(i..)).unwrap_or_default()
    }

    /// The ticks of `track` held by kept stretches, in order, those that touch joined.
    pub fn held(&self, track: TrackId) -> Vec<TickSpan> {
        let mut spans: Vec<TickSpan> = self.held_by(track).map(|(_, span, _)| span).collect();
        spans.sort_by_key(|s| (s.start(), s.end()));
        joined(spans)
    }

    /// The ticks of `track` that each kept stretch still held holds, and what asked for it, the oldest stretch first.
    pub fn held_by(&self, track: TrackId) -> impl Iterator<Item = (FactRef, TickSpan, &NamedByOwned)> + '_ {
        let held = self.kept.iter().filter(|(_, k)| k.held);
        held.flat_map(move |(at, k)| k.spans.iter().filter(move |s| s.track == track).map(move |s| (*at, s.span, &k.by)))
    }

    /// The kept stretches whose data is all gone, by their ticks, oldest first: only of an ordered track does that say that no
    /// item in one is left.
    pub fn gone_by_ticks(&self) -> impl Iterator<Item = (FactRef, &KeptNowOwned)> + '_ {
        self.kept.iter().filter(|(_, k)| self.is_gone(k)).map(|(at, k)| (*at, k))
    }

    fn is_gone(&self, kept: &KeptNowOwned) -> bool {
        let gone = |s: &KeptSpan| self.holes.get(&s.track).is_some_and(|h| h.covers(s.span));
        kept.spans.iter().all(gone)
    }

    /// The oldest kept stretch that holds data of one of `spans` of `track`, which are in any order of tick.
    pub fn holder(&self, track: TrackId, spans: &[DroppedSpan]) -> Option<FactRef> {
        let going = Going::new(spans);
        self.held_by(track).find_map(|(at, held, _)| going.meets(held).then_some(at))
    }

    /// Whether `change` is an overview of `track` that fits what is there.
    fn is_overview(&self, track: TrackId, change: &OverviewChangeOwned) -> bool {
        let have = self.overviews.get(&track);
        let is_there = |first: &u64| have.is_some_and(|parts| parts.contains_key(first));
        let firsts: BTreeSet<u64> = change.parts.iter().map(|p| p.first).collect();
        let replaced: BTreeSet<u64> = change.replaced.iter().copied().collect();
        let few = !change.parts.is_empty() && change.parts.len() <= OVERVIEW_PARTS_MAX && change.replaced.len() <= OVERVIEW_PARTS_MAX;
        let apart = firsts.len() == change.parts.len() && firsts.iter().all(|f| replaced.contains(f) || !is_there(f));
        few && apart && replaced.iter().all(is_there) && change.parts.iter().all(OverviewPartOwned::is_whole)
    }

    /// Take a hole of `track` as a file has it; none where it holds nothing or lies across another.
    pub(crate) fn take_hole(&mut self, track: TrackId, hole: HoleOwned) -> Option<()> {
        let taken = |h: &Holes| !h.is_free(&hole.gone);
        if !holds_any(&hole.gone) || self.holes.get(&track).is_some_and(taken) {
            return None;
        }
        self.holes.entry(track).or_default().put(hole);
        Some(())
    }
}

/// The ticks of spans that are to go, for a search in order of tick whatever theirs is.
struct Going {
    /// Those with a tick, joined
    spans: Vec<TickSpan>,
    /// Those without one: their items share a tick with an item still there
    instants: Vec<Tick>,
}

impl Going {
    fn new(spans: &[DroppedSpan]) -> Self {
        let (mut instants, mut spans): (Vec<TickSpan>, Vec<TickSpan>) = spans.iter().map(|s| s.span).partition(|s| s.is_instant());
        spans.sort_by_key(|s| s.start());
        instants.sort_by_key(|s| s.start());
        Self {
            spans: joined(spans),
            instants: instants.into_iter().map(TickSpan::start).collect(),
        }
    }

    /// Whether one of them overlaps `held`.
    fn meets(&self, held: TickSpan) -> bool {
        let span = self.spans.get(self.spans.partition_point(|s| s.end() <= held.start()));
        let instant = self.instants.get(self.instants.partition_point(|t| *t < held.start()));
        span.is_some_and(|s| s.overlaps(held)) || instant.is_some_and(|t| TickSpan::instant(*t).overlaps(held))
    }
}

/// `a` and `b`, the item numbers of which touch, as one hole; none for two of other rules or reasons, unless there are
/// `many`. None too where ticks lie between them: the hole would tell of ticks at which nothing went.
pub(crate) fn join(a: &HoleOwned, b: &HoleOwned, many: bool) -> Option<HoleOwned> {
    if a.gone.span.end() < b.gone.span.start() || b.gone.span.end() < a.gone.span.start() {
        return None;
    }
    let same = if a.rule == b.rule { why_of_both(&a.why, &b.why) } else { None };
    let mut hole = HoleOwned {
        gone: DroppedSpan {
            span: a.gone.span.hull(b.gone.span),
            first: a.gone.first.min(b.gone.first),
            end: a.gone.end.max(b.gone.end),
            bytes: saturating_sum(a.gone.bytes, b.gone.bytes),
        },
        rule: a.rule.max(b.rule),
        why: a.why.clone(),
        also: a.also.clone(),
        from: a.from.min(b.from),
        to: a.to.max(b.to),
    };
    match same {
        Some(why) => hole.why = why,
        None if many => add_reason(&mut hole, &b.why),
        None => return None,
    }
    for why in &b.also {
        add_reason(&mut hole, why);
    }
    Some(hole)
}

fn saturating_sum(a: Bytes<u64>, b: Bytes<u64>) -> Bytes<u64> {
    a.saturating_add(b)
}

/// Count `why` among the reasons of `hole`: a kind it has already is told once, by the limit it has.
fn add_reason(hole: &mut HoleOwned, why: &DropWhyOwned) {
    let kind = core::mem::discriminant(why);
    let known = core::iter::once(&hole.why).chain(&hole.also).any(|w| core::mem::discriminant(w) == kind);
    if !known {
        hole.also.push(why.clone());
    }
}

/// The reason of two holes of one reason: that of two unjudged ones names the judges of both. None for two reasons, and
/// for more judges than one reason names.
fn why_of_both(a: &DropWhyOwned, b: &DropWhyOwned) -> Option<DropWhyOwned> {
    let (DropWhyOwned::Unjudged(x), DropWhyOwned::Unjudged(y)) = (a, b) else {
        return (a == b).then(|| a.clone());
    };
    if x.wait_max != y.wait_max {
        return None;
    }
    let mut both = x.clone();
    both.judges.extend(y.judges.iter().filter(|j| !x.judges.contains(j)).cloned());
    (both.judges.len() <= JUDGES_MAX).then_some(DropWhyOwned::Unjudged(both))
}

fn no(why: KeepRefusal) -> Refusal {
    Refusal::User(UserRefusal::Keep(why))
}

fn check_rule(rule: &KeepRule) -> Result<(), KeepRefusal> {
    if rule.window.age.is_none() && rule.window.bytes.is_none() {
        return Err(KeepRefusal::NoWindow);
    }
    if rule.window.age.is_some_and(|a| a.get() == 0) {
        return Err(KeepRefusal::Zero(KeepSetting::WindowAge));
    }
    if rule.window.bytes.is_some_and(|b| b.get() == 0) {
        return Err(KeepRefusal::Zero(KeepSetting::WindowBytes));
    }
    if rule.wait_max.get() == 0 {
        return Err(KeepRefusal::Zero(KeepSetting::WaitMax));
    }
    let unknown = matches!(rule.hung, OnHungJudge::Unknown(_))
        || matches!(rule.full, OnKeptFull::Unknown(_))
        || matches!(rule.disk, KeepOnDisk::Unknown(_))
        || rule.around.iter().any(|a| matches!(a.what, AroundWhat::Unknown(_)));
    if unknown {
        return Err(KeepRefusal::UnknownKind);
    }
    if rule.around.iter().any(|a| a.before.max(a.after) > KEEP_MARGIN_MAX) {
        return Err(KeepRefusal::LongMargin { max: KEEP_MARGIN_MAX });
    }
    Ok(())
}

fn check_name(name: &str) -> Result<(), KeepRefusal> {
    if name.is_empty() || name.len() > KEEP_NAME_BYTES_MAX {
        return Err(KeepRefusal::BadText);
    }
    Ok(())
}

fn check_by(by: &NamedByOwned) -> Result<(), KeepRefusal> {
    match by {
        NamedByOwned::Hand | NamedByOwned::Others => Ok(()),
        NamedByOwned::Trigger(name) | NamedByOwned::Judge(name) => check_name(name),
        NamedByOwned::Unknown(_) => Err(KeepRefusal::UnknownKind),
    }
}

/// Whether `judges` names some, each once and by a name one may have.
fn check_judges(judges: &[String]) -> Result<(), KeepRefusal> {
    if judges.is_empty() {
        return Err(KeepRefusal::BadText);
    }
    let names: Vec<&str> = judges.iter().map(String::as_str).collect();
    check_names(&names)
}

fn check_names(judges: &[&str]) -> Result<(), KeepRefusal> {
    let again = judges.iter().enumerate().any(|(i, j)| judges.iter().skip(i + 1).any(|k| k == j));
    if judges.len() > JUDGES_MAX || again {
        return Err(KeepRefusal::BadText);
    }
    judges.iter().try_for_each(|j| check_name(j))
}

/// Whether `rule` drops data for the reason `why`.
fn gives(rule: &KeepRule, why: &DropWhyOwned) -> Result<bool, KeepRefusal> {
    Ok(match why {
        DropWhyOwned::PastWindow(window) => *window == rule.window,
        DropWhyOwned::Unjudged(u) => {
            check_judges(&u.judges)?;
            u.wait_max == rule.wait_max && rule.hung == OnHungJudge::DropAndTell
        }
        DropWhyOwned::KeptFull(max) => *max == rule.kept_max && rule.full == OnKeptFull::KeepFirst,
        DropWhyOwned::LetGo(max) => *max == rule.kept_max && rule.full == OnKeptFull::KeepNewest,
        // not by the rule's settings: [ProjectModel::dropped] checks it against what is held
        DropWhyOwned::NotOnDisk(_) => false,
        DropWhyOwned::Unknown(_) => return Err(KeepRefusal::UnknownKind),
    })
}

/// Whether `span` has an item, or ticks without one.
fn holds_any(span: &DroppedSpan) -> bool {
    span.first < span.end || (span.first == span.end && !span.span.is_instant())
}

fn check_spans(spans: &[DroppedSpan]) -> Result<(), KeepRefusal> {
    if spans.len() > DROPPED_SPANS_MAX || spans.is_empty() || !spans.iter().all(holds_any) {
        return Err(KeepRefusal::BadSpans);
    }
    let apart = |w: &[DroppedSpan]| {
        let [a, b] = w else { return false };
        // one without an item has the number of its neighbour: their ticks tell them apart
        let by_ticks = a.end == b.first && (a.first == a.end || b.first == b.end);
        a.end <= b.first && (!by_ticks || a.span.end() <= b.span.start())
    };
    if spans.windows(2).all(apart) {
        Ok(())
    } else {
        Err(KeepRefusal::BadSpans)
    }
}

impl CallOwned {
    /// Whether this is a call of keep rules, which a reader before them would lose.
    pub(crate) fn is_of_keep_rules(&self) -> bool {
        matches!(
            self,
            Self::SetKeepRule(_) | Self::KeepRuleFrom(_) | Self::KeptStretch(_) | Self::HoldKept(_) | Self::NotKept(_) | Self::Dropped(_)
        ) || self.is_of_judges()
            || matches!(self, Self::HeldInMemory(_))
    }

    /// Whether this tells of data held in memory only, which a reader before it would take for lost.
    pub(crate) fn is_of_memory(&self) -> bool {
        matches!(self, Self::HeldInMemory(_)) || matches!(self, Self::Dropped(d) if matches!(d.why, DropWhyOwned::NotOnDisk(_)))
    }

    /// Whether this tells the marks of judges, which a reader of the first keep rules would lose.
    pub(crate) fn is_of_judges(&self) -> bool {
        matches!(self, Self::JudgeMarks(_))
    }

    /// Whether this sets a rule that keeps around items, which a reader of the first keep rules would lose.
    pub(crate) fn keeps_around(&self) -> bool {
        matches!(self, Self::SetKeepRule(s) if s.rule.as_ref().is_some_and(|r| !r.around.is_empty()))
    }

    /// Whether this leaves an overview of what it lets go of, which a reader before there were any would lose.
    pub(crate) fn has_overview(&self) -> bool {
        matches!(self, Self::Dropped(d) if d.overview.is_some())
    }

    /// Whether the state tells all that this call says and nothing undoes it: a run makes them for as long as it is written.
    pub(crate) fn is_told_by_state(&self) -> bool {
        matches!(self, Self::Dropped(_) | Self::NotKept(_) | Self::JudgeMarks(_) | Self::HeldInMemory(_))
    }
}

impl ProjectModel {
    /// The calls of keep rules; none for another call.
    pub(crate) fn keep_call(&mut self, at: EntryRef, call: &CallOwned) -> Option<Applied> {
        let EntryRef::Fact(at) = at else { return None };
        Some(match call {
            CallOwned::SetKeepRule(s) => self.set_keep_rule(at, s),
            CallOwned::KeepRuleFrom(f) => self.keep_rule_from(f),
            CallOwned::KeptStretch(k) => self.kept_stretch(at, k),
            CallOwned::HoldKept(h) => self.hold_kept(h),
            CallOwned::NotKept(n) => self.not_kept(n),
            CallOwned::Dropped(d) => self.dropped(d),
            CallOwned::JudgeMarks(j) => self.judge_marks(j),
            CallOwned::HeldInMemory(h) => self.held_in_memory(h),
            _ => return None,
        })
    }

    /// Run `run`, whose tracks `tracks` have their data.
    fn run_with_data(&mut self, run: RunId, tracks: impl IntoIterator<Item = TrackId>) -> Result<&mut RunState, Refusal> {
        let r = self.state.runs.get_mut(&run).ok_or(Refusal::Missing(Missing::Run(run)))?;
        if r.removed {
            return Err(Refusal::Removed { run });
        }
        for track in tracks {
            if !r.tracks.contains(&track) {
                return Err(Refusal::Missing(Missing::Track { run, track }));
            }
            if r.pruned.contains_key(&track) {
                return Err(Refusal::Pruned { run, track });
            }
        }
        Ok(r)
    }

    /// [Self::run_with_data] of a run a session writes.
    fn run_written(&mut self, run: RunId, track: TrackId) -> Result<&mut RunState, Refusal> {
        let r = self.run_with_data(run, [track])?;
        if r.is_closed() {
            return Err(no(KeepRefusal::Closed { run }));
        }
        Ok(r)
    }

    /// A rule set or turned off; the rule before undoes it. The same again changes nothing.
    fn set_keep_rule(&mut self, by: FactRef, s: &SetKeepRule) -> Applied {
        if let Some(rule) = &s.rule {
            check_rule(rule).map_err(no)?;
        }
        let (actor, wall) = self.turned_by_now();
        let r = self.run_with_data(s.run, [s.track])?;
        let old = r.keep.rule(s.track).map(|r| r.rule.clone());
        if old == s.rule {
            return Ok(Vec::new());
        }
        match s.rule.clone() {
            None => _ = r.keep.rules.remove(&s.track),
            Some(rule) => {
                let rules = r.keep.rules.entry(s.track).or_default();
                rules.push(RuleSince { by, actor, wall, rule, next: None });
                if rules.len() > KEEP_RULES_MAX {
                    rules.remove(0);
                }
            }
        }
        Ok(vec![CallOwned::SetKeepRule(SetKeepRule { rule: old, run: s.run, track: s.track })])
    }

    fn keep_rule_from(&mut self, f: &KeepRuleFrom) -> Applied {
        let keep = &mut self.run_written(f.run, f.track)?.keep;
        let gone = keep.holes.get(&f.track).and_then(Holes::last).map_or(0, |h| h.gone.end);
        let rules = keep.rules.get_mut(&f.track).map_or(&mut [][..], Vec::as_mut_slice);
        let covered = rules.iter().filter_map(|r| r.next).max().unwrap_or(0);
        match rules.last_mut() {
            Some(rule) if rule.next.is_none() && f.next >= covered.max(gone) => rule.next = Some(f.next),
            _ => return Err(no(KeepRefusal::NoStart { track: f.track })),
        }
        self.keep_slots.push(SlotKey::KeepRules(RunTrackKey { run: f.run, track: f.track }));
        Ok(Vec::new())
    }

    /// A stretch kept; letting it go undoes it.
    fn kept_stretch(&mut self, at: FactRef, k: &KeptStretchOwned) -> Applied {
        check_by(&k.by).map_err(no)?;
        if k.spans.is_empty() || k.spans.len() > KEPT_SPANS_MAX {
            return Err(no(KeepRefusal::BadSpans));
        }
        if k.why.as_ref().is_some_and(|w| w.len() > KEEP_WHY_BYTES_MAX) {
            return Err(no(KeepRefusal::BadText));
        }
        let (actor, wall) = self.turned_by_now();
        let keep = &mut self.run_with_data(k.run, k.spans.iter().map(|s| s.track))?.keep;
        let (mut place, mut instead) = (None, None);
        if keep.kept.len() >= KEPT_STRETCHES_MAX {
            place = match k.instead_of {
                Some(of) => keep.kept.get(&of).filter(|k| keep.is_gone(k)).map(|_| of),
                None => keep.gone_by_ticks().next().map(|(of, _)| of),
            };
            let Some(of) = place else {
                return Err(no(KeepRefusal::TooManyKept));
            };
            instead = keep.kept.remove(&of);
        }
        let now = KeptNowOwned {
            actor,
            wall,
            held: true,
            spans: k.spans.clone(),
            by: k.by.clone(),
            item: k.item,
            why: k.why.clone(),
        };
        keep.kept.insert(at, now);
        self.keep_slots.extend(place.map(SlotKey::KeptStretch));
        self.tracks_aside.add(instead.iter().flat_map(|k| &k.spans).map(|s| s.track));
        Ok(vec![CallOwned::HoldKept(HoldKept { of: at, held: false })])
    }

    /// A kept stretch let go or held again; the other undoes it. One that gave its place to another, all its data gone, has
    /// nothing to hold.
    fn hold_kept(&mut self, h: &HoldKept) -> Applied {
        let undo = vec![CallOwned::HoldKept(HoldKept { of: h.of, held: !h.held })];
        let missing = Refusal::Missing(self.missing_entry(EntryRef::Fact(h.of)));
        let was_named = self
            .call_and_inverse(EntryRef::Fact(h.of))
            .is_some_and(|(c, _)| matches!(c, CallOwned::KeptStretch(_)));
        let keep = &mut self.run_with_data(h.of.run, [])?.keep;
        match keep.kept.get_mut(&h.of) {
            Some(k) if k.held == h.held => Ok(Vec::new()),
            Some(k) => {
                k.held = h.held;
                Ok(undo)
            }
            None if was_named => Ok(undo),
            None => Err(missing),
        }
    }

    fn not_kept(&mut self, n: &NotKeptOwned) -> Applied {
        check_by(&n.by).map_err(no)?;
        if matches!(n.why, NotKeptWhy::Unknown(_)) {
            return Err(no(KeepRefusal::UnknownKind));
        }
        let (_, wall) = self.turned_by_now();
        let keep = &mut self.run_with_data(n.run, [n.track])?.keep;
        if n.count == 0 {
            return Ok(Vec::new());
        }
        let counts = keep.not_kept.entry(n.track).or_default();
        let mut by = &n.by;
        let named = |c: &NotKeptCountOwned, by: &NamedByOwned| c.by == *by && c.why == n.why;
        // each reason has room for the count of the others
        let reasons = 3;
        if !counts.iter().any(|c| named(c, by)) && counts.len() >= NOT_KEPT_COUNTS_MAX - reasons {
            by = &NamedByOwned::Others;
        }
        if let Some(c) = counts.iter_mut().find(|c| named(c, by)) {
            c.count = c.count.saturating_add(n.count);
            c.span = c.span.hull(n.span);
            (c.from, c.to) = (c.from.min(wall), c.to.max(wall));
        } else {
            counts.push(NotKeptCountOwned {
                by: by.clone(),
                why: n.why,
                count: n.count,
                span: n.span,
                from: wall,
                to: wall,
            });
        }
        self.keep_slots.push(SlotKey::NotKept(RunTrackKey { run: n.run, track: n.track }));
        Ok(Vec::new())
    }

    fn judge_marks(&mut self, j: &JudgeMarksOwned) -> Applied {
        let names: Vec<&str> = j.judges.iter().map(|j| j.name.as_str()).collect();
        check_names(&names).map_err(no)?;
        let keep = &mut self.run_with_data(j.run, [j.track])?.keep;
        if j.judges.is_empty() {
            keep.judges.remove(&j.track);
        } else {
            keep.judges.insert(j.track, j.judges.clone());
        }
        self.keep_slots.push(SlotKey::Judges(RunTrackKey { run: j.run, track: j.track }));
        Ok(Vec::new())
    }

    /// What of a track is in memory only. Refused under a rule that the track's data is not under; one that went meanwhile still
    /// holds what it held.
    fn held_in_memory(&mut self, h: &HeldInMemory) -> Applied {
        let keep = match h.held {
            Some(_) => &mut self.run_written(h.run, h.track)?.keep,
            None => &mut self.run_with_data(h.run, [h.track])?.keep,
        };
        if let Some(held) = h.held {
            let has_rule = keep.rules.get(&h.track).is_some_and(|rules| rules.iter().any(|r| r.by == held.rule));
            if !has_rule && keep.in_memory.get(&h.track).is_none_or(|old| old.rule != held.rule) {
                return Err(no(KeepRefusal::NotCovered { first: held.before }));
            }
            keep.in_memory.insert(h.track, held);
        } else {
            keep.in_memory.remove(&h.track);
        }
        self.keep_slots.push(SlotKey::InMemory(RunTrackKey { run: h.run, track: h.track }));
        Ok(Vec::new())
    }

    /// Data gone by a rule. Refused unless the rule covers it and gives the reason, and nothing keeps it. What was in memory only
    /// and never reached a file goes whatever keeps it, by the rule that held it there.
    fn dropped(&mut self, d: &DroppedOwned) -> Applied {
        let (_, wall) = self.turned_by_now();
        let keep = &mut self.run_written(d.run, d.track)?.keep;
        check_spans(&d.spans).map_err(no)?;
        let first = d.spans.first().map_or(0, |s| s.first);
        if let DropWhyOwned::NotOnDisk(why) = d.why {
            if matches!(why, NotOnDisk::Unknown(_)) {
                return Err(no(KeepRefusal::UnknownKind));
            }
            let held = keep.in_memory.get(&d.track).filter(|h| h.rule == d.rule);
            if !held.is_some_and(|h| d.spans.iter().all(|s| s.end <= h.before)) {
                return Err(no(KeepRefusal::NotInMemory { first }));
            }
        } else {
            let over = keep.rules_over(d.track, first);
            let rule = over.iter().find(|r| r.by == d.rule).ok_or(no(KeepRefusal::NotCovered { first }))?;
            if !gives(&rule.rule, &d.why).map_err(no)? {
                return Err(no(KeepRefusal::NotByRule { rule: d.rule }));
            }
        }
        let holes = keep.holes.get(&d.track);
        if let Some(s) = d.spans.iter().find(|s| holes.is_some_and(|h| !h.is_free(s))) {
            return Err(no(KeepRefusal::AlreadyGone { first: s.first }));
        }
        // a full budget is what lets go of data that a stretch names, and what was never on disk can't be held
        let past_kept = matches!(d.why, DropWhyOwned::KeptFull(_) | DropWhyOwned::LetGo(_) | DropWhyOwned::NotOnDisk(_));
        if let Some(by) = keep.holder(d.track, &d.spans).filter(|_| !past_kept) {
            return Err(no(KeepRefusal::Held { by }));
        }
        if d.overview.as_ref().is_some_and(|o| !keep.is_overview(d.track, o)) {
            return Err(no(KeepRefusal::BadOverview));
        }
        let mut changed = Vec::new();
        for s in &d.spans {
            let hole = HoleOwned {
                gone: *s,
                rule: d.rule,
                why: d.why.clone(),
                also: Vec::new(),
                from: wall,
                to: wall,
            };
            changed.extend(keep.holes.entry(d.track).or_default().add(hole));
        }
        let mut parts = BTreeSet::new();
        if let Some(change) = &d.overview {
            let of_track = keep.overviews.entry(d.track).or_default();
            change.replaced.iter().for_each(|first| _ = of_track.remove(first));
            of_track.extend(change.parts.iter().map(|p| (p.first, p.clone())));
            parts.extend(change.replaced.iter().copied().chain(change.parts.iter().map(|p| p.first)));
        }
        let key = |at: HoleAt| SlotKey::Hole(at.key(d.run, d.track));
        self.keep_slots.extend(changed.into_iter().map(key));
        let part = |first| SlotKey::Overview(OverviewKey { run: d.run, track: d.track, first });
        self.keep_slots.extend(parts.into_iter().map(part));
        Ok(Vec::new())
    }

    /// The value of a slot of keep rules now; none for one the model doesn't hold.
    pub(crate) fn keep_slot(&self, key: SlotKey) -> Option<SlotOwned> {
        let keep = self.own_keep(key.run()?)?;
        Some(match key {
            SlotKey::KeepRules(k) => {
                let rules = keep.rules.get(&k.track)?.clone();
                SlotOwned::KeepRules(KeepRulesSlotOwned { rules })
            }
            SlotKey::KeptStretch(at) => SlotOwned::KeptStretch(keep.kept.get(&at)?.clone()),
            SlotKey::Hole(k) => SlotOwned::Hole(keep.holes.get(&k.track)?.get(HoleAt::of_key(&k))?.clone()),
            SlotKey::NotKept(k) => {
                let counts = keep.not_kept.get(&k.track)?.clone();
                SlotOwned::NotKept(NotKeptSlotOwned { counts })
            }
            SlotKey::Judges(k) => {
                let judges = keep.judges.get(&k.track)?.clone();
                SlotOwned::Judges(JudgesSlotOwned { judges })
            }
            SlotKey::Overview(k) => SlotOwned::Overview(keep.overviews.get(&k.track)?.get(&k.first)?.clone()),
            SlotKey::InMemory(k) => SlotOwned::InMemory(*keep.in_memory.get(&k.track)?),
            _ => return None,
        })
    }

    /// Take a slot of keep rules as a file has it; none for another, or one that does not fit its key or the holes beside it.
    pub(crate) fn take_keep_slot(&mut self, key: SlotKey, slot: SlotOwned) -> Option<()> {
        let is_of_keep_rules = matches!(
            (&key, &slot),
            (SlotKey::KeepRules(_), SlotOwned::KeepRules(_))
                | (SlotKey::KeptStretch(_), SlotOwned::KeptStretch(_))
                | (SlotKey::Hole(_), SlotOwned::Hole(_))
                | (SlotKey::NotKept(_), SlotOwned::NotKept(_))
                | (SlotKey::Judges(_), SlotOwned::Judges(_))
                | (SlotKey::Overview(_), SlotOwned::Overview(_))
                | (SlotKey::InMemory(_), SlotOwned::InMemory(_))
        );
        if !is_of_keep_rules {
            return None;
        }
        let keep = &mut self.state.runs.entry(key.run()?).or_default().keep;
        match (key, slot) {
            (SlotKey::KeepRules(k), SlotOwned::KeepRules(r)) if !r.rules.is_empty() => _ = keep.rules.insert(k.track, r.rules),
            (SlotKey::KeptStretch(at), SlotOwned::KeptStretch(kept)) => _ = keep.kept.insert(at, kept),
            (SlotKey::Hole(k), SlotOwned::Hole(h)) if HoleAt::of(&h.gone) == HoleAt::of_key(&k) => keep.take_hole(k.track, h)?,
            (SlotKey::NotKept(k), SlotOwned::NotKept(n)) => _ = keep.not_kept.insert(k.track, n.counts),
            (SlotKey::Judges(k), SlotOwned::Judges(j)) if !j.judges.is_empty() => _ = keep.judges.insert(k.track, j.judges),
            (SlotKey::Overview(k), SlotOwned::Overview(p)) if p.first == k.first && p.is_whole() => {
                _ = keep.overviews.entry(k.track).or_default().insert(p.first, p);
            }
            (SlotKey::InMemory(k), SlotOwned::InMemory(held)) => _ = keep.in_memory.insert(k.track, held),
            _ => return None,
        }
        Some(())
    }

    /// The slots of what keep rules did to the project's own runs.
    pub(crate) fn keep_slot_keys(&self) -> Vec<SlotKey> {
        let mut keys = Vec::new();
        for (run, r) in &self.state.runs {
            let of = |track: &TrackId| RunTrackKey { run: *run, track: *track };
            keys.extend(r.keep.rules.keys().map(|t| SlotKey::KeepRules(of(t))));
            keys.extend(r.keep.kept.keys().map(|at| SlotKey::KeptStretch(*at)));
            keys.extend(r.keep.not_kept.keys().map(|t| SlotKey::NotKept(of(t))));
            keys.extend(r.keep.judges.keys().map(|t| SlotKey::Judges(of(t))));
            for (track, parts) in &r.keep.overviews {
                keys.extend(parts.keys().map(|first| SlotKey::Overview(OverviewKey { run: *run, track: *track, first: *first })));
            }
            keys.extend(r.keep.in_memory.keys().map(|t| SlotKey::InMemory(of(t))));
            for (track, holes) in &r.keep.holes {
                keys.extend(holes.iter().map(|h| SlotKey::Hole(HoleAt::of(&h.gone).key(*run, *track))));
            }
        }
        keys
    }

    /// What keep rules did to run `run`, of the project's own.
    pub(crate) fn own_keep(&self, run: RunId) -> Option<&KeepState> {
        if self.contributed.runs.contains(&run) {
            return None;
        }
        self.state.runs.get(&run).map(|r| &r.keep)
    }

    /// Whether the marks of judges of a run of the project's own are kept.
    pub(crate) fn has_judges(&self) -> bool {
        let own = |run: &RunId| !self.contributed.runs.contains(run);
        self.state.runs.iter().any(|(run, r)| !r.keep.judges.is_empty() && own(run))
    }

    /// Whether an overview of what is gone is kept of a run of the project's own.
    pub(crate) fn has_overviews(&self) -> bool {
        let own = |run: &RunId| !self.contributed.runs.contains(run);
        self.state.runs.iter().any(|(run, r)| !r.keep.overviews.is_empty() && own(run))
    }

    /// Whether data of a run of the project's own is in memory only, or was and is gone with it.
    pub(crate) fn has_data_in_memory(&self) -> bool {
        let own = |run: &RunId| !self.contributed.runs.contains(run);
        let of_memory = |why: &DropWhyOwned| matches!(why, DropWhyOwned::NotOnDisk(_));
        let lost = |h: &HoleOwned| of_memory(&h.why) || h.also.iter().any(of_memory);
        let any = |keep: &KeepState| !keep.in_memory.is_empty() || keep.holes.values().flat_map(Holes::iter).any(lost);
        self.state.runs.iter().any(|(run, r)| own(run) && any(&r.keep))
    }

    /// Whether a rule of a run of the project's own keeps around items.
    pub(crate) fn has_rules_around(&self) -> bool {
        let own = |run: &RunId| !self.contributed.runs.contains(run);
        let around = |keep: &KeepState| keep.rules.values().flatten().any(|r| !r.rule.around.is_empty());
        self.state.runs.iter().any(|(run, r)| own(run) && around(&r.keep))
    }

    /// Whether a run of the project's own has anything of keep rules.
    pub(crate) fn has_keep_rules(&self) -> bool {
        let own = |run: &RunId| !self.contributed.runs.contains(run);
        self.state.runs.iter().any(|(run, r)| !r.keep.is_empty() && own(run))
    }
}
