//! Live values for the shell: the tracks, runs and clocks of the project named earlier on the line.

use std::ffi::OsStr;
use std::path::PathBuf;

use clap_complete::CompletionCandidate;
use eventfull_query::{Answer, ClocksArgs, Question, ROWS_MAX, RunsArgs, Source, TracksArgs};

/// The project named on the line being completed.
fn asked() -> Option<Source> {
    // the program's own name is a file too
    let path = vc_complete::comp_words().into_iter().skip(1).map(PathBuf::from).find(|p| p.is_file())?;
    Source::open(&path, "eventfull-project").ok()
}

/// The tracks, each with its kind and item type.
pub(crate) fn track(typed: &OsStr) -> Vec<CompletionCandidate> {
    let typed = typed.to_string_lossy();
    let question = Question::Tracks(TracksArgs { limit: Some(ROWS_MAX), ..TracksArgs::default() });
    let Some(Ok(Answer::Tracks(found))) = asked().map(|s| s.ask(&question)) else {
        return Vec::new();
    };
    let rows = found.tracks.rows.into_iter().map(|t| {
        let value = if t.track.name.is_empty() { t.track.id } else { t.track.name };
        (value, format!("{} of {}", t.kind, t.item))
    });
    rows.filter(|(value, _)| vc_complete::starts(value, &typed))
        .map(|(value, help)| vc_complete::cand(value, help))
        .collect()
}

/// The runs by their short ids, each with the program that wrote it.
pub(crate) fn run(typed: &OsStr) -> Vec<CompletionCandidate> {
    let typed = typed.to_string_lossy();
    let question = Question::Runs(RunsArgs { limit: Some(ROWS_MAX), cursor: None });
    let Some(Ok(Answer::Runs(found))) = asked().map(|s| s.ask(&question)) else {
        return Vec::new();
    };
    let rows = found.runs.rows.into_iter().map(|r| {
        let help = r.maker.map_or_else(String::new, |m| format!("{} {}, ", m.name, m.version));
        (r.run.short, format!("{help}{} tracks", r.tracks))
    });
    rows.filter(|(value, _)| vc_complete::starts(value, &typed))
        .map(|(value, help)| vc_complete::cand(value, help))
        .collect()
}

/// The clocks by name, each with its rate.
pub(crate) fn clock(typed: &OsStr) -> Vec<CompletionCandidate> {
    let typed = typed.to_string_lossy();
    let question = Question::Clocks(ClocksArgs { limit: Some(ROWS_MAX), cursor: None });
    let Some(Ok(Answer::Clocks(found))) = asked().map(|s| s.ask(&question)) else {
        return Vec::new();
    };
    let rows = found.clocks.rows.into_iter().map(|c| (if c.name.is_empty() { c.key } else { c.name }, c.rate));
    rows.filter(|(value, _)| vc_complete::starts(value, &typed))
        .map(|(value, help)| vc_complete::cand(value, help))
        .collect()
}
