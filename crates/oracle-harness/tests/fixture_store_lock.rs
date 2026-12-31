//! A child that another thread is starting holds a copy of every open
//! descriptor until its `exec`, the fixture store's lock file included. The
//! store's lock must be free as soon as the store is dropped all the same.
//!
//! This test has a binary of its own because, while its child waits before
//! its `exec`, the child holds every other test's descriptors too.

#![cfg(unix)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use borzoi_oracle_harness::fixture_store::FixtureStore;

/// The longest the test waits for the child to be forked, and the child for
/// the test to let it go on.
const AT_MOST: Duration = Duration::from_secs(60);

#[test]
fn the_lock_is_free_as_soon_as_the_store_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let store = FixtureStore::open(&root, Duration::from_secs(1 << 40));
    let lock = File::open(root.join(".lock")).unwrap();
    let (mut told, tell) = UnixStream::pair().unwrap();
    let (mut release, released) = UnixStream::pair().unwrap();
    std::thread::scope(|scope| {
        let child = scope.spawn(move || {
            let (tell_fd, released_fd) = (tell.as_raw_fd(), released.as_raw_fd());
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exit 0"]);
            // SAFETY: the hook only calls `write`, `clock_gettime`, `poll`
            // and `read`, which are safe to call between `fork` and `exec`.
            unsafe {
                command.pre_exec(move || {
                    // Tell the test that we have been forked, then wait for
                    // it to let us go on.
                    libc::write(tell_fd, b"!".as_ptr().cast(), 1);
                    let give_up = Instant::now() + AT_MOST;
                    let mut wait = libc::pollfd {
                        fd: released_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    while let Some(left) = give_up.checked_duration_since(Instant::now()) {
                        let left = left.as_millis().min(i32::MAX as u128) as libc::c_int;
                        if libc::poll(&mut wait, 1, left) == 1
                            && libc::read(released_fd, [0u8].as_mut_ptr().cast(), 1) == 1
                        {
                            return Ok(());
                        }
                    }
                    // The test never let us go on. If we ran `exec` now, that
                    // would close our copy of the lock file, and the test
                    // could pass because of that. This error fails the test.
                    Err(std::io::Error::from_raw_os_error(libc::ETIMEDOUT))
                });
            }
            borzoi_spawn::status_serialised(&mut command).unwrap();
            drop((tell, released));
        });
        told.set_read_timeout(Some(AT_MOST)).unwrap();
        let forked = matches!(told.read(&mut [0]), Ok(1));
        let held_while_open = lock.try_lock().is_err();
        drop(store);
        let freed = lock.try_lock();
        // This fails only if the child was never forked, which is asserted
        // below.
        let _ = release.write_all(b"!");
        child.join().unwrap();
        assert!(forked, "the child wasn't forked within {AT_MOST:?}");
        assert!(held_while_open, "the store didn't hold its lock while open");
        if let Err(e) = freed {
            panic!("the store's lock was still held after the store was dropped: {e}");
        }
    });
}
