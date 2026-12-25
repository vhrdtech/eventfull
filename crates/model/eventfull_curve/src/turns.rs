//! Long steps in short turns, so that a caller can show how far one is and stop it.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;
use core::future::Future;
use core::pin::{Pin, pin};
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::{Context, Poll, Waker};

use crate::CurveError;

/// The operations on single numbers in a turn, roughly: some 10 ms on a PC.
pub(crate) const TURN_WORK: usize = 1 << 24;

/// All of the work, as the gauge counts it.
const WHOLE: f64 = 1e9;

/// A step that runs in short turns: [fit_bands_in_turns](crate::fit_bands_in_turns) and its like start one.
///
/// It holds a copy of the curve and the settings. Dropping it stops the step. Its result has the same bits as that of
/// the step in one go. A turn ends after a fixed amount of work, not after a time, so a step takes the same turns
/// everywhere: some 10 ms each on a PC, and up to a few hundred for the longest curves.
///
/// ```
/// use eventfull_curve::{Band, Curve, FitSettings, Noise, Turn, fit_bands, fit_bands_in_turns};
///
/// let x: Vec<f64> = (0..100).map(f64::from).collect();
/// let y: Vec<f64> = x.iter().map(|x| 10.0 / (1.0 + 4.0 * ((x - 40.0) / 12.0).powi(2))).collect();
/// let (curve, settings) = (Curve::new(&x, &y)?, FitSettings::new(vec![Band::lorentz(8.0, 42.0, 9.0)])?);
/// let mut run = fit_bands_in_turns(&curve, &settings, Noise::Same(0.1));
/// let fit = loop {
///     match run.turn()? {
///         Turn::More(rest) => run = rest, // show `run.done()`, or drop it to stop
///         Turn::Done(fit) => break fit,
///     }
/// };
/// assert_eq!(fit, fit_bands(&curve, &settings, Noise::Same(0.1))?);
/// # Ok::<(), eventfull_curve::CurveError>(())
/// ```
#[must_use = "a step does nothing until its turns are taken"]
pub struct Run<T> {
    work: Pin<Box<dyn Future<Output = Result<T, CurveError>> + Send>>,
    gauge: Arc<AtomicU32>,
}

/// What a turn of a [Run] led to.
#[derive(Debug)]
pub enum Turn<T> {
    /// There is more to do.
    More(Run<T>),
    /// The step is done.
    Done(T),
}

impl<T> Run<T> {
    /// The step that `work` starts, given the pacer it reports to.
    pub(crate) fn new<F>(work: impl FnOnce(Pacer) -> F) -> Self
    where
        F: Future<Output = Result<T, CurveError>> + Send + 'static,
    {
        let gauge = Arc::new(AtomicU32::new(0));
        let pacer = Pacer { gauge: Some(Arc::clone(&gauge)), spent: 0, stage: [0.0, 1.0] };
        Self { work: Box::pin(work(pacer)), gauge }
    }

    /// Goes on for a turn.
    ///
    /// # Errors
    ///
    /// What the step in one go refuses, mostly in the first turn.
    pub fn turn(mut self) -> Result<Turn<T>, CurveError> {
        match self.work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(answer) => answer.map(Turn::Done),
            Poll::Pending => Ok(Turn::More(self)),
        }
    }

    /// The share of the work that is done, 0 to 1, never falling.
    ///
    /// It is held against the most rounds the step may take. A step that needs fewer ends before it reaches 1: a fit
    /// that converges in 10 of 200 rounds ends at 0.05.
    pub fn done(&self) -> f64 {
        f64::from(self.gauge.load(Ordering::Relaxed)) / WHOLE
    }
}

impl<T> fmt::Debug for Run<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Run").field("done", &self.done()).finish_non_exhaustive()
    }
}

/// The step that `work` starts, in one go.
pub(crate) fn in_one_go<T, F: Future<Output = T>>(work: impl FnOnce(Pacer) -> F) -> T {
    let pacer = Pacer { gauge: None, spent: 0, stage: [0.0, 1.0] };
    match pin!(work(pacer)).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(answer) => answer,
        Poll::Pending => unreachable!("only a pacer with a gauge ends a turn"),
    }
}

/// Where a step reports its work, and where its turns end.
pub(crate) struct Pacer {
    /// How far the step is; None where it runs in one go.
    gauge: Option<Arc<AtomicU32>>,
    /// The work of this turn.
    spent: usize,
    /// The shares of the whole at which the present stage starts and ends.
    stage: [f64; 2],
}

impl Pacer {
    /// The step enters the stage between these shares of the whole.
    pub fn enter(&mut self, from: f64, to: f64) {
        self.stage = [from, to];
        self.reach(0.0);
    }

    /// The step has done this share of its stage.
    pub fn reach(&self, share: f64) {
        if let Some(gauge) = &self.gauge {
            let [from, to] = self.stage;
            gauge.store(((from + (to - from) * share) * WHOLE) as u32, Ordering::Relaxed);
        }
    }

    /// The step did about `work` operations; ends the turn once it has done enough.
    pub async fn spend(&mut self, work: usize) {
        self.spent = self.spent.saturating_add(work);
        if self.gauge.is_some() && self.spent >= TURN_WORK {
            self.spent = 0;
            EndTurn(false).await;
        }
    }
}

/// Pending once; holds whether it was.
struct EndTurn(bool);

impl Future for EndTurn {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if core::mem::replace(&mut self.0, true) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}
