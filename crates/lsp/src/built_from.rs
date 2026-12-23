//! Whether an F# library's sources have changed since the build that made
//! its DLL, read from the checksums its debug file records (#1473).
//!
//! A portable debug file records, for each document the compiler read, the
//! SHA-1 or SHA-256 of the file's raw bytes (`checkSum` in the compiler's
//! `ilwritepdb.fs`; `borzoi-assembly`'s `pdb_build_documents` holds real
//! builds to that). So a recorded source whose bytes now hash to something
//! else has changed since the build. Two steps, split at the effects:
//!
//! - [`read_build`] reads the DLL, its debug file and every recorded source
//!   through an [`Observer`], so each read joins the caller's read set, and
//!   compares each source's raw bytes with its checksum then and there. It
//!   keeps the verdicts, not the bytes.
//! - [`freshness`] is pure: from that reading and the open buffers it
//!   answers [`Freshness::Changed`], naming the file, [`Freshness::Unchanged`]
//!   or [`Freshness::NoEvidence`].
//!
//! **No evidence**: no debug file, or one that is not the DLL's (a sidecar
//! whose id is another build's), or one that cannot be read; or no recorded
//! source with a checksum lies inside the project's directory, both taken by
//! real path. The build was then made somewhere else, or its paths were
//! mapped (`/_/Lib.fs`), and its records say nothing about these files.
//!
//! **Changed**: some recorded source that has a checksum holds other bytes
//! now, or is gone (with or without its directory: a checkout that drops a
//! source drops its emptied directory too). A build whose `obj` directory
//! was deleted is therefore changed, a decline.
//!
//! **Unchanged**: anything else. A recorded document with no checksum is
//! ignored (fsc records `<project>/unknown` so, and a file a `#line` names
//! that did not exist at the build; one that did exist, such as the
//! `Lexer.fsl` of a generated lexer, gets its checksum and is a recorded
//! source like any other), and so is one whose name is not an absolute path, and one that
//! exists but cannot be read.
//!
//! An open buffer path-equal to a recorded source
//! ([`crate::vfs::Vfs::path_buffer`]) stands for the file: it matches when
//! its text, with or without a UTF-8 byte-order mark, hashes to the
//! checksum. The editor holds text, not bytes, so where the file on disk is
//! not UTF-8 (a UTF-16 or Latin-1 source, which the compiler reads and
//! hashes as raw bytes) the buffer cannot be compared and the disk decides.

use std::path::{Path, PathBuf};

use borzoi_assembly::pdb::{PortablePdb, SourceChecksum};
use borzoi_msbuild::observed::{self, Observer};

/// A UTF-8 byte-order mark.
const BOM: &[u8] = b"\xEF\xBB\xBF";

/// What [`read_build`] found of a DLL's build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildReading {
    /// No debug file of the DLL's own could be read: none embedded or
    /// beside it, one of another build, or one that does not parse.
    NoDebugFile,
    /// The debug file's recorded sources that have a checksum and an
    /// absolute name, in its `Document` table's order.
    Recorded(Vec<RecordedSource>),
}

/// A recorded source, as [`read_build`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedSource {
    /// The path the debug file records.
    pub path: PathBuf,
    /// The checksum it records.
    pub checksum: SourceChecksum,
    /// Whether its real path lies inside the project's directory's.
    pub in_project: bool,
    /// What lies at the path now.
    pub disk: OnDisk,
}

/// What lies at a recorded source's path now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDisk {
    /// A file whose bytes are the recorded ones.
    Same {
        /// Whether its bytes are UTF-8, after a byte-order mark if there is
        /// one: only then can a buffer stand for it.
        utf8: bool,
    },
    /// A file whose bytes are not the recorded ones.
    Other { utf8: bool },
    /// Nothing.
    Absent,
    /// Something that cannot be read as a file.
    Unreadable,
}

/// [`freshness`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freshness {
    /// This recorded source has changed since the build.
    Changed(PathBuf),
    /// No recorded source has changed.
    Unchanged,
    /// The build's records say nothing about these files.
    NoEvidence,
}

/// Whether `bytes` are UTF-8 text, after a byte-order mark if they start with
/// one.
fn is_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes.strip_prefix(BOM).unwrap_or(bytes)).is_ok()
}

/// Read the build that made `dll`, the output of the project in
/// `project_dir`: the DLL, its debug file ([`crate::handlers::definition::pdb_image_for`])
/// and every recorded source with a checksum and an absolute name, each
/// through `observer`.
pub fn read_build(observer: &Observer, dll: &Path, project_dir: &Path) -> BuildReading {
    let Ok(dll_bytes) = observed::read_stamped(observer, dll) else {
        return BuildReading::NoDebugFile;
    };
    let Some(image) = crate::handlers::definition::pdb_image_for(dll, &dll_bytes, observer) else {
        return BuildReading::NoDebugFile;
    };
    let Ok(pdb) = PortablePdb::read(&image) else {
        return BuildReading::NoDebugFile;
    };
    let mut documents = Vec::new();
    for rid in 1..=pdb.document_count() {
        let (Ok(name), Ok(checksum)) = (pdb.document_name(rid), pdb.document_checksum(rid)) else {
            return BuildReading::NoDebugFile;
        };
        if let Some(checksum) = checksum {
            documents.push((PathBuf::from(name), checksum));
        }
    }
    let project_real = observed::canonicalize(observer, project_dir).ok();
    let sources = documents
        .into_iter()
        .filter(|(path, _)| path.is_absolute())
        .map(|(path, checksum)| {
            let disk = match observed::read_stamped(observer, &path) {
                Ok(bytes) => {
                    let utf8 = is_utf8(&bytes);
                    if checksum.is_checksum_of(&bytes) {
                        OnDisk::Same { utf8 }
                    } else {
                        OnDisk::Other { utf8 }
                    }
                }
                Err(failure) if failure.is_absent() => OnDisk::Absent,
                Err(_) => OnDisk::Unreadable,
            };
            let in_project = project_real.as_deref().is_some_and(|project| {
                real_path(observer, &path).is_some_and(|real| real.starts_with(project))
            });
            RecordedSource {
                path,
                checksum,
                in_project,
                disk,
            }
        })
        .collect();
    BuildReading::Recorded(sources)
}

/// `path`'s real path: that of its deepest ancestor that resolves (itself,
/// where it does), with the rest of `path` after it. So a source deleted
/// with its directory still lies where its directory did.
fn real_path(observer: &Observer, path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|ancestor| {
        let real = observed::canonicalize(observer, ancestor).ok()?;
        let rest = path.strip_prefix(ancestor).ok()?;
        Some(if rest.as_os_str().is_empty() {
            real
        } else {
            real.join(rest)
        })
    })
}

/// Whether the build `reading` describes is out of date, given `buffer`,
/// the text of the open buffer path-equal to a path, if one is open.
pub fn freshness<'a>(
    reading: &BuildReading,
    buffer: impl Fn(&Path) -> Option<&'a str>,
) -> Freshness {
    let BuildReading::Recorded(sources) = reading else {
        return Freshness::NoEvidence;
    };
    if !sources.iter().any(|source| source.in_project) {
        return Freshness::NoEvidence;
    }
    let changed = sources.iter().find(|source| {
        let utf8_on_disk = match source.disk {
            OnDisk::Same { utf8 } | OnDisk::Other { utf8 } => Some(utf8),
            OnDisk::Absent | OnDisk::Unreadable => None,
        };
        // A buffer stands for the file unless the file's bytes are known
        // and are not text the buffer could hold.
        if utf8_on_disk != Some(false)
            && let Some(text) = buffer(&source.path)
        {
            let bytes = text.as_bytes();
            let marked = [BOM, bytes].concat();
            return !(source.checksum.is_checksum_of(bytes)
                || source.checksum.is_checksum_of(&marked));
        }
        match source.disk {
            OnDisk::Other { .. } | OnDisk::Absent => true,
            OnDisk::Same { .. } | OnDisk::Unreadable => false,
        }
    });
    match changed {
        Some(source) => Freshness::Changed(source.path.clone()),
        None => Freshness::Unchanged,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use borzoi_assembly::test_support::debug_file::{
        WrittenDocument, pe_naming_pdb, portable_pdb, sha1_of, sha256_of,
    };
    use borzoi_oracle_harness::hostile::{Dimension, coverage, name};
    use proptest::prelude::*;
    use proptest::strategy::ValueTree as _;
    use proptest::test_runner::{Config, TestRunner};

    use super::*;
    use crate::observed::host_fs;

    /// A library project's directory under a fresh real temporary directory,
    /// beside the directory the tests make a build elsewhere in.
    struct Fixture {
        _root: tempfile::TempDir,
        root: PathBuf,
        project: PathBuf,
    }

    fn fixture() -> Fixture {
        let root = tempfile::tempdir().expect("a temporary directory");
        let real = host_fs::canonicalize(root.path()).expect("its real path");
        let project = real.join("Lib");
        std::fs::create_dir_all(&project).expect("the project directory");
        Fixture {
            _root: root,
            root: real,
            project,
        }
    }

    /// The build's id, and a different one.
    const ID: [u8; 20] = [7; 20];
    const OTHER_ID: [u8; 20] = [8; 20];

    /// Write `Lib.dll` and its sidecar `Lib.pdb` under the project's `bin`,
    /// the debug file recording `documents` under id `pdb_id` and the DLL
    /// expecting `ID`. Returns the DLL's path.
    fn write_build(project: &Path, documents: &[WrittenDocument], pdb_id: [u8; 20]) -> PathBuf {
        let bin = project.join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        let pdb = bin.join("Lib.pdb");
        std::fs::write(&pdb, portable_pdb(pdb_id, documents)).expect("the debug file");
        let dll = bin.join("Lib.dll");
        std::fs::write(&dll, pe_naming_pdb(&pdb.display().to_string(), ID)).expect("the DLL");
        dll
    }

    fn recorded(path: &Path, bytes: &[u8]) -> WrittenDocument {
        WrittenDocument {
            name: path.display().to_string(),
            checksum: Some(sha256_of(bytes)),
        }
    }

    fn answer(project: &Path, dll: &Path, buffers: &HashMap<PathBuf, String>) -> Freshness {
        let reading = read_build(&Observer::new(), dll, project);
        freshness(&reading, |path| buffers.get(path).map(String::as_str))
    }

    #[test]
    fn a_source_that_gained_a_byte_has_changed() {
        let f = fixture();
        let source = f.project.join("Lib.fs");
        std::fs::write(&source, "module Lib\n").unwrap();
        let dll = write_build(&f.project, &[recorded(&source, b"module Lib\n")], ID);
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::Unchanged
        );
        std::fs::write(&source, "module Lib\n\n").unwrap();
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::Changed(source)
        );
    }

    /// A checkout that drops `Feature/New.fs` drops the emptied `Feature/`
    /// too: the source is gone, and so the build is out of date.
    #[test]
    fn a_source_gone_with_its_directory_has_changed() {
        let f = fixture();
        let kept = f.project.join("Lib.fs");
        std::fs::write(&kept, "module Lib\n").unwrap();
        let feature = f.project.join("Feature");
        std::fs::create_dir_all(&feature).unwrap();
        let gone = feature.join("New.fs");
        std::fs::write(&gone, "module New\n").unwrap();
        let dll = write_build(
            &f.project,
            &[
                recorded(&kept, b"module Lib\n"),
                recorded(&gone, b"module New\n"),
            ],
            ID,
        );
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::Unchanged
        );
        std::fs::remove_dir_all(&feature).unwrap();
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::Changed(gone)
        );
    }

    #[test]
    fn an_absent_unknown_with_no_checksum_changes_nothing() {
        let f = fixture();
        let source = f.project.join("Lib.fs");
        std::fs::write(&source, "module Lib\n").unwrap();
        let unknown = WrittenDocument {
            name: f.project.join("unknown").display().to_string(),
            checksum: None,
        };
        let dll = write_build(
            &f.project,
            &[recorded(&source, b"module Lib\n"), unknown],
            ID,
        );
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::Unchanged
        );
    }

    #[test]
    fn an_unedited_utf16_or_latin1_source_is_unchanged() {
        let f = fixture();
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("module U\n".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let latin1 = b"module L\n// caf\xE9\n".to_vec();
        let documents: Vec<WrittenDocument> = [("U.fs", &utf16), ("L.fs", &latin1)]
            .into_iter()
            .map(|(name, bytes)| {
                let path = f.project.join(name);
                std::fs::write(&path, bytes).unwrap();
                recorded(&path, bytes)
            })
            .collect();
        let dll = write_build(&f.project, &documents, ID);
        // A buffer cannot hold these bytes, so the disk decides even where
        // the buffer differs.
        let buffers: HashMap<PathBuf, String> = ["U.fs", "L.fs"]
            .into_iter()
            .map(|name| (f.project.join(name), "edited".to_string()))
            .collect();
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::Unchanged
        );
        assert_eq!(answer(&f.project, &dll, &buffers), Freshness::Unchanged);
    }

    #[test]
    fn an_unsaved_edit_changes_a_source_and_undoing_it_does_not() {
        let f = fixture();
        let source = f.project.join("Lib.fs");
        let bytes = b"\xEF\xBB\xBFmodule Lib\n";
        std::fs::write(&source, bytes).unwrap();
        let dll = write_build(&f.project, &[recorded(&source, bytes)], ID);
        let with = |text: &str| HashMap::from([(source.clone(), text.to_string())]);
        assert_eq!(
            answer(&f.project, &dll, &with("module Lib\nlet x = 1\n")),
            Freshness::Changed(source.clone())
        );
        // The buffer holds the text without its mark.
        assert_eq!(
            answer(&f.project, &dll, &with("module Lib\n")),
            Freshness::Unchanged
        );
    }

    #[test]
    fn a_build_with_no_evidence_here_says_nothing() {
        let f = fixture();
        let source = f.project.join("Lib.fs");
        std::fs::write(&source, "module Lib\n").unwrap();
        // No debug file.
        let bin = f.project.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let dll = bin.join("Lib.dll");
        std::fs::write(&dll, pe_naming_pdb("/elsewhere/Lib.pdb", ID)).unwrap();
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::NoEvidence
        );
        // A debug file of another build, recording an edit.
        let dll = write_build(&f.project, &[recorded(&source, b"other")], OTHER_ID);
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::NoEvidence
        );
        // Mapped paths, recording an edit.
        let mapped = WrittenDocument {
            name: "/_/Lib.fs".to_string(),
            checksum: Some(sha256_of(b"other")),
        };
        let dll = write_build(&f.project, &[mapped], ID);
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::NoEvidence
        );
        // A source of another directory, edited.
        let elsewhere = f.root.join("Elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("Lib.fs"), "edited").unwrap();
        let dll = write_build(
            &f.project,
            &[recorded(&elsewhere.join("Lib.fs"), b"module Lib\n")],
            ID,
        );
        assert_eq!(
            answer(&f.project, &dll, &HashMap::new()),
            Freshness::NoEvidence
        );
    }

    /// What a source's file holds when the build records it.
    #[derive(Debug, Clone, Copy)]
    enum Content {
        Utf8,
        MarkedUtf8,
        Utf16,
        Latin1,
    }

    impl Content {
        fn bytes(self, seed: u8) -> Vec<u8> {
            let text = format!("module M{seed}\nlet x = {seed}\n");
            match self {
                Content::Utf8 => text.into_bytes(),
                Content::MarkedUtf8 => [BOM, text.as_bytes()].concat(),
                Content::Utf16 => [0xFF, 0xFE]
                    .into_iter()
                    .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
                    .collect(),
                Content::Latin1 => [text.as_bytes(), b"// caf\xE9\n"].concat(),
            }
        }
    }

    /// What happens to a source's file after the build.
    #[derive(Debug, Clone, Copy)]
    enum FileState {
        Same,
        Edited,
        MarkAdded,
        Deleted,
        DirectoryGone,
        Unreadable,
    }

    /// The open buffer over a source, if any. A buffer edited and then
    /// edited back holds the text it started with: the pure part sees only
    /// the text, so `EditedBack` and `Same` agree by construction.
    #[derive(Debug, Clone, Copy)]
    enum Buffer {
        None,
        Same,
        Edited,
        EditedBack,
    }

    /// Where a source lies, and how the debug file spells its path.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Place {
        /// In the project, spelt by its real path.
        Project,
        /// In the project, spelt through a link to the project's directory.
        ProjectThroughLink,
        /// In a directory beside the project's.
        Elsewhere,
    }

    /// One recorded source of a case.
    #[derive(Debug, Clone)]
    struct Source {
        content: Content,
        state: FileState,
        buffer: Buffer,
        sha1: bool,
        place: Place,
        /// Its file name.
        name: String,
    }

    /// One case: the sources, the debug file's id, whether the project's
    /// directory is handed to [`read_build`] through a link to it, and
    /// whether the debug file also records a relative name (`Cargo.toml`,
    /// which the test process's directory holds) with another checksum.
    #[derive(Debug, Clone)]
    struct Case {
        sources: Vec<Source>,
        pdb_id: [u8; 20],
        project_through_link: bool,
        stray_relative: bool,
    }

    fn source() -> impl Strategy<Value = Source> {
        (
            prop_oneof![
                Just(Content::Utf8),
                Just(Content::MarkedUtf8),
                Just(Content::Utf16),
                Just(Content::Latin1)
            ],
            prop_oneof![
                3 => Just(FileState::Same),
                1 => Just(FileState::Edited),
                1 => Just(FileState::MarkAdded),
                1 => Just(FileState::Deleted),
                1 => Just(FileState::DirectoryGone),
                1 => Just(FileState::Unreadable),
            ],
            prop_oneof![
                Just(Buffer::None),
                Just(Buffer::Same),
                Just(Buffer::Edited),
                Just(Buffer::EditedBack)
            ],
            any::<bool>(),
            prop_oneof![
                3 => Just(Place::Project),
                1 => Just(Place::ProjectThroughLink),
                1 => Just(Place::Elsewhere)
            ],
        )
            .prop_map(|(content, state, buffer, sha1, place)| Source {
                content,
                state,
                buffer,
                sha1,
                place,
                name: "Lib.fs".to_string(),
            })
    }

    fn case() -> impl Strategy<Value = Case> {
        (
            proptest::collection::vec(source(), 1..4),
            prop_oneof![5 => Just(ID), 1 => Just(OTHER_ID)],
            any::<bool>(),
            prop_oneof![3 => Just(false), 1 => Just(true)],
        )
            .prop_map(
                |(sources, pdb_id, project_through_link, stray_relative)| Case {
                    sources,
                    pdb_id,
                    project_through_link,
                    stray_relative,
                },
            )
    }

    /// The directory each [`Place`] puts its sources under, as the debug
    /// file spells it, and the link to the project's directory.
    fn place_dir(f: &Fixture, place: Place) -> PathBuf {
        match place {
            Place::Project => f.project.clone(),
            Place::ProjectThroughLink => f.root.join("LibLink"),
            Place::Elsewhere => f.root.join("Elsewhere"),
        }
    }

    /// Lay `case` out under `f`, apply its file states, and return the DLL,
    /// the buffers, and the project's directory as [`read_build`] is handed
    /// it.
    fn lay_out(f: &Fixture, case: &Case) -> (PathBuf, HashMap<PathBuf, String>, PathBuf) {
        std::os::unix::fs::symlink(&f.project, f.root.join("LibLink")).expect("the link");
        let mut documents = Vec::new();
        let mut buffers = HashMap::new();
        for (i, source) in case.sources.iter().enumerate() {
            // Each source in a directory of its own, so that its directory
            // can go.
            let dir = place_dir(f, source.place).join(format!("d{i}"));
            std::fs::create_dir_all(&dir).expect("a source's directory");
            let path = dir.join(&source.name);
            let bytes = source.content.bytes(i as u8);
            // A name that is not one path component (`..`, `a/b.fs`, one
            // holding a NUL) is recorded but never written to, so that
            // nothing outside the fixture is touched; nor is a name the
            // file system refuses. Either source is then absent, or is
            // whatever directory the name reaches.
            let component = name::Rendered::from_bytes(source.name.as_bytes())
                .component()
                .is_ok();
            if component {
                let _ = std::fs::write(&path, &bytes);
            }
            documents.push(WrittenDocument {
                name: path.display().to_string(),
                checksum: Some(if source.sha1 {
                    sha1_of(&bytes)
                } else {
                    sha256_of(&bytes)
                }),
            });
            let text =
                String::from_utf8_lossy(bytes.strip_prefix(BOM).unwrap_or(&bytes)).into_owned();
            match source.buffer {
                Buffer::None => {}
                Buffer::Same | Buffer::EditedBack => {
                    buffers.insert(path.clone(), text.clone());
                }
                Buffer::Edited => {
                    buffers.insert(path.clone(), format!("{text}// edited\n"));
                }
            }
            match source.state {
                _ if !component => {}
                FileState::Same => {}
                FileState::Edited => {
                    let _ = std::fs::write(&path, [bytes.as_slice(), b"x"].concat());
                }
                FileState::MarkAdded => {
                    let _ = std::fs::write(&path, [BOM, bytes.as_slice()].concat());
                }
                FileState::Deleted => {
                    let _ = std::fs::remove_file(&path);
                }
                FileState::DirectoryGone => {
                    std::fs::remove_dir_all(&dir).expect("the source's directory goes");
                }
                FileState::Unreadable => {
                    use std::os::unix::fs::PermissionsExt as _;
                    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000));
                }
            }
        }
        if case.stray_relative {
            documents.push(WrittenDocument {
                name: "Cargo.toml".to_string(),
                checksum: Some(sha256_of(b"other")),
            });
        }
        let dll = write_build(&f.project, &documents, case.pdb_id);
        let handed = if case.project_through_link {
            f.root.join("LibLink")
        } else {
            f.project.clone()
        };
        (dll, buffers, handed)
    }

    /// The rule, computed afresh from the files and the case: every recorded
    /// source read and hashed again with `std`, no observer, no reading kept,
    /// and whether it lies in the project taken from where the case put it.
    /// A relative name is no source.
    fn naive(f: &Fixture, case: &Case, buffers: &HashMap<PathBuf, String>) -> Freshness {
        if case.pdb_id != ID {
            return Freshness::NoEvidence;
        }
        let mut any_in_project = false;
        let mut changed = None;
        for (i, source) in case.sources.iter().enumerate() {
            let path = place_dir(f, source.place)
                .join(format!("d{i}"))
                .join(&source.name);
            let recorded = source.content.bytes(i as u8);
            // A hostile name can leave the directory it is joined to (`..`,
            // a leading `/`): it is in the project where its real path is.
            let left = source.name.starts_with('/') || source.name.split('/').any(|c| c == "..");
            any_in_project |= if left {
                let project = host_fs::canonicalize(&f.project).expect("the project's real path");
                host_fs::canonicalize(&path).is_ok_and(|real| real.starts_with(&project))
            } else {
                source.place != Place::Elsewhere
            };
            let disk = host_fs::read(&path);
            let text_on_disk = match &disk {
                Ok(bytes) => std::str::from_utf8(bytes.strip_prefix(BOM).unwrap_or(bytes)).is_ok(),
                Err(_) => true,
            };
            let differs = match (buffers.get(&path), text_on_disk) {
                (Some(text), true) => {
                    text.as_bytes() != recorded.as_slice()
                        && [BOM, text.as_bytes()].concat() != recorded
                }
                _ => match &disk {
                    Ok(bytes) => *bytes != recorded,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                    Err(_) => false,
                },
            };
            if differs && changed.is_none() {
                changed = Some(path);
            }
        }
        match (any_in_project, changed) {
            (false, _) => Freshness::NoEvidence,
            (true, Some(path)) => Freshness::Changed(path),
            (true, None) => Freshness::Unchanged,
        }
    }

    fn label(answer: &Freshness) -> &'static str {
        match answer {
            Freshness::Changed(_) => "changed",
            Freshness::Unchanged => "unchanged",
            Freshness::NoEvidence => "no evidence",
        }
    }

    const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
                              built_from::tests::the_rule_agrees_with_hashing_everything_afresh";

    /// [`read_build`] and [`freshness`] agree with [`naive`] over generated
    /// contents, file states, buffers and debug files, and with every
    /// hostile file name that is text (a document's name is UTF-8 in a
    /// portable debug file) as a source's name.
    #[test]
    fn the_rule_agrees_with_hashing_everything_afresh() {
        let census = coverage::open(
            file!(),
            "built_from_names",
            &[(
                Dimension::NonUtf8,
                "a portable debug file records a document's name as UTF-8",
            )],
        );
        let hostile = name::as_text("Lib", ".fs");
        let run = |case: &Case, dimension: Option<Dimension>| -> Result<(), TestCaseError> {
            let f = fixture();
            let (dll, buffers, handed) = lay_out(&f, case);
            let ours = answer(&handed, &dll, &buffers);
            let theirs = naive(&f, case, &buffers);
            census.reached(
                &dimension.into_iter().collect::<BTreeSet<_>>(),
                label(&ours),
            );
            prop_assert_eq!(ours, theirs, "{:?}", case);
            Ok(())
        };
        let mut runner = TestRunner::new(Config {
            cases: 256,
            failure_persistence: None,
            ..Config::default()
        });
        runner
            .run(&case(), |case| run(&case, None))
            .unwrap_or_else(|e| panic!("{e}"));
        // Every hostile name, as each source's name of a generated case
        // whose debug file is the DLL's and whose sources lie in the
        // project, so that each name is read.
        let mut runner = TestRunner::deterministic();
        for entry in &hostile {
            let mut case = case().new_tree(&mut runner).expect("a case").current();
            case.pdb_id = ID;
            for source in &mut case.sources {
                source.name = entry.value.clone();
                if source.place == Place::Elsewhere {
                    source.place = Place::Project;
                }
            }
            run(&case, Some(entry.dimension)).unwrap_or_else(|e| panic!("{}: {e}", entry.value));
        }
        census.finish(REGENERATE);
    }
}
