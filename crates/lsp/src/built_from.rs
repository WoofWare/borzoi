//! Whether a referenced F# library's saved sources have changed since the
//! build whose DLL is served (part of #1473).
//!
//! The F# compiler records, in the build's debug file, each source's path and
//! the checksum of its raw bytes (`checkSum` in `ilwritepdb.fs`;
//! `borzoi-assembly`'s `pdb_build_documents` holds the reader to real
//! builds). A source `F` of the library has changed since its build when all
//! of these hold:
//!
//! 1. `F` is a `Compile` item of the library's evaluation that found the
//!    output (the graph's own node for it), whose list the evaluation is sure
//!    of;
//! 2. a path the DLL's own debug file records names `F` (the two compared as
//!    [`crate::paths::paths_equal`] compares paths, so by the platform's
//!    default case sensitivity);
//! 3. `F`'s bytes match none of the checksums the build recorded, under any
//!    path (and so not the one recorded under `F`'s);
//! 4. `F` was modified after the DLL was.
//!
//! Anything else is no evidence, and the library is served: a time that
//! cannot be read (no regular file there, say) included, for the DLL or for
//! any one source, and so is a source that is not UTF-8 text; a source's
//! neighbours are still asked. By 3, a build
//! that recorded one source under another's path (a path map, from wherever
//! it came) cannot make an unchanged file look changed: its bytes are
//! recorded somewhere. By 4, neither can a build that compiled other bytes
//! than the file holds (a target that substitutes a source and maps its path
//! back), while the file is older than the build. The one assumption: a
//! source saved after the build held, at the build, the bytes that were
//! compiled. A substituted source saved again after the build breaks it, even
//! with the bytes it held: nothing read here tells a substitution from an
//! edit, so the library is left out (a decline, not a wrong answer) until a
//! build writes the DLL again, and an incremental build that leaves the DLL
//! as it was (`WriteOnlyWhenDifferent`) does not.
//!
//! What this does not see: an unsaved edit, until it is saved; an edit to a
//! source that is not UTF-8 (UTF-16 or Latin-1, say) once edited; a source
//! deleted, renamed or added since the build; a file rewritten with its old
//! modification time, or edited back to bytes the build recorded; a changed
//! `#if` symbol, or any other project, package or compiler change; and a
//! source edited while the compiler ran.
//!
//! [`changed_source`] reads, through the caller's observer, the DLL (a
//! whole-file read) and its modification time ([`observed::modified_at`]),
//! its debug file
//! (embedded, or the sidecar beside it whose id is the DLL's), and for each
//! listed source the debug file records, up to the first that has changed,
//! whether it was modified after that time ([`observed::modified_after`]).
//! Every value the judgment uses is one of these reads' answers, or a pure
//! function of them: the build's time is the one the time read answered, not
//! the time in the DLL read's stamp. Both time reads are confirmed by asking
//! again, so a DLL or a source
//! written again with its own bytes moves them. Only a source modified after
//! the DLL has its contents read, as text, and hashed once for each
//! algorithm the debug file uses. So a library none of whose sources is
//! newer than its build has no content read of any source, and a source's
//! own read is no input of the env that a watch event on it drops: the next
//! confirmation asks each again. A source past the first that
//! has changed is not read: whatever it holds, the library stays left out
//! until that one moves.
//!
//! What it costs: the DLL is read whole twice whenever an env is built, once
//! here, in the resolution, and once by the env's build, so each referenced
//! F# library costs one more whole read of its DLL for each env built
//! (`stale_reference_sessions`' `a_cold_env_reads_its_librarys_dll_whole_twice`).
//! The two reads are held by the resolution's read set and by the env's
//! contents, and each set is confirmed by itself, so in a generation in
//! which nothing changed each referenced F# library costs one `stat` more
//! than its reads above, and within the racy window after its build (two
//! seconds) one more whole read of its DLL. Pinned: `workspace`'s
//! `a_dll_read_both_an_envs_sets_hold_is_confirmed_by_each` (settled and
//! racy), and `stale_reference_sessions`'
//! `a_racy_library_build_is_read_once_for_each_set_to_confirm_an_env`.
//!
//! What it promises: in any generation that begins after the library's
//! files (its DLL, its debug file and its sources) stop changing, the answer
//! is a fresh server's. A request during which they are written may miss
//! the change, and may serve the build before it; the next one does not. A
//! build writes the DLL, the debug file and the sources with no snapshot
//! common to them, so nothing stronger can hold by construction, and a write
//! during a request is out of scope, as it is for an installed package
//! (`docs/incremental-lsp-plan.md`, D3's limits). Within that: an env kept
//! by resolving its references again is kept only while its DLLs still hold
//! once the resolution is done (`SemanticState::keep_if_resolved_alike`), so
//! a build that lands between confirming the env and judging it is not
//! served as the build before. The crate's `build_points` matrix
//! (`semantic::stale_build_tests`) holds this at every point a write can
//! land.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_assembly::pdb::{ChecksumsOf, PortablePdb, SourceChecksum};
use borzoi_msbuild::observed::{self, Observer};

use crate::paths::{PathKey, path_dedup_key};

/// A read judging a library's build makes, after which a test can act
/// (`crate::semantic::build_points`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Judging {
    /// The DLL, whole.
    Dll,
    /// Its debug file, embedded or beside it.
    DebugFile,
    /// The DLL's modification time.
    Time,
    /// A recorded source's time, or its text.
    Source,
}

/// The source of the library whose DLL is `dll` that has changed since that
/// build, as its `Compile` list (`compiled`; `None` where the evaluation is
/// unsure of it) spells it, or `None` where none has, or the build says
/// nothing of them.
pub fn changed_source(
    observer: &Observer,
    dll: &Path,
    compiled: Option<&[PathBuf]>,
) -> Option<PathBuf> {
    let compiled = compiled?;
    let built = observed::read_stamped_whole(observer, dll);
    judged(Judging::Dll);
    changed_in(observer, dll, &built.ok()?, compiled)
}

/// [`changed_source`] of the DLL at `dll`, read as `built`. Every value the
/// judgment uses is one a read through `observer` recorded, so that the next
/// confirmation asks it again: the build's time among them is the one
/// [`observed::modified_at`] read, not the time in the stamp of the bytes,
/// which nothing asks again as a time.
fn changed_in(
    observer: &Observer,
    dll: &Path,
    built: &observed::WholeRead,
    compiled: &[PathBuf],
) -> Option<PathBuf> {
    let image = crate::handlers::definition::pdb_image_for(dll, &built.bytes, observer);
    judged(Judging::DebugFile);
    let image = image?;
    let pdb = PortablePdb::read(&image).ok()?;
    let time = observed::modified_at(observer, dll);
    judged(Judging::Time);
    let built_at = time.ok()?;
    let mut recorded: HashSet<PathKey> = HashSet::new();
    let mut every = Recorded::default();
    for rid in 1..=pdb.document_count() {
        // A row this crate cannot read makes the whole file unread: a reader
        // that skipped it could skip the one that changed.
        let (Ok(name), Ok(checksum)) = (pdb.document_name(rid), pdb.document_checksum(rid)) else {
            return None;
        };
        let Some(checksum) = checksum else {
            continue;
        };
        every.insert(checksum);
        let name = PathBuf::from(name);
        if !name.is_absolute() {
            continue;
        }
        if let Some(real) = real_path(observer, &name) {
            recorded.insert(path_dedup_key(&real));
        }
    }
    compiled.iter().find_map(|source| {
        if !recorded.contains(&path_dedup_key(&real_path(observer, source)?)) {
            return None;
        }
        // Its time alone, first: an unchanged library reads no source's
        // contents.
        let after = observed::modified_after(observer, source, built_at);
        judged(Judging::Source);
        if after != Ok(true) {
            return None;
        }
        let text = observed::read_to_string(observer, source);
        judged(Judging::Source);
        let text = text.ok()?;
        changed(text.as_bytes(), &every)
            .changed
            .then(|| source.clone())
    })
}

/// A test's point after one of the reads above
/// (`crate::semantic::build_points`).
fn judged(_read: Judging) {
    #[cfg(test)]
    crate::semantic::build_points::at(crate::semantic::build_points::BuildPoint::Judged(_read));
}

/// The checksums a build's debug file records, indexed once by algorithm
/// and digest, so that a source's bytes are looked up in them, not compared
/// with each: a build of N sources, every one saved again with its own
/// bytes, costs N lookups for each algorithm, not N² comparisons.
#[derive(Debug, Default)]
struct Recorded {
    sha1: HashSet<[u8; 20]>,
    sha256: HashSet<[u8; 32]>,
}

impl Recorded {
    fn insert(&mut self, checksum: SourceChecksum) {
        match checksum {
            SourceChecksum::Sha1(hash) => {
                self.sha1.insert(hash);
            }
            SourceChecksum::Sha256(hash) => {
                self.sha256.insert(hash);
            }
        }
    }
}

/// What [`changed`] found, with the work it did to tell.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    /// Whether the bytes are those of none of the recorded checksums.
    changed: bool,
    /// How many times the bytes were hashed: at most one for each algorithm.
    hashed: usize,
    /// How many lookups were made in the index: at most one for each
    /// algorithm, however many checksums it holds.
    lookups: usize,
}

/// Whether `bytes` are the bytes of none of `every`, with the work it took:
/// SHA-256 first, then SHA-1, each hashed and looked up only where the build
/// recorded a checksum under it, and not at all once one matches.
fn changed(bytes: &[u8], every: &Recorded) -> Found {
    let of = ChecksumsOf::new(bytes);
    let mut lookups = 0;
    let mut found = |any: bool, hit: &dyn Fn() -> bool| {
        any && {
            lookups += 1;
            hit()
        }
    };
    let matched = found(!every.sha256.is_empty(), &|| {
        every.sha256.contains(of.sha256())
    }) || found(!every.sha1.is_empty(), &|| every.sha1.contains(of.sha1()));
    Found {
        changed: !matched,
        hashed: of.hashed(),
        lookups,
    }
}

/// `path` with its directory's real path: the file name is taken as spelt,
/// so the sources of one directory share one canonicalisation, and a link
/// to a directory reaches the file it names. `None` where the directory
/// resolves to nothing.
fn real_path(observer: &Observer, path: &Path) -> Option<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return None;
    };
    Some(observed::canonicalize(observer, dir).ok()?.join(name))
}

#[cfg(test)]
mod tests;
