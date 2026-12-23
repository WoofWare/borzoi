//! A child as the leader of its own process group, so that it and every
//! descendant that stays in the group can be killed with one signal.
//!
//! On Unix the group's id is the leader's process id, and the kernel does
//! not reuse that id while any process, a zombie leader included, still
//! holds it. So the group is signalled only while its leader is unreaped:
//! [`exited`] reports an exit without reaping, and the caller reaps the
//! leader only once it is done with the group. Elsewhere there is no group:
//! the child alone is killed.

use std::io;
use std::process::{Child, Command};

/// Start `cmd`'s child as the leader of a new process group.
pub(crate) fn lead_own_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// Send `SIGKILL` to every process in the group `child` leads, and to
/// `child` itself, should it have left the group. `child` must be unreaped,
/// so it is called only while the last wait for `child` succeeded: one a
/// wait failed for may be gone, and its id, and the group's, another's.
pub(crate) fn kill_group(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(leader) = libc::pid_t::try_from(child.id()) {
        // SAFETY: `kill` takes plain integers and touches no memory of ours.
        // The leader is unreaped, so the group id is still its own.
        unsafe { libc::kill(-leader, libc::SIGKILL) };
    }
    let _ = child.kill();
}

/// Whether `child` has exited, leaving it unreaped (a zombie) when it has,
/// so that its process id, and with it the group's, stays its own until
/// [`Child::wait`] reaps it.
pub(crate) fn exited(child: &mut Child) -> io::Result<bool> {
    #[cfg(unix)]
    {
        let id = libc::id_t::from(child.id());
        loop {
            // SAFETY: an all-zero `siginfo_t` is a valid value of it.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: `info` is a live, writable `siginfo_t`.
            let answer = unsafe {
                libc::waitid(
                    libc::P_PID,
                    id,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if answer == 0 {
                // Only an exit counts. A child with nothing to report leaves
                // `info` zeroed, and macOS reports a stopped child even
                // though only `WEXITED` is asked for: a stop's `si_code` is
                // neither of these, and the child, stopped, is still running.
                return Ok(matches!(
                    info.si_code,
                    libc::CLD_EXITED | libc::CLD_KILLED | libc::CLD_DUMPED
                ));
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
    #[cfg(not(unix))]
    child.try_wait().map(|status| status.is_some())
}
