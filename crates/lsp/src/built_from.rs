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
//! 2. a path the DLL's own debug file records names `F`, and `F`'s bytes now
//!    are not that record's checksum;
//! 3. `F`'s bytes match none of the checksums the build recorded, under any
//!    path;
//! 4. `F` was modified after the DLL was.
//!
//! Anything else is no evidence, and the library is served. By 3, a build
//! that recorded one source under another's path (a path map, from wherever
//! it came) cannot make an unchanged file look changed: its bytes are
//! recorded somewhere. By 4, neither can a build that compiled other bytes
//! than the file holds (a target that substitutes a source and maps its path
//! back): the file is older than the build. The one assumption: a build
//! leaves its sources as it compiled them.
//!
//! What this does not see: an unsaved edit, until it is saved; a source
//! deleted, renamed or added since the build; a file rewritten with its old
//! modification time, or edited back to bytes the build recorded; a changed
//! `#if` symbol, or any other project, package or compiler change; and a
//! source edited while the compiler ran.
//!
//! [`changed_source`] reads the DLL, its debug file (embedded, or the
//! sidecar beside it whose id is the DLL's), and each listed source the
//! debug file records, up to the first that has changed, through the
//! caller's observer: whole-file reads recorded with their stamps, so that a
//! cached answer is confirmed by a `stat` of each, and a source that appears
//! where none was moves it. Only a source newer than the DLL is hashed. A
//! source past the first that has changed is not read: whatever it holds,
//! the library stays left out until that one moves.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use borzoi_assembly::pdb::{PortablePdb, SourceChecksum};
use borzoi_msbuild::observed::{self, Observer};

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
    // Whole-file reads, recorded with the stamp (and so the modification
    // time) each was taken at: a later change to either, or a source that
    // appears where none was, moves what was read.
    let built = observed::read_stamped_whole(observer, dll).ok()?;
    let image = crate::handlers::definition::pdb_image_for(dll, &built.bytes, observer)?;
    let pdb = PortablePdb::read(&image).ok()?;
    let mut recorded: HashMap<PathBuf, Vec<SourceChecksum>> = HashMap::new();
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
            recorded.entry(real).or_default().push(checksum);
        }
    }
    compiled.iter().find_map(|source| {
        let checksums = recorded.get(&real_path(observer, source)?)?;
        let read = observed::read_stamped_whole(observer, source).ok()?;
        if read.stamp.mtime_ns <= built.stamp.mtime_ns {
            return None;
        }
        let bytes = read.bytes;
        let changed = !checksums.iter().any(|c| c.is_checksum_of(&bytes))
            && !every.iter().any(|c| c.is_checksum_of(&bytes));
        changed.then(|| source.clone())
    })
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
