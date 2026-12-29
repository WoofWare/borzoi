//! The hash maps and sets sema builds.
//!
//! Resolution and inference hash short keys at a high rate (names, name
//! paths, text ranges, ids), and std's default SipHash-1-3 spends a tenth of
//! the analysis's CPU doing it. `foldhash`'s fast hasher takes resolution
//! over the compiler's own sources (`examples/phase_timings.rs`) about 10%
//! faster, as fast as the unseeded FxHash.
//!
//! It keeps the two properties of std's `RandomState` that matter here. Each
//! process draws a random seed, so a workspace cannot pick identifiers that
//! all collide and make every lookup linear; and iteration order still varies
//! from run to run, so no output can come to depend on it unnoticed.
//!
//! Every map and set in the crate uses these aliases; mixing them with std's
//! default-hashed types is a type error wherever the two meet. Build one with
//! `default()` (or `collect`, `from_iter`), not `new()`, which std defines only
//! for `RandomState`.

/// The hasher factory behind [`HashMap`] and [`HashSet`].
pub type BuildHasher = foldhash::fast::RandomState;

/// A [`std::collections::HashMap`] hashed with [`BuildHasher`].
pub type HashMap<K, V> = std::collections::HashMap<K, V, BuildHasher>;

/// A [`std::collections::HashSet`] hashed with [`BuildHasher`].
pub type HashSet<T> = std::collections::HashSet<T, BuildHasher>;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    /// Source files that name std's default-hashed types, each with why.
    const EXEMPT: &[(&str, &str)] = &[(
        "recovery.rs",
        "takes borzoi_cst's preprocessor symbol set, which is std-hashed, and only passes it on",
    )];

    /// A map or set of std's default-hashed type compiles anywhere it meets
    /// nothing of ours, and silently hashes with SipHash; so every source file
    /// is scanned for the std spelling.
    #[test]
    fn sema_hashes_only_through_the_aliases() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        for path in rust_files(&src) {
            let rel = path.strip_prefix(&src).expect("under src");
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel == "hash.rs" || EXEMPT.iter().any(|(f, _)| *f == rel) {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read a source file");
            for spelling in std_hash_collection_sites(&text) {
                offenders.push(format!("{rel}: {spelling}"));
            }
        }
        assert!(
            offenders.is_empty(),
            "use crate::hash::{{HashMap, HashSet}}, not std's default-hashed types, at:\n{}",
            offenders.join("\n")
        );
    }

    /// Each exemption still names std's types, so none outlives its reason.
    #[test]
    fn every_exemption_is_live() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for (file, why) in EXEMPT {
            let text = std::fs::read_to_string(src.join(file)).expect("read an exempt file");
            assert!(
                !std_hash_collection_sites(&text).is_empty(),
                "{file} is exempt ({why}) but no longer names std's hash collections"
            );
        }
    }

    #[test]
    fn the_scan_sees_each_spelling() {
        for text in [
            "use std::collections::HashMap;",
            "use std::{collections::HashMap};",
            "use std::{fmt, collections::{HashSet as Set, BTreeSet}};",
            "use std::collections as c; use c::HashMap;",
            "use std::{collections::{self as maps}}; type T = maps::HashSet<u8>;",
            "use std as lib; use lib::collections::HashSet;",
            "use std::collections; type T = collections::HashMap<u8,u8>;",
            "use ::std :: collections :: HashSet as Set;",
            "use std::collections::{BTreeSet, HashSet};",
            "fn f() { let m: std::collections::HashMap<u32, u32> = Default::default(); }",
            "use std::collections::hash_map::Entry;\nuse std::collections::HashSet;",
            "use std::collections::{\n    BTreeMap,\n    HashSet,\n};",
            "use std::collections::{hash_map::{Entry, OccupiedEntry}, HashMap};",
        ] {
            assert_eq!(std_hash_collection_sites(text).len(), 1, "{text}");
        }
        for text in [
            "use std::collections::BTreeSet;",
            "use std::collections::hash_map::Entry;",
            "use std::collections::{hash_map::Entry, BTreeMap};",
            "use crate::hash::{HashMap, HashSet};",
            "use std::{collections::{hash_map::Entry, BTreeSet}};",
            "use std::collections as c; use c::BTreeMap;",
            "use other::collections::HashSet;",
            "use std::collections::HashMapEntry;",
            "const S: &str = \"std::collections::HashSet\";",
        ] {
            assert!(std_hash_collection_sites(text).is_empty(), "{text}");
        }
    }

    /// Expand use groups before matching paths. Collect module aliases
    /// first because a use can follow the path it brings into scope.
    fn std_hash_collection_sites(text: &str) -> Vec<String> {
        use syn::UseTree;
        use syn::visit::{self, Visit};

        #[derive(Default)]
        struct Paths {
            imports: Vec<(String, String)>,
            paths: Vec<String>,
        }

        impl Paths {
            fn import(&mut self, prefix: &str, tree: &UseTree) {
                let join = |name: &str| match (prefix, name) {
                    (_, "self") => prefix.to_owned(),
                    ("", _) => name.to_owned(),
                    _ => format!("{prefix}::{name}"),
                };
                match tree {
                    UseTree::Path(p) => self.import(&join(&p.ident.to_string()), &p.tree),
                    UseTree::Name(n) => {
                        let path = join(&n.ident.to_string());
                        let local = path.rsplit("::").next().unwrap().to_owned();
                        self.imports.push((path, local));
                    }
                    UseTree::Rename(r) => self
                        .imports
                        .push((join(&r.ident.to_string()), r.rename.to_string())),
                    UseTree::Group(g) => {
                        for item in &g.items {
                            self.import(prefix, item);
                        }
                    }
                    UseTree::Glob(_) => self.paths.push(join("*")),
                }
            }
        }

        impl<'ast> Visit<'ast> for Paths {
            fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
                self.import("", &item.tree);
            }

            fn visit_path(&mut self, path: &'ast syn::Path) {
                self.paths.push(
                    path.segments
                        .iter()
                        .map(|s| s.ident.to_string())
                        .collect::<Vec<_>>()
                        .join("::"),
                );
                visit::visit_path(self, path);
            }
        }

        let mut found = Paths::default();
        found.visit_file(&syn::parse_file(text).expect("parse Rust source"));
        let mut std_names = vec!["std"];
        for (path, local) in &found.imports {
            if path == "std" {
                std_names.push(local);
            }
        }
        let collections = |path: &str| {
            path.split_once("::")
                .is_some_and(|(root, tail)| std_names.contains(&root) && tail == "collections")
        };
        let modules: Vec<_> = found
            .imports
            .iter()
            .filter(|(path, _)| collections(path))
            .map(|(_, local)| local.as_str())
            .collect();
        let forbidden = |path: &String| {
            let mut parts = path.split("::");
            let root = parts.next().unwrap();
            if std_names.contains(&root) {
                if parts.next() != Some("collections") {
                    return false;
                }
            } else if !modules.contains(&root) {
                return false;
            }
            matches!(parts.next(), Some("HashMap" | "HashSet" | "*"))
        };
        found
            .paths
            .iter()
            .chain(found.imports.iter().map(|(path, _)| path))
            .filter(|path| forbidden(path))
            .cloned()
            .collect()
    }

    fn rust_files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for entry in std::fs::read_dir(&d).expect("read a source directory") {
                let path = entry.expect("directory entry").path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|x| x == "rs") {
                    out.push(path);
                }
            }
        }
        out
    }
}
