//! Answers as text for a person.

mod figures;
mod results;
pub(crate) mod table;
mod tracks;

use std::fmt::{Display, Write as _};

use eventfull_query::{Answer, CheckAnswer, RunName, Span, SummaryAnswer};
use vc_ui::Paint;

use table::Table;

/// The pages of an answer: what stands over the list is written once, and its columns keep their widths.
pub(crate) struct Page {
    out: String,
    paint: Paint,
    first: bool,
    widths: Vec<usize>,
}

impl Page {
    pub(crate) fn new(paint: Paint) -> Self {
        Self { out: String::new(), paint, first: true, widths: Vec::new() }
    }

    /// `answer` as text, every line ended.
    pub(crate) fn text(&mut self, answer: &Answer) -> String {
        match answer {
            Answer::Summary(a) => self.summary(a),
            Answer::Tracks(a) => self.tracks(a),
            Answer::Track(a) => self.track(a),
            Answer::Type(a) => self.type_of(a),
            Answer::Runs(a) => self.runs(a),
            Answer::Run(a) => self.run(a),
            Answer::MadeFrom(a) => self.made_from(a),
            Answer::Stale(a) => self.stale(a),
            Answer::Layers(a) => self.layers(a),
            Answer::Clocks(a) => self.clocks(a),
            Answer::Storage(a) => self.storage(a),
            Answer::Items(a) => self.items(a),
            Answer::Stats(a) => self.stats(a),
            Answer::Buckets(a) => self.buckets(a),
            Answer::Histogram(a) => self.histogram(a),
            Answer::Spectrum(a) => self.spectrum(a),
            Answer::Search(a) => self.search(a),
            Answer::Compare(a) => self.compare(a),
            Answer::Check(a) => self.check(a),
        }
        self.first = false;
        std::mem::take(&mut self.out)
    }

    fn line(&mut self, text: impl Display) {
        // writing to a String can't fail
        let _written = writeln!(self.out, "{text}");
    }

    /// A fact with its name before it; nothing for an empty one.
    fn fact(&mut self, name: &str, value: impl Display) {
        let value = value.to_string();
        if !value.is_empty() {
            let name = self.paint.dim(&format!("{name:<11}"));
            self.line(format_args!("{name} {value}"));
        }
    }

    /// The head of a part of the answer, after an empty line.
    fn part(&mut self, name: &str) {
        self.line(format_args!("\n{}", self.paint.dim(name)));
    }

    /// The list that pages go through.
    fn list(&mut self, table: &Table, none: &str) {
        if table.is_empty() {
            if self.first {
                self.line(none);
            }
            return;
        }
        let head = self.first;
        table.write(&mut self.out, self.paint, head, &mut self.widths);
    }

    /// A part of the answer that comes whole.
    fn table(&mut self, table: &Table) {
        table.write(&mut self.out, self.paint, true, &mut Vec::new());
    }

    fn left(&mut self, left: u64, what: &str) {
        if left > 0 {
            self.line(self.paint.dim(&format!("{left} more {what} not listed")));
        }
    }

    /// Where reading stopped at its limit, and how to go on.
    fn cut(&mut self, at: Option<i64>) {
        if let Some(at) = at {
            self.trouble(&[format!("read up to tick {at}, the most read at a time: --from {at} goes on")]);
        }
    }

    fn trouble(&mut self, trouble: &[String]) {
        for t in trouble {
            self.line(format_args!("{} {t}", self.paint.warn("careful:")));
        }
    }

    fn summary(&mut self, a: &SummaryAnswer) {
        self.fact(a.kind, or_dash(a.path.as_deref()));
        self.fact("id", a.id.as_deref().unwrap_or_default());
        self.fact("format", a.format.as_deref().unwrap_or_default());
        if let Some(b) = a.bytes {
            self.fact("size", format_args!("{} in {}", size(b), count(a.files, "file")));
        }
        let writing = if a.writing > 0 {
            format!(", {} being written", a.writing)
        } else {
            String::new()
        };
        self.fact("runs", format_args!("{}{writing}", a.runs));
        self.fact("tracks", a.tracks);
        self.fact("clocks", a.clocks);
        self.fact("entries", a.entries.map_or_else(String::new, |n| n.to_string()));
        self.fact("written by", a.producers.join(", "));
        self.fact("people", a.people.iter().map(|p| format!("{} ({})", p.name, p.kind)).collect::<Vec<_>>().join(", "));
        self.trouble(&a.trouble);
    }

    fn check(&mut self, a: &CheckAnswer) {
        self.fact("verdict", a.verdict);
        self.fact("calls", a.calls);
        self.fact("lacking", a.calls_lacking);
        self.trouble(&a.undecided);
    }
}

fn or_dash(text: Option<&str>) -> String {
    text.unwrap_or("-").to_owned()
}

fn number(n: Option<u64>) -> String {
    n.map_or_else(|| "-".to_owned(), |n| n.to_string())
}

fn span(s: Option<&Span>) -> String {
    s.map_or_else(|| "-".to_owned(), |s| s.text.clone())
}

fn length(s: Option<&Span>) -> String {
    s.map_or_else(|| "-".to_owned(), |s| s.length.clone())
}

fn run(paint: Paint, run: &RunName) -> String {
    paint.id(&run.short)
}

pub(crate) fn count(n: u64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// `n` bytes as a person reads them.
pub(crate) fn size(n: u64) -> String {
    if n < 1000 { format!("{n} B") } else { crate::report::bytes(n) }
}
