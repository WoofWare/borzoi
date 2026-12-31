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
//! A child in a group of its own no longer gets the signals sent to ours,
//! such as a terminal's Ctrl-C. So every `Tree` whose child we haven't tried
//! to reap is on a list, and [`end_every_tree`] kills each of their groups
//! for a process that is quitting. A `Tree` leaves the list before it reaps,
//! so the list too only signals a group whose leader holds its ID.
//!
//! Elsewhere, a `Tree` kills only the child.

use std::io;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
#[cfg(unix)]
use std::sync::{Mutex, MutexGuard, PoisonError};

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
    /// Starts `cmd`, as the leader of a new process group on Unix.
    pub(crate) fn spawn(cmd: &mut Command) -> io::Result<Tree> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(cmd, 0);
        let tree = Tree {
            child: spawn_serialised(cmd)?,
            over: false,
            reaped: None,
            #[cfg(test)]
            signals: 0,
        };
        #[cfg(unix)]
        {
            let mut live = live();
            if live.ending {
                // The process is quitting: this child is one of the ones it
                // must not leave behind.
                kill_group(tree.child.id());
            }
            live.ids.push(tree.child.id());
        }
        Ok(tree)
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
        self.leave_the_list();
        self.reaped = Some(self.child.wait()?);
        self.status()
    }

    /// Kills the child and its group, then reaps the child, unless we have
    /// reaped it (or tried to) already. Returns the child's exit status.
    pub(crate) fn end(&mut self) -> io::Result<ExitStatus> {
        if self.over {
            return self.status();
        }
        self.over = true;
        self.leave_the_list();
        #[cfg(unix)]
        kill_group(self.child.id());
        #[cfg(test)]
        {
            self.signals += 1;
        }
        // The leader itself, in case it has left its group. It isn't reaped
        // yet, so its ID is still its own.
        let _ = self.child.kill();
        self.reaped = Some(self.child.wait()?);
        self.status()
    }

    /// Takes the child off the list [`end_every_tree`] kills, before we
    /// reap it.
    fn leave_the_list(&self) {
        #[cfg(unix)]
        {
            let id = self.child.id();
            live().ids.retain(|&live| live != id);
        }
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

/// The trees whose children we haven't tried to reap, by ID, and whether
/// the process is quitting.
#[cfg(unix)]
struct Live {
    ids: Vec<u32>,
    ending: bool,
}

#[cfg(unix)]
static LIVE: Mutex<Live> = Mutex::new(Live {
    ids: Vec::new(),
    ending: false,
});

/// The list, whether or not a thread panicked holding it: each change to it
/// is a single step, so it is never left half made.
#[cfg(unix)]
fn live() -> MutexGuard<'static, Live> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Kills every child of this process that this crate started and hasn't
/// reaped, with its group, and any it starts from now on: for a process that
/// is quitting. Each child is still reaped by whoever runs it. Does nothing
/// except on Unix.
pub fn end_every_tree() {
    #[cfg(unix)]
    {
        let mut live = live();
        live.ending = true;
        for &id in &live.ids {
            kill_group(id);
        }
    }
}

/// Whether the child is on the list [`end_every_tree`] kills.
#[cfg(all(test, unix))]
fn is_listed(id: u32) -> bool {
    live().ids.contains(&id)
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

/// Kills the process group `id`, whose leader we haven't reaped.
#[cfg(unix)]
fn kill_group(id: u32) {
    let Ok(group) = libc::pid_t::try_from(id) else {
        return;
    };
    // A group that has already gone, with only its zombie leader left, is
    // no error worth reporting.
    // SAFETY: `killpg` takes plain integers.
    let _ = unsafe { libc::killpg(group, libc::SIGKILL) };
}

#[cfg(test)]
mod tests;
