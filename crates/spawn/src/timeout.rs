//! Read the default timeout for child processes from the environment.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::time::Duration;

/// The variable that overrides [`default_timeout`].
const VARIABLE: &str = "BORZOI_CHILD_TIMEOUT_SECS";

/// Default timeout when [`VARIABLE`] is unset.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// Returns the default timeout for [`crate::BoundedCommand`].
/// Set `BORZOI_CHILD_TIMEOUT_SECS` to a whole number of seconds to
/// override the default of 120 seconds. For example, use `300` for
/// a five-minute timeout on a busy machine.
///
/// # Panics
///
/// Panics if the value fails to parse as a `u64`. Write `30` for
/// thirty seconds. A value such as `30s` causes a panic.
pub fn default_timeout() -> Duration {
    let raw = std::env::var_os(VARIABLE);
    match parse_timeout(raw.as_deref()) {
        Ok(bound) => bound,
        Err(e) => panic!("{e}"),
    }
}

/// The invalid value of [`VARIABLE`].
#[derive(Debug, PartialEq)]
struct InvalidTimeout(OsString);

impl fmt::Display for InvalidTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{VARIABLE} is {:?}. Set it to a whole number of seconds or \
             unset it to use the default of {} seconds.",
            self.0,
            DEFAULT_TIMEOUT.as_secs()
        )
    }
}

/// Parses a timeout in seconds. Pass `None` for the default.
fn parse_timeout(raw: Option<&OsStr>) -> Result<Duration, InvalidTimeout> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_TIMEOUT);
    };
    raw.to_str()
        .and_then(|s| s.parse().ok())
        .map(Duration::from_secs)
        .ok_or_else(|| InvalidTimeout(raw.to_owned()))
}

#[cfg(test)]
mod tests;
