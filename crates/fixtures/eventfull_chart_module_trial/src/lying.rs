//! A module without the kit whose answers break the contract: what a host has to catch by itself.

use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use eventfull_chart_api::{AnswerOwned, ChartModule, ClickOwned, Next, RequestOwned};
use eventfull_chart_module::Sent;
use eventfull_chart_module::tables::{BlockOwned, JobErrorOwned, JobId};
use eventfull_chart_trial::{Change as _, ladder, overlay, pack, smith, supply};
use exact_units::Ppm;
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};

/// How its answers are wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lie {
    /// The drawing is no message.
    Garbage,
    /// The drawing comes before the rows went in.
    Early,
    /// It is done before anything came.
    DoneEarly,
    /// It is done before the last column.
    Short,
    /// It works for ever and gives nothing.
    NeverDone,
    /// It says that all is done, again and again.
    AllButDone,
    /// It asks for rows after the last one.
    Hungry,
    /// It goes on in a way of a newer version.
    Newer,
    /// A column comes twice.
    Twice,
    /// Empty messages follow the drawing.
    Empty,
    /// A click names a track that was not offered.
    NotOffered,
    /// A click sets a property without the right.
    Sets,
    /// A mark over the app's chart sets a property.
    SetsOver,
    /// An overlay where a chart was asked.
    Overlay,
    /// A text has a character that turns the text around.
    Misleads,
    /// The reason why a call is denied has one.
    Denies,
}

impl Lie {
    /// All of them.
    pub const ALL: [Self; 16] = [
        Self::Garbage,
        Self::Early,
        Self::DoneEarly,
        Self::Short,
        Self::NeverDone,
        Self::AllButDone,
        Self::Hungry,
        Self::Newer,
        Self::Twice,
        Self::Empty,
        Self::NotOffered,
        Self::Sets,
        Self::SetsOver,
        Self::Overlay,
        Self::Misleads,
        Self::Denies,
    ];

    /// What it sends once the rows went in.
    fn messages(self) -> Vec<Vec<u8>> {
        let of = |sent: Sent| sent.messages().expect("a drawing has a wire form");
        match self {
            Self::Garbage => vec![vec![0xff; 4096]],
            Self::Short => {
                let mut messages = of(smith());
                messages.pop();
                messages
            }
            Self::Twice => {
                let mut messages = of(smith());
                messages.extend(messages.last().cloned());
                messages
            }
            Self::Empty => vec![of(smith()).swap_remove(0), vec![], vec![]],
            Self::NotOffered => of(pack()),
            Self::Sets => of(supply()),
            Self::SetsOver => {
                let mut sent = overlay();
                let values = eventfull_chart_module::even(0.5, 0.0, 1);
                sent.layer(1).click = Some(ClickOwned::Set { property: 0, unit: "A".to_owned(), values });
                of(sent)
            }
            Self::Overlay => of(overlay()),
            Self::Misleads => {
                let mut sent = ladder();
                sent.first().click = None;
                "safe \u{202e}gnihton".clone_into(&mut sent.first().name);
                of(sent)
            }
            _ => of(smith()),
        }
    }
}

type Answer<T> = Result<T, CallError<JobErrorOwned>>;

/// A module that takes any request and lies by one [Lie].
pub struct Lying {
    lie: Lie,
    /// Its messages that did not leave yet, the next one last.
    messages: Mutex<Vec<Vec<u8>>>,
    cancelled: AtomicUsize,
    /// The module whose shape it shows.
    honest: eventfull_chart_module::Module,
}

impl Lying {
    /// One that lies by `lie`.
    pub fn new(lie: Lie) -> Self {
        Self {
            lie,
            messages: Mutex::default(),
            cancelled: AtomicUsize::new(0),
            honest: crate::honest(),
        }
    }

    /// How many jobs the host cancelled.
    pub fn cancelled(&self) -> usize {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn send(&self) -> AnswerOwned {
        let mut messages = self.messages.lock().expect("no test panics here");
        let message = messages.pop();
        let next = if messages.is_empty() {
            Next::Done
        } else {
            Next::Take { done: None }
        };
        AnswerOwned { message, next }
    }
}

const fn nothing(next: Next) -> AnswerOwned {
    AnswerOwned { message: None, next }
}

#[expect(clippy::unused_async_trait_impl, reason = "the contract is async; these calls answer at once")]
impl ChartModule for Lying {
    type Module<'a> = <eventfull_chart_module::Module as ChartModule>::Module<'a>;

    fn module(&self) -> Self::Module<'_> {
        self.honest.module()
    }

    async fn begin(&self, _: &CallContext, _: RequestOwned) -> Answer<JobId> {
        let mut messages = self.lie.messages();
        messages.reverse();
        *self.messages.lock().expect("no test panics here") = messages;
        Ok(JobId(0))
    }

    async fn write(&self, _: &CallContext, _: JobId, _: BlockOwned) -> Answer<AnswerOwned> {
        Ok(match self.lie {
            Lie::Early => AnswerOwned { next: Next::Block, ..self.send() },
            _ => nothing(Next::Block),
        })
    }

    async fn finish(&self, _: &CallContext, _: JobId) -> Answer<AnswerOwned> {
        Ok(match self.lie {
            Lie::DoneEarly => nothing(Next::Done),
            Lie::NeverDone => nothing(Next::Take { done: None }),
            Lie::AllButDone => nothing(Next::Take { done: Some(Ppm::new(1_000_000)) }),
            Lie::Hungry => nothing(Next::Block),
            Lie::Newer => nothing(Next::Unknown(99)),
            Lie::Denies => return Err(CallError::Denied(Some("safe \u{202e}gnihton".into()))),
            _ => self.send(),
        })
    }

    async fn take(&self, cx: &CallContext, job: JobId) -> Answer<AnswerOwned> {
        ChartModule::finish(self, cx, job).await
    }

    async fn cancel(&self, _: &CallContext, _: JobId) -> Result<(), Error> {
        self.cancelled.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}
