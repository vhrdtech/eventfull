//! Other projects' runs in a project's view: the project it rests on ([Create::base](crate::Create)) and the projects
//! it references ([Reference](crate::Reference)).
//!
//! The model applies no file: the host offers each project's model it found ([ProjectModel::offer]), already resolved
//! with its own references, or that it found none. A project referenced whole, and the base, put their runs, user
//! items, manual map segments and actors into this model's state beneath its own: an own call that changes one of
//! them keeps its version, also when the reference goes. A project referenced by put alone gives the state of the runs
//! a put names `from` it. Their layers lie in bands beneath the project's own ([ProjectModel::stack]).
//!
//! A call that changes the data of a run held elsewhere is refused ([Refusal::WrittenElsewhere]); puts of it `from`
//! the project that reaches it, their withdrawals and pins are the project's own.

use std::collections::{BTreeMap, BTreeSet};
use std::string::String;
use std::sync::Arc;
use std::vec::Vec;

use eventfull_time::Tick;

use crate::entry::{AbsorbOwned, CallOwned, Dereference, EntryRef, ProjectId, ReferenceOwned, RunExtent};
use crate::ids::{ClockRef, RunId};
use crate::layers::Source;
use crate::model::{ProjectModel, Subject};
use crate::project::{Missing, Refusal};
use crate::user::ActorId;

/// A project referenced, as its newest [Reference](crate::Reference) in force says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceState {
    /// Where its file lay when the reference was written, relative to the project file's folder.
    pub path: String,
    /// Its whole view lies beneath the project's own; else only the runs a put names `from` it.
    pub whole: bool,
    /// What its runs covered when the reference was written: where their holes end while it is not found.
    pub extents: Vec<RunExtent>,
}

impl ReferenceState {
    /// The reference of project `project` that records this state.
    pub fn call(&self, project: ProjectId) -> ReferenceOwned {
        ReferenceOwned {
            project,
            path: self.path.clone(),
            whole: self.whole,
            extents: self.extents.clone(),
        }
    }
}

/// The copy of a referenced project's file beside the project's own ([Absorb](crate::Absorb)): every entry of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AbsorbedState {
    /// The runs whose data the copy holds.
    pub runs: BTreeSet<RunId>,
}

/// Where a run of another project's file has its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Foreign {
    pub data_in: ProjectId,
    pub missing: bool,
}

/// What the bands beneath put into a model's state and its own calls have not changed since.
#[derive(Debug, Clone, Default)]
pub(crate) struct Contributed {
    pub runs: BTreeSet<RunId>,
    pub items: BTreeSet<EntryRef>,
    pub segments: BTreeSet<(ClockRef, ClockRef, Tick)>,
    pub actors: BTreeSet<ActorId>,
}

impl ProjectModel {
    /// Project `project`'s model as the host found it, resolved with its own references; None when it found none.
    /// A reference or a base that names it takes it from here, now and when a later call names it.
    pub fn offer(&mut self, project: ProjectId, model: Option<Arc<Self>>) {
        self.offered.insert(project, model);
        if self.needs(project) {
            self.remerge();
        }
    }

    /// Whether `project`'s model is needed: the project rests on it or references it.
    pub fn needs(&self, project: ProjectId) -> bool {
        self.base() == Some(project) || self.state.references.contains_key(&project)
    }

    /// The projects whose models this one needs and was not offered, or was offered as not found.
    pub fn unresolved(&self) -> Vec<ProjectId> {
        let needed = self.base().into_iter().chain(self.state.references.keys().copied());
        needed.filter(|p| self.offered.get(p).is_none_or(Option::is_none)).collect()
    }

    /// Whether the host offered `project`'s model, found or not.
    pub fn was_offered(&self, project: ProjectId) -> bool {
        self.offered.contains_key(&project)
    }

    /// Whether a project lies beneath this one: a base or a project referenced whole, found or not.
    pub(crate) fn rests_on_others(&self) -> bool {
        self.base().is_some() || self.state.references.values().any(|r| r.whole)
    }

    /// The model offered for `project`, if it was found.
    pub fn referenced(&self, project: ProjectId) -> Option<&Arc<Self>> {
        self.offered.get(&project)?.as_ref()
    }

    /// The project whose file holds run `run`'s data: this project for one of its own; None for a run its view doesn't
    /// know. A copy beside this project's file ([Absorb](crate::Absorb)) is still that project's file.
    pub fn data_in(&self, run: RunId) -> Option<ProjectId> {
        match self.foreign_of(run) {
            Some(f) => Some(f.data_in),
            None => self.state.runs.contains_key(&run).then_some(self.project),
        }
    }

    /// Whether run `run` is of another project's view, read only here: one of a band beneath, or put `from` another
    /// project.
    pub fn is_foreign(&self, run: RunId) -> bool {
        self.contributed.runs.contains(&run) || self.foreign.contains_key(&run)
    }

    /// The source of a layer of this project's own showing `run`, from `from` when a put names it.
    pub(crate) fn source_of(&self, run: RunId, from: Option<ProjectId>) -> Source {
        let own = Foreign { data_in: self.project, missing: false };
        let f = match from {
            None => self.foreign_of(run).unwrap_or(own),
            Some(x) => self.foreign_of(run).unwrap_or(Foreign { data_in: x, missing: true }),
        };
        Source {
            shown_by: self.project,
            data_in: f.data_in,
            via: Vec::new(),
            missing: f.missing,
            from,
        }
    }

    /// The bands beneath, bottom first: the base, then each project referenced whole in the order of its first
    /// reference; those not found are left out.
    pub(crate) fn bands(&self) -> Vec<(ProjectId, &Self)> {
        let mut whole: Vec<(u64, ProjectId)> = self
            .state
            .references
            .iter()
            .filter(|(p, r)| r.whole && Some(**p) != self.base())
            .map(|(p, _)| (self.first_ref.get(p).copied().unwrap_or(u64::MAX), *p))
            .collect();
        whole.sort();
        let order = self.base().into_iter().chain(whole.into_iter().map(|(_, p)| p));
        order.filter_map(|p| Some((p, self.referenced(p)?.as_ref()))).collect()
    }

    /// The model of a band, at any depth, whose project is `project`.
    pub(crate) fn holder(&self, project: ProjectId) -> Option<&Self> {
        self.bands().into_iter().find_map(|(p, m)| if p == project { Some(m) } else { m.holder(project) })
    }

    /// The spans run `run` covered, one per clock, as the references in force record them: where the holes of a run
    /// of a project not found end. Empty when no reference records it.
    pub fn recorded_extents(&self, run: RunId) -> Vec<eventfull_time::ClockSpan> {
        let mut spans: Vec<eventfull_time::ClockSpan> = Vec::new();
        let mut clocks = BTreeSet::new();
        for e in self.state.references.values().flat_map(|r| &r.extents).filter(|e| e.run == run) {
            if clocks.insert(e.span.clock) {
                spans.push(e.span);
            }
        }
        spans
    }

    /// The data of run `run` held elsewhere.
    fn foreign_of(&self, run: RunId) -> Option<Foreign> {
        self.foreign.get(&run).copied()
    }

    /// A reference made or relinked; a dereference, or the reference it replaced, undoes it.
    pub(crate) fn reference(&mut self, r: &ReferenceOwned) -> Result<Vec<CallOwned>, Refusal> {
        if r.project == self.project {
            return Err(Refusal::Missing(Missing::Reference(r.project)));
        }
        let new = ReferenceState { path: r.path.clone(), whole: r.whole, extents: r.extents.clone() };
        let old = self.state.references.insert(r.project, new);
        let whole_before = old.as_ref().is_some_and(|o| o.whole);
        // a run that a withheld put names from it left the view with the reference
        let back = old.is_none() && self.state.withheld.values().any(|p| p.from == Some(r.project));
        if whole_before != r.whole || back {
            self.remerge();
            if let Err(e) = self.pins_hold() {
                match &old {
                    Some(o) => _ = self.state.references.insert(r.project, o.clone()),
                    None => _ = self.state.references.remove(&r.project),
                }
                self.remerge();
                return Err(e);
            }
        }
        self.first_ref.entry(r.project).or_insert(self.applied);
        Ok(vec![match old {
            Some(o) => CallOwned::Reference(o.call(r.project)),
            None => CallOwned::Dereference(Dereference { project: r.project }),
        }])
    }

    /// A reference dropped; the reference undoes it. Refused while a put names its project or a pin names a run only
    /// it reaches ([Refusal::Shown]). A withheld put does not count: it can't be shown while the reference is gone.
    pub(crate) fn dereference(&mut self, project: ProjectId) -> Result<Vec<CallOwned>, Refusal> {
        let Some(old) = self.state.references.get(&project).cloned() else {
            return Err(Refusal::Missing(Missing::Reference(project)));
        };
        if let Some(at) = self.state.puts.iter().find(|(_, p)| p.from == Some(project)).map(|(at, _)| *at) {
            return Err(Refusal::Shown { run: at.run });
        }
        self.state.references.remove(&project);
        self.remerge();
        if let Err(e) = self.pins_hold() {
            self.state.references.insert(project, old);
            self.remerge();
            return Err(e);
        }
        Ok(vec![CallOwned::Reference(old.call(project))])
    }

    /// A copy of a project's file laid beside this one's, replacing one before; nothing undoes it. The project may
    /// be referenced at any depth, beneath a project not found now: any other than this one is taken.
    pub(crate) fn absorb(&mut self, a: &AbsorbOwned) -> Result<Vec<CallOwned>, Refusal> {
        if a.project == self.project {
            return Err(Refusal::Missing(Missing::Reference(a.project)));
        }
        let runs = a.runs.iter().copied().collect();
        self.state.absorbed.insert(a.project, AbsorbedState { runs });
        Ok(Vec::new())
    }

    /// Refused while a pin names a run the view no longer holds.
    fn pins_hold(&self) -> Result<(), Refusal> {
        match self.state.pins.keys().find(|(_, run)| !self.state.runs.contains_key(run)) {
            Some((_, run)) => Err(Refusal::Shown { run: *run }),
            None => Ok(()),
        }
    }

    /// The state of run `run` a put names `from` project `from`: taken from its model when found. Refused when that
    /// model, holding all its references, lacks the run.
    pub(crate) fn take_run(&mut self, run: RunId, from: ProjectId) -> Result<(), Refusal> {
        if !self.state.references.contains_key(&from) && self.base() != Some(from) {
            return Err(Refusal::Missing(Missing::Reference(from)));
        }
        let Some(model) = self.referenced(from).cloned() else {
            self.foreign.entry(run).or_insert(Foreign { data_in: from, missing: true });
            return Ok(());
        };
        if self.state.runs.contains_key(&run) && !self.contributed.runs.contains(&run) && !self.foreign.contains_key(&run) {
            // its own run: its data is here whatever the put names
            return Ok(());
        }
        let Some(state) = model.state.runs.get(&run) else {
            if model.unresolved_deep() {
                self.foreign.entry(run).or_insert(Foreign { data_in: from, missing: true });
                return Ok(());
            }
            return Err(Refusal::Missing(Missing::Run(run)));
        };
        if let std::collections::btree_map::Entry::Vacant(v) = self.state.runs.entry(run) {
            v.insert(state.clone());
            self.contributed.runs.insert(run);
        }
        let f = model.foreign_of(run).unwrap_or(Foreign { data_in: from, missing: false });
        self.foreign.insert(run, f);
        Ok(())
    }

    /// Undo [Self::take_run] of `run` for a put refused after it: the run was `known` before or not, and `held` said whose
    /// it was.
    pub(crate) fn give_back_run(&mut self, run: RunId, known: bool, held: Option<Foreign>) {
        if !known {
            self.state.runs.remove(&run);
            self.contributed.runs.remove(&run);
        }
        match held {
            Some(f) => _ = self.foreign.insert(run, f),
            None => _ = self.foreign.remove(&run),
        }
    }

    /// Whether a project needed at any depth was not found.
    fn unresolved_deep(&self) -> bool {
        !self.unresolved().is_empty() || self.offered.values().flatten().any(|m| m.unresolved_deep())
    }

    /// Put back what the bands beneath give, and the runs puts name `from` other projects: after the set of bands
    /// changed. What an own call changed stays as it made it.
    pub(crate) fn remerge(&mut self) {
        self.steps.forget();
        let was = core::mem::take(&mut self.contributed);
        for r in &was.runs {
            self.state.runs.remove(r);
        }
        for i in &was.items {
            self.state.items.remove(i);
        }
        for s in &was.segments {
            self.state.segments.remove(s);
        }
        for a in &was.actors {
            self.state.actors.remove(a);
        }
        self.foreign.clear();
        let bands: Vec<Arc<Self>> = self.bands().into_iter().filter_map(|(p, _)| self.referenced(p).cloned()).collect();
        for model in &bands {
            self.merge(model);
        }
        let named: Vec<(RunId, ProjectId)> = {
            let withheld = self.state.withheld.iter().filter(|(_, p)| p.from.is_some_and(|from| self.needs(from)));
            self.state.puts.iter().chain(withheld).filter_map(|(at, p)| Some((at.run, p.from?))).collect()
        };
        for (run, from) in named {
            // a put taken already, checked then: a run its project lost since reads as missing
            if self.take_run(run, from).is_err() {
                self.foreign.insert(run, Foreign { data_in: from, missing: true });
            }
        }
        self.children.clear();
        for (id, item) in &self.state.items {
            if let Some(parent) = item.parent {
                self.children.entry(parent).or_default().insert(*id);
            }
        }
    }

    /// What one band gives: what this model's state does not hold already and its own calls never changed.
    fn merge(&mut self, model: &Self) {
        for (run, state) in &model.state.runs {
            if !self.state.runs.contains_key(run) {
                self.state.runs.insert(*run, state.clone());
                self.contributed.runs.insert(*run);
                let f = model.foreign_of(*run).unwrap_or(Foreign { data_in: model.project, missing: false });
                self.foreign.insert(*run, f);
            }
        }
        for (id, item) in &model.state.items {
            if !self.state.items.contains_key(id) && !self.touched.contains_key(&Subject::Item(*id)) {
                self.state.items.insert(*id, item.clone());
                self.contributed.items.insert(*id);
            }
        }
        for (key, segment) in &model.state.segments {
            let (from, to, a0) = *key;
            if !self.state.segments.contains_key(key) && !self.touched.contains_key(&Subject::Segment(from, to, a0)) {
                self.state.segments.insert(*key, *segment);
                self.contributed.segments.insert(*key);
            }
        }
        for (id, actor) in &model.state.actors {
            if !self.state.actors.contains_key(id) && !self.own_actors.contains(id) {
                self.state.actors.insert(*id, actor.clone());
                self.contributed.actors.insert(*id);
            }
        }
    }

    /// An own call changed `subject`: what a band gave of it is the project's own now.
    pub(crate) fn owns(&mut self, subject: &Subject) {
        match subject {
            Subject::Item(id) => _ = self.contributed.items.remove(id),
            Subject::Segment(from, to, a0) => _ = self.contributed.segments.remove(&(*from, *to, *a0)),
            _ => {}
        }
    }

    /// An own definition of actor `id`.
    pub(crate) fn owns_actor(&mut self, id: ActorId) {
        self.own_actors.insert(id);
        self.contributed.actors.remove(&id);
    }

    /// Whether entry `at` is of a band beneath, not of this model: the model that applied it.
    pub(crate) fn entry_holder(&self, at: EntryRef) -> Option<&Self> {
        match at {
            EntryRef::Project(p) if p.project != self.project => self.holder(p.project),
            _ => None,
        }
    }

    /// The projects referenced, each with its newest reference, the base first with no path.
    pub fn references(&self) -> BTreeMap<ProjectId, ReferenceState> {
        let mut refs = self.state.references.clone();
        if let Some(base) = self.base() {
            refs.entry(base).or_insert(ReferenceState { path: String::new(), whole: true, extents: Vec::new() });
        }
        refs
    }
}
