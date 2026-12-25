//! Long work on a thread of its own, and its reports.

use std::panic::resume_unwind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::thread;
use std::time::Duration;

use eventfull_module_api::{REPORT_MAX, ReportOwned};
use futures_lite::{future, stream};
use tokio::sync::{Mutex, Notify, watch};
use wire_weaver::call::ItemStream;

/// The least time between two reports on the link: 20 a second. An app shows a few a second, so more of them would only take the
/// link's time.
const REPORT_GAP: Duration = Duration::from_millis(50);
/// How long the answer of a long call waits at most until every listener took the last report. A listener that takes none, such as
/// one whose app reads no more, does not hold the answer longer. The server sends what its streams gave before it looks at the call
/// again, so the last report goes out before the answer.
const LAST_REPORT_WAIT_MAX: Duration = Duration::from_secs(1);

/// Told when long work panics, by each [LongCalls] of the program. [run](crate::run) waits for it. One for the program,
/// as the panic ends the program: it is heard also when the call is gone, or was made in a task the author spawned.
pub(crate) static PANICKED: Notify = Notify::const_new();

/// Runs `server` until it ends, or until `told` hears of the panic of long work: then `panicked` is the result.
pub(crate) async fn until_a_panic<T>(told: &Notify, server: impl Future<Output = T>, panicked: T) -> T {
    let panic = async {
        told.notified().await;
        panicked
    };
    future::or(panic, server).await
}

/// The handle long work has: it reports with it and asks whether it should stop.
///
/// [Described::long](crate::Described::long) gives it to the work.
#[derive(Debug, Clone)]
pub struct LongWork {
    /// The call is answered or dropped.
    over: Arc<AtomicBool>,
    latest: watch::Sender<Latest>,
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

/// The newest report, and how many there were.
#[derive(Debug, Clone, Default)]
struct Latest {
    count: u64,
    kept: Option<Kept>,
}

/// Keeps `report` as the last one, with its text cut at [REPORT_MAX].
fn keep(latest: &watch::Sender<Latest>, mut report: ReportOwned, over: Option<&Arc<AtomicBool>>) {
    report.text.truncate(report.text.floor_char_boundary(REPORT_MAX));
    latest.send_modify(|latest| {
        latest.count += 1;
        latest.kept = Some(Kept { report, over: over.cloned() });
    });
}

/// The long calls of one module, one at a time, and the reports of all calls.
#[derive(Debug)]
pub(crate) struct LongCalls {
    /// Held by the thread that works.
    one: Arc<Mutex<()>>,
    /// The newest report alone: however many come, no more memory is used.
    latest: watch::Sender<Latest>,
    /// How many reports each listener has seen. One that is gone has no sender any more.
    listeners: StdMutex<Vec<watch::Receiver<u64>>>,
    /// Changes when the work of a call is done, so its last report does not wait for [REPORT_GAP]. A listener that looks later
    /// sees the change too.
    done: watch::Sender<()>,
    /// Told when work panics: [PANICKED].
    panicked: &'static Notify,
}

impl LongCalls {
    pub(crate) fn new() -> Self {
        Self {
            one: Arc::default(),
            latest: watch::Sender::default(),
            listeners: StdMutex::default(),
            done: watch::Sender::new(()),
            panicked: &PANICKED,
        }
    }

    /// Keeps a report that no long call made.
    pub(crate) fn report(&self, report: ReportOwned) {
        keep(&self.latest, report, None);
    }

    /// Runs `work` on a thread of its own, once no other long work runs.
    pub(crate) async fn run<T: Send + 'static>(&self, work: impl FnOnce(&LongWork) -> T + Send + 'static) -> T {
        let one = Arc::clone(&self.one).lock_owned().await;
        let handle = LongWork { over: Arc::default(), latest: self.latest.clone() };
        // dropped with this future, wherever it waits
        let _over = Over(Arc::clone(&handle.over));
        let panicked = self.panicked;
        let working = tokio::task::spawn_blocking(move || {
            // the next call starts when this thread is done, not when this call is dropped
            let _one = one;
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
        // a listener that is too slow costs a report, never the answer
        drop(tokio::time::timeout(LAST_REPORT_WAIT_MAX, self.all_heard()).await);
        result
    }

    /// Waits until every listener has seen the newest report there is now.
    async fn all_heard(&self) {
        let count = self.latest.borrow().count;
        let listeners = self.listeners.lock().unwrap_or_else(PoisonError::into_inner).clone();
        for mut seen in listeners {
            // an error: the listener is gone and waits for nothing
            drop(seen.wait_for(|seen| *seen >= count).await);
        }
    }

    /// Waits until no long work runs, a cancelled one neither.
    pub(crate) async fn settled(&self) {
        drop(self.one.lock().await);
    }

    /// The reports from now on: the first at once, then the newest each [REPORT_GAP].
    pub(crate) fn reports(&self) -> ItemStream<ReportOwned> {
        let latest = self.latest.subscribe();
        let seen = watch::Sender::new(latest.borrow().count);
        {
            let mut listeners = self.listeners.lock().unwrap_or_else(PoisonError::into_inner);
            listeners.retain(|seen| seen.has_changed().is_ok());
            listeners.push(seen.subscribe());
        }
        let reports = Reports { latest, seen, done: self.done.subscribe(), sent: false };
        Box::pin(stream::unfold(reports, |mut reports| async move {
            let report = reports.next().await?;
            Some((Ok(report), reports))
        }))
    }
}

/// One listener to the reports.
struct Reports {
    latest: watch::Receiver<Latest>,
    /// How many reports it has seen: the answer of a long call waits for it.
    seen: watch::Sender<u64>,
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
        loop {
            self.latest.changed().await.ok()?;
            let Latest { count, kept } = self.latest.borrow_and_update().clone();
            self.seen.send_replace(count);
            // a report of a call that is over would show at the next one
            if let Some(Kept { report, over }) = kept
                && !over.is_some_and(|over| over.load(Ordering::Acquire))
            {
                self.sent = true;
                return Some(report);
            }
        }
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
struct TellPanic(&'static Notify);

impl Drop for TellPanic {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.notify_one();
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

    /// A listener on a busy PC looks late: the answer waits for it. The clock stands still, so the order is the same each time.
    #[test]
    fn the_last_report_reaches_a_listener_that_looks_late() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build();
        runtime.expect("a runtime").block_on(async {
            let calls = LongCalls::new();
            let mut reports = calls.reports();
            let call = calls.run(|work| work.report(report("the last")));
            let late = async {
                tokio::time::sleep(LAST_REPORT_WAIT_MAX / 2).await;
                tokio::time::timeout(HANG_MAX, next(&mut reports)).await
            };
            let ((), text) = future::zip(call, late).await;
            assert_eq!(text.expect("it was lost"), "the last");
        });
    }

    #[test]
    fn a_listener_that_never_looks_does_not_hold_the_answer() {
        run(async {
            let calls = LongCalls::new();
            let _reports = calls.reports();
            calls.run(|work| work.report(report("nobody takes it"))).await;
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

    /// The long calls of a program of its own: the other tests of this process hear nothing of its panics.
    fn alone() -> LongCalls {
        LongCalls { panicked: Box::leak(Box::new(Notify::new())), ..LongCalls::new() }
    }

    #[test]
    fn a_panic_is_told_also_from_a_task_the_author_spawned() {
        run(async {
            let calls = alone();
            let told = calls.panicked;
            let server = async {
                let call = tokio::spawn(async move { calls.run::<()>(|_| panic!("asked to panic")).await });
                call.await.expect_err("the panic ends the task");
                future::pending::<&str>().await
            };
            assert_eq!(until_a_panic(told, server, "panicked").await, "panicked");
        });
    }

    #[test]
    fn a_program_hears_of_the_panics_of_all_its_long_calls() {
        assert!(std::ptr::eq(LongCalls::new().panicked, &raw const PANICKED));
    }

    #[test]
    fn a_panic_is_told_also_when_its_call_is_gone() {
        run(async {
            let calls = alone();
            let told = calls.panicked;
            let server = async {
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
            assert_eq!(until_a_panic(told, server, "panicked").await, "panicked");
        });
    }
}
