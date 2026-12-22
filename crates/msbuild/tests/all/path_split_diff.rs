//! Differential: `[System.IO.Path]::GetFileName` and `GetDirectoryName`
//! against MSBuild's evaluator, through the `tools/msbuild-condition-oracle`
//! `expand` and `project` ops, certain-implies-exact.
//!
//! The domain the property evaluator commits on is closed: on a Unix host, a
//! whole `$(…)` that is one of the two calls on `$(Name)`, or on one of the two
//! calls on `$(Name)`, where the property decodes to an absolute path below the root, holding no `\`, no control
//! character, no character above U+FFFF, no empty component but the last (one
//! trailing slash) and no `.` or `..`. There the two split the path at its last
//! slash. Every
//! such point must commit, to a value computed here independently, and
//! MSBuild must give the same; every other point may decline, and any it
//! commits on MSBuild must agree with.
//!
//! The `Microsoft.Testing.*` packages import the file of their own
//! target-framework folder this way ([`PACKAGE_IMPORT`]), so a decline leaves
//! the import set of every project holding one undecided.
#![cfg(unix)]

use crate::common;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use borzoi_msbuild::observed::host_fs;
use borzoi_msbuild::test_support::{Issue, PropertyMap, substitute};
use borzoi_msbuild::{ProjectFile, PropertyRead};
use borzoi_oracle_harness::hostile::{Dimension, coverage, name, value};
use common::Oracle;

/// The hostile values the sweep does not draw, for the reasons
/// `version_to_string_diff` gives (#1227).
const EXCLUDED: &[(Dimension, &str)] = &[
    (
        Dimension::OverwrittenLater,
        "the sweep expands one expression against a property table, where no later write puts \
         a value back",
    ),
    (
        Dimension::SelfSetProperty,
        "each value holds a `$(…)`, which the oracle's property body expands and the walk's \
         property table holds as text, so the two sides would grade different inputs (#1227)",
    ),
    (
        Dimension::ReadsTheBuild,
        "each value holds a `$(…)`, which the oracle's property body expands and the walk's \
         property table holds as text, so the two sides would grade different inputs (#1227)",
    ),
    (
        Dimension::NonUtf8,
        "a property value is text: no project spells bytes that are not UTF-8 (`name::as_text`)",
    ),
];

/// The import the `Microsoft.Testing.*` packages write, of `X.props`.
const PACKAGE_IMPORT: &str = r"$(MSBuildThisFileDirectory)..\..\build\$([System.IO.Path]::GetFileName($([System.IO.Path]::GetDirectoryName($(MSBuildThisFileDirectory)))))\X.props";

/// Path components: plain, dotted, spaced, escaped (a space, a slash, a
/// backslash, a dot), outside ASCII, an option, empty, `.`, `..`, and one
/// holding a backslash.
const COMPONENTS: &[&str] = &[
    "a",
    "net8.0",
    ".x",
    " ",
    "a%20b",
    "a%2fb",
    "a%5cb",
    "%2e",
    "é",
    "\u{1f600}abc",
    "-o",
    "",
    ".",
    "..",
    "a\\b",
];

/// What a call must commit to on a decoded path, or `None` outside the domain.
type Reference = fn(&str) -> Option<String>;

/// The calls, over `D`.
const CALLS: &[(&str, Reference)] = &[
    ("$([System.IO.Path]::GetFileName($(D)))", |d| {
        split(d).map(|(_, name)| name)
    }),
    ("$([System.IO.Path]::GetDirectoryName( $(D) ))", |d| {
        split(d).map(|(directory, _)| directory)
    }),
    (
        "$([system.io.path]::getfilename($([System.IO.Path]::GetDirectoryName($(D)))))",
        |d| split(&split(d)?.0).map(|(_, name)| name),
    ),
    (
        "$([System.IO.Path]::GetDirectoryName($([System.IO.Path]::GetDirectoryName($(D)))))",
        |d| split(&split(d)?.0).map(|(directory, _)| directory),
    ),
    // A file's name is no absolute path, so nothing is taken of it.
    (
        "$([System.IO.Path]::GetFileName($([System.IO.Path]::GetFileName($(D)))))",
        |_| None,
    ),
    (
        "$([System.IO.Path]::GetDirectoryName($([System.IO.Path]::GetFileName($(D)))))",
        |_| None,
    ),
    // Outside the domain: quoted, beside other text, an opener nothing closes
    // (after which MSBuild expands nothing), and another function's result.
    ("$([System.IO.Path]::GetFileName('$(D)'))", |_| None),
    ("$([System.IO.Path]::GetFileName($(D)x))", |_| None),
    ("$([System.IO.Path]::GetFileName('/a/$(/$(D)'))", |_| None),
    (
        "$([System.IO.Path]::GetDirectoryName($([MSBuild]::EnsureTrailingSlash('/a/$($(D)'))))",
        |_| None,
    ),
    (
        "$([System.IO.Path]::GetDirectoryName($([MSBuild]::NormalizePath('/dir','\\sub','$(D)'))))",
        |_| None,
    ),
    (
        "$([System.IO.Path]::GetFileName($([MSBuild]::EnsureTrailingSlash($(D)))))",
        |_| None,
    ),
    (
        "$([System.IO.Path]::GetFileName($(D.TrimStart('x'))))",
        |_| None,
    ),
    (
        "$([System.IO.Path]::GetFileName($([System.IO.Path]::GetDirectoryName($([System.IO.Path]::GetDirectoryName($(D)))))))",
        |_| None,
    ),
    // A string member chained on the result, and a function given it.
    (
        "$([System.IO.Path]::GetDirectoryName($(D)).StartsWith($([MSBuild]::NormalizePath('/dir','\\a'))))",
        |_| None,
    ),
    (
        "$([MSBuild]::EnsureTrailingSlash($([System.IO.Path]::GetDirectoryName($(D)))))",
        |_| None,
    ),
    (
        "$([System.IO.Path]::GetFileName($(D)).TrimStart('\u{1f601}\u{1f200}'))",
        |_| None,
    ),
];

/// The reference: a decoded path of the domain, split at its last slash.
fn split(path: &str) -> Option<(String, String)> {
    let components: Vec<&str> = path.split('/').collect();
    let [first, middle @ .., last] = components.as_slice() else {
        return None;
    };
    let outside = |c: &str| matches!(c, "" | "." | "..");
    if !first.is_empty()
        || middle.iter().any(|c| outside(c))
        || matches!(*last, "." | "..")
        || (middle.is_empty() && last.is_empty())
        || path.contains(|c: char| c == '\\' || c.is_control() || c > '\u{ffff}')
    {
        return None;
    }
    let directory = middle.join("/");
    Some((format!("/{directory}"), (*last).to_owned()))
}

/// Our expansion: a commit, or `None` for a decline. Any other claim is one
/// this family has no use for.
fn ours(expression: &str, d: &str) -> Result<Option<String>, Vec<Issue>> {
    let mut table = PropertyMap::new();
    table.insert("D".to_owned(), d.to_owned());
    let (expanded, issues) = substitute(expression, &table);
    if issues.is_empty() {
        Ok(Some(expanded))
    } else if issues
        .iter()
        .all(|issue| matches!(issue, Issue::Unsupported { .. }))
    {
        Ok(None)
    } else {
        Err(issues)
    }
}

/// Every path of up to three [`COMPONENTS`], absolute and relative, and every
/// hostile value and file name alone, as a component and after a path.
#[test]
fn path_split_sweep() {
    let mut oracle = Oracle::spawn();
    let census = coverage::open(
        "crates/msbuild/tests/all/path_split_diff.rs",
        "path_split",
        EXCLUDED,
    );
    let mut paths: Vec<(String, BTreeSet<Dimension>)> = Vec::new();
    for a in COMPONENTS {
        paths.push(((*a).to_owned(), BTreeSet::new()));
        paths.push((format!("/{a}"), BTreeSet::new()));
        for b in COMPONENTS {
            paths.push((format!("{a}/{b}"), BTreeSet::new()));
            paths.push((format!("/{a}/{b}"), BTreeSet::new()));
            for c in COMPONENTS {
                paths.push((format!("/{a}/{b}/{c}"), BTreeSet::new()));
            }
        }
    }
    let excluded: BTreeSet<Dimension> = EXCLUDED.iter().map(|(d, _)| *d).collect();
    let values = value::alphabet()
        .entries()
        .iter()
        .map(|entry| (entry.dimension, entry.value.render("net8.0")));
    let names = name::as_text("net8", ".0")
        .into_iter()
        // A `$(` spelt so that a property body holds it as text, as the table
        // on our side does (#1227).
        .map(|entry| (entry.dimension, entry.value.replace("$(", "%24(")));
    for (dimension, hostile) in values.chain(names) {
        if excluded.contains(&dimension) {
            continue;
        }
        for path in [
            hostile.clone(),
            format!("/p/{hostile}/"),
            format!("/p/{hostile}/net8.0"),
        ] {
            paths.push((path, BTreeSet::from([dimension])));
        }
    }
    let (mut must_commit, mut committed_count) = (0usize, 0usize);
    let mut violations = Vec::new();
    for (path, hostile) in &paths {
        let props = vec![("D".to_owned(), path.clone())];
        let decoded = borzoi_msbuild::test_support::unescape(path);
        for (call, reference) in CALLS {
            let reference = reference(&decoded);
            let committed = match ours(call, path) {
                Ok(committed) => committed,
                Err(issues) => {
                    violations.push(format!("{call} of {path:?}: we claim {issues:?}"));
                    census.reached(hostile, "other");
                    continue;
                }
            };
            census.reached(
                hostile,
                if committed.is_some() {
                    "commit"
                } else {
                    "decline"
                },
            );
            if let Some(reference) = &reference {
                must_commit += 1;
                if committed.as_ref() != Some(reference) {
                    violations.push(format!(
                        "{call} of {path:?}: must commit {reference:?}, we give {committed:?}"
                    ));
                }
            }
            let Some(committed) = committed else { continue };
            committed_count += 1;
            // Between sentinels, so a property body's trimming hides nothing.
            let theirs = oracle.expand(&format!("|{call}|"), &props);
            if theirs.as_deref() != Some(format!("|{committed}|").as_str()) {
                violations.push(format!(
                    "{call} of {path:?}: we commit {committed:?}, MSBuild gives {theirs:?}"
                ));
            }
        }
    }
    eprintln!("path split sweep: {committed_count} committed, {must_commit} must commit");
    assert!(
        violations.is_empty(),
        "{} violations:\n{}",
        violations.len(),
        violations[..violations.len().min(30)].join("\n")
    );
    assert!(
        must_commit >= 1000,
        "too few in-domain points: {must_commit}"
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         path_split_diff::",
    );
}

/// [`PACKAGE_IMPORT`] in a package laid out as NuGet lays the testing packages
/// out, under package and framework folders of plain and odd names: where we
/// commit to what the imported file sets, MSBuild sets the same, and under a
/// plain name we must commit.
#[test]
fn a_package_imports_the_file_of_its_own_framework_folder() {
    const NAMES: &[(&str, bool)] = &[
        ("net8.0", true),
        ("netstandard2.0", true),
        ("a b", true),
        ("é", true),
        ("a%20b", false),
        ("a%2fb", false),
        ("a;b", false),
    ];
    let mut oracle = Oracle::spawn();
    let mut violations = Vec::new();
    for (package, plain_package) in NAMES {
        for (framework, plain_framework) in NAMES {
            let dir = tempfile::TempDir::new().unwrap();
            let root = host_fs::canonicalize(dir.path()).unwrap();
            let write = |path: &Path, text: &str| {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            };
            write(
                &root
                    .join(package)
                    .join("buildTransitive")
                    .join(framework)
                    .join("X.props"),
                &format!("<Project><Import Project=\"{PACKAGE_IMPORT}\" /></Project>"),
            );
            write(
                &root
                    .join(package)
                    .join("build")
                    .join(framework)
                    .join("X.props"),
                "<Project><PropertyGroup><R>imported</R></PropertyGroup></Project>",
            );
            let escaped = |name: &str| name.replace('%', "%25").replace(';', "%3b");
            let xml = format!(
                "<Project><Import Project=\"{}/buildTransitive/{}/X.props\" />\
                 <PropertyGroup><S>[$(R)]</S></PropertyGroup></Project>",
                escaped(package),
                escaped(framework)
            );
            let path = root.join("p.fsproj");
            std::fs::write(&path, &xml).unwrap();
            let theirs = oracle
                .project(&xml, &["S".to_owned()], Some(&path), &[])
                .map(|values| values["S"].clone());
            let parsed = common::parse_fsproj_with_imports(
                &ProjectFile::buffer(&path, &xml).unwrap(),
                &HashMap::new(),
                &common::oracle_environment(),
                None,
                None,
            )
            .unwrap();
            // An answer that `S` is unset is a claim too, and a wrong one.
            let ours = match parsed.property("S") {
                PropertyRead::Value(value) => Some(value.to_string()),
                PropertyRead::Unset => Some("unset".to_owned()),
                _ => None,
            };
            let plain = *plain_package && *plain_framework;
            if (ours.is_some() && ours != theirs)
                || (plain && ours.as_deref() != Some("[imported]"))
            {
                violations.push(format!(
                    "{package}/{framework}: we give {ours:?}, MSBuild {theirs:?}"
                ));
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}
