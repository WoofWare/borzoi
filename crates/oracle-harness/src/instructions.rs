//! Measure how much work a test case does, by counting CPU instructions or by
//! the CPU time of its thread ([`thread_cpu_time`]).
//!
//! For example, to check whether doubling the input roughly doubles the
//! work, measure the change in [`process_instructions`] for each input.
//! On a busy machine, elapsed time can change considerably even when the
//! instruction count stays much the same. Allow some variation for kernel
//! work such as page faults.
//!
//! The count includes every thread. Run the case alone in a child process
//! with [`crate::stack_probe::run_case`] so that other tests don't contribute.

/// The CPU time that the calling thread has used. Time in which other threads
/// or processes ran doesn't count, so this is steadier on a busy machine than
/// elapsed time. It still varies with what they do to the caches, so compare
/// two measurements only by a factor that is well apart from the expected one.
pub fn thread_cpu_time() -> std::time::Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a writable `timespec`, which is what the call writes.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(rc, 0, "the thread's CPU clock can be read");
    std::time::Duration::new(
        u64::try_from(time.tv_sec).expect("a time since the thread started"),
        u32::try_from(time.tv_nsec).expect("less than a second"),
    )
}

/// Returns the number of instructions this process has completed since
/// startup, including instructions in kernel mode. Returns `None` if the
/// system call fails or the machine doesn't provide a count.
#[cfg(target_os = "macos")]
pub fn process_instructions() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    let pid = i32::try_from(std::process::id()).expect("a pid fits an i32");
    // SAFETY: `info` is a writable `rusage_info_v4`, which is what
    // `RUSAGE_INFO_V4` asks the call to write, and all it writes.
    let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast()) };
    // SAFETY: every field is an integer or an array of them, for which all
    // zero bits (or what the call wrote) are a valid value.
    let info = unsafe { info.assume_init() };
    checked_instruction_count(rc, info.ri_instructions)
}

/// Treat a failed call or a zero count as a missing measurement.
#[cfg(target_os = "macos")]
fn checked_instruction_count(rc: i32, count: u64) -> Option<u64> {
    // The process has already executed instructions. A zero count
    // means the counter is unavailable, as on some virtual machines.
    Some(count).filter(|&count| rc == 0 && count > 0)
}

/// Returns `None` on platforms other than macOS.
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

    /// A missing counter must not make every test report zero work.
    #[test]
    fn zero_counts_and_failed_calls_report_no_measurement() {
        assert_eq!(checked_instruction_count(0, 0), None);
        assert_eq!(checked_instruction_count(0, 7), Some(7));
        assert_eq!(checked_instruction_count(-1, 7), None);
    }

    const VAR: &str = "BORZOI_INSTRUCTIONS_SELF_TEST";
    const CHILD: &str = "instructions::tests::child";

    /// Measure both loops and a sleep in a process with no other tests.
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

    /// Ten times as many iterations should take about ten times as many
    /// instructions. Sleeping should add very few.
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
