//! What the calls of keep rules (CORE-277) make of a run: its rules, kept stretches, holes and counts.

use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

use exact_units::Bytes;

use crate::entry::{CallOwned, EntryRef, FactRef};
use crate::ids::{RunId, TrackId};
use crate::keep::{
    DROPPED_SPANS_MAX, DropWhyOwned, DroppedOwned, DroppedSpan, HOLES_MAX, HoldKept, HoleOwned, JUDGES_MAX, KEEP_NAME_BYTES_MAX,
    KEEP_RULES_MAX, KEEP_WHY_BYTES_MAX, KEPT_SPANS_MAX, KEPT_STRETCHES_MAX, KeepOnDisk, KeepRefusal, KeepRule, KeepRuleFrom, KeepSetting,
    KeptNowOwned, KeptSpan, KeptStretchOwned, NOT_KEPT_COUNTS_MAX, NamedByOwned, NotKeptCountOwned, NotKeptOwned, NotKeptWhy, OnHungJudge,
    OnKeptFull, RuleSince, SetKeepRule,
};
use crate::model::{Applied, ProjectModel, RunState};
use crate::project::{Missing, Refusal, UserRefusal};
use crate::slots::{HoleKey, KeepRulesSlotOwned, NotKeptSlotOwned, RunTrackKey, SlotKey, SlotOwned};
use eventfull_time::TickSpan;

/// What keep rules did to a run ([SetKeepRule]): empty for a run whose tracks never had one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeepState {
    /// The rules of each track that data still there may be under, oldest first: the last is in force. None for a track
    /// without a rule.
    pub rules: BTreeMap<TrackId, Vec<RuleSince>>,
    /// The kept stretches, those let go too, by the entry that named them.
    pub kept: BTreeMap<FactRef, KeptNowOwned>,
    /// What is gone of each track, by the number of its first item.
    pub holes: BTreeMap<TrackId, BTreeMap<u64, HoleOwned>>,
    /// What was asked for and not kept of each track.
    pub not_kept: BTreeMap<TrackId, Vec<NotKeptCountOwned>>,
}

impl KeepState {
    /// Whether no call of keep rules changed the run.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.kept.is_empty() && self.holes.is_empty() && self.not_kept.is_empty()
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
        let mut spans: Vec<TickSpan> = self.held_of(track).map(|(_, span)| span).collect();
        spans.sort_by_key(|s| (s.start(), s.end()));
        let mut joined: Vec<TickSpan> = Vec::new();
        for s in spans {
            match joined.last_mut() {
                Some(last) if s.start() <= last.end() => *last = last.hull(s),
                _ => joined.push(s),
            }
        }
        joined
    }

    fn held_of(&self, track: TrackId) -> impl Iterator<Item = (FactRef, TickSpan)> + '_ {
        let held = self.kept.iter().filter(|(_, k)| k.held);
        held.flat_map(move |(at, k)| k.spans.iter().filter(move |s| s.track == track).map(|s| (*at, s.span)))
    }

    /// The hole of `track` that item `number` lies in.
    pub fn hole_at(&self, track: TrackId, number: u64) -> Option<&HoleOwned> {
        let (_, hole) = self.holes.get(&track)?.range(..=number).next_back()?;
        (number < hole.gone.end).then_some(hole)
    }

    /// The ticks of `track` that are gone, in order: holes with nothing between them joined, whatever their reasons.
    pub fn gone(&self, track: TrackId) -> Vec<TickSpan> {
        let mut joined: Vec<DroppedSpan> = Vec::new();
        for hole in self.holes.get(&track).into_iter().flat_map(|h| h.values()).map(|h| h.gone) {
            match joined.last_mut() {
                Some(last) if last.end == hole.first => (last.end, last.span) = (hole.end, last.span.hull(hole.span)),
                _ => joined.push(hole),
            }
        }
        joined.into_iter().map(|g| g.span).collect()
    }

    /// The oldest kept stretch whose data is all gone.
    fn oldest_gone(&self) -> Option<FactRef> {
        let gone: BTreeMap<TrackId, Vec<TickSpan>> = self.holes.keys().map(|t| (*t, self.gone(*t))).collect();
        let is_gone = |s: &KeptSpan| {
            let spans = gone.get(&s.track).map_or(&[][..], Vec::as_slice);
            let from = spans.partition_point(|g| g.end() < s.span.start());
            let near = spans.iter().skip(from).take_while(|g| g.start() <= s.span.start());
            near.into_iter().any(|g| g.contains(s.span.start()) && s.span.end() <= g.end())
        };
        let mut kept = self.kept.iter();
        kept.find(|(_, k)| k.spans.iter().all(is_gone)).map(|(at, _)| *at)
    }

    /// A kept stretch that holds data of one of `spans` of `track`, which are in order.
    fn holder(&self, track: TrackId, spans: &[DroppedSpan]) -> Option<FactRef> {
        self.held_of(track).find_map(|(at, held)| {
            let from = spans.partition_point(|s| s.span.end() < held.start());
            let near = spans.iter().skip(from).take_while(|s| s.span.start() <= held.end());
            near.into_iter().any(|s| s.span.overlaps(held)).then_some(at)
        })
    }

    /// Whether the numbers and the ticks of `s` lie between the holes of `track`, in one order.
    fn fits(&self, track: TrackId, s: &DroppedSpan) -> bool {
        let Some(holes) = self.holes.get(&track) else { return true };
        let before = holes.range(..s.first).next_back().map(|(_, h)| h.gone);
        let after = holes.range(s.first..).next().map(|(_, h)| h.gone);
        before.is_none_or(|b| b.end <= s.first && b.span.end() <= s.span.start())
            && after.is_none_or(|a| s.end <= a.first && s.span.end() <= a.span.start())
    }

    /// Add `new` to the holes of `track`, joined to those it touches; the first numbers of the holes that changed or went.
    fn add_hole(&mut self, track: TrackId, mut new: HoleOwned) -> Vec<u64> {
        let holes = self.holes.entry(track).or_default();
        let mut changed = Vec::new();
        let before = holes.range(..new.gone.first).next_back().filter(|(_, h)| h.gone.end == new.gone.first);
        let after = holes.get_key_value(&new.gone.end);
        let near: Vec<u64> = before.into_iter().chain(after).map(|(first, _)| *first).collect();
        for first in near {
            let many = holes.len() >= HOLES_MAX;
            let Some(near) = holes.get(&first) else { continue };
            let Some(joined) = join(near, &new, many) else { continue };
            holes.remove(&first);
            changed.push(first);
            new = joined;
        }
        changed.push(new.gone.first);
        holes.insert(new.gone.first, new);
        changed
    }

    /// Take a hole of `track` as a file has it; none where it holds nothing or lies across another.
    pub(crate) fn take_hole(&mut self, track: TrackId, hole: HoleOwned) -> Option<()> {
        if hole.gone.first >= hole.gone.end || !self.fits(track, &hole.gone) {
            return None;
        }
        self.holes.entry(track).or_default().insert(hole.gone.first, hole);
        Some(())
    }
}

/// `a` and `b`, which touch, as one hole; none for two of other rules or reasons, unless there are `many`.
fn join(a: &HoleOwned, b: &HoleOwned, many: bool) -> Option<HoleOwned> {
    let same = if a.rule == b.rule { why_of_both(&a.why, &b.why) } else { None };
    let (first, last) = if a.gone.first <= b.gone.first { (a, b) } else { (b, a) };
    let mut hole = HoleOwned {
        gone: DroppedSpan {
            span: first.gone.span.hull(last.gone.span),
            first: first.gone.first,
            end: last.gone.end,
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
        || matches!(rule.disk, KeepOnDisk::Unknown(_));
    if unknown { Err(KeepRefusal::UnknownKind) } else { Ok(()) }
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

fn check_judges(judges: &[String]) -> Result<(), KeepRefusal> {
    let again = judges.iter().enumerate().any(|(i, j)| judges.iter().skip(i + 1).any(|k| k == j));
    if judges.is_empty() || judges.len() > JUDGES_MAX || again {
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
        DropWhyOwned::Unknown(_) => return Err(KeepRefusal::UnknownKind),
    })
}

fn check_spans(spans: &[DroppedSpan]) -> Result<(), KeepRefusal> {
    if spans.len() > DROPPED_SPANS_MAX || spans.is_empty() || spans.iter().any(|s| s.first >= s.end) {
        return Err(KeepRefusal::BadSpans);
    }
    let apart = |w: &[DroppedSpan]| matches!(w, [a, b] if a.end <= b.first && a.span.end() <= b.span.start());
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
        )
    }

    /// Whether the state tells all that this call says and nothing undoes it: a run makes them for as long as it is written.
    pub(crate) fn is_told_by_state(&self) -> bool {
        matches!(self, Self::Dropped(_) | Self::NotKept(_))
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
        let old = r.keep.rule(s.track).map(|r| r.rule);
        if old == s.rule {
            return Ok(Vec::new());
        }
        match s.rule {
            None => _ = r.keep.rules.remove(&s.track),
            Some(rule) => {
                let rules = r.keep.rules.entry(s.track).or_default();
                rules.push(RuleSince { by, actor, wall, rule, next: None });
                if rules.len() > KEEP_RULES_MAX {
                    rules.remove(0);
                }
            }
        }
        Ok(vec![CallOwned::SetKeepRule(SetKeepRule { rule: old, ..*s })])
    }

    fn keep_rule_from(&mut self, f: &KeepRuleFrom) -> Applied {
        let keep = &mut self.run_written(f.run, f.track)?.keep;
        let gone = keep.holes.get(&f.track).and_then(|h| h.last_key_value()).map_or(0, |(_, h)| h.gone.end);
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
        let mut place = None;
        if keep.kept.len() >= KEPT_STRETCHES_MAX {
            place = keep.oldest_gone();
            let Some(of) = place else {
                return Err(no(KeepRefusal::TooManyKept));
            };
            keep.kept.remove(&of);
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

    /// Data gone by a rule. Refused unless the rule covers it and gives the reason, and nothing keeps it.
    fn dropped(&mut self, d: &DroppedOwned) -> Applied {
        let (_, wall) = self.turned_by_now();
        let keep = &mut self.run_written(d.run, d.track)?.keep;
        check_spans(&d.spans).map_err(no)?;
        let first = d.spans.first().map_or(0, |s| s.first);
        let over = keep.rules_over(d.track, first);
        let rule = over.iter().find(|r| r.by == d.rule).ok_or(no(KeepRefusal::NotCovered { first }))?;
        if !gives(&rule.rule, &d.why).map_err(no)? {
            return Err(no(KeepRefusal::NotByRule { rule: d.rule }));
        }
        if let Some(s) = d.spans.iter().find(|s| !keep.fits(d.track, s)) {
            return Err(no(KeepRefusal::AlreadyGone { first: s.first }));
        }
        // a full budget is what lets go of data that a stretch names
        let past_kept = matches!(d.why, DropWhyOwned::KeptFull(_) | DropWhyOwned::LetGo(_));
        if let Some(by) = keep.holder(d.track, &d.spans).filter(|_| !past_kept) {
            return Err(no(KeepRefusal::Held { by }));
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
            changed.extend(keep.add_hole(d.track, hole));
        }
        let key = |first| SlotKey::Hole(HoleKey { run: d.run, track: d.track, first });
        self.keep_slots.extend(changed.into_iter().map(key));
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
            SlotKey::Hole(k) => SlotOwned::Hole(keep.holes.get(&k.track)?.get(&k.first)?.clone()),
            SlotKey::NotKept(k) => {
                let counts = keep.not_kept.get(&k.track)?.clone();
                SlotOwned::NotKept(NotKeptSlotOwned { counts })
            }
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
        );
        if !is_of_keep_rules {
            return None;
        }
        let keep = &mut self.state.runs.entry(key.run()?).or_default().keep;
        match (key, slot) {
            (SlotKey::KeepRules(k), SlotOwned::KeepRules(r)) if !r.rules.is_empty() => _ = keep.rules.insert(k.track, r.rules),
            (SlotKey::KeptStretch(at), SlotOwned::KeptStretch(kept)) => _ = keep.kept.insert(at, kept),
            (SlotKey::Hole(k), SlotOwned::Hole(h)) if h.gone.first == k.first => keep.take_hole(k.track, h)?,
            (SlotKey::NotKept(k), SlotOwned::NotKept(n)) => _ = keep.not_kept.insert(k.track, n.counts),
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
            for (track, holes) in &r.keep.holes {
                keys.extend(holes.keys().map(|first| SlotKey::Hole(HoleKey { run: *run, track: *track, first: *first })));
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

    /// Whether a run of the project's own has anything of keep rules.
    pub(crate) fn has_keep_rules(&self) -> bool {
        let own = |run: &RunId| !self.contributed.runs.contains(run);
        self.state.runs.iter().any(|(run, r)| !r.keep.is_empty() && own(run))
    }
}
