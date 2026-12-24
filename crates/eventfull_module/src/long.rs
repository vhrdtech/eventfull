//! Long work on a thread of its own, and its reports.

use std::panic::resume_unwind;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use eventfull_module_api::{REPORT_MAX, ReportOwned};
use futures_lite::{future, stream};
use tokio::sync::{Mutex, Notify, OwnedMutexGuard, watch};
use wire_weaver::call::ItemStream;

/// The least time between two reports on the link: 20 a second. An app shows a few a second, so more of them would only take the
/// link's time.
const REPORT_GAP: Duration = Duration::from_millis(50);
/// How long the answer of a long call waits after its work is done. The server sends what its streams have before it looks at the
/// call again, so the last report goes out before the answer.
const LAST_REPORT_WAIT: Duration = Duration::from_millis(1);

tokio::task_local! {
    /// Told when long work panics. [run](crate::run) sets it for its server, so it hears of a panic also when the call is gone.
    static PANICKED: Arc<Notify>;
}

/// Runs `server` until it ends, or until the work of a long call panicked: then `panicked` is the result.
pub(crate) async fn until_a_panic<T>(server: impl Future<Output = T>, panicked: T) -> T {
    let told = Arc::new(Notify::new());
    let panic = async {
        told.notified().await;
        panicked
    };
    future::or(panic, PANICKED.scope(Arc::clone(&told), server)).await
}

/// The handle long work has: it reports with it and asks whether it should stop.
///
/// [Described::long](crate::Described::long) gives it to the work.
#[derive(Debug, Clone)]
pub struct LongWork {
    /// The call is answered or dropped.
    over: Arc<AtomicBool>,
    latest: watch::Sender<Option<Kept>>,
}

impl LongWork {
    /// Whether nobody waits for the result any more: the person cancelled, or the app gave up.
    ///
    /// Nothing stops the work from outside, so ask this in every round of a loop, and return when it says so. The result is
    /// dropped then. The next long call waits until this work has returned.
    pub fn is_cancelled(&self) -> bool {
        self.over.load(Ordering::Acquire)
    }

    /// Tells the app what the work does now, and that it goes on.
    ///
    /// Report as often as is easy, such as once in each round of a loop: the kit sends the newest one, 20 a second at most. A
    /// report replaces the one before it. A cancelled call reports nothing.
    ///
    /// Only call it where the work got on. A timer that reports would make stuck work look alive, and the app would never end it.
    pub fn report(&self, report: ReportOwned) {
        if !self.is_cancelled() {
            keep(&self.latest, report, Some(&self.over));
        }
    }
}

/// The last report, and the call it belongs to.
#[derive(Debug, Clone)]
struct Kept {
    report: ReportOwned,
    /// Whether the long call that made it is over. `None`: no long call made it.
    over: Option<Arc<AtomicBool>>,
}

/// Keeps `report` as the last one, with its text cut at [REPORT_MAX].
fn keep(latest: &watch::Sender<Option<Kept>>, mut report: ReportOwned, over: Option<&Arc<AtomicBool>>) {
    report.text.truncate(report.text.floor_char_boundary(REPORT_MAX));
    latest.send_replace(Some(Kept { report, over: over.cloned() }));
}

/// The long calls of one module, one at a time, and the reports of all calls.
#[derive(Debug)]
pub(crate) struct LongCalls {
    /// Held by the thread that works.
    one: Arc<Mutex<()>>,
    /// The newest report alone: however many come, no more memory is used.
    latest: watch::Sender<Option<Kept>>,
    /// Changes when the work of a call is done, so its last report does not wait for [REPORT_GAP]. A listener that looks later
    /// sees the change too.
    done: watch::Sender<()>,
    /// Whether a thread works, for a cancelled call too.
    busy: watch::Sender<bool>,
}

impl LongCalls {
    pub(crate) fn new() -> Self {
        Self {
            one: Arc::default(),
            latest: watch::Sender::new(None),
            done: watch::Sender::new(()),
            busy: watch::Sender::new(false),
        }
    }

    /// Keeps a report that no long call made.
    pub(crate) fn report(&self, report: ReportOwned) {
        keep(&self.latest, report, None);
    }

    /// Runs `work` on a thread of its own, once no other long work runs.
    pub(crate) async fn run<T: Send + 'static>(&self, work: impl FnOnce(&LongWork) -> T + Send + 'static) -> T {
        let one = Arc::clone(&self.one).lock_owned().await;
        self.busy.send_replace(true);
        let thread = Thread { busy: self.busy.clone(), _one: one };
        let handle = LongWork { over: Arc::default(), latest: self.latest.clone() };
        // dropped with this future, wherever it waits
        let _over = Over(Arc::clone(&handle.over));
        let panicked = PANICKED.try_with(Arc::clone).ok();
        let working = tokio::task::spawn_blocking(move || {
            // the next call starts when this thread is done, not when this call is dropped
            let _thread = thread;
            let _told = TellPanic(panicked);
            work(&handle)
        });
        let result = match working.await {
            Ok(result) => result,
            Err(error) => match error.try_into_panic() {
                Ok(panic) => resume_unwind(panic),
                // the runtime ends before the work began: this call is dropped with it
                Err(_) => future::pending().await,
            },
        };
        self.done.send_replace(());
        tokio::time::sleep(LAST_REPORT_WAIT).await;
        result
    }

    /// Waits until no thread works: the work of a cancelled call has returned too. At once when none does.
    pub(crate) async fn settled(&self) {
        let mut busy = self.busy.subscribe();
        busy.wait_for(|busy| !*busy).await.expect("self has a sender");
    }

    /// The reports from now on: the first at once, then the newest each [REPORT_GAP].
    pub(crate) fn reports(&self) -> ItemStream<ReportOwned> {
        let reports = Reports {
            latest: self.latest.subscribe(),
            done: self.done.subscribe(),
            sent: false,
        };
        Box::pin(stream::unfold(reports, |mut reports| async move {
            let report = reports.next().await?;
            Some((Ok(report), reports))
        }))
    }
}

/// One listener to the reports.
struct Reports {
    latest: watch::Receiver<Option<Kept>>,
    done: watch::Receiver<()>,
    /// A report was given, so the next one waits.
    sent: bool,
}

impl Reports {
    /// The next report to send. `None`: the module is gone.
    async fn next(&mut self) -> Option<ReportOwned> {
        if std::mem::take(&mut self.sent) {
            let done = async {
                if self.done.changed().await.is_err() {
                    // no call comes any more, the gap ends the wait
                    future::pending::<()>().await;
                }
            };
            future::or(tokio::time::sleep(REPORT_GAP), done).await;
        }
        let report = newest(&mut self.latest).await?;
        self.sent = true;
        Some(report)
    }
}

/// The next report whose call is not over: that one would show at the next call. `None`: the module is gone.
async fn newest(latest: &mut watch::Receiver<Option<Kept>>) -> Option<ReportOwned> {
    loop {
        latest.changed().await.ok()?;
        let kept = latest.borrow_and_update().clone();
        if let Some(Kept { report, over }) = kept
            && !over.is_some_and(|over| over.load(Ordering::Acquire))
        {
            return Some(report);
        }
    }
}

/// The one thread that works. Dropped when the work has returned: first it says so, then the next call gets it.
struct Thread {
    busy: watch::Sender<bool>,
    _one: OwnedMutexGuard<()>,
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.busy.send_replace(false);
    }
}

/// Marks a call as over when it is answered or dropped.
struct Over(Arc<AtomicBool>);

impl Drop for Over {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Tells the server when the thread that holds it panics.
struct TellPanic(Option<Arc<Notify>>);

impl Drop for TellPanic {
    fn drop(&mut self) {
        if thread::panicking()
            && let Some(server) = &self.0
        {
            server.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::pin::{Pin, pin};
    use std::sync::mpsc;
    use std::time::Instant;

    use futures_lite::StreamExt;

    use super::*;

    /// Longer than any wait of these tests takes on a busy PC: a hang fails.
    const HANG_MAX: Duration = Duration::from_secs(60);

    /// Runs `test` as a module's calls run.
    fn run(test: impl Future<Output = ()>) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build();
        runtime.expect("a runtime").block_on(async {
            tokio::time::timeout(HANG_MAX, test).await.expect("no hang");
        });
    }

    fn report(text: &str) -> ReportOwned {
        ReportOwned { text: text.to_owned(), done: None }
    }

    /// The text of the next report.
    async fn next(reports: &mut ItemStream<ReportOwned>) -> String {
        reports.next().await.expect("the module is there").expect("a report").text
    }

    /// Whether `future` waits when it is polled once.
    async fn waits<T>(future: Pin<&mut impl Future<Output = T>>) -> bool {
        future::poll_once(future).await.is_none()
    }

    #[test]
    fn work_gives_its_result_from_another_thread() {
        run(async {
            let here = thread::current().id();
            let there = LongCalls::new().run(move |_| thread::current().id()).await;
            assert_ne!(there, here);
        });
    }

    #[test]
    fn a_dropped_call_is_cancelled_and_the_next_waits_for_its_work() {
        run(async {
            let calls = LongCalls::new();
            let (started, starts) = tokio::sync::oneshot::channel();
            let (go_on, goes_on) = mpsc::channel::<()>();
            let (saw, seen) = tokio::sync::oneshot::channel();
            {
                let call = pin!(calls.run(move |work| {
                    started.send(work.is_cancelled()).expect("the test listens");
                    goes_on.recv().expect("the test says when");
                    saw.send(work.is_cancelled()).expect("the test listens");
                }));
                future::or(call, async {
                    assert!(!starts.await.expect("the work runs"), "cancelled from the start");
                })
                .await;
            }
            let mut next = pin!(calls.run(|_| 7));
            assert!(waits(next.as_mut()).await, "two long calls work at once");
            go_on.send(()).expect("the work waits");
            assert_eq!(next.await, 7);
            assert!(seen.await.expect("the work went on"), "it was not cancelled");
        });
    }

    #[test]
    fn the_module_is_settled_once_the_work_of_a_cancelled_call_returned() {
        run(async {
            let calls = LongCalls::new();
            calls.settled().await;
            let (started, starts) = tokio::sync::oneshot::channel();
            let (go_on, goes_on) = mpsc::channel::<()>();
            {
                let call = pin!(calls.run(move |_| {
                    started.send(()).expect("the test listens");
                    goes_on.recv().expect("the test says when");
                }));
                future::or(call, async { starts.await.expect("the work runs") }).await;
            }
            let mut settled = pin!(calls.settled());
            assert!(waits(settled.as_mut()).await, "the work still holds the thread");
            go_on.send(()).expect("the work waits");
            settled.await;
        });
    }

    #[test]
    fn a_dropped_call_reports_no_more_and_its_last_report_is_gone() {
        run(async {
            let calls = LongCalls::new();
            let mut reports = calls.reports();
            let (reported, reports_made) = tokio::sync::oneshot::channel();
            let (go_on, goes_on) = mpsc::channel::<()>();
            {
                let call = pin!(calls.run(move |work| {
                    work.report(report("before"));
                    reported.send(()).expect("the test listens");
                    goes_on.recv().expect("the test says when");
                    work.report(report("after"));
                }));
                future::or(call, async { reports_made.await.expect("the work runs") }).await;
            }
            go_on.send(()).expect("the work waits");
            // starts only after the first work returned
            let call = calls.run(|work| work.report(report("the next call")));
            let ((), text) = future::zip(call, next(&mut reports)).await;
            assert_eq!(text, "the next call");
        });
    }

    #[test]
    fn the_last_report_comes_before_the_answer() {
        run(async {
            let calls = LongCalls::new();
            let mut reports = calls.reports();
            let mut call = pin!(calls.run(|work| {
                for step in 1..=1000 {
                    work.report(report(&step.to_string()));
                }
            }));
            let mut last = String::new();
            let mut count = 0;
            loop {
                // the call first, as the server does it
                let answered = async {
                    call.as_mut().await;
                    None
                };
                match future::or(answered, async { Some(next(&mut reports).await) }).await {
                    Some(text) => (last, count) = (text, count + 1),
                    None => break,
                }
            }
            assert_eq!(last, "1000");
            assert!(count < 1000, "each report was sent");
        });
    }

    #[test]
    fn reports_wait_for_the_gap_and_the_newest_goes() {
        run(async {
            let calls = LongCalls::new();
            let mut reports = calls.reports();
            let start = Instant::now();
            calls.report(report("1"));
            assert_eq!(next(&mut reports).await, "1");
            for n in 2..=1000 {
                calls.report(report(&n.to_string()));
            }
            assert_eq!(next(&mut reports).await, "1000");
            assert!(start.elapsed() >= REPORT_GAP, "{:?}", start.elapsed());
        });
    }

    #[test]
    fn each_listener_gets_the_reports_made_after_it_came() {
        run(async {
            let calls = LongCalls::new();
            calls.report(report("nobody listens"));
            let (mut first, mut second) = (calls.reports(), calls.reports());
            assert!(waits(pin!(first.next())).await, "an old report");
            calls.report(report("both"));
            assert_eq!(next(&mut first).await, "both");
            assert_eq!(next(&mut second).await, "both");
            drop(calls);
            assert!(first.next().await.is_none(), "the module is gone");
        });
    }

    #[test]
    fn a_long_text_is_cut_between_two_characters() {
        run(async {
            let calls = LongCalls::new();
            let mut reports = calls.reports();
            // the limit is in the middle of a character of two bytes
            calls.report(report(&format!("a{}", "é".repeat(REPORT_MAX))));
            let text = next(&mut reports).await;
            assert_eq!(text.len(), REPORT_MAX - 1);
            assert!(text.ends_with('é'), "{text}");
        });
    }

    #[test]
    fn a_panic_is_told_also_when_its_call_is_gone() {
        run(async {
            let server = async {
                let calls = LongCalls::new();
                let (started, starts) = tokio::sync::oneshot::channel();
                let (go_on, goes_on) = mpsc::channel::<()>();
                {
                    let call = pin!(calls.run(move |_| {
                        started.send(()).expect("the test listens");
                        goes_on.recv().expect("the test says when");
                        panic!("asked to panic");
                    }));
                    future::or(call, async { starts.await.expect("the work runs") }).await;
                }
                go_on.send(()).expect("the work waits");
                future::pending::<&str>().await
            };
            assert_eq!(until_a_panic(server, "panicked").await, "panicked");
        });
    }
}
