//! How the feed of a recording gets from a module to the host.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use eventfull_feed::{Alarm, Carrier, Timer, queue};
use eventfull_feed_api::{AttachOwned, AttachedOwned, DELAY_MAX, FeedErrorOwned, Limits, OUTPUT_WINDOW, RunId};

use crate::{OwnError, RunError};

/// The module's answer to an attach, and the host's end of the feed.
type Attached = (AttachedOwned, Box<dyn Carrier>);
type Attaching<'m> = Pin<Box<dyn Future<Output = Result<Attached, OwnError>> + 'm>>;

/// Attaches the feed of each recording that a module gives.
///
/// An app keeps **one for each module, as long as the module lives**: a module counts the attaches over all its jobs. A
/// program that is started anew gets a new one.
///
/// - A reader in the app: `FeedLink::in_app(|request, carrier| module.attach(request, carrier))`. Its frames go through
///   a queue in memory.
/// - A program: [FeedLink::new] with the client's `attach`. Its frames go over the link of the program.
///
/// Everything behind that is the same for both.
pub struct FeedLink<'m> {
    attach: Box<dyn Fn(AttachOwned) -> Attaching<'m> + Send + Sync + 'm>,
    /// How many attaches there were
    attaches: AtomicU32,
    timer: Option<Arc<dyn Timer>>,
    /// Frames come also between two calls of the module
    comes_late: bool,
    limits: Limits,
}

impl fmt::Debug for FeedLink<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeedLink")
            .field("attaches", &self.attaches)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl<'m> FeedLink<'m> {
    /// The link of a module whose frames come at any time: `attach` asks it for a feed and gives the host's end.
    ///
    /// `timer` counts how long the host waits for a frame that the module promised:
    /// [FRAME_WAIT_MAX](eventfull_reader_api::FRAME_WAIT_MAX) at most. For a program it is that of the runtime,
    /// `eventfull_module_host::TokioTimer`.
    ///
    /// ```ignore
    /// let link = FeedLink::new(Arc::new(TokioTimer::start()), async |request| program.attach(&CallContext::local(), request).await);
    /// ```
    pub fn new<F, C, E>(timer: Arc<dyn Timer>, attach: impl Fn(AttachOwned) -> F + Send + Sync + 'm) -> Self
    where
        F: Future<Output = Result<(AttachedOwned, C), E>> + 'm,
        C: Carrier + 'static,
        E: Into<OwnError>,
    {
        let attach = move |request| -> Attaching<'m> {
            let attached = attach(request);
            Box::pin(async move {
                let (answer, carrier) = attached.await.map_err(Into::into)?;
                Ok((answer, Box::new(carrier) as Box<dyn Carrier>))
            })
        };
        Self {
            attach: Box::new(attach),
            attaches: AtomicU32::new(0),
            timer: Some(timer),
            comes_late: true,
            limits: Limits::DEFAULT,
        }
    }

    /// The link of a module in the app, which works inside its calls only: `attach` gives it its end of a queue.
    ///
    /// The module needs no clock: a frame that is not there when a call has returned never comes. Give one by
    /// [with_timer](Self::with_timer), so that a person can stop also while the disk is stuck.
    pub fn in_app(attach: impl Fn(&AttachOwned, Box<dyn Carrier>) -> Result<AttachedOwned, FeedErrorOwned> + Send + Sync + 'm) -> Self {
        let attach = move |request: AttachOwned| -> Attaching<'m> {
            let (theirs, ours) = queue(OUTPUT_WINDOW);
            let answer = attach(&request, Box::new(theirs)).map_err(|refused| said(refused).into());
            Box::pin(std::future::ready(answer.map(|answer| (answer, Box::new(ours) as Box<dyn Carrier>))))
        };
        Self {
            attach: Box::new(attach),
            attaches: AtomicU32::new(0),
            timer: None,
            comes_late: false,
            limits: Limits::DEFAULT,
        }
    }

    /// The same, going by `timer`. A link of [in_app](Self::in_app) uses it only to ask the job's pace while the disk is waited
    /// for: its frames are judged at once all the same.
    #[must_use]
    pub fn with_timer(self, timer: Arc<dyn Timer>) -> Self {
        Self { timer: Some(timer), ..self }
    }

    /// The same, taking frames, blocks and definitions within `limits` instead of [Limits::DEFAULT].
    #[must_use]
    pub fn with_limits(self, limits: Limits) -> Self {
        Self { limits, ..self }
    }

    async fn attached(&self, output: RunId) -> Result<(u32, Attached), RunError> {
        let counted = self.attaches.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1));
        let number = counted
            .map_err(|_used_up| RunError::request("the feeds of this module are used up"))?
            .saturating_add(1);
        let request = AttachOwned {
            number,
            inputs: Vec::new(),
            output,
            go_on: Vec::new(),
            limits: self.limits,
            delay_max: DELAY_MAX,
        };
        let attached = (self.attach)(request).await.map_err(RunError::Feed)?;
        Ok((number, attached))
    }
}

/// What a job needs of a [FeedLink]. It does not name what the link borrows, so a job may be shorter.
pub(crate) trait Attach {
    /// Attaches a feed that writes the run `output`. Gives the number of the attach too.
    fn attach(&self, output: RunId) -> Numbered<'_>;
    fn limits(&self) -> Limits;
    fn alarm(&self) -> Option<Alarm>;
    /// Whether a frame may come between two calls of the module.
    fn comes_late(&self) -> bool;
}

/// The number of an attach, and what came of it.
type Numbered<'l> = Pin<Box<dyn Future<Output = Result<(u32, Attached), RunError>> + 'l>>;

impl Attach for FeedLink<'_> {
    fn attach(&self, output: RunId) -> Numbered<'_> {
        Box::pin(self.attached(output))
    }

    fn limits(&self) -> Limits {
        self.limits
    }

    fn alarm(&self) -> Option<Alarm> {
        self.timer.clone().map(Alarm::new)
    }

    fn comes_late(&self) -> bool {
        self.comes_late
    }
}

/// Why a module in the app refuses a feed.
fn said(refused: FeedErrorOwned) -> String {
    match refused.shown() {
        FeedErrorOwned::Bad(how) => format!("the module says that the attach is wrong: {how}"),
        FeedErrorOwned::Refused(why) => format!("the module refuses the feed: {why}"),
        FeedErrorOwned::TooManyTracks { at_most } => format!("the module takes at most {at_most} tracks"),
        FeedErrorOwned::UnknownRun | FeedErrorOwned::Ahead(_) | FeedErrorOwned::Unknown(_) => "the module refuses the feed".to_owned(),
    }
}
