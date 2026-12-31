//! A stand-in for the work a child leaves running (an MSBuild node, a
//! compiler server), which ends by itself, and which says exactly how it
//! ended, so that no test has to signal, or even name, a process that isn't
//! its own unreaped child.
//!
//! A [`Job`] is a temporary directory holding `alive` and a named pipe,
//! `life`, which the test opens for reading (without blocking) before the
//! job starts. The job opens `life` for writing as its first act (`3<>`,
//! which never waits for a reader), then writes `started`. It runs until
//! `alive` is gone, or for at most 600 turns of 0.1 s, and as its last act
//! writes `e` to `life`. Every process that inherits the pipe holds it open,
//! so the test reads, once `started` is there:
//!
//! | Read | Means |
//! |---|---|
//! | nothing yet (`EAGAIN`) | still running |
//! | `e`, then end of file | ended by itself |
//! | end of file without `e` | killed |
//!
//! A stopped or blocked job still holds the pipe, so it reads as running.
//! Dropping the `Job` removes `alive` with the directory, so the job also
//! ends if the test fails. What it can't say is who killed the job; and a
//! job killed before it wrote `started` fails the test.

#![allow(dead_code, reason = "each test binary uses some of these")]

use std::cell::RefCell;
use std::fs::File;
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// How many turns of 0.1 s a job runs, at most.
const TURNS: u32 = 600;

/// The variable that tells a job where its directory is.
pub const DIR: &str = "BORZOI_SPAWN_JOB_DIR";

/// How long a test waits for a job to start, or to end.
const PATIENCE: Duration = Duration::from_secs(120);

/// A job's directory, the reading end of its pipe, and what has been read.
pub struct Job {
    dir: tempfile::TempDir,
    life: File,
    read: RefCell<Vec<u8>>,
}

/// What a job's pipe says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The pipe is open, and the job hasn't written `e`.
    Running,
    /// It wrote `e`, then its end closed.
    ByItself,
    /// Its end closed without `e`.
    Killed,
}

impl Job {
    /// The shell text that starts a job whose directory is in [`DIR`]: one
    /// command, to put in the background or run as a child's whole script.
    pub const LOOP: &str = "( exec 3<>\"$BORZOI_SPAWN_JOB_DIR/life\" && : >\"$BORZOI_SPAWN_JOB_DIR/started\" && \
         { i=0; while [ -e \"$BORZOI_SPAWN_JOB_DIR/alive\" ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done; \
         printf e >&3; } )";

    /// `script`, made into a job: a shell that opens the pipe, runs
    /// `script` (which must not `exec`), and writes `e` after it. So a child
    /// whose script ends by itself, such as `cat` when its input closes,
    /// reads as "ended by itself", and only a kill leaves the pipe without
    /// the `e`.
    pub fn watch(script: &str) -> String {
        format!(
            "exec 3<>\"$BORZOI_SPAWN_JOB_DIR/life\" && : >\"$BORZOI_SPAWN_JOB_DIR/started\" && \
             {{ {script}\n}}; printf e >&3"
        )
    }

    /// A directory for a job that hasn't started, with its pipe open for
    /// reading.
    #[allow(
        clippy::disallowed_methods,
        reason = "the job's own files, in its temporary directory: not a workspace a server reads"
    )]
    pub fn new() -> Job {
        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::write(dir.path().join("alive"), b"").expect("the alive file");
        let life = dir.path().join("life");
        let path = std::ffi::CString::new(life.as_os_str().as_encoded_bytes()).expect("a path");
        // SAFETY: `path` is a valid C string.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0, "mkfifo");
        let life = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&life)
            .expect("the pipe opens for reading");
        Job {
            dir,
            life,
            read: RefCell::new(Vec::new()),
        }
    }

    /// The job's directory.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Tells `cmd` where the job's directory is.
    pub fn env(&self, cmd: &mut Command) {
        cmd.env(DIR, self.dir.path());
    }

    /// Whether the job has written `started`.
    #[allow(
        clippy::disallowed_methods,
        reason = "the job's own files, in its temporary directory: not a workspace a server reads"
    )]
    pub fn has_started(&self) -> bool {
        self.dir.path().join("started").exists()
    }

    /// Waits for the job to write `started`; fails the test if it doesn't.
    pub fn wait_until_started(&self) {
        let deadline = Instant::now() + PATIENCE;
        while !self.has_started() {
            assert!(Instant::now() < deadline, "the job never started");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What the pipe says now. Waits for the job to have started.
    pub fn now(&self) -> Ending {
        self.wait_until_started();
        let mut read = self.read.borrow_mut();
        let mut buffer = [0u8; 16];
        loop {
            match (&self.life).read(&mut buffer) {
                Ok(0) if read.contains(&b'e') => return Ending::ByItself,
                Ok(0) => return Ending::Killed,
                Ok(n) => read.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ending::Running,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => panic!("reading the job's pipe: {e}"),
            }
        }
    }

    /// How the job ended, waiting for it to end; fails the test if it is
    /// still running after two minutes (past its own limit of a minute).
    pub fn ending(&self) -> Ending {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let now = self.now();
            if now != Ending::Running {
                return now;
            }
            assert!(Instant::now() < deadline, "the job never ended");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Lets the job end by itself: removes `alive`.
    #[allow(
        clippy::disallowed_methods,
        reason = "the job's own files, in its temporary directory: not a workspace a server reads"
    )]
    pub fn release(&self) {
        std::fs::remove_file(self.dir.path().join("alive")).expect("the alive file");
    }

    /// Whether the job is running now, and ends by itself once released: so
    /// nothing killed it.
    pub fn kept_running(&self) -> bool {
        let running = self.now() == Ending::Running;
        self.release();
        running && self.ending() == Ending::ByItself
    }

    /// The job, run here in Rust, in this process: for a copy of a test
    /// binary that is itself the job. `dir` is the job's directory.
    #[allow(
        clippy::disallowed_methods,
        reason = "the job's own files, in its temporary directory: not a workspace a server reads"
    )]
    pub fn run_here(dir: &Path) {
        let mut life = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join("life"))
            .expect("the pipe opens");
        std::fs::write(dir.join("started"), b"").expect("the started file");
        for _ in 0..TURNS {
            if !dir.join("alive").exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        life.write_all(b"e").expect("the last word");
    }
}
