//! Which tracks come out.

use eventfull_feed::FeedSample;
use eventfull_look::LookOwned;
use eventfull_pipeline_api::{GivesOwned, OpenOptionsOwned, PlanOwned, PlannedOwned};
use shrink_wrap::prelude::*;
use ww_tape::{
    ClockDefOwned, ClockKey, ClockNum, ClockOrigin, ClockRate, ClockResolution, DimensionOwned, ElementDesc, Ends, EventsDef, GridDefOwned,
    ItemsOwned, Magnitude, Ratio64, Segment, TrackDefOwned, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned, api_root_id, track_key,
};

use crate::{Error, Info, Port, Result, Tracks};

/// Nanoseconds in a second, and seconds in a nanosecond: the clock of a source that plans none.
const PER_SECOND: Magnitude = Magnitude::pow10(9);
const TICK: Magnitude = Magnitude::pow10(-9);

/// The plan of a job as it is made.
#[derive(Debug, Clone)]
pub struct Planning {
    info: Info,
    /// The clock an output has where nobody names another
    clock: ClockNum,
    planned: Vec<PlannedOwned>,
    /// The clocks of a source
    clocks: Vec<ClockDefOwned>,
    options: Vec<OpenOptionsOwned>,
    /// The outputs whose tracks appear while the job runs
    opened: Vec<Port>,
    notes: Vec<String>,
}

impl Planning {
    pub(crate) fn new(info: Info, tracks: &Tracks) -> Self {
        Self {
            info,
            clock: tracks.all().next().map_or(ClockNum::new(1), |track| track.offered().def.clock),
            planned: Vec::new(),
            clocks: Vec::new(),
            options: Vec::new(),
            opened: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// The tracks planned from now on have the clock of the first track of `input`, not that of the first input.
    ///
    /// # Errors
    ///
    /// The input has no track.
    pub fn clock_of(&mut self, tracks: &Tracks, input: Port) -> Result<()> {
        self.clock = tracks.first(input)?.offered().def.clock;
        Ok(())
    }

    /// A clock of a source, whose ticks are `tick` long and known to `resolution`. The tracks planned from now on have it; those
    /// that nobody plans have the first one. `key` tells it from the other clocks of the source, and is the same at the next
    /// start only where it is the same counter.
    pub fn clock(&mut self, key: ClockKey, label: &str, origin: ClockOrigin, rate: ClockRate, resolution: ClockResolution) -> ClockNum {
        let count = u32::try_from(self.clocks.len()).unwrap_or(u32::MAX);
        let number = ClockNum::new(count.saturating_add(1));
        self.clocks.push(ClockDefOwned {
            number,
            key,
            rate,
            resolution,
            origin,
            label: label.to_owned(),
            owner: [0; 32],
        });
        self.clock = number;
        number
    }

    /// The tracks planned from now on have the clock `number`, made by [clock](Self::clock).
    pub fn on_clock(&mut self, number: ClockNum) {
        self.clock = number;
    }

    /// What the app's opener is told beside the value the person set, for the place `opens` in [Info::opens]: a type of the
    /// opener's own, such as a capture filter.
    pub fn options(&mut self, opens: u16, options: Vec<u8>) {
        self.options.push(OpenOptionsOwned { opens, options });
    }

    /// Plans a track of samples `T` for `output`, `channels` each and `period` ticks apart, in `unit`.
    ///
    /// # Errors
    ///
    /// The output is not one of samples, or has a track already.
    pub fn samples<T: FeedSample>(&mut self, output: Port, channels: u32, period: Ratio64, unit: Option<TypeRefOwned>) -> Result<()> {
        self.samples_of(output, ElementDesc::of_scalar(T::SCALAR, 1), channels, period, unit)
    }

    /// Plans a track of samples of `element`, as [samples](Self::samples) does.
    ///
    /// # Errors
    ///
    /// As [samples](Self::samples).
    pub fn samples_of(
        &mut self,
        output: Port,
        element: ElementDesc,
        channels: u32,
        period: Ratio64,
        unit: Option<TypeRefOwned>,
    ) -> Result<()> {
        let grid = GridDefOwned {
            channels: UNib32(channels),
            period,
            scale: Magnitude::ONE,
            summaries: None,
            media: None,
            axes: Vec::new(),
        };
        self.add(output, ItemsOwned::Numbers { element, unit }, TrackKindOwned::Series(grid))
    }

    /// The tracks of `output` appear while the job runs, by [Outputs::track](crate::Outputs::track), one for each address
    /// for example. None is planned before.
    pub fn opens(&mut self, output: Port) {
        self.opened.push(output);
    }

    /// Tells the person something before the start, a sentence.
    pub fn note(&mut self, note: impl Into<String>) {
        self.notes.push(note.into());
    }

    fn add(&mut self, output: Port, items: ItemsOwned, kind: TrackKindOwned) -> Result<()> {
        let samples = matches!(kind, TrackKindOwned::Series(_));
        let port = self.info.info.outputs.get(output.index()).ok_or(Error::Output(output.0))?;
        if samples != matches!(port.gives, GivesOwned::Samples) || self.planned.iter().any(|planned| planned.output == output.0) {
            return Err(Error::failed(format!(
                "The module is faulty: it plans output {} twice or as another kind.",
                output.0
            )));
        }
        let def = definition(&self.info, output, self.clock, Vec::new(), items, kind)?;
        self.planned.push(PlannedOwned { output: output.0, def });
        Ok(())
    }

    /// The whole plan: each output of items has a track unless its tracks are opened later.
    pub(crate) fn finish(mut self) -> Result<PlanOwned> {
        if self.info.info.source.is_some() {
            if self.clocks.is_empty() {
                self.clock(
                    ClockKey::new(1),
                    "PC, steady from the start on (UTC)",
                    ClockOrigin::UnixEpoch,
                    ClockRate::new(PER_SECOND),
                    ClockResolution::new(TICK),
                );
            }
            self.clock = ClockNum::new(1);
        }
        for (n, port) in self.info.info.outputs.clone().iter().enumerate() {
            let output = Port(u16::try_from(n).map_err(|_e| Error::failed("The module is faulty: it has too many outputs."))?);
            let is_planned = self.planned.iter().any(|planned| planned.output == output.0) || self.opened.contains(&output);
            match &port.gives {
                _ if is_planned => {}
                GivesOwned::Events(ty) => self.add(output, ItemsOwned::ShrinkWrap(ty.clone()), events(port.look.as_ref()))?,
                _ => return Err(Error::failed(format!("The module is faulty: it did not plan its samples `{}`.", port.name))),
            }
        }
        self.planned.sort_by_key(|planned| planned.output);
        for (number, planned) in (1..).zip(&mut self.planned) {
            planned.def.number = TrackNum::new(number);
        }
        Ok(PlanOwned {
            tracks: self.planned,
            clocks: self.clocks,
            options: self.options,
            more: !self.opened.is_empty(),
            notes: self.notes,
        })
    }
}

/// The kind of a track of items shown by `look`. They have flags where the look says how bad an item is.
pub(crate) fn events(look: Option<&LookOwned>) -> TrackKindOwned {
    let flags = look.is_some_and(|look| !look.severities.is_empty());
    TrackKindOwned::Events(EventsDef { ends: Ends::Spans, flags })
}

/// The definition of a track of `output`. Its number is still to be given.
pub(crate) fn definition(
    info: &Info,
    output: Port,
    clock: ClockNum,
    dimensions: Vec<DimensionOwned>,
    items: ItemsOwned,
    kind: TrackKindOwned,
) -> Result<TrackDefOwned> {
    let port = info.info.outputs.get(output.index()).ok_or(Error::Output(output.0))?;
    let mut label = port.label.clone();
    for dimension in &dimensions {
        label.push(' ');
        label.push_str(&dimension.value);
    }
    Ok(TrackDefOwned {
        number: TrackNum::new(1),
        key: track_key(api_root_id(&info.info.id), &[Segment::Name(&port.name)]),
        clock,
        dimensions,
        items,
        label,
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    })
}
