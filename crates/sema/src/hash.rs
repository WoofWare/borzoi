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

    #[test]
    fn the_scan_reads_paths_inside_macro_groups() {
        for text in [
            "fn f() { let sets = vec![std::collections::HashSet::<u8>::new()]; }",
            "thread_local! { static X: std::collections::HashMap<u8, u8> = Default::default(); }",
            "macro_rules! set { () => { (std::collections::HashSet::<u8>::new()) } }",
            "macro_rules! set { () => {{ use std::{collections::HashSet}; }} }",
            "use std::collections as maps; foo!([bar!(maps::HashSet<u8>)]);",
        ] {
            assert_eq!(std_hash_collection_sites(text).len(), 1, "{text}");
        }
        for text in [
            r#"foo!(["std::collections::HashSet", b"std::collections::HashMap"]);"#,
            "foo!(other::std::collections::HashSet, std::collections::HashMapEntry);",
            "foo!({ use crate::hash as maps; maps::HashSet::default() });",
        ] {
            assert!(std_hash_collection_sites(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn aliases_belong_to_the_module_or_block_that_imports_them() {
        for text in [
            "mod a { use std::collections as maps; use maps::BTreeSet; }
             mod b { use crate::hash as maps; use maps::HashSet; }",
            "use std::collections as maps;
             fn f() { let _: maps::HashSet<u8>; use crate::hash as maps; }",
            "fn f() { use std as lib; use lib::collections::BTreeSet; }
             fn g() { use other as lib; use lib::collections::HashMap; }",
            "use std::collections as maps;
             fn f() { use crate::hash as maps; foo!(maps::HashSet<u8>); }",
        ] {
            assert!(std_hash_collection_sites(text).is_empty(), "{text}");
        }
        for text in [
            "use std::collections as maps;
             fn f() { { use crate::hash as maps; use maps::HashSet; } use maps::HashMap; }",
            "use crate::hash as maps;
             fn f() { { let _: maps::HashSet<u8>; } use std::collections as maps; }",
            "mod m { fn f() { use maps::HashMap; } use lib::collections as maps; use std as lib; }",
            "use std::collections as maps; mod m { use super::maps; use maps::HashSet; }",
            "use std as lib; mod m { use super::*; use lib::collections::HashSet; }",
            "use crate::hash as std; use ::std::collections::HashMap;",
            "use crate::hash as std; type Map = ::std::collections::HashMap<u8,u8>;",
            "use crate::hash as std; foo!(::std::collections::HashSet<u8>);",
        ] {
            assert_eq!(std_hash_collection_sites(text).len(), 1, "{text}");
        }
    }

    /// Expand use groups and follow explicit aliases of std and collections
    /// within this file. Each scope collects its uses before checking paths
    /// because a use can follow the path it brings into scope. This spelling
    /// check neither expands macros nor follows re-exports across files.
    fn std_hash_collection_sites(text: &str) -> Vec<String> {
        use std::collections::BTreeMap;
        use syn::UseTree;
        use syn::visit::{self, Visit};

        #[derive(Clone, Copy)]
        enum Kind {
            Std,
            Collections,
            Forbidden,
        }
        type Names = BTreeMap<String, Kind>;

        fn roots() -> Names {
            BTreeMap::from([("std".to_owned(), Kind::Std)])
        }

        fn classify(path: &str, names: &Names, parent: &Names) -> Option<Kind> {
            let mut parts = path.split("::");
            let mut kind = match parts.next()? {
                "" if parts.next() == Some("std") => Kind::Std,
                "super" => *parent.get(parts.next()?)?,
                root => *names.get(root)?,
            };
            for part in parts {
                match (kind, part) {
                    (Kind::Std, "collections") => kind = Kind::Collections,
                    (Kind::Collections, "HashMap" | "HashSet" | "*") => {
                        return Some(Kind::Forbidden);
                    }
                    _ => return None,
                }
            }
            Some(kind)
        }

        #[derive(Default)]
        struct Paths {
            imports: Vec<(String, String)>,
            paths: Vec<String>,
            blocks: Vec<Paths>,
            modules: Vec<Paths>,
        }

        impl Paths {
            fn import(&mut self, prefix: &str, tree: &UseTree) {
                let join = |name: &str| match (prefix, name) {
                    (_, "self") => prefix.to_owned(),
                    ("", _) => name.to_owned(),
                    ("::", _) => format!("::{name}"),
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

            /// A macro body can mix Rust with arbitrary tokens. Read complete
            /// use items where available and otherwise follow identifier paths
            /// in each group. Literals stay opaque and no macro is expanded.
            fn tokens(&mut self, stream: proc_macro2::TokenStream) {
                use proc_macro2::TokenTree;
                use syn::Token;
                use syn::parse::{ParseStream, Parser, discouraged::Speculative};

                let scan = |input: ParseStream<'_>| {
                    while !input.is_empty() {
                        if input.peek(Token![use]) {
                            let fork = input.fork();
                            if let Ok(item) = fork.parse::<syn::ItemUse>() {
                                input.advance_to(&fork);
                                self.visit_item_use(&item);
                                continue;
                            }
                        }
                        let absolute = input.peek(Token![::]) && input.peek3(syn::Ident);
                        if absolute {
                            input.parse::<Token![::]>()?;
                        }
                        match input.parse::<TokenTree>()? {
                            TokenTree::Group(group) => {
                                let mut child = Paths::default();
                                child.tokens(group.stream());
                                self.blocks.push(child);
                            }
                            TokenTree::Ident(root) => {
                                let mut path = if absolute {
                                    format!("::{root}")
                                } else {
                                    root.to_string()
                                };
                                while input.peek(Token![::]) && input.peek3(syn::Ident) {
                                    input.parse::<Token![::]>()?;
                                    path.push_str("::");
                                    path.push_str(&input.parse::<syn::Ident>()?.to_string());
                                }
                                self.paths.push(path);
                            }
                            TokenTree::Literal(_) | TokenTree::Punct(_) => {}
                        }
                    }
                    Ok(())
                };
                scan.parse2(stream).expect("scan macro tokens");
            }

            /// A block inherits imports. An inline module has its own scope.
            /// Remove all local bindings before following aliases so even a
            /// later import shadows a name throughout its block.
            fn check(&self, mut names: Names, parent: &Names, out: &mut Vec<String>) {
                if self.paths.iter().any(|p| p == "super::*") {
                    names.extend(parent.clone());
                }
                for (path, local) in &self.imports {
                    if path != local {
                        names.remove(local);
                    }
                }
                loop {
                    let before = names.len();
                    for (path, local) in &self.imports {
                        if let Some(kind @ (Kind::Std | Kind::Collections)) =
                            classify(path, &names, parent)
                        {
                            names.insert(local.clone(), kind);
                        }
                    }
                    if names.len() == before {
                        break;
                    }
                }
                for path in self
                    .paths
                    .iter()
                    .chain(self.imports.iter().map(|(path, _)| path))
                {
                    if matches!(classify(path, &names, parent), Some(Kind::Forbidden)) {
                        out.push(path.clone());
                    }
                }
                for block in &self.blocks {
                    block.check(names.clone(), parent, out);
                }
                for module in &self.modules {
                    module.check(roots(), &names, out);
                }
            }
        }

        impl<'ast> Visit<'ast> for Paths {
            fn visit_block(&mut self, block: &'ast syn::Block) {
                let mut child = Paths::default();
                visit::visit_block(&mut child, block);
                self.blocks.push(child);
            }

            fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
                let mut child = Paths::default();
                visit::visit_item_mod(&mut child, module);
                self.modules.push(child);
            }

            fn visit_macro(&mut self, mac: &'ast syn::Macro) {
                let mut child = Paths::default();
                child.tokens(mac.tokens.clone());
                self.blocks.push(child);
            }

            fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
                self.import(
                    if item.leading_colon.is_some() {
                        "::"
                    } else {
                        ""
                    },
                    &item.tree,
                );
            }

            fn visit_path(&mut self, path: &'ast syn::Path) {
                let mut spelling = path
                    .segments
                    .iter()
                    .map(|s| s.ident.to_string())
                    .collect::<Vec<_>>()
                    .join("::");
                if path.leading_colon.is_some() {
                    spelling.insert_str(0, "::");
                }
                self.paths.push(spelling);
                visit::visit_path(self, path);
            }
        }

        let mut found = Paths::default();
        found.visit_file(&syn::parse_file(text).expect("parse Rust source"));
        let mut out = Vec::new();
        found.check(roots(), &Names::new(), &mut out);
        out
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
