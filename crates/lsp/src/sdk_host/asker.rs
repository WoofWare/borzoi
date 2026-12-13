//! [`HostfxrAsker`]: a hostfxr helper, and the resident accelerator that asks
//! in it, as SDK discovery's cross-check (#1455) asks: at the commit site
//! (`crate::sdk_discovery`), and again in every generation that validates an
//! evaluation that committed through an answer
//! (`crate::read_checks::ReadChecks`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use borzoi_msbuild::observed::HostfxrResolved;

use super::{HostfxrAnswer, HostfxrPath, ResultKey};

/// A hostfxr helper (`ask_hostfxr`'s `helper`: a binary of this build that
/// dispatches the helper's and the server's subcommands to
/// `hostfxr_helper.rs`), with the resident accelerator every clone shares
/// (`ResidentHostfxr`), and a count of the asks made through it.
///
/// The accelerator returns a server's answer or the fresh helper's, each the
/// fresh helper's (its module docs), so which clone asks, and whether the
/// server is warm, changes no answer: two askers compare equal when they
/// name the same helper.
#[derive(Clone)]
pub struct HostfxrAsker {
    helper: PathBuf,
    #[cfg(unix)]
    resident: Arc<Mutex<super::ResidentHostfxr>>,
    asks: Arc<AtomicU64>,
}

impl HostfxrAsker {
    /// An asker in `helper`, whose server is not spawned until the first ask.
    pub fn new(helper: PathBuf) -> Self {
        HostfxrAsker {
            #[cfg(unix)]
            resident: Arc::new(Mutex::new(super::ResidentHostfxr::new(helper.clone()))),
            helper,
            asks: Arc::default(),
        }
    }

    /// The helper it asks in.
    pub fn helper(&self) -> &Path {
        &self.helper
    }

    /// What `library`'s `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`
    /// handed back, as an SDK resolver reads it (`resolved`); or `None`
    /// where no answer came, the reason logged.
    pub fn ask(
        &self,
        library: &HostfxrPath,
        exe_dir: &HostfxrPath,
        working_dir: &HostfxrPath,
    ) -> Option<HostfxrResolved> {
        self.asks.fetch_add(1, Ordering::Relaxed);
        #[cfg(unix)]
        let answer = self
            .resident
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ask(library, exe_dir, working_dir);
        #[cfg(not(unix))]
        let answer = super::ask_hostfxr(&self.helper, library, exe_dir, working_dir);
        match answer {
            Ok(answer) => Some(resolved(&answer)),
            Err(why) => {
                crate::log_warn!(
                    "hostfxr gave no answer",
                    library = library.as_c_str().to_string_lossy(),
                    reason = why
                );
                None
            }
        }
    }

    /// How many asks have been made through this asker and its clones.
    pub fn asks(&self) -> u64 {
        self.asks.load(Ordering::Relaxed)
    }

    /// How many servers the shared accelerator has spawned.
    #[cfg(unix)]
    pub fn spawns(&self) -> usize {
        self.resident
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .spawns()
    }

    /// How many asks the shared accelerator answered with a fresh helper.
    #[cfg(unix)]
    pub fn fallbacks(&self) -> usize {
        self.resident
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .fallbacks()
    }

    /// How many asks the shared accelerator's server answered in its own
    /// process, not in a fork ([`super::answered_in_server`]).
    #[cfg(unix)]
    pub fn answered_in_server(&self) -> usize {
        self.resident
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .answered_in_server()
    }
}

impl PartialEq for HostfxrAsker {
    fn eq(&self, other: &Self) -> bool {
        self.helper == other.helper
    }
}

impl Eq for HostfxrAsker {}

impl std::fmt::Debug for HostfxrAsker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostfxrAsker")
            .field("helper", &self.helper)
            .finish_non_exhaustive()
    }
}

/// What an SDK resolver reads of `answer`: its return code, and the values
/// of `resolved_sdk_dir`, in order.
fn resolved(answer: &HostfxrAnswer) -> HostfxrResolved {
    HostfxrResolved {
        returned: answer.returned,
        resolved_sdk_dirs: answer
            .values
            .iter()
            .filter(|(key, _)| *key == ResultKey::ResolvedSdkDir)
            .map(|(_, value)| value.clone())
            .collect(),
    }
}
