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
    let mut buffer = [0u64; 64];
    let pid = i32::try_from(std::process::id()).expect("a pid fits an i32");
    // SAFETY: `buffer` is writable and larger than `rusage_info_v4` (37
    // words), which is all the call writes.
    let rc = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V4, buffer.as_mut_ptr()) };
    instructions_of(rc, &buffer)
}

/// The instruction count in a `proc_pid_rusage` result: `rc` its return code,
/// `buffer` the `rusage_info_v4` it wrote. A running process has retired
/// instructions, so a count of zero says the kernel did not count them (a
/// machine without the hardware counters, such as some virtual machines),
/// and is `None`.
#[cfg(target_os = "macos")]
fn instructions_of(rc: i32, buffer: &[u64; 64]) -> Option<u64> {
    /// `ri_instructions`'s index among the `u64`s after the UUID.
    const RI_INSTRUCTIONS: usize = 29;
    Some(buffer[2 + RI_INSTRUCTIONS]).filter(|&count| rc == 0 && count > 0)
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

    fn instructions_in<T>(f: impl FnOnce() -> T) -> u64 {
        let before = process_instructions().expect("macOS counts instructions");
        std::hint::black_box(f());
        process_instructions().expect("macOS counts instructions") - before
    }

    /// A result whose instruction count is zero, or whose call failed, is no
    /// count: a walk measured by it would retire nothing at every length and
    /// pass any bound.
    #[test]
    fn a_zero_or_failed_count_is_no_count() {
        let mut buffer = [0u64; 64];
        assert_eq!(instructions_of(0, &buffer), None);
        buffer[2 + 29] = 7;
        assert_eq!(instructions_of(0, &buffer), Some(7));
        assert_eq!(instructions_of(-1, &buffer), None);
    }

    const VAR: &str = "BORZOI_INSTRUCTIONS_SELF_TEST";
    const CHILD: &str = "instructions::tests::child";

    /// Child entry: count a million steps of the loop, ten million, and a
    /// sleep, alone in this process, so no other test's work is counted.
    #[test]
    #[ignore = "child-process entry for the instructions self-test"]
    fn child() {
        if crate::stack_probe::requested_case(VAR).is_none() {
            return;
        }
        let short = instructions_in(|| spin(1_000_000));
        let long = instructions_in(|| spin(10_000_000));
        let asleep = instructions_in(|| std::thread::sleep(std::time::Duration::from_millis(200)));
        crate::stack_probe::report(&format!("{short} {long} {asleep}"));
    }

    /// The counter reads retired instructions, not time: ten times the loop
    /// retires about ten times as many, a million steps retire at least a
    /// million, and a fifth of a second asleep retires next to nothing.
    #[test]
    fn the_count_grows_with_the_work_and_not_with_time() {
        let facts = match crate::stack_probe::run_case(CHILD, VAR, "count") {
            crate::stack_probe::Outcome::Survived(facts) => facts,
            crate::stack_probe::Outcome::Overflowed => panic!("the self-test overflowed"),
        };
        let counts: Vec<u64> = facts
            .split(' ')
            .map(|count| count.parse().expect("an instruction count"))
            .collect();
        let [short, long, asleep] = counts[..] else {
            panic!("three counts: {facts:?}");
        };
        assert!(short >= 1_000_000, "a million steps retired {short}");
        let ratio = long as f64 / short as f64;
        assert!(
            (8.0..12.0).contains(&ratio),
            "ten times the steps retired {ratio:.2}x the instructions ({short} -> {long})"
        );
        assert!(
            asleep < short / 10,
            "200 ms asleep retired {asleep} instructions, a million steps {short}"
        );
    }
}
