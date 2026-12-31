//! End every child on SIGINT, SIGTERM and SIGHUP, then quit as the signal
//! would have.
//!
//! The children lead groups of their own ([`crate::tree`]), so a signal sent
//! to our group, such as a terminal's Ctrl-C, doesn't reach them, and one
//! sent to this process alone never did. [`end_every_tree_on_signals`]
//! blocks the three signals in the thread that calls it, which every thread
//! it then starts inherits, and starts one thread that waits for them
//! (`sigwait`). When one comes, that thread kills every child this crate
//! started ([`crate::end_every_tree`]), puts back the signal's default
//! action, unblocks it in itself and raises it again, so the process ends as
//! it would have. No signal handler runs.
//!
//! A child would inherit the block: Rust's `Command` passes the caller's
//! signal mask on, by `posix_spawn` and by `fork` alike (measured on Linux:
//! a child's `SigBlk` held SIGTERM either way). So once the signals are
//! blocked, every child this crate starts ([`crate::spawn_serialised`])
//! unblocks, just before it runs its program, the signals we blocked and
//! nothing else ([`restore_in_child`]), so the rest of its mask is what the
//! caller (or a hook of the caller's) left it. That makes `Command` fork
//! rather than use `posix_spawn`, but only in a process that blocked the
//! signals.
//!
//! A signal this process ignored when it started (`nohup` ignores SIGHUP),
//! or had blocked, is left as it was: it isn't waited for. So we wait only
//! for a signal that would have ended us. SIGKILL can't be caught,
//! so it still leaves the children running.

use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The signals that end the process with its children.
const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// The signals we blocked, once they are blocked for good.
static BLOCKED: OnceLock<libc::sigset_t> = OnceLock::new();

/// Makes the child `cmd` starts unblock the signals
/// [`end_every_tree_on_signals`] blocked, if it has, and nothing else. The
/// hook runs after any of the caller's own, so what those set stays.
pub(crate) fn restore_in_child(cmd: &mut Command) {
    let Some(&blocked) = BLOCKED.get() else {
        return;
    };
    // SAFETY: between `fork` and `exec` the closure calls only `sigprocmask`,
    // which is safe there, and allocates nothing.
    unsafe {
        cmd.pre_exec(move || {
            if libc::sigprocmask(libc::SIG_UNBLOCK, &blocked, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Makes SIGINT, SIGTERM and SIGHUP kill every child this crate started,
/// and refuse to start any more, before they end the process.
///
/// Call it once, at the start of `main`, before any other thread starts: a
/// thread that is already running keeps those signals unblocked, and one
/// that receives a signal ends the process without ending the children.
/// Returns an error if the signals can't be blocked or the thread can't
/// start (the mask is then as it was), or if it was called before.
pub fn end_every_tree_on_signals() -> io::Result<()> {
    static CALLED: AtomicBool = AtomicBool::new(false);
    if CALLED.swap(true, Ordering::SeqCst) {
        return Err(io::Error::other(
            "end_every_tree_on_signals was called before",
        ));
    }
    install()
}

fn install() -> io::Result<()> {
    // SAFETY: a zeroed `sigset_t` is a valid value, which `sigemptyset`
    // then makes the empty set.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: `set` is a valid `sigset_t`.
    unsafe { libc::sigemptyset(&mut set) };
    // SAFETY: a zeroed `sigset_t` is a valid value for the current mask.
    let mut already: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: a null new set only reads the mask into `already`.
    let read = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut already) };
    if read != 0 {
        return Err(io::Error::from_raw_os_error(read));
    }
    let mut any = false;
    for signal in SIGNALS {
        // SAFETY: a zeroed `sigaction` is a valid value for `sigaction` to
        // write the current action into.
        let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
        // SAFETY: reading the action only; `current` is writable.
        if unsafe { libc::sigaction(signal, std::ptr::null(), &mut current) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // We wait only for a signal that would have ended us. A blocked
        // signal is kept pending, ignored or not, so an ignored one must not
        // be blocked: `sigwait` would take it. One that was blocked already
        // would have stayed pending: `sigwait` would take that too.
        // SAFETY: `already` is a valid `sigset_t`.
        let blocked = unsafe { libc::sigismember(&already, signal) } == 1;
        if current.sa_sigaction == libc::SIG_IGN || blocked {
            continue;
        }
        // SAFETY: `set` is a valid `sigset_t`.
        unsafe { libc::sigaddset(&mut set, signal) };
        any = true;
    }
    if !any {
        return Ok(());
    }
    // SAFETY: a zeroed `sigset_t` is a valid value for the old mask.
    let mut before: libc::sigset_t = unsafe { std::mem::zeroed() };
    // SAFETY: `set` and `before` are valid `sigset_t`s.
    let blocked = unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut before) };
    if blocked != 0 {
        return Err(io::Error::from_raw_os_error(blocked));
    }
    let listening = std::thread::Builder::new()
        .name("borzoi-spawn-signals".into())
        .spawn(move || wait_for(set));
    if let Err(e) = listening {
        // No listener: put the mask back as it was.
        // SAFETY: `before` is the mask `pthread_sigmask` gave us.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &before, std::ptr::null_mut()) };
        return Err(e);
    }
    // Only now that the signals are blocked for good do children need them
    // unblocked.
    let _ = BLOCKED.set(set);
    Ok(())
}

/// Waits for one of the signals in `set`, then kills every child and ends
/// the process with it.
fn wait_for(set: libc::sigset_t) {
    let mut signal: libc::c_int = 0;
    // SAFETY: `set` is a valid `sigset_t` and `signal` is writable.
    while unsafe { libc::sigwait(&set, &mut signal) } != 0 {}
    crate::end_every_tree();
    // SAFETY: a zeroed `sigset_t` is valid; `sigemptyset` and `sigaddset`
    // make it hold the one signal. Putting back the default action and
    // raising the signal in this thread, where it is no longer blocked, ends
    // the process as the signal would have.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        let mut one: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut one);
        libc::sigaddset(&mut one, signal);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &one, std::ptr::null_mut());
        libc::raise(signal);
    }
    // A default action that doesn't end the process: end it anyway.
    std::process::exit(128 + signal);
}
