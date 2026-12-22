//! [`crate::common::with_subscriber`]: scopes on different threads overlap,
//! and each still sees every event and span of its own thread.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, mpsc};
use std::thread;

use crate::common::with_subscriber;

/// Counts what this thread's scope is told of: events, and spans opened.
#[derive(Clone, Default)]
struct Counter {
    events: Arc<AtomicUsize>,
    spans: Arc<AtomicUsize>,
}

impl tracing::Subscriber for Counter {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        let n = self.spans.fetch_add(1, Ordering::SeqCst);
        tracing::span::Id::from_u64(n as u64 + 1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        self.events.fetch_add(1, Ordering::SeqCst);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// A scope entered while another thread's scope is live runs at once: B's
/// message reaches A while A is still inside its own scope.
#[test]
fn a_scope_does_not_wait_for_another_threads_scope_to_end() {
    let (to_a, from_b) = mpsc::channel::<()>();
    let (a_inside, wait_a_inside) = mpsc::channel::<()>();
    let bound = borzoi_spawn::default_timeout();
    let a = thread::spawn(move || {
        with_subscriber(Counter::default(), || {
            a_inside.send(()).unwrap();
            from_b.recv_timeout(bound)
        })
    });
    wait_a_inside
        .recv_timeout(bound)
        .expect("A enters its scope");
    let b = thread::spawn(move || {
        with_subscriber(Counter::default(), || {
            // A's receiver may have given up already; the assertion on A's
            // result reports that.
            let _ = to_a.send(());
        })
    });
    let heard = a.join().expect("A ends");
    b.join().expect("B ends");
    heard.unwrap_or_else(|e| {
        panic!("B's scope did not start within {bound:?} while A's was live: {e}")
    });
}

/// Distinct callsites, one per argument: each expansion of `info!` and
/// `info_span!` is its own `static`, so the first use of each in this binary
/// registers it.
macro_rules! probes {
    ($($n:literal)*) => {
        [$(
            (|| {
                let _s = tracing::info_span!("subscriber_scopes.probe", n = $n).entered();
                tracing::info!(n = $n, "subscriber_scopes.probe");
            }) as fn(),
        )*]
    };
}

/// A callsite whose first use is on a thread with no scope, while one scope
/// is live on another thread, still reaches that scope. With that scope the
/// only dispatcher `tracing` knows of, the first use computes the callsite's
/// interest from the using thread's own default; the global subscriber
/// [`crate::common::with_subscriber`] installs keeps that from being `never`.
#[test]
fn a_callsite_first_used_outside_any_scope_reaches_a_live_scope() {
    static PROBE: fn() = probes!(0)[0];
    let bound = borzoi_spawn::default_timeout();
    let (inside, wait_inside) = mpsc::channel::<()>();
    let (used, wait_used) = mpsc::channel::<()>();
    let counter = Counter::default();
    let seen = counter.clone();
    let scoped = thread::spawn(move || {
        with_subscriber(counter, || {
            inside.send(()).unwrap();
            wait_used.recv_timeout(bound).expect("the probe is used");
            PROBE();
        })
    });
    wait_inside.recv_timeout(bound).expect("the scope starts");
    PROBE();
    used.send(()).unwrap();
    scoped.join().expect("the scoped thread ends");
    assert_eq!(
        (
            seen.events.load(Ordering::SeqCst),
            seen.spans.load(Ordering::SeqCst)
        ),
        (1, 1),
        "the scope's own event and span"
    );
}

/// Several scopes on different threads, entering and leaving at staggered
/// points while the others hit callsites no thread has hit before. Every
/// scope sees each of its own thread's events and spans exactly once. A
/// thread outside any scope hits each callsite first in half the rounds, so
/// a callsite registered from a thread with no subscriber is covered too.
#[test]
fn overlapping_scopes_each_see_all_their_own_events() {
    const THREADS: usize = 4;
    const ROUNDS: usize = 8;
    static PROBES: [fn(); THREADS * ROUNDS] = probes!(
        0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15
        16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31
    );
    // Every scoped thread, plus the one that sometimes hits a callsite first.
    let barrier = Arc::new(Barrier::new(THREADS + 1));
    let bystander = {
        let barrier = Arc::clone(&barrier);
        thread::spawn(move || {
            for round in 0..ROUNDS {
                barrier.wait();
                if round % 2 == 0 {
                    for t in 0..THREADS {
                        PROBES[t * ROUNDS + round]();
                    }
                }
                barrier.wait();
                barrier.wait();
            }
        })
    };
    let scoped: Vec<_> = (0..THREADS)
        .map(|t| {
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let mut failures = Vec::new();
                for round in 0..ROUNDS {
                    let counter = Counter::default();
                    let seen = counter.clone();
                    barrier.wait();
                    // The bystander's first hits are over before any scope
                    // in this round starts.
                    barrier.wait();
                    with_subscriber(counter, || {
                        // Staggered: some threads register while others have
                        // already hit their callsite, or are leaving.
                        for _ in 0..(t + round) % THREADS {
                            thread::yield_now();
                        }
                        PROBES[t * ROUNDS + round]();
                    });
                    barrier.wait();
                    let events = seen.events.load(Ordering::SeqCst);
                    let spans = seen.spans.load(Ordering::SeqCst);
                    if (events, spans) != (1, 1) {
                        failures.push(format!(
                            "thread {t}, round {round}: {events} events and {spans} spans"
                        ));
                    }
                }
                failures
            })
        })
        .collect();
    let failures: Vec<String> = scoped
        .into_iter()
        .flat_map(|h| h.join().expect("scoped thread ends"))
        .collect();
    bystander.join().expect("bystander ends");
    assert!(
        failures.is_empty(),
        "scopes missed their own events:\n{}",
        failures.join("\n")
    );
}
