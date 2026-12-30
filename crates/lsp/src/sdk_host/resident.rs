//! A resident accelerator for [`super::ask_hostfxr`]: [`ResidentHostfxr::ask`]
//! puts the question to one live [`super::SERVE_SUBCOMMAND`] server, which
//! loaded the library once and answers in its own process for a library
//! [`super::answered_in_server`] names, and in a fork of itself for every
//! other, and asks a fresh helper wherever the server does not answer, all
//! within the ask's one budget (below).
//!
//! ## The claim
//!
//! [`ResidentHostfxr::ask`]`(library, exe_dir, working_dir)` returns a
//! server's answer, or the result of a fresh helper asked as
//! [`super::ask_hostfxr`]`(helper, library, exe_dir, working_dir)` asks it
//! but given only what is left of the ask's budget, or, where nothing is
//! left, an `Err`. It returns a server's answer only where:
//! - the server is the one live server (a single slot), spawned for
//!   `library` after a reading of `library`'s stamp ([`Stamp`]: its
//!   device, inode, size, mtime and ctime, read through its links) equal to
//!   the reading taken when this ask began; and
//! - the server answered this request with an answer, which the server
//!   claims is the fresh helper's.
//!
//! Anything else (another library or a moved stamp in the slot, a stamp
//! that cannot be read, a relative helper, a server that fails, wedges,
//! gives a reason or an unreadable response) drops the server and returns
//! the fresh helper's result (within the budget below). The two counts,
//! [`ResidentHostfxr::spawns`] and [`ResidentHostfxr::fallbacks`], say how
//! often each happened, and a third, [`ResidentHostfxr::answered_in_server`],
//! how many of the server's answers its own process gave rather than a fork
//! ([`Reply::Answer`]'s [`Served`]).
//!
//! One ask has one budget for its waits, [`SERVER_ASK`], from its start: the
//! server is given what is left of it once it runs, and the fresh helper
//! what is left after that. Where nothing is left, neither is asked, and
//! with no helper asked there is no answer (an `Err`, which no count
//! records). So nothing has to say why the server did not answer for the
//! ask's waits to end within the budget.
//!
//! The budget bounds waits alone. Starting the fresh helper is on no clock
//! (`borzoi_spawn` times a child from when it has started), nor is the kill
//! and reap of whichever child runs when the budget ends (#1462), so an ask
//! can last longer by those. A server's answer that is there when its wait
//! ends is taken, however late this thread reads it: it is the right answer.
//!
//! Not claimed: a library replaced after the reading taken when an ask
//! began, before the call (the window `ask_hostfxr` has between its
//! `dladdr` check and its call); a library replaced after the reading
//! taken before its server was spawned, before the server loaded it, and
//! put back with the same stamp before a later ask, which the server serves
//! from what it loaded until the stamp next moves (#1461); and a rewrite
//! that moves none of the stamp's fields, until a watch event.
//!
//! ## Watch events
//!
//! After a watch event ([`ResidentHostfxr::event`]) no answer comes from a
//! server spawned before it for a library on a mount that is not known
//! ([`crate::vfs::Disk::mount_is_known`]), whose stamp may not show a change:
//! the event drops that server. It spawns none, and drops none for a library
//! on a known mount.
//!
//! No server is still starting when an event comes: an ask has the
//! accelerator to itself (`&mut self`) until its server has answered or is
//! dropped, so the slot holds, between asks, none or one that has answered.
//!
//! The server's own bounds rest on no signal state of this process: it puts
//! `SIGALRM` and `SIGCHLD` at their default dispositions, and unblocks
//! `SIGALRM`, before it loads the library, so its forks are its own to wait
//! for and the timer it arms around each call, in a fork or in its own
//! process, ends that call. Ending the server, and the fresh helper, is this
//! process's: each is killed and waited for by its process id, which rests
//! on `borzoi_spawn`'s reaping precondition, that this process does not
//! ignore `SIGCHLD` (#1462).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use borzoi_spawn::ResidentChild;

use super::{
    CALL_BOUND, HostfxrAnswer, HostfxrPath, Reply, SERVE_SUBCOMMAND, Served, ask_on_unix,
    encode_request, parse_response,
};
use crate::vfs::Stamp;

/// The budget of each ask, the server's response and the fresh helper's it
/// falls back to together (the module docs): longer than the interval of the
/// timer the server arms around each call, in a fork or in its own process,
/// so a call that does not return is ended by that timer first, and the
/// fork's is reaped by its server, with what is left for the fresh helper.
pub const SERVER_ASK: Duration = Duration::from_secs(10);

const _: () = assert!(SERVER_ASK.as_millis() > CALL_BOUND.as_millis());
const _: () = assert!(SERVER_ASK.as_millis() <= borzoi_spawn::MOST_DEADLINE.as_millis());

/// `library`'s stamp now, read through its links; or `None` where it cannot
/// be read.
fn stamp_of(library: &HostfxrPath) -> Option<Stamp> {
    crate::observed::Unobserved::SdkHost
        .stat(Path::new(library.as_os_str()))
        .ok()
}

/// The one live server: the library it was spawned for, the stamp read
/// before it was spawned, and the server.
struct Slot {
    library: HostfxrPath,
    stamp: Stamp,
    server: ResidentChild,
}

/// A long-lived helper for SDK queries. It can fall back to a fresh process within
/// the same request deadline.
pub struct ResidentHostfxr {
    helper: PathBuf,
    slot: Option<Slot>,
    spawns: usize,
    fallbacks: usize,
    answered_in_server: usize,
}

impl ResidentHostfxr {
    /// The accelerator of `helper`, which is `ask_hostfxr`'s: a binary of
    /// this build that dispatches [`SERVE_SUBCOMMAND`] and the helper's
    /// subcommand to `hostfxr_helper.rs`. No server runs until the first
    /// ask.
    pub fn new(helper: PathBuf) -> Self {
        ResidentHostfxr {
            helper,
            slot: None,
            spawns: 0,
            fallbacks: 0,
            answered_in_server: 0,
        }
    }

    /// How many times have we started a server?
    pub fn spawns(&self) -> usize {
        self.spawns
    }

    /// How many requests needed a fresh helper, including unsuccessful attempts?
    pub fn fallbacks(&self) -> usize {
        self.fallbacks
    }

    /// How many requests did the running server answer without forking?
    pub fn answered_in_server(&self) -> usize {
        self.answered_in_server
    }

    /// The live server's process id, where one runs.
    pub fn server_id(&self) -> Option<u32> {
        self.slot.as_ref().map(|slot| slot.server.id())
    }

    /// A watch event has arrived: drop the live server unless `known` says
    /// that the mount its library was on is known. It is asked of the
    /// library's path and of the device in the stamp the server was spawned
    /// under; a path that leads to another file since has another stamp, for
    /// which the next ask replaces the server.
    pub(crate) fn event(&mut self, known: impl FnOnce(&Path, u64) -> bool) {
        self.slot
            .take_if(|slot| !known(Path::new(slot.library.as_os_str()), slot.stamp.dev));
    }

    /// `library`'s `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`: the live
    /// server's answer, or a fresh helper's result. See the module docs.
    pub fn ask(
        &mut self,
        library: &HostfxrPath,
        exe_dir: &HostfxrPath,
        working_dir: &HostfxrPath,
    ) -> Result<HostfxrAnswer, String> {
        let until = Instant::now() + SERVER_ASK;
        if let Some(answer) = self.ask_server(library, exe_dir, working_dir, until) {
            return Ok(answer);
        }
        self.slot = None;
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!(
                "the ask's budget of {SERVER_ASK:?} was spent before the fresh helper was asked"
            ));
        }
        self.fallbacks += 1;
        ask_on_unix(&self.helper, library, exe_dir, working_dir, left)
    }

    /// The live server's answer for `library`, spawning it where the slot
    /// holds no server for `library` at its stamp now, given until `until`
    /// to respond; or `None`.
    fn ask_server(
        &mut self,
        library: &HostfxrPath,
        exe_dir: &HostfxrPath,
        working_dir: &HostfxrPath,
        until: Instant,
    ) -> Option<HostfxrAnswer> {
        // A relative helper is run as no server: the fresh helper refuses it.
        if !self.helper.is_absolute() {
            return None;
        }
        let request = encode_request(exe_dir, working_dir);
        let stamp = stamp_of(library)?;
        let current = self
            .slot
            .as_ref()
            .is_some_and(|slot| slot.library == *library && slot.stamp == stamp);
        if !current {
            self.slot = None;
            let server = spawn(&self.helper, library)?;
            self.spawns += 1;
            self.slot = Some(Slot {
                library: library.clone(),
                stamp,
                server,
            });
        }
        let Slot {
            library,
            stamp,
            server,
        } = self.slot.take()?;
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let (server, response) = server.ask(&request, left).ok()?;
        self.slot = Some(Slot {
            library,
            stamp,
            server,
        });
        match parse_response(&response) {
            Ok(Reply::Answer(served, answer)) => {
                if served == Served::InServer {
                    self.answered_in_server += 1;
                }
                Some(answer)
            }
            _ => None,
        }
    }
}

/// Spawn `helper`'s server for `library`, as `ask_hostfxr` runs its
/// helper: from `/`, with an empty environment.
fn spawn(helper: &Path, library: &HostfxrPath) -> Option<ResidentChild> {
    let mut cmd = Command::new(helper);
    cmd.arg(SERVE_SUBCOMMAND)
        .arg(library.as_os_str())
        .env_clear()
        .current_dir("/");
    crate::observed::Unobserved::SdkHost
        .spawn_resident(cmd)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::Nanos;

    /// An event asks about the mount of the live server's library once, by the
    /// path the server was spawned for and the device in the stamp it was
    /// spawned under, whatever is at that path now; and with no live server it
    /// asks nothing.
    #[test]
    fn an_event_asks_of_the_device_the_server_was_spawned_under() {
        // A file on this host's disk, so a device other than the stamp's.
        let library = HostfxrPath::parse(b"/bin/sh").unwrap();
        let stamp = Stamp {
            dev: u64::MAX,
            ino: 1,
            size: 1,
            mtime: Nanos(1),
            ctime: Some(Nanos(1)),
        };
        assert_ne!(stamp_of(&library).unwrap().dev, stamp.dev);
        // Any child stands in for the server: it is asked nothing.
        let server = spawn(Path::new("/bin/sh"), &library).unwrap();
        let mut resident = ResidentHostfxr::new(PathBuf::from("/bin/sh"));
        resident.slot = Some(Slot {
            library,
            stamp,
            server,
        });
        let mut asked = Vec::new();
        for known in [true, false, true] {
            resident.event(|path, dev| {
                asked.push((path.to_path_buf(), dev));
                known
            });
            assert_eq!(resident.server_id().is_some(), known && asked.len() == 1);
        }
        assert_eq!(asked, vec![(PathBuf::from("/bin/sh"), u64::MAX); 2]);
        assert_eq!(resident.spawns(), 0);
    }
}
