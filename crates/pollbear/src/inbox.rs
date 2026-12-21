//! What other threads have asked the UI thread to run.
//!
//! On Windows a thread reaches the UI thread by posting a message to the
//! card's window. Any program on the same desktop can post that message
//! too, so it carries nothing: what to run waits here, and the message only
//! says "look". One that nobody here sent finds nothing waiting, or runs a
//! little early what was about to be run anyway.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Something to run on the UI thread.
pub(crate) type Task = Box<dyn FnOnce() + Send>;

/// The tasks waiting for one card's UI thread, oldest first.
///
/// Nothing is ever run or dropped while the lock is held. A task is the
/// caller's own code, and so is whatever it lets go of when it is dropped:
/// either may leave another task here.
pub(crate) struct Inbox {
    state: Mutex<State>,
}

struct State {
    waiting: VecDeque<Task>,
    /// False once the card's window is gone, and there is no one to wake.
    open: bool,
}

impl Inbox {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                waiting: VecDeque::new(),
                open: true,
            }),
        }
    }

    /// Leave `task` to be run, and `wake` the UI thread to come and run it.
    ///
    /// The task comes back if it will not be run: the inbox is closed, or
    /// `wake` said it could not reach the UI thread. It is for the caller
    /// to drop, now that the lock is let go of.
    ///
    /// `wake` is called with the lock held, so it has to be quick and must
    /// not come back here. That is what keeps a wake-up from ever being
    /// sent to a window that has been closed in the meantime.
    #[must_use = "a task that comes back has to be dropped by the caller"]
    pub(crate) fn leave(&self, task: Task, wake: impl FnOnce() -> bool) -> Option<Task> {
        let mut state = self.lock();
        if !state.open {
            return Some(task);
        }
        state.waiting.push_back(task);
        if wake() {
            None
        } else {
            // Still the last one: nothing else can have touched the queue.
            state.waiting.pop_back()
        }
    }

    /// The task that has waited longest, to be run by the caller.
    pub(crate) fn take(&self) -> Option<Task> {
        self.lock().waiting.pop_front()
    }

    /// Take no more tasks, and hand back the ones that were never run, for
    /// the caller to drop. Closing again hands back nothing.
    #[must_use = "the tasks that come back have to be dropped by the caller"]
    pub(crate) fn close(&self) -> VecDeque<Task> {
        let mut state = self.lock();
        state.open = false;
        std::mem::take(&mut state.waiting)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Nothing of the caller's runs under the lock, so it is not left
        // half-changed by a panic. Carry on if one is ever reported.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A task that adds `n` to `log` when it is run.
    fn noting(log: &Arc<Mutex<Vec<u32>>>, n: u32) -> Task {
        let log = log.clone();
        Box::new(move || log.lock().unwrap().push(n))
    }

    fn run_all(inbox: &Inbox) {
        while let Some(task) = inbox.take() {
            task();
        }
    }

    #[test]
    fn tasks_are_run_in_the_order_they_were_left() {
        let inbox = Inbox::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        for n in 1..=3 {
            assert!(inbox.leave(noting(&log, n), || true).is_none());
        }
        run_all(&inbox);
        assert_eq!(*log.lock().unwrap(), [1, 2, 3]);
        assert!(inbox.take().is_none(), "and each is run once");
    }

    #[test]
    fn a_wake_up_with_nothing_waiting_runs_nothing() {
        // What a message from another program amounts to.
        let inbox = Inbox::new();
        assert!(inbox.take().is_none());
        let log = Arc::new(Mutex::new(Vec::new()));
        assert!(inbox.leave(noting(&log, 1), || true).is_none());
        run_all(&inbox);
        run_all(&inbox);
        assert_eq!(*log.lock().unwrap(), [1]);
    }

    #[test]
    fn a_task_comes_back_if_the_ui_thread_cannot_be_woken() {
        let inbox = Inbox::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        assert!(inbox.leave(noting(&log, 1), || true).is_none());
        let back = inbox.leave(noting(&log, 2), || false);
        assert!(back.is_some(), "the one that woke no one comes back");
        drop(back);
        run_all(&inbox);
        assert_eq!(*log.lock().unwrap(), [1], "and the one before it stays");
    }

    #[test]
    fn a_closed_inbox_takes_nothing_and_wakes_no_one() {
        let inbox = Inbox::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        assert!(inbox.leave(noting(&log, 1), || true).is_none());
        assert!(inbox.leave(noting(&log, 2), || true).is_none());

        let unrun = inbox.close();
        assert_eq!(unrun.len(), 2, "what was waiting comes back unrun");
        drop(unrun);

        let woken = AtomicUsize::new(0);
        let back = inbox.leave(noting(&log, 3), || {
            woken.fetch_add(1, Ordering::SeqCst);
            true
        });
        assert!(back.is_some());
        assert_eq!(
            woken.load(Ordering::SeqCst),
            0,
            "a closed window is sent nothing"
        );
        assert!(inbox.take().is_none());
        assert!(inbox.close().is_empty());
        assert!(log.lock().unwrap().is_empty(), "and nothing was run");
    }

    #[test]
    fn letting_go_of_a_task_may_leave_another() {
        // A handle to the card does this: dropped, it asks the UI thread to
        // take the card away. A task that holds the last handle and comes
        // back unrun must not find the inbox still locked.
        struct LeavesOneWhenDropped(Arc<Inbox>, Arc<AtomicUsize>);
        impl Drop for LeavesOneWhenDropped {
            fn drop(&mut self) {
                let back = self.0.leave(Box::new(|| {}), || true);
                self.1.fetch_add(1, Ordering::SeqCst);
                drop(back);
            }
        }

        let inbox = Arc::new(Inbox::new());
        let dropped = Arc::new(AtomicUsize::new(0));
        let holding = |inbox: &Arc<Inbox>| -> Task {
            let held = LeavesOneWhenDropped(inbox.clone(), dropped.clone());
            Box::new(move || drop(held))
        };

        // Waiting when the window closes.
        assert!(inbox.leave(holding(&inbox), || true).is_none());
        drop(inbox.close());
        // Left after it has closed.
        drop(inbox.leave(holding(&inbox), || true));
        // And one that could not wake the UI thread.
        let open = Arc::new(Inbox::new());
        drop(open.leave(holding(&open), || false));

        assert_eq!(dropped.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn tasks_left_from_many_threads_are_each_run_once() {
        let inbox = Arc::new(Inbox::new());
        let ran = Arc::new(AtomicUsize::new(0));
        let woken = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (inbox, ran, woken) = (inbox.clone(), ran.clone(), woken.clone());
                std::thread::spawn(move || {
                    for _ in 0..250 {
                        let ran = ran.clone();
                        let back = inbox.leave(
                            Box::new(move || {
                                ran.fetch_add(1, Ordering::SeqCst);
                            }),
                            || {
                                woken.fetch_add(1, Ordering::SeqCst);
                                true
                            },
                        );
                        assert!(back.is_none());
                    }
                })
            })
            .collect();
        // The UI thread, running what it finds while the others leave more.
        while threads.iter().any(|thread| !thread.is_finished()) {
            run_all(&inbox);
        }
        for thread in threads {
            thread.join().unwrap();
        }
        run_all(&inbox);
        assert_eq!(ran.load(Ordering::SeqCst), 2000);
        assert_eq!(woken.load(Ordering::SeqCst), 2000, "one wake-up for each");
    }
}
