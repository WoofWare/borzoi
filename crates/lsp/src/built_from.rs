//! Whether a referenced F# library's sources have changed since the build
//! whose DLL is served (#1473).
//!
//! The F# compiler records, in the build's debug file, each source's path and
//! the checksum of its raw bytes (`checkSum` in `ilwritepdb.fs`;
//! `borzoi-assembly`'s `pdb_build_documents` holds the reader to real
//! builds). A library is out of date only when one of its sources is all of:
//!
//! - a `Compile` item of the library's current evaluation, the graph's own
//!   node for it, whose list the evaluation is sure of, and which is sure
//!   that the build hands the compiler no path map (no `PathMap`, no
//!   `DeterministicSourcePaths`, and no build code it does not see that
//!   could set either), so that each source is recorded under its own path;
//! - recorded by the served DLL's own debug file under a path that names
//!   that same file now;
//! - different now from the recorded checksum: in the buffer open over it,
//!   whose text is what the file holds (as LSP has it), whatever is on disk
//!   under it; or, where no buffer is open, on disk.
//!
//! Anything else is no evidence, and the library is served: a recorded path
//! that names nothing (a path map, a build made elsewhere, a source deleted
//! or renamed since), a recorded file that is not in the list (the generated
//! files under `obj`, a `#line` target), a list the evaluation is unsure of,
//! a debug file that is missing, unreadable or another build's, a build that
//! may map paths. Each part is a fact about the build that would run next,
//! so a library found out of date is one a rebuild changes, and a rebuild
//! always clears it: straight after a successful build every recorded source
//! holds the bytes it was built from.
//!
//! The rule's one assumption: the build being judged was made with the
//! properties the library's evaluation reads now. A DLL built under other
//! properties (another `PathMap` on the command line, say) may record its
//! sources under other paths, and is judged as if it had not.
//!
//! What this does not see: a source deleted, renamed or added since the
//! build; a changed `#if` symbol or any other project, package or compiler
//! change; a source open in a buffer over a file that is not UTF-8 (the
//! buffer decides, and its text cannot be held to a checksum of the file's
//! bytes);
//! and a source edited while the compiler ran (the checksum is taken when the
//! debug file is written).
//!
//! [`read_build`] reads the DLL, its debug file and each recorded source in
//! the list through the caller's observer, keeping verdicts, not bytes.
//! [`freshness`] is pure but for the buffers it hashes, which a
//! [`BufferMemo`] hashes once per buffer text.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use borzoi_assembly::pdb::{PortablePdb, SourceChecksum};
use borzoi_msbuild::observed::{self, Observer};

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// What reading a library's build found ([`read_build`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildReading {
    /// The build says nothing about the sources: no DLL, no debug file of
    /// its own, one that does not parse, or no source list to hold it to.
    NoEvidence,
    /// The sources that are in the library's `Compile` list and that the
    /// debug file records under a path naming them, each with what its file
    /// holds now.
    Recorded { sources: Vec<RecordedSource> },
}

/// A source the build recorded and the library compiles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedSource {
    /// The source as the library's `Compile` list spells it: the path a
    /// buffer over it is opened under.
    pub compiled: PathBuf,
    /// The source as the debug file records it, which names the same file.
    pub recorded: PathBuf,
    pub checksum: SourceChecksum,
    /// Whether the file holds the recorded bytes now, and whether it is
    /// UTF-8 text (with or without a byte-order mark).
    pub on_disk: OnDisk,
}

/// A recorded source's file, as [`read_build`] found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDisk {
    /// It holds the recorded bytes.
    Same { utf8: bool },
    /// It holds other bytes.
    Other { utf8: bool },
}

impl OnDisk {
    fn utf8(self) -> bool {
        match self {
            OnDisk::Same { utf8 } | OnDisk::Other { utf8 } => utf8,
        }
    }
}

/// Whether a library's sources have changed since its build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freshness {
    /// This source (as the `Compile` list spells it) differs from what the
    /// build recorded: the library is out of date.
    Changed(PathBuf),
    /// No source is seen to differ: the library is served.
    Unchanged,
}

fn is_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes.strip_prefix(BOM).unwrap_or(bytes)).is_ok()
}

/// Read the build whose DLL is `dll`, for a library whose evaluated `Compile`
/// list is `compiled` (`None` where the evaluation is unsure of it), through
/// `observer`: the DLL, its debug file (embedded, or the sidecar beside it
/// whose id is the DLL's), and each recorded source that is in the list.
/// A recorded path is matched to an item by its directory's real path and
/// its file name (`real_path`), so a source reached through a link to its
/// directory is the item it names; one that names nothing is no evidence,
/// and so is one spelt through a link to the file itself where the item is
/// not.
pub fn read_build(observer: &Observer, dll: &Path, compiled: Option<&[PathBuf]>) -> BuildReading {
    let Some(compiled) = compiled else {
        return BuildReading::NoEvidence;
    };
    let Ok(dll_bytes) = observed::read_stamped(observer, dll) else {
        return BuildReading::NoEvidence;
    };
    let Some(image) = crate::handlers::definition::pdb_image_for(dll, &dll_bytes, observer) else {
        return BuildReading::NoEvidence;
    };
    let Ok(pdb) = PortablePdb::read(&image) else {
        return BuildReading::NoEvidence;
    };
    let mut documents = Vec::new();
    for rid in 1..=pdb.document_count() {
        // A row this crate cannot read makes the whole file unread: what it
        // records of the rest is still the compiler's, but a reader that
        // skips rows it cannot read could skip the one that changed.
        let (Ok(name), Ok(checksum)) = (pdb.document_name(rid), pdb.document_checksum(rid)) else {
            return BuildReading::NoEvidence;
        };
        if let Some(checksum) = checksum {
            documents.push((PathBuf::from(name), checksum));
        }
    }
    let items: HashMap<PathBuf, &PathBuf> = compiled
        .iter()
        .filter_map(|item| Some((real_path(observer, item)?, item)))
        .collect();
    let mut seen = BTreeSet::new();
    let sources = documents
        .into_iter()
        .filter(|(path, _)| path.is_absolute())
        .filter_map(|(recorded, checksum)| {
            let real = real_path(observer, &recorded)?;
            let compiled = (*items.get(&real)?).clone();
            // The compiler records a file once; a second row naming it is
            // read once.
            if !seen.insert(real) {
                return None;
            }
            let bytes = observed::read_stamped(observer, &recorded).ok()?;
            let utf8 = is_utf8(&bytes);
            let on_disk = if checksum.is_checksum_of(&bytes) {
                OnDisk::Same { utf8 }
            } else {
                OnDisk::Other { utf8 }
            };
            Some(RecordedSource {
                compiled,
                recorded,
                checksum,
                on_disk,
            })
        })
        .collect();
    BuildReading::Recorded { sources }
}

/// `path` with its directory's real path: the file name is taken as spelt,
/// so the sources of one directory share one canonicalisation, and a link
/// to a directory reaches the item it names. `None` where the directory
/// resolves to nothing.
fn real_path(observer: &Observer, path: &Path) -> Option<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return None;
    };
    Some(observed::canonicalize(observer, dir).ok()?.join(name))
}

/// Each open buffer's verdict against a recorded checksum, kept while the
/// buffer's text is the same allocation, so an unchanged buffer is hashed
/// once. One entry per path, holding the buffer weakly: an entry whose buffer
/// was replaced or closed is dropped at the next hash, so the memo holds no
/// text and no more entries than there are paths with live buffers.
#[derive(Debug, Default, Clone)]
pub struct BufferMemo {
    verdicts: HashMap<PathBuf, BufferVerdict>,
    hashed: u64,
}

/// One buffer's verdict against one checksum.
#[derive(Debug, Clone)]
struct BufferVerdict {
    checksum: SourceChecksum,
    /// The buffer judged. A `Weak` keeps its allocation, so no later buffer
    /// can share its address while the entry stands.
    text: Weak<str>,
    matches: bool,
}

impl BufferMemo {
    /// How many buffer texts this memo has hashed.
    pub fn hashed(&self) -> u64 {
        self.hashed
    }

    /// How many verdicts it holds.
    pub fn len(&self) -> usize {
        self.verdicts.len()
    }

    /// Whether it holds no verdict.
    pub fn is_empty(&self) -> bool {
        self.verdicts.is_empty()
    }

    /// Whether `text`, with or without a byte-order mark, hashes to
    /// `checksum`.
    fn matches(&mut self, path: &Path, checksum: &SourceChecksum, text: &Arc<str>) -> bool {
        if let Some(held) = self.verdicts.get(path)
            && held.checksum == *checksum
            && std::ptr::addr_eq(held.text.as_ptr(), Arc::as_ptr(text))
        {
            return held.matches;
        }
        self.hashed += 1;
        let bytes = text.as_bytes();
        let marked = [BOM, bytes].concat();
        let matches = checksum.is_checksum_of(bytes) || checksum.is_checksum_of(&marked);
        self.verdicts.retain(|_, held| held.text.strong_count() > 0);
        self.verdicts.insert(
            path.to_path_buf(),
            BufferVerdict {
                checksum: *checksum,
                text: Arc::downgrade(text),
                matches,
            },
        );
        matches
    }
}

/// Whether `reading`'s library has changed since its build, given the open
/// buffers (`buffer`, by path; it answers `None` where no buffer is open
/// over the path, or where no buffers were given). Where a buffer is open
/// over a source, its text is what the file holds, as LSP has it, and it
/// decides, whatever is on disk under it: it differs where it hashes, with
/// or without a UTF-8 byte-order mark, to other than the recorded checksum.
/// Where the file under it is not UTF-8 text, the buffer's text cannot be
/// held to a checksum of the file's bytes, so that source is no evidence.
/// Where no buffer is open, the file decides.
pub fn freshness<'a>(
    reading: &BuildReading,
    buffer: impl Fn(&Path) -> Option<&'a Arc<str>>,
    memo: &mut BufferMemo,
) -> Freshness {
    let BuildReading::Recorded { sources } = reading else {
        return Freshness::Unchanged;
    };
    for source in sources {
        let open = buffer(&source.compiled).or_else(|| buffer(&source.recorded));
        let differs = match open {
            Some(text) if source.on_disk.utf8() => {
                !memo.matches(&source.compiled, &source.checksum, text)
            }
            Some(_) => false,
            None => matches!(source.on_disk, OnDisk::Other { .. }),
        };
        if differs {
            return Freshness::Changed(source.compiled.clone());
        }
    }
    Freshness::Unchanged
}

#[cfg(test)]
mod tests;
