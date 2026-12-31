//! The code in the guide is the code of the examples, so that the guide cannot drift.
//!
//! A comment before a block of the guide names its file. After `from:` the block is a part of the file. The blocks after
//! `whole:` are the file, in their order, blank lines aside.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn read(path: &str) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Each block of the guide: the comment before it, its language and its text.
fn blocks(guide: &str) -> Vec<(Option<&str>, &str, String)> {
    let mut blocks = Vec::new();
    let mut lines = guide.lines();
    let mut marker = None;
    while let Some(line) = lines.next() {
        if let Some(language) = line.strip_prefix("```") {
            let text: Vec<_> = lines.by_ref().take_while(|line| *line != "```").collect();
            blocks.push((marker.take(), language, text.join("\n")));
        } else if let Some(comment) = line.strip_prefix("<!-- ").and_then(|rest| rest.strip_suffix(" -->")) {
            marker = Some(comment);
        } else if !line.is_empty() {
            marker = None;
        }
    }
    blocks
}

fn without_blank_lines(text: &str) -> Vec<&str> {
    text.lines().filter(|line| !line.is_empty()).collect()
}

#[test]
fn the_guide_shows_the_code_of_the_examples() {
    let guide = read("docs/modules.md");
    let mut whole: BTreeMap<&str, String> = BTreeMap::new();
    let mut parts = 0;
    for (marker, language, text) in blocks(&guide) {
        match marker.and_then(|marker| marker.split_once(": ")) {
            Some(("whole", path)) => {
                let all = whole.entry(path).or_default();
                all.push_str(&text);
                all.push('\n');
            }
            Some(("from", path)) => {
                assert!(read(path).contains(&text), "{path} does not have this block of the guide:\n{text}");
                parts += 1;
            }
            _ => assert_ne!(language, "rust", "a block of Rust without its file:\n{text}"),
        }
    }
    for (path, shown) in &whole {
        assert_eq!(without_blank_lines(shown), without_blank_lines(&read(path)), "{path} and the guide differ");
    }
    let libraries = [
        "eventfull_example_call",
        "eventfull_example_chart",
        "eventfull_example_reader",
        "eventfull_example_step",
    ]
    .map(|name| format!("crates/fixtures/{name}/src/lib.rs"));
    for library in &libraries {
        assert!(whole.contains_key(library.as_str()), "the guide does not show {library} in full");
    }
    assert!(parts > 0, "the guide shows no part of a file");
}
