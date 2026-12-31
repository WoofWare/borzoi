//! Kill a child together with every process it started.
//!
//! On Unix, [`Tree::spawn`] starts the child as the leader of a process
//! group of its own, which its descendants join unless they move. When we
//! give up on the child ([`Tree::end`]), we kill the whole group, then
//! collect the child's exit status. When the child has finished and we
//! have what we wanted from it ([`Tree::reap`]), we collect its status and
//! kill nothing: a process it left behind may be serving somebody else,
//! such as an MSBuild node or a compiler server that another build has
//! borrowed.
//!
//! A group's number is its leader's process ID, so it can be reused once
//! the leader is reaped. So the order matters:
//! - [`Tree::has_exited`] looks for the child's exit without reaping it
//!   (`waitid` with `WNOWAIT`). An exited child stays a zombie, which keeps
//!   its ID, and so its group's, from being reused.
//! - [`Tree::end`] kills the group while the child still holds the ID, and
//!   only then reaps the child.
//! - After `end` or `reap`, whether or not the reap succeeded, a `Tree`
//!   never signals again.
//!
//! This relies on nobody else reaping the child (the crate's requirements
//! for the parent process). A descendant that leaves the group, with
//! `setsid` or `setpgid`, is beyond our reach.
//!
//! A child in a group of its own doesn't get the signals sent to ours, such
//! as a terminal's Ctrl-C, so a process that quits must end its children
//! itself: [`end_every_tree`]. For that, one lock guards a list of the
//! children we haven't reaped, whether the process is quitting, and how many
//! starts are under way. No child is started under the lock, so a slow start
//! holds up no deadline:
//! - Starting: under the lock, refuse if quitting and count one more start;
//!   start the child; under the lock again, count one less, and either list
//!   the child or, if the process is quitting by now, kill it and refuse.
//! - Ending ([`Tree::end`]): under the lock, kill the group and its leader
//!   and take the child off the list; then reap it.
//! - Quitting: under the lock, mark the process as quitting, kill every
//!   listed child with its group, and wait, for at most [`QUIT_WAIT`], until
//!   no start is under way.
//!
//! So a child is on the list from its start until just before we reap it,
//! quitting never signals a group whose leader we have reaped, and a start
//! that is under way when we quit is waited for and its child killed. A
//! start that hangs for longer than [`QUIT_WAIT`] isn't: quitting goes on
//! without it.
//!
//! Elsewhere, a `Tree` kills only the child.

use std::io;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
#[cfg(unix)]
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
#[cfg(unix)]
use std::time::{Duration, Instant};

use crate::spawn_serialised;

/// A child, and the process group it leads on Unix.
pub(crate) struct Tree {
    child: Child,
    /// Whether we have tried to reap the child. After that, we never signal
    /// its ID or its group's again, even if the reap failed (somebody else
    /// may have reaped it, and its ID may be another process's now).
    over: bool,
    /// The child's exit status, once we have reaped it.
    reaped: Option<ExitStatus>,
    /// How many times we have signalled the group, for the tests.
    #[cfg(test)]
    signals: u32,
}

impl Tree {
    /// Starts `cmd`, as the leader of a new process group on Unix, unless
    /// the process is quitting ([`end_every_tree`]).
    pub(crate) fn spawn(mut cmd: Command) -> io::Result<Tree> {
        #[cfg(unix)]
        let child = {
            std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
            {
                let mut live = live();
                if live.quitting {
                    return Err(quitting());
                }
                live.starting += 1;
            }
            let started = spawn_serialised(cmd);
            #[cfg(test)]
            if let Ok(child) = &started {
                pause(Point::Started, child.id());
            }
            let mut live = live();
            live.starting -= 1;
            STARTS.notify_all();
            let mut child = started?;
            if live.quitting {
                kill_tree(child.id());
                drop(live);
                let _ = child.wait();
                return Err(quitting());
            }
            live.ids.push(child.id());
            child
        };
        #[cfg(not(unix))]
        let child = spawn_serialised(cmd)?;
        Ok(Tree {
            child,
            over: false,
            reaped: None,
            #[cfg(test)]
            signals: 0,
        })
    }

    /// The child's piped stdin, taken (once). The child itself stays
    /// private, so nothing reaps it behind our back: only [`Self::end`] and
    /// [`Self::reap`] do.
    pub(crate) fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    /// The child's piped stdout, taken (once).
    pub(crate) fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    /// The child's piped stderr, taken (once).
    pub(crate) fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    /// The child's process ID.
    pub(crate) fn id(&self) -> u32 {
        self.child.id()
    }

    /// Whether the child has exited. On Unix this doesn't reap it, so its
    /// group can still be killed.
    pub(crate) fn has_exited(&mut self) -> io::Result<bool> {
        if self.over {
            return Ok(true);
        }
        #[cfg(unix)]
        {
            exited_unreaped(self.child.id())
        }
        #[cfg(not(unix))]
        {
            self.reaped = self.child.try_wait()?;
            Ok(self.reaped.is_some())
        }
    }

    /// Collects the exit status of a child that [`Self::has_exited`] says
    /// has exited, and kills nothing.
    pub(crate) fn reap(&mut self) -> io::Result<ExitStatus> {
        if self.over {
            return self.status();
        }
        self.over = true;
        #[cfg(unix)]
        {
            let id = self.child.id();
            live().ids.retain(|&live| live != id);
        }
        self.wait()
    }

    /// Kills the child and its group, then reaps the child, unless we have
    /// reaped it (or tried to) already. Returns the child's exit status.
    pub(crate) fn end(&mut self) -> io::Result<ExitStatus> {
        if self.over {
            return self.status();
        }
        self.over = true;
        #[cfg(unix)]
        {
            let id = self.child.id();
            let mut live = live();
            kill_tree(id);
            #[cfg(test)]
            pause(Point::Signalled, id);
            live.ids.retain(|&live| live != id);
        }
        #[cfg(not(unix))]
        let _ = self.child.kill();
        #[cfg(test)]
        {
            self.signals += 1;
        }
        self.wait()
    }

    /// Reaps the child, which is off the list.
    fn wait(&mut self) -> io::Result<ExitStatus> {
        let waited = self.child.wait();
        #[cfg(test)]
        record(Step::Reaped, self.child.id());
        self.reaped = Some(waited?);
        self.status()
    }

    /// The status we reaped, or why there is none.
    fn status(&self) -> io::Result<ExitStatus> {
        self.reaped
            .ok_or_else(|| io::Error::other("the child's exit status could not be collected"))
    }
}

impl Drop for Tree {
    /// Kills the child and its group, and reaps the child, unless we have
    /// reaped it (or tried to) already.
    fn drop(&mut self) {
        let _ = self.end();
    }
}

/// The children we haven't tried to reap, by ID, whether the process is
/// quitting, and how many starts are under way.
#[cfg(unix)]
struct Live {
    ids: Vec<u32>,
    quitting: bool,
    starting: usize,
}

#[cfg(unix)]
static LIVE: Mutex<Live> = Mutex::new(Live {
    ids: Vec::new(),
    quitting: false,
    starting: 0,
});

/// Signalled each time a start under way ends.
#[cfg(unix)]
static STARTS: Condvar = Condvar::new();

/// How long [`end_every_tree`] waits for starts under way to end.
#[cfg(unix)]
pub(crate) const QUIT_WAIT: Duration = Duration::from_secs(5);

#[cfg(unix)]
fn quitting() -> io::Error {
    io::Error::other("the process is quitting, so it starts no more children")
}

/// The list, even after a thread panicked holding it: each change is a
/// single step, so it is never left half made.
#[cfg(unix)]
fn live() -> MutexGuard<'static, Live> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// For a process that is quitting: kills every child this crate started
/// and hasn't reaped, with its group, refuses to start any more, and waits
/// up to five seconds for the starts under way, whose children it then
/// kills. Each child is still reaped by whoever runs it. Does nothing
/// except on Unix.
pub fn end_every_tree() {
    #[cfg(unix)]
    {
        let mut live = live();
        live.quitting = true;
        for &id in &live.ids {
            kill_tree(id);
        }
        let deadline = Instant::now() + QUIT_WAIT;
        while live.starting > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            live = STARTS
                .wait_timeout(live, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// How many starts are under way, and whether the process is quitting, if
/// the lock is free.
#[cfg(all(test, unix))]
fn try_state() -> Option<(usize, bool)> {
    match LIVE.try_lock() {
        Ok(live) => Some((live.starting, live.quitting)),
        Err(std::sync::TryLockError::Poisoned(live)) => {
            let live = live.into_inner();
            Some((live.starting, live.quitting))
        }
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

/// Whether the child is on the list [`end_every_tree`] kills.
#[cfg(all(test, unix))]
fn is_listed(id: u32) -> bool {
    live().ids.contains(&id)
}

/// Where the tests can stop a thread that is starting or ending a child.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Point {
    /// A child has started, and isn't on the list yet (the lock isn't
    /// held).
    Started,
    /// A group has been signalled, and is still on the list (the lock is
    /// held).
    Signalled,
}

/// What the tests record about a child, in order.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Killed,
    Reaped,
}

/// A test's hook at each [`Point`], called with the child's ID. Called with
/// no lock of its own held, so a hook that blocks one thread doesn't block
/// another thread's points.
#[cfg(test)]
type Hook = std::sync::Arc<dyn Fn(Point, u32) + Send + Sync>;

#[cfg(test)]
static HOOK: std::sync::Mutex<Option<Hook>> = std::sync::Mutex::new(None);

#[cfg(test)]
static STEPS: std::sync::Mutex<Vec<(Step, u32)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn pause(point: Point, id: u32) {
    let hook = HOOK.lock().unwrap().clone();
    if let Some(hook) = hook {
        hook(point, id);
    }
}

#[cfg(test)]
fn record(step: Step, id: u32) {
    STEPS.lock().unwrap().push((step, id));
}

/// Whether the child `id` has exited, leaving it unreaped.
#[cfg(unix)]
fn exited_unreaped(id: u32) -> io::Result<bool> {
    // `id_t` is unsigned on the systems we build for, but signed on some.
    #[allow(
        clippy::unnecessary_fallible_conversions,
        reason = "infallible here, not everywhere"
    )]
    let pid = libc::id_t::try_from(id).map_err(io::Error::other)?;
    // SAFETY: an all-zero `siginfo_t` is a valid value of the C struct; we
    // read it only through `si_pid`, which `waitid` sets.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid, writable `siginfo_t`.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    // With `WNOHANG`, a child that hasn't exited leaves `si_pid` zero. Some
    // systems (macOS, by Go's account in its issue 19314) report a stopped
    // child even when asked only for exits, so the code must say it ended.
    // SAFETY: `waitid` returned successfully, so `info` is initialised.
    let reported = unsafe { info.si_pid() } != 0;
    Ok(reported
        && matches!(
            info.si_code,
            libc::CLD_EXITED | libc::CLD_KILLED | libc::CLD_DUMPED
        ))
}

/// Kills the process group `id` and its leader, which we haven't reaped,
/// so the ID is still the leader's: the leader too, in case it has moved
/// itself to another group.
#[cfg(unix)]
fn kill_tree(id: u32) {
    let Ok(pid) = libc::pid_t::try_from(id) else {
        return;
    };
    #[cfg(test)]
    record(Step::Killed, id);
    // A group that has already gone, with only its zombie leader left, is
    // no error worth reporting, nor is a leader that has exited.
    // SAFETY: `killpg` and `kill` take plain integers.
    unsafe {
        let _ = libc::killpg(pid, libc::SIGKILL);
        let _ = libc::kill(pid, libc::SIGKILL);
    }
}

#[cfg(test)]
mod tests;
