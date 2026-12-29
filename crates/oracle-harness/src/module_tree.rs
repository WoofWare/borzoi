//! Check that all test files belong to one integration test binary.
//!
//! Suppose you add `tests/all/ranges.rs`. Without `mod ranges;` in
//! `tests/all/main.rs`, Cargo can report success without running any tests in
//! the new file. If you put the file under `tests/` instead, Cargo builds a
//! separate binary that has to start its own oracle process.
//!
//! Call [`assert_all_case_groups_declared`] from the test binary to catch both
//! mistakes. It also checks nested groups. For example, `ranges/start.rs`
//! needs `mod start;` in `ranges.rs` or `ranges/mod.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Check the module declarations under `tests/all/` and look for extra
/// integration test targets in `tests/`.
///
/// Call this from `tests/all/main.rs` in a crate under `crates/`.
///
/// ```no_run
/// borzoi_oracle_harness::module_tree::assert_all_case_groups_declared(
///     env!("CARGO_MANIFEST_DIR"),
///     file!(),
/// );
/// ```
///
/// Declare each test file or group with an unconditional `mod name;` in
/// its parent module. The check rejects `#[cfg]`, `#[cfg_attr]` and `#[path]`
/// on a declaration because they can change which file gets compiled.
/// It doesn't evaluate conditions inside the case file itself. For example,
/// `#![cfg(unix)]` can restrict a file to Unix.
///
/// # Panics
///
/// Panics if a declaration is missing or conditional, if Cargo would
/// discover another test target, or if the check can't read a module.
pub fn assert_all_case_groups_declared(manifest_dir: &str, main_rs: &str) {
    // `file!()` is relative to the workspace root, and the manifest dir is
    // <workspace>/crates/<crate>, so climb out to resolve it.
    let workspace = Path::new(manifest_dir)
        .parent()
        .and_then(Path::parent)
        .expect("manifest dir should sit at <workspace>/crates/<crate>");
    let main_path = workspace.join(main_rs);
    let all_dir = main_path
        .parent()
        .expect("main.rs should have a parent directory");
    let tests_dir = all_dir
        .parent()
        .expect("tests/all should sit inside tests/");

    let mut undeclared = Vec::new();
    let mut conditional = Vec::new();
    collect_undeclared(
        all_dir,
        &main_path,
        tests_dir,
        &mut undeclared,
        &mut conditional,
    );
    assert!(
        undeclared.is_empty(),
        "Missing test module declarations under {}: {undeclared:?}\n\
         Cargo skips these tests. Add `mod <name>;` to each parent module.",
        all_dir.display(),
    );
    assert!(
        conditional.is_empty(),
        "Conditional test module declarations under {}: {conditional:?}\n\
         An attribute such as `#[cfg]` or `#[path]` can skip a file or select another. \
         Declare each module unconditionally with `mod <name>;`.",
        all_dir.display(),
    );

    let stray = stray_test_targets(tests_dir);
    assert!(
        stray.is_empty(),
        "Cargo would build separate test binaries for these targets in {}: {stray:?}\n\
         Move each group into tests/all/ and add `mod <name>;` to tests/all/main.rs.",
        tests_dir.display(),
    );
}

/// Top-level file modules, grouped by the attributes on their declarations.
#[derive(Default, PartialEq, Eq, Debug)]
struct Decls {
    /// Modules with an unconditional declaration, such as `pub mod common;`.
    plain: BTreeSet<String>,
    /// Modules whose attributes may change whether or which file gets compiled.
    conditional: BTreeSet<String>,
}

/// Read the file's module declarations, including public ones.
fn declared_mods(module_file: &Path) -> Decls {
    let src = std::fs::read_to_string(module_file)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", module_file.display()));
    declared_mods_in(&src)
}

/// Classify top-level `mod name;` declarations in a Rust source file.
fn declared_mods_in(src: &str) -> Decls {
    // Using tokens prevents a `mod` in a comment or literal from hiding
    // a missing declaration. Only scan the top level so we also skip
    // the contents of macro definitions and inline modules.
    let tokens: Vec<proc_macro2::TokenTree> = match src.parse::<proc_macro2::TokenStream>() {
        Ok(ts) => ts.into_iter().collect(),
        // A lexer error must fail the check even when we expect no modules.
        Err(e) => panic!("cannot tokenise a module file: {e}"),
    };
    let mut decls = Decls::default();
    // Remember a conditional attribute until we reach the item it applies to.
    let mut gated = false;
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            // An attribute: `#` `[ … ]` (outer) or `#` `!` `[ … ]` (inner).
            proc_macro2::TokenTree::Punct(p) if p.as_char() == '#' => {
                let inner = matches!(
                    tokens.get(i + 1),
                    Some(proc_macro2::TokenTree::Punct(q)) if q.as_char() == '!'
                );
                let bracket_at = if inner { i + 2 } else { i + 1 };
                if let Some(proc_macro2::TokenTree::Group(g)) = tokens.get(bracket_at)
                    && g.delimiter() == proc_macro2::Delimiter::Bracket
                {
                    // Inner attributes decorate the enclosing module, so they never
                    // gate a following item. An outer one gates only if it is one of
                    // the compilation-affecting attributes.
                    if !inner && can_change_module_loading(g) {
                        gated = true;
                    }
                    i = bracket_at + 1;
                    continue;
                }
                gated = false;
                i += 1;
            }
            proc_macro2::TokenTree::Ident(id) => {
                let word = id.to_string();
                if word == "pub" {
                    // Visibility keyword; skip it and any `(…)` restriction, keeping
                    // whatever attribute gates the item it introduces.
                    i += 1;
                    if let Some(proc_macro2::TokenTree::Group(g)) = tokens.get(i)
                        && g.delimiter() == proc_macro2::Delimiter::Parenthesis
                    {
                        i += 1;
                    }
                } else if word == "mod" {
                    // A file module is `mod NAME ;`; `mod NAME { … }` is inline and
                    // owns no file, so it is not a declaration we check.
                    if let Some(proc_macro2::TokenTree::Ident(name)) = tokens.get(i + 1)
                        && matches!(
                            tokens.get(i + 2),
                            Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == ';'
                        )
                    {
                        let name = name.to_string();
                        if gated {
                            decls.conditional.insert(name);
                        } else {
                            decls.plain.insert(name);
                        }
                    }
                    gated = false;
                    i += 1;
                } else {
                    // Some other item keyword (`fn`, `struct`, `use`, …) consumes the
                    // pending attribute.
                    gated = false;
                    i += 1;
                }
            }
            // Any other top-level token ends the current item's attribute reach.
            _ => {
                gated = false;
                i += 1;
            }
        }
    }
    decls
}

/// Can this attribute change whether or which file gets compiled?
fn can_change_module_loading(bracket: &proc_macro2::Group) -> bool {
    matches!(
        bracket.stream().into_iter().next(),
        Some(proc_macro2::TokenTree::Ident(id))
            if matches!(id.to_string().as_str(), "cfg" | "cfg_attr" | "path")
    )
}

/// Walk the declared modules under `dir`. Record missing and conditional
/// declarations separately, using paths relative to `root`.
fn collect_undeclared(
    dir: &Path,
    module_file: &Path,
    root: &Path,
    out: &mut Vec<String>,
    conditional: &mut Vec<String>,
) {
    let decls = declared_mods(module_file);
    let mod_rel = module_file
        .strip_prefix(root)
        .unwrap_or(module_file)
        .to_string_lossy()
        .into_owned();
    for name in &decls.conditional {
        conditional.push(format!("{mod_rel}: mod {name}"));
    }
    // We already reported conditional declarations. Don't report them
    // again as missing.
    let known = |name: &str| decls.plain.contains(name) || decls.conditional.contains(name);

    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("cannot stat a tests directory entry").path())
        .collect();
    entries.sort();

    for path in entries {
        let name = path
            .file_stem()
            .expect("a directory entry should have a name")
            .to_string_lossy()
            .into_owned();
        let rel = || {
            path.strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned()
        };

        if path.is_dir() {
            // A subdirectory is a module iff it holds Rust code (`fixtures/` is
            // data). `common` is a helper, but it is `mod`-declared like any
            // other group, so it needs no special case.
            if !contains_rust_source(&path) {
                continue;
            }
            let inner = path.join("mod.rs");
            let sibling = dir.join(format!("{name}.rs"));
            if inner.is_file() {
                // Recurse only into a *plainly* declared module: a conditional one
                // is already rejected, and an undeclared one is dead below anyway.
                if decls.plain.contains(&name) {
                    collect_undeclared(&path, &inner, root, out, conditional);
                } else if !known(&name) {
                    out.push(rel());
                }
            } else if sibling.is_file() {
                // Rust's other module form: `<name>.rs` next to `<name>/`. Its
                // declaration is checked by the file arm below, so only recurse.
                if decls.plain.contains(&name) {
                    collect_undeclared(&path, &sibling, root, out, conditional);
                }
            } else {
                // No module file at all: nothing can `mod` this into the crate,
                // so every case under it is dead however main.rs is written.
                out.push(rel());
            }
        } else if path.extension().is_some_and(|x| x == "rs")
            // The owning module file itself is not one of its own children —
            // but only *that* file is exempt, compared by path. Comparing by
            // name would exempt `group/group.rs` from `group.rs`'s list too, so
            // a nested case named after its group would never need declaring.
            && path != module_file
            && !known(&name)
        {
            out.push(rel());
        }
    }
}

/// Does this directory or any subdirectory contain Rust source files?
fn contains_rust_source(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .any(|e| {
            let p = e.path();
            if p.is_dir() {
                contains_rust_source(&p)
            } else {
                p.extension().is_some_and(|x| x == "rs")
            }
        })
}

/// List any extra test targets Cargo would find in `tests/`. These can be
/// single files such as `ranges.rs` or directories containing `main.rs`.
fn stray_test_targets(tests_dir: &Path) -> Vec<String> {
    let mut stray: Vec<String> = std::fs::read_dir(tests_dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", tests_dir.display()))
        .map(|e| e.expect("cannot stat a tests directory entry").path())
        .filter(|p| {
            if p.is_dir() {
                p.file_name() != Some("all".as_ref()) && p.join("main.rs").is_file()
            } else {
                p.extension().is_some_and(|x| x == "rs")
            }
        })
        .map(|p| {
            p.strip_prefix(tests_dir)
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    stray.sort();
    stray
}

#[cfg(test)]
mod tests {
    use super::{collect_undeclared, declared_mods_in, stray_test_targets};
    use proptest::prelude::*;
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    /// Create a `tests/` directory with `all/main.rs` declaring each group.
    /// Return the path to `tests/`.
    fn scaffold(dir: &Path, groups: &[&str]) -> PathBuf {
        let tests = dir.join("tests");
        let all = tests.join("all");
        fs::create_dir_all(&all).expect("create tests/all");
        let decls: String = groups.iter().map(|g| format!("mod {g};\n")).collect();
        fs::write(all.join("main.rs"), decls).expect("write main.rs");
        tests
    }

    fn write(path: PathBuf, body: &str) {
        fs::create_dir_all(path.parent().expect("a parent")).expect("create parent");
        fs::write(path, body).expect("write file");
    }

    fn undeclared(tests: &Path) -> Vec<String> {
        let (mut out, _) = collect(tests);
        out.sort();
        out
    }

    fn conditional(tests: &Path) -> Vec<String> {
        let (_, mut cond) = collect(tests);
        cond.sort();
        cond
    }

    fn collect(tests: &Path) -> (Vec<String>, Vec<String>) {
        let all = tests.join("all");
        let mut out = Vec::new();
        let mut cond = Vec::new();
        collect_undeclared(&all, &all.join("main.rs"), tests, &mut out, &mut cond);
        (out, cond)
    }

    #[test]
    fn a_fully_declared_tree_is_clean() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &["common", "cases"]);
        write(tests.join("all/cases.rs"), "#[test] fn t() {}");
        // A nested group, declared all the way down, with a data-only sibling.
        write(tests.join("all/common/mod.rs"), "pub mod inner;\n");
        write(tests.join("all/common/inner/mod.rs"), "mod leaf;\n");
        write(tests.join("all/common/inner/leaf.rs"), "");
        write(tests.join("fixtures/data.json"), "{}");

        assert!(undeclared(&tests).is_empty());
        assert!(stray_test_targets(&tests).is_empty());
    }

    #[test]
    fn an_undeclared_top_level_group_is_caught() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &[]);
        write(tests.join("all/orphan.rs"), "#[test] fn t() { panic!() }");

        assert_eq!(undeclared(&tests), ["all/orphan.rs"]);
    }

    /// A declaration in `main.rs` can still leave a file inside the group
    /// unreachable.
    #[test]
    fn an_undeclared_case_inside_a_declared_group_is_caught() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &["group"]);
        write(tests.join("all/group/mod.rs"), "mod declared;\n");
        write(tests.join("all/group/declared.rs"), "");
        write(
            tests.join("all/group/orphan.rs"),
            "#[test] fn t() { panic!() }",
        );

        assert_eq!(undeclared(&tests), ["all/group/orphan.rs"]);
    }

    /// A group can declare its cases in `group.rs` beside `group/`.
    #[test]
    fn a_sibling_module_file_can_declare_child_tests() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &["group"]);
        write(tests.join("all/group.rs"), "mod declared;\n");
        write(tests.join("all/group/declared.rs"), "");
        write(tests.join("all/group/orphan.rs"), "");

        assert_eq!(undeclared(&tests), ["all/group/orphan.rs"]);
    }

    /// A directory containing Rust code needs a module file even if
    /// `main.rs` already declares a module with the right name.
    #[test]
    fn a_directory_of_rust_tests_requires_a_module_file() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &["group"]);
        write(
            tests.join("all/group/case.rs"),
            "#[test] fn t() { panic!() }",
        );

        assert_eq!(undeclared(&tests), ["all/group"]);
    }

    /// A line inside a block comment can look like a valid declaration.
    #[test]
    fn a_commented_out_declaration_does_not_count_as_one() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &[]);
        fs::write(
            tests.join("all/main.rs"),
            "/*\nmod orphan;\n*/\n// mod also_orphan;\n",
        )
        .expect("write main.rs");
        write(tests.join("all/orphan.rs"), "#[test] fn t() { panic!() }");
        write(
            tests.join("all/also_orphan.rs"),
            "#[test] fn t() { panic!() }",
        );

        assert_eq!(
            undeclared(&tests),
            ["all/also_orphan.rs", "all/orphan.rs"],
            "a `mod` line inside a comment is not a declaration"
        );
    }

    /// The file `group.rs` must declare `group/group.rs` just as it would
    /// any other child module.
    #[test]
    fn a_child_module_named_after_its_group_still_needs_declaring() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &["group"]);
        write(tests.join("all/group.rs"), "mod declared;\n");
        write(tests.join("all/group/declared.rs"), "");
        write(
            tests.join("all/group/group.rs"),
            "#[test] fn t() { panic!() }",
        );

        assert_eq!(undeclared(&tests), ["all/group/group.rs"]);

        // …and it is clean once declared.
        fs::write(tests.join("all/group.rs"), "mod declared;\nmod group;\n")
            .expect("rewrite group.rs");
        assert!(undeclared(&tests).is_empty());
    }

    /// How a source snippet uses `mod m<i>;`. Only a plain declaration
    /// unconditionally includes a file.
    #[derive(Debug, Clone, Copy)]
    enum Kind {
        Plain,
        Conditional,
        Hidden,
    }

    #[derive(Debug, Clone, Copy)]
    struct Item {
        kind: Kind,
        form: u8,
    }

    /// Generate a declaration with ordinary attributes, a conditional
    /// declaration, or text that resembles a declaration.
    fn render(i: usize, item: Item) -> String {
        let name = format!("m{i}");
        match item.kind {
            Kind::Plain => match item.form % 8 {
                0 => format!("mod {name};"),
                1 => format!("pub mod {name};"),
                2 => format!("pub(crate) mod {name};"),
                3 => format!("    mod {name};  "),
                4 => format!("mod {name}; // a trailing comment"),
                // Benign outer attribute: does not gate compilation.
                5 => format!("#[allow(dead_code)]\nmod {name};"),
                // A doc comment (the lexer turns it into `#[doc=…]`): still benign.
                6 => format!("/// docs for the module\npub mod {name};"),
                // Inner attribute on the line above: decorates the enclosing module.
                _ => format!("#![allow(dead_code)]\nmod {name};"),
            },
            Kind::Conditional => match item.form % 5 {
                0 => format!("#[cfg(any())]\nmod {name};"),
                1 => format!("#[cfg(any())] mod {name};"),
                2 => format!("#[cfg(feature = \"x\")]\npub mod {name};"),
                3 => format!("#[path = \"z.rs\"]\nmod {name};"),
                // A multi-line attribute the mod sits below.
                _ => format!("#[cfg_attr(\n    unix,\n    path = \"z.rs\",\n)]\nmod {name};"),
            },
            Kind::Hidden => match item.form % 10 {
                0 => format!("// mod {name};"),
                1 => format!("/* mod {name}; */"),
                2 => format!("/*\nmod {name};\n*/"),
                3 => format!("/* /* mod {name}; */ still commented */"),
                4 => format!("//! doc: enable with mod {name};"),
                5 => format!("const S: &str = \"mod {name};\";"),
                6 => format!("const S: &str = r#\"mod {name};\"#;"),
                // The `cr` prefix introduces a raw C string.
                7 => format!("const S: &core::ffi::CStr = cr#\"mod {name};\"#;"),
                // Inside a macro body (never expanded here) — a nested group.
                8 => format!("macro_rules! m {{ () => {{\n    mod {name};\n}} }}"),
                // Inside a function body — also a nested group.
                _ => format!("fn f() {{\n    mod {name};\n}}"),
            },
        }
    }

    proptest! {
        /// Check the scanner's classification against the kind of snippet
        /// we generated for each name.
        #[test]
        fn the_scanner_classifies_declarations_as_the_compiler_would(
            items in prop::collection::vec(
                (0u8..3, any::<u8>()).prop_map(|(k, form)| Item {
                    kind: [Kind::Plain, Kind::Conditional, Kind::Hidden][k as usize],
                    form,
                }),
                0..12,
            ),
        ) {
            let src: String = items
                .iter()
                .enumerate()
                .map(|(i, &item)| format!("{}\n", render(i, item)))
                .collect();
            let want = |k: Kind| -> BTreeSet<String> {
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| {
                        matches!(
                            (item.kind, k),
                            (Kind::Plain, Kind::Plain) | (Kind::Conditional, Kind::Conditional)
                        )
                    })
                    .map(|(i, _)| format!("m{i}"))
                    .collect()
            };
            let decls = declared_mods_in(&src);
            prop_assert_eq!(&decls.plain, &want(Kind::Plain), "plain; source:\n{}", src);
            prop_assert_eq!(&decls.conditional, &want(Kind::Conditional), "conditional; source:\n{}", src);
        }
    }

    /// A lifetime or a character literal containing a double quote must
    /// leave subsequent declarations visible.
    #[test]
    fn lifetimes_and_character_literals_preserve_the_next_declaration() {
        let src = "\
fn f<'a>(x: &'a str) -> char { '\"' }
const C: char = '\\'';
mod visible;
";
        assert_eq!(
            declared_mods_in(src).plain,
            BTreeSet::from(["visible".to_owned()])
        );
    }

    /// Outer attributes such as `#[allow]` leave the declaration unconditional.
    #[test]
    fn a_benign_attribute_leaves_the_declaration_plain() {
        let decls = declared_mods_in(
            "#[allow(dead_code)]\nmod a;\n/// docs\npub mod b;\n#[rustfmt::skip]\nmod c;\n",
        );
        assert_eq!(
            decls.plain,
            BTreeSet::from(["a".to_owned(), "b".to_owned(), "c".to_owned()])
        );
        assert!(decls.conditional.is_empty());
    }

    /// A raw C string can contain text that looks like a declaration.
    #[test]
    fn ignore_module_declarations_inside_raw_c_strings() {
        let decls =
            declared_mods_in("mod real;\nconst S: &core::ffi::CStr = cr#\"\" mod orphan;\"#;\n");
        assert_eq!(decls.plain, BTreeSet::from(["real".to_owned()]));
        assert!(decls.conditional.is_empty());
    }

    /// An inner attribute such as `#![allow(dead_code)]` applies to the
    /// enclosing module. The next declaration has no attribute of its own.
    #[test]
    fn an_inner_attribute_does_not_gate_the_mod_below_it() {
        let decls = declared_mods_in("#![allow(dead_code)]\npub mod normalised_ast;\nmod leaf;\n");
        assert_eq!(
            decls.plain,
            BTreeSet::from(["normalised_ast".to_owned(), "leaf".to_owned()])
        );
        assert!(decls.conditional.is_empty());
    }

    /// The check must report a conditional declaration even if the feature
    /// happens to be enabled on this machine.
    #[test]
    fn cfg_on_a_module_declaration_is_reported() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &[]);
        // Separate-line form: the `mod` line alone looks like a plain declaration.
        fs::write(tests.join("all/main.rs"), "#[cfg(any())]\nmod orphan;\n")
            .expect("write main.rs");
        write(tests.join("all/orphan.rs"), "#[test] fn t() {}");

        assert_eq!(conditional(&tests), ["all/main.rs: mod orphan"]);
        // …and it is not *also* double-reported as undeclared.
        assert!(undeclared(&tests).is_empty());
    }

    /// A macro definition alone never includes `orphan.rs`.
    #[test]
    fn a_mod_inside_a_macro_body_is_not_a_declaration() {
        let decls =
            declared_mods_in("mod real;\nmacro_rules! m {\n    () => { mod orphan; };\n}\n");
        assert_eq!(decls.plain, BTreeSet::from(["real".to_owned()]));
        assert!(decls.conditional.is_empty());
    }

    /// A case file can deliberately use `#![cfg(unix)]`. Its parent still
    /// declares it unconditionally.
    #[test]
    fn cfg_inside_a_case_file_is_allowed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &["gated"]);
        write(
            tests.join("all/gated.rs"),
            "#![cfg(unix)]\n#[test] fn t() {}",
        );

        assert!(undeclared(&tests).is_empty());
        assert!(conditional(&tests).is_empty());
    }

    /// Check both forms of extra test target. A directory of fixture data
    /// must still pass.
    #[test]
    fn both_stray_test_target_forms_are_caught() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let tests = scaffold(tmp.path(), &[]);
        write(tests.join("loose.rs"), "");
        write(tests.join("dir_form/main.rs"), "");
        write(tests.join("fixtures/data.json"), "{}");
        write(tests.join("fixtures/nested/more.json"), "{}");

        assert_eq!(stray_test_targets(&tests), ["dir_form", "loose.rs"]);
    }
}
