//! Kill every child on SIGINT, SIGTERM and SIGHUP, then quit as the signal
//! would have.
//!
//! The children lead groups of their own ([`crate::tree`]), so a signal sent
//! to our group, such as a terminal's Ctrl-C, no longer reaches them. Before
//! [`end_every_tree_on_signals`], those three signals killed this process
//! alone, leaving its children running; after it, each kills every child
//! this crate started first ([`crate::end_every_tree`]).
//!
//! The handler itself only writes the signal's number to a pipe, which is
//! safe in a handler; a thread of ours reads it, kills the children, puts
//! back the signal's default action and raises it again, so the process
//! ends as it would have.
//!
//! A signal this process ignored when it started (`nohup` ignores SIGHUP)
//! stays ignored. SIGKILL can't be caught, so it still leaves the children
//! running.

use std::io;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

/// The signals that end the process with its children.
const SIGNALS: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// The pipe's writing end, for the handler.
static WRITER: AtomicI32 = AtomicI32::new(-1);

/// Makes SIGINT, SIGTERM and SIGHUP kill every child this crate started,
/// and any it starts from then on, before they end the process. Call it once,
/// early; later calls do nothing more. Returns an error if the signals can't
/// be handled.
pub fn end_every_tree_on_signals() -> io::Result<()> {
    static INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();
    INSTALLED
        .get_or_init(|| install().map_err(|e| e.to_string()))
        .clone()
        .map_err(io::Error::other)
}

fn install() -> io::Result<()> {
    let mut ends = [0; 2];
    // SAFETY: `ends` has room for the two descriptors `pipe` writes.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let [reader, writer] = ends;
    for end in ends {
        // So that no child inherits either end.
        // SAFETY: `end` is a descriptor we just opened.
        if unsafe { libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    WRITER.store(writer, Ordering::SeqCst);
    std::thread::Builder::new()
        .name("borzoi-spawn-signals".into())
        .spawn(move || listen(reader))?;
    for signal in SIGNALS {
        // SAFETY: a zeroed `sigaction` is a valid value; we fill in the
        // fields we use, and the handler only does what is safe in one.
        unsafe {
            let mut current: libc::sigaction = std::mem::zeroed();
            if libc::sigaction(signal, std::ptr::null(), &mut current) != 0 {
                return Err(io::Error::last_os_error());
            }
            if current.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

/// The handler: tells [`listen`] which signal came.
extern "C" fn on_signal(signal: libc::c_int) {
    let byte = u8::try_from(signal).unwrap_or(u8::MAX);
    // SAFETY: `write` is safe in a signal handler; `byte` outlives the call.
    // If the pipe is full, a signal is already on its way.
    let _ = unsafe { libc::write(WRITER.load(Ordering::SeqCst), (&raw const byte).cast(), 1) };
}

/// Waits for a signal, then kills every child and ends the process with it.
fn listen(reader: libc::c_int) {
    let mut byte = 0u8;
    loop {
        // SAFETY: `byte` is one writable byte.
        let read = unsafe { libc::read(reader, (&raw mut byte).cast(), 1) };
        if read == 1 {
            break;
        }
        if read == -1 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        // The pipe can't close while the writer is held; nothing to wait for.
        return;
    }
    let signal = libc::c_int::from(byte);
    crate::end_every_tree();
    // SAFETY: putting back the default action and raising the signal again
    // ends the process as the signal would have without us.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
    // A default action that doesn't end the process: end it anyway.
    std::process::exit(128 + signal);
}
