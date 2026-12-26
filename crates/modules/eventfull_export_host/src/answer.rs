//! The answers of a module, checked before they are used: it may be a program nobody vouches for.

use eventfull_export_api::{
    ExportErrorOwned, FACTS_MAX, FILES_MAX, FactOwned, FilePlanOwned, LOSSES_MAX, LossOwned, Place, RequestOwned, ScalarOwned,
    VerdictOwned, is_extension, is_suffix, opens_as_program, sentence,
};

use crate::ExportError;

/// `verdict` as it can be shown and used, or what is wrong with it.
pub(crate) fn verdict(verdict: VerdictOwned, request: &RequestOwned) -> Result<VerdictOwned, ExportError> {
    files(&verdict.files)?;
    Ok(VerdictOwned {
        losses: losses(verdict.losses, request)?,
        files: verdict.files,
        about: about(verdict.about)?,
    })
}

/// `facts` with texts that can be shown.
fn about(facts: Vec<FactOwned>) -> Result<Vec<FactOwned>, ExportError> {
    if facts.len() > FACTS_MAX {
        return Err(ExportError::Answer(format!("it says {} things of its files, more than {FACTS_MAX}", facts.len())));
    }
    if facts.iter().any(|fact| matches!(fact.value, ScalarOwned::Ratio { den: 0, .. })) {
        return Err(ExportError::Answer("it says a ratio with a denominator of 0 of its files".to_owned()));
    }
    let of = |fact: FactOwned| FactOwned {
        name: sentence(&fact.name),
        value: match fact.value {
            ScalarOwned::Text(text) => ScalarOwned::Text(sentence(&text)),
            value => value,
        },
        unit: sentence(&fact.unit),
    };
    Ok(facts.into_iter().map(of).collect())
}

fn files(files: &[FilePlanOwned]) -> Result<(), ExportError> {
    if files.is_empty() || files.len() > FILES_MAX {
        return Err(ExportError::Answer(format!("it names {} files, not 1 to {FILES_MAX}", files.len())));
    }
    for (n, file) in files.iter().enumerate() {
        if !is_suffix(&file.suffix) || !is_extension(&file.extension) || (n == 0 && !file.suffix.is_empty()) {
            return Err(ExportError::Answer(format!("the name of its file {n} cannot be used")));
        }
        if opens_as_program(&file.extension) {
            let extension = &file.extension;
            return Err(ExportError::Answer(format!("its file {n} ends in .{extension}, which a system opens as a program")));
        }
        // the names of files differ in more than their case on every system
        let same = |other: &FilePlanOwned| {
            other.suffix.eq_ignore_ascii_case(&file.suffix) && other.extension.eq_ignore_ascii_case(&file.extension)
        };
        if files.iter().take(n).any(same) {
            return Err(ExportError::Answer(format!("its file {n} has the name of another")));
        }
    }
    Ok(())
}

/// `losses` with texts that can be shown and places the request has.
pub(crate) fn losses(losses: Vec<LossOwned>, request: &RequestOwned) -> Result<Vec<LossOwned>, ExportError> {
    if losses.len() > LOSSES_MAX {
        return Err(ExportError::Answer(format!("it names {} losses, more than {LOSSES_MAX}", losses.len())));
    }
    let of = |loss: LossOwned| LossOwned {
        place: place(loss.place, request),
        text: sentence(&loss.text),
        ..loss
    };
    Ok(losses.into_iter().map(of).collect())
}

/// `error` with texts that can be shown, and a place the request has.
pub(crate) fn error(error: ExportErrorOwned, request: &RequestOwned) -> ExportErrorOwned {
    match error.with_sentences() {
        ExportErrorOwned::Unfit { place: at, reason } => ExportErrorOwned::Unfit { place: place(at, request), reason },
        error => error,
    }
}

/// `place`, or the nearest one around it that the request has.
fn place(place: Place, request: &RequestOwned) -> Place {
    let track = |n: u16| request.tracks.get(usize::from(n));
    match place {
        Place::Track(n) if track(n).is_some() => place,
        Place::Part { track: n, part } => match track(n) {
            Some(of) if usize::from(part) < of.shape.parts() => place,
            Some(_) => Place::Track(n),
            None => Place::Export,
        },
        _ => Place::Export,
    }
}
