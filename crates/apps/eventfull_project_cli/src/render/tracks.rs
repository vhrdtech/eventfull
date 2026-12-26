//! Tracks, their types, bytes, items and figures.

use eventfull_query::{
    Field, FieldStats, FieldValue, ItemsAnswer, StatsAnswer, StorageAnswer, TrackAnswer, TrackRow, TracksAnswer, TypeAnswer,
};

use super::table::Table;
use super::{Page, length, number, or_dash, run, size, span};

/// The type's tree is indented by this for each level.
const INDENT: &str = "  ";

impl Page {
    pub(super) fn tracks(&mut self, a: &TracksAnswer) {
        let mut t = Table::new("track id kind item unit rate >count >runs length span");
        for r in &a.tracks.rows {
            let runs = if r.writing {
                format!("{} writing", r.runs)
            } else {
                r.runs.to_string()
            };
            t.row([
                r.track.name.clone(),
                self.paint.id(&r.track.id),
                r.kind.to_owned(),
                r.item.clone(),
                r.unit.clone(),
                r.rate.clone(),
                number(r.count),
                runs,
                length(r.span.as_ref()),
                span(r.span.as_ref()),
            ]);
        }
        self.list(&t, "no such track is shown; `runs` lists the runs, `tracks --run RUN` the tracks of one");
    }

    fn track_facts(&mut self, r: &TrackRow) {
        self.fact("track", &r.track.name);
        self.fact("id", self.paint.id(&r.track.id));
        self.fact("kind", r.kind);
        self.fact("time", r.note.unwrap_or_default());
        self.fact("item", &r.item);
        self.fact("unit", &r.unit);
        self.fact("rate", &r.rate);
        self.fact("count", number(r.count));
        self.fact("span", span(r.span.as_ref()));
        self.fact("length", length(r.span.as_ref()));
    }

    pub(super) fn track(&mut self, a: &TrackAnswer) {
        self.track_facts(&a.track);
        self.fact("column of", a.data.join(", "));
        self.fact("label", &a.label);
        self.fact("facts", &a.facts);
        for (name, value) in a.dimensions.iter().chain(&a.origin) {
            self.fact(name, value);
        }
        for (name, to) in &a.relations {
            self.fact(name, to.as_ref().map_or("a track not in this file", |t| &t.name));
        }
        for (name, cells) in &a.axes {
            self.fact("axis", format_args!("{name}, {cells} cells"));
        }
        if let Some(c) = &a.clock {
            self.fact("clock", format_args!("{}, {} from {}, a tick is {}", c.name, c.rate, c.origin, c.tick));
        }
        match a.stale {
            Some(true) => self.fact("stale", self.paint.warn("yes: `made-from` says why")),
            Some(false) => self.fact("stale", "no"),
            None => {}
        }
        self.part("runs, the newest first");
        let mut t = Table::new("run written_by >count length span");
        for r in &a.runs {
            let maker = if r.writing {
                format!("{}, writing", r.maker)
            } else {
                r.maker.clone()
            };
            t.row([
                run(self.paint, &r.run),
                maker,
                number(r.count),
                length(r.span.as_ref()),
                span(r.span.as_ref()),
            ]);
        }
        self.table(&t);
        self.left(a.runs_left, "runs");
    }

    pub(super) fn type_of(&mut self, a: &TypeAnswer) {
        if let Some(record) = &a.record {
            self.line(record);
            return;
        }
        self.fact("type", &a.name);
        self.fact("crate", a.krate.as_deref().unwrap_or_default());
        self.fact("wire", a.wire.as_deref().unwrap_or_default());
        self.fact("defined in", a.found.map_or("", |f| if f == "file" { "the file" } else { "this program" }));
        if let Some(entry) = a.entry {
            self.fact("record", format_args!("entry {entry}: --record {entry} writes it as it is kept"));
        }
        if a.rows.is_empty() {
            return;
        }
        self.line("");
        let mut t = Table::new("name type >bytes unit since about");
        for r in &a.rows {
            let name = format!("{}{}", INDENT.repeat(r.depth as usize), if r.depth == 0 { &a.name } else { &r.name });
            t.row([
                name,
                r.ty.clone(),
                number(r.bytes),
                r.unit.clone(),
                r.since.clone(),
                r.about.clone(),
            ]);
        }
        self.table(&t);
        if a.cut {
            self.trouble(&["the tree is cut here: the type is too large to show whole".to_owned()]);
        }
    }

    pub(super) fn storage(&mut self, a: &StorageAnswer) {
        self.fact("track", &a.track.name);
        self.fact("run", run(self.paint, &a.run));
        let file = if a.own_file { "its own file" } else { "the project's file" };
        self.fact("bytes", format_args!("{} of {} in {file}", size(a.bytes), size(a.file_bytes)));
        self.fact("blocks", a.chunks);
        self.part("what its bytes are");
        let mut t = Table::new("part codec >bytes >plain >smaller");
        for p in &a.parts {
            let smaller = p.times_smaller.map_or_else(|| "-".to_owned(), |n| format!("{n:.1}x"));
            t.row([
                p.part.clone(),
                or_dash(p.codec.as_deref()),
                size(p.bytes),
                p.plain.map_or_else(|| "-".to_owned(), size),
                smaller,
            ]);
        }
        self.table(&t);
        self.part("what the file's bytes are");
        let mut t = Table::new("owner >blocks >bytes");
        for o in &a.owners {
            t.row([o.owner.clone(), o.blocks.to_string(), size(o.bytes)]);
        }
        self.table(&t);
        self.trouble(&a.damage);
    }

    pub(super) fn items(&mut self, a: &ItemsAnswer) {
        let mut heads: Vec<String> = Vec::new();
        // items of one shape get a column a field, others keep the names beside the values
        let names = |fields: &[Field]| fields.iter().map(head).collect::<Vec<_>>();
        if let Some(first) = a.items.rows.first() {
            let same = a.items.rows.iter().all(|r| r.fields_left == 0 && names(&r.fields) == names(&first.fields));
            heads = if same { names(&first.fields) } else { Vec::new() };
        }
        let mut t = Table::new(">number at");
        let lasts = a.items.rows.iter().any(|r| r.at.start.zip(r.at.end).is_some_and(|(s, e)| e > s.saturating_add(1)));
        if lasts {
            t.column("length");
        }
        if heads.is_empty() {
            t.column("fields");
        }
        for h in &heads {
            t.column(&format!(">{h}"));
        }
        for r in &a.items.rows {
            let damaged = if r.suspect { self.paint.warn(" damaged?") } else { String::new() };
            let mut cells = vec![number(r.number), format!("{}{damaged}", r.at.text)];
            if lasts {
                cells.push(r.at.length.clone());
            }
            if heads.is_empty() {
                let all = r.fields.iter().map(|f| format!("{}={}", head(f), value(&f.value))).collect::<Vec<_>>().join("  ");
                cells.push(if r.fields_left > 0 {
                    format!("{all}  and {} more", r.fields_left)
                } else {
                    all
                });
            } else {
                cells.extend(r.fields.iter().map(|f| value(&f.value)));
            }
            t.row(cells);
        }
        self.list(&t, "no items in this range");
        self.trouble(&a.trouble);
    }

    pub(super) fn stats(&mut self, a: &StatsAnswer) {
        self.fact("track", &a.track.name);
        self.fact("range", &a.range.text);
        self.fact("clock", &a.clock);
        self.fact(a.of, a.count);
        self.fact("a second", a.rate.map(short).unwrap_or_default());
        if !a.fields.is_empty() {
            self.line("");
            self.field_stats(a.fields.iter().map(|f| (f.name.as_str(), f)));
        }
        self.cut(a.cut_at);
        self.trouble(&a.trouble);
    }

    /// A row for each of `all`, by its name.
    pub(super) fn field_stats<'f>(&mut self, all: impl Iterator<Item = (&'f str, &'f FieldStats)>) {
        let all: Vec<_> = all.collect();
        let mut t = Table::new("field >count >least >most >mean >rms >deviation");
        let shares = all.iter().map(|(_, f)| &f.percentiles).max_by_key(|p| p.len());
        let shares: Vec<f64> = shares.into_iter().flatten().map(|p| p.percent).collect();
        for p in &shares {
            t.column(&format!(">{p} %"));
        }
        for (name, f) in &all {
            let figures = [f.least, f.most, f.mean, f.rms, f.deviation];
            let mut cells = vec![with_unit(name, &f.unit), f.count.to_string()];
            cells.extend(figures.map(real));
            cells.extend(shares.iter().map(|s| {
                let found = f.percentiles.iter().find(|p| p.percent.total_cmp(s).is_eq());
                found.map_or_else(|| "-".to_owned(), |p| format!("{}{}", if p.exact { "" } else { "~" }, short(p.value)))
            }));
            t.row(cells);
        }
        self.table(&t);
        for (name, f) in all.iter().filter(|(_, f)| f.nan > 0) {
            self.trouble(&[format!("{name}: {} values are no number and are left out", f.nan)]);
        }
    }
}

pub(super) fn head(f: &Field) -> String {
    with_unit(&f.name, &f.unit)
}

pub(super) fn with_unit(name: &str, unit: &str) -> String {
    if unit.is_empty() {
        name.to_owned()
    } else {
        format!("{name} {unit}")
    }
}

pub(super) fn value(v: &FieldValue) -> String {
    match v {
        FieldValue::Int(n) => n.to_string(),
        FieldValue::Number(n) => short(*n),
        FieldValue::Flag(b) => b.to_string(),
        FieldValue::Text(t) => t.clone(),
    }
}

pub(super) fn real(n: Option<f64>) -> String {
    n.map_or_else(|| "-".to_owned(), short)
}

/// `n` with about six digits; `--json` has all of them.
pub(super) fn short(n: f64) -> String {
    let size = n.abs();
    if n.fract().abs() < f64::EPSILON && size < 1e15 {
        format!("{n:.0}")
    } else if (1e-3..1e6).contains(&size) {
        let text = format!("{n:.6}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        format!("{n:.5e}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short() {
        let cases = [
            (0.0, "0"),
            (-2.0, "-2"),
            (0.25, "0.25"),
            (0.000_012_5, "1.25000e-5"),
            (1.5e9, "1500000000"),
        ];
        for (n, text) in cases {
            assert_eq!(short(n), text);
        }
    }
}
