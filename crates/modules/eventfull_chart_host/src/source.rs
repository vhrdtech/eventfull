//! A module that draws the charts of tiles, one picture at a time.

use core::any::Any;
use core::mem::ManuallyDrop;
use core::time::Duration;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eventfull_chart_api::ChartModuleDyn;

/// What a source needs of the app.
pub struct Port {
    /// The time since some moment, which never goes back.
    pub now: Box<dyn Fn() -> Duration + Send + Sync>,
    /// Called on the thread of the source when a tile has a new picture, or a reason for none. Nothing is called because time
    /// passes: see [State::Late](crate::State::Late).
    pub wake: Box<dyn Fn() + Send + Sync>,
}

/// A module as the app has it: make one of it, and every [Tile](crate::Tile) of the module from that one.
///
/// It draws one picture at a time, for one tile after the other, on one thread that lives only as long as there is something
/// to draw. So a call to a program never waits behind another one while its time runs, and a module that never returns keeps
/// one thread, however many tiles it has.
pub struct Source {
    pub(crate) module: Arc<dyn ChartModuleDyn>,
    name: String,
    pub(crate) port: Port,
    queue: Mutex<Queue>,
}

/// Draws what one tile asks for.
pub(crate) trait Turn: Send + Sync {
    fn draw(&self, source: &Source);
    /// There is no thread to draw on.
    fn fail(&self, cause: &Arc<std::io::Error>);
}

#[derive(Default)]
struct Queue {
    /// The tiles that ask, each at most once.
    turns: VecDeque<Arc<dyn Turn>>,
    has_thread: bool,
}

impl Source {
    /// The `module`, in the app or a program of its own. `name` is that of its checked shape.
    pub fn new(module: Arc<dyn ChartModuleDyn>, name: String, port: Port) -> Arc<Self> {
        Arc::new(Self { module, name, port, queue: Mutex::default() })
    }

    /// The module's name. The app writes it above each picture: "drawn by the module NAME".
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Puts `turn` at the end. Without a thread to draw on, each turn that waits is told so.
    pub(crate) fn push(self: &Arc<Self>, turn: Arc<dyn Turn>) {
        let has_thread = {
            let mut queue = lock(&self.queue);
            queue.turns.push_back(turn);
            std::mem::replace(&mut queue.has_thread, true)
        };
        if has_thread {
            return;
        }
        let source = Arc::clone(self);
        let thread = std::thread::Builder::new().name("module charts".to_owned());
        if let Err(cause) = thread.spawn(move || source.draw_all()) {
            // another tile may have come meanwhile, for the same thread
            let turns = core::mem::take(&mut *lock(&self.queue)).turns;
            let cause = Arc::new(cause);
            for turn in turns {
                turn.fail(&cause);
            }
        }
    }

    fn draw_all(&self) {
        while let Some(turn) = self.next() {
            turn.draw(self);
            // a panic was told where it happened; the next picture is drawn all the same
            caught(|| (self.port.wake)());
        }
    }

    /// The next turn; without one the thread is done.
    fn next(&self) -> Option<Arc<dyn Turn>> {
        let mut queue = lock(&self.queue);
        let turn = queue.turns.pop_front();
        queue.has_thread = turn.is_some();
        turn
    }
}

/// What `work` gives; `None` where it panicked.
pub(crate) fn caught<T>(work: impl FnOnce() -> T) -> Option<T> {
    let forget = |payload: Box<dyn Any + Send>| {
        // it is of the code that panicked, and dropping it may panic again
        let _kept = ManuallyDrop::new(payload);
    };
    catch_unwind(AssertUnwindSafe(work)).map_err(forget).ok()
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // no code of a module or the app runs under these locks, so what they hold is whole
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
