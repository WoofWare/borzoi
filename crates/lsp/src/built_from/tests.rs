use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use borzoi_assembly::test_support::debug_file::{
    WrittenDocument, pe_naming_pdb, portable_pdb, sha1_of, sha256_of,
};
use borzoi_oracle_harness::hostile::{self, Dimension, coverage, name};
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

/// The time the build's DLL is given; a source is given one before or after.
fn built_at() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

fn set_modified(path: &Path, at: SystemTime) {
    host_fs::open_with(std::fs::File::options().write(true), path)
        .and_then(|file| file.set_modified(at))
        .unwrap_or_else(|e| panic!("set the time of {}: {e}", path.display()));
}

/// Write a build of the project: a debug file recording `documents` under
/// `pdb_id`, and a DLL naming it under [`ID`], modified at [`built_at`].
fn write_build(project: &Path, documents: &[WrittenDocument], pdb_id: [u8; 20]) -> PathBuf {
    let bin = project.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let pdb = bin.join("Lib.pdb");
    std::fs::write(&pdb, portable_pdb(pdb_id, documents)).expect("the debug file");
    let dll = bin.join("Lib.dll");
    std::fs::write(&dll, pe_naming_pdb(&pdb.display().to_string(), ID)).expect("the DLL");
    set_modified(&dll, built_at());
    dll
}

fn recorded(path: &Path, bytes: &[u8]) -> WrittenDocument {
    WrittenDocument {
        name: path.display().to_string(),
        checksum: Some(sha256_of(bytes)),
    }
}

/// Write `bytes` to `path`, modified `later` than the build or before it.
fn write_at(path: &Path, bytes: &[u8], later: bool) {
    std::fs::write(path, bytes).unwrap();
    let at = if later {
        built_at() + Duration::from_secs(60)
    } else {
        built_at() - Duration::from_secs(60)
    };
    set_modified(path, at);
}

fn answer(dll: &Path, compiled: Option<&[PathBuf]>) -> Option<PathBuf> {
    changed_source(&Unobserved::Harness.msbuild_observer(), dll, compiled)
}

/// A project compiling `Lib.fs`, built from `module Lib\n`, which is older
/// than the build.
fn one_source() -> (Fixture, PathBuf, PathBuf) {
    let f = fixture();
    let source = f.project.join("Lib.fs");
    write_at(&source, b"module Lib\n", false);
    let dll = write_build(&f.project, &[recorded(&source, b"module Lib\n")], ID);
    (f, source, dll)
}

#[test]
fn a_source_saved_with_other_bytes_after_the_build_has_changed() {
    let (_f, source, dll) = one_source();
    let list = [source.clone()];
    assert_eq!(answer(&dll, Some(&list)), None);
    write_at(&source, b"module Lib\n\n", true);
    assert_eq!(answer(&dll, Some(&list)), Some(source));
}

#[test]
fn a_rewrite_with_the_same_bytes_or_an_old_time_is_no_change() {
    let (_f, source, dll) = one_source();
    let list = [source.clone()];
    write_at(&source, b"module Lib\n", true);
    assert_eq!(
        answer(&dll, Some(&list)),
        None,
        "the same bytes, saved again"
    );
    write_at(&source, b"module Lib\n\n", false);
    assert_eq!(answer(&dll, Some(&list)), None, "other bytes, an old time");
}

#[test]
fn a_changed_file_the_library_does_not_compile_is_no_evidence() {
    let (_f, source, dll) = one_source();
    write_at(&source, b"module Lib\n\n", true);
    assert_eq!(answer(&dll, Some(&[])), None);
    assert_eq!(answer(&dll, None), None);
}

/// A source whose time cannot be read (here, a directory now, which
/// `modified_after` refuses as no regular file) says nothing either way: it is
/// not left out for, and the sources after it are still asked.
#[test]
fn a_source_whose_time_is_refused_is_no_evidence_and_the_next_is_asked() {
    let f = fixture();
    let gone = f.project.join("A.fs");
    let next = f.project.join("B.fs");
    write_at(&gone, b"module A\n", false);
    write_at(&next, b"module B\n", false);
    let dll = write_build(
        &f.project,
        &[
            recorded(&gone, b"module A\n"),
            recorded(&next, b"module B\n"),
        ],
        ID,
    );
    std::fs::remove_file(&gone).unwrap();
    std::fs::create_dir(&gone).unwrap();
    set_modified_dir(&gone, built_at() + Duration::from_secs(60));
    let list = [gone.clone(), next.clone()];
    assert_eq!(answer(&dll, Some(&list)), None, "the directory alone");
    write_at(&next, b"module B\n\n", true);
    assert_eq!(answer(&dll, Some(&list)), Some(next));
}

/// Give the directory `path` the time `at`, so that only its kind, and not
/// its time, can make its read fail.
fn set_modified_dir(path: &Path, at: SystemTime) {
    host_fs::open_with(std::fs::File::options().read(true), path)
        .and_then(|dir| dir.set_modified(at))
        .unwrap_or_else(|e| panic!("set the time of {}: {e}", path.display()));
}

#[test]
fn a_source_that_names_nothing_now_is_no_evidence() {
    let f = fixture();
    let feature = f.project.join("Feature");
    std::fs::create_dir_all(&feature).unwrap();
    let gone = feature.join("New.fs");
    write_at(&gone, b"module New\n", false);
    let dll = write_build(&f.project, &[recorded(&gone, b"module New\n")], ID);
    let list = [gone.clone()];
    std::fs::remove_file(&gone).unwrap();
    assert_eq!(answer(&dll, Some(&list)), None, "deleted");
    std::fs::remove_dir_all(&feature).unwrap();
    assert_eq!(
        answer(&dll, Some(&list)),
        None,
        "deleted with its directory"
    );
    std::fs::write(&feature, "a file where the directory was").unwrap();
    assert_eq!(answer(&dll, Some(&list)), None, "its directory now a file");
}

#[test]
fn a_build_that_is_not_the_dlls_own_is_no_evidence() {
    let f = fixture();
    let source = f.project.join("Lib.fs");
    write_at(&source, b"module Lib\n", true);
    let list = [source.clone()];
    let bin = f.project.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let dll = bin.join("Lib.dll");
    std::fs::write(&dll, pe_naming_pdb("/elsewhere/Lib.pdb", ID)).unwrap();
    set_modified(&dll, built_at());
    assert_eq!(answer(&dll, Some(&list)), None, "no debug file");
    let dll = write_build(&f.project, &[recorded(&source, b"other")], OTHER_ID);
    assert_eq!(answer(&dll, Some(&list)), None, "another build's");
    let dll = write_build(&f.project, &[recorded(&source, b"other")], ID);
    assert_eq!(answer(&dll, Some(&list)), Some(source), "its own");
}

/// A path map that records one source under another's path, or swaps the
/// two, cannot make an unchanged file look changed: its bytes are recorded,
/// under some path.
#[test]
fn bytes_the_build_recorded_under_any_path_are_no_change() {
    let f = fixture();
    let a = f.project.join("A/Test.fs");
    let b = f.project.join("B/Test.fs");
    for (path, text) in [(&a, b"module A\n"), (&b, b"module B\n")] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        write_at(path, text, true);
    }
    let list = [a.clone(), b.clone()];
    // A chain: `A` recorded as `B`, `B` as a path naming nothing.
    let chain = write_build(
        &f.project,
        &[
            recorded(&b, b"module A\n"),
            recorded(Path::new("/_/src/Test.fs"), b"module B\n"),
        ],
        ID,
    );
    assert_eq!(answer(&chain, Some(&list)), None, "a chain");
    // A swap.
    let swap = write_build(
        &f.project,
        &[recorded(&b, b"module A\n"), recorded(&a, b"module B\n")],
        ID,
    );
    assert_eq!(answer(&swap, Some(&list)), None, "a swap");
    // Saved with bytes no record holds: changed.
    write_at(&b, b"module B\nlet x = 1\n", true);
    assert_eq!(answer(&swap, Some(&list)), Some(b));
}

/// What `changed_source` answers, and the kinds of read it made of `path`,
/// sorted.
fn reads_of(dll: &Path, list: &[PathBuf], path: &Path) -> (Option<PathBuf>, Vec<&'static str>) {
    use borzoi_msbuild::observed::Observation;
    let observer = Unobserved::Harness.msbuild_observer();
    let answer = changed_source(&observer, dll, Some(list));
    let mut kinds = observer
        .finish()
        .0
        .reads()
        .iter()
        .filter(|read| read.path == path)
        .map(|read| match read.observation {
            Observation::ModifiedAfter { .. } => "modified after",
            Observation::Text(_) => "text",
            Observation::Prefix { .. } => "prefix",
            Observation::Stamp(_) => "stamp",
            _ => "other",
        })
        .collect::<Vec<_>>();
    kinds.sort_unstable();
    (answer, kinds)
}

/// An unchanged library's sources are asked only whether each was modified
/// after the DLL: no source's contents are read, and nothing whose stamp a watch
/// event names (which drops an env) is recorded of one. A newer source has
/// its contents read as text.
#[test]
fn a_source_older_than_the_build_is_asked_its_time_and_not_read() {
    let (_f, source, dll) = one_source();
    let list = [source.clone()];
    assert_eq!(
        reads_of(&dll, &list, &source),
        (None, vec!["modified after"]),
        "older than the build"
    );
    write_at(&source, b"module Lib\n", true);
    assert_eq!(
        reads_of(&dll, &list, &source),
        (None, vec!["modified after", "text"]),
        "newer, the same bytes"
    );
    write_at(&source, b"module Lib\n\n", true);
    assert_eq!(
        reads_of(&dll, &list, &source),
        (Some(source.clone()), vec!["modified after", "text"]),
        "newer, other bytes"
    );
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain("module Lib\n".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    write_at(&source, &utf16, true);
    assert_eq!(
        reads_of(&dll, &list, &source),
        (None, vec!["modified after", "text"]),
        "newer, not UTF-8: no evidence, and read once"
    );
}

/// The index of `checksums`.
fn index(checksums: impl IntoIterator<Item = SourceChecksum>) -> Recorded {
    let mut recorded = Recorded::default();
    for checksum in checksums {
        recorded.insert(checksum);
    }
    recorded
}

/// What [`changed`] finds, as `(changed, hashed, lookups)`.
fn found(bytes: &[u8], every: &Recorded) -> (bool, usize, usize) {
    let Found {
        changed,
        hashed,
        lookups,
    } = changed(bytes, every);
    (changed, hashed, lookups)
}

/// A file's bytes are hashed once for each algorithm, and looked up once for
/// each, however many documents the debug file records: counted, not timed.
#[test]
fn bytes_are_hashed_once_for_each_algorithm_the_build_used() {
    let bytes = b"module Lib\n";
    let many = |n: usize, f: fn(&[u8]) -> SourceChecksum| -> Vec<SourceChecksum> {
        (0..n).map(|i| f(format!("other {i}").as_bytes())).collect()
    };
    assert_eq!(
        found(bytes, &index([])),
        (true, 0, 0),
        "no records, no hash"
    );
    assert_eq!(
        found(bytes, &index(many(500, sha256_of))),
        (true, 1, 1),
        "500 SHA-256 records"
    );
    let mut mixed = many(250, sha256_of);
    mixed.extend(many(250, sha1_of));
    assert_eq!(
        found(bytes, &index(mixed.clone())),
        (true, 2, 2),
        "both algorithms"
    );
    mixed.push(sha1_of(bytes));
    assert_eq!(
        found(bytes, &index(mixed)),
        (false, 2, 2),
        "the last one matches"
    );
    let mut first = vec![sha256_of(bytes)];
    first.extend(many(500, sha1_of));
    assert_eq!(
        found(bytes, &index(first)),
        (false, 1, 1),
        "SHA-256 matches: SHA-1 is never computed"
    );
}

/// A build of N sources, every one saved again with its own bytes: judging
/// them all looks each up once, N lookups in all, where comparing each with
/// every recorded checksum would make N²/2 comparisons. Counted, not timed.
#[test]
fn every_source_saved_again_unchanged_costs_one_lookup_each() {
    for n in [1, 10, 1000] {
        let sources: Vec<Vec<u8>> = (0..n)
            .map(|i| format!("module Source{i}\n").into_bytes())
            .collect();
        let every = index(sources.iter().map(|bytes| sha256_of(bytes)));
        let (unchanged, hashed, lookups) =
            sources
                .iter()
                .fold((0, 0, 0), |(unchanged, hashed, lookups), bytes| {
                    let (changed, h, l) = found(bytes, &every);
                    (unchanged + usize::from(!changed), hashed + h, lookups + l)
                });
        assert_eq!((unchanged, hashed, lookups), (n, n, n), "{n} sources");
    }
}

/// A path the build recorded and the `Compile` item that names the same
/// file are compared as the platform compares paths: where it folds case,
/// a difference of case alone names the same file.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_recorded_name_and_its_item_spelt_in_another_case_are_one_source() {
    let (_f, source, dll) = one_source();
    let item = source.with_file_name("lib.fs");
    write_at(&source, b"module Lib\n\n", true);
    assert_eq!(answer(&dll, Some(std::slice::from_ref(&item))), Some(item));
}

/// Where the platform does not fold case, a `Compile` item spelt in another
/// case is another file.
#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn a_recorded_name_and_an_item_spelt_in_another_case_are_two_files() {
    let (_f, source, dll) = one_source();
    let item = source.with_file_name("lib.fs");
    write_at(&source, b"module Lib\n\n", true);
    write_at(&item, b"module Lib\n\n", true);
    assert_eq!(answer(&dll, Some(std::slice::from_ref(&item))), None);
}

#[test]
fn a_source_reached_through_a_link_is_the_item_it_names() {
    let (f, source, dll) = one_source();
    let link = f.root.join("LibLink");
    std::os::unix::fs::symlink(&f.project, &link).unwrap();
    let through = link.join("Lib.fs");
    write_at(&source, b"module Lib\n\n", true);
    assert_eq!(
        answer(&dll, Some(std::slice::from_ref(&through))),
        Some(through)
    );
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
            Content::MarkedUtf8 => [b"\xEF\xBB\xBF".as_slice(), text.as_bytes()].concat(),
            Content::Utf16 => [0xFF, 0xFE]
                .into_iter()
                .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
                .collect(),
            Content::Latin1 => [text.as_bytes(), b"// caf\xE9\n"].concat(),
        }
    }
}

/// What lies at a source's path when the build is read.
#[derive(Debug, Clone, Copy)]
enum FileState {
    /// The bytes built.
    Same,
    /// Other bytes.
    Edited,
    /// The bytes another source was built from.
    AnotherSources,
    Deleted,
    DirectoryGone,
    DirectoryNowFile,
    Unreadable,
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
    /// Whether the file is modified after the build.
    later: bool,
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
            2 => Just(FileState::Edited),
            1 => Just(FileState::AnotherSources),
            1 => Just(FileState::Deleted),
            1 => Just(FileState::DirectoryGone),
            1 => Just(FileState::DirectoryNowFile),
            1 => Just(FileState::Unreadable),
        ],
        any::<bool>(),
        any::<bool>(),
        prop_oneof![
            3 => Just(Listed::Directly),
            1 => Just(Listed::ThroughLink),
            1 => Just(Listed::Not)
        ],
    )
        .prop_map(|(content, state, later, sha1, listed)| Source {
            content,
            state,
            later,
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

/// The bytes source `i` was built from. One source's bytes, given to
/// another as [`FileState::AnotherSources`], are the next one's (or a byte
/// string no source holds, for the last).
fn built_bytes(case: &Case, i: usize) -> Vec<u8> {
    case.sources[i].content.bytes(i as u8)
}

fn other_bytes(case: &Case, i: usize) -> Vec<u8> {
    if i + 1 < case.sources.len() {
        built_bytes(case, i + 1)
    } else {
        b"no source's bytes\n".to_vec()
    }
}

/// Lay `case` out: its sources, its build and its `Compile` list.
fn lay_out(f: &Fixture, case: &Case) -> (PathBuf, Vec<PathBuf>) {
    std::os::unix::fs::symlink(&f.project, f.root.join("LibLink")).expect("the link");
    let mut documents = Vec::new();
    let mut list = Vec::new();
    for (i, source) in case.sources.iter().enumerate() {
        let (dir, linked) = source_dirs(f, i);
        std::fs::create_dir_all(&dir).expect("a source's directory");
        let path = dir.join(&source.name);
        let bytes = built_bytes(case, i);
        documents.push(WrittenDocument {
            name: path.display().to_string(),
            checksum: Some(if source.sha1 {
                sha1_of(&bytes)
            } else {
                sha256_of(&bytes)
            }),
        });
        list.extend(match source.listed {
            Listed::Directly => Some(path.clone()),
            Listed::ThroughLink => Some(linked.join(&source.name)),
            Listed::Not => None,
        });
        // A name that is not one path component (`..`, `a/b.fs`, one
        // holding a NUL) is recorded but never written to, so that nothing
        // outside the fixture is touched; nor is a name the file system
        // refuses.
        let component = name::Rendered::from_bytes(source.name.as_bytes())
            .component()
            .is_ok();
        if !component {
            continue;
        }
        let now = match source.state {
            FileState::Edited => [bytes.as_slice(), b"x"].concat(),
            FileState::AnotherSources => other_bytes(case, i),
            _ => bytes.clone(),
        };
        if std::fs::write(&path, &now).is_ok() {
            let _ =
                host_fs::open_with(std::fs::File::options().write(true), &path).and_then(|file| {
                    file.set_modified(if source.later {
                        built_at() + Duration::from_secs(60)
                    } else {
                        built_at() - Duration::from_secs(60)
                    })
                });
        }
        match source.state {
            FileState::Same | FileState::Edited | FileState::AnotherSources => {}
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
    (write_build(&f.project, &documents, case.pdb_id), list)
}

/// The rule, read, stat'd and hashed afresh with `std`: the first listed
/// source whose file is the one a record names, is newer than the build,
/// and holds UTF-8 text no record's checksum is of.
fn naive(f: &Fixture, case: &Case) -> Option<PathBuf> {
    if case.pdb_id != ID || !case.list_known {
        return None;
    }
    let every: Vec<Vec<u8>> = (0..case.sources.len())
        .map(|i| built_bytes(case, i))
        .collect();
    for (i, source) in case.sources.iter().enumerate() {
        let (dir, linked) = source_dirs(f, i);
        let path = dir.join(&source.name);
        let item = match source.listed {
            Listed::Directly => path.clone(),
            Listed::ThroughLink => linked.join(&source.name),
            Listed::Not => continue,
        };
        // Both resolve their directory and keep the file name.
        let resolve = |p: &Path| -> Option<PathBuf> {
            let dir = host_fs::canonicalize(p.parent()?).ok()?;
            Some(dir.join(p.file_name()?))
        };
        let (Some(path), Some(item_path)) = (resolve(&path), resolve(&item)) else {
            continue;
        };
        if !crate::paths::paths_equal(&path, &item_path) {
            continue;
        }
        let Ok(meta) = host_fs::metadata(&item) else {
            continue;
        };
        if meta.modified().map_or(true, |at| at <= built_at()) {
            continue;
        }
        let Ok(bytes) = host_fs::read(&item) else {
            continue;
        };
        if std::str::from_utf8(&bytes).is_err() {
            continue;
        }
        if !every.contains(&bytes) {
            return Some(item);
        }
    }
    None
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
    let run = |case: &Case, drawn: BTreeSet<Dimension>| -> Result<(), TestCaseError> {
        let f = fixture();
        let (dll, list) = lay_out(&f, case);
        let ours = answer(&dll, case.list_known.then_some(list.as_slice()));
        let theirs = naive(&f, case);
        census.reached(
            &drawn,
            if ours.is_some() {
                "changed"
            } else {
                "unchanged"
            },
        );
        prop_assert_eq!(ours, theirs, "{:?}", case);
        Ok(())
    };
    let mut runner = TestRunner::new(Config {
        cases: 256,
        failure_persistence: None,
        ..Config::default()
    });
    let mixed = (
        case(),
        any::<u64>(),
        proptest::collection::vec(any::<u64>(), 3),
    );
    runner
        .run(&mixed, |(mut case, mixes, picks)| {
            let mut drawn = BTreeSet::new();
            if hostile::mixes(mixes) {
                let named = case.pdb_id == ID && case.list_known;
                for (source, pick) in case.sources.iter_mut().zip(picks) {
                    let entry = &hostile[(pick % hostile.len() as u64) as usize];
                    source.name = entry.value.clone();
                    if named && source.listed != Listed::Not {
                        drawn.insert(entry.dimension);
                    }
                }
            }
            run(&case, drawn)
        })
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
        run(&case, BTreeSet::from([entry.dimension]))
            .unwrap_or_else(|e| panic!("{}: {e}", entry.value));
    }
    census.finish(REGENERATE);
}
