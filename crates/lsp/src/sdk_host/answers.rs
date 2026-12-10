//! The cross-check's answers, kept per install root and project directory,
//! each with the reads it stands on.
//!
//! [`record_inputs`]`(R, project_dir)` records, through an [`Observer`],
//! every file that `hostfxr_resolve_sdk2(R, W, 0)` reads to answer, where W
//! is the project directory's real path (what `getcwd` reports in it), and
//! returns the library [`choose_hostfxr`] names and W; or why not to ask.
//! It records them before [`HostfxrAnswers::answer`] asks, so a file that
//! moves after its read moves the record, and the answer is asked again.
//! The list is closed by the source of `hostfxr_resolve_sdk2` (dotnet/runtime
//! v10.0.12, `src/native/corehost`), so it is asked only of a hostfxr whose
//! version, as its `host/fxr` directory names it, is one whose resolution
//! path is that source's ([`audited_hostfxr_versions`]; each is a release
//! whose cited files are byte-identical to v10.0.12's). Another version
//! declines (#1450): hostfxr 7, for one, counts a version directory with no
//! `dotnet.dll`, a read the v10.0.12 source does not make.
//!
//! The reads:
//! - W, the project directory canonicalised;
//! - for W and each of its ancestors in turn, up to the first where one
//!   exists, what `W'/global.json` names, following links (`access(F_OK)`,
//!   `sdk_resolver::find_nearest_global_file`);
//! - that file's bytes (`json_parser_t::parse_file`);
//! - D, `R/sdk` canonicalised (`pal::fullpath`), D's listing, and for every
//!   entry `e` of D what `D/e` names (`pal::readdir_onlydirectories` keeps
//!   a directory, through any link) and what `D/e/dotnet.dll` names (the
//!   existence probes of `resolve_sdk_path_and_version` and
//!   `enumerate_sdk_paths`), each following links;
//! - `R/host/fxr`'s listing, whether each entry holds
//!   [`HOSTFXR_LIBRARY`], and the stamp of the library chosen, whose code
//!   answers.
//!
//! A `global.json` can list other search locations (`sdk.paths`), each read
//! as D is. Which ones depends on rapidjson's reading of the file, so the
//! answer is not asked where the file's bytes could spell the key `paths`
//! at all: where they hold `paths`, or a backslash (an escape could spell
//! it). The only location hostfxr then searches is R. This declines every
//! project that uses `sdk.paths`, which discovery otherwise reads (#1443).
//!
//! The order hostfxr lists D in is read too, but it decides only between
//! entries `fx_ver_t` does not order (`is_better_match` keeps the first of
//! them). Two names it parses compare alike, or each below the other, only
//! where one carries build metadata or a number past `i32` (which
//! `fx_ver_t` keeps in an `int`, or wraps through `unsigned`), and
//! discovery's pick declines wherever D lists such a name (`running_sdk_dir`
//! declines every name with a digit it does not model). So no committed pick
//! is compared with an answer the order decided, and the order is not
//! recorded.
//!
//! Not inputs: the environment (the helper's is empty; the user's is
//! #1304's), the libraries the hostfxr library loads (the genuine-hostfxr
//! precondition), and what hostfxr reads only to print an error.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use borzoi_msbuild::observed::{self, Observation, Observer, ReadCounts, ReadSet};

use super::{HOSTFXR_LIBRARY, HostfxrAnswer, ask_hostfxr, choose_hostfxr};

/// What [`record_inputs`] says to ask: the hostfxr library, and the working
/// directory (the project directory's real path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub library: PathBuf,
    pub working_dir: PathBuf,
}

/// Record, through `observer`, every file `hostfxr_resolve_sdk2(root, W, 0)`
/// reads to answer (the module's list), and return what to ask; or why not
/// to ask, where no hostfxr is chosen, the project directory does not
/// resolve, the `global.json` hostfxr reads could list `sdk.paths` or
/// cannot be read, or `realpath(root/sdk)` cannot be listed whole.
pub fn record_inputs(
    root: &Path,
    project_dir: &Path,
    observer: &Observer,
) -> Result<Question, String> {
    let library = chosen_library(root, observer)?;
    let working_dir = observed::canonicalize(observer, project_dir)
        .map_err(|failure| format!("{} does not resolve: {failure}", project_dir.display()))?;
    if let Some(global_json) = working_dir
        .ancestors()
        .map(|dir| dir.join("global.json"))
        .find(|candidate| observed::exists(observer, candidate))
    {
        let bytes = observed::read_stamped(observer, &global_json)
            .map_err(|failure| format!("{} cannot be read: {failure}", global_json.display()))?;
        if bytes.windows(b"paths".len()).any(|w| w == b"paths") || bytes.contains(&b'\\') {
            return Err(format!(
                "{} may list sdk.paths (it holds `paths` or a backslash), whose search \
                 locations the cross-check does not record",
                global_json.display()
            ));
        }
    }
    // One of hostfxr's reads here is not recorded, as no committed pick
    // depends on it: the order `readdir` lists D in, which (with no stamp of
    // D) a rename could move unseen. It decides only between names hostfxr
    // does not order, which needs one outside the spellings discovery
    // models, and discovery declines a listing holding such a name
    // (`sdk_host_answers::discovery_declines_the_names_hostfxr_ties`).
    //
    // A listing that fails, whole or of one entry, records no entry whose
    // `dotnet.dll` hostfxr may still probe by name (a directory that can be
    // searched and not read lets the exact probe of a pin through), so the
    // answer is not asked.
    if let Ok(sdk) = observed::canonicalize(observer, &root.join("sdk")) {
        let entries = observed::read_dir(observer, &sdk)
            .and_then(|entries| entries.into_iter().collect::<Result<Vec<_>, _>>())
            .map_err(|failure| format!("{} cannot be listed whole: {failure}", sdk.display()))?;
        for entry in entries {
            let _ = observed::kind(observer, &entry.path);
            let _ = observed::kind(observer, &entry.path.join("dotnet.dll"));
        }
    }
    Ok(Question {
        library,
        working_dir,
    })
}

/// The library [`choose_hostfxr`] names among `root/host/fxr`'s entries,
/// whose stamp is recorded; or why there is none.
fn chosen_library(root: &Path, observer: &Observer) -> Result<PathBuf, String> {
    let fxr = root.join("host").join("fxr");
    let entries = observed::read_dir(observer, &fxr)
        .map_err(|failure| format!("{} cannot be listed: {failure}", fxr.display()))?
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(|failure| format!("{} cannot be listed whole: {failure}", fxr.display()))?;
    let listing: Vec<(OsString, bool)> = entries
        .into_iter()
        .map(|entry| {
            let has = observed::exists(observer, &entry.path.join(HOSTFXR_LIBRARY));
            (entry.name, has)
        })
        .collect();
    let chosen = choose_hostfxr(listing.iter().map(|(name, has)| (name.as_os_str(), *has)))
        .map_err(|why| format!("{}: {why}", fxr.display()))?;
    if !audited_hostfxr_versions().any(|audited| chosen == audited) {
        return Err(format!(
            "{}'s hostfxr {} is no version whose SDK resolution is audited \
             (sdk_host/audited_hostfxr.txt, #1450)",
            root.display(),
            chosen.to_string_lossy()
        ));
    }
    let library = fxr.join(chosen).join(HOSTFXR_LIBRARY);
    observed::stamp(observer, &library)
        .map_err(|failure| format!("{} cannot be stamped: {failure}", library.display()))?;
    Ok(library)
}

/// The hostfxr versions [`record_inputs`] asks, as their `host/fxr`
/// directories name them: those whose `hostfxr_resolve_sdk2` path the
/// module's list was read from (`audited_hostfxr.txt`, which
/// `tools/hostfxr-audited-versions.sh` generates).
pub fn audited_hostfxr_versions() -> impl Iterator<Item = &'static str> {
    include_str!("audited_hostfxr.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// Whether every read in `reads` still holds ([`ReadSet::first_stale`]),
/// and the queries asking them again made: each read up to the first that
/// moved, counted by the query it is.
fn confirm(reads: &ReadSet) -> (bool, ReadCounts) {
    let mut counts = ReadCounts::default();
    for read in reads.reads() {
        match &read.observation {
            Observation::Text(_) | Observation::Prefix { .. } => counts.opens += 1,
            Observation::Kind(_) | Observation::LinkKind(_) | Observation::Stamp(_) => {
                counts.stats += 1;
            }
            Observation::Listing(_) => counts.listings += 1,
            Observation::Canonical(_) => counts.canonicalizations += 1,
        }
        if !read.still_holds() {
            return (false, counts);
        }
    }
    (true, counts)
}

/// How often [`HostfxrAnswers::answer`] answered from what it kept, and how
/// often it asked, and the queries each made: the cross-check's own I/O,
/// which no evaluation's counts include.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnswerCounts {
    /// Answers handed back from a kept answer whose reads all still held.
    pub reused: u64,
    /// Inputs recorded afresh: none kept, or a kept one's read moved.
    pub recorded: u64,
    /// Helpers run: recorded inputs that said to ask.
    pub asked: u64,
    /// The queries confirming kept answers asked: each read up to the
    /// first that moved, or all of them.
    pub confirming: ReadCounts,
    /// The queries recording inputs asked.
    pub recording: ReadCounts,
}

/// An answer, and the reads it stands on.
#[derive(Clone, Debug)]
pub struct Answered {
    pub answer: Result<HostfxrAnswer, String>,
    pub reads: ReadSet,
}

/// The cross-check's answers, kept per install root and project directory
/// with the reads [`record_inputs`] made for them.
#[derive(Debug, Default)]
pub struct HostfxrAnswers {
    kept: Mutex<HashMap<(PathBuf, PathBuf), Answered>>,
    counts: Mutex<AnswerCounts>,
}

impl HostfxrAnswers {
    /// What the hostfxr [`record_inputs`] chooses for `root` hands back for
    /// `(root, project_dir)`, asked in `helper`, or why not. A kept answer is
    /// handed back while every read it stands on still holds
    /// ([`ReadSet::first_stale`]), which is checked on every call; otherwise
    /// the inputs are recorded again, and asked again.
    ///
    /// Every answer is kept, a failed attempt (a helper that overran its
    /// deadline or could not start) among them: it holds, as a decline,
    /// until one of its reads moves or the answers are dropped with the
    /// session (#1448).
    pub fn answer(&self, helper: &Path, root: &Path, project_dir: &Path) -> Answered {
        let key = (root.to_path_buf(), project_dir.to_path_buf());
        let kept = self.lock_kept().get(&key).cloned();
        if let Some(kept) = kept {
            let (holds, confirming) = confirm(&kept.reads);
            self.count(|counts| counts.confirming = counts.confirming + confirming);
            if holds {
                self.count(|counts| counts.reused += 1);
                return kept;
            }
        }
        self.count(|counts| counts.recorded += 1);
        let observer = Observer::new();
        let answer = record_inputs(root, project_dir, &observer).and_then(|question| {
            self.count(|counts| counts.asked += 1);
            ask_hostfxr(helper, &question.library, root, &question.working_dir)
        });
        let (reads, recording) = observer.finish();
        self.count(|counts| counts.recording = counts.recording + recording);
        let answered = Answered { answer, reads };
        self.lock_kept().insert(key, answered.clone());
        answered
    }

    /// How often [`Self::answer`] has reused, recorded and asked.
    pub fn counts(&self) -> AnswerCounts {
        *self
            .counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_kept(&self) -> std::sync::MutexGuard<'_, HashMap<(PathBuf, PathBuf), Answered>> {
        self.kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn count(&self, bump: impl FnOnce(&mut AnswerCounts)) {
        bump(
            &mut self
                .counts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }
}
