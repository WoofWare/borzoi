use std::collections::{BTreeSet, HashMap};

use borzoi_assembly::test_support::debug_file::{
    WrittenDocument, pe_naming_pdb, portable_pdb, sha1_of, sha256_of,
};
use borzoi_oracle_harness::hostile::{Dimension, coverage, name};
use proptest::prelude::*;
use proptest::strategy::ValueTree as _;
use proptest::test_runner::{Config, TestRunner};

use super::*;
use crate::observed::{Unobserved, host_fs};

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

const ID: [u8; 20] = [7; 20];
const OTHER_ID: [u8; 20] = [8; 20];

/// Write a build of the project: a debug file recording `documents` under
/// `pdb_id`, and a DLL naming it under [`ID`].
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

fn answer(
    dll: &Path,
    compiled: Option<&[PathBuf]>,
    buffers: &HashMap<PathBuf, Arc<str>>,
) -> Freshness {
    let reading = read_build(&Unobserved::Harness.msbuild_observer(), dll, compiled);
    freshness(
        &reading,
        |path| buffers.get(path),
        &mut BufferMemo::default(),
    )
}

/// A project compiling `Lib.fs`, built from `module Lib\n`.
fn one_source() -> (Fixture, PathBuf, PathBuf) {
    let f = fixture();
    let source = f.project.join("Lib.fs");
    std::fs::write(&source, "module Lib\n").unwrap();
    let dll = write_build(&f.project, &[recorded(&source, b"module Lib\n")], ID);
    (f, source, dll)
}

#[test]
fn a_compiled_source_that_gained_a_byte_has_changed() {
    let (_f, source, dll) = one_source();
    let list = [source.clone()];
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    std::fs::write(&source, "module Lib\n\n").unwrap();
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Changed(source)
    );
}

#[test]
fn a_changed_file_the_library_does_not_compile_is_no_evidence() {
    // The generated files under `obj` are compiled by the build but are no
    // `Compile` item of the evaluation, nor is a `#line` target.
    let (_f, source, dll) = one_source();
    std::fs::write(&source, "module Lib\n\n").unwrap();
    assert_eq!(
        answer(&dll, Some(&[]), &HashMap::new()),
        Freshness::Unchanged
    );
    assert_eq!(answer(&dll, None, &HashMap::new()), Freshness::Unchanged);
}

#[test]
fn a_source_that_names_nothing_now_is_no_evidence() {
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
    let list = [kept.clone(), gone.clone()];
    // Deleted, deleted with its directory, and its directory replaced by a
    // file: each names nothing, so none is evidence.
    std::fs::remove_file(&gone).unwrap();
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    std::fs::remove_dir_all(&feature).unwrap();
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    std::fs::write(&feature, "a file where the directory was").unwrap();
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    // A buffer open over the gone source changes nothing either.
    let buffers = HashMap::from([(gone.clone(), Arc::from("module New\nlet x = 1\n"))]);
    assert_eq!(answer(&dll, Some(&list), &buffers), Freshness::Unchanged);
}

#[test]
fn a_build_that_is_not_the_dlls_own_is_no_evidence() {
    let f = fixture();
    let source = f.project.join("Lib.fs");
    std::fs::write(&source, "module Lib\n").unwrap();
    let list = [source.clone()];
    // No debug file.
    let bin = f.project.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let dll = bin.join("Lib.dll");
    std::fs::write(&dll, pe_naming_pdb("/elsewhere/Lib.pdb", ID)).unwrap();
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    // A debug file of another build, recording other bytes.
    let dll = write_build(&f.project, &[recorded(&source, b"other")], OTHER_ID);
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    // The DLL's own, under a mapped path, recording other bytes.
    let mapped = WrittenDocument {
        name: "/_/Lib.fs".to_string(),
        checksum: Some(sha256_of(b"other")),
    };
    let dll = write_build(&f.project, &[mapped], ID);
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    // The DLL's own, recording other bytes: changed.
    let dll = write_build(&f.project, &[recorded(&source, b"other")], ID);
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Changed(source)
    );
}

#[test]
fn a_source_reached_through_a_link_is_the_item_it_names() {
    let (f, source, dll) = one_source();
    let link = f.root.join("LibLink");
    std::os::unix::fs::symlink(&f.project, &link).unwrap();
    let through = link.join("Lib.fs");
    std::fs::write(&source, "module Lib\n\n").unwrap();
    assert_eq!(
        answer(&dll, Some(std::slice::from_ref(&through)), &HashMap::new()),
        Freshness::Changed(through)
    );
}

#[test]
fn an_unedited_utf16_or_latin1_source_is_unchanged_whatever_its_buffer() {
    let f = fixture();
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain("module U\n".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let latin1 = b"module L\n// caf\xE9\n".to_vec();
    let mut list = Vec::new();
    let documents: Vec<WrittenDocument> = [("U.fs", &utf16), ("L.fs", &latin1)]
        .into_iter()
        .map(|(name, bytes)| {
            let path = f.project.join(name);
            std::fs::write(&path, bytes).unwrap();
            list.push(path.clone());
            recorded(&path, bytes)
        })
        .collect();
    let dll = write_build(&f.project, &documents, ID);
    let buffers: HashMap<PathBuf, Arc<str>> = list
        .iter()
        .map(|path| (path.clone(), Arc::from("edited")))
        .collect();
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Unchanged
    );
    assert_eq!(answer(&dll, Some(&list), &buffers), Freshness::Unchanged);
}

#[test]
fn an_unsaved_edit_changes_a_source_and_undoing_it_does_not() {
    let f = fixture();
    let source = f.project.join("Lib.fs");
    let bytes = b"\xEF\xBB\xBFmodule Lib\n";
    std::fs::write(&source, bytes).unwrap();
    let dll = write_build(&f.project, &[recorded(&source, bytes)], ID);
    let list = [source.clone()];
    let with = |text: &str| HashMap::from([(source.clone(), Arc::from(text))]);
    assert_eq!(
        answer(&dll, Some(&list), &with("module Lib\nlet x = 1\n")),
        Freshness::Changed(source.clone())
    );
    assert_eq!(
        answer(&dll, Some(&list), &with("module Lib\n")),
        Freshness::Unchanged
    );
}

#[test]
fn an_unchanged_buffer_is_hashed_once() {
    let (_f, source, dll) = one_source();
    let list = [source.clone()];
    let reading = read_build(&Unobserved::Harness.msbuild_observer(), &dll, Some(&list));
    let mut memo = BufferMemo::default();
    let text: Arc<str> = Arc::from("module Lib\nlet x = 1\n");
    for _ in 0..3 {
        assert_eq!(
            freshness(&reading, |_| Some(&text), &mut memo),
            Freshness::Changed(source.clone())
        );
    }
    assert_eq!(memo.hashed(), 1);
    // The same text in another buffer is hashed again: the memo holds the
    // buffer, not its text.
    let again: Arc<str> = Arc::from(&*text);
    freshness(&reading, |_| Some(&again), &mut memo);
    assert_eq!(memo.hashed(), 2);
}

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

#[derive(Debug, Clone, Copy)]
enum FileState {
    Same,
    Edited,
    MarkAdded,
    Deleted,
    DirectoryGone,
    DirectoryNowFile,
    Unreadable,
}

#[derive(Debug, Clone, Copy)]
enum Buffer {
    None,
    Same,
    Edited,
}

/// How the `Compile` list names a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listed {
    Directly,
    ThroughLink,
    Not,
}

#[derive(Debug, Clone)]
struct Source {
    content: Content,
    state: FileState,
    buffer: Buffer,
    sha1: bool,
    listed: Listed,
    name: String,
}

#[derive(Debug, Clone)]
struct Case {
    sources: Vec<Source>,
    pdb_id: [u8; 20],
    list_known: bool,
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
            1 => Just(FileState::DirectoryNowFile),
            1 => Just(FileState::Unreadable),
        ],
        prop_oneof![Just(Buffer::None), Just(Buffer::Same), Just(Buffer::Edited)],
        any::<bool>(),
        prop_oneof![
            3 => Just(Listed::Directly),
            1 => Just(Listed::ThroughLink),
            1 => Just(Listed::Not)
        ],
    )
        .prop_map(|(content, state, buffer, sha1, listed)| Source {
            content,
            state,
            buffer,
            sha1,
            listed,
            name: "Lib.fs".to_string(),
        })
}

fn case() -> impl Strategy<Value = Case> {
    (
        proptest::collection::vec(source(), 1..4),
        prop_oneof![5 => Just(ID), 1 => Just(OTHER_ID)],
        prop_oneof![5 => Just(true), 1 => Just(false)],
        prop_oneof![3 => Just(false), 1 => Just(true)],
    )
        .prop_map(|(sources, pdb_id, list_known, stray_relative)| Case {
            sources,
            pdb_id,
            list_known,
            stray_relative,
        })
}

/// Source `i`'s directory, and the same directory through the project's
/// link.
fn source_dirs(f: &Fixture, i: usize) -> (PathBuf, PathBuf) {
    let dir = format!("d{i}");
    (f.project.join(&dir), f.root.join("LibLink").join(&dir))
}

/// Lay `case` out: its sources, its build, its `Compile` list and its
/// buffers, keyed as the list spells each source.
fn lay_out(f: &Fixture, case: &Case) -> (PathBuf, Vec<PathBuf>, HashMap<PathBuf, Arc<str>>) {
    std::os::unix::fs::symlink(&f.project, f.root.join("LibLink")).expect("the link");
    let mut documents = Vec::new();
    let mut list = Vec::new();
    let mut buffers = HashMap::new();
    for (i, source) in case.sources.iter().enumerate() {
        // Each source in a directory of its own, so that its directory can
        // go.
        let (dir, linked) = source_dirs(f, i);
        std::fs::create_dir_all(&dir).expect("a source's directory");
        let path = dir.join(&source.name);
        let bytes = source.content.bytes(i as u8);
        // A name that is not one path component (`..`, `a/b.fs`, one
        // holding a NUL) is recorded but never written to, so that nothing
        // outside the fixture is touched; nor is a name the file system
        // refuses. Either source then names nothing, or whatever directory
        // the name reaches.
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
        let item = match source.listed {
            Listed::Directly => Some(path.clone()),
            Listed::ThroughLink => Some(linked.join(&source.name)),
            Listed::Not => None,
        };
        let text = String::from_utf8_lossy(bytes.strip_prefix(BOM).unwrap_or(&bytes)).into_owned();
        let key = item.clone().unwrap_or_else(|| path.clone());
        match source.buffer {
            Buffer::None => {}
            Buffer::Same => {
                buffers.insert(key, Arc::from(text));
            }
            Buffer::Edited => {
                buffers.insert(key, Arc::from(format!("{text}// edited\n")));
            }
        }
        list.extend(item);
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
            FileState::DirectoryNowFile => {
                std::fs::remove_dir_all(&dir).expect("the source's directory goes");
                std::fs::write(&dir, b"a file").expect("a file where it was");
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
    (
        write_build(&f.project, &documents, case.pdb_id),
        list,
        buffers,
    )
}

/// The rule, read and hashed afresh with `std`: the first source in the
/// list that names the file the build recorded, whose file is readable, and
/// that differs from it: in the buffer open over it, where the file is UTF-8
/// text (over one that is not, it is no evidence), else on disk.
fn naive(f: &Fixture, case: &Case, buffers: &HashMap<PathBuf, Arc<str>>) -> Freshness {
    if case.pdb_id != ID || !case.list_known {
        return Freshness::Unchanged;
    }
    for (i, source) in case.sources.iter().enumerate() {
        let (dir, linked) = source_dirs(f, i);
        let path = dir.join(&source.name);
        let item = match source.listed {
            Listed::Directly => path.clone(),
            Listed::ThroughLink => linked.join(&source.name),
            Listed::Not => continue,
        };
        let same_file = matches!(
            (host_fs::canonicalize(&path), host_fs::canonicalize(&item)),
            (Ok(a), Ok(b)) if a == b
        );
        if !same_file {
            continue;
        }
        let Ok(disk) = host_fs::read(&path) else {
            continue;
        };
        let recorded = source.content.bytes(i as u8);
        let text_on_disk = std::str::from_utf8(disk.strip_prefix(BOM).unwrap_or(&disk)).is_ok();
        let open = buffers.get(&item).or_else(|| buffers.get(&path));
        // An open buffer decides, whatever is on disk; over a file that is
        // not UTF-8 it cannot be judged, and is no evidence.
        let differs = match (open, text_on_disk) {
            (Some(text), true) => {
                text.as_bytes() != recorded.as_slice()
                    && [BOM, text.as_bytes()].concat() != recorded
            }
            (Some(_), false) => false,
            (None, _) => disk != recorded,
        };
        if differs {
            return Freshness::Changed(item);
        }
    }
    Freshness::Unchanged
}

fn label(answer: &Freshness) -> &'static str {
    match answer {
        Freshness::Changed(_) => "changed",
        Freshness::Unchanged => "unchanged",
    }
}

const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
                          built_from::tests::the_rule_agrees_with_hashing_everything_afresh";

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
        let (dll, list, buffers) = lay_out(&f, case);
        let ours = answer(&dll, case.list_known.then_some(list.as_slice()), &buffers);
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
    // Every hostile name, as each source's name of a generated case whose
    // debug file is the DLL's and whose list is known, each source listed,
    // so that each name is read.
    let mut runner = TestRunner::deterministic();
    for entry in &hostile {
        let mut case = case().new_tree(&mut runner).expect("a case").current();
        case.pdb_id = ID;
        case.list_known = true;
        for source in &mut case.sources {
            source.name = entry.value.clone();
            if source.listed == Listed::Not {
                source.listed = Listed::Directly;
            }
        }
        run(&case, Some(entry.dimension)).unwrap_or_else(|e| panic!("{}: {e}", entry.value));
    }
    census.finish(REGENERATE);
}

#[test]
fn the_memo_holds_only_live_buffers() {
    let (f, source, dll) = one_source();
    let others: Vec<PathBuf> = (0..3)
        .map(|i| {
            let path = f.project.join(format!("O{i}.fs"));
            std::fs::write(&path, format!("module O{i}\n")).unwrap();
            path
        })
        .collect();
    let mut documents = vec![recorded(&source, b"module Lib\n")];
    documents.extend(
        others
            .iter()
            .enumerate()
            .map(|(i, path)| recorded(path, format!("module O{i}\n").as_bytes())),
    );
    let dll = {
        let _ = dll;
        write_build(&f.project, &documents, ID)
    };
    let list: Vec<PathBuf> = std::iter::once(source.clone())
        .chain(others.clone())
        .collect();
    let reading = read_build(&Unobserved::Harness.msbuild_observer(), &dll, Some(&list));
    let mut memo = BufferMemo::default();
    // Many edits to every buffer: each text replaces the last.
    for edit in 0..50 {
        let buffers: HashMap<PathBuf, Arc<str>> = list
            .iter()
            .map(|path| {
                (
                    path.clone(),
                    Arc::from(format!("module X\nlet e = {edit}\n")),
                )
            })
            .collect();
        freshness(&reading, |path| buffers.get(path), &mut memo);
        assert!(memo.len() <= list.len(), "{} verdicts", memo.len());
    }
    // Every buffer closed: the next hash drops their verdicts.
    let one: Arc<str> = Arc::from("module Lib\n");
    freshness(&reading, |path| (path == source).then_some(&one), &mut memo);
    assert_eq!(memo.len(), 1, "only the open buffer's verdict is held");
}

/// Where a buffer is open over a source, its text decides, whatever is on
/// disk: a file edited under a buffer of the bytes built is unchanged, and
/// one as built under an edited buffer has changed.
#[test]
fn an_open_buffer_decides_whatever_is_on_disk() {
    let (_f, source, dll) = one_source();
    let list = [source.clone()];
    let with = |text: &str| HashMap::from([(source.clone(), Arc::from(text))]);
    std::fs::write(&source, "module Lib\nlet saved = 1\n").unwrap();
    assert_eq!(
        answer(&dll, Some(&list), &HashMap::new()),
        Freshness::Changed(source.clone())
    );
    assert_eq!(
        answer(&dll, Some(&list), &with("module Lib\n")),
        Freshness::Unchanged
    );
    std::fs::write(&source, "module Lib\n").unwrap();
    assert_eq!(
        answer(&dll, Some(&list), &with("module Lib\nlet unsaved = 1\n")),
        Freshness::Changed(source)
    );
}
