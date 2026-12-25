//! A grid as an array of two axes, with the places of both beside it.

use std::io::Write as _;

use eventfull_export_module::api::{
    AxisOwned, BlockOwned, ChannelOwned, Clock, DataOwned, FactOwned, GridStepsOwned, LossOwned, Place, Ratio, RequestOwned, ScalarOwned,
    ShapeOwned, Stored, sentence,
};
use eventfull_export_module::settings::{OriginSettings, read};
use eventfull_export_module::{End, OutFile, Result, Writer, bad_block, failed, unfit};
use zip::ZipWriter;

use crate::{Element, Head, channel_lines, element, encode, entry, fraction, header, line, put, scales, start};

/// The most steps of time a grid has: their times are held until its end.
pub const STEPS_MAX: u64 = 1 << 24;

/// What the archive of a grid holds but for its values.
pub(crate) struct Plan {
    head: Head,
    cell: ChannelOwned,
    stored: Stored,
    axis: AxisOwned,
    steps: u64,
}

impl Plan {
    pub(crate) fn of(request: RequestOwned) -> Result<Self> {
        let origin: OriginSettings = read(&request)?;
        let Some(track) = request.tracks.into_iter().next() else {
            return Err(unfit(Place::Export, "There is no grid to write."));
        };
        let ShapeOwned::Grid { cell, stored, axis, steps } = track.shape else {
            return Err(unfit(Place::Track(0), "The track is no grid."));
        };
        let Some(steps) = steps else {
            let reason = "NumPy states the number of steps before the data, and this track has none yet. Export a finished span.";
            return Err(unfit(Place::Track(0), reason));
        };
        if steps > STEPS_MAX {
            let reason = format!("The track has {steps} steps of time, more than {STEPS_MAX}. Export a shorter span.");
            return Err(unfit(Place::Track(0), reason));
        }
        // at most 2^24 steps of 2^32 values of 8 bytes
        element(stored)?;
        let head = Head {
            title: request.title,
            program: request.program,
            name: track.name,
            source: track.source,
            clock: track.clock,
            export_facts: request.facts,
            facts: track.facts,
            with_facts: origin.facts,
        };
        Ok(Self { head, cell, stored, axis, steps })
    }

    fn shape(&self) -> [u64; 2] {
        [self.steps, self.axis.places.into()]
    }

    /// What `values.npy` will be, and what its axes are.
    pub(crate) fn about(&self) -> Result<Vec<FactOwned>> {
        let mut about = crate::about_array("values.npy", (element(self.stored)?, self.shape()));
        about.push(crate::said("Axis 0", ScalarOwned::Text("time, its ticks in time.npy".to_owned()), ""));
        about.push(crate::said(
            "Axis 1",
            ScalarOwned::Text(sentence(&format!("{}, its places in axis.npy", self.axis_name()))),
            "",
        ));
        Ok(about)
    }

    /// The axis and its unit.
    fn axis_name(&self) -> String {
        if self.axis.unit.is_empty() {
            self.axis.name.clone()
        } else {
            format!("{} in {}", self.axis.name, self.axis.unit)
        }
    }

    /// The text of `facts.npy`.
    fn facts_text(&self) -> Result<String> {
        let mut text = self.head.first_lines();
        let Element { about, .. } = element(self.stored)?;
        line(&mut text, "Stored as", about, "");
        let Clock { ticks_per_second, .. } = self.head.clock;
        line(&mut text, "Clock", &fraction(ticks_per_second), "ticks per second");
        line(&mut text, "Axis 0", "time, the tick each step starts at in time.npy", "");
        line(&mut text, "Axis 1", &format!("{}, in axis.npy", self.axis_name()), "");
        if !self.axis.description.is_empty() {
            line(&mut text, "Axis 1 about", &self.axis.description, "");
        }
        channel_lines(&mut text, "Value", &self.cell);
        self.head.fact_lines(&mut text);
        Ok(text)
    }

    /// Begins the archive in `zip`.
    pub(crate) fn begin(self, mut zip: ZipWriter<OutFile>) -> Result<Box<dyn Writer>> {
        start(&mut zip, "values.npy", true)?;
        put(&mut zip, &header(&format!("'{}'", element(self.stored)?.descr), &self.shape())?)?;
        Ok(Box::new(Open { zip: Some(zip), plan: self, ticks: Vec::new(), bytes: Vec::new() }))
    }
}

/// An archive of a grid being written.
struct Open {
    /// None once it is finished.
    zip: Option<ZipWriter<OutFile>>,
    plan: Plan,
    /// The time of each step so far, little endian.
    ticks: Vec<u8>,
    /// The values of a block, kept for their room.
    bytes: Vec<u8>,
}

impl Open {
    /// Writes the arrays that stand beside the values.
    fn beside(&self, zip: &mut ZipWriter<OutFile>) -> Result<()> {
        entry(zip, "time.npy", "'<i8'", &[self.plan.steps], &self.ticks)?;
        let Ratio { num, den } = self.plan.head.clock.ticks_per_second;
        entry(zip, "clock.npy", "'<u8'", &[2], &[num.to_le_bytes(), den.to_le_bytes()].concat())?;
        let AxisOwned { places, first, step, den, .. } = self.plan.axis;
        start(zip, "axis.npy", false)?;
        put(zip, &header("'<f8'", &[places.into()])?)?;
        #[expect(
            clippy::cast_precision_loss,
            reason = "NumPy has no fraction: the nearest double of the exact place"
        )]
        let place = |n: u32| (i128::from(first) + i128::from(n) * i128::from(step)) as f64 / den as f64;
        for from in (0..places).step_by(PLACES_AT_ONCE) {
            let to = places.min(from.saturating_add(PLACES_AT_ONCE as u32));
            let bytes: Vec<u8> = (from..to).flat_map(|n| place(n).to_le_bytes()).collect();
            zip.write_all(&bytes).map_err(failed)?;
        }
        scales(zip, core::slice::from_ref(&self.plan.cell))?;
        crate::facts(zip, &self.plan.facts_text()?)
    }
}

/// The places of the axis written at once.
const PLACES_AT_ONCE: usize = 4096;

impl Writer for Open {
    fn block(&mut self, block: BlockOwned) -> Result<()> {
        let DataOwned::Grid(GridStepsOwned { ticks, values }) = block.data else {
            return Err(bad_block("The block holds no steps of a grid."));
        };
        self.ticks.extend(ticks.iter().flat_map(|tick| tick.to_le_bytes()));
        self.bytes.clear();
        encode(self.plan.stored, &values, &mut self.bytes)?;
        let zip = self.zip.as_mut().ok_or_else(|| failed("The archive is finished."))?;
        put(zip, &self.bytes)
    }

    fn end(&mut self) -> Result<End> {
        let mut zip = self.zip.take().ok_or_else(|| failed("The archive is finished."))?;
        self.beside(&mut zip)?;
        zip.finish().map_err(failed)?;
        Ok(End::Done { losses: Vec::<LossOwned>::new() })
    }
}
