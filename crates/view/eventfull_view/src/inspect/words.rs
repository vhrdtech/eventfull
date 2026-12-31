//! What a track is in a few words, from its definition and its facts: for its lane's head and its overview.

pub use eventfull_field::unit_symbol;
use eventfull_store::TrackFacts;
use eventfull_time::{Clock, Period};
use ww_tape::{ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::amount::sample_rate;
use crate::digits::group_digits;

/// Where a track's items come from in one line, its producer's rows in order (`serial: 0042 · firmware: 0.5.0`); none
/// when it gave none.
pub fn origin_line(facts: &TrackFacts) -> Option<String> {
    let rows: Vec<String> = facts.origin.iter().map(|(name, value)| format!("{name}: {value}")).collect();
    (!rows.is_empty()).then(|| rows.join(" · "))
}

/// What a track carries in a few words, from its definition: `packets`, `keys`, `events`, `series`, `bytes`,
/// `signals`.
pub fn kind_name(def: &TrackDefOwned) -> &'static str {
    let core = |path: &str| matches!(&def.items, ItemsOwned::ShrinkWrap(t) if is_core(t) && t.path == path);
    match &def.kind {
        TrackKindOwned::Events(_) if core(eventfull_core::PACKET_PATH) => "packets",
        TrackKindOwned::Events(_) if core(eventfull_core::KEY_PATH) => "keys",
        TrackKindOwned::Events(_) => "events",
        // a series with axes beside time: a spectrogram, an image stream
        TrackKindOwned::Series(g) if !g.axes.is_empty() => "grid",
        TrackKindOwned::Series(_) => "series",
        TrackKindOwned::Bytes => "bytes",
        TrackKindOwned::Levels(_) => "signals",
        // a kind of a later version of the contract
        TrackKindOwned::Unknown(_) => "track",
    }
}

/// The type of a track's items in a few words: `eventfull_core Packet`, `i16 in samples 1.0.0 at [3]`, `raw bytes`.
pub fn item_type_name(def: &TrackDefOwned) -> String {
    match &def.items {
        ItemsOwned::WireWeaver { api, path, item, .. } => {
            let at: Vec<String> = path.iter().map(|p| p.0.to_string()).collect();
            let v = &api.version;
            let stream = format!("{} {}.{}.{} at [{}]", api.crate_id, v.major.0, v.minor.0, v.patch.0, at.join(", "));
            match item {
                Some(t) => format!("{} in {stream}", type_name(t)),
                None => format!("items of {stream}"),
            }
        }
        ItemsOwned::ShrinkWrap(t) => type_name(t),
        ItemsOwned::RawBytes => "raw bytes".to_owned(),
        ItemsOwned::Numbers { element, unit } => match unit {
            Some(u) => format!("{element} as {} {}", u.krate.crate_id, unit_symbol(u)),
            None => element.to_string(),
        },
        ItemsOwned::Foreign(f) => format!("foreign {f:?}"),
        // a kind of a later version of the contract
        ItemsOwned::Unknown(_) => "unknown".to_owned(),
    }
}

/// What a track's data is, for its lane's head.
///
/// A series' rate, channels and element, `48 kS/s · 2 ch · i16`; a grid's rate and cells, `100 S/s · 128 frequency`; the type of an events track's items, `Packet`. The rate is left out
/// without the track's `clock`.
pub fn facts_line(def: &TrackDefOwned, clock: Option<&Clock>) -> String {
    let mut facts = Vec::new();
    if let TrackKindOwned::Series(g) = &def.kind {
        facts.extend(clock.and_then(|c| sample_rate(c, Period::new(g.period))));
        facts.extend(g.axes.iter().map(|a| format!("{} {}", group_digits(u64::from(a.extent.0)), a.name)));
        if g.axes.is_empty() {
            facts.push(format!("{} ch", g.channels.0));
        }
    }
    let last = |path: &str| path.rsplit("::").next().unwrap_or(path).to_owned();
    match &def.items {
        ItemsOwned::Numbers { element, .. } => facts.push(element.to_string()),
        ItemsOwned::ShrinkWrap(t) | ItemsOwned::WireWeaver { item: Some(t), .. } => facts.push(last(&t.path)),
        ItemsOwned::RawBytes => facts.push("raw bytes".to_owned()),
        _ => {}
    }
    facts.join(" · ")
}

/// Whether `t` is a type of `eventfull_core`, any version.
fn is_core(t: &TypeRefOwned) -> bool {
    t.krate.crate_id == eventfull_core::crate_version().crate_id
}

/// A type as `crate path`.
pub(crate) fn type_name(t: &TypeRefOwned) -> String {
    format!("{} {}", t.krate.crate_id, t.path)
}

/// A doc comment's `text` as plain words: links by their text alone, code without its backticks, escaped marks as
/// themselves. Brackets that are no link stay: `[0, 255]`, `bins[3]`.
pub fn plain_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        plain_line(line, &mut out);
    }
    out
}

/// Adds `rest`, a line of a doc comment, to `out` in plain words.
fn plain_line(mut rest: &str, out: &mut String) {
    while let Some(at) = rest.find(['\\', '`', '[']) {
        let (head, tail) = rest.split_at(at);
        out.push_str(head);
        let after = if tail.starts_with('\\') {
            escaped(tail, out)
        } else if tail.starts_with('`') {
            code(tail, out)
        } else {
            let index = head.ends_with(|c: char| c.is_alphanumeric() || c == '_');
            link(tail, index, out)
        };
        rest = after.unwrap_or_else(|| {
            // a mark that marks nothing: each is one byte
            let (mark, after) = tail.split_at(1);
            out.push_str(mark);
            after
        });
    }
    out.push_str(rest);
}

/// Adds the mark `text` escapes at its start to `out`; what follows it.
fn escaped<'t>(text: &'t str, out: &mut String) -> Option<&'t str> {
    let after = text.strip_prefix('\\')?;
    let mark = after.chars().next().filter(char::is_ascii_punctuation)?;
    out.push(mark);
    after.strip_prefix(mark)
}

/// Adds the code `text` starts with to `out`; what follows it.
fn code<'t>(text: &'t str, out: &mut String) -> Option<&'t str> {
    let inner = text.trim_start_matches('`');
    let ticks = text.strip_suffix(inner)?;
    let (said, after) = inner.split_once(ticks)?;
    out.push_str(said.trim());
    Some(after)
}

/// Adds the text of the link `text` starts with to `out`; what follows it. `index`: the bracket stands right after a
/// word, so without a target it is an index.
fn link<'t>(text: &'t str, index: bool, out: &mut String) -> Option<&'t str> {
    let inner = text.strip_prefix('[')?;
    let (said, after) = inner.split_at(inner.find(['[', ']'])?);
    let after = after.strip_prefix(']')?;
    let said = said.replace('`', "");
    if let Some(after) = after_target(after) {
        out.push_str(&said);
        return Some(after);
    }
    if index || !is_path(&said) {
        return None;
    }
    // `fn@name` tells which of two items of a name is meant
    out.push_str(said.split_once('@').map_or(said.as_str(), |(_, name)| name));
    Some(after)
}

/// What follows the target `text` starts with: `(a::path)` or `[a name]`.
fn after_target(text: &str) -> Option<&str> {
    if let Some(name) = text.strip_prefix('[') {
        let (_, after) = name.split_at(name.find(['[', ']'])?);
        return after.strip_prefix(']');
    }
    let target = text.strip_prefix('(')?;
    let mut open = 1_usize;
    for (at, c) in target.char_indices() {
        match c {
            '(' => open += 1,
            ')' => open -= 1,
            '[' => return None,
            c if c.is_whitespace() => return None,
            _ => {}
        }
        if open == 0 {
            return target.get(at + 1..);
        }
    }
    None
}

/// Whether `text` names an item of code: `Precision::Power`, `stft()`.
fn is_path(text: &str) -> bool {
    text.starts_with(|c: char| c.is_alphabetic() || c == '_') && text.chars().all(|c| c.is_alphanumeric() || "_:!()<>@".contains(c))
}

#[cfg(test)]
mod tests {
    use super::plain_words;

    #[test]
    fn links_and_code_lose_their_marks() {
        for (doc, plain) in [
            ("At most [FFT_MAX].", "At most FFT_MAX."),
            ("Bins: `fft / 2 + 1`.", "Bins: fft / 2 + 1."),
            (
                "Kept ([derived_dimensions](eventfull_store::describe::derived_dimensions)).",
                "Kept (derived_dimensions).",
            ),
            ("For [Precision::Power] and [`Self::stft()`]", "For Precision::Power and Self::stft()"),
            ("[the `step` of it](Settings::step(u32)), then", "the step of it, then"),
            ("[a page][book] and [fn@run]", "a page and run"),
            ("``a ` b`` \\[c\\]", "a ` b [c]"),
            ("one [A]\ntwo `b`", "one A\ntwo b"),
        ] {
            assert_eq!(plain_words(doc), plain, "{doc}");
        }
    }

    #[test]
    fn what_marks_nothing_stays() {
        for doc in [
            "",
            "µs, no marks",
            "0 in [0, 255]",
            "bins[n] of `open",
            "[",
            "a [b",
            "[a [b",
            "C:\\dir é",
            "[3](see below",
        ] {
            assert_eq!(plain_words(doc), doc);
        }
    }

    #[test]
    fn code_keeps_its_brackets() {
        assert_eq!(plain_words("`bins[A]` and `[A](b)`"), "bins[A] and [A](b)");
    }
}
