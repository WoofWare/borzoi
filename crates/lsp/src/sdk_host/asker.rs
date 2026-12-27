//! [`HostfxrAsker`]: a hostfxr helper, and the resident accelerator that asks
//! in it, as SDK discovery's cross-check (#1455) asks: at the commit site
//! (`crate::sdk_discovery`), and again in every generation that validates an
//! evaluation that committed through an answer
//! (`crate::read_checks::ReadChecks`).

use std::cell::Cell;
#[cfg(unix)]
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use borzoi_msbuild::observed::HostfxrResolved;

use super::{HostfxrAnswer, HostfxrPath, ResultKey};

/// The longest one ask waits before it gives no answer: its budget
/// ([`super::SERVER_ASK`]), which the resident server's response and the
/// fresh helper it falls back to share. Starting that helper, and the kill
/// and reap of whichever child runs when the budget ends (#1462), are
/// outside it. `may_ask` keeps every path hostfxr opens
/// (the library, and the first `global.json` on the walk) to regular files
/// immediately before the ask, so what can stall is a file replaced by a
/// FIFO between that check and hostfxr's open, which an open waits on; the
/// ask then declines.
///
/// No ask waits for another: a [`HostfxrAsker`] is not `Send`, so its
/// clones, and the accelerator they share, stay on the thread that made it,
/// which asks one question at a time. The bound is therefore each ask's own.
#[cfg(unix)]
pub const ASK_STALL_BOUND: std::time::Duration = super::SERVER_ASK;

#[cfg(unix)]
const _: () = assert!(ASK_STALL_BOUND.as_secs() == 10);

/// What a path names, following symbolic links, as [`may_ask`] reads it.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
enum Named {
    /// A regular file.
    Regular,
    /// Nothing: the path, or a link on it, is absent.
    Absent,
    /// Anything else (a directory, a FIFO, a device), or a failure to say.
    Other(String),
}

/// Whether hostfxr may be asked about `working_dir` with the library at
/// `library` without opening anything but a regular file: `library` names a
/// regular file, and on the walk up from `working_dir` the first
/// `global.json` that exists is one (`hostfxr_resolve_sdk2` opens the first
/// it finds). Opening a FIFO waits for a writer, so a `global.json` or a
/// library that is one would stall the ask until its deadline; such a
/// question is not asked. `named` says what a path names.
#[cfg(unix)]
fn may_ask(
    named: impl Fn(&Path) -> Named,
    library: &Path,
    working_dir: &Path,
) -> Result<(), String> {
    match named(library) {
        Named::Regular => {}
        other => {
            return Err(format!(
                "{} is no regular file: {other:?}",
                library.display()
            ));
        }
    }
    for dir in working_dir.ancestors() {
        let global_json = dir.join("global.json");
        match named(&global_json) {
            Named::Absent => {}
            Named::Regular => return Ok(()),
            other => {
                return Err(format!(
                    "{} is no regular file: {other:?}",
                    global_json.display()
                ));
            }
        }
    }
    Ok(())
}

/// What `path` names now, following links, unobserved: the precondition the
/// asker establishes immediately before each ask.
#[cfg(unix)]
fn named_now(path: &Path) -> Named {
    match crate::observed::Unobserved::SdkHost.metadata(path) {
        Ok(metadata) if metadata.is_file() => Named::Regular,
        Ok(metadata) => Named::Other(format!("{:?}", metadata.file_type())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Named::Absent,
        Err(error) => Named::Other(error.to_string()),
    }
}

/// A hostfxr helper (`ask_hostfxr`'s `helper`: a binary of this build that
/// dispatches the helper's and the server's subcommands to
/// `hostfxr_helper.rs`), with the resident accelerator every clone shares
/// (`ResidentHostfxr`), and a count of the asks made through it.
///
/// Every answer the accelerator returns is the fresh helper's (its module
/// docs), so which clone asks, and whether the server is warm, changes no
/// answer it gives: two askers compare equal when they name the same helper.
/// Whether an answer comes at all can depend on both, as a server spawned
/// cold spends part of the ask's one budget ([`super::SERVER_ASK`]), and
/// where the budget is spent there is none.
///
/// It is not `Send`, so an ask never waits on another thread's
/// ([`ASK_STALL_BOUND`]); a thread that needs one makes its own from the
/// helper's path.
///
/// ```compile_fail,E0277
/// fn send<T: Send>() {}
/// send::<borzoi::sdk_host::HostfxrAsker>();
/// ```
#[derive(Clone)]
pub struct HostfxrAsker {
    helper: PathBuf,
    #[cfg(unix)]
    resident: Rc<RefCell<super::ResidentHostfxr>>,
    asks: Rc<Cell<u64>>,
}

impl HostfxrAsker {
    /// An asker in `helper`, whose server is not spawned until the first ask.
    pub fn new(helper: PathBuf) -> Self {
        HostfxrAsker {
            #[cfg(unix)]
            resident: Rc::new(RefCell::new(super::ResidentHostfxr::new(helper.clone()))),
            helper,
            asks: Rc::default(),
        }
    }

    /// The helper it asks in.
    pub fn helper(&self) -> &Path {
        &self.helper
    }

    /// What `library`'s `hostfxr_resolve_sdk2(exe_dir, working_dir, 0)`
    /// handed back, as an SDK resolver reads it (`resolved`); or `None`
    /// where no answer came, the reason logged. It is asked only where
    /// `may_ask` holds of the paths as they are immediately before; where
    /// it does not, there is no answer.
    pub fn ask(
        &self,
        library: &HostfxrPath,
        exe_dir: &HostfxrPath,
        working_dir: &HostfxrPath,
    ) -> Option<HostfxrResolved> {
        #[cfg(not(unix))]
        {
            let _ = (library, exe_dir, working_dir);
            crate::log_warn!(
                "hostfxr is not asked",
                reason =
                    "hostfxr takes UTF-16 strings here, which the helper does not pass (#1305)"
            );
            None
        }
        #[cfg(unix)]
        self.ask_on_unix(library, exe_dir, working_dir)
    }

    /// [`Self::ask`], on Unix.
    #[cfg(unix)]
    fn ask_on_unix(
        &self,
        library: &HostfxrPath,
        exe_dir: &HostfxrPath,
        working_dir: &HostfxrPath,
    ) -> Option<HostfxrResolved> {
        if let Err(why) = may_ask(
            named_now,
            Path::new(library.as_os_str()),
            Path::new(working_dir.as_os_str()),
        ) {
            crate::log_warn!("hostfxr is not asked", reason = why);
            return None;
        }
        self.asks.set(self.asks.get() + 1);
        let answer = self
            .resident
            .borrow_mut()
            .ask(library, exe_dir, working_dir);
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

    /// A watch event has arrived: no later answer comes from a server started
    /// before it for a library on a mount that is not known, as `known` says
    /// of the library's path and the device it was on
    /// (`ResidentHostfxr::event`).
    ///
    /// No ask of this asker or a clone is running, so no server is still
    /// starting: they are all on the calling thread, which an ask keeps until
    /// it is answered.
    pub(crate) fn event(&self, known: impl FnOnce(&Path, u64) -> bool) {
        #[cfg(unix)]
        self.resident.borrow_mut().event(known);
        #[cfg(not(unix))]
        let _ = known;
    }

    /// How many asks have been made through this asker and its clones.
    pub fn asks(&self) -> u64 {
        self.asks.get()
    }

    /// Its asks and its server's in-process answers so far, together.
    pub fn counts(&self) -> crate::observed::HostfxrCounts {
        crate::observed::HostfxrCounts {
            asks: self.asks(),
            #[cfg(unix)]
            answered_in_server: self.answered_in_server() as u64,
            #[cfg(not(unix))]
            answered_in_server: 0,
        }
    }

    /// How many servers the shared accelerator has spawned.
    #[cfg(unix)]
    pub fn spawns(&self) -> usize {
        self.resident.borrow().spawns()
    }

    /// How many asks the shared accelerator put to a fresh helper, answered
    /// or not.
    #[cfg(unix)]
    pub fn fallbacks(&self) -> usize {
        self.resident.borrow().fallbacks()
    }

    /// How many asks the shared accelerator's server answered in its own
    /// process, not in a fork ([`super::answered_in_server`]).
    #[cfg(unix)]
    pub fn answered_in_server(&self) -> usize {
        self.resident.borrow().answered_in_server()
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

#[cfg(all(test, unix))]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use super::{Named, may_ask};

    /// [`may_ask`] over a file system that is `entries` (absent elsewhere).
    fn asks(entries: &[(&str, Named)]) -> bool {
        let entries: HashMap<PathBuf, Named> = entries
            .iter()
            .map(|(path, named)| (PathBuf::from(path), named.clone()))
            .collect();
        let named = |path: &Path| entries.get(path).cloned().unwrap_or(Named::Absent);
        may_ask(named, Path::new("/r/libhostfxr"), Path::new("/w/a/b")).is_ok()
    }

    /// The library must be a regular file, and so must the first
    /// `global.json` that exists on the walk up from the working directory;
    /// one past it, or one absent, is never opened, whatever it is.
    #[test]
    fn hostfxr_is_asked_only_where_what_it_opens_is_regular() {
        let lib = ("/r/libhostfxr", Named::Regular);
        let other = || Named::Other("FIFO".to_owned());
        assert!(asks(std::slice::from_ref(&lib)), "no global.json anywhere");
        assert!(!asks(&[]), "no library");
        assert!(
            !asks(&[("/r/libhostfxr", other())]),
            "a library that is a FIFO"
        );
        assert!(asks(&[lib.clone(), ("/w/a/b/global.json", Named::Regular)]));
        assert!(!asks(&[lib.clone(), ("/w/a/b/global.json", other())]));
        assert!(
            !asks(&[lib.clone(), ("/w/global.json", other())]),
            "the first found, higher up"
        );
        assert!(
            asks(&[
                lib.clone(),
                ("/w/a/global.json", Named::Regular),
                ("/global.json", other()),
            ]),
            "one past the first found is never opened"
        );
    }

    /// Every layout of the walk up from a working directory at each depth
    /// (`/`, `/w`, `/w/a/b`: one, two and four `global.json` slots, each
    /// absent, regular or something else), with the library absent, regular
    /// or something else: hostfxr is asked exactly where the library is a
    /// regular file and the first slot, nearest first, that is not absent is
    /// regular, or there is none. The walks are spelled out here, so the
    /// root's slot is graded on its own.
    #[test]
    fn may_ask_is_the_first_existing_global_json_on_every_layout() {
        let kinds = || {
            [
                Named::Absent,
                Named::Regular,
                Named::Other("FIFO".to_owned()),
            ]
        };
        let walks: [(&str, &[&str]); 3] = [
            ("/", &["/global.json"]),
            ("/w", &["/w/global.json", "/global.json"]),
            (
                "/w/a/b",
                &[
                    "/w/a/b/global.json",
                    "/w/a/global.json",
                    "/w/global.json",
                    "/global.json",
                ],
            ),
        ];
        let mut cases = 0;
        for (working_dir, slots) in walks {
            for library in kinds() {
                for layout in 0..3usize.pow(slots.len() as u32) {
                    let states: Vec<Named> = (0..slots.len())
                        .map(|i| kinds()[layout / 3usize.pow(i as u32) % 3].clone())
                        .collect();
                    let mut entries: HashMap<PathBuf, Named> = slots
                        .iter()
                        .zip(&states)
                        .map(|(slot, state)| (PathBuf::from(slot), state.clone()))
                        .collect();
                    entries.insert(PathBuf::from("/r/libhostfxr"), library.clone());
                    let named = |path: &Path| entries.get(path).cloned().unwrap_or(Named::Absent);
                    let expected = library == Named::Regular
                        && states
                            .iter()
                            .find(|state| **state != Named::Absent)
                            .is_none_or(|first| *first == Named::Regular);
                    assert_eq!(
                        may_ask(named, Path::new("/r/libhostfxr"), Path::new(working_dir)).is_ok(),
                        expected,
                        "from {working_dir}, library {library:?}, slots {states:?}"
                    );
                    cases += 1;
                }
            }
        }
        assert_eq!(cases, 3 * (3 + 9 + 81));
    }
}
