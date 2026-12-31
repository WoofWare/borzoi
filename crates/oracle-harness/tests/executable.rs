//! On Linux, an executable that a test writes or copies while another thread
//! starts a child sometimes can't be run straight afterwards ("Text file
//! busy"): Linux won't `exec` a file that any process has open for writing,
//! and a child holds a copy of every descriptor the test process had open
//! when it was forked, until its own `exec`. `borzoi_spawn` holds its lock
//! from before the fork until that `exec`.
//!
//! Three checks:
//!
//! - **The failure is real.** A file written the bare way is paused while
//!   open, a child is forked and held in its `pre_exec` hook, and the file,
//!   now closed by the test, fails to run with "Text file busy" every time.
//! - **`borzoi_spawn::without_spawns` holds children back.** A child started
//!   through `borzoi_spawn` isn't forked while it runs, and is afterwards.
//! - **`borzoi_oracle_harness::executable` prevents it.** `write` and `copy`
//!   have the new file open only while they hold the spawn lock, so no child
//!   can be forked while it is open. The test checks that directly: while the
//!   test itself holds the lock, the file isn't created; and a probe that
//!   repeatedly takes the lock never finds the file open in
//!   `/proc/self/fd`. `write`'s contents come from a value that waits for
//!   the test, so whatever order `write` works in, the probe looks while it
//!   is paused there. A copy can't be paused (`std::fs::copy` copies only
//!   from a regular file), so it copies a large file to give the probe time.
//!
//! Every wait is bounded. Where a check has to show that something didn't
//! happen, it waits a short while, so a slow machine can make it miss a bug
//! but never fail a correct `executable`.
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use borzoi_oracle_harness::executable;
use borzoi_spawn::without_spawns;

/// The longest that the test waits for something that should happen. When
/// it runs out, the waiter gives up and the test fails with a message.
const AT_MOST: Duration = Duration::from_secs(60);

/// How long a held child or a paused writer waits for the test before it
/// gives up and goes on. Longer than [`AT_MOST`], so that it never gives up
/// while the test is still within its own bounds.
const HELD_AT_MOST: Duration = Duration::from_secs(180);

/// How long we wait for something that shouldn't happen. Running out means
/// that it didn't happen in time, which on a slow machine can hide a bug,
/// but can't fail a correct `executable`.
const GRACE: Duration = Duration::from_millis(300);

const ROUNDS: usize = 2;

const SCRIPT: &[u8] = b"#!/bin/sh\nexit 0\n";

/// The script's bytes, handed over only once the test says so. `as_ref`
/// waits for that, so a writer that asks for the contents after opening its
/// file holds the file open until then.
struct Held {
    release: std::sync::Mutex<mpsc::Receiver<()>>,
}

impl Held {
    /// The contents, and the sender that lets `as_ref` return.
    fn new() -> (Held, mpsc::Sender<()>) {
        let (release, wait) = mpsc::channel();
        let held = Held {
            release: std::sync::Mutex::new(wait),
        };
        (held, release)
    }
}

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        self.release
            .lock()
            .unwrap()
            .recv_timeout(HELD_AT_MOST)
            .expect("the test never let the writer go on");
        SCRIPT
    }
}

/// Whether this process has a descriptor open on `path`.
fn open_here(path: &Path) -> bool {
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
        .any(|target| target == path)
}

/// A thread that takes the spawn lock again and again, and inside it looks
/// for a descriptor open on a path.
struct Probe<'scope> {
    stop: &'scope AtomicBool,
    thread: std::thread::ScopedJoinHandle<'scope, bool>,
}

impl<'scope> Probe<'scope> {
    fn start(
        scope: &'scope std::thread::Scope<'scope, '_>,
        stop: &'scope AtomicBool,
        path: &'scope Path,
    ) -> Self {
        stop.store(false, Ordering::SeqCst);
        let thread = scope.spawn(move || {
            let mut seen = false;
            while !stop.load(Ordering::SeqCst) {
                seen |= without_spawns(|| open_here(path));
                // Let the subject take the lock too.
                std::thread::sleep(Duration::from_micros(50));
            }
            seen
        });
        Probe { stop, thread }
    }

    /// Stop, and say whether the path was ever open while the probe held
    /// the lock, that is, while the subject didn't.
    fn stop(self) -> bool {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.join().unwrap()
    }
}

/// A child that `start_child` started, held before its `exec`.
struct HeldChild<'scope> {
    /// Gets a byte from the child once it has been forked.
    told: UnixStream,
    /// A byte written here lets the child go on to its `exec`.
    release: UnixStream,
    thread: std::thread::ScopedJoinHandle<'scope, ()>,
}

impl HeldChild<'_> {
    /// Whether the child tells us within `wait` that it has been forked.
    fn forked_within(&mut self, wait: Duration) -> bool {
        self.told.set_read_timeout(Some(wait)).unwrap();
        matches!(self.told.read(&mut [0]), Ok(1))
    }

    /// Let the child go on to its `exec`, and wait for it to finish.
    fn release(mut self) {
        self.release.write_all(b"!").unwrap();
        self.thread.join().unwrap();
    }
}

/// Start `/bin/true` through `borzoi_spawn` on another thread. Its child
/// tells us once it has been forked, then waits (at most [`HELD_AT_MOST`])
/// for [`HeldChild::release`] before its `exec`.
fn start_child<'scope>(scope: &'scope std::thread::Scope<'scope, '_>) -> HeldChild<'scope> {
    let (told, tell) = UnixStream::pair().unwrap();
    let (release, released) = UnixStream::pair().unwrap();
    let tell_fd = tell.as_raw_fd();
    let released_fd = released.as_raw_fd();
    let thread = scope.spawn(move || {
        let mut command = Command::new("/bin/true");
        // SAFETY: the hook only calls `write`, `clock_gettime`, `poll` and
        // `read`, which are safe to call between `fork` and `exec`.
        unsafe {
            command.pre_exec(move || {
                libc::write(tell_fd, b"!".as_ptr().cast(), 1);
                let give_up = Instant::now() + HELD_AT_MOST;
                let mut wait = libc::pollfd {
                    fd: released_fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // Retry when a signal cuts the wait short.
                while let Some(left) = give_up.checked_duration_since(Instant::now()) {
                    let left = left.as_millis().min(i32::MAX as u128) as libc::c_int;
                    if libc::poll(&mut wait, 1, left) == 1 {
                        libc::read(released_fd, [0u8].as_mut_ptr().cast(), 1);
                        break;
                    }
                }
                Ok(())
            });
        }
        borzoi_spawn::status_serialised(&mut command).unwrap();
        drop((tell, released));
    });
    HeldChild {
        told,
        release,
        thread,
    }
}

/// Write the script to `path` the bare way (what the tests did before
/// `executable`), paused while the file is open, with a child forked
/// meanwhile and held, then run the file. Returns whether running it failed
/// with "Text file busy".
fn bare_write_is_busy(path: &Path) -> bool {
    std::thread::scope(|scope| {
        let (held, release) = Held::new();
        let (opened, is_open) = mpsc::channel();
        let writer = scope.spawn(move || {
            let mut file = File::create(path).unwrap();
            opened.send(()).unwrap();
            file.write_all(held.as_ref()).unwrap();
            drop(file);
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        });
        // Once `File::create` has returned, the descriptor is in the table
        // that a fork copies.
        let created = is_open.recv_timeout(AT_MOST).is_ok();
        let mut child = start_child(scope);
        let forked = created && child.forked_within(AT_MOST);
        let _ = release.send(());
        let wrote = writer.join();
        // Run it directly rather than through `borzoi_spawn`: that would wait
        // for the lock, and so for the held child's `exec`.
        #[allow(clippy::disallowed_methods)] // see above
        let run = Command::new(path).status();
        child.release();
        wrote.unwrap();
        assert!(created, "{path:?} wasn't opened within {AT_MOST:?}");
        assert!(forked, "the child wasn't forked within {AT_MOST:?}");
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

/// The child holds the open file when the file runs, so every run fails.
fn a_bare_written_executable_cannot_be_run_while_a_child_starts() {
    let dir = tempfile::tempdir().unwrap();
    let busy = (0..ROUNDS)
        .filter(|round| bare_write_is_busy(&dir.path().join(format!("program-{round}"))))
        .count();
    assert_eq!(
        busy, ROUNDS,
        "only {busy} of {ROUNDS} runs failed with \"Text file busy\", so this test doesn't show the failure"
    );
}

/// `without_spawns` holds the lock that `borzoi_spawn` starts children
/// under: a child isn't forked while it is held, and is once it is free.
fn without_spawns_keeps_a_child_from_starting() {
    std::thread::scope(|scope| {
        let (mut child, forked_early) = without_spawns(|| {
            let mut child = start_child(scope);
            let forked = child.forked_within(GRACE);
            (child, forked)
        });
        let forked = forked_early || child.forked_within(AT_MOST);
        child.release();
        assert!(
            !forked_early,
            "a child was forked while `without_spawns` held its lock"
        );
        assert!(
            forked,
            "the child wasn't forked within {AT_MOST:?} of the lock coming free"
        );
    });
}

/// Run `make` on another thread to make `path`, and check that it has the
/// file open only while it holds the spawn lock. `pause` runs once the lock
/// is free and the probe is looking, and lets `make` finish.
fn opens_only_under_the_lock<'a>(
    path: &'a Path,
    make: impl FnOnce() + Send + 'a,
    pause: impl FnOnce(),
) {
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // While we hold the lock, `make` mustn't open the file.
        let (maker, opened_early) = without_spawns(|| {
            let maker = scope.spawn(make);
            std::thread::sleep(GRACE);
            (maker, path.exists() || open_here(path))
        });
        let probe = Probe::start(scope, &stop, path);
        pause();
        let made = maker.join();
        let seen = probe.stop();
        made.unwrap();
        assert!(
            !opened_early,
            "{path:?} was created while the test held the spawn lock"
        );
        assert!(!seen, "{path:?} was open while the spawn lock was free");
        assert!(!open_here(path), "{path:?} was still open afterwards");
    });
    #[allow(clippy::disallowed_methods)] // no other child is being started
    let status = Command::new(path).status().unwrap();
    assert!(status.success(), "{path:?} ran but failed");
}

/// `write` has the file open only while it holds the lock. The probe looks
/// while `write` waits for its contents, before or after opening the file.
fn write_opens_the_file_only_under_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    // Spelt as `/proc/self/fd` spells it.
    let path = dir.path().canonicalize().unwrap().join("script");
    let (held, release) = Held::new();
    opens_only_under_the_lock(
        &path,
        || executable::write(&path, held).unwrap(),
        || {
            std::thread::sleep(GRACE);
            let _ = release.send(());
        },
    );
}

/// `copy` has the file open only while it holds the lock. The source is
/// large, so the probe has time to look while the copy is being made.
fn copy_opens_the_file_only_under_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    let mut bytes = std::fs::read("/bin/true").unwrap();
    // Padding after the program doesn't stop it from running.
    bytes.resize(64 << 20, 0x5a);
    std::fs::write(&source, bytes).unwrap();
    std::fs::set_permissions(&source, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Spelt as `/proc/self/fd` spells it.
    let dir_path = dir.path().canonicalize().unwrap();
    for round in 0..ROUNDS {
        let path = dir_path.join(format!("copy-{round}"));
        opens_only_under_the_lock(
            &path,
            || {
                executable::copy(&source, &path).unwrap();
            },
            || {},
        );
    }
}

/// One test, not several, so that the children one check starts outside the
/// lock can't get copies of another check's files.
#[test]
fn an_executable_made_under_the_spawn_lock_can_always_be_run() {
    a_bare_written_executable_cannot_be_run_while_a_child_starts();
    without_spawns_keeps_a_child_from_starting();
    write_opens_the_file_only_under_the_lock();
    copy_opens_the_file_only_under_the_lock();
}
