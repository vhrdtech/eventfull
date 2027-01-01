//! What an author writes.

use eventfull_module_kit::Group;

use crate::{Events, Gap, Info, Outputs, Planning, Port, Result, Samples, Signals, Tracks};

/// A pipeline: tracks in, tracks out.
///
/// The app and a program run the same value the same way. It sees its items once, in order of time, and must give the same
/// result however they are cut into batches. So it uses no time of day, no random numbers and no order of threads.
pub trait Pipeline: Sized + Send + 'static {
    /// Its settings; [NoSettings](crate::NoSettings) for none.
    type Settings: Group;

    /// Its name, what it takes and what it gives.
    fn info() -> Info;

    /// Checks the tracks and settings before anything runs, and says which tracks come out. An output of samples must be
    /// planned here. An output of items that is not gets one track.
    ///
    /// # Errors
    ///
    /// A track ([Tracks::refuse]) or a setting it cannot work with.
    fn plan(settings: &Self::Settings, tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        let _ = (settings, tracks, plan);
        Ok(())
    }

    /// Makes the work ready. The plan was made before with the same tracks and settings.
    ///
    /// # Errors
    ///
    /// As [plan](Self::plan).
    fn start(settings: Self::Settings, tracks: &Tracks) -> Result<Self>;

    /// Takes the next items of an input.
    ///
    /// # Errors
    ///
    /// Anything that ends the work. What was put out before is kept.
    fn events(&mut self, from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        let _ = (from, items, out);
        Ok(())
    }

    /// Takes the next samples of an input: one stretch without a break in time.
    ///
    /// # Errors
    ///
    /// As [events](Self::events).
    fn samples(&mut self, from: Port, samples: Samples<'_>, out: &mut Outputs) -> Result<()> {
        let _ = (from, samples, out);
        Ok(())
    }

    /// Takes what the signals of a bank do next. The parts follow each other without a break, and one comes also when nothing
    /// changed and only time went by. Where a signal is not known the part says so itself, beside [gap](Self::gap).
    ///
    /// # Errors
    ///
    /// As [events](Self::events).
    fn levels(&mut self, from: Port, signals: Signals<'_>, out: &mut Outputs) -> Result<()> {
        let _ = (from, signals, out);
        Ok(())
    }

    /// Something of an input is missing here. After it, each output of samples starts a new stretch, and every signal of an
    /// output that is a bank is unknown until it is put again.
    ///
    /// # Errors
    ///
    /// As [events](Self::events).
    fn gap(&mut self, gap: Gap, out: &mut Outputs) -> Result<()> {
        let _ = (gap, out);
        Ok(())
    }

    /// The inputs are over: puts out what is still open.
    ///
    /// # Errors
    ///
    /// As [events](Self::events).
    fn finish(self, out: &mut Outputs) -> Result<()> {
        let _ = out;
        Ok(())
    }
}

/// A pipeline at work, whatever its type. A pipeline made while the app runs, such as a script, implements it itself.
///
/// Its methods are those of [Pipeline].
pub trait Work: Send {
    /// Takes the next items of an input.
    ///
    /// # Errors
    ///
    /// Anything that ends the work.
    fn events(&mut self, from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()>;

    /// Takes the next samples of an input.
    ///
    /// # Errors
    ///
    /// Anything that ends the work.
    fn samples(&mut self, from: Port, samples: Samples<'_>, out: &mut Outputs) -> Result<()>;

    /// Takes what the signals of a bank do next.
    ///
    /// # Errors
    ///
    /// Anything that ends the work.
    fn levels(&mut self, from: Port, signals: Signals<'_>, out: &mut Outputs) -> Result<()>;

    /// Something of an input is missing here.
    ///
    /// # Errors
    ///
    /// Anything that ends the work.
    fn gap(&mut self, gap: Gap, out: &mut Outputs) -> Result<()>;

    /// The inputs are over.
    ///
    /// # Errors
    ///
    /// Anything that went wrong.
    fn finish(self: Box<Self>, out: &mut Outputs) -> Result<()>;
}

impl<P: Pipeline> Work for P {
    fn events(&mut self, from: Port, items: Events<'_>, out: &mut Outputs) -> Result<()> {
        Pipeline::events(self, from, items, out)
    }

    fn samples(&mut self, from: Port, samples: Samples<'_>, out: &mut Outputs) -> Result<()> {
        Pipeline::samples(self, from, samples, out)
    }

    fn levels(&mut self, from: Port, signals: Signals<'_>, out: &mut Outputs) -> Result<()> {
        Pipeline::levels(self, from, signals, out)
    }

    fn gap(&mut self, gap: Gap, out: &mut Outputs) -> Result<()> {
        Pipeline::gap(self, gap, out)
    }

    fn finish(self: Box<Self>, out: &mut Outputs) -> Result<()> {
        Pipeline::finish(*self, out)
    }
}
