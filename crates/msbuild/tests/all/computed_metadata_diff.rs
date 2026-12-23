//! Computed item metadata, held to MSBuild certain-implies-exact where the walk
//! reads a metadatum by value: the `<PackageReference>` and
//! `<ProjectReference>` metadata it publishes.
//!
//! MSBuild keeps a metadatum as its text expands, padding included, and may
//! throw expanding it. That it may is no doubt of the value (#1779), so every
//! value the walk publishes must be the one MSBuild holds. The grid writes each
//! metadatum the walk publishes with every text of [`TEXTS`], and reading a
//! property that holds each hostile value (`borzoi_oracle_harness::hostile`), as
//! an attribute and as an element. `CompileOrder` and the generic item tables
//! have graders of their own (`fsproj_compile_order_generative_diff`,
//! `fsproj_generic_items_generative_diff`).

use crate::common;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use borzoi_msbuild::{ItemMetadataValue, ParsedProject};
use borzoi_oracle_harness::hostile::{Dimension, coverage, value};
use common::Oracle;
use tempfile::TempDir;

/// The properties a text may read: plain, padded, holding an escaped separator
/// and a backslash, and one the walk refuses to compute.
const PROPERTIES: &str = "<Plain>x y</Plain><Padded> all </Padded><Escaped>a%3bb</Escaped>\
<Back>a\\b</Back><Refused>$([System.String]::Copy('x'))</Refused>";

/// Texts that compute a value: whole, padded, reading properties, functions
/// that keep padding, make it, and take it off, functions the walk does not
/// model or that throw, item lists, metadata, escapes and markup.
const TEXTS: &[&str] = &[
    "all",
    " all ",
    " ",
    "",
    "$(Plain)",
    "$(Padded)",
    "$(Padded.Trim())",
    " $(Padded.Trim())",
    "$(Plain.Substring(0,1))",
    "$(Plain.Split(' ')[1])",
    "$(Plain[9])",
    "$(Escaped)",
    "$(Escaped.Length)",
    "$(Back)",
    "a\\b",
    "$(Unset)",
    "$(Refused)",
    "$([MSBuild]::ValueOrDefault(' all ', 'x'))",
    "$([MSBuild]::ValueOrDefault('', ' none '))",
    "$([MSBuild]::EnsureTrailingSlash('a'))",
    "$([MSBuild]::VersionGreaterThan('2.0', '1.0'))",
    "$([System.IO.Path]::GetFileName('a/b '))",
    "$([System.String]::Copy(' x '))",
    "$([System.String]::IsNullOrEmpty('%(Identity)'))",
    "%(Identity)",
    "%(Filename)",
    "@(Other)",
    "@(Other->'%(Identity) ')",
    "x%20",
    "%20",
    "a&amp;b",
    "&lt;![CDATA[ c ]]&gt;",
];

/// The metadata a `<PackageReference>` publishes.
const PACKAGE: &[&str] = &[
    "Version",
    "VersionOverride",
    "IncludeAssets",
    "ExcludeAssets",
    "PrivateAssets",
];

/// The metadata a `<ProjectReference>` publishes.
const REFERENCE: &[&str] = &[
    "ReferenceOutputAssembly",
    "IncludeAssets",
    "ExcludeAssets",
    "PrivateAssets",
];

/// What the walk publishes of the metadatum `name` of the project's one item of
/// `item_type`: `None` where it claims nothing, else the value, an absent and
/// an empty one alike `None`.
fn published(parsed: &ParsedProject, item_type: &str, name: &str) -> Option<Option<String>> {
    if item_type == "PackageReference" {
        if parsed.package_references_uncertain {
            return None;
        }
        let [package] = parsed.package_references.as_slice() else {
            panic!("a certain list lacks its package: {parsed:#?}");
        };
        let value = match name {
            "Version" => &package.version,
            "VersionOverride" => &package.version_override,
            "IncludeAssets" => &package.include_assets,
            "ExcludeAssets" => &package.exclude_assets,
            "PrivateAssets" => &package.private_assets,
            other => unreachable!("{other}"),
        };
        return Some(value.clone().filter(|value| !value.is_empty()));
    }
    let (_, references) = common::reference_claim(parsed);
    let reference = references.first()?;
    let value = match name {
        "ReferenceOutputAssembly" => &reference.reference_output_assembly,
        "IncludeAssets" => &reference.include_assets,
        "ExcludeAssets" => &reference.exclude_assets,
        "PrivateAssets" => &reference.private_assets,
        other => unreachable!("{other}"),
    };
    match value {
        ItemMetadataValue::Known(value) => Some(value.clone().filter(|value| !value.is_empty())),
        ItemMetadataValue::Unknown => None,
    }
}

/// How the cells of the grid came out.
#[derive(Debug, Default)]
struct Tally {
    exact: usize,
    declined: usize,
    rejected: usize,
}

/// Write `text` as the metadatum `name` of an item of `item_type`, both ways,
/// after the property writes `writes`, and hold what the walk publishes to
/// MSBuild's. The number of cells the walk publishes a value of.
fn check(
    oracle: &mut Oracle,
    path: &Path,
    (item_type, name): (&str, &str),
    (writes, text): (&str, &str),
    tally: &mut Tally,
    failures: &mut Vec<String>,
) -> usize {
    let before = tally.exact;
    // A version of its own, so that no other metadatum leaves the list
    // uncertain.
    let version = if item_type == "PackageReference" && name != "Version" {
        " Version=\"1.0\""
    } else {
        ""
    };
    for item in [
        format!("<{item_type} Include=\"p\"{version} {name}=\"{text}\" />"),
        format!("<{item_type} Include=\"p\"{version}><{name}>{text}</{name}></{item_type}>"),
    ] {
        let xml = format!(
            "<Project><PropertyGroup>{PROPERTIES}{writes}</PropertyGroup>\
             <ItemGroup><Other Include=\"o\" /><I Include=\"i\" />{item}</ItemGroup></Project>"
        );
        std::fs::write(path, &xml).unwrap();
        let Some(theirs) = oracle.items_meta(&xml, path, item_type, &[name]) else {
            tally.rejected += 1;
            continue;
        };
        let parsed = common::parse_fsproj_with_imports(
            &borzoi_msbuild::ProjectFile::buffer(path, &xml).expect("a full path"),
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            None,
        )
        .expect("well-formed");
        let theirs = theirs[0].1.get(name).filter(|v| !v.is_empty()).cloned();
        match published(&parsed, item_type, name) {
            None => tally.declined += 1,
            Some(ours) if ours == theirs => tally.exact += 1,
            Some(ours) => failures.push(format!("ours {ours:?}, MSBuild's {theirs:?}: {xml}")),
        }
    }
    tally.exact - before
}

/// Every metadatum the walk publishes, with every computed text and every
/// hostile property value.
#[test]
fn published_metadata_are_msbuilds_or_declined() {
    let census = coverage::open(
        "crates/msbuild/tests/all/computed_metadata_diff.rs",
        "computed_metadata",
        &[(
            Dimension::OverwrittenLater,
            "a metadatum reads a property's final value, which the final writes draw",
        )],
    );
    let mut oracle = Oracle::spawn();
    let tmp = TempDir::new().unwrap();
    let dir = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let path = dir.join("Demo.fsproj");
    let mut tally = Tally::default();
    let mut failures = Vec::new();
    let metadata: Vec<(&str, &str)> = PACKAGE
        .iter()
        .map(|name| ("PackageReference", *name))
        .chain(REFERENCE.iter().map(|name| ("ProjectReference", *name)))
        .collect();
    let mut computed = 0usize;
    for metadatum in &metadata {
        for text in TEXTS {
            let exact = check(
                &mut oracle,
                &path,
                *metadatum,
                ("", text),
                &mut tally,
                &mut failures,
            );
            computed += if text.contains("$(") { exact } else { 0 };
        }
    }
    let hostile_values = value::alphabet()
        .entries()
        .iter()
        .filter(|entry| entry.dimension != Dimension::OverwrittenLater)
        .map(|entry| (entry.value.render("all"), BTreeSet::from([entry.dimension])));
    for (held, dimensions) in
        std::iter::once(("all".to_owned(), BTreeSet::new())).chain(hostile_values)
    {
        let writes = format!("<P>{}</P>", common::compile_order::xml_escaped(&held));
        for metadatum in &metadata {
            let exact = check(
                &mut oracle,
                &path,
                *metadatum,
                (&writes, "$(P)"),
                &mut tally,
                &mut failures,
            );
            census.reached(&dimensions, if exact > 0 { "commit" } else { "decline" });
        }
    }
    eprintln!("computed metadata: {tally:?}, {computed} exact of texts that compute");
    assert!(
        failures.is_empty(),
        "{} cells wrong:\n{}",
        failures.len(),
        failures[..failures.len().min(20)].join("\n")
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-msbuild --test all \
         computed_metadata_diff::",
    );
    assert!(computed >= 100, "{computed}: {tally:?}");
}
