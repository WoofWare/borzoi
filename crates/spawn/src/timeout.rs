//! The bound on one child interaction, and how `BORZOI_CHILD_TIMEOUT_SECS`
//! sets it.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::time::Duration;

/// The variable that overrides [`default_timeout`].
const VARIABLE: &str = "BORZOI_CHILD_TIMEOUT_SECS";

/// The bound when [`VARIABLE`] is unset.
const UNSET: Duration = Duration::from_secs(120);

/// Default budget for one child interaction.
///
/// Overridable via `BORZOI_CHILD_TIMEOUT_SECS` for slow or heavily loaded
/// machines (several test suites in sibling worktrees at once will do it).
/// Deliberately enormous relative to a healthy interaction — a warm per-snippet
/// FCS parse is milliseconds, a cold start paying JIT + FCS init is a few seconds.
/// This is not a latency policy; it is the line past which we conclude the child is
/// never going to answer.
///
/// # Panics
///
/// If `BORZOI_CHILD_TIMEOUT_SECS` is set to anything but a whole number of
/// seconds: the bound it asks for is not one this can honour, and the default
/// in its place would be a bound nobody chose.
pub fn default_timeout() -> Duration {
    let raw = std::env::var_os(VARIABLE);
    match read(raw.as_deref()) {
        Ok(bound) => bound,
        Err(e) => panic!("{e}"),
    }
}

/// A value of [`VARIABLE`] that is not a whole number of seconds.
#[derive(Debug, PartialEq)]
struct Unreadable(OsString);

impl fmt::Display for Unreadable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{VARIABLE} is {:?}, which is not a whole number of seconds; \
             unset it for the default of {} s",
            self.0,
            UNSET.as_secs()
        )
    }
}

/// The bound `raw`, the value of [`VARIABLE`] (`None` when it is unset),
/// asks for.
fn read(raw: Option<&OsStr>) -> Result<Duration, Unreadable> {
    let Some(raw) = raw else {
        return Ok(UNSET);
    };
    raw.to_str()
        .and_then(|s| s.parse().ok())
        .map(Duration::from_secs)
        .ok_or_else(|| Unreadable(raw.to_owned()))
}

#[cfg(test)]
mod tests;
