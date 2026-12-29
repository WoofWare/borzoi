//! Check that suppressing an expected panic on one thread leaves failures
//! on other test threads visible.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};

use borzoi_oracle_harness::panic_silence::{
    catch_unwind_silent, panic_is_silenced_here, panics_printed_here, silence_panics_here,
    take_silenced_panic,
};

/// Run overlapping guards on different threads and check each thread
/// independently.
#[test]
fn silence_does_not_leak_across_threads() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 200;

    // The silencers and the observer start together, to overlap the silent
    // regions. Only they are parties: a `Barrier` is reusable, so having the main
    // thread wait too would leave it blocked for a second cohort that never comes.
    let barrier = Arc::new(Barrier::new(THREADS + 1));
    // Set if the observer ever finds itself silenced by someone else's region.
    let leaked = Arc::new(AtomicBool::new(false));

    let silencers: Vec<_> = (0..THREADS)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..ROUNDS {
                    let caught = catch_unwind_silent(|| panic!("expected, and silenced"));
                    assert!(caught.is_err(), "the panic should still be *caught*");
                    assert!(
                        !panic_is_silenced_here(),
                        "the silent region must not outlive the call that opened it"
                    );
                }
            })
        })
        .collect();

    // …while this thread — which never opens a silent region — checks that its own
    // panics would still print, throughout.
    let observer = {
        let barrier = Arc::clone(&barrier);
        let leaked = Arc::clone(&leaked);
        std::thread::spawn(move || {
            barrier.wait();
            for _ in 0..ROUNDS * THREADS {
                if panic_is_silenced_here() {
                    leaked.store(true, Ordering::Relaxed);
                }
                std::hint::spin_loop();
            }
        })
    };

    for t in silencers {
        t.join().expect("silencer thread panicked");
    }
    observer.join().expect("observer thread panicked");

    assert!(
        !leaked.load(Ordering::Relaxed),
        "a concurrent silent region silenced an unrelated thread — a real test \
         failure's panic message would have been swallowed"
    );
}

/// A panic must release the guard as the stack unwinds.
#[test]
fn silence_is_released_after_a_panic() {
    assert!(!panic_is_silenced_here());
    let caught = catch_unwind_silent(|| panic!("boom"));
    assert!(caught.is_err());
    assert!(
        !panic_is_silenced_here(),
        "a panic inside the silent region left the region open"
    );
}

/// Dropping the guard for one file must leave the guard for the whole loop active.
#[test]
fn dropping_an_inner_guard_keeps_the_outer_guard_active() {
    let outer = silence_panics_here();
    assert!(panic_is_silenced_here());

    let caught = catch_unwind_silent(|| panic!("inner"));
    assert!(caught.is_err());
    assert!(
        panic_is_silenced_here(),
        "the inner region closing un-silenced the outer one — a flag, not a depth"
    );

    drop(outer);
    assert!(!panic_is_silenced_here());
}

/// A test can print a short summary using the captured message and location.
#[test]
fn a_silenced_panic_is_captured_for_the_caller() {
    // Nothing was silenced on this thread yet.
    assert!(take_silenced_panic().is_none());

    let caught = catch_unwind_silent(|| panic!("the parser fell over"));
    assert!(caught.is_err());

    let p = take_silenced_panic().expect("the silenced panic should have been captured");
    assert_eq!(p.message, "the parser fell over");
    assert!(
        p.location.contains("panic_silence.rs"),
        "expected the panic site, got {:?}",
        p.location
    );

    // Taking it clears it, so the next caller can't misattribute a stale panic.
    assert!(take_silenced_panic().is_none());
}

/// Check that the printing hook actually runs outside a silent region.
/// Read each counter on the thread that raised the panic.
#[test]
fn an_unsilenced_panic_still_reaches_the_printing_hook() {
    // A panic inside a silent region must not reach the printing hook…
    let printed = std::thread::scope(|s| {
        s.spawn(|| {
            let before = panics_printed_here();
            let caught = catch_unwind_silent(|| panic!("silenced"));
            assert!(caught.is_err(), "the panic should still be caught");
            panics_printed_here() - before
        })
        .join()
        .expect("silencing thread panicked")
    });
    assert_eq!(
        printed, 0,
        "a panic inside a silent region was printed anyway"
    );

    // …and a panic outside one must.
    let printed = std::thread::scope(|s| {
        s.spawn(|| {
            let before = panics_printed_here();
            let caught = std::panic::catch_unwind(|| panic!("printed"));
            assert!(caught.is_err());
            panics_printed_here() - before
        })
        .join()
        .expect("printing thread panicked")
    });
    assert_eq!(
        printed, 1,
        "a panic outside any silent region never reached the printing hook — a \
         genuine failure's message would have been swallowed"
    );
}
