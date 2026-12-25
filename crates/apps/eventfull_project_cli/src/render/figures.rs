//! A range looked into: its shape, its values, its spectrum, what was found, and two side by side.

use eventfull_query::{BucketsAnswer, CompareAnswer, FoundRow, HistogramAnswer, SearchAnswer, SideRow, SpectrumAnswer};

use super::table::Table;
use super::tracks::{head, real, short, value, with_unit};
use super::{Page, count, number};

/// The longest bar of a histogram.
const BAR_CHARS: u64 = 40;

/// `n` of `most` as a bar; the least there is still shows.
fn bar(n: u64, most: u64) -> String {
    let chars = u128::from(n) * u128::from(BAR_CHARS) / u128::from(most.max(1));
    "#".repeat(usize::try_from(chars).unwrap_or(0).max(usize::from(n > 0)))
}

impl Page {
    pub(super) fn buckets(&mut self, a: &BucketsAnswer) {
        self.fact("track", &a.track.name);
        self.fact("field", with_unit(&a.field, &a.unit));
        self.fact("range", &a.range.text);
        self.fact("clock", &a.clock);
        self.fact("a bucket", &a.step);
        self.line("");
        let mut t = Table::new(&format!("at >{}", a.of));
        let figures = !a.field.is_empty();
        if figures {
            for h in ["least", "most", "mean", "rms"] {
                t.column(&format!(">{h}"));
            }
        } else {
            t.column("");
        }
        let most = a.buckets.iter().map(|b| b.count).max().unwrap_or(0);
        for b in &a.buckets {
            let mut cells = vec![b.at.clone(), b.count.to_string()];
            if figures {
                cells.extend([b.least, b.most, b.mean, b.rms].map(real));
            } else {
                cells.push(bar(b.count, most));
            }
            t.row(cells);
        }
        self.table(&t);
        self.cut(a.cut_at);
        self.trouble(&a.trouble);
    }

    pub(super) fn histogram(&mut self, a: &HistogramAnswer) {
        self.fact("track", &a.track.name);
        self.fact("field", with_unit(&a.field, &a.unit));
        self.fact("range", &a.range.text);
        self.fact("clock", &a.clock);
        self.fact(a.of, a.count);
        for (name, n) in [
            ("not over 0", a.not_positive),
            ("-infinite", a.below),
            ("infinite", a.above),
            ("no number", a.nan),
        ] {
            self.fact(name, if n > 0 { n.to_string() } else { String::new() });
        }
        if !a.bins.is_empty() {
            self.line("");
            let mut t = Table::new(">from >to >count _");
            let most = a.bins.iter().map(|b| b.count).max().unwrap_or(0);
            for b in &a.bins {
                t.row([short(b.least), short(b.end), b.count.to_string(), bar(b.count, most)]);
            }
            self.table(&t);
        }
        if !a.common.is_empty() {
            self.part("the most common values");
            let mut t = Table::new("value >count");
            for c in &a.common {
                t.row([value(&c.value), c.count.to_string()]);
            }
            self.table(&t);
            self.left(a.common_left, "values");
        }
        self.cut(a.cut_at);
        self.trouble(&a.trouble);
    }

    pub(super) fn spectrum(&mut self, a: &SpectrumAnswer) {
        self.fact("track", &a.track.name);
        self.fact("channel", with_unit(&a.field, &a.unit));
        self.fact("range", &a.range.text);
        self.fact("clock", &a.clock);
        self.fact("samples", format_args!("{} at {} Hz", a.count, short(a.rate)));
        self.fact("frames", format_args!("{} of {}, a bin is {} Hz", a.frames, a.fft, short(a.step)));
        self.fact("rms", short(a.rms));
        self.fact("floor", format_args!("{} in a bin", short(a.floor)));
        self.part("the strongest peaks");
        let mut t = Table::new(">Hz >rms >dB >dB_over_floor");
        for p in &a.peaks {
            t.row([short(p.frequency), short(p.rms), decibel(Some(p.level)), decibel(p.over_floor)]);
        }
        self.table(&t);
        self.part("by band");
        let mut t = Table::new(">from_Hz >to_Hz >rms");
        for b in &a.bands {
            t.row([short(b.from), short(b.to), short(b.rms)]);
        }
        self.table(&t);
        self.cut(a.cut_at);
        self.trouble(&a.trouble);
    }

    pub(super) fn search(&mut self, a: &SearchAnswer) {
        let samples = a.of == "samples";
        let mut t = Table::new(">number at length");
        if samples {
            t.column(">samples");
        }
        t.column("field");
        t.column(">value");
        if !samples {
            t.column("all fields");
        }
        for r in &a.found.rows {
            let mut cells = vec![number(r.number), r.at.text.clone(), stretch(r)];
            if samples {
                cells.push(r.count.to_string());
            }
            cells.extend([with_unit(&r.field, &r.unit), value(&r.value)]);
            if !samples {
                let all = r.fields.iter().map(|f| format!("{}={}", head(f), value(&f.value))).collect::<Vec<_>>().join("  ");
                cells.push(all);
            }
            t.row(cells);
        }
        self.list(&t, "nothing matches in this range");
        if let Some(at) = a.cut_at {
            self.line(self.paint.dim(&format!("read {} up to tick {at}, the most read at a time", count(a.read, "value"))));
        }
        self.trouble(&a.trouble);
    }

    pub(super) fn compare(&mut self, a: &CompareAnswer) {
        let side = |s: &SideRow| {
            let run = if s.run.is_empty() {
                String::new()
            } else {
                format!(" run {}", s.run)
            };
            format!("{}{run}, {} {}", s.track.name, s.count, s.of)
        };
        self.fact("one", side(&a.one));
        self.fact("other", side(&a.other));
        self.fact("range", &a.range.text);
        self.fact("clock", &a.clock);
        self.fact("times", &a.brought);
        self.fact("together", format_args!("within {} {}", short(a.tolerance), a.apart_unit));
        self.fact("pairs", format_args!("{}, {} of them equal", a.pairs, a.equal));
        self.fact("only one", a.only_one);
        self.fact("only other", a.only_other);
        self.fact("differs", a.first.as_ref().map_or_else(|| "nowhere".to_owned(), |f| format!("first at {}", f.text)));
        if let Some(d) = &a.difference {
            let what = if a.one.values.is_some() { "difference" } else { "time apart" };
            let figures = [("least", d.least), ("most", d.most), ("mean", d.mean), ("rms", d.rms)];
            let figures = figures.map(|(name, x)| format!("{name} {}", real(x))).join(", ");
            self.fact(what, with_unit(&figures, &d.unit));
            self.fact("largest at", d.largest_at.as_ref().map(|s| s.text.clone()).unwrap_or_default());
        }
        self.fact("correlation", a.correlation.map(short).unwrap_or_default());
        self.fact("gain", a.gain.map(short).unwrap_or_default());
        self.fact("level", a.level.map(|l| format!("{l:+.2} dB")).unwrap_or_default());
        if let (Some(one), Some(other)) = (&a.one.values, &a.other.values) {
            self.line("");
            let names = (format!("one: {}", one.name), format!("other: {}", other.name));
            self.field_stats([(names.0.as_str(), one), (names.1.as_str(), other)].into_iter());
        }
        self.cut(a.cut_at);
        self.trouble(&a.trouble);
    }
}

fn decibel(x: Option<f64>) -> String {
    x.map_or_else(|| "-".to_owned(), |x| format!("{x:.1}"))
}

/// How long what was found is; at least that where its start or end was not seen.
fn stretch(r: &FoundRow) -> String {
    let open = if r.open_start || r.open_end { " or more" } else { "" };
    format!("{}{open}", r.at.length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_shows_the_least_there_is() {
        assert_eq!((bar(0, 1000), bar(1, 1000), bar(1000, 1000).len()), (String::new(), "#".to_owned(), 40));
        assert_eq!(bar(0, 0), "");
    }
}
