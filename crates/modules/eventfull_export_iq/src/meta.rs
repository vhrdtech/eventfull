//! The description of the samples.

use std::fmt::Write as _;

use eventfull_export_module::Cell;
use eventfull_export_module::api::{ChannelOwned, FactOwned, Scale};
use eventfull_export_module::settings::{DecimalSign, TimeForm, ValueSettings};
use eventfull_export_module::text::{NOT_RECORDED, Wording};

use crate::Plan;

/// The version of SigMF the description keeps to.
const VERSION: &str = "1.2.6";

/// Samples without a gap.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Capture {
    /// Its first sample in the file.
    pub(crate) sample_start: u64,
    /// The same among all frames, those not recorded included.
    pub(crate) frame: u64,
}

impl Plan {
    /// The description of a file of `captures` whose bytes have the SHA-512 `hash`.
    pub(crate) fn meta(&self, captures: &[Capture], hash: &[u8]) -> String {
        let dates = ValueSettings { time: TimeForm::Absolute, ..ValueSettings::default() };
        let words = Wording::new(self.clock, dates, DecimalSign::Point).exact();
        let rate = Cell::Ratio { num: self.rate.num.into(), den: self.rate.den };
        let mut hex = String::with_capacity(hash.len() * 2);
        for byte in hash {
            put(&mut hex, format_args!("{byte:02x}"));
        }
        let mut out = String::from("{\n  \"global\": {\n");
        put(&mut out, format_args!("    \"core:datatype\": \"{}\",\n", self.datatype));
        put(&mut out, format_args!("    \"core:version\": \"{VERSION}\",\n"));
        put(&mut out, format_args!("    \"core:sample_rate\": {},\n", words.text(rate).unwrap_or_default()));
        put(&mut out, format_args!("    \"core:num_channels\": {},\n", self.channels.len()));
        put(&mut out, format_args!("    \"core:sha512\": \"{hex}\",\n"));
        put(&mut out, format_args!("    \"core:recorder\": {},\n", quoted(&self.program)));
        put(&mut out, format_args!("    \"core:description\": {}\n", quoted(&self.description(&words))));
        out.push_str("  },\n  \"captures\": [");
        for (n, capture) in captures.iter().enumerate() {
            let Capture { sample_start, frame } = capture;
            let comma = if n == 0 { "" } else { "," };
            put(
                &mut out,
                format_args!("{comma}\n    {{\"core:sample_start\": {sample_start}, \"core:global_index\": {frame}"),
            );
            let tick = self.grid.tick(*frame).filter(|_| self.clock.wall_zero.is_some());
            if let Some(time) = tick.and_then(|tick| words.text(Cell::Time(tick))) {
                put(&mut out, format_args!(", \"core:datetime\": \"{time}\""));
            }
            out.push('}');
        }
        out.push_str("\n  ],\n  \"annotations\": []\n}\n");
        out
    }

    /// What has no field of its own, a line each.
    fn description(&self, words: &Wording) -> String {
        let mut lines = Vec::new();
        lines.extend([&self.title, &self.track, &self.source].into_iter().filter(|text| !text.is_empty()).cloned());
        lines.extend(self.channels.iter().enumerate().filter_map(|(n, channel)| channel_line(n, channel)));
        lines.extend(self.facts.iter().map(|fact| fact_line(fact, &Wording::of_export())));
        lines.extend(self.track_facts.iter().map(|fact| fact_line(fact, words)));
        lines.join("\n")
    }
}

fn put(out: &mut String, text: std::fmt::Arguments<'_>) {
    out.write_fmt(text).expect("a String takes every write");
}

/// What the stored numbers of a channel are worth; none where there is nothing to say.
fn channel_line(n: usize, channel: &ChannelOwned) -> Option<String> {
    let ChannelOwned { name, unit, description, scale } = channel;
    if name.is_empty() && unit.is_empty() && description.is_empty() && scale.is_none() {
        return None;
    }
    let mut line = format!("Channel {n}: {name}");
    if !description.is_empty() {
        put(&mut line, format_args!(", {description}"));
    }
    if let Some(Scale { factor_num, factor_den, offset_num, offset_den }) = scale {
        put(&mut line, format_args!("; value = sample * {factor_num}/{factor_den}"));
        if *offset_num != 0 {
            put(&mut line, format_args!(" + {offset_num}/{offset_den}"));
        }
    }
    if !unit.is_empty() {
        put(&mut line, format_args!("; unit {unit}"));
    }
    Some(line)
}

fn fact_line(fact: &FactOwned, words: &Wording) -> String {
    let value = match Cell::from(&fact.value) {
        Cell::NotRecorded => NOT_RECORDED.to_owned(),
        cell => words.text(cell).unwrap_or_default(),
    };
    let unit = words.fact_unit(fact);
    let space = if unit.is_empty() { "" } else { " " };
    format!("{}: {value}{space}{unit}", fact.name)
}

/// `text` as a string of JSON.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if u32::from(c) < 0x20 => put(&mut out, format_args!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn a_text_stays_one_string_of_json() {
        assert_eq!(quoted("a \"b\" \\ c\n\u{1}é"), "\"a \\\"b\\\" \\\\ c\\n\\u0001é\"");
    }
}
