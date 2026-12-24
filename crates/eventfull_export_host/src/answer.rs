//! The answers of a module, checked before they are used: it may be a program nobody vouches for.

use eventfull_export_api::{
    ExportErrorOwned, FILES_MAX, FilePlanOwned, LOSSES_MAX, LossOwned, Place, RequestOwned, SENTENCE_MAX, VerdictOwned, is_extension,
    is_suffix,
};
use eventfull_module_api::misleads;

use crate::ExportError;

/// `verdict` as it can be shown and used, or what is wrong with it.
pub(crate) fn verdict(verdict: VerdictOwned, request: &RequestOwned) -> Result<VerdictOwned, ExportError> {
    files(&verdict.files)?;
    Ok(VerdictOwned { losses: losses(verdict.losses, request)?, files: verdict.files })
}

fn files(files: &[FilePlanOwned]) -> Result<(), ExportError> {
    if files.is_empty() || files.len() > FILES_MAX {
        return Err(ExportError::Answer(format!("it names {} files, not 1 to {FILES_MAX}", files.len())));
    }
    for (n, file) in files.iter().enumerate() {
        if !is_suffix(&file.suffix) || !is_extension(&file.extension) || (n == 0) != file.suffix.is_empty() {
            return Err(ExportError::Answer(format!("the name of its file {n} cannot be used")));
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

/// `error` with texts that can be shown.
pub(crate) fn error(error: ExportErrorOwned, request: &RequestOwned) -> ExportErrorOwned {
    match error {
        ExportErrorOwned::Unfit { place: at, reason } => ExportErrorOwned::Unfit { place: place(at, request), reason: sentence(&reason) },
        ExportErrorOwned::Setting { group, field, reason } => ExportErrorOwned::Setting {
            group: sentence(&group),
            field: sentence(&field),
            reason: sentence(&reason),
        },
        ExportErrorOwned::TooLarge { reason } => ExportErrorOwned::TooLarge { reason: sentence(&reason) },
        ExportErrorOwned::BadBlock { reason } => ExportErrorOwned::BadBlock { reason: sentence(&reason) },
        ExportErrorOwned::Failed { reason } => ExportErrorOwned::Failed { reason: sentence(&reason) },
        ExportErrorOwned::NoFormat | ExportErrorOwned::NoJob | ExportErrorOwned::Busy { .. } | ExportErrorOwned::Unknown(_) => error,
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

/// `text` without characters that mislead, cut to [SENTENCE_MAX] bytes.
fn sentence(text: &str) -> String {
    let text = text.get(..text.floor_char_boundary(SENTENCE_MAX)).unwrap_or_default();
    // each character that misleads becomes a space of one byte, so the text only gets shorter
    text.chars().map(|c| if misleads(c) { ' ' } else { c }).collect()
}
