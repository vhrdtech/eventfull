//! Runs, what they were made from, layers and clocks.

use eventfull_query::{
    ClocksAnswer, CoverRow, DataKind, DataRow, InputRow, LayersAnswer, MadeFromAnswer, Maker, RunAnswer, RunState, RunsAnswer,
    SettingsText, StaleAnswer,
};

use super::table::Table;
use super::{Page, run, span};

/// The tables and grids of a run, one after the other; empty for a run of recordings.
fn holds(data: &[DataRow]) -> String {
    data.iter().map(dataset).collect::<Vec<_>>().join("; ")
}

/// `table data/bench/gain, 5 rows, 2 columns`, with what is wrong with it.
fn dataset(d: &DataRow) -> String {
    let mut out = match d.kind {
        DataKind::Table => {
            let rows = d.rows.map_or_else(|| "rows not known".to_owned(), |n| format!("{n} rows"));
            format!("table {}, {rows}, {} columns", d.path, d.columns)
        }
        DataKind::Grid => format!("grid {}, {} quantities", d.path, d.columns),
        DataKind::Unread => d.path.clone(),
    };
    if let Some(why) = &d.trouble {
        out.push_str(": ");
        out.push_str(why);
    }
    out
}

impl Page {
    pub(super) fn runs(&mut self, a: &RunsAnswer) {
        let mut t = Table::new("run written_by state >tracks >notes holds");
        for r in &a.runs.rows {
            let mut state = state(r.state).to_owned();
            if r.hidden {
                state.push_str(", hidden");
            }
            if r.pruned > 0 {
                state = format!("{state}, {} pruned", r.pruned);
            }
            let maker = r.maker.as_ref().map_or_else(|| "its record does not read".to_owned(), maker);
            t.row([
                run(self.paint, &r.run),
                maker,
                state,
                r.tracks.to_string(),
                r.notes.to_string(),
                holds(&r.data),
            ]);
        }
        self.list(&t, "no runs");
        if self.first && !a.loose.is_empty() {
            self.part("tables without their run");
            a.loose.iter().for_each(|d| self.line(dataset(d)));
            self.left(a.loose_left, "tables");
        }
        if self.first && a.data_cut {
            self.line("the project has more tables than were looked at");
        }
    }

    pub(super) fn run(&mut self, a: &RunAnswer) {
        self.fact("run", self.paint.id(&a.run.run.id));
        self.fact("written by", a.run.maker.as_ref().map_or_else(|| "its record does not read".to_owned(), maker));
        self.fact("state", state(a.run.state));
        if a.run.hidden {
            self.fact("hidden", "yes: no track shows it");
        }
        self.fact("aborted", a.abort.as_deref().unwrap_or_default());
        self.fact("read runs", a.inputs.iter().map(|r| run(self.paint, r)).collect::<Vec<_>>().join(", "));
        for d in &a.run.data {
            self.fact("holds", dataset(d));
        }
        self.settings(&a.settings);
        if !a.columns.is_empty() {
            self.part("columns");
            let mut t = Table::new("table column unit track");
            for c in &a.columns {
                t.row([c.path.clone(), c.name.clone(), c.unit.clone(), c.track.name.clone()]);
            }
            self.table(&t);
            self.left(a.columns_left, "columns");
        }
        self.part("tracks");
        let mut t = Table::new("track id");
        for n in &a.tracks {
            t.row([n.name.clone(), self.paint.id(&n.id)]);
        }
        self.table(&t);
        if !a.notes.is_empty() {
            self.part("notes");
            a.notes.iter().for_each(|n| self.line(n));
        }
    }

    fn settings(&mut self, s: &SettingsText) {
        if s.name.is_empty() && s.rows.is_empty() && s.unread.is_none() {
            return;
        }
        self.part(&format!("settings {}", s.name));
        self.trouble(s.unread.as_slice());
        let mut t = Table::new("name >value unit about");
        for r in &s.rows {
            t.row([r.name.clone(), r.value.clone(), r.unit.clone(), r.about.clone()]);
        }
        if !t.is_empty() {
            self.table(&t);
        }
        self.left(s.left, "settings");
    }

    pub(super) fn made_from(&mut self, a: &MadeFromAnswer) {
        if self.first {
            if let Some(t) = &a.track {
                self.fact("result", &t.name);
            }
            self.fact("run", run(self.paint, &a.run));
            self.fact("made by", maker(&a.maker));
            let stale = match a.stale {
                Some(true) => self.paint.warn("yes"),
                Some(false) => self.paint.good("no"),
                None => "not known: the run is not shown any more, or this is a single tape".to_owned(),
            };
            self.fact("stale", stale);
            self.settings(&a.settings);
            self.part("inputs");
            if a.inputs.rows.is_empty() {
                self.line("none");
            }
        }
        a.inputs.rows.iter().for_each(|i| self.input(i));
    }

    /// An input with its clocks, and why it is stale.
    fn input(&mut self, i: &InputRow) {
        let whole = i.part.as_ref().map_or_else(|| "all of it".to_owned(), |p| p.text.clone());
        self.line(format_args!("{}  run {}  {whole}", i.track.name, run(self.paint, &i.run)));
        match (&i.read_on, &i.now_on) {
            (Some(read), Some(now)) if read == now => self.line(format_args!("  clock  {read}, then and now")),
            (Some(read), Some(now)) => self.line(format_args!("  clock  read on {read}, now on {now}")),
            (Some(read), None) => self.line(format_args!("  clock  read on {read}")),
            (None, Some(now)) => self.line(format_args!("  clock  {now}")),
            (None, None) => {}
        }
        if let Some(s) = &i.stale {
            self.line(format_args!("  {}  {}", self.paint.warn("stale"), s.why));
            for r in &s.replaced {
                self.line(format_args!("    {}: {}", r.span.text, self.cover(r)));
            }
            self.left(s.replaced_left, "replaced stretches");
        }
    }

    fn cover(&self, r: &CoverRow) -> String {
        match &r.run {
            Some(by) => format!("run {}, {}", run(self.paint, by), r.state),
            None => r.state.clone(),
        }
    }

    pub(super) fn stale(&mut self, a: &StaleAnswer) {
        if self.first && a.stale.rows.is_empty() {
            self.line("nothing is stale");
        }
        for r in &a.stale.rows {
            let by = format!("run {} by {}", run(self.paint, &r.run), r.maker);
            self.line(format_args!("{} {}  {by}, made from", self.paint.warn("stale"), r.track.name));
            self.input(&r.input);
        }
    }

    pub(super) fn layers(&mut self, a: &LayersAnswer) {
        if self.first {
            self.fact("track", &a.track.name);
            self.fact("clock", &a.clock);
            self.part("layers, the newest first");
            let mut t = Table::new("run written_by gives part reach");
            for l in &a.layers {
                let mut gives = l.state.clone();
                if l.writing {
                    gives.push_str(", writing");
                }
                if l.concurrent {
                    gives.push_str(", put at the same time as another");
                }
                let part = l.part.as_ref().map_or_else(|| "all".to_owned(), |p| p.text.clone());
                t.row([run(self.paint, &l.run), l.maker.clone(), gives, part, span(l.reach.as_ref())]);
            }
            self.table(&t);
            self.left(a.layers_left, "layers");
            if !a.holes.is_empty() {
                self.part("holes");
                let mut t = Table::new("span run why");
                for h in &a.holes {
                    t.row([h.span.text.clone(), run(self.paint, &h.run), h.why.clone()]);
                }
                self.table(&t);
                self.left(a.holes_left, "holes");
            }
            self.part("which run owns each stretch");
        }
        let mut t = Table::new("span length run gives");
        for c in &a.coverage.rows {
            let owner = c.run.as_ref().map_or_else(|| "-".to_owned(), |r| run(self.paint, r));
            t.row([c.span.text.clone(), c.span.length.clone(), owner, c.state.clone()]);
        }
        self.list(&t, "none: the range holds no layer");
    }

    pub(super) fn clocks(&mut self, a: &ClocksAnswer) {
        if self.first && a.clocks.rows.is_empty() {
            self.line("no clocks");
        }
        for c in &a.clocks.rows {
            let resolution = c.resolution.as_ref().map_or_else(String::new, |r| format!(", tells {r} apart"));
            self.line(format_args!(
                "{}  {}  {}, a tick is {}{resolution}, tick 0 is {}",
                c.name,
                self.paint.id(&c.key),
                c.rate,
                c.tick,
                c.origin
            ));
            for m in &c.maps {
                self.line(format_args!("  to {}: error {}, drift {}, {}", m.to, m.error, m.drift, m.source));
            }
            if !c.maps_left.is_empty() {
                self.line(format_args!("  {}", self.paint.dim(&c.maps_left)));
            }
            self.trouble(&c.trouble);
        }
    }
}

fn maker(m: &Maker) -> String {
    let commit = m.commit.as_ref().map_or_else(String::new, |c| format!(", commit {c}"));
    format!("{} {}{commit}", m.name, m.version)
}

fn state(s: RunState) -> &'static str {
    match s {
        RunState::Writing => "being written",
        RunState::Open => "open: being written, or its writer is gone",
        RunState::Closed => "closed",
        RunState::Aborted => "aborted",
        RunState::Recovered => "closed by a later open, its writer was gone",
        RunState::Removed => "removed",
        RunState::Unknown => "not told by a single tape",
    }
}
