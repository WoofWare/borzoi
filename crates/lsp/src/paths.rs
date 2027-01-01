//! Compare file names without reading the filesystem. A project can name a source
//! file before the build creates it.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// Remove `.` and cancel a name followed by `..`. Keep leading `..` in a relative
/// path and stop at the root in an absolute path. This operation ignores symbolic
/// links.
///
/// For example, a generated file in `obj` might contain `#line 1 "../Lexer.fsl"`.
/// Normalise `obj/../Lexer.fsl` so its diagnostics appear on `Lexer.fsl`.
///
/// ```
/// use borzoi::paths::lexically_normalize;
/// use std::path::Path;
///
/// let path = Path::new("obj/../Lexer.fsl");
/// assert_eq!(lexically_normalize(path), Path::new("Lexer.fsl"));
/// ```
pub fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                // At a root/prefix, `..` has nowhere to go; otherwise (a
                // relative remainder) keep it so it still climbs.
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(Component::ParentDir),
            },
            other => out.push(other),
        }
    }
    out
}

/// Compare two [normalised paths](lexically_normalize). Ignore ASCII case on macOS
/// and Windows. Use ordinary path equality elsewhere. The filesystem's actual case
/// sensitivity may differ from this convention.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
    } else {
        a == b
    }
}

/// A key for storing paths in a set or map. Choose [`path_dedup_key`] for
/// [`paths_equal`] or [`PathKey::spelt`] to keep distinct spellings separate. Both
/// accept non-UTF-8 paths.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathKey(OsString);

impl PathKey {
    /// Use this spelling to inspect path components, such as the parent directory.
    /// Keep the original path for opening the file because the key can change the
    /// case.
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }

    /// Keep the exact spelling, including case, doubled separators, `.` and any
    /// trailing separator.
    pub fn spelt(path: &Path) -> Self {
        PathKey(path.as_os_str().to_owned())
    }
}

/// Return the same key for two paths exactly when [`paths_equal`] considers them
/// equal. Use this to avoid visiting a file twice in a workspace search.
pub fn path_dedup_key(path: &Path) -> PathKey {
    if cfg!(any(windows, target_os = "macos")) {
        PathKey(ascii_case_fold(path))
    } else {
        PathKey(component_fold(path))
    }
}

/// The name that `path` ends in once it's normalised, in lower case, if it
/// consists of ASCII letters, digits, `.`, `_` and `-` only. `None` for any
/// other name: one file may have several such names, and which ones depends on
/// the file system, so we don't try to tell.
///
/// Two paths to one file never give two different names, unless the file itself
/// has two, through a hard link or a symbolic link to it.
pub fn plain_file_name(path: &Path) -> Option<String> {
    let path = lexically_normalize(path);
    let name = path.file_name()?.to_str()?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    // Windows drops a dot at the end.
    (name.chars().all(plain) && !name.ends_with('.')).then(|| name.to_ascii_lowercase())
}

/// The key where [`paths_equal`] compares the bytes ignoring ASCII case:
/// equal for two paths exactly when `eq_ignore_ascii_case` holds.
fn ascii_case_fold(path: &Path) -> OsString {
    path.as_os_str().to_ascii_lowercase()
}

/// The key where [`paths_equal`] is `Path`'s `==`: equal for two paths
/// exactly when their components are.
fn component_fold(path: &Path) -> OsString {
    path.components().collect::<PathBuf>().into_os_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{OsStr, OsString};

    /// If the file system here says that two names are one file, they're the same
    /// plain name or one of them isn't plain: for every two of the hostile
    /// library's names, their twins and ordinary ones. Which names are one file
    /// depends on the file system. So we also hold two names to it that differ
    /// only in ASCII case.
    #[cfg(unix)]
    #[test]
    fn two_names_of_one_file_are_never_two_plain_names() {
        use borzoi_oracle_harness::hostile::fs::{HostileFs, State};
        use borzoi_oracle_harness::hostile::name::{self, Rendered};
        use borzoi_oracle_harness::hostile::{Dimension, coverage};
        use std::collections::{BTreeMap, BTreeSet};
        use std::os::unix::fs::MetadataExt as _;
        let census = coverage::open(file!(), "names_of_one_file", &[]);
        // Each name, with the dimensions it was drawn for (none for our own).
        let mut names: BTreeMap<Rendered, BTreeSet<Dimension>> = [
            "Lib.fsproj",
            "lib.FSPROJ",
            "My.Lib_2-x.fsproj",
            "Lib2.fsproj",
            "Lib\u{1e9e}.fsproj",
            "Libss.fsproj",
        ]
        .into_iter()
        .map(|name| (Rendered::from_bytes(name), BTreeSet::new()))
        .collect();
        for entry in name::alphabet().entries() {
            let (stem, ext) = ("Lib", ".fsproj");
            let drawn = [
                Some(entry.value.render(stem, ext)),
                entry.value.twin(stem, ext),
            ];
            for name in drawn.into_iter().flatten() {
                if name.bytes() != b"Lib.fsproj" {
                    names.entry(name).or_default().insert(entry.dimension);
                }
            }
        }
        let files = HostileFs::new();
        let text = |name: &Rendered| name.to_str().map(str::to_ascii_lowercase);
        let key = |name: &Rendered| plain_file_name(&Path::new("/w").join(name.to_os_string()));
        let (mut one_file, mut apart) = (0, 0);
        for (at, (a, dimensions)) in names.iter().enumerate() {
            let placed = match files.place(format!("{at}"), a, State::Regular, b"") {
                Ok(placed) => placed,
                Err(refusal) => {
                    census.unmakeable(&refusal);
                    continue;
                }
            };
            let id = |path: &Path| {
                let file = crate::observed::host_fs::metadata(path).ok()?;
                Some((file.dev(), file.ino()))
            };
            let made = id(&placed.path).expect("the file is there");
            for b in names.keys() {
                let beside = b.component().ok().map(|b| placed.path.with_file_name(b));
                let same_file = beside.and_then(|path: PathBuf| id(&path)) == Some(made);
                let must = same_file || text(a) == text(b);
                let keys = [key(a), key(b)];
                let matches = keys[0].is_none() || keys[1].is_none() || keys[0] == keys[1];
                assert!(
                    !must || matches,
                    "{a:?} and {b:?}, one file here: {same_file}"
                );
                one_file += usize::from(same_file);
                apart += usize::from(!matches);
            }
            let outcome = if key(a).is_some() {
                "a plain name"
            } else {
                "may be any file's"
            };
            let ordinary = a.bytes() == b"Lib.fsproj";
            assert!(!ordinary || dimensions.is_empty(), "{dimensions:?}");
            census.reached(dimensions, outcome);
        }
        assert!(one_file > 50 && apart > 20, "{one_file}, {apart}");
        census.finish(
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
             paths::tests::two_names_of_one_file_are_never_two_plain_names",
        );
    }

    #[test]
    fn a_plain_file_name_is_the_last_one_of_the_normalised_path() {
        let of = |path: &str| plain_file_name(Path::new(path));
        for path in [
            "/w/Alt/LIB.fsproj",
            "../Lib/Lib.fsproj/dir/..",
            "Lib.fsproj/",
        ] {
            assert_eq!(of(path).as_deref(), Some("lib.fsproj"), "{path}");
        }
        for path in [
            "/",
            "..",
            "L b.fsproj",
            "L%62.fsproj",
            "Lib.fsproj.",
            "L\u{ed}b.fsproj",
        ] {
            assert_eq!(of(path), None, "{path}");
        }
    }

    /// The defining property: `path_dedup_key` agrees with `paths_equal` for
    /// every pair — same key exactly when the paths are equal under the
    /// platform's case rules.
    #[test]
    fn dedup_key_agrees_with_paths_equal() {
        let paths = [
            "/proj/Lib.fs",
            "/proj/lib.fs",
            "/proj/LIB.fs",
            "/proj/Other.fs",
            "/proj/sub/Lib.fs",
        ];
        for a in paths {
            for b in paths {
                let pa = Path::new(a);
                let pb = Path::new(b);
                assert_eq!(
                    path_dedup_key(pa) == path_dedup_key(pb),
                    paths_equal(pa, pb),
                    "key/equality disagree for {a:?} vs {b:?}"
                );
            }
        }
    }

    /// The command that regenerates the `path_dedup_key_names` census's
    /// manifest.
    const REGENERATE: &str = "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi --lib \
                              paths::tests::dedup_key_agrees_with_paths_equal_on_every_hostile_name";

    /// The spellings of `name` under a directory that the test compares: a
    /// plain path, the ones `Path`'s own equality reads apart from their
    /// bytes (a doubled separator, a `.`, a trailing separator), a relative
    /// one, one through a `..`, and each of those lexically normalised.
    fn placements(name: &OsStr) -> Vec<PathBuf> {
        let join = |prefix: &str, suffix: &str| {
            let mut path = OsString::from(prefix);
            path.push(name);
            path.push(suffix);
            PathBuf::from(path)
        };
        let spelt = [
            join("/proj/", ""),
            join("/proj//", ""),
            join("/proj/./", ""),
            join("/proj/", "/"),
            join("/proj/", "/."),
            join("proj/", ""),
            join("./proj/", ""),
            join("/proj/sub/../", ""),
            join("", ""),
        ];
        let normalised = spelt.iter().map(|path| lexically_normalize(path));
        let mut all: Vec<PathBuf> = spelt.iter().cloned().chain(normalised).collect();
        all.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
        all.dedup_by(|a, b| a.as_os_str() == b.as_os_str());
        all
    }

    /// The key's contract over every hostile file name
    /// (`borzoi_oracle_harness::hostile::name`), its twin (another case,
    /// another normal form) and the plain name, each in every
    /// [`placements`] spelling: for every pair, the two share a key exactly
    /// when [`paths_equal`] holds. A name that is not UTF-8 is among them, so
    /// two such names that differ (`Lib\xff.fs`, `Lib\xe9.fs`) must key apart.
    /// Each platform's fold is held to its relation on every platform too, so
    /// the one this platform does not use is checked here as well.
    #[test]
    fn dedup_key_agrees_with_paths_equal_on_every_hostile_name() {
        use borzoi_oracle_harness::hostile::name::{self, PLAIN};
        use borzoi_oracle_harness::hostile::{Dimension, coverage};
        use std::collections::{BTreeMap, BTreeSet};
        const STEM: &str = "Lib";
        const EXT: &str = ".fs";
        let census = coverage::open(file!(), "path_dedup_key_names", &[]);
        let plain = name::Name {
            parts: PLAIN,
            twin: None,
        };
        // Each name, with the dimension it was drawn for (none for the
        // harness's own).
        let mut names: Vec<(OsString, Option<Dimension>)> =
            vec![(plain.render(STEM, EXT).to_os_string(), None)];
        for entry in name::alphabet().entries() {
            if !entry.value.varies(STEM, EXT) {
                continue;
            }
            let rendered =
                std::iter::once(entry.value.render(STEM, EXT)).chain(entry.value.twin(STEM, EXT));
            names.extend(rendered.map(|r| (r.to_os_string(), Some(entry.dimension))));
        }
        let paths: Vec<(PathBuf, usize)> = names
            .iter()
            .enumerate()
            .flat_map(|(i, (name, _))| placements(name).into_iter().map(move |p| (p, i)))
            .collect();
        let keys: Vec<_> = paths.iter().map(|(path, _)| path_dedup_key(path)).collect();
        let ascii: Vec<_> = paths
            .iter()
            .map(|(path, _)| ascii_case_fold(path))
            .collect();
        let components: Vec<_> = paths.iter().map(|(path, _)| component_fold(path)).collect();
        let mut failures = Vec::new();
        // Per name, whether one of its spellings shares a key with a
        // spelling of other bytes. Two entries can render the same bytes
        // (`Libé.fs` is a case-fold and a normalisation entry), and such a
        // pair witnesses no fold.
        let mut shares = vec![false; names.len()];
        // Per fold, the byte-distinct pairs it keys together.
        let mut merged = BTreeMap::<&str, usize>::new();
        for (i, (a, name_a)) in paths.iter().enumerate() {
            for (j, (b, name_b)) in paths.iter().enumerate().skip(i + 1) {
                let distinct = a.as_os_str() != b.as_os_str();
                let same_key = keys[i] == keys[j];
                let checks = [
                    ("path_dedup_key", same_key, paths_equal(a, b)),
                    (
                        "ascii_case_fold",
                        ascii[i] == ascii[j],
                        a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
                    ),
                    ("component_fold", components[i] == components[j], a == b),
                ];
                for (fold, same, equal) in checks {
                    if same != equal {
                        failures.push(format!("{a:?} vs {b:?}: {fold} same {same}, equal {equal}"));
                    }
                    *merged.entry(fold).or_default() += usize::from(same && distinct);
                }
                if same_key && distinct {
                    shares[*name_a] = true;
                    shares[*name_b] = true;
                }
            }
        }
        for ((_, dimension), shares) in names.iter().zip(&shares) {
            let outcome = if *shares {
                "shares a key with another spelling"
            } else {
                "keyed apart from every other spelling"
            };
            census.reached(&dimension.iter().copied().collect::<BTreeSet<_>>(), outcome);
        }
        assert!(
            failures.is_empty(),
            "{} pairs disagree, among them:\n{}",
            failures.len(),
            failures
                .iter()
                .step_by(failures.len().div_ceil(12).max(1))
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
        // Not vacuous: each fold keys together some pair of byte-distinct
        // spellings (a case twin, a doubled separator), and byte-distinct
        // names that are not UTF-8 are compared.
        for fold in ["path_dedup_key", "ascii_case_fold", "component_fold"] {
            assert!(
                merged.get(fold).is_some_and(|n| *n > 0),
                "{fold} keys no two byte-distinct spellings together: {merged:?}"
            );
        }
        let not_utf8: BTreeSet<&OsString> = names
            .iter()
            .map(|(name, _)| name)
            .filter(|name| name.to_str().is_none())
            .collect();
        assert!(
            not_utf8.len() >= 2,
            "fewer than two distinct names that are not UTF-8"
        );
        census.finish(REGENERATE);
    }

    #[test]
    fn dedup_key_folds_case_per_platform() {
        let upper = path_dedup_key(Path::new("/proj/Lib.fs"));
        let lower = path_dedup_key(Path::new("/proj/lib.fs"));
        if cfg!(any(windows, target_os = "macos")) {
            assert_eq!(upper, lower, "case-insensitive platforms fold the key");
        } else {
            assert_ne!(upper, lower, "case-sensitive platforms keep distinct keys");
        }
    }
}
