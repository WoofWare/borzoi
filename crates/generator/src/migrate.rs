//! Run a generator that was built for an older version of the protocol.
//!
//! The rest of the host only knows the newest version, which is [`VERSION`]. For
//! an older generator, each call goes through the steps between the two versions:
//! the input goes from the newest version back to the generator's own, and the
//! output comes forward again.
//!
//! "Changing a format" in this crate's AGENTS.md says how to add a step.

use crate::{Stopped, VERSION};

/// Translates messages between one version of the protocol and the next.
///
/// Both functions take and return whole messages. If a message has no
/// equivalent in the other version, they return the reason.
#[derive(Debug)]
pub struct Step {
    /// Rewrites an [`Input`](crate::Input) of the newer version as one of the older version.
    pub input: fn(&[u8]) -> Result<Vec<u8>, String>,
    /// Rewrites an [`Output`](crate::Output) of the older version as one of the newer version.
    pub output: fn(&[u8]) -> Result<Vec<u8>, String>,
}

/// `STEPS[n - 1]` is the step between versions `n` and `n + 1`. The length of the
/// array means that this crate doesn't compile if [`VERSION`] goes up without a step.
pub(crate) static STEPS: [Step; VERSION as usize - 1] = [];

/// Calls `step`, a generator that uses version `from` of the protocol.
///
/// `steps` are the steps from that version to the newest one. `input` and the
/// result are messages of the newest version.
///
/// # Errors
///
/// Returns [`Stopped::Untranslatable`] if a message has no equivalent in a version
/// that it has to go through, and otherwise whatever `step` returns.
pub fn call(
    from: u32,
    steps: &[Step],
    input: &[u8],
    step: impl FnOnce(&[u8]) -> Result<Vec<u8>, Stopped>,
) -> Result<Vec<u8>, Stopped> {
    let untranslatable = |message, from, to| {
        move |why| Stopped::Untranslatable {
            message,
            from,
            to,
            why,
        }
    };
    // Each step with the older of its two versions.
    let steps: Vec<(u32, &Step)> = (from..).zip(steps).collect();
    let mut translated = None;
    for (older, step) in steps.iter().rev() {
        let input = translated.as_deref().unwrap_or(input);
        let input = (step.input)(input).map_err(untranslatable("input", older + 1, *older))?;
        translated = Some(input);
    }
    let mut output = step(translated.as_deref().unwrap_or(input))?;
    for (older, step) in steps {
        output = (step.output)(&output).map_err(untranslatable("output", older, older + 1))?;
    }
    Ok(output)
}
