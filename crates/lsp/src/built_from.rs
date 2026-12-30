//! Check whether the saved source of a referenced F# library has changed since its
//! DLL was built.
//!
//! For example, a user might save an edit to `Answers.fs` without rebuilding
//! `Lib.dll`. If the compiler's debug information and the timestamps confirm the
//! edit, [`changed_source`] can tell the server to stop using the outdated DLL.
//!
//! The check can't detect unsaved edits or prove that a DLL is current. If a build
//! replaces files while a request is running, that request may see the previous
//! build. A request that starts after the files have settled can check them again.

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

/// Find a source file that changed after `dll` was built. Return the path as listed
/// by the project. Pass `None` for `compiled` when the file list is uncertain.
///
/// A `None` result means either that we found no change or that we couldn't check.
pub fn changed_source(
    observer: &Observer,
    dll: &Path,
    compiled: Option<&[PathBuf]>,
) -> Option<PathBuf> {
    // Check both the paths and the checksums in the build's debug information. A path
    // mapping can make one file appear under another's name, so an unchanged file can
    // match a checksum elsewhere in the build. Requiring a later modification time
    // also protects a build that deliberately substituted other bytes for an older
    // source file.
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
