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
    fn sema_source_avoids_std_hash_collection_spellings_and_namespace_imports() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        for path in rust_files(&src) {
            let rel = path.strip_prefix(&src).expect("under src");
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel == "hash.rs" {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("read a source file");
            let sites = scan(&text);
            for namespace in sites.unsupported {
                let namespace = match namespace {
                    Namespace::Std => "std",
                    Namespace::Collections => "std::collections",
                    Namespace::HashMapModule => "std::collections::hash_map",
                    Namespace::HashSetModule => "std::collections::hash_set",
                };
                offenders.push(format!(
                    "{rel}: unsupported namespace import {namespace}, import individual items"
                ));
            }
            if !EXEMPT.iter().any(|(f, _)| *f == rel) {
                for collection in sites.collections {
                    offenders.push(format!(
                        "{rel}: use crate::hash::{collection} for std::collections::{collection}"
                    ));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "hash policy violations\n{}",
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
                !scan(&text).collections.is_empty(),
                "{file} is exempt ({why}) but no longer names std's hash collections"
            );
        }
    }

    #[test]
    fn qualifiers_cannot_hide_the_std_spelling() {
        let cases = [
            "type S<'a> = &'a ::std::collections::HashSet<u8>;",
            "mod outer { use std; mod mid { mod inner { use super::super::std::collections::HashSet; } } }",
            "mod common { pub use std; } type S = common::std::collections::HashSet<u8>;",
        ];
        assert_eq!(cases.map(|s| scan(s).collections.len()), [1; 3]);
    }

    #[test]
    fn lexical_scan_sees_direct_and_module_qualified_collection_spellings() {
        for (leaf, expected) in [
            ("HashMap", "HashMap"),
            ("HashSet", "HashSet"),
            ("r#HashMap", "HashMap"),
            ("r#HashSet", "HashSet"),
            ("hash_map::HashMap", "HashMap"),
            ("hash_set::HashSet", "HashSet"),
            ("r#hash_map::r#HashMap", "HashMap"),
            ("r#hash_set::r#HashSet", "HashSet"),
        ] {
            for root in [
                "std",
                "::r#std",
                "self::std",
                "super::super::std",
                "common::std",
            ] {
                for path in [
                    format!("{root}::collections::{leaf}"),
                    format!("{root} :: {{fmt, r#collections :: {leaf} as Local}}"),
                    format!("{root}::collections::{{hash_map::Entry, {leaf}}}"),
                    format!("{root}::{{collections::{{BTreeMap, {{{leaf} as Local}}}}}}"),
                ] {
                    for text in [
                        format!("use {path};"),
                        format!("pub use {{std::fmt, {{{path}, std::io}}}};"),
                        format!("macro_rules! m {{ () => {{{{ use {path}; }}}} }}"),
                        format!("foo!([bar!({path})]);"),
                    ] {
                        let sites = scan(&text);
                        assert_eq!(sites.collections, [expected], "{text}");
                        assert!(sites.unsupported.is_empty(), "{text}");
                    }
                }
            }
        }
    }

    #[test]
    fn expressions_inside_macros_are_scanned() {
        for text in [
            "fn f() { let sets = vec![std::collections::HashSet::<u8>::new()]; }",
            "thread_local! { static X: std::collections::HashMap<u8, u8> = Default::default(); }",
            "macro_rules! make { () => { return ::std::collections::HashSet::new() } }",
            "foo!(break ::std::collections::HashMap::<K, V>::new());",
            "foo!(other::std::collections::HashSet::new());",
        ] {
            assert_eq!(scan(text).collections.len(), 1, "{text}");
        }
    }

    #[test]
    fn namespace_imports_are_unsupported_and_cannot_justify_exemptions() {
        for text in [
            "use std;",
            "use std as lib; use lib::collections::HashSet;",
            "use std::{self as lib, fmt};",
            "pub use ::std::collections; type T = collections::HashMap<u8,u8>;",
            "pub use {::std::collections as maps, std::fmt};",
            "use std::{collections::{self as maps}}; type T = maps::HashSet<u8>;",
            "use std::collections as c; use c::BTreeMap;",
            "foo! { use r#std::{r#collections as c}; }",
            "pub extern crate std as lib;",
            "use std::*;",
            "use std::{collections::{BTreeSet, *}};",
        ] {
            let sites = scan(text);
            assert_eq!(sites.unsupported.len(), 1, "{text}");
            assert!(sites.collections.is_empty(), "{text}");
        }
    }

    #[test]
    fn module_imports_are_unsupported_but_collection_leaves_count() {
        for (module, leaf) in [("hash_map", "HashMap"), ("hash_set", "HashSet")] {
            for text in [
                format!("use std::collections::{module};"),
                format!("use std::collections::{module} as maps; foo!(maps::{leaf});"),
                format!("use std::collections::{module}::{{self}};"),
                format!("pub use ::std::{{collections::{{r#{module}::{{self as maps, Iter}}}}}};"),
                format!("use std::collections::{module}::*;"),
            ] {
                let sites = scan(&text);
                assert_eq!(sites.unsupported.len(), 1, "{text}");
                assert!(sites.collections.is_empty(), "{text}");
            }
            let text = format!("use std::collections::{module}::{{Iter, {leaf} as Local}};");
            let sites = scan(&text);
            assert_eq!(sites.collections, [leaf], "{text}");
            assert!(sites.unsupported.is_empty(), "{text}");
        }
    }

    #[test]
    fn neighbors_literals_and_comments_are_clear() {
        for text in [
            "use {::std::collections::{hash_map::Entry, BTreeMap}, crate::hash::HashSet};",
            "use std::{collections::{hash_map::Entry, BTreeSet}};",
            "use crate::hash::{HashMap, HashSet};",
            "use crate::hash as std;",
            "use other::collections::HashSet;",
            "use std::collections::HashMapEntry;",
            "use std::collections::{hash_map::Entry, hash_set::Iter};",
            "foo!(std::collections::hash_set::HashMap, std::collections::hash_map::HashSet);",
            "foo!({ use crate::hash as maps; maps::HashSet::default() });",
            r#"foo!(["std::collections::HashSet", b"std::collections::HashMap"]);"#,
            "// use std::{collections::HashMap};",
            "/* use std::collections as maps; */",
            "fn f(std: usize) -> usize { std }",
            "fn f(std: usize) -> impl Copy + use<> { std }",
        ] {
            let sites = scan(text);
            assert!(
                sites.collections.is_empty() && sites.unsupported.is_empty(),
                "{text}"
            );
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Namespace {
        Std,
        Collections,
        HashMapModule,
        HashSetModule,
    }

    #[derive(Default)]
    struct Sites {
        collections: Vec<String>,
        unsupported: Vec<Namespace>,
    }

    /// Count literal paths to HashMap and HashSet under std::collections,
    /// directly or through hash_map and hash_set respectively. Prefixes
    /// like common:: and surrounding macro tokens do not affect the match.
    /// This lexical check neither expands macros nor resolves names. Require
    /// leaf imports so a namespace alias cannot hide a collection spelling.
    fn scan(text: &str) -> Sites {
        use proc_macro2::{Delimiter, TokenStream, TokenTree};
        use syn::ext::IdentExt;

        fn punct(token: &TokenTree, ch: char) -> bool {
            matches!(token, TokenTree::Punct(p) if p.as_char() == ch)
        }

        /// Follow the public collection paths. A brace branches the
        /// prefix across its comma-separated members, including nested groups.
        fn branch(tokens: &[TokenTree], prefix: Namespace, importing: bool, sites: &mut Sites) {
            match tokens {
                [TokenTree::Group(g), ..] if g.delimiter() == Delimiter::Brace => {
                    let items: Vec<_> = g.stream().into_iter().collect();
                    for item in items.split(|t| punct(t, ',')) {
                        branch(item, prefix, importing, sites);
                    }
                }
                [TokenTree::Ident(id), rest @ ..] => {
                    use Namespace::{Collections, HashMapModule, HashSetModule, Std};
                    let name = id.unraw().to_string();
                    match (prefix, name.as_str()) {
                        (Std, "collections") => suffix(rest, Collections, importing, sites),
                        (Collections, "hash_map") => suffix(rest, HashMapModule, importing, sites),
                        (Collections, "hash_set") => suffix(rest, HashSetModule, importing, sites),
                        (Collections | HashMapModule, "HashMap")
                        | (Collections | HashSetModule, "HashSet") => sites.collections.push(name),
                        (_, "self") if importing => sites.unsupported.push(prefix),
                        _ => {}
                    }
                }
                [star, ..] if punct(star, '*') => sites.unsupported.push(prefix),
                _ => {}
            }
        }

        fn suffix(tokens: &[TokenTree], prefix: Namespace, importing: bool, sites: &mut Sites) {
            if let [a, b, rest @ ..] = tokens
                && punct(a, ':')
                && punct(b, ':')
            {
                branch(rest, prefix, importing, sites);
            } else if importing {
                sites.unsupported.push(prefix);
            }
        }

        // Advance one token at a time. A lifetime, keyword, or qualifier
        // before ::std cannot consume the start of the spelling.
        fn walk(stream: TokenStream, mut importing: bool, sites: &mut Sites) {
            let tokens: Vec<_> = stream.into_iter().collect();
            for (i, token) in tokens.iter().enumerate() {
                match token {
                    TokenTree::Group(g) => walk(g.stream(), importing, sites),
                    TokenTree::Ident(id) if id == "use" => {
                        // A precise capture bound (use<...>) imports nothing.
                        importing = !tokens.get(i + 1).is_some_and(|t| punct(t, '<'));
                    }
                    TokenTree::Punct(p) if p.as_char() == ';' => importing = false,
                    TokenTree::Ident(id) if id.unraw() == "std" => {
                        let before = &tokens[..i];
                        let renamed =
                            matches!(before, [.., TokenTree::Ident(name)] if name == "as");
                        let external = matches!(before, [.., TokenTree::Ident(a), TokenTree::Ident(b)] if a == "extern" && b == "crate");
                        suffix(
                            &tokens[i + 1..],
                            Namespace::Std,
                            external || (importing && !renamed),
                            sites,
                        );
                    }
                    _ => {}
                }
            }
        }

        let mut sites = Sites::default();
        walk(
            text.parse().expect("tokenize Rust source"),
            false,
            &mut sites,
        );
        sites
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
