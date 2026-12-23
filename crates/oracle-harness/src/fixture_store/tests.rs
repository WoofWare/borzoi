use super::*;

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use proptest::prelude::*;

use crate::panic_silence::silence_panics_here;

/// A store in a directory of its own, collecting nothing on open.
fn store_in(dir: &tempfile::TempDir) -> FixtureStore {
    FixtureStore::open(&dir.path().join("store"), Duration::from_secs(1 << 40))
}

/// Every regular file under `dir`, by relative path, with its bytes.
fn on_disk(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![(dir.to_path_buf(), String::new())];
    while let Some((at, relative)) = pending.pop() {
        for entry in fs::read_dir(&at).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            let path = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            if entry.file_type().unwrap().is_dir() {
                pending.push((entry.path(), path));
            } else {
                found.insert(path, fs::read(entry.path()).unwrap());
            }
        }
    }
    found
}

/// The entries of the store at `root`: its digest-named directories.
fn entries(root: &Path) -> BTreeSet<String> {
    fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| is_digest(name))
        .collect()
}

/// Whether `f` panics, with the panic message kept off stderr.
fn panics(f: impl FnOnce()) -> bool {
    let _silence = silence_panics_here();
    catch_unwind(AssertUnwindSafe(f)).is_err()
}

/// A component: lower-case, so that two components differ in more than
/// case, with the characters a fixture name uses.
fn component() -> impl Strategy<Value = String> {
    "[a-z0-9_][a-z0-9_.-]{0,6}".prop_filter("not . or ..", |c| c != "." && c != "..")
}

/// A tree a store must hold: one to five files, no path naming another's
/// directory, contents of any bytes.
fn tree() -> impl Strategy<Value = Vec<(String, Vec<u8>)>> {
    prop::collection::btree_map(
        prop::collection::vec(component(), 1..=3).prop_map(|c| c.join("/")),
        prop::collection::vec(any::<u8>(), 0..64),
        1..=5,
    )
    .prop_filter("no file is another's directory", |files| {
        files.keys().all(|path| {
            !files
                .keys()
                .any(|other| other.len() > path.len() && other.starts_with(&format!("{path}/")))
        })
    })
    .prop_map(|files| files.into_iter().collect())
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// The entry holds exactly the tree, and each returned path is its
    /// file's, in the order given.
    #[test]
    fn a_tree_is_written_exactly(files in tree()) {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let written = store.tree(&files);
        let expected: BTreeMap<String, Vec<u8>> = files.iter().cloned().collect();
        prop_assert_eq!(on_disk(&written.root), expected);
        prop_assert_eq!(
            written.files,
            files.iter().map(|(p, _)| written.root.join(p)).collect::<Vec<_>>()
        );
        prop_assert_eq!(written.root.parent(), Some(store.root()));
    }

    /// The same tree, its files in any order, in this store or another at
    /// the same root, is the same entry.
    #[test]
    fn a_tree_names_its_entry_whatever_its_order(files in tree(), seed in any::<u64>()) {
        let dir = tempfile::tempdir().unwrap();
        let first = store_in(&dir).tree(&files);
        let mut shuffled = files.clone();
        let mut state = seed | 1;
        for i in (1..shuffled.len()).rev() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            shuffled.swap(i, (state % (i as u64 + 1)) as usize);
        }
        let again = store_in(&dir).tree(&shuffled);
        prop_assert_eq!(&first.root, &again.root);
        prop_assert_eq!(entries(dir.path().join("store").as_path()).len(), 1);
    }

    /// Two different trees are two entries, each holding its own tree.
    #[test]
    fn different_trees_are_different_entries(a in tree(), b in tree()) {
        let a_map: BTreeMap<String, Vec<u8>> = a.iter().cloned().collect();
        let b_map: BTreeMap<String, Vec<u8>> = b.iter().cloned().collect();
        prop_assume!(a_map != b_map);
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let written_a = store.tree(&a);
        let written_b = store.tree(&b);
        prop_assert_ne!(&written_a.root, &written_b.root);
        prop_assert_eq!(on_disk(&written_a.root), a_map);
        prop_assert_eq!(on_disk(&written_b.root), b_map);
    }

    /// An entry changed after it was written (a file's bytes, a file or an
    /// empty directory added, a file removed) is refused, never handed out.
    #[test]
    fn a_changed_entry_is_refused(files in tree(), change in 0..5u8) {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let written = store.tree(&files);
        match change {
            0 => fs::write(&written.files[0], b"changed\0").unwrap(),
            1 => fs::write(written.root.join("extra-file"), b"").unwrap(),
            2 => fs::remove_file(&written.files[0]).unwrap(),
            3 => fs::create_dir(written.root.join("extra-dir")).unwrap(),
            _ => fs::create_dir(written.files[0].parent().unwrap().join("extra-dir")).unwrap(),
        }
        // Changing a file's bytes to the bytes it held is no change.
        prop_assume!(change != 0 || files[0].1 != b"changed\0");
        let refused = panics(|| {
            store.tree(&files);
        });
        prop_assert!(refused, "a changed entry was handed out");
    }
}

/// A prefix as [`FixtureStore::file`] takes one, in both cases, so that
/// two prefixes can differ only in case.
fn prefix() -> impl Strategy<Value = String> {
    "[A-Za-z0-9_-]{0,8}"
}

fn extension() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9]{1,4}"
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// The file is `<prefix><digest>.<extension>` in the store's directory
    /// of files, holding the bytes asked for.
    #[test]
    fn a_file_is_written_exactly(
        prefix in prefix(),
        extension in extension(),
        contents in prop::collection::vec(any::<u8>(), 0..64),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let path = store.file(&prefix, &extension, &contents);
        let files = store.root().join(FILES);
        prop_assert_eq!(path.parent(), Some(files.as_path()));
        let name = path.file_name().unwrap().to_str().unwrap();
        prop_assert!(is_file_name(name), "{} is not a name the store writes", name);
        prop_assert_eq!(
            name,
            format!("{prefix}{}.{extension}", file_digest(&prefix, &extension, &contents))
        );
        prop_assert_eq!(fs::read(&path).unwrap(), contents);
    }

    /// The same request is the same file in another store at the same root;
    /// two different requests are two files whose names differ in more than
    /// case, each holding its own bytes.
    #[test]
    fn a_file_is_named_by_its_request(
        a in (prefix(), extension(), prop::collection::vec(any::<u8>(), 0..8)),
        b in (prefix(), extension(), prop::collection::vec(any::<u8>(), 0..8)),
        alias in any::<bool>(),
    ) {
        // Half the cases ask for `a` with its prefix's case changed.
        let b = if alias { (a.0.to_ascii_uppercase(), a.1.clone(), a.2.clone()) } else { b };
        let dir = tempfile::tempdir().unwrap();
        let first = store_in(&dir).file(&a.0, &a.1, &a.2);
        let again = store_in(&dir).file(&a.0, &a.1, &a.2);
        prop_assert_eq!(&first, &again);
        let other = store_in(&dir).file(&b.0, &b.1, &b.2);
        if a == b {
            prop_assert_eq!(&first, &other);
        } else {
            let (x, y) = (first.to_str().unwrap(), other.to_str().unwrap());
            prop_assert!(!x.eq_ignore_ascii_case(y), "{} and {} differ only in case", x, y);
            prop_assert_eq!(fs::read(&first).unwrap(), a.2);
            prop_assert_eq!(fs::read(&other).unwrap(), b.2);
        }
    }

    /// A file whose bytes changed after it was written is refused.
    #[test]
    fn a_changed_file_is_refused(contents in prop::collection::vec(any::<u8>(), 0..16)) {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let path = store.file("p_", "fs", &contents);
        let mut changed = contents.clone();
        changed.push(0);
        fs::write(&path, &changed).unwrap();
        let refused = panics(|| {
            store.file("p_", "fs", &contents);
        });
        prop_assert!(refused, "a changed file was handed out");
    }
}

#[test]
fn file_requests_outside_the_rules_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    for (prefix, extension) in [
        ("a/b", "fs"),
        ("../a", "fs"),
        (".hidden", "fs"),
        ("a.b", "fs"),
        ("a b", "fs"),
        ("é", "fs"),
        ("a\0", "fs"),
        ("a", ""),
        ("a", "f.s"),
        ("a", "fs/x"),
    ] {
        assert!(
            panics(|| {
                store.file(prefix, extension, b"");
            }),
            "{prefix:?} {extension:?} was accepted"
        );
    }
    assert!(
        fs::read_dir(store.root().join(FILES))
            .unwrap()
            .next()
            .is_none()
    );
}

/// A directory of files holding anything the store did not write is
/// refused when a store opens: a tool reading a fixture's neighbours (a
/// `global.json`, a `Directory.Build.props`) would read it.
#[test]
fn a_foreign_file_among_the_files_is_refused() {
    for foreign in ["global.json", "Directory.Build.props", "x.fs", "notes"] {
        let dir = tempfile::tempdir().unwrap();
        drop(store_in(&dir));
        fs::write(dir.path().join("store").join(FILES).join(foreign), "").unwrap();
        assert!(panics(|| drop(store_in(&dir))), "{foreign} was accepted");
    }
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let path = store.file("p_", "fs", b"x");
    drop(store);
    fs::create_dir(path.with_extension("d")).unwrap();
    assert!(panics(|| drop(store_in(&dir))), "a directory was accepted");
}

/// Writers racing on one file all get it, whole, and leave nothing staged.
#[test]
fn concurrent_writers_of_one_file_agree() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let contents = b"let a = 1\n".repeat(1000);
    let paths: Vec<PathBuf> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..16)
            .map(|_| s.spawn(|| store.file("race_", "fs", &contents)))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(paths.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(fs::read(&paths[0]).unwrap(), contents);
    let leftovers: Vec<_> = fs::read_dir(store.root())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(STAGING))
        .collect();
    assert!(leftovers.is_empty(), "staging left behind: {leftovers:?}");
}

/// The file digest is SHA-1 over the encoding [`file_digest`] documents,
/// pinned for one request.
#[test]
fn the_file_digest_is_pinned() {
    // Spelt out rather than read from `FILE_ENCODING`, as in
    // `the_digest_is_pinned`.
    let mut expected = Sha1::new();
    expected.update(b"borzoi-fixture-file-1\0");
    for part in [&b"p_"[..], b"fs", b"let x = 1\n"] {
        expected.update((part.len() as u64).to_le_bytes());
        expected.update(part);
    }
    let expected: String = expected
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(expected, "edb9dee6bc67ffa7fdae89f1e66ad06b88370e59");
    assert_eq!(file_digest("p_", "fs", b"let x = 1\n"), expected);
}

/// Moving a file between the paths of a tree changes the digest: the
/// encoding is not the multiset of contents.
#[test]
fn contents_are_bound_to_their_paths() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let one = store.tree(&[("a.fs", "1"), ("b.fs", "2")]);
    let other = store.tree(&[("a.fs", "2"), ("b.fs", "1")]);
    assert_ne!(one.root, other.root);
}

/// A boundary between a path and its contents cannot be moved: the lengths
/// are part of the encoding.
#[test]
fn a_path_cannot_borrow_from_its_contents() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let one = store.tree(&[("ab", "c")]);
    let other = store.tree(&[("a", "bc")]);
    assert_ne!(one.root, other.root);
}

#[test]
fn paths_outside_the_rules_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    for bad in [
        vec![("/abs.fs", "")],
        vec![("", "")],
        vec![("a//b.fs", "")],
        vec![("a/", "")],
        vec![("./a.fs", "")],
        vec![("a/../b.fs", "")],
        vec![("..", "")],
        vec![("a\0.fs", "")],
        vec![("a.fs", ""), ("a.fs", "")],
        vec![("a", ""), ("a/b.fs", "")],
        vec![("a/b", ""), ("a/b/c/d.fs", "")],
    ] {
        assert!(
            panics(|| {
                store.tree(&bad);
            }),
            "{bad:?} was accepted"
        );
    }
    let empty: [(&str, &str); 0] = [];
    assert!(
        panics(|| {
            store.tree(&empty);
        }),
        "an empty tree was accepted"
    );
    assert!(
        entries(store.root()).is_empty(),
        "a refused tree left an entry"
    );
}

/// Names that differ only in case: an exact tree where the file system
/// holds both, a refusal where it does not, and never one file standing for
/// both.
#[test]
fn names_differing_in_case_are_exact_or_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let files = [("A.fs", "upper"), ("a.fs", "lower")];
    let mut written = None;
    if !panics(|| written = Some(store.tree(&files))) {
        let written = written.expect("returned");
        assert_eq!(
            on_disk(&written.root),
            BTreeMap::from([
                ("A.fs".into(), b"upper".to_vec()),
                ("a.fs".into(), b"lower".to_vec())
            ])
        );
    } else {
        assert!(
            entries(store.root()).is_empty(),
            "a refused tree left an entry"
        );
    }
}

/// Writers racing on one tree all get the entry, whole, and leave no
/// staging directory behind.
#[test]
fn concurrent_writers_of_one_tree_agree() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let files = [("x/a.fs", "let a = 1\n"), ("b.fs", "let b = 2\n")];
    let roots: Vec<PathBuf> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..16)
            .map(|_| s.spawn(|| store.tree(&files).root))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(roots.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(
        on_disk(&roots[0]),
        BTreeMap::from([
            ("x/a.fs".into(), b"let a = 1\n".to_vec()),
            ("b.fs".into(), b"let b = 2\n".to_vec())
        ])
    );
    let leftovers: Vec<_> = fs::read_dir(store.root())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with(STAGING))
        .collect();
    assert!(leftovers.is_empty(), "staging left behind: {leftovers:?}");
}

/// Mark the entry `root` last used `ago` before now.
/// Set `path`'s modification time to `ago` before now.
fn backdate(path: &Path, ago: Duration) {
    File::open(path)
        .unwrap()
        .set_modified(SystemTime::now() - ago)
        .unwrap();
}

/// Mark `path`, of `store`, last used `ago` before now, keeping the
/// store's stamp no later than any entry's last use, as the store does: a
/// last use is otherwise never earlier than the stamp.
fn age(store: &FixtureStore, path: &Path, ago: Duration) {
    backdate(path, ago);
    let stamp = store.root().join(OLDEST_USE);
    let used = fs::metadata(path).unwrap().modified().unwrap();
    if fs::metadata(&stamp).unwrap().modified().unwrap() > used {
        File::open(&stamp).unwrap().set_modified(used).unwrap();
    }
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Opening with no other store open removes the entries and files unused
/// for the store's period and everything staged, and keeps the rest.
#[test]
fn an_unshared_open_collects_what_went_unused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let (stale, fresh) = {
        let store = FixtureStore::open(&root, 7 * DAY);
        let stale = [
            store.tree(&[("stale.fs", "1")]).root,
            store.file("stale_", "fs", b"1"),
        ];
        let fresh = [
            store.tree(&[("fresh.fs", "2")]).root,
            store.file("fresh_", "fs", b"2"),
        ];
        stale.iter().for_each(|p| age(&store, p, 8 * DAY));
        fresh.iter().for_each(|p| age(&store, p, 6 * DAY));
        fs::create_dir(store.root().join(format!("{STAGING}a-dead-process"))).unwrap();
        fs::write(store.root().join(format!("{STAGING}a-staged-file")), "").unwrap();
        (stale, fresh)
    };
    let store = FixtureStore::open(&root, 7 * DAY);
    for stale in &stale {
        assert!(
            !stale.exists(),
            "{} unused for 8 days survived",
            stale.display()
        );
    }
    for fresh in &fresh {
        assert!(
            fresh.exists(),
            "{} used 6 days ago was removed",
            fresh.display()
        );
    }
    for staged in ["a-dead-process", "a-staged-file"] {
        let staged = store.root().join(format!("{STAGING}{staged}"));
        assert!(!staged.exists(), "{} survived", staged.display());
    }
}

/// Asking for an entry or a file marks it used, so a later collection
/// keeps it.
#[test]
fn asking_for_an_entry_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let kept = {
        let store = FixtureStore::open(&root, 7 * DAY);
        let kept = [
            store.tree(&[("kept.fs", "1")]).root,
            store.file("kept_", "fs", b"1"),
        ];
        kept.iter().for_each(|p| age(&store, p, 8 * DAY));
        store.tree(&[("kept.fs", "1")]);
        store.file("kept_", "fs", b"1");
        kept
    };
    let _store = FixtureStore::open(&root, 7 * DAY);
    for kept in &kept {
        assert!(
            kept.exists(),
            "{} asked for just now was removed",
            kept.display()
        );
    }
}

/// While one store is open, another opening at the same root collects
/// nothing, however old: the open one may be reading any entry.
#[test]
fn an_open_store_keeps_every_entry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let holder = FixtureStore::open(&root, 7 * DAY);
    let held = [
        holder.tree(&[("held.fs", "1")]).root,
        holder.file("held_", "fs", b"1"),
    ];
    held.iter().for_each(|p| age(&holder, p, 365 * DAY));
    let second = FixtureStore::open(&root, Duration::ZERO);
    for held in &held {
        assert!(
            held.exists(),
            "{} was removed while a store was open",
            held.display()
        );
    }
    drop(holder);
    drop(second);
    let _third = FixtureStore::open(&root, Duration::ZERO);
    for held in &held {
        assert!(
            !held.exists(),
            "with no store open, {} survived",
            held.display()
        );
    }
}

/// An open collects nothing while the stamp says nothing can have gone
/// unused that long, without reading a single entry's time: an entry made
/// to look older than the stamp survives until the cutoff passes the stamp.
#[test]
fn collection_waits_for_the_stamp() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let entry = {
        let store = FixtureStore::open(&root, 7 * DAY);
        let entry = store.file("old_", "fs", b"1");
        backdate(&entry, 8 * DAY);
        entry
    };
    drop(FixtureStore::open(&root, 7 * DAY));
    assert!(
        entry.exists(),
        "a collection ran though the stamp said none was due"
    );
    drop(FixtureStore::open(&root, Duration::ZERO));
    assert!(
        !entry.exists(),
        "once the cutoff passed the stamp, no collection ran"
    );
}

/// A collection stamps the earliest last use of what it kept, so a later
/// open with a shorter period collects what that period makes stale.
#[test]
fn a_kept_entry_s_last_use_is_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let entry = {
        let store = FixtureStore::open(&root, 7 * DAY);
        let entry = store.file("kept_", "fs", b"1");
        age(&store, &entry, 6 * DAY);
        // Make the next open collect.
        backdate(&store.root().join(OLDEST_USE), 30 * DAY);
        entry
    };
    drop(FixtureStore::open(&root, 7 * DAY));
    assert!(entry.exists(), "an entry used 6 days ago was removed");
    drop(FixtureStore::open(&root, 5 * DAY));
    assert!(
        !entry.exists(),
        "the kept entry's last use was not remembered"
    );
}

/// A root with a file the .NET host searches for above it is refused.
#[test]
fn a_root_below_a_searched_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("global.json"), "{}").unwrap();
    assert!(panics(|| {
        FixtureStore::open(&dir.path().join("store"), DAY);
    }));
}

/// A root below a name the store does not search for opens: an
/// `.editorconfig` in a home directory does not refuse the shared store.
#[test]
fn a_root_below_an_editorconfig_opens() {
    for name in temp_root::NOT_SEARCHED_ABOVE_THE_FIXTURE_STORE {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(name), "").unwrap();
        let _store = FixtureStore::open(&dir.path().join("store"), DAY);
    }
}

/// The digest is SHA-1 over the encoding the module documents, pinned for
/// one tree so that the encoding cannot change without this test.
#[test]
fn the_digest_is_pinned() {
    let wanted = canonical(&[("b.fs", "2"), ("a.fs", "1")]);
    // Spelt out rather than read from `ENCODING`, so that a change to the
    // tag, which renames every tree, fails here until the pin is updated.
    let mut expected = Sha1::new();
    expected.update(b"borzoi-fixture-tree-1\0");
    for (path, contents) in [("a.fs", "1"), ("b.fs", "2")] {
        expected.update(4u64.to_le_bytes());
        expected.update(path);
        expected.update(1u64.to_le_bytes());
        expected.update(contents);
    }
    let expected: String = expected
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(expected, "2357b967d38352f6319559e92691ca46767a990e");
    assert_eq!(digest(&wanted), expected);
    assert!(is_digest(&expected));
}
