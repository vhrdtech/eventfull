//! The checks every request passes before its format sees it.

use eventfull_export_api::{
    AxisOwned, BLOCK_BYTES_MAX, COLUMNS_MAX, ChannelOwned, Clock, FACTS_MAX, FactOwned, FormatInfoOwned, FrameGrid, INPUTS_MAX, Kind,
    Place, Ratio, RecordedInput, RecordedOwned, RequestOwned, ScalarOwned, ShapeKind, ShapeOwned, Stored, TRACKS_MAX, TrackOwned,
};

use ww_tape::bank::BANK_SIGNALS_MAX;

use crate::{Result, unfit};

/// Whether the format can take `request`: what the contract says, and the tracks `info` takes.
pub(crate) fn check(info: &FormatInfoOwned, request: &RequestOwned) -> Result<()> {
    let tracks = request.tracks.len();
    if tracks == 0 || tracks > TRACKS_MAX {
        return Err(unfit(Place::Export, format!("An export has 1 to {TRACKS_MAX} tracks, not {tracks}.")));
    }
    facts(&request.facts, Place::Export)?;
    for (n, track) in (0_u16..).zip(&request.tracks) {
        check_track(track, n)?;
        taken(info, request, track, n)?;
    }
    Ok(())
}

/// Whether the format takes the kind of `track`, and as many of them.
fn taken(info: &FormatInfoOwned, request: &RequestOwned, track: &TrackOwned, n: u16) -> Result<()> {
    let Some(kind) = track.shape.kind() else {
        return Err(unfit(Place::Track(n), "The module is too old for this kind of track."));
    };
    let Some(takes) = info.takes.iter().find(|takes| takes.shape == kind) else {
        return Err(unfit(Place::Track(n), format!("{} does not take {}.", info.label, name(kind))));
    };
    let given = request.tracks.iter().filter(|track| track.shape.kind() == Some(kind)).count();
    if given > usize::from(takes.tracks_max) {
        let tracks = if takes.tracks_max == 1 { "track" } else { "tracks" };
        let reason = format!("{} takes at most {} {tracks} of {}, not {given}.", info.label, takes.tracks_max, name(kind));
        return Err(unfit(Place::Export, reason));
    }
    Ok(())
}

/// What the tracks of `kind` hold, for a sentence.
const fn name(kind: ShapeKind) -> &'static str {
    match kind {
        ShapeKind::Table => "table rows",
        ShapeKind::Samples => "samples",
        ShapeKind::CanFrames => "CAN frames",
        ShapeKind::Levels => "digital signals",
        ShapeKind::Grid => "values over time and another axis",
        ShapeKind::SampleBlocks => "recorded samples",
        ShapeKind::SignalBlocks => "recorded digital signals",
        ShapeKind::Unknown(_) => "this kind of data",
    }
}

fn check_track(track: &TrackOwned, n: u16) -> Result<()> {
    let place = Place::Track(n);
    facts(&track.facts, place)?;
    let Clock { ticks_per_second, .. } = track.clock;
    above_zero(ticks_per_second, place, "clock")?;
    let parts = track.shape.parts();
    // a bank has limits of its own, far above those of columns
    if let ShapeOwned::SignalBlocks { signals, picked, inputs, .. } = &track.shape {
        return bank(*signals, picked, inputs, place);
    }
    if parts == 0 || parts > COLUMNS_MAX {
        return Err(unfit(place, format!("A track has 1 to {COLUMNS_MAX} columns, channels or signals, not {parts}.")));
    }
    match &track.shape {
        ShapeOwned::Table { columns, .. } => {
            for (part, column) in (0_u16..).zip(columns) {
                kind(column.kind, Place::Part { track: n, part })?;
            }
        }
        ShapeOwned::Samples { channels, stored, rate, frames, missing, .. }
        | ShapeOwned::SampleBlocks { channels, stored, rate, frames, missing, .. } => {
            above_zero(*rate, place, "sample rate")?;
            if matches!(stored, Stored::Unknown(_)) {
                return Err(unfit(place, "The module is too old for this type of samples."));
            }
            if missing.zip(*frames).is_some_and(|(missing, frames)| missing > frames) {
                return Err(unfit(place, "More frames are missing than there are."));
            }
            for (part, channel) in (0_u16..).zip(channels) {
                if channel.scale.is_some_and(|scale| scale.factor_den == 0 || scale.offset_den == 0) {
                    return Err(unfit(Place::Part { track: n, part }, "The scale has a denominator of 0."));
                }
            }
        }
        ShapeOwned::Grid { cell, stored, axis, .. } => grid((cell, *stored), axis, n)?,
        _ => {}
    }
    if let ShapeOwned::SampleBlocks { channels, stored, rate, first, recorded: of, .. } = &track.shape {
        recorded(of, (channels.len(), *stored), place)?;
        if FrameGrid::new(ticks_per_second, *rate, *first).is_none() {
            return Err(unfit(place, "The sample rate or the clock has too many digits to place the frames by."));
        }
    }
    Ok(())
}

/// Whether `of` can be read as `channels` channels that go out as `stored`.
fn recorded(of: &RecordedOwned, (channels, stored): (usize, Stored), place: Place) -> Result<()> {
    if of.parts.count().is_none() {
        return Err(unfit(place, "The module is too old for this kind of channel."));
    }
    let is_rising = of.picked.is_sorted_by(|a, b| a < b);
    if of.picked.len() != channels || !is_rising || of.picked.last().is_some_and(|last| *last >= of.held) {
        return Err(unfit(place, "The channels to write are not among those recorded, each once and in order."));
    }
    if of.is_scaled && stored != Stored::F64 {
        return Err(unfit(place, "Scaled samples go out as 64-bit floats only."));
    }
    if of.inputs.is_empty() || of.inputs.len() > INPUTS_MAX {
        let reason = format!(
            "The samples come from 1 to {INPUTS_MAX} parts of runs, not {}. Choose a shorter span.",
            of.inputs.len()
        );
        return Err(unfit(place, reason));
    }
    if of.inputs.iter().any(|input| input.first_item >= input.end_item) {
        return Err(unfit(place, "A part of a run holds no samples."));
    }
    Ok(())
}

/// Whether the signals `picked` of a bank of `signals`, from the parts of runs `inputs`, can be read.
fn bank(signals: u32, picked: &[u32], inputs: &[RecordedInput], place: Place) -> Result<()> {
    if usize::try_from(signals).map_or(true, |signals| signals == 0 || signals > BANK_SIGNALS_MAX) {
        return Err(unfit(place, format!("A bank has 1 to {BANK_SIGNALS_MAX} signals, not {signals}.")));
    }
    if !picked.is_sorted_by(|a, b| a < b) || picked.last().is_some_and(|last| *last >= signals) {
        return Err(unfit(place, "The signals to write are not among those of the bank, each once and in order."));
    }
    runs(inputs, place)
}

/// Whether the parts of runs `inputs` can be read.
fn runs(inputs: &[RecordedInput], place: Place) -> Result<()> {
    if inputs.is_empty() || inputs.len() > INPUTS_MAX {
        let reason = format!("The data comes from 1 to {INPUTS_MAX} parts of runs, not {}. Choose a shorter span.", inputs.len());
        return Err(unfit(place, reason));
    }
    if inputs.iter().any(|input| input.first_item >= input.end_item) {
        return Err(unfit(place, "A part of a run holds nothing to take."));
    }
    Ok(())
}

/// Whether a grid of `cell` over `axis`, track `n`, can be sent.
fn grid((cell, stored): (&ChannelOwned, Stored), axis: &AxisOwned, n: u16) -> Result<()> {
    let place = Place::Track(n);
    if axis.places == 0 || axis.den == 0 {
        return Err(unfit(place, "The axis beside time has no place, or a denominator of 0."));
    }
    if cell.scale.is_some_and(|scale| scale.factor_den == 0 || scale.offset_den == 0) {
        return Err(unfit(Place::Part { track: n, part: 0 }, "The scale has a denominator of 0."));
    }
    let Some(size) = stored.size() else {
        return Err(unfit(place, "The module is too old for this type of values."));
    };
    let most = BLOCK_BYTES_MAX / 2 / size;
    if usize::try_from(axis.places).is_ok_and(|places| places <= most) {
        return Ok(());
    }
    let reason = format!("A step of time holds {} values; at most {most} of this type go into a file.", axis.places);
    Err(unfit(place, reason))
}

fn facts(facts: &[FactOwned], place: Place) -> Result<()> {
    if facts.len() > FACTS_MAX {
        return Err(unfit(place, format!("At most {FACTS_MAX} facts, not {}.", facts.len())));
    }
    if facts.iter().any(|fact| matches!(fact.value, ScalarOwned::Ratio { den: 0, .. })) {
        return Err(unfit(place, "A fact has a denominator of 0."));
    }
    Ok(())
}

fn above_zero(ratio: Ratio, place: Place, what: &str) -> Result<()> {
    if ratio.num == 0 || ratio.den == 0 {
        return Err(unfit(place, format!("The {what} is not above 0.")));
    }
    Ok(())
}

fn kind(kind: Kind, place: Place) -> Result<()> {
    match kind {
        Kind::Int { min, max } if min > max => Err(unfit(place, "The smallest value is above the largest.")),
        Kind::Ratio { den: 0 } => Err(unfit(place, "The column has a denominator of 0.")),
        Kind::Unknown(_) => Err(unfit(place, "The module is too old for this kind of column.")),
        _ => Ok(()),
    }
}
