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
//! whole-file read, which it hands back, so that the env built from the
//! resolution projects those bytes and does not read the DLL again) and
//! its modification time ([`observed::modified_at`]), its debug file
//! (embedded, or the sidecar beside it whose id is the DLL's), and for each
//! listed source the debug file records, up to the first that has changed,
//! whether it was modified after that time ([`observed::modified_after`]).
//! Both time reads are confirmed by asking again, so a DLL or a source
//! written again with its own bytes moves them. Only a source modified after
//! the DLL has its contents read, as text, and hashed once for each
//! algorithm the debug file uses. So a library none of whose sources is
//! newer than its build has no content read of any source, and a source's
//! own read is no input of the env that a watch event on it drops: the next
//! confirmation asks each again. A source past the first that
//! has changed is not read: whatever it holds, the library stays left out
//! until that one moves.
//!
//! The DLL's whole-file read is held twice: by the resolution's read set,
//! and by the env's contents, which projected those bytes. Each set is
//! confirmed by itself, so in a generation in which nothing changed each
//! referenced F# library costs one `stat` more than its reads above, and
//! within the racy window after its build (two seconds) one more whole read
//! of its DLL. Pinned: `workspace`'s
//! `a_dll_read_both_an_envs_sets_hold_is_confirmed_by_each` (settled and
//! racy), and `stale_reference_sessions`'
//! `a_racy_library_build_is_read_once_for_each_set_to_confirm_an_env`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use borzoi_assembly::pdb::{ChecksumsOf, PortablePdb, SourceChecksum};
use borzoi_msbuild::observed::{self, Observer};

use crate::paths::{PathKey, path_dedup_key};

/// What [`changed_source`] found of one library's build.
pub struct Judged {
    /// The source that has changed since the build, as the `Compile` list
    /// spells it, or `None` where none has, or the build says nothing of
    /// them.
    pub changed: Option<PathBuf>,
    /// The whole-file read of the DLL the judgment was made from, where one
    /// was made: the bytes, the stamp and the digest the observer recorded.
    pub build: Option<observed::WholeRead>,
}

/// The source of the library whose DLL is `dll` that has changed since that
/// build, as its `Compile` list (`compiled`; `None` where the evaluation is
/// unsure of it) spells it, and the read of the DLL it was judged from.
pub fn changed_source(observer: &Observer, dll: &Path, compiled: Option<&[PathBuf]>) -> Judged {
    let Some(compiled) = compiled else {
        return Judged {
            changed: None,
            build: None,
        };
    };
    let Ok(built) = observed::read_stamped_whole(observer, dll) else {
        return Judged {
            changed: None,
            build: None,
        };
    };
    Judged {
        changed: changed_in(observer, dll, &built.bytes, compiled),
        build: Some(built),
    }
}

/// [`changed_source`] of the DLL at `dll`, whose bytes are `bytes`.
fn changed_in(
    observer: &Observer,
    dll: &Path,
    bytes: &[u8],
    compiled: &[PathBuf],
) -> Option<PathBuf> {
    let image = crate::handlers::definition::pdb_image_for(dll, bytes, observer)?;
    let pdb = PortablePdb::read(&image).ok()?;
    let built_at = observed::modified_at(observer, dll).ok()?;
    let mut recorded: HashSet<PathKey> = HashSet::new();
    let mut every = Vec::new();
    for rid in 1..=pdb.document_count() {
        // A row this crate cannot read makes the whole file unread: a reader
        // that skipped it could skip the one that changed.
        let (Ok(name), Ok(checksum)) = (pdb.document_name(rid), pdb.document_checksum(rid)) else {
            return None;
        };
        let Some(checksum) = checksum else {
            continue;
        };
        every.push(checksum);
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
        if observed::modified_after(observer, source, built_at) != Ok(true) {
            return None;
        }
        let text = observed::read_to_string(observer, source).ok()?;
        changed(text.as_bytes(), &every).0.then(|| source.clone())
    })
}

/// Whether `bytes` are the bytes of none of `every`, with the number of
/// times they were hashed to tell: at most one for each algorithm.
fn changed(bytes: &[u8], every: &[SourceChecksum]) -> (bool, usize) {
    let of = ChecksumsOf::new(bytes);
    let changed = !every.iter().any(|checksum| of.is(checksum));
    (changed, of.hashed())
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
