//! Suppress expected panic messages on the calling thread.
//!
//! For example, a test might feed invalid input to a parser and count how
//! often it panics. Use [`catch_unwind_silent`] to catch each panic without
//! printing a backtrace. Tests on other threads still see their own panic
//! messages.
//!
//! ```
//! use borzoi_oracle_harness::panic_silence::{
//!     catch_unwind_silent, take_silenced_panic,
//! };
//!
//! let result = catch_unwind_silent(|| panic!("invalid input"));
//! assert!(result.is_err());
//! assert_eq!(take_silenced_panic().unwrap().message, "invalid input");
//! assert!(take_silenced_panic().is_none());
//! ```

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

thread_local! {
    /// Number of guards held on this thread, including nested guards.
    static SILENT_DEPTH: Cell<usize> = const { Cell::new(0) };

    /// Panics this thread has let through to the printing hook — see
    /// [`panics_printed_here`].
    static PRINTED_HERE: Cell<usize> = const { Cell::new(0) };

    /// The most recent panic silenced on this thread — see [`take_silenced_panic`].
    static LAST_SILENCED: RefCell<Option<SilencedPanic>> = const { RefCell::new(None) };
}

/// The location and message of a panic whose output we suppressed.
/// Use these fields to format your own report.
#[derive(Debug, Clone)]
pub struct SilencedPanic {
    /// `file:line` of the panic site, or `<unknown>`.
    pub location: String,
    /// The panic message, or an empty string for a non-string payload.
    pub message: String,
}

/// Return the latest panic silenced on this thread and clear the record.
/// Returns `None` if there's no recorded panic. [`catch_unwind_silent`]
/// also clears the record before each call.
pub fn take_silenced_panic() -> Option<SilencedPanic> {
    LAST_SILENCED.with(|s| s.borrow_mut().take())
}

#[expect(
    clippy::disallowed_methods,
    reason = "the one hook, installed once; per-thread silence is the module's job"
)]
/// Install one hook for the process. Delegate to the previous hook
/// unless the current thread has a [`PanicSilence`] guard.
fn install_hook() {
    // The panic hook belongs to the process. If two tests each swap
    // in a silent hook, one can restore the other's silent hook and
    // hide every subsequent panic. Keep one hook and consult the
    // guard count on the thread that panicked.
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if SILENT_DEPTH.with(Cell::get) > 0 {
                let payload = info.payload();
                let message = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                let location = info.location().map_or_else(
                    || "<unknown>".to_owned(),
                    |l| format!("{}:{}", l.file(), l.line()),
                );
                LAST_SILENCED.with(|s| {
                    *s.borrow_mut() = Some(SilencedPanic { location, message });
                });
                return;
            }
            PRINTED_HERE.with(|n| n.set(n.get() + 1));
            default(info);
        }));
    });
}

/// Suppress panic messages on the current thread until you drop this
/// guard. If guards overlap, messages resume when you drop the last one.
/// The guard doesn't catch panics and can't move to another thread.
#[must_use = "dropping the guard immediately ends the silent region"]
pub struct PanicSilence {
    // Drop must decrement the counter on the thread that created us.
    _not_send: PhantomData<*const ()>,
}

impl Drop for PanicSilence {
    fn drop(&mut self) {
        SILENT_DEPTH.with(|d| d.set(d.get() - 1));
    }
}

/// Keep the returned guard for as long as you want to suppress panic
/// messages on this thread. For example, hold one guard across a loop
/// and call [`take_silenced_panic`] afterwards for the last panic.
/// Creating a guard leaves any previous record intact.
///
/// Use [`catch_unwind_silent`] to catch a panic from a single call.
pub fn silence_panics_here() -> PanicSilence {
    install_hook();
    SILENT_DEPTH.with(|d| d.set(d.get() + 1));
    PanicSilence {
        _not_send: PhantomData,
    }
}

/// Run `f` without printing panic messages on this thread. Return
/// `Ok(value)` on success or `Err(payload)` if a panic unwinds out of `f`.
///
/// This clears the previous record before calling `f`. Afterwards,
/// [`take_silenced_panic`] can retrieve the most recent panic silenced
/// during the call, even if `f` caught the panic itself.
pub fn catch_unwind_silent<F, T>(f: F) -> std::thread::Result<T>
where
    F: FnOnce() -> T,
{
    take_silenced_panic();
    let _silence = silence_panics_here();
    catch_unwind(AssertUnwindSafe(f))
}

/// Would a panic on this thread print no message because a guard is active?
pub fn panic_is_silenced_here() -> bool {
    SILENT_DEPTH.with(Cell::get) > 0
}

/// Count calls this thread has made to the previous panic hook since
/// the first guard installed our hook. The previous hook may itself
/// capture the message.
pub fn panics_printed_here() -> usize {
    // libtest can capture stderr. Count calls to the hook directly
    // and exclude panics from other tests running at the same time.
    PRINTED_HERE.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::{catch_unwind_silent, take_silenced_panic};

    // The captured panic is thread-local, and each `#[test]` runs on its own
    // thread, so these do not interfere despite the process-global hook.

    #[test]
    fn a_caught_panic_is_captured_with_its_message() {
        let caught = catch_unwind_silent(|| panic!("boom-{}", 42));
        assert!(caught.is_err());
        let p = take_silenced_panic().expect("the panic should have been captured");
        assert!(p.message.contains("boom-42"), "message was {:?}", p.message);
    }

    #[test]
    fn take_after_a_non_panicking_catch_is_none() {
        // A caught panic left untaken…
        let _ = catch_unwind_silent(|| panic!("earlier"));
        // …must not survive a later, non-panicking catch: that call resets the
        // capture, so `take` reflects it (nothing), not the stale panic. Without
        // the reset this would wrongly return `Some("earlier")` and the next
        // caller would report an unrelated failure as its own.
        let ok = catch_unwind_silent(|| 7);
        assert_eq!(ok.expect("no panic"), 7);
        assert!(
            take_silenced_panic().is_none(),
            "a non-panicking catch must clear the previous capture"
        );
    }

    #[test]
    fn take_reflects_the_most_recent_catch() {
        let _ = catch_unwind_silent(|| panic!("first"));
        let _ = catch_unwind_silent(|| panic!("second"));
        let p = take_silenced_panic().expect("captured");
        assert!(p.message.contains("second"), "message was {:?}", p.message);
    }
}
