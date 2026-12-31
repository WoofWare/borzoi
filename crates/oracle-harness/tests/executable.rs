//! On Linux, an executable that a test writes or copies while another thread
//! starts a child sometimes can't be run straight afterwards ("Text file
//! busy"). One made by `borzoi_oracle_harness::executable` can always be run.
//!
//! For `write`, the test makes the race happen every time rather than hoping
//! for it:
//!
//! 1. A thread starts writing the executable, and we pause it while it has
//!    the new file open for writing (it reads its contents from a value that
//!    waits for us).
//! 2. Another thread starts a child through `borzoi_spawn`. The child's
//!    `pre_exec` hook tells us that it has started, then sleeps before its
//!    `exec`. Until then it holds a copy of every descriptor that the test
//!    process had open when the child was forked.
//! 3. We let the first thread finish, which closes the file, and run it
//!    straight away.
//!
//! Without the lock, the child is forked in step 2 while the file is open,
//! so running the file fails. With the lock, the child can't be forked until
//! the file has been written and closed, so it never gets a copy.
//!
//! `std::fs::copy` can't be paused that way (it copies only from a regular
//! file, and we know of none whose reads wait). So for `copy` the test checks
//! the cause instead: a copy can't start while another thread is starting a
//! child.
//!
//! These tests have a binary of their own because their children hold
//! copies of every open descriptor for a while. In another binary, a test
//! that had a file open at that moment could find it held open longer than
//! it expects. (In the library's unit test binary, the fixture store's lock
//! file stayed locked after the store had closed it.)

#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long the child sleeps between telling us that it has started and
/// calling `exec`.
const CHILD_SLEEPS: Duration = Duration::from_millis(1000);

/// How long we wait for the child to tell us that it has started while the
/// file is open. With the lock it can't start until the file is closed, so
/// this wait runs out.
const CHILD_MAY_START_WITHIN: Duration = Duration::from_millis(300);

const ROUNDS: usize = 3;

const SCRIPT: &[u8] = b"#!/bin/sh\nexit 0\n";

/// The script's bytes, handed over only once the test says so. `as_ref`
/// waits for that, so a writer that asks for the contents after opening its
/// file holds the file open until then.
struct Held {
    release: std::sync::Mutex<mpsc::Receiver<()>>,
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        self.release.lock().unwrap().recv().unwrap();
        SCRIPT
    }
}

/// Start writing the script to `path` on another thread, paused while the
/// file is open, with the lock or without it. Returns a function that lets
/// the writing finish and waits for it.
fn start_writing<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    with_the_lock: bool,
    path: &'scope Path,
) -> Box<dyn FnOnce() + 'scope> {
    let (release, wait) = mpsc::channel();
    let held = Held {
        release: std::sync::Mutex::new(wait),
    };
    let writer = scope.spawn(move || {
        if with_the_lock {
            borzoi_oracle_harness::executable::write(path, held).unwrap();
        } else {
            // What the tests did: write the file, then make it executable.
            let mut file = File::create(path).unwrap();
            file.write_all(held.as_ref()).unwrap();
            drop(file);
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    });
    Box::new(move || {
        release.send(()).unwrap();
        writer.join().unwrap();
    })
}

/// Start `/bin/true` through `borzoi_spawn` on another thread. Its child
/// writes a byte to `tell_fd` once it has been forked, then sleeps for
/// [`CHILD_SLEEPS`] before its `exec`.
fn start_child<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    tell: UnixStream,
) -> std::thread::ScopedJoinHandle<'scope, ()> {
    let tell_fd = tell.as_raw_fd();
    scope.spawn(move || {
        let mut command = Command::new("/bin/true");
        // SAFETY: the hook only calls `write` and `nanosleep`, which are
        // safe to call between `fork` and `exec`.
        unsafe {
            command.pre_exec(move || {
                libc::write(tell_fd, b"!".as_ptr().cast(), 1);
                std::thread::sleep(CHILD_SLEEPS);
                Ok(())
            });
        }
        borzoi_spawn::status_serialised(&mut command).unwrap();
        drop(tell);
    })
}

/// Write the script to `path` with the lock or without it, with a child
/// started while the file is open, then run it. Returns whether running it
/// failed with "Text file busy".
fn is_busy(with_the_lock: bool, path: &Path) -> bool {
    let (mut told, tell) = UnixStream::pair().unwrap();
    std::thread::scope(|scope| {
        let finish = start_writing(scope, with_the_lock, path);
        while !path.exists() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let child = start_child(scope, tell);
        told.set_read_timeout(Some(CHILD_MAY_START_WITHIN)).unwrap();
        let _started = told.read(&mut [0]);
        finish();
        // Run it directly rather than through `borzoi_spawn`: that would wait
        // for the lock, and so for the other child's `exec`, which would hide
        // the failure that this test looks for.
        #[allow(clippy::disallowed_methods)] // see above
        let run = Command::new(path).status();
        child.join().unwrap();
        match run {
            Ok(status) => {
                assert!(status.success(), "{path:?} ran but failed");
                false
            }
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => true,
            Err(e) => panic!("we couldn't start {path:?}: {e}"),
        }
    })
}

/// How many of `ROUNDS` scripts written with the lock or without it
/// couldn't be run.
fn busy_runs(with_the_lock: bool) -> usize {
    let dir = tempfile::tempdir().unwrap();
    (0..ROUNDS)
        .filter(|round| is_busy(with_the_lock, &dir.path().join(format!("program-{round}"))))
        .count()
}

/// Without the lock, every run should fail; we require one, to show that the
/// failure happens here. With the lock, none may fail.
fn a_written_executable_can_always_be_run() {
    let unlocked = busy_runs(false);
    assert!(
        unlocked > 0,
        "none of {ROUNDS} runs without the lock failed, so this test can't show that the lock helps"
    );
    let locked = busy_runs(true);
    assert_eq!(
        locked, 0,
        "{locked} of {ROUNDS} runs failed with \"Text file busy\" even with the lock"
    );
}

/// While another thread is starting a child (and so holds the lock until the
/// child's `exec`), `copy` waits, so the child can't get a copy of the new
/// file's descriptor. Then the copy runs.
fn a_copy_waits_while_a_child_is_being_started() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("true");
    let (mut told, tell) = UnixStream::pair().unwrap();
    std::thread::scope(|scope| {
        let child = start_child(scope, tell);
        told.read_exact(&mut [0]).unwrap();
        let started = Instant::now();
        borzoi_oracle_harness::executable::copy(Path::new("/bin/true"), &path).unwrap();
        let waited = started.elapsed();
        assert!(
            waited >= CHILD_SLEEPS / 2,
            "the copy finished {waited:?} after the child was forked, before its `exec`"
        );
        child.join().unwrap();
    });
    #[allow(clippy::disallowed_methods)] // no other child is being started
    let status = Command::new(&path).status().unwrap();
    assert!(status.success());
}

/// One test, not two, so that the children one check starts outside the lock
/// can't get copies of the other check's files.
#[test]
fn an_executable_made_under_the_spawn_lock_can_always_be_run() {
    a_written_executable_can_always_be_run();
    a_copy_waits_while_a_child_is_being_started();
}
