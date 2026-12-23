//! One cell as XML.

use std::fmt::Write as _;

use eventfull_export_base::{NOT_RECORDED, TimeForm, Value, Wording};

/// Digits a spreadsheet keeps of a number.
pub(crate) const DIGITS_MAX: u8 = 15;
/// The first whole number of more digits.
const WHOLE_END: u128 = 10_u128.pow(DIGITS_MAX as u32);
/// Characters a cell holds, in UTF-16 units.
pub(crate) const TEXT_MAX: u32 = 32_767;
/// The largest number a spreadsheet takes; the smallest is the smallest normal one.
const NUMBER_MAX: f64 = 9.999_999_999_999_99e307;

/// How a cell looks: its place in the styles of the workbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// As the program has it.
    Plain = 0,
    /// The name of a column.
    Name = 1,
    /// The unit under a name, and what was not recorded.
    Grey = 2,
    /// A whole number, never with an exponent.
    Whole = 3,
    /// A number with the decimals asked for.
    Decimals = 4,
}

/// The letters of column `n`, from 0: `A`, `Z`, `AA`.
pub(crate) fn letters(n: usize) -> String {
    let mut rest = n + 1;
    let mut out = Vec::new();
    while rest > 0 {
        rest -= 1;
        out.push(char::from(b'A' + u8::try_from(rest % 26).expect("below 26")));
        rest /= 26;
    }
    out.iter().rev().collect()
}

/// Whether a spreadsheet holds every digit of `n`.
pub(crate) fn fits(n: i128) -> bool {
    n.unsigned_abs() < WHOLE_END
}

/// Adds the cell at `place`, such as `B7`, of `value` to `out`; an empty one adds nothing.
pub(crate) fn push(out: &mut String, place: &str, value: &Value, words: &Wording<'_>) {
    let fraction = if words.options().decimals.is_some() {
        Style::Decimals
    } else {
        Style::Plain
    };
    match value {
        Value::Empty => {}
        Value::NotRecorded | Value::Ratio { den: 0, .. } => push_text(out, place, NOT_RECORDED, Style::Grey),
        Value::Bool(yes) => {
            write!(out, "<c r=\"{place}\" t=\"b\"><v>{}</v></c>", u8::from(*yes)).expect("a String takes every write");
        }
        Value::Int(n) if fits(*n) => push_number(out, place, &n.to_string(), Style::Whole),
        Value::Ratio { num, den } => push_quotient(out, place, (*num, *den), words, fraction),
        Value::F32(v) if in_range(f64::from(*v)) => push_number(out, place, &exact(value, words), fraction),
        Value::F64(v) if in_range(*v) => push_number(out, place, &exact(value, words), fraction),
        Value::Time(_) if words.time_form() == TimeForm::Ticks => push_digits(out, place, &exact(value, words), Style::Whole),
        Value::Time(at) if words.time_form() == TimeForm::Relative => {
            let Some(base) = words.head().time() else { return };
            let (num, den) = base.rate.parts();
            // Ticks over a rate of num / den a second; the product fits: a tick has 64 bits and so has den.
            let ticks = i128::from(at.0) - i128::from(base.start.0);
            match ticks.checked_mul(i128::from(den)) {
                Some(ticks) => push_quotient(out, place, (ticks, num), words, fraction),
                None => push_text(out, place, &exact(value, words), Style::Plain),
            }
        }
        Value::Decimal { .. } => push_digits(out, place, &exact(value, words), fraction),
        _ => push_text(out, place, &exact(value, words), Style::Plain),
    }
}

/// `value` with every digit.
fn exact(value: &Value, words: &Wording<'_>) -> String {
    words.exact().text(value).unwrap_or_default()
}

/// Whether a spreadsheet takes `v` as a number: finite, not too large, and not so small that it becomes 0.
fn in_range(v: f64) -> bool {
    v == 0.0 || (f64::MIN_POSITIVE..=NUMBER_MAX).contains(&v.abs())
}

/// Adds `num / den`: a number where a double holds it or its decimals never end, else its digits.
fn push_quotient(out: &mut String, place: &str, (num, den): (i128, u64), words: &Wording<'_>, style: Style) {
    const DOUBLE_WHOLE_END: u128 = 1 << 53;
    let digits = words.exact().text(&Value::Ratio { num, den }).unwrap_or_default();
    let ends = eventfull_export_base::ratio_ends(den);
    let double = num.unsigned_abs() < DOUBLE_WHOLE_END && den.is_power_of_two();
    if significant(&digits) <= usize::from(DIGITS_MAX) || double || !ends {
        // The nearest double of the digits, in its shortest form.
        let number = digits.parse::<f64>().map_or(digits, |v| words.exact().text(&Value::F64(v)).unwrap_or_default());
        push_number(out, place, &number, style);
    } else {
        push_text(out, place, &digits, Style::Plain);
    }
}

/// Adds the number of `digits`, as text where it has more than a spreadsheet keeps.
fn push_digits(out: &mut String, place: &str, digits: &str, style: Style) {
    if significant(digits) <= usize::from(DIGITS_MAX) {
        push_number(out, place, digits, style);
    } else {
        push_text(out, place, digits, Style::Plain);
    }
}

/// Digits of `number` between its first and its last that is not 0.
fn significant(number: &str) -> usize {
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    digits.trim_matches('0').len()
}

fn push_number(out: &mut String, place: &str, number: &str, style: Style) {
    write!(out, "<c r=\"{place}\" s=\"{}\"><v>{number}</v></c>", style as u8).expect("a String takes every write");
}

/// Adds `text` as a cell, cut to [TEXT_MAX].
pub(crate) fn push_text(out: &mut String, place: &str, text: &str, style: Style) {
    let head = format!("<c r=\"{place}\" s=\"{}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">", style as u8);
    out.push_str(&head);
    push_escaped(out, cut(text));
    out.push_str("</t></is></c>");
}

/// `text` cut to what a cell holds, between two characters.
fn cut(text: &str) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > TEXT_MAX as usize
    });
    end.map_or(text, |(at, _)| text.get(..at).unwrap_or(text))
}

/// Adds `text` for XML. What XML cannot hold is written `_x001F_`, as spreadsheets do, and so is a text that looks
/// like it.
pub(crate) fn push_escaped(out: &mut String, text: &str) {
    for (at, c) in text.char_indices() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '_' if text.get(at..).is_some_and(is_escape) => out.push_str("_x005F_"),
            '\t' | '\n' => out.push(c),
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {
                write!(out, "_x{:04X}_", u32::from(c)).expect("a String takes every write");
            }
            _ => out.push(c),
        }
    }
}

/// Whether `text` starts like an escape: `_x`, four hexadecimal digits, `_`.
fn is_escape(text: &str) -> bool {
    let mut rest = text.bytes();
    rest.next() == Some(b'_')
        && rest.next() == Some(b'x')
        && rest.by_ref().take(4).filter(u8::is_ascii_hexdigit).count() == 4
        && rest.next() == Some(b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_have_letters() {
        assert_eq!([0, 25, 26, 701, 702, 1023].map(letters), ["A", "Z", "AA", "ZZ", "AAA", "AMJ"]);
    }

    #[test]
    fn text_is_cut_between_characters() {
        let long = "🎵".repeat(20_000);
        assert_eq!(cut(&long).chars().count(), 16_383, "two units each, and no half of one");
        assert_eq!(cut("short"), "short");
    }

    #[test]
    fn what_xml_cannot_hold_is_escaped() {
        let mut out = String::new();
        push_escaped(&mut out, "a<b>&\"\r\u{1}_x000D_ _x_");
        assert_eq!(out, "a&lt;b&gt;&amp;&quot;_x000D__x0001__x005F_x000D_ _x_");
    }

    #[test]
    fn digits_are_counted_without_the_zeros_around_them() {
        assert_eq!(["0.001200", "-120000", "0", "123456789012345.6"].map(significant), [2, 2, 0, 16]);
    }
}
