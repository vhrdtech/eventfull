//! The lanes a bank of digital signals gets by itself (TL-394): one a signal, in groups by scope that fold.
//!
//! A bank may have a million signals: lanes are made for the scopes that are open, and only [ROWS_MAX] rows are open at
//! once. A scope that would be too many stays folded, its card says so, and a click on it opens it in place of others.
//! A folded scope shows in its row where something changes or is unknown ([ScopeStrip]). Signals an app shows in lanes
//! of its own get none here.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use egui::{Context, Painter, Rect};
use eventfull_core::{RunId, TrackId};
use eventfull_signal_view::{LogicView, Radix, ScopeChild, ScopeStrip, ScopeTree, ScopedSignal, StripView, ValueStyle, open_scopes};
use eventfull_store::{BankFacts, Described, Store, Tracks};
use eventfull_time::{Clock, ClockKey, Tick};
use eventfull_view::lanes::ViewInfo;
use eventfull_view::{GroupKeyOwned, LayoutOwned, Orientation, TimeAxis};
use ww_tape::TrackKindOwned;
use ww_tape::bank::LevelsDefOwned;

use super::views::Views;
use crate::lane_view::LaneView;
use crate::signals::{OpenMark, SignalLane, SignalRuns, SignalSource};
use crate::theme::Theme;

/// Most rows of signals laid out at once, in all banks together.
pub const ROWS_MAX: usize = 1024;
/// Most signals of a bank that get lanes by themselves; an app's own lanes show any.
pub const SIGNALS_MAX: usize = 1 << 16;
/// Most signals the row of a folded scope tells of.
pub const SCOPE_SIGNALS_MAX: usize = 4096;
/// Signals a folded scope reads in a frame: the next ones follow.
const SCOPE_READS_MAX: usize = 16;
/// Size of a folded scope's strip where its group has tracks too, in points.
const BESIDE_TRACKS_PX: f32 = 8.0;
/// Most scopes remembered as opened before others.
const FIRST_MAX: usize = 64;
/// A clock of its own and the axis on it, by the clock's key.
type OwnAxes<'a> = &'a dyn Fn(ClockKey) -> Option<(Clock, TimeAxis)>;

/// What the ids of these lanes start with.
const ID_PREFIX: &str = "bank:";

/// A bank in one run.
#[derive(Debug)]
struct Bank {
    track: TrackId,
    /// None for the newest run
    run: Option<RunId>,
    described: Arc<Described>,
    /// What the group of all its signals is called
    name: String,
    /// The signals an app shows itself
    picked: BTreeSet<u32>,
    tree: ScopeTree,
    /// Its signals past [SIGNALS_MAX]
    left: usize,
    clock: ClockKey,
}

/// A folded scope on screen.
#[derive(Debug, Default)]
struct Folded {
    sources: Vec<SignalSource>,
    /// Its signals past [SCOPE_SIGNALS_MAX]
    left: usize,
    /// One source for each track and run read, and the state it was opened in
    reads: Vec<(SignalSource, Option<OpenMark>)>,
    /// Counts what its signals were told
    version: u64,
    strip: ScopeStrip,
}

/// What the card of a scope's row says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ScopeFacts {
    /// The signals in it.
    pub(super) signals: usize,
    /// Those its row does not tell of.
    pub(super) left: usize,
    /// How many do not read.
    pub(super) failed: usize,
    /// It is folded because too many rows are open.
    pub(super) is_overfull: bool,
}

/// The banks' lanes.
#[derive(Debug, Default)]
pub(super) struct Banks {
    banks: Vec<Bank>,
    /// Where the lanes and the folded scopes go
    infos: Vec<ViewInfo>,
    /// The scopes folded because too many rows are open
    overfull: BTreeSet<Vec<String>>,
    /// The scopes a person opened, the last one last: they open before others
    first: Vec<Vec<String>>,
    /// The folded scopes on screen
    folded: BTreeMap<Vec<String>, Folded>,
    /// The clocks of banks without a map to the view's, each with its first tick once known
    own: Vec<(Clock, Option<Tick>)>,
}

/// What a frame reads the signals with.
#[derive(Clone, Copy)]
pub(super) struct From<'a> {
    pub(super) store: &'a Store,
    pub(super) tracks: &'a Tracks,
    pub(super) signals: &'a SignalRuns,
    /// The view's clock.
    pub(super) clock: &'a Clock,
}

impl Banks {
    /// Takes the banks `tracks` shows, and makes the lanes of their open scopes in `views`.
    pub(super) fn follow(&mut self, store: &Store, (tracks, reference): (&Tracks, ClockKey), views: &mut Views, layout: &LayoutOwned) {
        let mut before = std::mem::take(&mut self.banks);
        for facts in tracks.banks() {
            // a run that does not open yet is in the next version of the catalogue
            let Ok(described) = store.described(facts.run) else { continue };
            let run = (!facts.is_newest).then_some(facts.run);
            let (name, picked) = (group_name(facts), views.signals_of(facts.id, run));
            let same = |b: &Bank| {
                b.track == facts.id && b.run == run && b.name == name && b.picked == picked && Arc::ptr_eq(&b.described, &described)
            };
            if let Some(at) = before.iter().position(same) {
                self.banks.push(Bank { clock: facts.clock, ..before.swap_remove(at) });
            } else if let Some(TrackKindOwned::Levels(def)) = described.track_by_id(facts.id).map(|t| &t.kind) {
                let (tree, left) = tree_of(&name, def, &picked);
                self.banks.push(Bank {
                    track: facts.id,
                    run,
                    name,
                    picked,
                    tree,
                    left,
                    clock: facts.clock,
                    described: Arc::clone(&described),
                });
            }
        }
        self.banks.retain(|b| !b.tree.signals().is_empty());
        self.place((tracks, reference), views, layout);
        self.own
            .retain(|(c, _)| self.banks.iter().any(|b| b.clock == c.key()) && !tracks.has_path(c.key(), reference));
        for b in self.banks.iter().filter(|b| !tracks.has_path(b.clock, reference)) {
            if self.own.iter().all(|(c, _)| c.key() != b.clock)
                && let Some(def) = b.described.track_by_id(b.track)
                && let Some(clock) = b.described.clocks.get(&def.clock.get())
            {
                self.own.push((clock.clone().with_key(b.clock), None));
            }
        }
        // what the folded scopes hold may be other signals now
        self.folded.clear();
    }

    /// Opens as many scopes as fit, and makes the lanes in them.
    fn place(&mut self, (tracks, reference): (&Tracks, ClockKey), views: &mut Views, layout: &LayoutOwned) {
        let trees: Vec<&ScopeTree> = self.banks.iter().map(|b| &b.tree).collect();
        let place_of = |path: &Vec<String>| {
            let in_tree = |(t, tree): (usize, &&ScopeTree)| Some((t, tree.scopes().iter().position(|s| s.path == *path)?));
            trees.iter().enumerate().find_map(in_tree)
        };
        let first: Vec<(usize, usize)> = self.first.iter().filter_map(place_of).collect();
        let is_open = |path: &[String]| !layout.is_collapsed(&key_of(path));
        let open = open_scopes(&trees, ROWS_MAX, &first, |s| is_open(&s.path));
        let mut kept = std::mem::take(&mut views.banks);
        self.infos.clear();
        self.overfull.clear();
        for (t, bank) in self.banks.iter().enumerate() {
            let own_group = !tracks.has_path(bank.clock, reference);
            let info = |id: String, path: &[String]| ViewInfo { path: path.to_vec(), own_group, ..ViewInfo::new(id, bank.clock) };
            let mut next: Vec<(ScopeChild, &[String])> = vec![(ScopeChild::Scope(0), &[])];
            while let Some((child, around)) = next.pop() {
                match child {
                    ScopeChild::Scope(k) => {
                        let Some(scope) = bank.tree.scopes().get(k) else { continue };
                        if open.contains(&(t, k)) {
                            next.extend(scope.children.iter().rev().map(|c| (*c, scope.path.as_slice())));
                            continue;
                        }
                        if is_open(&scope.path) {
                            self.overfull.insert(scope.path.clone());
                        }
                        // a folded group stands by a lane in it, which is never placed
                        self.infos.push(info(format!("scope:{t}:{k}"), &scope.path));
                    }
                    ScopeChild::Signal(i) => {
                        let Some(signal) = bank.tree.signals().get(i) else { continue };
                        let id = bank.id(signal.signal);
                        let lane = match kept.remove(&id) {
                            Some(lane) if lane.name() == signal.name && lane.scope() == around => lane,
                            _ => bank.lane(signal, around),
                        };
                        views.banks.insert(id.clone(), lane);
                        self.infos.push(info(id, around));
                    }
                }
            }
        }
    }

    /// Where the lanes and the folded scopes go.
    pub(super) fn infos(&self) -> &[ViewInfo] {
        &self.infos
    }

    /// `layout` with the scopes folded that are too many to be open; None where none is.
    pub(super) fn folded_in(&self, layout: &LayoutOwned) -> Option<LayoutOwned> {
        if self.overfull.is_empty() {
            return None;
        }
        let mut layout = layout.clone();
        for path in &self.overfull {
            layout.set_collapsed(&key_of(path), true);
        }
        Some(layout)
    }

    /// The ids and names of the lanes that `layout` hides, whether their scope is open or not.
    pub(super) fn hidden(&self, layout: &LayoutOwned) -> Vec<(String, String)> {
        let hidden = layout.views.iter().filter(|v| v.hidden && v.view.starts_with(ID_PREFIX));
        let name = |id: &str| {
            let signal: u32 = id.rsplit(':').next()?.parse().ok()?;
            let bank = self.banks.iter().find(|b| b.id(signal) == id)?;
            let signal = bank.tree.signals().iter().find(|s| s.signal == signal)?;
            Some((id.to_owned(), signal.name.clone()))
        };
        hidden.filter_map(|v| name(&v.view)).collect()
    }

    /// The clocks without a map to the view's that lanes of banks count, each with its first tick.
    pub(super) fn own_clocks(&mut self, from: From<'_>, out: &mut Vec<(Clock, Tick)>) {
        out.clear();
        for (clock, start) in &mut self.own {
            if start.is_none() {
                let on_it = self.banks.iter().filter(|b| b.clock == clock.key());
                let first = on_it.filter_map(|b| {
                    let source = b.source(b.tree.signals().first()?.signal);
                    from.signals.start((from.store, from.tracks), &source)
                });
                *start = first.min();
            }
            out.push((clock.clone(), start.unwrap_or(Tick(0))));
        }
    }

    /// A person's click on the head or the row of the group `key`: a scope folded for room opens before others. True
    /// where that is all the click does; `layout` stays.
    pub(super) fn clicked(&mut self, key: &GroupKeyOwned, layout: &LayoutOwned) -> bool {
        let GroupKeyOwned::Path { segments } = key else { return false };
        let is_overfull = self.overfull.contains(segments);
        if is_overfull || layout.is_collapsed(key) {
            self.first.retain(|p| p != segments);
            if self.first.len() >= FIRST_MAX {
                self.first.remove(0);
            }
            self.first.push(segments.clone());
        }
        is_overfull
    }

    /// Lays out the rows of the folded scopes `shown`, each with its axis where it counts a clock of its own.
    pub(super) fn lay_out(
        &mut self,
        (ctx, views): (&Context, &Views),
        from: From<'_>,
        (axis, own): (&TimeAxis, OwnAxes<'_>),
        shown: &[(&[String], f32)],
    ) {
        self.folded.retain(|path, _| shown.iter().any(|(s, _)| *s == path.as_slice()));
        for (path, across) in shown {
            if !self.folded.contains_key(*path) {
                let folded = Folded::of(self.sources(path, views));
                self.folded.insert(path.to_vec(), folded);
            }
            let Some(folded) = self.folded.get_mut(*path).filter(|f| !f.sources.is_empty()) else {
                continue;
            };
            let bank = self.banks.iter().find(|b| path.starts_with(std::slice::from_ref(&b.name)));
            let own = bank.filter(|_| !self.own.is_empty()).and_then(|b| own(b.clock));
            let (clock, axis) = own.as_ref().map_or((from.clock, axis), |(c, a)| (c, a));
            let view = LogicView { axis, clock, across_px: f64::from(*across), char_px: 0.0 };
            if folded.lay_out(from, &view) {
                ctx.request_repaint();
            }
        }
    }

    /// The signals of the scope `path`: a bank's, or those of the app's lanes in it.
    fn sources(&self, path: &[String], views: &Views) -> Vec<SignalSource> {
        for bank in &self.banks {
            if let Some(scope) = bank.tree.scopes().iter().find(|s| s.path == path) {
                let signals = bank.tree.signals().get(scope.signals.clone()).unwrap_or_default();
                return signals.iter().map(|s| bank.source(s.signal)).collect();
            }
        }
        views.signals_in(path)
    }

    /// Paints what the signals of the folded scope `key` do into its row; nothing where it is no scope.
    pub(super) fn paint(&self, painter: &Painter, key: &GroupKeyOwned, (rect, o): (Rect, Orientation), theme: &Theme) {
        if let Some(folded) = self.folded_of(key) {
            crate::logic::paint_strip(painter, (rect, o), theme, &folded.strip);
        }
    }

    /// What the card of the folded scope `key` says; None where it is no scope of signals on screen.
    pub(super) fn facts(&self, key: &GroupKeyOwned) -> Option<ScopeFacts> {
        let GroupKeyOwned::Path { segments } = key else { return None };
        let folded = self.folded_of(key)?;
        Some(ScopeFacts {
            signals: folded.sources.len() + folded.left,
            left: folded.left,
            failed: folded.strip.failed(),
            is_overfull: self.overfull.contains(segments),
        })
    }

    /// The signals of the bank whose group `key` is that get no lane: past [SIGNALS_MAX].
    pub(super) fn left_out(&self, key: &GroupKeyOwned) -> usize {
        let GroupKeyOwned::Path { segments } = key else { return 0 };
        let bank = self.banks.iter().find(|b| std::slice::from_ref(&b.name) == segments.as_slice());
        bank.map_or(0, |b| b.left)
    }

    fn folded_of(&self, key: &GroupKeyOwned) -> Option<&Folded> {
        let GroupKeyOwned::Path { segments } = key else { return None };
        self.folded.get(segments).filter(|f| !f.sources.is_empty())
    }
}

impl Bank {
    /// The id its signal `signal` has as a lane, the same each time the project is opened.
    fn id(&self, signal: u32) -> String {
        let track = self.track.0;
        match self.run {
            None => format!("{ID_PREFIX}{track:016x}:{signal}"),
            Some(run) => format!("{ID_PREFIX}{track:016x}:{}:{signal}", run_text(&run)),
        }
    }

    fn source(&self, signal: u32) -> SignalSource {
        SignalSource::Bank { track: self.track, run: self.run, signal }
    }

    fn lane(&self, signal: &ScopedSignal, path: &[String]) -> SignalLane {
        let def = self.described.track_by_id(self.track).map(|t| &t.kind);
        let (mut style, mut others) = (ValueStyle::default(), Vec::new());
        if let Some(TrackKindOwned::Levels(def)) = def {
            style = style_of(def, signal.signal);
            let names = def.names.iter().filter(|n| n.signal.0 == signal.signal).skip(1);
            others = names.map(|n| n.name.clone()).collect();
        }
        SignalLane::new(signal.name.clone())
            .with(signal.name.clone(), self.source(signal.signal), style)
            .in_scope(path.iter().cloned())
            .also_called(others)
    }
}

impl Folded {
    fn of(mut sources: Vec<SignalSource>) -> Self {
        let left = sources.len().saturating_sub(SCOPE_SIGNALS_MAX);
        sources.truncate(SCOPE_SIGNALS_MAX);
        let mut seen = BTreeSet::new();
        let reads = sources.iter().filter(|s| seen.insert((s.track(), s.run()))).map(|s| (s.clone(), None)).collect();
        Self { sources, left, reads, ..Self::default() }
    }

    /// Lays its row out; true where another frame has more.
    fn lay_out(&mut self, from: From<'_>, view: &LogicView<'_>) -> bool {
        let onto = view.clock.key();
        let store = (from.store, from.tracks);
        let mut is_new = false;
        for (source, mark) in &mut self.reads {
            let now = from.signals.mark(store, source, onto);
            if now != *mark {
                is_new = true;
                if mark.is_some() && !now.zip(*mark).is_some_and(|(now, before)| now.keeps(before)) {
                    self.strip = ScopeStrip::default();
                }
                *mark = now;
            }
        }
        self.version += u64::from(is_new);
        let view = StripView {
            view: *view,
            signals: self.sources.len(),
            reads_max: SCOPE_READS_MAX,
        };
        let signal = |i: usize| from.signals.open(store, self.sources.get(i)?, onto).ok();
        self.strip.lay_out(&view, self.version, signal);
        self.strip.routes().for_each(|r| from.signals.show(r));
        !self.strip.is_whole(self.sources.len()) && !self.strip.is_away()
    }
}

/// Where a folded scope's strip goes in its group's `row`: all of it, or along its far edge where the group has tracks,
/// whose strips have the rest.
pub(super) fn scope_row(row: Rect, o: Orientation, has_tracks: bool) -> Rect {
    if !has_tracks {
        return row;
    }
    match o {
        Orientation::Horizontal => row.with_min_y((row.bottom() - BESIDE_TRACKS_PX).max(row.top())),
        Orientation::Vertical => row.with_min_x((row.right() - BESIDE_TRACKS_PX).max(row.left())),
    }
}

/// The key of the group of lanes `path`.
fn key_of(path: &[String]) -> GroupKeyOwned {
    GroupKeyOwned::Path { segments: path.to_vec() }
}

/// What the group of a bank's signals is called: its label, and its run where a newer one has the bank.
fn group_name(facts: &BankFacts) -> String {
    if facts.is_newest {
        facts.label.clone()
    } else {
        let run: String = run_text(&facts.run).chars().take(8).collect();
        format!("{} (run {run})", facts.label)
    }
}

/// A run's id in hex.
fn run_text(run: &RunId) -> String {
    format!("{:032x}{:016x}", u128::from_be_bytes(run.record), run.nonce)
}

/// The scopes of bank `def` with its signals but `picked`, in the bank's order, each where its first name stands; and how
/// many are left out past [SIGNALS_MAX].
fn tree_of(name: &str, def: &LevelsDefOwned, picked: &BTreeSet<u32>) -> (ScopeTree, usize) {
    // a number of a definition is the place plus one, 0 for none
    let place = |n: u32| usize::try_from(n).ok()?.checked_sub(1);
    let scopes: Vec<(Option<usize>, &str)> = def.scopes.iter().map(|s| (place(s.parent.0), s.name.as_str())).collect();
    let mut named = vec![None; def.signals.len()];
    for n in &def.names {
        if let Some(first) = usize::try_from(n.signal.0).ok().and_then(|i| named.get_mut(i)) {
            first.get_or_insert(n);
        }
    }
    let all = named.iter().zip(0_u32..).filter(|(_, i)| !picked.contains(i));
    let signals: Vec<ScopedSignal> = all
        .clone()
        .take(SIGNALS_MAX)
        .map(|(n, signal)| ScopedSignal {
            signal,
            scope: n.and_then(|n| place(n.scope.0)),
            name: n.map_or_else(
                || format!("signal {signal}"),
                |n| match &n.range {
                    Some(r) if r.left == r.right => format!("{}[{}]", n.name, r.left),
                    Some(r) => format!("{}[{}:{}]", n.name, r.left, r.right),
                    None => n.name.clone(),
                },
            ),
        })
        .collect();
    let left = all.count() - signals.len();
    (ScopeTree::new(name, &scopes, signals), left)
}

/// How the values of signal `signal` of `def` are written: in hex, or by the names its type gives them.
fn style_of(def: &LevelsDefOwned, signal: u32) -> ValueStyle {
    let mut style = ValueStyle::of(Radix::Hex);
    let signal = usize::try_from(signal).ok().and_then(|i| def.signals.get(i));
    let names = signal.and_then(|s| def.value_names.get(usize::try_from(s.value_names.0).ok()?.checked_sub(1)?));
    if let Some(names) = names {
        style.names = names.names.iter().map(|n| (n.levels.clone(), n.name.clone())).collect();
    }
    style
}
