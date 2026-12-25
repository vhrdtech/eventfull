//! A work written as one async function, whose waits are the calls of the host.
//!
//! A contract in short calls makes a work a machine of states: it asks, forgets where it was, and goes on when the answer
//! comes. An async function is that machine, written by the compiler. Nothing here waits for a thread or a clock: the work
//! runs inside the host's calls and rests between them.

use core::future::poll_fn;
use core::mem;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What lies between a work and its kit.
#[derive(Debug)]
enum Slot<Q, A> {
    Empty,
    /// The work asks.
    Asked(Q),
    /// The kit answered.
    Answered(A),
}

type Shared<Q, A> = Arc<Mutex<Slot<Q, A>>>;

fn lock<Q, A>(slot: &Shared<Q, A>) -> MutexGuard<'_, Slot<Q, A>> {
    // only whole values are moved in and out under it
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The work's end of a [Talk]: it asks `Q` and gets `A`.
#[derive(Debug)]
pub struct Line<Q, A>(Shared<Q, A>);

impl<Q, A> Line<Q, A> {
    /// Asks `question` and waits for the answer. The work rests until the host has it.
    pub async fn ask(&mut self, question: Q) -> A {
        *lock(&self.0) = Slot::Asked(question);
        poll_fn(|_| {
            let mut slot = lock(&self.0);
            match mem::replace(&mut *slot, Slot::Empty) {
                Slot::Answered(answer) => Poll::Ready(answer),
                other => {
                    *slot = other;
                    Poll::Pending
                }
            }
        })
        .await
    }
}

/// A work written as one async function: `Box::pin(async move { .. })`.
pub type Work<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A work that asks `Q`, gets `A` and ends with `T`.
pub struct Talk<Q, A, T> {
    work: Work<T>,
    slot: Shared<Q, A>,
}

/// Where a work came to rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Turn<Q, T> {
    /// It asks. It goes on once it is [answered](Talk::answer).
    Asked(Q),
    /// It is over, and must not [go on](Talk::go) again.
    Done(T),
    /// It waits for something that is not the host: a timer, a thread, a file of its own. It would wait for ever.
    Stuck,
}

impl<Q, A, T> Talk<Q, A, T> {
    /// The work that `start` makes with its end of the talk. It runs once it is told to [go](Self::go).
    pub fn new(start: impl FnOnce(Line<Q, A>) -> Work<T>) -> Self {
        let slot = Arc::new(Mutex::new(Slot::Empty));
        Self { work: start(Line(Arc::clone(&slot))), slot }
    }

    /// Answers what the work asked last.
    pub fn answer(&mut self, answer: A) {
        *lock(&self.slot) = Slot::Answered(answer);
    }

    /// Lets the work go on to its next question or its end.
    pub fn go(&mut self) -> Turn<Q, T> {
        match self.work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(end) => Turn::Done(end),
            Poll::Pending => match mem::replace(&mut *lock(&self.slot), Slot::Empty) {
                Slot::Asked(question) => Turn::Asked(question),
                Slot::Empty | Slot::Answered(_) => Turn::Stuck,
            },
        }
    }
}

impl<Q, A, T> core::fmt::Debug for Talk<Q, A, T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Talk")
    }
}

#[cfg(test)]
mod tests {
    use super::{Talk, Turn};

    #[test]
    fn a_work_rests_at_each_question() {
        let mut talk = Talk::<u8, u8, u8>::new(|mut line| {
            Box::pin(async move {
                let first = line.ask(1).await;
                first + line.ask(first).await
            })
        });
        assert_eq!(talk.go(), Turn::Asked(1));
        talk.answer(10);
        assert_eq!(talk.go(), Turn::Asked(10));
        talk.answer(5);
        assert_eq!(talk.go(), Turn::Done(15));
    }

    #[test]
    fn a_wait_for_something_else_is_told() {
        let mut talk = Talk::<(), (), ()>::new(|_line| Box::pin(core::future::pending()));
        assert_eq!(talk.go(), Turn::Stuck);
    }
}
