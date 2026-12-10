//! Keeping panics inside PollBear.
//!
//! PollBear's code is called by the operating system (window procedures,
//! AppKit methods, timers) and by C callers. A Rust panic that unwinds out
//! of any of those takes the host application down with it. Every such entry
//! point runs its body through [`guard`], which stops the panic there.

use std::panic::{AssertUnwindSafe, catch_unwind};

/// Run `f`. If it panics, swallow the panic and return `fallback`.
///
/// The panic message has already been printed by the panic hook by the time
/// this returns. Shared state that was mid-update is left as it was; that is
/// memory-safe, and at worst the card misses one update.
pub(crate) fn guard<R>(fallback: R, f: impl FnOnce() -> R) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Run `f` with panic messages silenced. Tests that panic on purpose use
/// this so the output stays readable. The panic hook is process-wide, so
/// callers are serialised.
#[cfg(test)]
pub(crate) fn quietly<R>(f: impl FnOnce() -> R) -> R {
    use std::sync::Mutex;
    static HOOK: Mutex<()> = Mutex::new(());
    let _held = HOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = f();
    std::panic::set_hook(previous);
    result
}

#[cfg(test)]
mod tests {
    use super::{guard, quietly};

    #[test]
    fn returns_the_value_when_nothing_goes_wrong() {
        assert_eq!(guard(0, || 7), 7);
    }

    #[test]
    fn returns_the_fallback_when_the_body_panics() {
        let result = quietly(|| guard(-1, || -> i32 { panic!("boom") }));
        assert_eq!(result, -1);
    }
}
