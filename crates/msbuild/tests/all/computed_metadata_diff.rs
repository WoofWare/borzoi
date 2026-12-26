//! Computed item metadata, held to MSBuild certain-implies-exact where the walk
//! reads a metadatum by value: the `<PackageReference>` and
//! `<ProjectReference>` metadata it publishes.
//!
//! MSBuild keeps a metadatum as its text expands, padding included, so every
//! value the walk publishes must be the one MSBuild holds, exactly. The grid
//! writes each metadatum the walk publishes with every text of [`TEXTS`], and
//! reading a property that holds each hostile value
//! (`borzoi_oracle_harness::hostile`), as an attribute, as an element, and as an
//! element that overrides an attribute. `CompileOrder` and the generic item tables
//! have graders of their own (`fsproj_compile_order_generative_diff`,
//! `fsproj_generic_items_generative_diff`).

use crate::common;

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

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

/// What only an element can hold: whitespace MSBuild keeps, being written as a
/// reference or in a CDATA section, a comment beside text, and markup.
const BODIES: &[&str] = &[
    "&#32;",
    "&#x20;",
    "<![CDATA[ ]]>",
    " <!-- c --> all",
    "<x/>",
];

/// The metadata a `<PackageReference>` publishes.
const PACKAGE: &[&str] = &[
    "Version",
    "VersionOverride",
    "IncludeAssets",
    "ExcludeAssets",
    "PrivateAssets",
];

/// The metadata a `<ProjectReference>` publishes, as the item lists them
/// (`ResolvedItem::published_metadata`), so none it publishes is left out.
fn reference_metadata() -> Vec<&'static str> {
    let item = borzoi_msbuild::ResolvedItem {
        kind: borzoi_msbuild::ItemKind::ProjectReference,
        include: PathBuf::new(),
        reference_output_assembly: ItemMetadataValue::ABSENT,
        exclude_assets: ItemMetadataValue::ABSENT,
        include_assets: ItemMetadataValue::ABSENT,
        private_assets: ItemMetadataValue::ABSENT,
        output_item_type: ItemMetadataValue::ABSENT,
        unmodelled_reference_metadata: false,
        span: 0..0,
    };
    item.published_metadata()
        .iter()
        .map(|(name, _)| *name)
        .collect()
}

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
    let published = reference.published_metadata();
    let Some((_, value)) = published.iter().find(|(published, _)| *published == name) else {
        unreachable!("{name}")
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

/// The grid's evaluators and what it has seen.
struct Grid {
    oracle: Oracle,
    _tmp: TempDir,
    path: PathBuf,
    tally: Tally,
    failures: Vec<String>,
}

impl Grid {
    /// Hold what the walk publishes of the metadatum `name`, on the one item of
    /// `item_type` written with `tail` (the rest of its element) after the
    /// property writes `writes`, to MSBuild's. Whether the walk published it, or
    /// `None` where MSBuild rejects the project, which the walk is not asked of.
    fn check(&mut self, (item_type, name): (&str, &str), writes: &str, tail: &str) -> Option<bool> {
        // A version of its own, so that no other metadatum leaves the list
        // uncertain.
        let version = if item_type == "PackageReference" && name != "Version" {
            " Version=\"1.0\""
        } else {
            ""
        };
        let xml = format!(
            "<Project><PropertyGroup>{PROPERTIES}{writes}</PropertyGroup>\
             <ItemGroup><Other Include=\"o\" /><I Include=\"i\" />\
             <{item_type} Include=\"p\"{version}{tail}</ItemGroup></Project>"
        );
        std::fs::write(&self.path, &xml).unwrap();
        let Some(theirs) = self.oracle.items_meta(&xml, &self.path, item_type, &[name]) else {
            self.tally.rejected += 1;
            return None;
        };
        let parsed = common::parse_fsproj_with_imports(
            &borzoi_msbuild::ProjectFile::buffer(&self.path, &xml).expect("a full path"),
            &HashMap::new(),
            &common::oracle_environment(),
            None,
            None,
        )
        .expect("well-formed");
        let theirs = theirs[0].1.get(name).filter(|v| !v.is_empty()).cloned();
        match published(&parsed, item_type, name) {
            None => {
                self.tally.declined += 1;
                Some(false)
            }
            Some(ours) => {
                self.tally.exact += 1;
                if ours != theirs {
                    self.failures
                        .push(format!("ours {ours:?}, MSBuild's {theirs:?}: {xml}"));
                }
                Some(true)
            }
        }
    }
}

/// Whether `text` holds a `$(…)` that is not a plain `$(Name)`.
fn computes(text: &str) -> bool {
    text.split("$(").skip(1).any(|after| {
        let name = after.split(')').next().unwrap_or_default();
        !name.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// The ways an item of `item_type` writes `body` as the metadatum `name` in an
/// element: alone, and over an attribute.
fn elements(item_type: &str, name: &str, body: &str) -> [String; 2] {
    [
        format!("><{name}>{body}</{name}></{item_type}>"),
        format!(" {name}=\"none\"><{name}>{body}</{name}></{item_type}>"),
    ]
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
    let tmp = TempDir::new().unwrap();
    let mut grid = Grid {
        oracle: Oracle::spawn(),
        path: borzoi_msbuild::observed::host_fs::canonicalize(tmp.path())
            .unwrap()
            .join("Demo.fsproj"),
        _tmp: tmp,
        tally: Tally::default(),
        failures: Vec::new(),
    };
    let metadata: Vec<(&str, &str)> = PACKAGE
        .iter()
        .map(|name| ("PackageReference", *name))
        .chain(
            reference_metadata()
                .into_iter()
                .map(|name| ("ProjectReference", name)),
        )
        .collect();
    let hostile_values = value::alphabet()
        .entries()
        .iter()
        .filter(|entry| entry.dimension != Dimension::OverwrittenLater)
        .map(|entry| (entry.value.render("all"), BTreeSet::from([entry.dimension])));
    let values: Vec<(String, BTreeSet<Dimension>)> =
        std::iter::once(("all".to_owned(), BTreeSet::new()))
            .chain(hostile_values)
            .map(|(held, dimensions)| {
                let written = common::compile_order::xml_escaped(&held);
                (format!("<P>{written}</P>"), dimensions)
            })
            .collect();
    for &(item_type, name) in &metadata {
        let attribute = |text: &str| format!(" {name}=\"{text}\" />");
        // An `Update` of the item, in a group of its own.
        let update = |text: &str| {
            format!(
                " {name}=\"none\" /></ItemGroup><ItemGroup><{item_type} Update=\"p\" \
                 {name}=\"{text}\" />"
            )
        };
        for text in TEXTS {
            for tail in [attribute(text), update(text)] {
                let published = grid.check((item_type, name), "", &tail);
                if computes(text) {
                    assert_ne!(published, Some(true), "a function's result: {tail}");
                }
            }
        }
        for body in TEXTS.iter().chain(BODIES) {
            for tail in elements(item_type, name, body) {
                let published = grid.check((item_type, name), "", &tail);
                if computes(body) {
                    assert_ne!(published, Some(true), "a function's result: {tail}");
                }
            }
        }
        for (writes, dimensions) in &values {
            for tail in elements(item_type, name, "$(P)")
                .into_iter()
                .chain([attribute("$(P)")])
            {
                if let Some(published) = grid.check((item_type, name), writes, &tail) {
                    census.reached(dimensions, if published { "commit" } else { "decline" });
                }
            }
        }
    }
    let Grid {
        tally, failures, ..
    } = grid;
    eprintln!("computed metadata: {tally:?}");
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
    assert!(tally.exact >= 1000, "{tally:?}");
}
