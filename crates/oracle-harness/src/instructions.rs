//! The instructions a process has retired: the measure of a walk's work for a
//! test that holds its cost on a machine it shares.
//!
//! A clock, even the walking thread's CPU clock, reads a walk's cost as
//! however fast the core ran it, which a loaded machine moves: shared caches
//! and a sibling hyperthread slow each instruction, and a bound on the ratio
//! of two runs fails at random. How many instructions a walk retires does not
//! depend on the machine's load: a walk that does no I/O retires the same
//! count on an idle machine and a busy one, give or take the few percent the
//! kernel's own work in the process (page faults, interrupts) moves it.
//!
//! The kernel counts them per process (`proc_pid_rusage`'s `ri_instructions`),
//! not per thread, so a measured call must be the only work its process does
//! meanwhile: run it in a child copy of the test binary
//! ([`stack_probe::run_case`](crate::stack_probe::run_case)), where no other
//! test runs.

/// The instructions this process has retired since it began, user and kernel
/// mode both; `None` where the platform does not count them (only macOS
/// does).
#[cfg(target_os = "macos")]
pub fn process_instructions() -> Option<u64> {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    }
    /// `RUSAGE_INFO_V4`, whose struct is a 16-byte UUID followed by `u64`s.
    const RUSAGE_INFO_V4: i32 = 4;
    /// `ri_instructions`'s index among the `u64`s after the UUID.
    const RI_INSTRUCTIONS: usize = 29;
    let mut buffer = [0u64; 64];
    let pid = i32::try_from(std::process::id()).expect("a pid fits an i32");
    // SAFETY: `buffer` is writable and larger than `rusage_info_v4` (37
    // words), which is all the call writes.
    let rc = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V4, buffer.as_mut_ptr()) };
    (rc == 0).then(|| buffer[2 + RI_INSTRUCTIONS])
}

/// The instructions this process has retired since it began; `None` where
/// the platform does not count them (only macOS does).
#[cfg(not(target_os = "macos"))]
pub fn process_instructions() -> Option<u64> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// A loop of `n` steps that cannot be optimised away.
    fn spin(n: u64) -> u64 {
        let mut x = 0u64;
        for i in 0..n {
            x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(i));
        }
        x
    }

    fn instructions_in(n: u64) -> u64 {
        let before = process_instructions().expect("macOS counts instructions");
        std::hint::black_box(spin(n));
        process_instructions().expect("macOS counts instructions") - before
    }

    /// The counter reads retired instructions: ten times the loop retires
    /// about ten times as many, and a million steps retire at least a million.
    #[test]
    fn the_count_grows_with_the_work() {
        let short = instructions_in(1_000_000);
        let long = instructions_in(10_000_000);
        assert!(short >= 1_000_000, "a million steps retired {short}");
        let ratio = long as f64 / short as f64;
        assert!(
            (8.0..12.0).contains(&ratio),
            "ten times the steps retired {ratio:.2}x the instructions ({short} -> {long})"
        );
    }
}
