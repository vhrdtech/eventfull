//! A check in plain words.

use std::fmt::Write as _;
use std::path::Path;

use eventfull_core::RunId;
use eventfull_export::utc_of_wall;
use eventfull_store::check::{CallAt, Check, Differs, Lacks, ObjectKind, Verdict};
use vc_ui::Paint;

/// Rows of a list shown without `--all`.
const LISTED_MAX: usize = 20;

/// Lines of text; writing to a String can't fail.
#[derive(Default)]
struct Text(String);

impl Text {
    fn line(&mut self, text: impl std::fmt::Display) {
        let _written = writeln!(self.0, "{text}");
    }

    /// The rows, the first [LISTED_MAX] unless `all`, and how to see the rest.
    fn list(&mut self, rows: impl ExactSizeIterator<Item = String>, all: bool, paint: Paint) {
        let more = if all { 0 } else { rows.len().saturating_sub(LISTED_MAX) };
        let shown = rows.len() - more;
        for row in rows.take(shown) {
            self.line(format_args!("    {row}"));
        }
        if more > 0 {
            self.line(paint.dim(&format!("    {more} more: --all lists them")));
        }
    }
}

/// `check` of the project at `path` as text: the verdict first.
pub(crate) fn report(path: &Path, check: &Check, all: bool, paint: Paint) -> String {
    let mut out = Text::default();
    let verdict = match check.verdict() {
        Verdict::Whole => format!("{}: the state holds every call", paint.good("whole")),
        Verdict::Damaged { calls, repairable } => {
            let what = if calls > 0 {
                format!("the state lacks {}", count(calls, "call"))
            } else if check.differs.is_empty() {
                "the state holds every call, but an index of the file does not read".to_owned()
            } else {
                "the state lacks no call but is not what the calls make".to_owned()
            };
            let then = if repairable {
                "repairable: the file still holds every call"
            } else {
                "not repairable for certain: see below"
            };
            format!("{}: {what}; {then}", paint.err("damaged"))
        }
        Verdict::Undecidable => format!("{}: nothing lacking was found, but not all can be known", paint.warn("can't be told")),
    };
    out.line(format_args!("{}  {verdict}", path.display()));
    if check.calls_lacking() > 0 || !check.differs.is_empty() {
        out.line(
            "  a compact, a self-contain and a transfer of it are refused, so that no data is lost; so is a trim when calls are lacking",
        );
    }
    out.line(format_args!("  {} in {}", count(check.entries, "call"), count(check.pieces as u64, "piece")));
    counts(&mut out, check, paint);
    for l in &check.lacks {
        lacking(&mut out, l, all, paint);
    }
    if let Some(piece) = check.since_piece {
        out.line(format_args!("  lacking since the start of piece {}", piece + 1));
    }
    if !check.differs.is_empty() {
        out.line("  objects that are not what the calls make them:");
        out.list(check.differs.iter().map(differing), all, paint);
    }
    if !check.made_by_older.is_empty() {
        out.line("  objects an older eventfull made differently of the same calls, no damage:");
        out.list(check.made_by_older.iter().map(differing), all, paint);
    }
    if !check.conflicts.is_empty() {
        out.line("  calls a person must decide about, made on a poorer state:");
        out.list(check.conflicts.iter().map(|c| format!("{}: {}", call(&c.call, paint), c.why)), all, paint);
    }
    for why in &check.undecided {
        out.line(format_args!("  {} {}", paint.warn("not known:"), why));
    }
    notes(&mut out, check, all, paint);
    out.0
}

/// How many objects of each kind the calls make and the states hold.
fn counts(out: &mut Text, check: &Check, paint: Paint) {
    let held = |n: Option<u64>| n.map_or_else(|| "-".to_owned(), |n| n.to_string());
    if check.objects.is_empty() {
        return;
    }
    out.line(paint.dim(&format!("  {:<18}{:>12}{:>14}{:>14}", "", "from calls", "state in file", "when opened")));
    for o in &check.objects {
        let row = format!("  {:<18}{:>12}{:>14}{:>14}", kinds(o.kind), o.made, held(o.in_file), held(o.when_opened));
        let alike = [o.in_file, o.when_opened].iter().flatten().all(|n| *n == o.made);
        out.line(if alike { row } else { paint.err(&row) });
    }
}

fn lacking(out: &mut Text, l: &Lacks, all: bool, paint: Paint) {
    let on = l.run.map_or_else(|| "the project".to_owned(), |r| format!("run {}", paint.id(&run_id(r))));
    let whose = match (l.in_file, l.when_opened) {
        (_, 0) => "in the state in the file; an open reads them again",
        (0, _) => "in the state an open reads",
        _ => "in the state",
    };
    out.line(format_args!("  {} of {on} lacking {whose}:", count(l.calls(), "call")));
    if !l.known() {
        out.line(format_args!("    which is not known; {} of these:", l.calls()));
    }
    out.list(l.among.iter().map(|c| call(c, paint)), all, paint);
}

/// What says nothing of the verdict but a person should know.
fn notes(out: &mut Text, check: &Check, all: bool, paint: Paint) {
    if check.unlisted > 0 {
        out.line(format_args!(
            "  {} {} in blocks no index lists. eventfull 0.127.0 and older pass over them: open this project to write only \
             with a newer one",
            paint.warn("careful:"),
            count(check.unlisted, "call")
        ));
    }
    if check.damaged_indexes > 0 {
        out.line(format_args!(
            "  {} the file's index is damaged in {}; no data is lost there, and a compact writes it again",
            paint.warn("careful:"),
            count(check.damaged_indexes, "place")
        ));
    }
    if check.damaged_data > 0 {
        out.line(format_args!(
            "  {} recorded data is damaged in {}; no call is missing there",
            paint.warn("careful:"),
            count(check.damaged_data, "place")
        ));
    }
    if !check.lost_items.is_empty() {
        out.line(format_args!(
            "  {} runs logged items that no read shows, on {}. Their records are still in the file; a trim, or a compact told \
             to drop them, removes them for good:",
            paint.warn("careful:"),
            count(check.lost_items.len() as u64, "track")
        ));
        out.list(check.lost_items.iter().map(ToString::to_string), all, paint);
    }
    if check.unnamed_bytes > 0 {
        out.line(format_args!(
            "  {} of attached files that were never put whole, or were put again; the next compact frees them",
            bytes(check.unnamed_bytes)
        ));
    }
    if !check.clocks_redefined.is_empty() {
        out.line(format_args!(
            "  {} {} of an older eventfull shared a clock that was defined differently again. Their times may be read by what \
             another run said:",
            paint.warn("careful:"),
            count(check.clocks_redefined.len() as u64, "run")
        ));
        out.list(check.clocks_redefined.iter().map(|r| paint.id(&run_id(*r))), all, paint);
    }
    if check.compacts.is_empty() {
        out.line(
            paint.dim(
                "  no compact is noted in it. A copy made another way leaves no note: what the project lacked before, this can't tell",
            ),
        );
    } else {
        out.line("  compacted; what the state lacked before is not in this file and can't be told:");
        out.list(check.compacts.iter().map(|c| call(c, paint)), all, paint);
    }
}

fn differing(d: &Differs) -> String {
    let whose = match (d.in_file, d.when_opened) {
        (true, false) => "in the state in the file",
        (false, true) => "in the state an open reads",
        _ => "in the state in the file and when opened",
    };
    let what = d.kind().map_or("a count or list", kind);
    match d.object.run() {
        Some(r) if d.kind() == Some(ObjectKind::Run) => format!("run {}, {whose}", run_id(r)),
        Some(r) => format!("{what} of run {}, {whose}", run_id(r)),
        None => format!("{what}, {whose}"),
    }
}

/// One call: when, what, where.
fn call(c: &CallAt, paint: Paint) -> String {
    let run = c.run.map_or_else(String::new, |r| format!(", run {}", run_id(r)));
    format!(
        "{}  {} {}, piece {}{run}",
        paint.date(&utc_of_wall(c.wall)),
        c.call,
        paint.dim(&format!("call {} of the file", c.entry + 1)),
        c.piece + 1
    )
}

fn kind(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Run => "a run",
        ObjectKind::Put => "a run's placement",
        ObjectKind::Cut => "a cut",
        ObjectKind::Item => "a label or marker",
        ObjectKind::Segment => "a clock segment",
        ObjectKind::Pin => "a pin",
        ObjectKind::File => "an attached file",
        ObjectKind::Actor => "a person",
        ObjectKind::Reference => "a reference",
        ObjectKind::Copy => "a copied project",
        ObjectKind::Attachment => "an attachment",
        ObjectKind::Path => "a path",
        ObjectKind::KeepRule => "a track's keep rule",
        ObjectKind::KeptStretch => "a kept stretch",
        ObjectKind::Hole => "a stretch dropped by a rule",
        _ => "another object",
    }
}

fn kinds(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Run => "runs",
        ObjectKind::Put => "placements (puts)",
        ObjectKind::Cut => "cuts",
        ObjectKind::Item => "labels, markers",
        ObjectKind::Segment => "clock segments",
        ObjectKind::Pin => "pins",
        ObjectKind::File => "attached files",
        ObjectKind::Actor => "people",
        ObjectKind::Reference => "references",
        ObjectKind::Copy => "copied projects",
        ObjectKind::Attachment => "attachments",
        ObjectKind::Path => "paths",
        ObjectKind::KeepRule => "keep rules",
        ObjectKind::KeptStretch => "kept stretches",
        ObjectKind::Hole => "stretches dropped by rules",
        _ => "other objects",
    }
}

fn count(n: u64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        let _written = write!(out, "{b:02x}");
        out
    })
}

fn run_id(run: RunId) -> String {
    format!("{}-{:016x}", hex(&run.record), run.nonce)
}

/// `n` bytes as a person reads them.
pub(crate) fn bytes(n: u64) -> String {
    const MB: u64 = 1_000_000;
    if n < MB {
        format!("{} kB", n.div_ceil(1000))
    } else {
        format!("{}.{} MB", n / MB, n % MB / (MB / 10))
    }
}
