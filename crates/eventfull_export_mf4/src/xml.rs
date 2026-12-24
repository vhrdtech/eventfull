//! Comments of blocks as XML, ASAM MDF 4.1, the schemas of the comments of the HD, FH and CG block.

use std::fmt::Write as _;

/// The namespace of every comment.
const NAMESPACE: &str = "http://www.asam.net/mdf/v4";

/// A property of a comment: its name, unit and value.
pub(crate) struct Property {
    pub(crate) name: String,
    pub(crate) unit: String,
    pub(crate) value: String,
}

/// The comment `root` with a text and properties.
pub(crate) fn comment(root: &str, text: &str, properties: &[Property]) -> String {
    let mut out = format!("<{root} xmlns=\"{NAMESPACE}\"><TX>{}</TX>", escaped(text));
    if !properties.is_empty() {
        out.push_str("<common_properties>");
        for Property { name, unit, value } in properties {
            write!(out, "<e name=\"{}\"", escaped(name)).expect("a String takes every write");
            if !unit.is_empty() {
                write!(out, " unit=\"{}\"", escaped(unit)).expect("a String takes every write");
            }
            write!(out, ">{}</e>", escaped(value)).expect("a String takes every write");
        }
        out.push_str("</common_properties>");
    }
    write!(out, "</{root}>").expect("a String takes every write");
    out
}

/// Whether a comment holds `text` only with characters replaced.
pub(crate) fn is_changed(text: &str) -> bool {
    text.chars().any(is_foreign)
}

/// Whether XML 1.0 (2.2, `Char`) does not allow `c`.
const fn is_foreign(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

/// The comment of the file's history: this module as the tool that wrote it, and the `program` that asked for it.
pub(crate) fn history(program: &str, version: &str) -> String {
    let (program, tool, version) = (escaped(program), env!("CARGO_PKG_NAME"), escaped(version));
    format!(
        "<FHcomment xmlns=\"{NAMESPACE}\"><TX>Exported for {program}</TX><tool_id>{tool}</tool_id><tool_vendor>vhrd.tech</tool_vendor>\
         <tool_version>{version}</tool_version></FHcomment>"
    )
}

/// `text` for the inside of an element or an attribute. What XML does not allow becomes U+FFFD.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            // a reader would make a space or a line feed of them
            '\t' | '\n' | '\r' => write!(out, "&#{};", u32::from(c)).expect("a String takes every write"),
            c if is_foreign(c) => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Property, comment, is_changed};

    #[test]
    fn every_text_is_escaped() {
        let property = Property {
            name: "a\"b".to_owned(),
            unit: String::new(),
            value: "1 < 2\n]]>\u{0}".to_owned(),
        };
        let got = comment("HDcomment", "R&D", &[property]);
        let want = "<HDcomment xmlns=\"http://www.asam.net/mdf/v4\"><TX>R&amp;D</TX><common_properties>\
                    <e name=\"a&quot;b\">1 &lt; 2&#10;]]&gt;\u{fffd}</e></common_properties></HDcomment>";
        assert_eq!(got, want);
    }

    #[test]
    fn only_what_xml_does_not_allow_is_changed() {
        assert!(!is_changed("a < \"b\" & c\t\r\n\u{fffd}"));
        assert!(["\0", "\u{1b}[1m", "\u{b}", "\u{ffff}"].into_iter().all(is_changed));
    }
}
