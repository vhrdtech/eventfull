//! Texts from a file, made safe for a terminal and bounded.

/// The most bytes of a name.
pub(crate) const NAME_BYTES_MAX: usize = 256;
/// The most bytes of a sentence or a value.
pub(crate) const TEXT_BYTES_MAX: usize = 2048;
/// The most bytes of a text of several lines.
pub(crate) const LINES_BYTES_MAX: usize = 65_536;

/// Whether `c` moves the cursor, hides or reorders text instead of showing something.
fn is_unsafe(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

fn kept(text: &str, bytes_max: usize, line_ends: bool) -> String {
    let mut out = String::with_capacity(text.len().min(bytes_max));
    for c in text.chars() {
        let c = match c {
            '\n' if line_ends => c,
            '\n' | '\t' => ' ',
            c if is_unsafe(c) => '\u{fffd}',
            c => c,
        };
        if out.len() + c.len_utf8() > bytes_max {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}

/// `text` as a name: one line, at most [NAME_BYTES_MAX].
pub(crate) fn name(text: &str) -> String {
    kept(text, NAME_BYTES_MAX, false)
}

/// `text` as one line, at most [TEXT_BYTES_MAX].
pub(crate) fn line(text: &str) -> String {
    kept(text, TEXT_BYTES_MAX, false)
}

/// `text` with its lines, at most [LINES_BYTES_MAX].
pub(crate) fn lines(text: &str) -> String {
    kept(text, LINES_BYTES_MAX, true)
}

/// `bytes` in hex, at most `max` of them.
pub(crate) fn hex(bytes: &[u8], max: usize) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for b in bytes.iter().take(max) {
        write!(out, "{b:02x}").expect("a String takes every write");
    }
    if bytes.len() > max {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_loses_what_a_terminal_obeys() {
        assert_eq!(name("a\u{1b}[31mb\u{202e}c\nd"), "a\u{fffd}[31mb\u{fffd}c d");
        assert_eq!(lines("a\nb\r"), "a\nb\u{fffd}");
    }

    #[test]
    fn a_long_text_is_cut_and_says_so() {
        let cut = name(&"é".repeat(NAME_BYTES_MAX));
        assert!(cut.ends_with('…') && cut.len() <= NAME_BYTES_MAX + '…'.len_utf8());
        assert_eq!(hex(&[1, 2, 255], 2), "0102…");
    }
}
