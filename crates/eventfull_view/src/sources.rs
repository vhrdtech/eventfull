//! Where a lane's layers come from (TL-204), and the lane head's badge that says it.
//!
//! Each layer of a track comes with the project its data lies in, the projects that show it, whether it is hidden and
//! by what, or missing, and whether each project opens alone. The badge names them in forms from longest to shortest,
//! so the narrowest head still says it.
//!
//! [ProjectNames] names the open project's references once per change of the project: the host's names first, else
//! the file a reference was found at or recorded, else a short id. It names the project's runs the host names
//! ([ProjectNames::with_runs]): a lane holding several of them, such as recordings placed one after another on one
//! track, says so in its badge and names each in its rows (TL-241). [LaneSources::of] reads a lane's whole stack, hidden
//! layers included, top first. A lane of a project kept apart ([eventfull_store::LaneTrack]) stacks that project's layers
//! alone, so its badge names its project. [LaneSources::groups] gathers the rows by the project holding their data
//! (TL-327): a track written in pieces, one run each, lists as one row of its project with its runs folded under it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eventfull_core::{ClockSpan, Layer, ProjectId, RunId};
use eventfull_store::{Apart, LaneTrack, Store};
use eventfull_time::{Clock, ClockKey, Tick, TickSpan};

use crate::exact::Grid;
use crate::spans::Spans;
use crate::time_text::{clock_time, duration};

/// The host's names for projects: none leaves a project its file's name.
pub type NameHook = Box<dyn Fn(ProjectId) -> Option<String> + Send + Sync>;

/// The host's names for runs (TL-241): a run it names is told apart in its lane's badge and rows; none leaves a run
/// unnamed, as its project's.
pub type RunNameHook = Box<dyn Fn(RunId) -> Option<String> + Send + Sync>;

/// What the open project is called when the host names it nothing.
pub const OWN_NAME: &str = "this project";
/// What a place looked at reads as when it is the open project's folder; a place inside it reads relative to it.
pub const FOLDER_NAME: &str = "this project's folder";

/// Whether a project opens alone, and why not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// It opens alone, read only ([Store::referenced]).
    Alone(ProjectId),
    /// It does not: the reason, for a disabled control.
    Off(String),
}

/// A project named, and whether it opens alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The project.
    pub id: ProjectId,
    /// Its name.
    pub name: String,
    /// Whether it opens alone.
    pub open: Open,
}

#[derive(Debug, Clone)]
struct Known {
    name: String,
    /// Where it was found; none for a missing one
    found: Option<PathBuf>,
    /// Every place looked at, for a missing one, inside the open project's folder relative to it
    looked: Vec<String>,
}

/// The open project and every project it references at any depth, named; made again when the project's version moves.
#[derive(Debug, Clone)]
pub struct ProjectNames {
    own: Named,
    known: BTreeMap<ProjectId, Known>,
    /// The runs the host names (TL-241).
    runs: BTreeMap<RunId, String>,
    version: u64,
}

/// The file name of `path` without its extension, if it has one.
fn stem(path: &Path) -> Option<String> {
    path.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).map(str::to_owned)
}

/// A project's id, short: its first 4 bytes in hex.
pub fn short_id(id: ProjectId) -> String {
    id.0.iter().take(4).map(|b| format!("{b:02x}")).collect::<Vec<_>>().concat()
}

impl ProjectNames {
    /// The names of `store`'s project and its references, the host's from `hook` first.
    pub fn of(store: &Store, hook: Option<&NameHook>) -> Self {
        let host = |p| hook.and_then(|h| h(p));
        let own_id = store.project().id();
        let own = Named {
            id: own_id,
            name: host(own_id).unwrap_or_else(|| OWN_NAME.to_owned()),
            open: Open::Off(format!("{OWN_NAME}, open already")),
        };
        let folder = store.path().and_then(Path::parent);
        let shown = |p: &Path| match folder.map(|f| p.strip_prefix(f)) {
            Some(Ok(rel)) if rel.as_os_str().is_empty() => FOLDER_NAME.to_owned(),
            Some(Ok(rel)) => rel.display().to_string(),
            _ => p.display().to_string(),
        };
        let mut known = BTreeMap::new();
        for r in store.references() {
            if r.project == own_id || known.contains_key(&r.project) {
                continue;
            }
            let file = r.found.as_deref().and_then(stem).or_else(|| stem(Path::new(&r.recorded)));
            let name = host(r.project).or(file).unwrap_or_else(|| short_id(r.project));
            let looked = r.looked.iter().map(|l| shown(&l.path)).collect();
            known.insert(r.project, Known { name, found: r.found, looked });
        }
        Self {
            own,
            known,
            runs: BTreeMap::new(),
            version: store.project().version(),
        }
    }

    /// These names with each run of `store`'s project that `hook` names, hidden runs included (TL-241).
    #[must_use]
    pub fn with_runs(mut self, store: &Store, hook: Option<&RunNameHook>) -> Self {
        self.runs.clear();
        if let Some(hook) = hook {
            let state = store.project().state();
            self.runs.extend(state.runs.keys().filter_map(|run| Some((*run, hook(*run)?))));
        }
        self
    }

    /// Run `run`'s name, where the host names it (TL-241).
    pub fn run(&self, run: RunId) -> Option<&str> {
        self.runs.get(&run).map(String::as_str)
    }

    /// The project's version these names were read at: a store whose version differs may name them otherwise.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Project `id` named, and whether it opens alone.
    pub fn named(&self, id: ProjectId) -> Named {
        if id == self.own.id {
            return self.own.clone();
        }
        let Some(k) = self.known.get(&id) else {
            let name = short_id(id);
            return Named {
                id,
                name,
                open: Open::Off("not referenced by this project".to_owned()),
            };
        };
        let open = if k.found.is_some() {
            Open::Alone(id)
        } else if k.looked.is_empty() {
            Open::Off("not found".to_owned())
        } else {
            Open::Off(format!("not found; looked at {}", k.looked.join(", ")))
        };
        Named { id, name: k.name.clone(), open }
    }

    /// Every project the open project references at any depth, named, by name.
    pub fn referenced(&self) -> Vec<Named> {
        let mut all: Vec<Named> = self.known.keys().map(|p| self.named(*p)).collect();
        all.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
        all
    }
}

/// One layer of a track, top first, with where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRow {
    /// The run it shows.
    pub run: RunId,
    /// The run's name, where the host names it (TL-241).
    pub run_name: Option<String>,
    /// Where it shows on its clock; none for everywhere.
    pub range: Option<ClockSpan>,
    /// The project whose file holds its data.
    pub data_in: Named,
    /// The project whose put or pin shows it, when another than [Self::data_in].
    pub shown_by: Option<Named>,
    /// The projects referenced on the way to it, nearest first, the one that shows it left out; empty for the open
    /// project's own.
    pub via: Vec<Named>,
    /// The project of the put that hides it; none for a layer shown.
    pub hidden_by: Option<Named>,
    /// The name of the run whose put hides it, where the host names that run (TL-241).
    pub hidden_by_run: Option<String>,
    /// Its data, or a project on the way to it, was not found.
    pub missing: bool,
    /// The open project's own put or pin shows it.
    pub own: bool,
}

impl SourceRow {
    fn of(l: &Layer, names: &ProjectNames) -> Self {
        let s = &l.source;
        let data_in = names.named(s.data_in);
        let shown_by = (s.shown_by != s.data_in).then(|| names.named(s.shown_by));
        let via = s.via.iter().filter(|p| **p != s.shown_by).map(|p| names.named(*p)).collect();
        Self {
            run: l.run,
            run_name: names.run(l.run).map(str::to_owned),
            range: l.range,
            data_in,
            shown_by,
            via,
            hidden_by: l.hidden_by.map(|h| names.named(h.project)),
            hidden_by_run: l.hidden_by.and_then(|h| names.run(h.put.run)).map(str::to_owned),
            missing: s.missing,
            own: l.is_own() && s.data_in == names.own.id,
        }
    }

    /// The row's state in a few words: shown, hidden by a named run or else a project, or missing.
    pub fn state(&self) -> String {
        match (&self.hidden_by, self.missing) {
            (_, true) => "missing".to_owned(),
            (Some(by), false) => format!("hidden by {}", self.hidden_by_run.as_deref().unwrap_or(&by.name)),
            (None, false) => "shown".to_owned(),
        }
    }

    /// What its run is called: the host's name for it, else "run" and the short of its id.
    pub fn run_label(&self) -> String {
        self.run_name.clone().unwrap_or_else(|| {
            let RunId { record: [a, b, c, d, ..], nonce } = self.run;
            format!("run {a:02x}{b:02x}{c:02x}{d:02x}-{:04x}", nonce & 0xffff)
        })
    }

    /// Who shows it and the projects on the way to it, "put by bench · via rig-a"; none for one its own project shows
    /// and the open project reaches at once.
    pub fn way(&self) -> Option<String> {
        let by = self.shown_by.as_ref().map(|n| format!("put by {}", n.name));
        let names: Vec<&str> = self.via.iter().map(|n| n.name.as_str()).collect();
        let via = (!names.is_empty()).then(|| format!("via {}", names.join(", ")));
        let both: Vec<String> = by.into_iter().chain(via).collect();
        (!both.is_empty()).then(|| both.join(" · "))
    }

    /// When it shows: "at all times", or from and to on its clock as `clocks` gives it, "over a span" of a clock it
    /// does not give.
    pub fn times<'c>(&self, clocks: impl Fn(ClockKey) -> Option<&'c Clock>) -> String {
        let Some(range) = self.range else { return ALL_TIMES.to_owned() };
        clocks(range.clock).map_or_else(
            || spans_of(1),
            |c| format!("{} – {}", clock_time(c, range.span.start(), None), clock_time(c, range.span.end(), None)),
        )
    }
}

/// What a layer without a range reads as.
const ALL_TIMES: &str = "at all times";

/// `n` stretches of a clock that is not given.
fn spans_of(n: usize) -> String {
    if n == 1 {
        "over a span".to_owned()
    } else {
        format!("over {n} spans")
    }
}

/// The layers of a lane whose data lies in one project (TL-327), top first: one row of the lane's layers list, its runs
/// folded under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceGroup<'a> {
    /// The project whose file holds their data.
    pub data_in: &'a Named,
    /// Its layers, top first; never empty.
    pub rows: Vec<&'a SourceRow>,
}

impl SourceGroup<'_> {
    /// How many runs its layers show: a run put over several spans is one.
    pub fn runs(&self) -> usize {
        self.rows.iter().map(|r| r.run).collect::<BTreeSet<RunId>>().len()
    }

    /// The group's state in a few words: its layers' own where they agree, else how many are shown, hidden and
    /// missing, "38 shown · 2 hidden by bench"; layers hidden by several are counted alone.
    pub fn state(&self) -> String {
        let states: BTreeSet<String> = self.rows.iter().map(|r| r.state()).collect();
        if states.len() == 1 {
            return states.into_iter().next().unwrap_or_default();
        }
        let missing = self.rows.iter().filter(|r| r.missing).count();
        let hidden: Vec<String> = self.rows.iter().filter(|r| !r.missing && r.hidden_by.is_some()).map(|r| r.state()).collect();
        let shown = self.rows.len().saturating_sub(missing + hidden.len());
        let by = match hidden.split_first() {
            Some((one, rest)) if rest.iter().all(|s| s == one) => one.as_str(),
            _ => "hidden",
        };
        [(shown, "shown"), (hidden.len(), by), (missing, "missing")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, word)| format!("{n} {word}"))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Who shows its layers and by which way, where all agree ([SourceRow::way]); none where they differ, for each
    /// row to say.
    pub fn way(&self) -> Option<String> {
        let first = self.rows.first()?.way();
        self.rows.iter().all(|r| r.way() == first).then_some(first).flatten()
    }

    /// How much time its layers cover: "at all times" when one has no range, else the length of their ranges, those
    /// that overlap or touch counted once, "over 40 s", "over 40 s in 3 stretches". `clocks` gives a range's clock;
    /// ranges of one it does not give are counted. Several clocks' are written one after another.
    pub fn coverage<'c>(&self, clocks: impl Fn(ClockKey) -> Option<&'c Clock>) -> String {
        let mut ranges: BTreeMap<ClockKey, Vec<TickSpan>> = BTreeMap::new();
        for r in &self.rows {
            let Some(range) = r.range else { return ALL_TIMES.to_owned() };
            ranges.entry(range.clock).or_default().push(range.span);
        }
        let each = ranges.into_iter().map(|(clock, spans)| {
            let spans = Spans::new(spans);
            let n = spans.len();
            let Some(grid) = clocks(clock).and_then(Grid::of) else {
                return spans_of(n);
            };
            let ticks = spans
                .as_slice()
                .iter()
                .fold(0_i64, |sum, s| sum.saturating_add(s.end().0.saturating_sub(s.start().0)));
            let length = duration(grid.between(grid.tick(Tick(ticks)), grid.tick(Tick(0))));
            if n == 1 {
                format!("over {length}")
            } else {
                format!("over {length} in {n} stretches")
            }
        });
        each.collect::<Vec<_>>().join(" and ")
    }
}

/// How a [Badge] reads at a glance, the most pressing first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tone {
    /// Several runs of the open project that the host names lie on the lane, each shown (TL-241).
    Runs,
    /// A layer lies in another project; none is hidden or missing.
    Referenced,
    /// A layer is hidden; none is missing.
    Hidden,
    /// A layer's data is missing.
    Missing,
}

/// A lane head's badge: its tone, and its text from longest to shortest; the shortest that fits is drawn, the icon
/// alone where none does, the longest as its tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    /// How it reads at a glance.
    pub tone: Tone,
    /// Its texts, longest first, each shorter than the one before; never empty.
    pub forms: Vec<String>,
}

/// A lane's layers top first, and its head's badge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSources {
    /// Every layer, hidden ones included, top first.
    pub rows: Vec<SourceRow>,
    /// None when every layer lies in the open project and is shown, at most one of them a run the host names.
    pub badge: Option<Badge>,
}

/// `n` and a noun, plural from 2.
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl LaneSources {
    /// The layers of lane `lane` in `store`, the projects in `apart` kept apart, named by `names`.
    pub fn read(store: &Store, lane: LaneTrack, apart: &Apart, names: &ProjectNames) -> Self {
        Self::of(&store.stack_in(lane, apart), names)
    }

    /// `stack`, bottom first as [Store::stack] gives it, as rows top first and a badge.
    pub fn of(stack: &[Layer], names: &ProjectNames) -> Self {
        let rows: Vec<SourceRow> = stack.iter().rev().map(|l| SourceRow::of(l, names)).collect();
        let badge = Self::badge(&rows);
        Self { rows, badge }
    }

    /// The rows by the project holding their data, each group where its topmost layer lies (TL-327).
    pub fn groups(&self) -> Vec<SourceGroup<'_>> {
        let mut groups: Vec<SourceGroup<'_>> = Vec::new();
        for row in &self.rows {
            match groups.iter_mut().find(|g| g.data_in.id == row.data_in.id) {
                Some(g) => g.rows.push(row),
                None => groups.push(SourceGroup { data_in: &row.data_in, rows: vec![row] }),
            }
        }
        groups
    }

    fn badge(rows: &[SourceRow]) -> Option<Badge> {
        let mut projects: Vec<&str> = Vec::new();
        for r in rows.iter().filter(|r| !r.own) {
            if !projects.contains(&r.data_in.name.as_str()) {
                projects.push(&r.data_in.name);
            }
        }
        let mut runs: Vec<&str> = Vec::new();
        for name in rows.iter().filter(|r| r.own).filter_map(|r| r.run_name.as_deref()) {
            if !runs.contains(&name) {
                runs.push(name);
            }
        }
        let several = runs.len() > 1;
        let hidden = rows.iter().filter(|r| r.hidden_by.is_some()).count();
        let missing = rows.iter().filter(|r| r.missing).count();
        let tone = if missing > 0 {
            Tone::Missing
        } else if hidden > 0 {
            Tone::Hidden
        } else if !projects.is_empty() {
            Tone::Referenced
        } else if several {
            Tone::Runs
        } else {
            return None;
        };
        let counts: Vec<String> = [(hidden, "hidden"), (missing, "missing")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, word)| format!("{n} {word}"))
            .collect();
        let line = |head: Option<String>| head.into_iter().chain(counts.iter().cloned()).collect::<Vec<_>>().join(" · ");
        let mut forms = Vec::new();
        if !projects.is_empty() {
            forms.push(line(Some(projects.join(", "))));
            if projects.len() > 1 {
                forms.push(line(Some(count(projects.len(), "project", "projects"))));
            }
        } else if several {
            forms.push(line(Some(runs.join(", "))));
            forms.push(line(Some(count(runs.len(), "run", "runs"))));
        } else {
            forms.push(line(None));
        }
        // the one fact that matters most, alone
        let alone = match (missing, projects.as_slice()) {
            (1.., _) => format!("{missing} missing"),
            (0, [one]) => (*one).to_owned(),
            (0, []) if hidden > 0 => format!("{hidden} hidden"),
            (0, []) => count(runs.len(), "run", "runs"),
            (0, many) => count(many.len(), "project", "projects"),
        };
        forms.push(alone);
        forms.dedup();
        Some(Badge { tone, forms })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_core::{FactRef, Hider, Shows, Source};
    use eventfull_time::{ClockOrigin, Rate};
    use exact_units::Magnitude;

    fn id(b: u8) -> ProjectId {
        ProjectId([b; 16])
    }

    fn names() -> ProjectNames {
        let known = |name: &str, found: bool| Known {
            name: name.to_owned(),
            found: found.then(|| PathBuf::from(format!("{name}.wwt"))),
            looked: vec![format!("/a/{name}.wwt")],
        };
        ProjectNames {
            own: Named {
                id: id(0),
                name: OWN_NAME.to_owned(),
                open: Open::Off("own".to_owned()),
            },
            known: BTreeMap::from([
                (id(1), known("bench", true)),
                (id(2), known("rig-a", true)),
                (id(3), known("rig-b", false)),
            ]),
            runs: BTreeMap::from([(run(5), "take-1.wav".to_owned()), (run(6), "take-2.wav".to_owned())]),
            version: 0,
        }
    }

    fn run(b: u8) -> RunId {
        RunId { record: [b; 16], nonce: 0 }
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Is {
        Shown,
        Hidden,
        Missing,
    }

    fn layer(run: u8, shown_by: u8, data_in: u8, is: Is) -> Layer {
        let missing = is == Is::Missing;
        let put = FactRef { run: RunId { record: [run; 16], nonce: 0 }, ordinal: 0 };
        let via = if shown_by == 0 { vec![] } else { vec![id(shown_by)] };
        Layer {
            run: RunId { record: [run; 16], nonce: 0 },
            by: Shows::Put(put),
            range: None,
            concurrent: false,
            source: Source {
                shown_by: id(shown_by),
                data_in: id(data_in),
                via,
                missing,
                from: None,
            },
            hidden_by: (is == Is::Hidden).then_some(Hider { project: id(0), put }),
        }
    }

    /// Own layers, all shown: no badge, while at most one is a run the host names.
    #[test]
    fn own_and_shown_has_no_badge() {
        let s = LaneSources::of(&[layer(1, 0, 0, Is::Shown)], &names());
        assert_eq!(s.badge, None);
        assert_eq!(s.rows.len(), 1);
        let s = LaneSources::of(&[layer(5, 0, 0, Is::Shown), layer(3, 0, 0, Is::Shown)], &names());
        assert_eq!(s.badge, None, "a run the host does not name is not counted");
    }

    /// Two runs the host names on one lane, both shown: the badge names them, then counts them (TL-241).
    #[test]
    fn several_named_runs_are_named_then_counted() {
        let s = LaneSources::of(&[layer(5, 0, 0, Is::Shown), layer(6, 0, 0, Is::Shown)], &names());
        let b = s.badge.expect("a badge");
        assert_eq!(b.tone, Tone::Runs);
        assert_eq!(b.forms, ["take-2.wav, take-1.wav", "2 runs"]);
        let named: Vec<Option<&str>> = s.rows.iter().map(|r| r.run_name.as_deref()).collect();
        assert_eq!(named, [Some("take-2.wav"), Some("take-1.wav")], "top first");
    }

    /// A named run hidden by another's put reads as hidden by that run, counted beside the names (TL-241).
    #[test]
    fn a_run_hidden_by_a_named_run_says_which() {
        let mut under = layer(5, 0, 0, Is::Hidden);
        under.hidden_by = Some(Hider { project: id(0), put: FactRef { run: run(6), ordinal: 0 } });
        let s = LaneSources::of(&[under, layer(6, 0, 0, Is::Shown)], &names());
        let b = s.badge.expect("a badge");
        assert_eq!(
            (b.tone, b.forms.as_slice()),
            (
                Tone::Hidden,
                [
                    "take-2.wav, take-1.wav · 1 hidden".to_owned(),
                    "2 runs · 1 hidden".to_owned(),
                    "1 hidden".to_owned()
                ]
                .as_slice()
            )
        );
        assert_eq!(s.rows.get(1).map(SourceRow::state).as_deref(), Some("hidden by take-2.wav"));
    }

    /// An own rerun over a referenced layer: the referenced project named, the hidden one counted.
    #[test]
    fn a_hidden_referenced_layer_is_named_and_counted() {
        let s = LaneSources::of(&[layer(1, 1, 1, Is::Hidden), layer(2, 0, 0, Is::Shown)], &names());
        let b = s.badge.expect("a badge");
        assert_eq!(b.tone, Tone::Hidden);
        assert_eq!(b.forms, ["bench · 1 hidden", "bench"]);
        assert_eq!(s.rows.first().map(|r| r.own), Some(true), "top first");
        assert_eq!(s.rows.get(1).map(SourceRow::state).as_deref(), Some("hidden by this project"));
    }

    /// Two projects, one missing: the names fold into a count, the missing one stands alone last; it does not open.
    #[test]
    fn names_fold_and_missing_stands_alone() {
        let s = LaneSources::of(&[layer(1, 1, 1, Is::Shown), layer(2, 3, 3, Is::Missing)], &names());
        let b = s.badge.expect("a badge");
        assert_eq!(b.tone, Tone::Missing);
        assert_eq!(b.forms, ["rig-b, bench · 1 missing", "2 projects · 1 missing", "1 missing"]);
        let top = s.rows.first().expect("a row");
        assert_eq!(top.state(), "missing");
        assert_eq!(top.data_in.open, Open::Off("not found; looked at /a/rig-b.wwt".to_owned()));
        assert_eq!(s.rows.get(1).map(|r| r.data_in.open.clone()), Some(Open::Alone(id(1))));
    }

    /// A put from a project whose data lies in another: both named; only own layers hidden reads as hidden.
    #[test]
    fn shown_by_another_and_hidden_only() {
        let s = LaneSources::of(&[layer(1, 1, 2, Is::Shown)], &names());
        let r = s.rows.first().expect("a row");
        assert_eq!(r.shown_by.as_ref().map(|n| n.name.as_str()), Some("bench"));
        assert!(r.via.is_empty(), "the project that shows it is left out of via");
        let s = LaneSources::of(&[layer(1, 0, 0, Is::Hidden), layer(2, 0, 0, Is::Shown)], &names());
        let b = s.badge.expect("a badge");
        assert_eq!((b.tone, b.forms), (Tone::Hidden, vec!["1 hidden".to_owned()]));
    }

    fn host_clock() -> Clock {
        let rate = Rate::new(Magnitude::ratio(1000, 1));
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::RunStart, rate, "host".to_owned()).expect("a clock")
    }

    /// `layer` shown over seconds `from..to` of the host's clock.
    fn over(mut layer: Layer, (from, to): (i64, i64)) -> Layer {
        let span = TickSpan::new(Tick(from * 1000), Tick(to * 1000)).expect("a span");
        layer.range = Some(ClockSpan { clock: host_clock().key(), span });
        layer
    }

    /// A project's runs, another's layer between them: two groups, each where its topmost layer lies, with its runs
    /// counted and the time they cover, overlaps and neighbours once.
    #[test]
    fn a_projects_layers_are_one_group() {
        let shown = |run, project, range| over(layer(run, 0, project, Is::Shown), range);
        let stack = [
            shown(1, 1, (0, 2)),
            shown(2, 1, (2, 3)),
            shown(3, 2, (0, 1)),
            shown(1, 1, (5, 6)),
            shown(4, 1, (5, 7)),
        ];
        let s = LaneSources::of(&stack, &names());
        let clock = host_clock();
        let clocks = |k| (k == clock.key()).then_some(&clock);
        let groups: Vec<(&str, usize, usize, String, String)> = s
            .groups()
            .iter()
            .map(|g| (g.data_in.name.as_str(), g.rows.len(), g.runs(), g.state(), g.coverage(clocks)))
            .collect();
        let shown = || "shown".to_owned();
        let want = [
            ("bench", 4, 3, shown(), format!("over {} in 2 stretches", secs(5.0))),
            ("rig-a", 1, 1, shown(), format!("over {}", secs(1.0))),
        ];
        assert_eq!(groups, want);
        assert_eq!(
            s.groups().first().map(|g| g.coverage(|_| None)).as_deref(),
            Some("over 2 spans"),
            "a clock not given"
        );
    }

    fn secs(s: f64) -> String {
        duration(eventfull_time::FloatSecs::of(s)).to_string()
    }

    /// A group's state: one word where its layers agree, else each counted, the hider named while it is one; a layer
    /// without a range covers all times.
    #[test]
    fn a_groups_state_counts_what_differs() {
        let state = |stack: &[Layer]| LaneSources::of(stack, &names()).groups().first().map(SourceGroup::state).expect("a group");
        let hidden = |run| layer(run, 0, 1, Is::Hidden);
        assert_eq!(state(&[hidden(1), hidden(2)]), "hidden by this project");
        let mixed = [hidden(1), layer(2, 0, 1, Is::Shown), hidden(3), layer(4, 0, 1, Is::Missing)];
        assert_eq!(state(&mixed), "1 shown · 2 hidden by this project · 1 missing");
        let mut other = hidden(5);
        other.hidden_by = Some(Hider { project: id(2), put: FactRef { run: run(9), ordinal: 0 } });
        assert_eq!(state(&[hidden(1), other, layer(2, 0, 1, Is::Shown)]), "1 shown · 2 hidden", "two hiders");
        let s = LaneSources::of(&[over(layer(1, 0, 1, Is::Shown), (0, 1)), layer(2, 0, 1, Is::Shown)], &names());
        assert_eq!(s.groups().first().map(|g| g.coverage(|_| None)).as_deref(), Some("at all times"));
    }

    /// The way to a group's layers is the group's where they agree, else each row's own.
    #[test]
    fn a_groups_way_is_said_once_where_its_layers_agree() {
        let way = |stack: &[Layer]| LaneSources::of(stack, &names()).groups().first().and_then(SourceGroup::way);
        assert_eq!(way(&[layer(1, 1, 2, Is::Shown), layer(2, 1, 2, Is::Shown)]).as_deref(), Some("put by bench"));
        assert_eq!(way(&[layer(1, 1, 2, Is::Shown), layer(2, 2, 2, Is::Shown)]), None, "one shows itself");
    }

    /// A run in the fold reads by its name, else its short id, with its times on the clock.
    #[test]
    fn a_run_in_the_fold_has_a_name_and_its_times() {
        let s = LaneSources::of(&[over(layer(5, 0, 0, Is::Shown), (1, 2)), layer(1, 0, 0, Is::Shown)], &names());
        let clock = host_clock();
        let rows: Vec<(String, String)> = s.rows.iter().map(|r| (r.run_label(), r.times(|_| Some(&clock)))).collect();
        let want = [("run 01010101-0000", "at all times"), ("take-1.wav", "0:00:01.000 – 0:00:02.000")];
        assert_eq!(rows, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }

    /// A project not referenced, and the open one, do not open alone.
    #[test]
    fn own_and_unknown_do_not_open() {
        let n = names();
        assert!(matches!(n.named(id(0)).open, Open::Off(_)));
        assert_eq!(n.named(id(9)).name, "09090909");
        let all: Vec<String> = n.referenced().into_iter().map(|p| p.name).collect();
        assert_eq!(all, ["bench", "rig-a", "rig-b"], "by name");
    }
}
