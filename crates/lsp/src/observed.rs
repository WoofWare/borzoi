//! Every file-system observation the server makes
//! (`docs/incremental-lsp-plan.md`, D3).
//!
//! - **Source reads** go through [`crate::vfs::Vfs`], whose disk is a
//!   [`HostDisk`]: the `stat`s and reads here, which the `Vfs` counts per
//!   **generation**, the unit of work the dispatch loop does for one message
//!   (or one step of a `workspace/diagnostic` sweep). The `Vfs` sends each
//!   ended [`Generation`] to the log a caller attached
//!   ([`crate::vfs::Vfs::log_generations`]) and emits it as the
//!   [`GENERATION_EVENT`] `tracing` event. So "a comment keystroke opens no
//!   file" can be asserted by a test on any platform, reading the log as
//!   data, and `edit_counts` reports the same counts from the event.
//! - **MSBuild evaluations** observe through `borzoi_msbuild::observed`, which
//!   records each one's read set and counts in its `ParsedProject`; the
//!   server emits the counts as the [`EVALUATION_EVENT`] `tracing` event. The
//!   reads that prepare an evaluation (the `.fsproj` text, SDK discovery's
//!   `global.json` walk and `dotnet` probes) record into an observer of their
//!   own, and the [`crate::workspace::Workspace`] keeps all of them beside
//!   the evaluation and confirms them once per generation that reads it,
//!   counted in the generation's [`EvaluationCounts`].
//! - **The ownership walk** ([`crate::workspace::Workspace::owning_project`])
//!   lists the directories above a file through `borzoi_msbuild::observed`
//!   too, and the [`crate::workspace::Workspace`] counts its listings in the
//!   generation's [`Generation::ownership`].
//! - **Every other observation** is a method of [`Unobserved`], whose variant
//!   names the reader it belongs to and the plan stage that will route it.
//!   Those are not counted.
//!
//! The crate's `clippy.toml` bans the `std::fs` and `std::path::Path` calls
//! that observe the file system, so a new reader that skips this module is a
//! lint error. The calls here are the only ones allowed outside test code,
//! which reaches them through `host_fs` (and its integration-test twin) and
//! `held_still`.

use std::io::Read as _;
use std::path::Path;

use crate::vfs::{Disk, Nanos, Stamp};

mod directory;
pub use directory::{Calls, Directory};
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) mod mounts;

/// The name of the event [`crate::vfs::Vfs::end_generation_with`] emits, whose
/// fields are the generation's number (`generation`), its source reads'
/// [`ReadCounts`] (`opens`, `stats`), its [`EvaluationCounts`]
/// (`evaluated`, and the validation's `v_opens`, `v_stats`, `v_listings` and
/// `v_canonicalizations`), its [`Generation::ownership`] (`o_listings`,
/// `o_stats`), its parses (`parsed`, `parses_reused`), its
/// [`EnvCounts`] (`envs_built`, and the validation's `av_opens`,
/// `av_stats`, `av_listings` and `av_canonicalizations`), its
/// [`Generation::folds`] (`folded`), and its [`Generation::hostfxr`]
/// (`hostfxr_asks`, `hostfxr_in_server`).
///
/// A test reads [`crate::vfs::Vfs::log_generations`] instead. `tracing`
/// caches each callsite's interest for the whole process, and while one
/// dispatcher is registered it computes that interest from the default of
/// whichever thread reaches the callsite first. So a subscriber scoped to one
/// test's server thread misses every event if a loop in another test of the
/// same binary reaches this callsite first.
pub const GENERATION_EVENT: &str = "observed.generation";

/// The name of the event [`report_evaluation`] emits for every MSBuild
/// evaluation the server runs, whose fields are the evaluation's
/// [`borzoi_msbuild::observed::ReadCounts`] (`opens`, `stats`, `listings`,
/// `canonicalizations`) and the size of its read set (`reads`). Like
/// [`GENERATION_EVENT`], it is for `edit_counts`, not for tests.
pub const EVALUATION_EVENT: &str = "observed.evaluation";

/// The name of the event [`report_env_resolution`] emits for every assembly
/// env the server resolves, whose fields are what the resolution observed
/// beyond the evaluations it ran ([`borzoi_msbuild::observed::ReadCounts`]:
/// `opens`, `stats`, `listings`, `canonicalizations`), the size of its read
/// set, the evaluations' reads included (`reads`), and how many readers it
/// could not record (`unrecorded`). Like [`GENERATION_EVENT`], it is for
/// `edit_counts`, not for tests.
pub const ENV_RESOLUTION_EVENT: &str = "observed.env_resolution";

/// Emit `parsed`'s file-system counts as [`EVALUATION_EVENT`].
pub fn report_evaluation(parsed: &borzoi_msbuild::ParsedProject) {
    let counts = parsed.read_counts;
    tracing::debug!(
        name: EVALUATION_EVENT,
        opens = counts.opens,
        stats = counts.stats,
        listings = counts.listings,
        canonicalizations = counts.canonicalizations,
        reads = parsed.read_set.len() as u64,
    );
}

/// Emit an env resolution's file-system counts and read set's size as
/// [`ENV_RESOLUTION_EVENT`].
pub fn report_env_resolution(
    counts: borzoi_msbuild::observed::ReadCounts,
    reads: &crate::semantic::EnvReads,
) {
    tracing::debug!(
        name: ENV_RESOLUTION_EVENT,
        opens = counts.opens,
        stats = counts.stats,
        listings = counts.listings,
        canonicalizations = counts.canonicalizations,
        reads = reads.reads.len() as u64,
        unrecorded = reads.unrecorded.len() as u64,
    );
}

/// What one generation observed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadCounts {
    /// Files opened to read them, whether or not the open succeeded. Each
    /// successful open is followed by one `fstat` of the open file.
    pub opens: u64,
    /// Paths `stat`ed to validate what an earlier generation read.
    pub stats: u64,
}

/// What reading project evaluations cost one generation: the evaluations it
/// ran, and the queries it asked to confirm the evaluations it reused
/// ([`crate::workspace::Workspace`] validates each cached evaluation's read
/// set once per generation that reads it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EvaluationCounts {
    /// MSBuild evaluations run (each [`EVALUATION_EVENT`] reports one's own
    /// reads). A project evaluated under a second, seeded target framework
    /// counts once.
    pub evaluated: u64,
    /// The queries asked to validate cached evaluations: files opened (a
    /// file read again because its stamp moved), paths `stat`ed (a file's
    /// stamp, or what a path names), directories listed and paths
    /// canonicalised.
    pub validation: borzoi_msbuild::observed::ReadCounts,
}

/// One ended generation: its number and what it observed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Generation {
    pub number: u64,
    /// The source reads ([`crate::vfs::Vfs`]).
    pub counts: ReadCounts,
    /// The project evaluations read.
    pub evaluations: EvaluationCounts,
    /// What finding the projects that own files observed: the directories
    /// the ownership walk listed.
    pub ownership: borzoi_msbuild::observed::ReadCounts,
    /// The sources parsed, and the parses handed back again
    /// ([`crate::parses::ParseMemo`]).
    pub parses: crate::parses::ParseCounts,
    /// The assembly envs built, and what confirming the cached ones cost.
    pub envs: EnvCounts,
    /// The Compile-order folds computed, cold or incremental
    /// (`crate::semantic::SemanticState::resolved_prefix_and_env_for`): a
    /// request the cached fold answers computes none.
    pub folds: u64,
    /// The hostfxr asks SDK discovery's cross-check made.
    pub hostfxr: HostfxrCounts,
}

/// The hostfxr asks one generation made through the asker its workspace
/// names ([`crate::sdk_host::HostfxrAsker`], counted by its own counters):
/// how many, and how many of those the resident server answered in its own
/// process rather than in a fork ([`crate::sdk_host::answered_in_server`]).
/// What the server process itself executes is not counted here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostfxrCounts {
    /// Asks put to hostfxr ([`crate::sdk_host::HostfxrAsker::asks`]).
    pub asks: u64,
    /// Of those, the asks the resident server answered in its own process.
    pub answered_in_server: u64,
}

/// What reading assembly envs cost one generation: the envs it built, and
/// the queries it asked to decide what those trust and to confirm the cached
/// envs it served
/// (`crate::semantic::SemanticState` confirms each one's read set once per
/// generation that reads it, through [`crate::workspace::Workspace::confirm_env`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EnvCounts {
    /// Envs built: each a resolution of a project's references and a
    /// projection of every DLL they name ([`ENV_RESOLUTION_EVENT`] reports
    /// each one's reads).
    pub built: u64,
    /// Cached envs kept by resolving their references again, once what the
    /// last resolution read had moved, to the inputs they were built from
    /// (each reported as [`ENV_RESOLUTION_EVENT`] too).
    pub resolved_again: u64,
    /// Resolutions of a project's references for an env, whether the env
    /// was then built or kept: one per env built or kept, never two.
    pub resolutions: u64,
    /// The queries asked to confirm cached envs, and, for each env built, those
    /// asked to decide which package versions it trusts: looks at their
    /// directories and commit markers before and after its reads, and what
    /// reading a DLL through its version's directory asks besides the DLL's
    /// own open ([`ENV_RESOLUTION_EVENT`] reports that). Files and directories
    /// opened, paths `stat`ed, directories listed and paths canonicalised.
    pub validation: borzoi_msbuild::observed::ReadCounts,
    /// Files the resolutions counted in `resolutions` opened to read them.
    pub resolution_opens: u64,
    /// Files opened to be read whole, of the DLLs of the envs built
    /// (`crate::semantic::SemanticCounts::env_contents_opens`).
    pub contents_opens: u64,
}

/// The host's file system, as the [`crate::vfs::Vfs`] reads it.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostDisk;

/// The stamp of a file whose metadata is `meta`.
#[cfg(unix)]
pub(crate) fn stamp_of(meta: &std::fs::Metadata) -> Stamp {
    use std::os::unix::fs::MetadataExt as _;
    let nanos = |secs: i64, nsec: i64| Nanos(i128::from(secs) * 1_000_000_000 + i128::from(nsec));
    Stamp {
        dev: meta.dev(),
        ino: meta.ino(),
        size: meta.size(),
        mtime: nanos(meta.mtime(), meta.mtime_nsec()),
        ctime: Some(nanos(meta.ctime(), meta.ctime_nsec())),
    }
}

/// The stamp of a file whose metadata is `meta`, if that is a regular file.
pub(crate) fn regular_stamp_of(meta: &std::fs::Metadata) -> Option<Stamp> {
    meta.is_file().then(|| stamp_of(meta))
}

/// The mode and owners of the entry whose metadata is `meta`.
#[cfg(unix)]
fn access_of(meta: &std::fs::Metadata) -> crate::read_checks::Access {
    use std::os::unix::fs::MetadataExt as _;
    crate::read_checks::Access {
        mode: meta.mode(),
        uid: meta.uid(),
        gid: meta.gid(),
    }
}

/// The mode and owners of the entry whose metadata is `meta`: `std`
/// exposes none here.
#[cfg(not(unix))]
fn access_of(_meta: &std::fs::Metadata) -> crate::read_checks::Access {
    crate::read_checks::Access::default()
}

/// The stamp of a file whose metadata is `meta`. `std` exposes no inode or
/// change time here, so the stamp is the size and the mtime, and having no
/// ctime it is always racy: a timestamp-preserving rewrite of the same size
/// would leave it unchanged, so every generation re-reads the file.
#[cfg(not(unix))]
pub(crate) fn stamp_of(meta: &std::fs::Metadata) -> Stamp {
    let mtime = meta.modified().map_or(Nanos(0), Nanos::of);
    Stamp {
        dev: 0,
        ino: 0,
        size: meta.len(),
        mtime,
        ctime: None,
    }
}

// The `Vfs`'s disk is the observer: its calls are the ones counted.
#[allow(clippy::disallowed_methods)]
impl Disk for HostDisk {
    fn stat(&self, path: &Path) -> std::io::Result<Stamp> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(stamp) = held_still::held_stamp(path) {
            return Ok(stamp);
        }
        #[cfg(test)]
        borzoi_msbuild::observed::link_limit::check(path)?;
        std::fs::metadata(path).map(|meta| stamp_of(&meta))
    }

    fn read(&self, path: &Path) -> std::io::Result<(Stamp, Vec<u8>)> {
        // Opened only if it is a regular file, as an evaluation's reads open:
        // the open of a FIFO would wait for a writer. The failure is the one
        // an evaluation's read records, which the workspace confirms through
        // this disk.
        let (mut file, meta) = borzoi_msbuild::observed::open_regular(path)?;
        // Stamp first: a write after this moves the stamp, so the next
        // generation re-reads whatever the read below saw.
        let stamp = stamp_of(&meta);
        let mut bytes = Vec::with_capacity(stamp.size as usize);
        file.read_to_end(&mut bytes)?;
        Ok((stamp, bytes))
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn mount_is_known(&self, path: &Path, dev: u64) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(known) = held_still::held_class() {
            return known;
        }
        mounts::is_known(path, dev, mounts::look)
    }
}

// The project evaluations' reads are confirmed through the same host.
#[allow(clippy::disallowed_methods)]
impl crate::read_checks::Probe for HostDisk {
    fn regular_stamp(&self, path: &Path) -> Option<Stamp> {
        #[cfg(test)]
        borzoi_msbuild::observed::link_limit::check(path).ok()?;
        let stamp = regular_stamp_of(&std::fs::metadata(path).ok()?)?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(held) = held_still::held_stamp(path) {
            return Some(held);
        }
        Some(stamp)
    }

    fn lstat(&self, path: &Path) -> std::io::Result<crate::read_checks::Lstat> {
        use crate::read_checks::{Kind, Lstat};
        #[cfg(test)]
        borzoi_msbuild::observed::link_limit::check_entry(path)?;
        let meta = std::fs::symlink_metadata(path)?;
        #[cfg(any(test, feature = "test-support"))]
        if let Some(stamp) = held_still::held_stamp(path) {
            return Ok(Lstat {
                stamp,
                kind: Kind::Dir,
                access: access_of(&meta),
            });
        }
        let kind = meta.file_type();
        Ok(Lstat {
            stamp: stamp_of(&meta),
            access: access_of(&meta),
            kind: if kind.is_symlink() {
                Kind::Link
            } else if kind.is_dir() {
                Kind::Dir
            } else {
                Kind::Other
            },
        })
    }

    fn read_link(&self, path: &Path) -> std::io::Result<std::path::PathBuf> {
        #[cfg(test)]
        borzoi_msbuild::observed::link_limit::check_entry(path)?;
        std::fs::read_link(path)
    }

    fn answer(
        &self,
        path: &Path,
        query: &borzoi_msbuild::observed::Observation,
    ) -> borzoi_msbuild::observed::Observation {
        borzoi_msbuild::observed::answer_now(path, query)
            .expect("a checker asks a hostfxr answer through its asker, never the disk")
    }

    fn read_stamped(
        &self,
        path: &Path,
        _query: &borzoi_msbuild::observed::Observation,
    ) -> borzoi_msbuild::observed::Observation {
        borzoi_msbuild::observed::read_stamped_now(path)
    }

    fn file_stamp(
        &self,
        path: &Path,
    ) -> Result<borzoi_msbuild::observed::FileStamp, borzoi_msbuild::observed::Failure> {
        borzoi_msbuild::observed::stamp_now(path)
    }

    fn racy_content(
        &self,
        path: &Path,
        digest: u128,
    ) -> Option<borzoi_msbuild::observed::FileStamp> {
        match borzoi_msbuild::observed::racy_content_now(path, digest) {
            (true, Ok(stamp)) => Some(stamp),
            _ => None,
        }
    }
}

/// A reason a file-system observation is **not** counted: the reader it
/// belongs to, and so the plan stage that will route it through an observing
/// module, or the fact that no stage does.
///
/// Every observation the crate makes outside [`crate::vfs::Vfs`] is one of these
/// methods, called on the variant that names its reader, so the plan's
/// worklist is this enum: routing a reader deletes its variant, and the
/// compiler lists every call site left to route. The methods do exactly what
/// the `std` call they wrap does, and count nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unobserved {
    /// The on-disk assembly cache: its entries, the stamps it keys and
    /// brackets them with, and the running binary's. No stage routes it: an
    /// entry answers for the DLL stamp the env's resolution records
    /// (`semantic::DllCache::serve`), so it is never an input
    /// of its own.
    AssemblyCache,
    /// The C# sidecar's own binaries: where borzoi's install keeps the
    /// sidecar DLL, found once and latched for the session. No stage routes
    /// them: they lie outside the workspace and are borzoi's, not the
    /// project's. What the sidecar reads once asked is the `CSharpSources`
    /// input class, unwitnessed by design (D1), so an env with a C# edge
    /// names it as an unrecorded reader (`semantic::EnvReads::unrecorded`).
    /// What decides whether and how it is asked, the `dotnet` it is launched
    /// with among it, is not this variant's: it asks through the env's
    /// observer (`semantic::plan_csharp_builds`).
    CSharpSidecar,
    /// The `workspace/diagnostic` sweep's walk of the workspace roots for
    /// `.fsproj` files. No stage routes it.
    WorkspaceSweep,
    /// Go-to-definition's probes of its own source cache (embedded sources
    /// and SourceLink fetches). Exempt: each is asked afresh on every plan,
    /// with nothing held in memory, so a deleted entry is fetched or written
    /// again (`goto_source::tests::plan_source_probes_the_cache_on_every_plan`);
    /// and an entry is keyed by the content or URL it holds and published
    /// atomically, so one that exists holds the bytes its key names. The
    /// referenced DLL and its sidecar PDB are read through the read set that
    /// confirms the cached image (`semantic::SemanticState::pdb_image`).
    GoToDefinition,
    /// Hover's `.xml` documentation files, each parsed again when its own stamp
    /// moves: device, inode, size and times
    /// (`xml_doc::lookup::DocFileCache`). No stage routes them.
    XmlDoc,
    /// On-demand restore: the files a `dotnet restore` child wrote to its
    /// scratch directory, and what reading its assets file there probes. The
    /// scratch directory is deleted when the restore returns, so nothing
    /// could confirm a read of it; and the child's own reads (the package
    /// folder, the SDK and its `library-packs`, its evaluation of the
    /// project) are not observed at all. So an env a restore answered names
    /// it as an unrecorded reader (`semantic::EnvReads::unrecorded`), and is
    /// dropped by every structural or referenced-assembly event and every
    /// moved `projects_generation`. The inputs probe that decides whether and
    /// how to restore (the project's real directory, a `packages.lock.json`,
    /// NuGet's settings as far as the global packages folder, where that
    /// folder lies) is not this variant's: it asks through the env's
    /// observer (`restore::restore_to_scratch_assemblies`).
    Restore,
    /// A hostfxr asked which SDK it resolves
    /// (`crate::sdk_host::ask_hostfxr`, `crate::sdk_host::ResidentHostfxr`),
    /// in a helper child: what that
    /// hostfxr reads to answer (the install's `sdk` directory, the
    /// `global.json` walk from the working directory) is not observed, nor
    /// is the helper's own check that the library defines the function it
    /// calls (the `metadata` of the library and of the file `dladdr` names),
    /// nor the resident server's count of its own threads
    /// (`/proc/self/task` on Linux), nor the accelerator's reading of the
    /// library's stamp before each ask. No stage routes it, and none need:
    /// the answer itself is the read. SDK discovery's cross-check records it
    /// (`borzoi_msbuild::observed::hostfxr`), and each generation that
    /// confirms the evaluation asks hostfxr again
    /// (`crate::read_checks::ReadChecks`), so what hostfxr read to answer
    /// is seen through the answer.
    SdkHost,
    /// No part of the server: a test, an example, another crate's
    /// differential, or an oracle the library holds for one
    /// (`crate::restore::restore_graph`). It answers once and keeps nothing
    /// to confirm.
    Harness,
}

// `Unobserved`'s methods are the crate's uncounted observations, so they are
// the calls the crate's `clippy.toml` bans everywhere else.
#[allow(clippy::disallowed_methods)]
impl Unobserved {
    /// [`std::fs::read`].
    pub fn read(self, path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    /// [`std::fs::read_to_string`].
    pub fn read_to_string(self, path: impl AsRef<Path>) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }

    /// [`std::fs::read_dir`].
    pub fn read_dir(self, path: impl AsRef<Path>) -> std::io::Result<std::fs::ReadDir> {
        std::fs::read_dir(path)
    }

    /// [`std::fs::metadata`].
    pub fn metadata(self, path: impl AsRef<Path>) -> std::io::Result<std::fs::Metadata> {
        std::fs::metadata(path)
    }

    /// The stamp of the file `path` leads to, as [`HostDisk`] takes it.
    #[cfg(unix)]
    pub(crate) fn stat(self, path: &Path) -> std::io::Result<Stamp> {
        HostDisk.stat(path)
    }

    /// [`std::fs::canonicalize`].
    pub fn canonicalize(self, path: impl AsRef<Path>) -> std::io::Result<std::path::PathBuf> {
        std::fs::canonicalize(path)
    }

    /// [`std::fs::File::open`].
    pub fn open(self, path: impl AsRef<Path>) -> std::io::Result<std::fs::File> {
        std::fs::File::open(path)
    }

    /// [`Path::exists`].
    pub fn exists(self, path: impl AsRef<Path>) -> bool {
        path.as_ref().exists()
    }

    /// [`Path::is_file`].
    pub fn is_file(self, path: impl AsRef<Path>) -> bool {
        path.as_ref().is_file()
    }

    /// [`Path::is_dir`].
    pub fn is_dir(self, path: impl AsRef<Path>) -> bool {
        path.as_ref().is_dir()
    }

    /// An observer for a `borzoi-msbuild` function whose reads no check will
    /// confirm: the function records into it, and its read set, being
    /// undated, can be made into no check ([`crate::dated_reads`]).
    pub fn msbuild_observer(self) -> borzoi_msbuild::observed::Observer {
        borzoi_msbuild::observed::Observer::new()
    }

    /// [`Self::msbuild_observer`], for a function that joins read sets, which
    /// it does by their dates: dated by a checker of its own, so a workspace
    /// makes no check of what it reads.
    pub fn dated_observer(self) -> crate::dated_reads::DatedObserver {
        let checker = crate::read_checks::ReadChecks::<HostDisk>::default();
        crate::dated_reads::ReadsBegan::now(&checker).observer()
    }

    /// Run `cmd` to completion under `deadline` ([`borzoi_spawn::BoundedCommand`]):
    /// a child whose own reads answer a question for this reader.
    pub(crate) fn run_bounded(
        self,
        cmd: std::process::Command,
        deadline: std::time::Duration,
    ) -> Result<std::process::Output, borzoi_spawn::ChildFailure> {
        borzoi_spawn::BoundedCommand::new(cmd)
            .timeout(deadline)
            .run()
    }

    /// Spawn `cmd` as a [`borzoi_spawn::ResidentChild`]: a child whose own
    /// reads answer this reader's questions for as long as it runs.
    pub(crate) fn spawn_resident(
        self,
        cmd: std::process::Command,
    ) -> std::io::Result<borzoi_spawn::ResidentChild> {
        borzoi_spawn::ResidentChild::spawn(cmd)
    }
}

/// The file-system reads of the crate's inline test modules, which set up and
/// inspect fixtures rather than observe a client's workspace. The crate's
/// `clippy.toml` bans the `std` calls, and allowing that lint wholesale in a
/// test module would also allow the child-process spawns it bans, so tests
/// reach the `std` calls here instead. `tests/all/common/host_fs.rs` is the
/// integration tests' twin.
#[cfg(test)]
#[allow(clippy::disallowed_methods)]
pub(crate) mod host_fs {
    use std::path::{Path, PathBuf};

    pub fn read(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    pub fn read_to_string(path: impl AsRef<Path>) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }

    pub fn read_dir(path: impl AsRef<Path>) -> std::io::Result<std::fs::ReadDir> {
        std::fs::read_dir(path)
    }

    pub fn read_link(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
        std::fs::read_link(path)
    }

    pub fn canonicalize(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    pub fn metadata(path: impl AsRef<Path>) -> std::io::Result<std::fs::Metadata> {
        std::fs::metadata(path)
    }

    pub fn symlink_metadata(path: impl AsRef<Path>) -> std::io::Result<std::fs::Metadata> {
        std::fs::symlink_metadata(path)
    }

    pub fn open_with(
        options: &std::fs::OpenOptions,
        path: impl AsRef<Path>,
    ) -> std::io::Result<std::fs::File> {
        options.open(path)
    }

    /// Make a FIFO at `path`, which `std` cannot.
    pub fn make_fifo(path: &Path) {
        let mut mkfifo = std::process::Command::new("mkfifo");
        mkfifo.arg(path);
        borzoi_spawn::BoundedCommand::new(mkfifo)
            .timeout(std::time::Duration::from_secs(30))
            .run_ok(format_args!("mkfifo {}", path.display()));
    }

    /// A FIFO in a temporary directory of its own ([`make_fifo`]), for a
    /// sweep's `borzoi_msbuild::observed::soundness::fifo_perturbations`.
    pub struct Fifo {
        pub path: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl Fifo {
        pub fn new() -> Fifo {
            let dir = tempfile::TempDir::new().unwrap();
            let path = canonicalize(dir.path()).unwrap().join("fifo");
            make_fifo(&path);
            Fifo { path, _dir: dir }
        }
    }

    /// The `Path` probes, under names that do not collide with the inherent
    /// methods (which would win method resolution).
    pub trait HostPath {
        fn host_exists(&self) -> bool;
        fn host_is_file(&self) -> bool;
        fn host_is_dir(&self) -> bool;
    }

    impl HostPath for Path {
        fn host_exists(&self) -> bool {
            self.exists()
        }
        fn host_is_file(&self) -> bool {
            self.is_file()
        }
        fn host_is_dir(&self) -> bool {
            self.is_dir()
        }
    }
}

/// Holding the stamps of a test fixture's ancestors still, for a test that
/// counts what confirming its tree costs: the lib's own tests, and, under the
/// `test-support` feature, the integration tests.
#[cfg(any(test, feature = "test-support"))]
pub mod held_still {
    use std::path::{Path, PathBuf};

    std::thread_local! {
        /// The directories [`hold_ancestors_still`] holds on this thread,
        /// with the stamps they keep, while a [`HeldStill`] lives.
        static HELD: std::cell::RefCell<Option<Vec<(PathBuf, crate::vfs::Stamp)>>> =
            const { std::cell::RefCell::new(None) };

        /// What [`hold_every_mount`] has [`super::HostDisk`] answer of every
        /// mount on this thread, while a [`HeldClass`] lives.
        static CLASS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    }

    pub(super) fn held_class() -> Option<bool> {
        CLASS.get()
    }

    /// Have [`super::HostDisk`] answer that every mount is known, or that none
    /// is, on the calling thread while the guard lives: for a test of what an
    /// event costs, or puts in doubt, on a mount the host may not have.
    pub fn hold_every_mount(known: bool) -> HeldClass {
        assert_eq!(CLASS.replace(Some(known)), None, "a thread holds one class");
        HeldClass {
            _thread: std::marker::PhantomData,
        }
    }

    /// Holds every mount's class on the thread that made it
    /// ([`hold_every_mount`]) until it is dropped.
    #[must_use]
    pub struct HeldClass {
        /// Not `Send`: what it holds is the making thread's.
        _thread: std::marker::PhantomData<*const ()>,
    }

    impl Drop for HeldClass {
        fn drop(&mut self) {
            CLASS.set(None);
        }
    }

    /// The stamp [`super::HostDisk`]'s `stat` and `lstat` answer for `path`
    /// on this thread, when a [`HeldStill`] holds it.
    pub(super) fn held_stamp(path: &Path) -> Option<crate::vfs::Stamp> {
        HELD.with_borrow(|held| {
            held.iter()
                .flatten()
                .find(|(dir, _)| dir == path)
                .map(|(_, stamp)| *stamp)
        })
    }

    /// Hold every directory above `root` still on the calling thread while
    /// the guard lives: a [`super::HostDisk`] `stat` or `lstat` of one, spelt
    /// as `root`'s ancestor, answers the stamp it has now.
    ///
    /// A read that looks a name up in one of them (an absence probe up the
    /// ancestors, as SDK discovery makes for `global.json` and MSBuild for
    /// its `Directory.Build` files) is witnessed by that directory's stamp
    /// ([`crate::read_checks`]). Concurrent tests, and other processes, make
    /// and remove entries there, which moves those directories' stamps and
    /// makes each such witness ask its read again, as it must. A test that
    /// counts what confirming its tree costs holds them still, so that the
    /// count depends only on what the test does to its own tree. (A read
    /// that only passes through them is spared once its witness has
    /// narrowed to their identities, which entries made beside them do not
    /// move; until then their stamps hold it too.) Only these stamps are
    /// held: every query is still answered by the disk.
    ///
    /// One hold at a time per thread: a second, while the first lives,
    /// panics, so that dropping either can never leave the other's stamps
    /// held.
    pub fn hold_ancestors_still(root: &Path) -> HeldStill {
        let held: Vec<(PathBuf, crate::vfs::Stamp)> = root
            .ancestors()
            .skip(1)
            .map(|dir| {
                #[allow(clippy::disallowed_methods)]
                let meta = std::fs::metadata(dir).unwrap();
                (dir.to_path_buf(), super::stamp_of(&meta))
            })
            .collect();
        HELD.with_borrow_mut(|slot| {
            assert!(
                slot.is_none(),
                "a thread holds one set of directories still at a time"
            );
            *slot = Some(held);
        });
        HeldStill {
            _thread: std::marker::PhantomData,
        }
    }

    /// Holds directories still on the thread that made it
    /// ([`hold_ancestors_still`]) until it is dropped.
    #[must_use]
    pub struct HeldStill {
        /// Not `Send`: what it holds is the making thread's.
        _thread: std::marker::PhantomData<*const ()>,
    }

    impl Drop for HeldStill {
        fn drop(&mut self) {
            HELD.set(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clippy reads only the nearest `clippy.toml`, so the crate's replaces
    /// the workspace's: it must carry every one of the workspace's settings,
    /// or this crate silently loses a ban every other crate keeps.
    #[test]
    fn clippy_config_repeats_the_workspace_bans() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let workspace = host_fs::read_to_string(manifest.join("../../clippy.toml")).unwrap();
        let crate_config = host_fs::read_to_string(manifest.join("clippy.toml")).unwrap();
        let crate_lines: std::collections::HashSet<&str> = crate_config.lines().collect();
        let settings: Vec<&str> = workspace
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
            .collect();
        assert!(
            settings
                .iter()
                .any(|line| line.contains("std::process::Command::spawn")),
            "the workspace's clippy.toml no longer holds the spawn ban: {workspace}"
        );
        for line in settings {
            assert!(
                crate_lines.contains(line),
                "crates/lsp/clippy.toml is missing the workspace's {line:?}"
            );
        }
    }

    /// The served build's defines and references are read from
    /// `workspace::EvaluatedProject` (#1112): the ban on the evaluator's own
    /// verdicts and its raw values is what makes any other read say why, so
    /// it must not fall out of the crate's `clippy.toml`.
    #[test]
    fn clippy_config_bans_reading_the_evaluators_own_verdicts() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let crate_config = host_fs::read_to_string(manifest.join("clippy.toml")).unwrap();
        for method in [
            "borzoi_msbuild::ParsedProject::define_constants",
            "borzoi_msbuild::ParsedProject::project_references",
            "borzoi_msbuild::ParsedProject::best_guess",
        ] {
            assert!(
                crate_config
                    .lines()
                    .filter(|line| !line.trim_start().starts_with('#'))
                    .any(|line| line.contains(&format!("path = \"{method}\""))),
                "crates/lsp/clippy.toml no longer bans {method}"
            );
        }
    }

    /// The server parses only through the memo and its panic guard (#686):
    /// the ban is what fails a parse made anywhere else, and clippy only
    /// warns of a listed path that names nothing.
    #[test]
    fn clippy_config_bans_parsing_outside_the_memo() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let crate_config = host_fs::read_to_string(manifest.join("clippy.toml")).unwrap();
        for method in [
            "borzoi_cst::parser::parse",
            "borzoi_cst::parser::parse_sig",
            "borzoi_cst::parser::parse_with_symbols",
            "borzoi_cst::parser::parse_sig_with_symbols",
            "borzoi_cst::parser::parse_with_options",
            "borzoi_cst::parser::diagnostics_are_version_invariant",
            "borzoi_cst::parser::diagnostics_are_invariant_over",
            "borzoi::cst_panic_safe::parse_kind_with_symbols",
            "borzoi::parses::SourceParse::new",
        ] {
            assert!(
                crate_config
                    .lines()
                    .filter(|line| !line.trim_start().starts_with('#'))
                    .any(|line| line.contains(&format!("path = \"{method}\""))),
                "crates/lsp/clippy.toml no longer bans {method}"
            );
        }
    }

    #[test]
    fn a_host_read_stamps_what_it_read() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("A.fs");
        std::fs::write(&path, "let x = 1\n").unwrap();
        let (stamp, bytes) = HostDisk.read(&path).unwrap();
        assert_eq!(bytes, b"let x = 1\n");
        assert_eq!(stamp.size, 10);
        assert_eq!(HostDisk.stat(&path).unwrap(), stamp);
        assert_eq!(
            HostDisk.stat(&tmp.path().join("B.fs")).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    /// A source that is a FIFO, or a link to one, fails its read without
    /// being opened (the open would wait for a writer), with the failure an
    /// evaluation's read of it records; and so does a directory. Run on a
    /// thread under a deadline, so that an open fails the test rather than
    /// hangs it.
    #[test]
    #[cfg(unix)]
    fn a_host_read_never_opens_a_fifo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let dir = tmp.path().to_path_buf();
        let fifo = dir.join("A.fs");
        host_fs::make_fifo(&fifo);
        std::os::unix::fs::symlink(&fifo, dir.join("B.fs")).unwrap();
        std::fs::create_dir(dir.join("C.fs")).unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for name in ["A.fs", "B.fs", "C.fs"] {
                let path = dir.join(name);
                let failure = borzoi_msbuild::observed::Failure::of(
                    &HostDisk.read(&path).map(|_| ()).unwrap_err(),
                );
                let recorded = borzoi_msbuild::observed::read_to_string(
                    &Unobserved::Harness.msbuild_observer(),
                    &path,
                )
                .unwrap_err();
                sender.send((name, failure, recorded)).unwrap();
            }
        });
        for _ in 0..3 {
            let (name, failure, recorded) = receiver
                .recv_timeout(std::time::Duration::from_secs(120))
                .expect("a read of a FIFO returns");
            assert_eq!(failure.kind(), std::io::ErrorKind::InvalidInput, "{name}");
            assert_eq!(failure, recorded, "{name}");
        }
    }

    /// Every look of [`HostDisk`] by a path, and of [`Directory::open`],
    /// refuses a path that leads through more links than a test's own limit as
    /// it does one past the kernel's, and answers one at the limit.
    ///
    /// [`Disk::mount_is_known`] alone asks the kernel whatever the limit: only a
    /// watch event asks it, and no test with a limit delivers one.
    #[cfg(unix)]
    #[test]
    fn every_look_refuses_past_a_link_limit_as_past_the_kernels() {
        use crate::read_checks::Probe as _;
        use borzoi_msbuild::observed::{Observation, bytes_digest, link_limit};
        type Look = fn(&Path) -> String;
        let looks: [(&str, Look); 9] = [
            ("stat", |p| format!("{:?}", HostDisk.stat(p))),
            ("read", |p| format!("{:?}", HostDisk.read(p))),
            ("regular_stamp", |p| {
                format!("{:?}", HostDisk.regular_stamp(p))
            }),
            ("lstat", |p| format!("{:?}", HostDisk.lstat(p))),
            ("read_link", |p| {
                format!("{:?}", HostDisk.read_link(&p.with_file_name("link")))
            }),
            ("answer", |p| {
                let kind = borzoi_msbuild::observed::EntryKind::File;
                format!("{:?}", HostDisk.answer(p, &Observation::Kind(Ok(kind))))
            }),
            ("read_stamped", |p| {
                let kind = borzoi_msbuild::observed::EntryKind::File;
                format!(
                    "{:?}",
                    HostDisk.read_stamped(p, &Observation::Kind(Ok(kind)))
                )
            }),
            ("file_stamp", |p| format!("{:?}", HostDisk.file_stamp(p))),
            ("racy_content", |p| {
                format!("{:?}", HostDisk.racy_content(p, bytes_digest(b"text")))
            }),
        ];
        let source = include_str!("observed.rs");
        let methods = |of: &str| -> Vec<&str> {
            let block = source
                .split_once(of)
                .unwrap()
                .1
                .split_once("\n}\n")
                .unwrap()
                .0;
            let methods = block.split("\n    fn ").skip(1);
            methods.map(|m| m.split('(').next().unwrap()).collect()
        };
        let mut named = methods("\nimpl Disk for HostDisk {");
        named.extend(methods("\nimpl crate::read_checks::Probe for HostDisk {"));
        named.retain(|name| *name != "mount_is_known");
        assert_eq!(named, looks.map(|(name, _)| name), "a look is missed");

        let tmp = tempfile::TempDir::new().unwrap();
        let root = host_fs::canonicalize(tmp.path()).unwrap();
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("file"), "text").unwrap();
        std::os::unix::fs::symlink("file", real.join("link")).unwrap();
        // Ways of so many links, each below a directory of its own. No kernel
        // follows 45.
        let way = |links: usize| {
            let dir = root.join(links.to_string());
            std::fs::create_dir(&dir).unwrap();
            let mut to = real.clone();
            for i in 1..=links {
                let next = dir.join(i.to_string());
                std::os::unix::fs::symlink(&to, &next).unwrap();
                to = next;
            }
            (dir, to)
        };
        let ((at, at_limit), (past, past_limit)) = (way(8), way(9));
        let (_, past_kernel) = way(45);
        let _limits = [at, past].map(|dir| link_limit::limit_links_below(&dir, 8));
        let shown = |text: String| text.replace("racy: true", "racy: false");
        for (name, look) in looks {
            let refused = shown(look(&past_limit.join("file")));
            assert_eq!(refused, shown(look(&past_kernel.join("file"))), "{name}");
            let direct = shown(look(&real.join("file")));
            assert_eq!(shown(look(&at_limit.join("file"))), direct, "{name}");
            assert_ne!(refused, direct, "{name}");
        }
        let opens = |path: &Path| Directory::open(path, &mut Calls::default()).is_some();
        assert_eq!(
            [&at_limit, &past_limit, &past_kernel].map(|path| opens(path)),
            [true, false, false]
        );
    }
}
