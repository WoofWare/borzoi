//! Where a test acts inside an env build ([`with`]): between resolving the
//! references and reading the DLLs, before each DLL's read, and between the
//! reads and the checks made of them; and around it, after a cached env's
//! DLLs are confirmed, after each read that judging a library's build makes,
//! and after a cached env's references are resolved again. While a test acts, the build reads its
//! DLLs on the calling thread, in order.

use std::cell::RefCell;
use std::path::Path;

pub(crate) use crate::built_from::Judging;

/// A point of an env build.
#[derive(Clone, Copy, Debug)]
pub(crate) enum BuildPoint<'a> {
    /// The references are resolved, and none of their contents is read.
    Resolved,
    /// The directory of the package version at this index, in the order the
    /// DLLs name them, is opened next, before any DLL is read.
    BeforeLook(usize),
    /// The same, after every DLL is read, if it was seen committed.
    BeforeLookAgain(usize),
    /// A version's directory has just been opened, for either look or for a
    /// DLL's read, and nothing in it is read yet.
    DirectoryOpened,
    /// The DLL at this index of the build's list, at this path, is read next.
    BeforeRead(usize, &'a Path),
    /// The DLL at this path has just been served from the assembly cache.
    Served(&'a Path),
    /// Every DLL is read, and no check of what was read is made.
    ContentsRead,
    /// A cached env's DLLs have just been confirmed for the generation
    /// (`SemanticState::confirmed_env`), and what resolving its references
    /// read is not confirmed yet.
    ContentsConfirmed,
    /// Judging a referenced library's build (`crate::built_from`) has just
    /// made this read.
    Judged(Judging),
    /// A cached env's references are resolved again, and whether it is kept
    /// is not decided yet (`SemanticState::keep_if_resolved_alike`).
    ResolvedAgain,
}

type Hook = Box<dyn FnMut(BuildPoint<'_>)>;

std::thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Run `f` with `hook` told of each point of the env builds this thread makes.
pub(crate) fn with<T>(hook: impl FnMut(BuildPoint<'_>) + 'static, f: impl FnOnce() -> T) -> T {
    struct Remove;
    impl Drop for Remove {
        fn drop(&mut self) {
            HOOK.set(None);
        }
    }
    let before = HOOK.replace(Some(Box::new(hook)));
    assert!(before.is_none(), "one hook at a time");
    let _remove = Remove;
    f()
}

std::thread_local! {
    static WORKERS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Run `f` with the env builds this thread makes, where no hook is set, read
/// on `workers` threads, whatever the machine's cores.
pub(crate) fn with_workers<T>(workers: usize, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            WORKERS.set(self.0);
        }
    }
    let _restore = Restore(WORKERS.replace(Some(workers)));
    f()
}

/// The workers [`with_workers`] chose for this thread's builds, if any.
pub(super) fn forced_workers() -> Option<usize> {
    WORKERS.get()
}

/// Whether this thread's builds are told of.
pub(super) fn hooked() -> bool {
    HOOK.with_borrow(Option::is_some)
}

pub(crate) fn at(point: BuildPoint<'_>) {
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(point);
        }
    });
}
