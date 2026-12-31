//! A stand-in for the work a child leaves running (an MSBuild node, a
//! compiler server), which ends by itself, so that no test has to signal a
//! process that isn't its own unreaped child.
//!
//! The job is a shell loop that appends a line to `beat` in its own
//! temporary directory every 0.1 s, and stops once the directory's `alive`
//! file is gone, or after about a minute. Dropping the [`Job`] removes the
//! directory, so the loop also ends if the test fails or is killed. Whether
//! the job is still running is read from `beat` growing, with no process ID.
//!
//! A job that stops by itself writes `finished` as its last act, so how it
//! ended is read from the files, not from a clock: one that stopped beating
//! with no `finished` was killed ([`Job::ending`]).

#![allow(dead_code, reason = "each test binary uses some of these")]

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// How long, at most, a job runs.
const LIFETIME_TICKS: u32 = 600;

/// The variable that tells a job where its directory is.
pub const DIR: &str = "BORZOI_SPAWN_JOB_DIR";

/// A job's directory, and the way to start it.
pub struct Job {
    dir: tempfile::TempDir,
}

impl Job {
    /// A directory for a job that has not started yet.
    pub fn new() -> Job {
        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::write(dir.path().join("alive"), b"").expect("the alive file");
        Job { dir }
    }

    /// The directory, for a job started some other way than [`Self::LOOP`].
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// Shell text for the job, as one command to put in the background.
    pub const LOOP: &str = "( i=0; while [ -e \"$BORZOI_SPAWN_JOB_DIR/alive\" ] && [ $i -lt 600 ]; \
         do echo >> \"$BORZOI_SPAWN_JOB_DIR/beat\"; sleep 0.1; i=$((i+1)); done; \
         : > \"$BORZOI_SPAWN_JOB_DIR/finished\" )";

    /// Tells `cmd` where the job's directory is.
    pub fn env(&self, cmd: &mut Command) {
        cmd.env(DIR, self.dir.path());
    }

    fn beats(&self) -> u64 {
        std::fs::metadata(self.dir.path().join("beat")).map_or(0, |m| m.len())
    }

    /// Waits up to 30 seconds for the job's first beat.
    pub fn wait_until_started(&self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.beats() == 0 {
            assert!(Instant::now() < deadline, "the job never started");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether the job is still beating: its file grows within a second.
    pub fn running(&self) -> bool {
        self.wait_until_started();
        let before = self.beats();
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            if self.beats() != before {
                return true;
            }
        }
        false
    }

    /// How the job ended, once it stops beating: waits up to two minutes,
    /// past the minute after which it stops by itself.
    pub fn ending(&self) -> Ending {
        let deadline = Instant::now() + Duration::from_secs(120);
        while self.running() {
            if Instant::now() > deadline {
                return Ending::StillRunning;
            }
        }
        if self.dir.path().join("finished").exists() {
            Ending::ByItself
        } else {
            Ending::Killed
        }
    }

    /// Runs a job here in Rust, in this process, as [`Self::LOOP`] does in a
    /// shell, for a copy of a test binary that is itself the job.
    pub fn beat_here(dir: &Path) {
        for _ in 0..LIFETIME_TICKS {
            if !dir.join("alive").exists() {
                break;
            }
            use std::io::Write as _;
            if let Ok(mut beat) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("beat"))
            {
                let _ = beat.write_all(b"\n");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = std::fs::write(dir.join("finished"), b"");
    }
}

/// How a job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// It stopped beating without writing `finished`.
    Killed,
    /// Its loop ended, and it wrote `finished`.
    ByItself,
    /// It was still beating after two minutes.
    StillRunning,
}
