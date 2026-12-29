use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use borzoi_nuget::{
    DirectPackageRequirement, NuGetFramework, NuGetVersion, PackageId, PackageIdentity,
    PackagePaths, PackageReadError, ResolveDecline, VersionRange, resolve_offline,
};
use proptest::prelude::*;

#[derive(Debug, Clone)]
struct Dep {
    id: String,
    version: String,
    include: Option<String>,
    exclude: Option<String>,
}

fn id(s: &str) -> PackageId {
    PackageId::parse(s).unwrap_or_else(|e| panic!("{s:?} should parse as package id: {e}"))
}

fn version(s: &str) -> NuGetVersion {
    NuGetVersion::parse(s).unwrap_or_else(|e| panic!("{s:?} should parse as version: {e}"))
}

fn range(s: &str) -> VersionRange {
    VersionRange::parse(s).unwrap_or_else(|e| panic!("{s:?} should parse as range: {e}"))
}

fn framework(s: &str) -> NuGetFramework {
    NuGetFramework::parse(s).unwrap_or_else(|e| panic!("{s:?} should parse as framework: {e}"))
}

fn req(id: &str, range: &str) -> DirectPackageRequirement {
    DirectPackageRequirement::new(self::id(id), self::range(range))
}

fn write_package(root: &Path, id: &str, version: &str, deps: &[Dep]) -> PackageIdentity {
    let identity = PackageIdentity::new(self::id(id), self::version(version));
    let paths = PackagePaths::new(root, &identity);
    fs::create_dir_all(&paths.package_dir).expect("package dir");
    fs::write(&paths.metadata_path, "{}").expect("commit marker");
    fs::write(&paths.nuspec_path, nuspec(id, version, deps)).expect("nuspec");
    identity
}

fn write_uncommitted_package(root: &Path, id: &str, version: &str, deps: &[Dep]) {
    let identity = PackageIdentity::new(self::id(id), self::version(version));
    let paths = PackagePaths::new(root, &identity);
    fs::create_dir_all(&paths.package_dir).expect("package dir");
    fs::write(&paths.nuspec_path, nuspec(id, version, deps)).expect("nuspec");
}

fn nuspec(id: &str, version: &str, deps: &[Dep]) -> String {
    let dependencies = if deps.is_empty() {
        String::new()
    } else {
        let deps = deps
            .iter()
            .map(|dep| {
                let include = dep
                    .include
                    .as_ref()
                    .map(|value| format!(r#" include="{value}""#))
                    .unwrap_or_default();
                let exclude = dep
                    .exclude
                    .as_ref()
                    .map(|value| format!(r#" exclude="{value}""#))
                    .unwrap_or_default();
                format!(
                    r#"        <dependency id="{}" version="{}"{}{} />"#,
                    dep.id, dep.version, include, exclude
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            r#"
    <dependencies>
      <group targetFramework="net8.0">
{deps}
      </group>
    </dependencies>"#
        )
    };

    format!(
        r#"
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
  <metadata>
    <id>{id}</id>
    <version>{version}</version>
    <authors>a</authors>
    <description>d</description>{dependencies}
  </metadata>
</package>
"#
    )
}

fn dep(id: &str, version: &str) -> Dep {
    Dep {
        id: id.to_owned(),
        version: version.to_owned(),
        include: None,
        exclude: None,
    }
}

fn package_ids(result: &borzoi_nuget::ResolvedPackageClosure) -> Vec<String> {
    result
        .packages
        .iter()
        .map(|package| package.identity.id.as_str().to_owned())
        .collect()
}

#[test]
fn non_envelope_project_frameworks_decline_before_resolution() {
    let root = tempfile::tempdir().expect("root");

    for tfm in ["any", "agnostic", "windowsphone81"] {
        let err = resolve_offline(root.path(), &framework(tfm), &[])
            .expect_err("resolver must decline project TFMs outside its exact envelope");

        assert!(
            matches!(err, ResolveDecline::UnsupportedProjectFramework { .. }),
            "unexpected error for {tfm:?}: {err:?}"
        );
    }
}

#[test]
fn resolves_direct_package_from_supplied_global_packages_root() {
    let unused_root = tempfile::tempdir().expect("unused root");
    let actual_root = tempfile::tempdir().expect("actual root");
    write_package(actual_root.path(), "Alpha", "1.0.0", &[]);

    let err = resolve_offline(
        unused_root.path(),
        &framework("net8.0"),
        &[req("Alpha", "1.0.0")],
    )
    .expect_err("package is absent from the supplied root");

    assert!(
        matches!(
            &err,
            ResolveDecline::PackageRead { source, .. }
                if matches!(source.as_ref(), PackageReadError::NotInstalled { .. })
        ),
        "unexpected error: {err:?}"
    );

    let result = resolve_offline(
        actual_root.path(),
        &framework("net8.0"),
        &[req("Alpha", "1.0.0")],
    )
    .expect("package resolves from explicit root");

    assert_eq!(package_ids(&result), ["Alpha"]);
}

#[test]
fn walks_transitive_dependency_groups_for_target_framework() {
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "1.0.0", &[dep("Beta", "2.0.0")]);
    write_package(root.path(), "Beta", "2.0.0", &[]);

    let result = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", "1.0.0")])
        .expect("closure resolves");

    assert_eq!(package_ids(&result), ["Alpha", "Beta"]);
}

/// With the global packages folder as its only source, NuGet picks
/// the lowest installed version in range. A feed could supply a lower
/// version. Checking for that possibility is the caller's responsibility.
#[test]
fn an_edge_whose_lower_bound_is_not_installed_resolves_to_the_next_installed_version() {
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "2.0.0", &[]);

    let closure = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", "1.0.0")])
        .expect("the next installed version satisfies the range");

    assert_eq!(package_ids(&closure), ["Alpha"]);
    assert!(
        closure.packages[0]
            .identity
            .version
            .eq_strict(&version("2.0.0"))
    );
    assert_eq!(
        closure
            .examined
            .iter()
            .map(|identity| identity.version.to_normalized_string())
            .collect::<Vec<_>>(),
        ["2.0.0"]
    );
}

#[test]
fn uncommitted_exact_lower_bound_declines() {
    let root = tempfile::tempdir().expect("root");
    write_uncommitted_package(root.path(), "Alpha", "1.0.0", &[]);

    let err = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", "1.0.0")])
        .expect_err("uncommitted package cannot be trusted");

    assert!(
        matches!(
            &err,
            ResolveDecline::PackageRead { source, .. }
                if matches!(source.as_ref(), PackageReadError::NotInstalled { .. })
        ),
        "unexpected error: {err:?}"
    );
}

/// The resolver declines a floating range. For an ordinary range,
/// an empty cache means the package is missing (NU1101), even if the
/// request has no lower bound or excludes that bound.
#[test]
fn floating_ranges_decline_and_other_shapes_resolve_as_restore_does() {
    let root = tempfile::tempdir().expect("root");

    let floating = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", "1.*")])
        .expect_err("floating versions need feed state");
    assert!(
        matches!(floating, ResolveDecline::FloatingRange { .. }),
        "unexpected error: {floating:?}"
    );

    for shape in ["(, 2.0]", "(1.0, )"] {
        let missing = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", shape)])
            .expect_err("nothing installed satisfies the range");
        assert!(
            matches!(
                &missing,
                ResolveDecline::PackageRead { identity, source }
                    if identity.id == id("Alpha")
                        && matches!(**source, borzoi_nuget::PackageReadError::NotInstalled { .. })
            ),
            "{shape}: unexpected error: {missing:?}"
        );
    }

    // With a version installed above an exclusive lower bound, the edge
    // resolves to it.
    write_package(root.path(), "Alpha", "1.5.0", &[]);
    let closure = resolve_offline(
        root.path(),
        &framework("net8.0"),
        &[req("Alpha", "(1.0, )")],
    )
    .expect("the next installed version satisfies the range");
    assert_eq!(package_ids(&closure), ["Alpha"]);
    assert_eq!(
        closure.packages[0].identity.version.to_normalized_string(),
        "1.5.0"
    );
}

/// Alpha needs Gamma 1.0.0 or later. Beta needs Gamma 2.0.0 or later.
/// Version 2.0.0 satisfies both requirements.
///
/// Install both versions of Gamma so Alpha and Beta initially find
/// different versions. If we installed only 2.0.0, both requests would
/// find that version immediately and we wouldn't exercise the choice.
#[test]
fn cousin_requirements_merge_to_the_higher_version() {
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "1.0.0", &[dep("Gamma", "1.0.0")]);
    write_package(root.path(), "Beta", "1.0.0", &[dep("Gamma", "2.0.0")]);
    write_package(root.path(), "Gamma", "1.0.0", &[]);
    write_package(root.path(), "Gamma", "2.0.0", &[]);

    let closure = resolve_offline(
        root.path(),
        &framework("net8.0"),
        &[req("Alpha", "1.0.0"), req("Beta", "1.0.0")],
    )
    .expect("cousins merge to the greater lower bound");

    assert_eq!(
        closure
            .packages
            .iter()
            .map(|package| (
                package.identity.id.as_str().to_owned(),
                package.identity.version.to_normalized_string()
            ))
            .collect::<Vec<_>>(),
        [
            ("Alpha".to_owned(), "1.0.0".to_owned()),
            ("Beta".to_owned(), "1.0.0".to_owned()),
            ("Gamma".to_owned(), "2.0.0".to_owned()),
        ]
    );
}

/// Alpha and Beta require different exact versions of Gamma. Neither
/// version can satisfy both requests, so NuGet reports NU1107.
#[test]
fn cousins_that_cannot_agree_are_a_version_conflict() {
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "1.0.0", &[dep("Gamma", "[1.0.0]")]);
    write_package(root.path(), "Beta", "1.0.0", &[dep("Gamma", "[2.0.0]")]);
    write_package(root.path(), "Gamma", "1.0.0", &[]);
    write_package(root.path(), "Gamma", "2.0.0", &[]);

    let err = resolve_offline(
        root.path(),
        &framework("net8.0"),
        &[req("Alpha", "1.0.0"), req("Beta", "1.0.0")],
    )
    .expect_err("restore fails this graph with NU1107");

    assert!(
        matches!(
            &err,
            ResolveDecline::VersionConflict { id, .. } if id == &self::id("Gamma")
        ),
        "unexpected error: {err:?}"
    );
}

/// The project asks for Gamma 3.0.0 directly, so that version takes
/// precedence over the minimum of 1.0.0 that Alpha requires.
#[test]
fn a_direct_dependency_eclipses_a_deeper_one() {
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "1.0.0", &[dep("Gamma", "1.0.0")]);
    write_package(root.path(), "Gamma", "3.0.0", &[]);

    let closure = resolve_offline(
        root.path(),
        &framework("net8.0"),
        &[req("Alpha", "1.0.0"), req("Gamma", "3.0.0")],
    )
    .expect("the direct edge eclipses the transitive one");

    assert_eq!(
        closure
            .packages
            .iter()
            .map(|package| (
                package.identity.id.as_str().to_owned(),
                package.identity.version.to_normalized_string()
            ))
            .collect::<Vec<_>>(),
        [
            ("Alpha".to_owned(), "1.0.0".to_owned()),
            ("Gamma".to_owned(), "3.0.0".to_owned()),
        ]
    );
}

/// If the project requests a lower version than its dependency
/// requires, NuGet reports a downgrade (NU1605).
#[test]
fn a_direct_dependency_below_a_transitive_one_is_a_downgrade() {
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "1.0.0", &[dep("Gamma", "2.0.0")]);
    write_package(root.path(), "Gamma", "1.0.0", &[]);
    write_package(root.path(), "Gamma", "2.0.0", &[]);

    let err = resolve_offline(
        root.path(),
        &framework("net8.0"),
        &[req("Alpha", "1.0.0"), req("Gamma", "1.0.0")],
    )
    .expect_err("restore fails this graph with NU1605");

    assert!(
        matches!(
            &err,
            ResolveDecline::Downgrade { id, .. } if id == &self::id("Gamma")
        ),
        "unexpected error: {err:?}"
    );
}

/// Filtering a dependency's assets leaves the package list unchanged.
#[test]
fn dependency_asset_filters_do_not_change_the_closure() {
    let root = tempfile::tempdir().expect("root");
    write_package(
        root.path(),
        "Alpha",
        "1.0.0",
        &[Dep {
            id: "Beta".to_owned(),
            version: "2.0.0".to_owned(),
            include: Some("compile".to_owned()),
            exclude: None,
        }],
    );
    write_package(root.path(), "Beta", "2.0.0", &[]);

    let closure = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", "1.0.0")])
        .expect("an asset filter does not stop resolution");
    let ids: Vec<&str> = closure
        .packages
        .iter()
        .map(|package| package.identity.id.as_str())
        .collect();
    assert_eq!(ids, ["Alpha", "Beta"]);
}

#[test]
fn dependency_cycles_decline() {
    // `dotnet restore` fails a dependency cycle (NU1108), so resolving one
    // would be an over-resolution; the resolver must decline. (The end-to-end
    // differential against real NuGet lives in `resolver_diff.rs`.)
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "1.0.0", &[dep("Beta", "1.0.0")]);
    write_package(root.path(), "Beta", "1.0.0", &[dep("Alpha", "1.0.0")]);

    let err = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", "1.0.0")])
        .expect_err("a dependency cycle must not resolve");
    assert!(
        matches!(&err, ResolveDecline::DependencyCycle { cycle } if cycle.len() >= 2),
        "unexpected error: {err:?}"
    );

    // A self-cycle is a cycle too.
    let root = tempfile::tempdir().expect("root");
    write_package(root.path(), "Alpha", "1.0.0", &[dep("Alpha", "1.0.0")]);
    let err = resolve_offline(root.path(), &framework("net8.0"), &[req("Alpha", "1.0.0")])
        .expect_err("a self-cycle must not resolve");
    assert!(
        matches!(&err, ResolveDecline::DependencyCycle { .. }),
        "unexpected error: {err:?}"
    );
}

fn acyclic_edges() -> impl Strategy<Value = (usize, Vec<Vec<usize>>)> {
    (1usize..=6, proptest::collection::vec(any::<u16>(), 6)).prop_map(|(count, masks)| {
        let mut edges = vec![Vec::new(); count];
        for i in 0..count {
            for j in (i + 1)..count {
                if (masks[i] & (1 << j)) != 0 {
                    edges[i].push(j);
                }
            }
        }
        (count, edges)
    })
}

fn reachable_from_root(edges: &[Vec<usize>]) -> BTreeSet<usize> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![0usize];
    while let Some(node) = stack.pop() {
        if !seen.insert(node) {
            continue;
        }
        stack.extend(edges[node].iter().copied());
    }
    seen
}

proptest! {
    #[test]
    fn resolves_generated_acyclic_no_conflict_graphs((count, edges) in acyclic_edges()) {
        let root = tempfile::tempdir().expect("root");
        for (node, _) in edges.iter().enumerate().take(count) {
            let deps = edges[node]
                .iter()
                .map(|target| dep(&format!("P{target}"), &format!("{}.0.0", target + 1)))
                .collect::<Vec<_>>();
            write_package(root.path(), &format!("P{node}"), &format!("{}.0.0", node + 1), &deps);
        }

        let result = resolve_offline(
            root.path(),
            &framework("net8.0"),
            &[req("P0", "1.0.0")],
        )
        .expect("generated graph is acyclic and version-consistent");

        let actual = result
            .packages
            .iter()
            .map(|package| package.identity.id.as_str().to_owned())
            .collect::<Vec<_>>();
        let expected = reachable_from_root(&edges)
            .into_iter()
            .map(|node| format!("P{node}"))
            .collect::<Vec<_>>();
        prop_assert_eq!(actual, expected);
    }
}
