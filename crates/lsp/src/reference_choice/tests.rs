//! What the comparisons with real compilers and builds don't reach: the cases
//! we decline, and the tables taken from F# and the SDK.

use super::*;
use borzoi_assembly::Version;

use crate::observed::host_fs;

fn manifest(name: &str, major: u16, file_version: FileVersion) -> Manifest {
    Manifest {
        identity: AssemblyIdentity {
            name: name.to_string(),
            version: Version {
                major,
                minor: 0,
                build: 0,
                revision: 0,
            },
            public_key_token: None,
        },
        culture: Some(String::new()),
        file_version,
    }
}

const V1: FileVersion = FileVersion::Is([1, 0, 0, 0]);

fn package(id: &str, against_framework: AgainstFramework) -> ReferenceOrigin {
    ReferenceOrigin::Package {
        id: Some(id.to_string()),
        against_framework,
    }
}

fn project(spelt: &str) -> ReferenceOrigin {
    ReferenceOrigin::FsharpProject {
        spelt: vec![PathBuf::from(spelt)],
        spelt_from_real_folder: vec![PathBuf::from(spelt)],
        in_build: InBuild::Yes,
    }
}

fn project_that(in_build: InBuild) -> ReferenceOrigin {
    ReferenceOrigin::FsharpProject {
        spelt: vec![PathBuf::from("/z/Shared.dll")],
        spelt_from_real_folder: vec![PathBuf::from("/z/Shared.dll")],
        in_build,
    }
}

type Reference = (&'static str, ReferenceOrigin, Manifest);

fn fates(references: &[Reference]) -> Vec<Fate> {
    let refs: Vec<(&Path, &ReferenceOrigin, Option<&Manifest>)> = references
        .iter()
        .map(|(path, origin, manifest)| (Path::new(*path), origin, Some(manifest)))
        .collect();
    build_reads(&refs)
}

#[test]
fn a_clash_we_cannot_place_is_undecided_and_spoils_nothing_else() {
    let by_version = AgainstFramework::ByVersion;
    let shared = |major| manifest("Shared", major, V1);
    let r = |path, origin, manifest| (path, origin, manifest);
    let clashes: Vec<(&str, [Reference; 2])> = vec![
        (
            "the project sorts first from the real folder and last through a link to it",
            [
                r("/m/Shared.dll", package("p", by_version), shared(1)),
                r(
                    "/a/Shared.dll",
                    ReferenceOrigin::FsharpProject {
                        spelt: vec![PathBuf::from("/z/Shared.dll")],
                        spelt_from_real_folder: vec![PathBuf::from("/a/Shared.dll")],
                        in_build: InBuild::Yes,
                    },
                    shared(2),
                ),
            ],
        ),
        (
            "the order turns on a letter outside ASCII",
            [
                r(
                    "/\u{e9}/Shared.dll",
                    project("/\u{e9}/Shared.dll"),
                    shared(1),
                ),
                r("/z/Shared.dll", project("/z/Shared.dll"), shared(2)),
            ],
        ),
        (
            "a C# project's path isn't its output's",
            [
                r("/a/Shared.dll", ReferenceOrigin::CsharpProject, shared(1)),
                r("/z/Shared.dll", project("/z/Shared.dll"), shared(2)),
            ],
        ),
        (
            "the build may not reference the project",
            [
                r("/a/Shared.dll", project("/a/Shared.dll"), shared(1)),
                r("/z/Shared.dll", project_that(InBuild::Unknown), shared(2)),
            ],
        ),
        (
            "nothing says whether the framework replaces the package",
            [
                r(
                    "/a/Shared.dll",
                    package("p", AgainstFramework::Unclear),
                    shared(2),
                ),
                r("/z/Shared.dll", ReferenceOrigin::Framework, shared(1)),
            ],
        ),
        (
            "equal versions, and a file version we can't read",
            [
                r("/a/Shared.dll", package("p", by_version), shared(1)),
                r(
                    "/z/Shared.dll",
                    package("q", by_version),
                    manifest("Shared", 1, FileVersion::Unclear),
                ),
            ],
        ),
        (
            "equal but for a culture we can't read",
            [
                r("/a/Shared.dll", project("/a/Shared.dll"), shared(1)),
                r(
                    "/z/Shared.dll",
                    package("p", by_version),
                    Manifest {
                        culture: None,
                        ..shared(1)
                    },
                ),
            ],
        ),
    ];
    for (why, clash) in clashes {
        let mut references = clash.to_vec();
        references.push(r(
            "/z/Bystander.dll",
            ReferenceOrigin::Framework,
            manifest("Bystander", 1, V1),
        ));
        assert_eq!(
            fates(&references),
            [Fate::Undecided, Fate::Undecided, Fate::Read],
            "{why}"
        );
    }
}

/// The caller's order says nothing: every order of every three of these DLLs
/// gives each the same fate.
#[test]
fn the_order_of_the_references_does_not_matter() {
    let by_version = AgainstFramework::ByVersion;
    let pool: Vec<Reference> = vec![
        (
            "/p/b/Shared.dll",
            package("b", by_version),
            manifest("Shared", 1, V1),
        ),
        (
            "/p/a/Shared.dll",
            package("a", by_version),
            manifest("Shared", 1, V1),
        ),
        (
            "/p/c/Shared.dll",
            package("c", by_version),
            manifest("Shared", 2, V1),
        ),
        (
            "/p/d/Shared.dll",
            package("d", by_version),
            manifest("Other", 3, V1),
        ),
        (
            "/p/e/Other.dll",
            package("e", by_version),
            manifest("Other", 1, V1),
        ),
        (
            "/p/f/Shared.dll",
            package("f", AgainstFramework::Yields),
            manifest("Shared", 9, V1),
        ),
        (
            "/p/g/Shared.dll",
            package("g", by_version),
            manifest("Shared", 1, FileVersion::Absent),
        ),
        (
            "/f/Shared.dll",
            ReferenceOrigin::Framework,
            manifest("Shared", 1, V1),
        ),
        (
            "/r/Shared.dll",
            project("/r/Shared.dll"),
            manifest("Shared", 1, V1),
        ),
        (
            "/s/Shared.dll",
            project("/s/Shared.dll"),
            manifest("Shared", 5, V1),
        ),
        (
            "/t/shared.dll",
            project("/t/shared.dll"),
            manifest("shared", 1, V1),
        ),
    ];
    let mut decided = 0;
    for a in 0..pool.len() {
        for b in a + 1..pool.len() {
            for c in b + 1..pool.len() {
                let reference = fates(&[pool[a].clone(), pool[b].clone(), pool[c].clone()]);
                decided += usize::from(!reference.contains(&Fate::Undecided));
                for order in [[0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
                    let three = [a, b, c];
                    let got = fates(&order.map(|i| pool[three[i]].clone()));
                    assert_eq!(got, order.map(|i| reference[i]), "{three:?} as {order:?}");
                }
            }
        }
    }
    assert!(decided > 100, "only {decided} of the 165 sets are decided");
}

/// A project that NuGet left out takes no part in a clash, though its path
/// sorts first.
#[test]
fn a_project_that_nuget_left_out_loses() {
    let clash = |in_build| {
        fates(&[
            (
                "/z/Shared.dll",
                project_that(in_build),
                manifest("Shared", 9, V1),
            ),
            (
                "/zz/Shared.dll",
                project("/zz/Shared.dll"),
                manifest("Shared", 1, V1),
            ),
        ])
    };
    assert_eq!(clash(InBuild::Yes), [Fate::Read, Fate::PassedOver]);
    assert_eq!(clash(InBuild::No), [Fate::PassedOver, Fate::Read]);
}

/// A project can reference a framework pack as a package too.
#[test]
fn one_file_listed_twice_is_one_dll() {
    let twice = |origin| ("/p/Shared.dll", origin, manifest("Shared", 1, V1));
    assert_eq!(
        fates(&[
            twice(package("p", AgainstFramework::Unclear)),
            twice(ReferenceOrigin::Framework)
        ]),
        [Fate::Read, Fate::PassedOver]
    );
}

/// The compiler takes a folder for the framework's if the core library is in
/// it. Where two DLLs could be the core library, they can disagree.
#[test]
fn two_core_libraries_in_two_folders_can_leave_a_clash_undecided() {
    let list = |second_core| {
        compiler_reads(&[
            (Path::new("/one/Shared.dll"), "Shared"),
            (Path::new("/two/Shared.dll"), "Shared"),
            (Path::new("/two/System.Runtime.dll"), "System.Runtime"),
            (Path::new(second_core), "netstandard"),
        ])
    };
    use Fate::{PassedOver, Read, Undecided};
    assert_eq!(list("/two/netstandard.dll"), [PassedOver, Read, Read, Read]);
    assert_eq!(
        list("/one/netstandard.dll"),
        [Undecided, Undecided, Read, Read]
    );
}

#[test]
fn a_file_version_is_read_only_if_it_is_plain() {
    let is = |a, b, c, d| FileVersion::Is([a, b, c, d]);
    for (text, version) in [
        ("1.2.3.4", is(1, 2, 3, 4)),
        ("1.2", is(1, 2, 0, 0)),
        ("4.6.26419.02", is(4, 6, 26419, 2)),
        ("65535.0.0.0", is(65535, 0, 0, 0)),
        ("65536.0.0.0", FileVersion::Unclear),
        ("1.2.3.4.5", FileVersion::Unclear),
        ("1.2.3-beta", FileVersion::Unclear),
        ("1..2", FileVersion::Unclear),
        ("+1", FileVersion::Unclear),
        ("", FileVersion::Unclear),
    ] {
        assert_eq!(FileVersion::parse(text), version, "{text:?}");
    }
}

fn devshell_path(variable: &str) -> PathBuf {
    PathBuf::from(
        std::env::var_os(variable)
            .unwrap_or_else(|| panic!("{variable} unset; run under `nix develop`")),
    )
}

/// `system_assemblies.txt` is the list in F#'s own source.
#[test]
fn the_system_assemblies_are_fsharps() {
    let source = devshell_path("BORZOI_CORPUS").join("src/Compiler/Driver/FxResolver.fs");
    let source = host_fs::read_to_string(source).unwrap();
    let list = source
        .split_once("static let systemAssemblies")
        .and_then(|(_, rest)| rest.split_once("static member GetSystemAssemblies"))
        .expect("the list in FxResolver.fs")
        .0;
    let mut theirs: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter_map(|line| match line {
            "getFSharpCoreLibraryName" => Some("FSharp.Core"),
            line => line.strip_prefix('"')?.strip_suffix('"'),
        })
        .collect();
    theirs.sort_unstable();
    theirs.dedup();
    assert_eq!(system_assemblies(), theirs);
}

/// `against_package` takes the SDK's list of what `NETStandard.Library`
/// replaces to stop at version 4.4.0.
#[test]
fn the_sdk_replaces_no_package_after_4_4_0_with_netstandard_library() {
    let sdks = devshell_path("DOTNET_ROOT").join("sdk");
    let mut lists = 0;
    for sdk in host_fs::read_dir(sdks).unwrap() {
        let targets = sdk.unwrap().path().join(
            "Sdks/Microsoft.NET.Sdk/targets/Microsoft.NET.DefaultPackageConflictOverrides.targets",
        );
        let Ok(targets) = host_fs::read_to_string(targets) else {
            continue;
        };
        let list = targets
            .split_once("Include=\"NETStandard.Library\"")
            .expect("NETStandard.Library's list")
            .1;
        let limit = borzoi_nuget::NuGetVersion::parse("4.4.0").unwrap();
        let mut entries = 0;
        for line in list.lines() {
            let Some((id, version)) = line.trim().trim_end_matches(';').split_once('|') else {
                continue;
            };
            let version = borzoi_nuget::NuGetVersion::parse(version).unwrap();
            assert!(version <= limit, "{id} up to {version:?}");
            entries += 1;
        }
        assert!(entries > 50, "only {entries} entries");
        lists += 1;
    }
    assert!(lists > 0, "no SDK has the list");
}
