//! F#'s root marker is read in one place.
//!
//! Which token heads a long identifier as the `global` marker is a rule with
//! traps (the raw keyword is the marker, an escaped ``` ``global`` ``` is an
//! ordinary identifier whose `id_text` is also `global`), and a site that
//! restates it can read the marker as a namespace segment. So the rule lives
//! in `src/resolve/rooting.rs` alone, and every other site asks it. This
//! group holds the crate's source to that: no file under `src/` but
//! `rooting.rs` holds a string literal whose value is `global`, the text a
//! site would compare a token with.
//!
//! The scan reads each file's tokens, so a literal inside a macro call or an
//! attribute is seen, a word in a comment is not, and a literal is judged by
//! its value, whatever its spelling (raw, escaped or byte string).

use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};

/// The one file allowed to spell the marker, relative to `src/`.
const ROOTING: &str = "resolve/rooting.rs";

/// Every literal in `tokens` whose value is the marker's text, as written.
fn marker_literals(tokens: TokenStream, out: &mut Vec<String>) {
    for tree in tokens {
        match tree {
            TokenTree::Group(group) => marker_literals(group.stream(), out),
            TokenTree::Literal(lit) => {
                let spelled = lit.to_string();
                let is_marker = match syn::Lit::new(lit) {
                    syn::Lit::Str(s) => s.value() == "global",
                    syn::Lit::ByteStr(b) => b.value() == b"global",
                    syn::Lit::CStr(c) => c.value().as_bytes() == b"global",
                    _ => false,
                };
                if is_marker {
                    out.push(spelled);
                }
            }
            TokenTree::Ident(_) | TokenTree::Punct(_) => {}
        }
    }
}

fn marker_literals_in(source: &str) -> Vec<String> {
    let tokens: TokenStream = source.parse().expect("a sema source file lexes");
    let mut out = Vec::new();
    marker_literals(tokens, &mut out);
    out
}

/// Every `.rs` file under `dir`, recursively. Panics on any directory or
/// entry it cannot read, so no file is skipped silently.
fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|e| panic!("read an entry of {}: {e}", dir.display()));
        let path = entry.path();
        let kind = entry
            .file_type()
            .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()));
        if kind.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn only_rooting_spells_the_root_marker() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();

    let mut offenders = Vec::new();
    let mut rooting_literals = None;
    for file in &files {
        let relative = file
            .strip_prefix(&src)
            .expect("walked under src")
            .to_str()
            .expect("sema's source paths are UTF-8")
            .replace('\\', "/");
        let source = std::fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        let found = marker_literals_in(&source);
        if relative == ROOTING {
            rooting_literals = Some(found.len());
        } else if !found.is_empty() {
            offenders.push(format!("src/{relative}: {}", found.join(", ")));
        }
    }

    // The scan sees the rule where it does live: a scan that found nothing
    // anywhere would pass vacuously.
    assert!(
        rooting_literals.is_some_and(|n| n > 0),
        "src/{ROOTING} must exist and spell the marker; found {rooting_literals:?} literals"
    );
    assert!(
        offenders.is_empty(),
        "these files spell F#'s root marker `global`; ask `rooting.rs` \
         (`split_root`, `is_root_marker`) instead of restating its rule:\n{}",
        offenders.join("\n")
    );
}

/// The scan judges a literal by its value, inside macro calls and
/// attributes too, and passes over a comment and a longer string.
#[test]
fn the_scan_sees_every_spelling_of_the_literal() {
    let caught = [
        r#"fn f(t: &str) -> bool { t == "global" }"#,
        r#"fn f(t: &str) -> bool { t != "global" }"#,
        r##"fn f(t: &str) -> bool { t == r#"global"# }"##,
        r#"fn f(t: &str) -> bool { t == r"global" }"#,
        r#"fn f(t: &str) -> bool { t == "\x67lobal" }"#,
        r#"fn f(t: &str) -> bool { t == "glo\u{62}al" }"#,
        r#"fn f(t: &[u8]) -> bool { t == b"global" }"#,
        r#"fn f(t: &str) -> bool { matches!(t, "global") }"#,
        r#"const MARKER: &str = "global";"#,
        r#"#[cfg(feature = "global")] fn f() {}"#,
    ];
    for source in caught {
        assert_eq!(
            marker_literals_in(source).len(),
            1,
            "the scan misses the marker in {source}"
        );
    }
    let passed = [
        r#"fn f(t: &str) -> bool { t == "global.Demo" }"#,
        r#"fn f(t: &str) -> bool { t == "``global``" }"#,
        "// t == \"global\"\nfn f() {}",
        "/* \"global\" */ fn f() {}",
        r#"fn f() -> &'static str { "namespace global" }"#,
    ];
    for source in passed {
        assert_eq!(
            marker_literals_in(source),
            Vec::<String>::new(),
            "the scan flags {source}"
        );
    }
}
