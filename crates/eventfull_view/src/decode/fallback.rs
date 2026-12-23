//! The fallbacks for a payload of no known type: UTF-8 text, else hex.

use std::fmt;

use super::packet::Packet;
use super::tooltip::Tooltip;
use crate::card::Mark;
use crate::texts::Texts;

/// The longest text label, in characters; a longer text is cut and ends in `..`.
pub(super) const LABEL_CHARS_MAX: usize = 80;
/// A text's short label, in characters.
const SHORT_CHARS: usize = 12;
/// Bytes in the longest hex label.
const LABEL_BYTES_MAX: usize = 16;
/// Bytes in a hex short label.
const SHORT_BYTES: usize = 4;
/// Characters of text in a tooltip.
const TOOLTIP_CHARS_MAX: usize = 240;
/// Bytes in a hex tooltip line.
const LINE_BYTES: usize = 16;
/// Hex lines in a tooltip.
const HEX_LINES_MAX: usize = 8;

/// The payload as text: UTF-8 of printable ASCII, whitespace, letters and digits of any script, and the Latin-1
/// signs (`°`, `µ`). Short binary payloads are often valid UTF-8 of rarer characters, which this keeps for hex.
fn as_text(payload: &[u8]) -> Option<&str> {
    let s = std::str::from_utf8(payload).ok()?;
    let readable = |c: char| matches!(c, ' '..='~' | '\t' | '\n' | '\r' | '\u{A0}'..='\u{FF}') || c.is_alphanumeric();
    (!s.is_empty() && s.chars().all(readable)).then_some(s)
}

/// `s` cut to `max` characters, and whether it was cut.
fn cut(s: &str, max: usize) -> (&str, bool) {
    match s.char_indices().nth(max) {
        Some((at, _)) => (s.get(..at).unwrap_or(s), true),
        None => (s, false),
    }
}

/// Lists the labels of a payload of no known type: its first line of text, else its bytes in hex.
pub(super) fn labels(payload: &[u8], out: &mut Texts) {
    if payload.is_empty() {
        return;
    }
    if let Some(s) = as_text(payload) {
        let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or(s).trim();
        let (full, cut_full) = cut(line, LABEL_CHARS_MAX);
        out.list_fmt(format_args!("{full}{}", if cut_full { ".." } else { "" }));
        let (short, cut_short) = cut(line, SHORT_CHARS);
        if cut_short {
            out.list_fmt(format_args!("{short}.."));
        }
        return;
    }
    out.list_fmt(format_args!("{}", Hex::new(payload, LABEL_BYTES_MAX)));
    if payload.len() > SHORT_BYTES {
        out.list_fmt(format_args!("{}", Hex::new(payload, SHORT_BYTES)));
    }
    out.list_fmt(format_args!("{} B", payload.len()));
}

/// Fills `out` with a payload of no known type as a packet: its length, and its first line of text as the name where
/// it is text; the bytes show raw.
pub(super) fn packet(payload: &[u8], out: &mut Packet) {
    out.set_len(u32::try_from(payload.len()).unwrap_or(u32::MAX));
    if let Some(s) = as_text(payload) {
        let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or(s).trim();
        let (full, was_cut) = cut(line, LABEL_CHARS_MAX);
        out.set_name(format_args!("{full}{}", if was_cut { ".." } else { "" }));
    }
}

/// Adds the tooltip of a payload of no known type: its text, else its bytes in hex by offset.
pub(super) fn tooltip(payload: &[u8], out: &mut Tooltip) {
    if let Some(s) = as_text(payload) {
        out.title(format_args!("Text"), Mark::None);
        let (shown, was_cut) = cut(s, TOOLTIP_CHARS_MAX);
        out.row("text", format_args!("{shown}{}", if was_cut { ".." } else { "" })).text();
        out.line("bytes", format_args!("{}", payload.len()));
        return;
    }
    out.title(format_args!("Bytes"), Mark::None);
    out.line("bytes", format_args!("{}", payload.len()));
    out.heading("Hex");
    for (k, chunk) in payload.chunks(LINE_BYTES).take(HEX_LINES_MAX).enumerate() {
        out.line_fmt(format_args!("{:04X}", k * LINE_BYTES), format_args!("{}", Hex::new(chunk, LINE_BYTES)));
    }
    let shown = LINE_BYTES * HEX_LINES_MAX;
    if payload.len() > shown {
        out.line("..", format_args!("{} more bytes", payload.len() - shown));
    }
}

/// Bytes in hex, space between them, at most `max` of them, then `..` when there are more.
pub(super) struct Hex<'a> {
    bytes: &'a [u8],
    max: usize,
}

impl<'a> Hex<'a> {
    pub(super) fn new(bytes: &'a [u8], max: usize) -> Self {
        Self { bytes, max }
    }
}

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.bytes.iter().take(self.max).enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{b:02X}")?;
        }
        if self.bytes.len() > self.max {
            f.write_str(" ..")?;
        }
        Ok(())
    }
}
