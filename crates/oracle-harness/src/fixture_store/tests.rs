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

    /// An entry changed after it was written (a file's bytes, a file added
    /// or removed) is refused, never handed out.
    #[test]
    fn a_changed_entry_is_refused(files in tree(), change in 0..3u8) {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(&dir);
        let written = store.tree(&files);
        match change {
            0 => fs::write(&written.files[0], b"changed\0").unwrap(),
            1 => fs::write(written.root.join("extra-file"), b"").unwrap(),
            _ => fs::remove_file(&written.files[0]).unwrap(),
        }
        // Changing a file's bytes to the bytes it held is no change.
        prop_assume!(change != 0 || files[0].1 != b"changed\0");
        let refused = panics(|| {
            store.tree(&files);
        });
        prop_assert!(refused, "a changed entry was handed out");
    }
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
fn age(root: &Path, ago: Duration) {
    File::open(root)
        .unwrap()
        .set_modified(SystemTime::now() - ago)
        .unwrap();
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Opening with no other store open removes the entries unused for the
/// store's period and staging directories, and keeps the rest.
#[test]
fn an_unshared_open_collects_what_went_unused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let (stale, fresh) = {
        let store = FixtureStore::open(&root, 7 * DAY);
        let stale = store.tree(&[("stale.fs", "1")]).root;
        let fresh = store.tree(&[("fresh.fs", "2")]).root;
        age(&stale, 8 * DAY);
        age(&fresh, 6 * DAY);
        fs::create_dir(
            store
                .root()
                .join(format!("{STAGING}left-by-a-dead-process")),
        )
        .unwrap();
        (stale, fresh)
    };
    let store = FixtureStore::open(&root, 7 * DAY);
    assert!(!stale.exists(), "an entry unused for 8 days survived");
    assert!(fresh.exists(), "an entry used 6 days ago was removed");
    assert!(
        !store
            .root()
            .join(format!("{STAGING}left-by-a-dead-process"))
            .exists(),
        "a staging directory survived"
    );
}

/// Asking for an entry marks it used, so a later collection keeps it.
#[test]
fn asking_for_an_entry_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let entry = {
        let store = FixtureStore::open(&root, 7 * DAY);
        let entry = store.tree(&[("kept.fs", "1")]).root;
        age(&entry, 8 * DAY);
        store.tree(&[("kept.fs", "1")]);
        entry
    };
    let _store = FixtureStore::open(&root, 7 * DAY);
    assert!(entry.exists(), "an entry asked for just now was removed");
}

/// While one store is open, another opening at the same root collects
/// nothing, however old: the open one may be reading any entry.
#[test]
fn an_open_store_keeps_every_entry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let holder = FixtureStore::open(&root, 7 * DAY);
    let entry = holder.tree(&[("held.fs", "1")]).root;
    age(&entry, 365 * DAY);
    let _second = FixtureStore::open(&root, Duration::ZERO);
    assert!(
        entry.exists(),
        "an entry was removed while a store was open"
    );
    drop(holder);
    drop(_second);
    let _third = FixtureStore::open(&root, Duration::ZERO);
    assert!(!entry.exists(), "with no store open, an old entry survived");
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

/// The digest is SHA-1 over the encoding the module documents, pinned for
/// one tree so that the encoding cannot change without this test.
#[test]
fn the_digest_is_pinned() {
    let wanted = canonical(&[("b.fs", "2"), ("a.fs", "1")]);
    let mut expected = Sha1::new();
    expected.update(ENCODING);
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
    assert_eq!(digest(&wanted), expected);
    assert!(is_digest(&expected));
}
