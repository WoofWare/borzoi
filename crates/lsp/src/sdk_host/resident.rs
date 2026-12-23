//! A resident accelerator for [`super::ask_hostfxr`]: [`ResidentHostfxr::ask`]
//! puts the question to one live [`super::SERVE_SUBCOMMAND`] server, which
//! loaded the library once and answers in its own process for a library
//! [`super::answered_in_server`] names, and in a fork of itself for every
//! other, and asks a fresh helper wherever the server does not answer.
//!
//! ## The claim
//!
//! [`ResidentHostfxr::ask`]`(library, exe_dir, working_dir)` returns either
//! a server's answer or `ask_hostfxr(helper, library, exe_dir,
//! working_dir)`'s result. It returns a server's answer only where:
//! - the server is the one live server (a single slot), spawned for
//!   `library` after a reading of `library`'s stamp (`LibraryStamp`: its
//!   device, inode, size, mtime and ctime, read through its links) equal to
//!   the reading taken when this ask began; and
//! - the server answered this request with an answer, which the server
//!   claims is the fresh helper's.
//!
//! Anything else (another library or a moved stamp in the slot, a stamp
//! that cannot be read, a relative helper, a server that fails, wedges,
//! gives a reason or an unreadable response) drops the server and returns
//! the fresh helper's result. The two counts, [`ResidentHostfxr::spawns`] and
//! [`ResidentHostfxr::fallbacks`], say how often each happened, and a
//! third, [`ResidentHostfxr::answered_in_server`], how many of the server's
//! answers its own process gave rather than a fork ([`Reply::Answer`]'s
//! [`Served`]).
//!
//! Not claimed: a library replaced after the reading taken when an ask
//! began, before the call (the window `ask_hostfxr` has between its
//! `dladdr` check and its call); a library replaced after the reading
//! taken before its server was spawned, before the server loaded it, and
//! put back with the same stamp before a later ask, which the server serves
//! from what it loaded until the stamp next moves (#1461); and a rewrite
//! that moves none of the stamp's fields.
//!
//! The server's own bounds rest on no signal state of this process: it puts
//! `SIGALRM` and `SIGCHLD` at their default dispositions, and unblocks
//! `SIGALRM`, before it loads the library, so its forks are its own to wait
//! for and the timer it arms around each call, in a fork or in its own
//! process, ends that call. Ending the server, and the fresh helper, is this
//! process's: each leads its own process group, and where it is killed,
//! the whole group is (the server's forks with it) before the leader is
//! waited for. That rests on
//! `borzoi_spawn`'s reaping preconditions: it starts no child where this
//! process ignores `SIGCHLD`, and the server's `main` puts `SIGCHLD` at its
//! default.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use borzoi_spawn::ResidentChild;

use super::{
    CALL_BOUND, HostfxrAnswer, HostfxrPath, Reply, SERVE_SUBCOMMAND, Served, ask_hostfxr,
    encode_request, parse_response,
};

/// The deadline for the server's response to each ask: longer than the
/// interval of the timer the server arms around each call, in a fork or in
/// its own process, so a call that does not return is ended by that timer
/// first, and the fork's is reaped by its server.
pub const SERVER_ASK: Duration = Duration::from_secs(10);

const _: () = assert!(SERVER_ASK.as_millis() > CALL_BOUND.as_millis());
const _: () = assert!(SERVER_ASK.as_millis() <= borzoi_spawn::MOST_DEADLINE.as_millis());

/// The identity and stamp of a library file, read through its links.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LibraryStamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl LibraryStamp {
    /// `library`'s stamp now; or `None` where it cannot be read.
    fn read(library: &HostfxrPath) -> Option<LibraryStamp> {
        use std::os::unix::fs::MetadataExt;
        let metadata = crate::observed::Unobserved::SdkHost
            .metadata(Path::new(library.as_os_str()))
            .ok()?;
        Some(LibraryStamp {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime: (metadata.mtime(), metadata.mtime_nsec()),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}

/// The one live server: the library it was spawned for, the stamp read
/// before it was spawned, and the server.
struct Slot {
    library: HostfxrPath,
    stamp: LibraryStamp,
    server: ResidentChild,
}

/// The resident accelerator of one helper binary. See the module docs for
/// the claim.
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

    /// How many servers have been spawned.
    pub fn spawns(&self) -> usize {
        self.spawns
    }

    /// How many asks were answered by a fresh helper.
    pub fn fallbacks(&self) -> usize {
        self.fallbacks
    }

    /// How many asks a server answered in its own process, not in a fork.
    pub fn answered_in_server(&self) -> usize {
        self.answered_in_server
    }

    /// The live server's process id, where one runs.
    pub fn server_id(&self) -> Option<u32> {
        self.slot.as_ref().map(|slot| slot.server.id())
    }

    /// `library`'s `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`: the live
    /// server's answer, or a fresh helper's result. See the module docs.
    pub fn ask(
        &mut self,
        library: &HostfxrPath,
        exe_dir: &HostfxrPath,
        working_dir: &HostfxrPath,
    ) -> Result<HostfxrAnswer, String> {
        if let Some(answer) = self.ask_server(library, exe_dir, working_dir) {
            return Ok(answer);
        }
        self.slot = None;
        self.fallbacks += 1;
        ask_hostfxr(&self.helper, library, exe_dir, working_dir)
    }

    /// The live server's answer for `library`, spawning it where the slot
    /// holds no server for `library` at its stamp now; or `None`.
    fn ask_server(
        &mut self,
        library: &HostfxrPath,
        exe_dir: &HostfxrPath,
        working_dir: &HostfxrPath,
    ) -> Option<HostfxrAnswer> {
        // A relative helper is run as no server: the fresh helper refuses it.
        if !self.helper.is_absolute() {
            return None;
        }
        let request = encode_request(exe_dir, working_dir);
        let stamp = LibraryStamp::read(library)?;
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
        let (server, response) = server.ask(&request, SERVER_ASK).ok()?;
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
