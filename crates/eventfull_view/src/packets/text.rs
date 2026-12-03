//! The texts of packet rows, written into a lane's [Texts] without allocating: durations, raw bytes, the decoded line,
//! and a text cut to its room.

use std::fmt;

use crate::decode::Packet;
use crate::texts::{Text, TextList, Texts};

/// Bytes a row shows raw; more are counted after them.
pub const ROW_BYTES_MAX: usize = 8;
/// What ends a text cut short.
pub const ELLIPSIS: &str = "\u{2026}";

/// Seconds as a short duration, three significant digits in the largest unit that keeps one before the point:
/// `310 µs`, `1.25 ms`, `35 s`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Dur(pub f64);

/// Units of [Dur], largest first: name and seconds of one.
const DUR_UNITS: [(&str, f64); 5] = [("s", 1.0), ("ms", 1e-3), ("µs", 1e-6), ("ns", 1e-9), ("ps", 1e-12)];

impl fmt::Display for Dur {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.0.abs();
        let (name, one) = DUR_UNITS.iter().copied().find(|(_, one)| s >= *one).unwrap_or(("ps", 1e-12));
        let v = s / one;
        let digits = if v >= 100.0 {
            0
        } else if v >= 10.0 {
            1
        } else {
            2
        };
        // trailing zeros are dropped: 1.50 ms reads 1.5 ms
        let mut buf = crate::digits::StackText::<32>::new();
        fmt::write(&mut buf, format_args!("{v:.digits$}"))?;
        let t = buf.as_str();
        let t = if t.contains('.') {
            t.trim_end_matches('0').trim_end_matches('.')
        } else {
            t
        };
        write!(f, "{t} {name}")
    }
}

/// Bytes in hex with a space between, at most [ROW_BYTES_MAX], then `… +N B` for the rest.
pub(crate) struct RowBytes<'a>(pub &'a [u8]);

impl fmt::Display for RowBytes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().take(ROW_BYTES_MAX).enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{b:02X}")?;
        }
        if self.0.len() > ROW_BYTES_MAX {
            write!(f, " {ELLIPSIS} +{} B", self.0.len() - ROW_BYTES_MAX)?;
        }
        Ok(())
    }
}

/// Bytes in hex with a space between, all of them.
pub(crate) struct HexLine<'a>(pub &'a [u8]);

impl fmt::Display for HexLine<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{b:02X}")?;
        }
        Ok(())
    }
}

/// A packet's decoded line: its name and note, then each field `name=value unit` two spaces apart; with `fields`
/// false, the note, else the name.
pub(crate) struct Line<'a> {
    pub packet: &'a Packet,
    pub fields: bool,
}

impl fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let p = self.packet;
        if !self.fields {
            return f.write_str(if p.note().is_empty() { p.name() } else { p.note() });
        }
        let mut sep = "";
        for part in [p.name(), p.note()] {
            if !part.is_empty() {
                write!(f, "{sep}{part}")?;
                sep = " ";
            }
        }
        for field in p.fields() {
            write!(f, "{}{}={}", if sep.is_empty() { "" } else { "  " }, field.name, field.value)?;
            if !field.unit.is_empty() {
                write!(f, " {}", field.unit)?;
            }
            sep = " ";
        }
        Ok(())
    }
}

/// Text `t` of `texts` as it fits `room` points measured by `width`: whole, else cut on a char with [ELLIPSIS], else
/// empty when not even the ellipsis fits.
pub(crate) fn fit(texts: &mut Texts, t: Text, room: f64, width: &dyn Fn(&str) -> f64) -> Text {
    let s = texts.get(t);
    if width(s) <= room {
        return t;
    }
    let ell = width(ELLIPSIS);
    if ell > room {
        return Text::EMPTY;
    }
    // the longest prefix that fits with the ellipsis: binary search over char boundaries
    let ends: usize = s.char_indices().count();
    let (mut lo, mut hi) = (0usize, ends);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let end = s.char_indices().nth(mid).map_or(s.len(), |(i, _)| i);
        if width(s.get(..end).unwrap_or_default()) + ell <= room {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let end = s.char_indices().nth(lo).map_or(s.len(), |(i, _)| i);
    let cut = s.get(..end).unwrap_or_default().trim_end().len();
    texts.push_prefix(t, cut, ELLIPSIS)
}

/// Text `t` of `texts` wrapped into lines measured by `width`: the first line `rooms.0` points wide, then at most
/// `more_max` further lines `rooms.1` wide each, listed in `texts`.
///
/// A line breaks after a field first (two spaces), else at a space, else on a char. The last line is cut with
/// [ELLIPSIS] where the rest does not fit it.
pub(crate) fn wrap(
    texts: &mut Texts,
    t: Text,
    (first, rest): (f64, f64),
    more_max: usize,
    width: &dyn Fn(&str) -> f64,
) -> (Text, TextList) {
    let start = texts.list_start();
    let mut from = 0;
    let mut head = Text::EMPTY;
    for k in 0..=more_max {
        let room = if k == 0 { first } else { rest };
        let s = texts.get(t);
        let tail = s.get(from..).unwrap_or_default();
        from += tail.len() - tail.trim_start().len();
        let tail = tail.trim_start();
        let end = if k == more_max || width(tail) <= room {
            None
        } else {
            break_at(tail, room, width)
        };
        let line = match end {
            Some(end) => texts.part(t, from..from + tail.get(..end).unwrap_or_default().trim_end().len()),
            None => fit(texts, texts.part(t, from..s.len()), room, width),
        };
        if k == 0 {
            head = line;
        } else if !line.is_empty() {
            texts.list_push(line);
        }
        match end {
            Some(end) => from += end,
            None => break,
        }
    }
    (head, texts.list_since(start))
}

/// Where the longest start of `s` that fits `room` points ends, in bytes: after a field, else at a space, else on a
/// char; None where not even one char fits.
fn break_at(s: &str, room: f64, width: &dyn Fn(&str) -> f64) -> Option<usize> {
    let fits = |end: usize| end > 0 && width(s.get(..end).unwrap_or_default().trim_end()) <= room;
    if let Some((i, _)) = s.rmatch_indices("  ").find(|(i, _)| fits(*i)) {
        return Some(i);
    }
    if let Some((i, _)) = s.rmatch_indices(' ').find(|(i, _)| fits(*i)) {
        return Some(i);
    }
    // the most chars that fit: binary search over char boundaries
    let (mut lo, mut hi) = (0usize, s.chars().count());
    let end_of = |n: usize| s.char_indices().nth(n).map_or(s.len(), |(i, _)| i);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits(end_of(mid)) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    (lo > 0).then(|| end_of(lo))
}

#[cfg(test)]
mod tests {
    use super::{Dur, ELLIPSIS, RowBytes, fit, wrap};
    use crate::texts::Texts;

    #[test]
    fn durations_keep_three_digits() {
        let cases = [
            (310e-6, "310 µs"),
            (1.25e-3, "1.25 ms"),
            (1.5e-3, "1.5 ms"),
            (35.0, "35 s"),
            (12.0e-9, "12 ns"),
            (0.0, "0 ps"),
        ];
        for (s, want) in cases {
            assert_eq!(Dur(s).to_string(), want, "{s}");
        }
    }

    #[test]
    fn a_long_payload_keeps_eight_bytes() {
        let p: Vec<u8> = (0..64).collect();
        assert_eq!(RowBytes(&p).to_string(), format!("00 01 02 03 04 05 06 07 {ELLIPSIS} +56 B"));
        assert_eq!(RowBytes(&[0xA3, 0x6F]).to_string(), "A3 6F");
    }

    #[test]
    fn a_text_is_cut_to_its_room() {
        let w = |s: &str| s.chars().count() as f64 * 6.0;
        let mut texts = Texts::default();
        let t = texts.push("BMS_Status soc=81.5 %");
        let whole = fit(&mut texts, t, 200.0, &w);
        assert_eq!(texts.get(whole), "BMS_Status soc=81.5 %");
        let cut = fit(&mut texts, t, 60.0, &w);
        let nine = "BMS_Status".get(..9).expect("ASCII");
        assert_eq!(texts.get(cut), format!("{nine}{ELLIPSIS}"));
        assert!(fit(&mut texts, t, 3.0, &w).is_empty());
    }

    #[test]
    fn a_text_wraps_after_fields_then_spaces_then_chars() {
        let w = |s: &str| s.chars().count() as f64 * 6.0;
        let mut texts = Texts::default();
        let t = texts.push("BMS_Status  soc=81.5 %  current=-12.25 A  state=charging");
        // 25 chars a line: after a field, the unit kept with its value
        let (head, more) = wrap(&mut texts, t, (150.0, 150.0), 8, &w);
        assert_eq!(texts.get(head), "BMS_Status  soc=81.5 %");
        assert_eq!(texts.list(more).collect::<Vec<_>>(), ["current=-12.25 A", "state=charging"]);
        // one further line: the rest cut on it
        let (head, more) = wrap(&mut texts, t, (150.0, 150.0), 1, &w);
        assert_eq!(texts.get(head), "BMS_Status  soc=81.5 %");
        assert_eq!(texts.list(more).collect::<Vec<_>>(), [format!("current=-12.25 A  state={ELLIPSIS}")]);
        // no further line: cut as before
        let (head, more) = wrap(&mut texts, t, (60.0, 150.0), 0, &w);
        let nine = "BMS_Status".get(..9).expect("ASCII");
        assert_eq!(texts.get(head), format!("{nine}{ELLIPSIS}"));
        assert!(more.is_empty());
        // a field wider than a line breaks at a space, a word wider than a line on a char
        let t = texts.push("note=one two three  abcdefghijklmnop");
        let (head, more) = wrap(&mut texts, t, (60.0, 60.0), 8, &w);
        assert_eq!(texts.get(head), "note=one");
        assert_eq!(texts.list(more).collect::<Vec<_>>(), ["two three", "abcdefghij", "klmnop"]);
    }
}
