//! Recorded blocks sent to a program.

use core::future::poll_fn;
use core::pin::{Pin, pin};
use core::task::Poll;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use eventfull_export_api::{ExportErrorOwned, ExportModule, ExportModuleDyn, feed_run};
use eventfull_export_host::{BlockModule, Blocks, ExportError, Feeding, Recording};
use eventfull_feed::{Begin, SendError, Sender};
use eventfull_feed_api::{AttachOwned, DELAY_MAX, Limits};
use eventfull_module_host::feed::{AttachError, HostCarrier, Links, attach};
use tokio::time::sleep;
use wire_weaver::CallContext;
use wire_weaver::call::Error;

use super::ExportProgram;

/// How long a block of a run being written may wait for more samples.
const DELAY: Duration = Duration::from_millis(20);

impl BlockModule for ExportProgram {
    fn calls(&self) -> &dyn ExportModuleDyn {
        self
    }

    fn now(&self) -> Option<Duration> {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        Some(START.elapsed())
    }

    fn feed<'a>(&'a self, cx: &'a CallContext, feeding: Feeding<'a>) -> Pin<Box<dyn Future<Output = Result<(), ExportError>> + 'a>> {
        Box::pin(self.0.run(self.send(cx, feeding)))
    }
}

impl ExportProgram {
    /// Sends one input. The next one waits for its end: feeds over one program never overlap.
    async fn send(&self, cx: &CallContext, feeding: Feeding<'_>) -> Result<(), ExportError> {
        let mut turn = self.0.feed_turn().await;
        let output = feed_run(feeding.job, feeding.input);
        let Recording { input, source } = feeding.blocks()?;
        *turn = turn.wrapping_add(1);
        let request = AttachOwned {
            number: *turn,
            inputs: vec![input],
            output,
            go_on: Vec::new(),
            // nothing comes back
            limits: Limits { tracks: exact_units::Count::new(0), ..Limits::DEFAULT },
            delay_max: DELAY_MAX,
        };
        // spirit-level: allow(T0001) one feed at a time: an input waits until the one before is taken
        let opening = self.0.opening_streams().await;
        // the call's limit takes the error of a call: the attach's own stands beside it
        let attached = self.0.call("attach", async {
            let attached = async {
                let level = ExportModule::feed(self.0.client());
                let links = Links {
                    input: level.input().await.map_err(|e| unopened(&e))?,
                    output: level.output(),
                    output_taken: level.output_taken().await.map_err(|e| unopened(&e))?,
                    input_taken: level.input_taken(),
                };
                attach(&level, cx, request, links).await.map_err(refused)
            };
            Ok::<_, Error>(attached.await)
        });
        // spirit-level: allow(T0001) calls that wait stay off the module until the streams are open
        let (answer, carrier) = Box::pin(attached).await.map_err(ExportError::Call)??;
        drop(opening);
        let mut sender = Sender::new(source);
        // an input is sent whole and once: a link that breaks ends the export
        let begin = Begin {
            go_on: Vec::new(),
            limits: answer.limits,
            delay_max: DELAY,
            wanted: eventfull_feed::wanted(&[input], &answer).map_err(|e| ExportError::Answer(told(&e)))?,
        };
        sender.begin(&begin).map_err(unsent)?;
        send_all(sender, carrier).await
    }
}

/// Sends all of `sender`'s source over `carrier`, until the module has taken it.
async fn send_all(mut sender: Sender<Blocks>, mut carrier: HostCarrier) -> Result<(), ExportError> {
    let start = Instant::now();
    loop {
        let wake_at = {
            let sent = poll_fn(|cx| match sender.poll_send(cx, start.elapsed(), &mut carrier) {
                Poll::Ready(sent) => Poll::Ready(Some(sent)),
                Poll::Pending if sender.wake_at().is_some() => Poll::Ready(None),
                Poll::Pending => Poll::Pending,
            });
            match sent.await {
                Some(sent) => return sent.map_err(unsent),
                None => sender.wake_at(),
            }
        };
        // a block of a live run waits for more samples, until then or until something wakes the sender
        let wait = wake_at.map_or(Duration::ZERO, |at| at.saturating_sub(start.elapsed()));
        let mut timer = pin!(sleep(wait));
        let sent = poll_fn(|cx| match sender.poll_send(cx, start.elapsed(), &mut carrier) {
            Poll::Ready(sent) => Poll::Ready(Some(sent)),
            Poll::Pending => timer.as_mut().poll(cx).map(|()| None),
        });
        if let Some(sent) = sent.await {
            return sent.map_err(unsent);
        }
    }
}

/// Why the module did not take an input.
fn refused(error: AttachError) -> ExportError {
    match error {
        AttachError::Refused(why) => ExportError::Module(ExportErrorOwned::Failed { reason: AttachError::Refused(why).to_string() }),
        AttachError::Answer(_) | AttachError::Link(_) => ExportError::Answer(told(&error)),
        AttachError::Call(_) | AttachError::Open(_) => ExportError::Call(Error::unavailable(told(&error))),
    }
}

/// Why an input was not sent.
fn unsent(error: SendError<eventfull_export_host::SourceError>) -> ExportError {
    match error {
        SendError::Source(e) => ExportError::Source(e),
        SendError::Broken(e) => ExportError::Call(Error::unavailable(told(&e))),
        e => ExportError::Call(Error::unavailable(e.to_string())),
    }
}

/// A stream of the feed was not made.
fn unopened(error: &wire_weaver_client::Error) -> ExportError {
    ExportError::Call(Error::unavailable(told(error)))
}

/// `error` with what caused it.
fn told(error: &dyn core::error::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(e) = cause {
        text = format!("{text}: {e}");
        cause = e.source();
    }
    text
}
