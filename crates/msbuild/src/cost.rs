//! Count work during project evaluation so tests can check how it grows
//! with input size. Counting operations keeps the tests independent of
//! machine load.
//!
//! Use `test_support::count_walk_costs` to measure work on the current thread.
//! Each counter covers just the operation it names. A test that bounds the
//! number of comparisons cannot detect extra scans elsewhere.

/// Operations counted during a project evaluation.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalkCosts {
    /// Number of `<When>` conditions checked to rule out branches.
    pub arm_gate_decisions: u64,
    /// Number of comparisons made while looking for a repeated parameter name.
    pub name_comparisons: u64,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static COSTS: std::cell::Cell<WalkCosts> = const {
        std::cell::Cell::new(WalkCosts {
            arm_gate_decisions: 0,
            name_comparisons: 0,
        })
    };
}

/// Update this thread's counters in tests and builds with `test-support`.
#[cfg_attr(not(any(test, feature = "test-support")), allow(unused_variables))]
pub(crate) fn count(add: impl FnOnce(&mut WalkCosts)) {
    #[cfg(any(test, feature = "test-support"))]
    COSTS.with(|costs| {
        let mut held = costs.get();
        add(&mut held);
        costs.set(held);
    });
}

/// Return this thread's counts and reset them to zero.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn take() -> WalkCosts {
    COSTS.with(|costs| costs.replace(WalkCosts::default()))
}
