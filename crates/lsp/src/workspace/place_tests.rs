//! Which version a read lies in, by its path as it is spelt, held to a reference
//! written from the rule over names ([`rule`]).
//!
//! The dimensions, crossed: where the package folders lie relative to the dotnet
//! root and to each other, and what a path under one was resolved to
//! ([`configurations`]); where the path leads below each of them
//! ([`BELOW_A_FOLDER`], [`BELOW_A_ROOT`]); and how it is spelt: every hostile
//! spelling ([`borzoi_oracle_harness::hostile::spelling`]) written at each
//! directory of it, and the folder in another case. No file is read.
//!
//! And what follows of an evaluation: one that read a package half extracted is
//! not served once it is whole, over a table of where the package's files are,
//! which links lead there, and which of them changed ([`outlives`]).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use borzoi_msbuild::observed::{Observation, Read};
use borzoi_oracle_harness::hostile::spelling::{self, PLAIN};
use borzoi_oracle_harness::hostile::{Dimension, coverage};

use super::{ImmutableRoots, Layout};

const ROOT: &str = "/r/dotnet";

/// A version, and where it canonicalises to.
const CANONICALISED: &str = "/r/dotnet/sdk/1.0.100-rc";
const REAL_SDK: &str = "/real/sdk/1.0.100-rc";

/// Whose contents a version's are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Whose {
    /// An installer's, trusted as they are.
    Install,
    /// A package's, trusted once its marker says it is there.
    Package,
}

/// The version a path lies in, by its names.
type Version = (Vec<Vec<u8>>, Whose);

#[derive(Clone, Debug)]
struct Configuration {
    dotnet: Vec<&'static str>,
    folders: Vec<String>,
    /// Paths that were resolved, each with what it is with every link followed.
    resolved: Vec<(String, String)>,
}

fn configurations() -> Vec<Configuration> {
    let versions = [
        format!("{ROOT}/sdk/1.0.100-rc"),
        format!("{ROOT}/packs/P.Ref/1.0.0-rc"),
        format!("{ROOT}/sdk-manifests/m/x/1.0.0-rc"),
        REAL_SDK.to_string(),
    ];
    let mut folders: Vec<Vec<String>> = vec![
        vec![],
        vec!["/r/nuget".into()],
        vec!["/r".into()],
        vec![ROOT.into()],
        vec![format!("{ROOT}/other")],
        vec![format!("{ROOT}/packs")],
        vec![format!("{ROOT}/packs/P.Ref")],
        vec![format!("{ROOT}/sdk")],
        // One in a version of the other's, in each order, and one in neither's.
        vec!["/r/nuget".into(), "/r/nuget/pkg/2.0.0-rc/inner".into()],
        vec!["/r/nuget/pkg/2.0.0-rc/inner".into(), "/r/nuget".into()],
        vec!["/r/nuget".into(), "/r/other".into()],
        // Three, each in the last.
        vec![
            "/r/nuget/pkg/2.0.0-rc/inner".into(),
            "/r/nuget/pkg/2.0.0-rc/inner/pkg/2.0.0-rc/x".into(),
            "/r/nuget".into(),
        ],
        // One that is not absolute, alone and beside one that is.
        vec!["nuget".into()],
        vec!["/r/nuget".into(), "nuget".into()],
    ];
    for version in versions {
        folders.push(vec![version.clone()]);
        folders.push(vec![format!("{version}/packages")]);
        folders.push(vec![format!("{version}/a/b/packages")]);
    }
    let mut configurations: Vec<Configuration> = folders
        .into_iter()
        .map(|folders| Configuration {
            dotnet: vec![ROOT],
            folders,
            resolved: vec![],
        })
        .collect();
    for dotnet in [
        vec!["/r/nuget/pkg/2.0.0-rc/dotnet"],
        vec!["dotnet"],
        vec![ROOT, "dotnet"],
    ] {
        configurations.push(Configuration {
            dotnet,
            folders: vec!["/r/nuget".into()],
            resolved: vec![],
        });
    }
    // What a file under a package folder is with its links followed: in a version of
    // each layout, by its canonical spelling, in a package folder, and elsewhere.
    let file = "pkg/2.0.0-rc/build/x.props";
    for to in [
        format!("{ROOT}/sdk/1.0.100-rc/packages/{file}"),
        format!("{ROOT}/packs/P.Ref/1.0.0-rc/packages/{file}"),
        format!("{ROOT}/sdk-manifests/m/x/1.0.0-rc/{file}"),
        format!("{REAL_SDK}/packages/{file}"),
        format!("/r/other/{file}"),
        format!("/elsewhere/{file}"),
    ] {
        for from in ["/r/nuget", "/r/NuGet", "/elsewhere/nuget"] {
            configurations.push(Configuration {
                dotnet: vec![ROOT],
                folders: vec!["/r/nuget".into(), "/r/other".into()],
                resolved: vec![(format!("{from}/{file}"), to.clone())],
            });
        }
    }
    configurations
}

const BELOW_A_FOLDER: [&str; 6] = [
    "x.dll",
    "pkg/x.dll",
    "pkg/2.0.0-rc",
    "pkg/2.0.0-rc/x.dll",
    "pkg/2.0.0-rc/lib/net10.0/x.dll",
    "pkg/latest/lib/x.dll",
];

const BELOW_A_ROOT: [&str; 9] = [
    "sdk/x.dll",
    "sdk/1.0.100-rc",
    "sdk/1.0.100-rc/x.dll",
    "sdk/1.0.100-rc/packages/x.dll",
    "sdk/latest/x.dll",
    "packs/P.Ref/1.0.0-rc/ref/x.dll",
    "packs/P.Ref/latest/ref/x.dll",
    "sdk-manifests/m/x/1.0.0-rc/x.dll",
    "sdk-manifests/m/x/x.dll",
];

/// What is between the separators of `path`, a `.` and an empty one aside.
fn between(path: &OsStr) -> Vec<Vec<u8>> {
    path.as_bytes()
        .split(|byte| *byte == b'/')
        .filter(|name| !name.is_empty() && *name != b".")
        .map(<[u8]>::to_vec)
        .collect()
}

/// The names of `path`, or `None` where it is not absolute or has a `..`.
fn names(path: &OsStr) -> Option<Vec<Vec<u8>>> {
    let names = between(path);
    let absolute = path.as_bytes().first() == Some(&b'/');
    (absolute && !names.iter().any(|name| name == b"..")).then_some(names)
}

/// The rule. Nothing lies in a version where a root or a folder is not absolute,
/// or where its path is not, or has a `..`. Which package folder a path is under is
/// said by its names, in any case where the platform folds it, and the innermost
/// decides, whatever order they are given in: the path lies in that folder's
/// `<id>/<version>`, exactly as spelt, or in none, and in none under a dotnet root
/// strictly inside the folder. A path that one under a package folder was resolved
/// to, and that is under none, lies in none. Any other lies in a version of a dotnet
/// root's layout, or in one by the spelling its canonicalisation gave it, or in
/// none. A path lies in no version that it only names.
fn rule(configuration: &Configuration, path: &OsStr) -> Option<Version> {
    let given = |path: &str| names(OsStr::new(path));
    let folders: Vec<_> = configuration
        .folders
        .iter()
        .map(|folder| given(folder))
        .collect::<Option<_>>()?;
    let roots: Vec<_> = configuration
        .dotnet
        .iter()
        .map(|root| given(root))
        .collect::<Option<_>>()?;
    let path = names(path)?;
    let digit = |name: &[u8]| name.first().is_some_and(u8::is_ascii_digit);
    let version = |depth: usize, whose| {
        (path.len() > depth && digit(&path[depth - 1])).then(|| (path[..depth].to_vec(), whose))
    };
    let folded = |names: &[Vec<u8>]| -> Vec<Vec<u8>> {
        let fold = |name: &Vec<u8>| match cfg!(target_os = "macos") {
            true => name.to_ascii_lowercase(),
            false => name.clone(),
        };
        names.iter().map(fold).collect()
    };
    let under = |path: &[Vec<u8>], above: &[Vec<u8>]| folded(path).starts_with(&folded(above));
    let innermost = |path: &[Vec<u8>]| {
        let around = folders.iter().filter(|folder| under(path, folder));
        around.max_by_key(|folder| folder.len()).cloned()
    };
    if let Some(folder) = innermost(&path) {
        let in_a_root = roots
            .iter()
            .any(|root| root.len() > folder.len() && under(root, &folder) && under(&path, root));
        return (!in_a_root && path.starts_with(&folder))
            .then(|| version(folder.len() + 2, Whose::Package))
            .flatten();
    }
    let of_a_package = configuration.resolved.iter().any(|(from, to)| {
        innermost(&given(from).unwrap()).is_some() && folded(&given(to).unwrap()) == folded(&path)
    });
    if of_a_package {
        return None;
    }
    for root in &roots {
        let Some(below) = path.strip_prefix(root.as_slice()) else {
            continue;
        };
        let depth = match below.first().map(Vec::as_slice) {
            Some(b"sdk") => 2,
            Some(b"packs") => 3,
            Some(b"sdk-manifests") => 4,
            _ => continue,
        };
        if let Some(found) = version(root.len() + depth, Whose::Install) {
            return Some(found);
        }
    }
    let real = given(REAL_SDK).unwrap();
    let sdk = given(CANONICALISED).unwrap();
    let canonicalised = configuration.dotnet.contains(&ROOT) && innermost(&sdk).is_none();
    (canonicalised && path.len() > real.len() && path.starts_with(&real))
        .then_some((real, Whose::Install))
}

/// The version `path` is taken to lie in.
fn placed(configuration: &Configuration, path: &Path) -> Option<Version> {
    let evaluation = ImmutableRoots {
        dotnet: configuration.dotnet.iter().map(PathBuf::from).collect(),
        nuget: Vec::new(),
    };
    let folders: Vec<PathBuf> = configuration.folders.iter().map(PathBuf::from).collect();
    let roots = evaluation.with(None, &folders);
    let canonical = |from: &str, to: &str| Read {
        path: PathBuf::from(from),
        observation: Observation::Canonical(Ok(PathBuf::from(to))),
    };
    let reads: Vec<Read> = std::iter::once(canonical(CANONICALISED, REAL_SDK))
        .chain(
            configuration
                .resolved
                .iter()
                .map(|(from, to)| canonical(from, to)),
        )
        .collect();
    let versions = roots.versions(&reads);
    let (version, layout) = versions.placing(path)?;
    let whose = match layout {
        Some(Layout::Package) => Whose::Package,
        _ => Whose::Install,
    };
    Some((between(version.as_os_str()), whose))
}

/// How the version a path is taken to lie in differs from the rule's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Difference {
    taken: Option<Whose>,
    rule: Option<Whose>,
    /// Whether both are versions and one version.
    same: bool,
}

#[test]
fn a_read_lies_in_the_version_its_path_names_as_spelt() {
    let census = coverage::open(file!(), "read_paths", &[]);
    let spellings: Vec<(Option<Dimension>, _)> = std::iter::once((None, PLAIN))
        .chain(
            spelling::alphabet()
                .entries()
                .iter()
                .map(|entry| (Some(entry.dimension), entry.value)),
        )
        .collect();
    let mut differences: BTreeMap<Difference, BTreeMap<String, String>> = BTreeMap::new();
    let (mut paths, mut installs, mut packages) = (0, 0, 0);
    for configuration in configurations() {
        let mut plain: Vec<String> = vec!["/elsewhere/pkg/2.0.0-rc/x.dll".into()];
        for folder in &configuration.folders {
            plain.extend(BELOW_A_FOLDER.map(|below| format!("{folder}/{below}")));
            let other_case = folder.replace("nuget", "NuGet").replace("packs", "PACKS");
            let other_case = other_case.replace("packages", "Packages");
            plain.extend(BELOW_A_FOLDER.map(|below| format!("{other_case}/{below}")));
        }
        for root in configuration.dotnet.iter().copied().chain([ROOT]) {
            plain.extend(BELOW_A_ROOT.map(|below| format!("{root}/{below}")));
        }
        plain.extend(BELOW_A_FOLDER.map(|below| format!("{REAL_SDK}/{below}")));
        for (from, to) in &configuration.resolved {
            let beside = |path: &str| path.replace("x.props", "y.props");
            let above = |path: &str| path.replace("/x.props", "");
            let below = |path: &str| format!("{path}/z");
            for path in [from, to] {
                plain.extend([path.clone(), beside(path), above(path), below(path)]);
            }
        }
        plain.sort();
        plain.dedup();
        for path in &plain {
            let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
            for at in 0..parts.len() - 1 {
                let base = match path.starts_with('/') {
                    true => PathBuf::from(format!("/{}", parts[..at].join("/"))),
                    false => parts[..at].iter().collect(),
                };
                let rest = parts[at + 1..].join("/");
                for (dimension, spelling) in &spellings {
                    let spelt = if *dimension == Some(Dimension::Relative) {
                        spelling.relative(parts[at], &rest)
                    } else {
                        spelling.absolute(&base, parts[at], &rest)
                    };
                    let expected = rule(&configuration, &spelt);
                    let taken = placed(&configuration, Path::new(&spelt));
                    paths += 1;
                    let whose =
                        |version: &Option<Version>| version.as_ref().map(|(_, whose)| *whose);
                    match whose(&expected) {
                        Some(Whose::Install) => installs += 1,
                        Some(Whose::Package) => packages += 1,
                        None => {}
                    }
                    let outcome = match whose(&taken) {
                        Some(Whose::Install) => "in an install",
                        Some(Whose::Package) => "in a package",
                        None => "in none",
                    };
                    census.reached(&dimension.iter().copied().collect(), outcome);
                    if taken != expected {
                        let spelt = String::from_utf8_lossy(spelt.as_bytes());
                        let shown: String = spelt.chars().take(160).collect();
                        let show = |version: &Option<Version>| match version {
                            None => "none".to_string(),
                            Some((names, _)) => {
                                format!("/{}", String::from_utf8_lossy(&names.join(&b'/')))
                            }
                        };
                        differences
                            .entry(Difference {
                                taken: whose(&taken),
                                rule: whose(&expected),
                                same: taken.as_ref().map(|v| &v.0)
                                    == expected.as_ref().map(|v| &v.0),
                            })
                            .or_default()
                            .entry(format!(
                                "roots {:?}, folders {:?}, resolved {:?}{}",
                                configuration.dotnet,
                                configuration.folders,
                                configuration.resolved,
                                if spelt.split('/').any(|part| part == "..") {
                                    ", with .."
                                } else {
                                    ""
                                },
                            ))
                            .or_insert_with(|| {
                                format!("{shown}: taken {}, rule {}", show(&taken), show(&expected))
                            });
                    }
                }
            }
        }
    }
    let report: Vec<String> = differences
        .iter()
        .map(|(difference, at)| {
            let at: Vec<String> = at
                .iter()
                .map(|(at, path)| format!("  {at}: {path}"))
                .collect();
            format!("{difference:?}\n{}", at.join("\n"))
        })
        .collect();
    assert!(differences.is_empty(), "{}", report.join("\n"));
    assert!(
        installs > 1000 && packages > 1000,
        "of {paths} paths, {installs} in an install's version and {packages} in a package's"
    );
    census.finish(
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi --lib workspace::place_tests",
    );
}

/// Where a package's own files are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Home {
    /// Beside the dotnet root.
    Beside,
    InSdk,
    InPack,
}

/// Where a link stands on the way to a package's files, as the project spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Linked {
    Nowhere,
    /// The package folder is one.
    Folder,
    /// Each version's directory is one.
    Version,
}

/// Which of the package's files its finishing changes: the `.props` the project
/// imports, or one that it goes on to name by the directory it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Changed {
    Itself,
    /// A file it imports.
    Imported,
    /// A file it asks for.
    Asked,
    /// The files it lists.
    Listed,
    /// Another package's file, which it imports.
    OfAnother,
}

/// An evaluation that read a package half extracted is not served once it is
/// whole, wherever the package's files are and whatever links lead there: what is
/// served is what a workspace that has evaluated nothing gives.
#[test]
fn an_evaluation_does_not_outlive_a_half_extracted_package() {
    let mut wrong = Vec::new();
    for home in [Home::Beside, Home::InSdk, Home::InPack] {
        for linked in [Linked::Nowhere, Linked::Folder, Linked::Version] {
            for changed in [
                Changed::Itself,
                Changed::Imported,
                Changed::Asked,
                Changed::Listed,
                Changed::OfAnother,
            ] {
                if let Some(reads) = outlives(home, linked, changed) {
                    wrong.push(format!(
                        "{home:?}, linked: {linked:?}, {changed:?}:\n{reads}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Whether the evaluation is served still, and if so what it read of the packages.
fn outlives(home: Home, linked: Linked, changed: Changed) -> Option<String> {
    use crate::vfs::Nanos;
    let write = |path: &Path, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let tmp = tempfile::TempDir::new().unwrap();
    let root = crate::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let (project, mut env) = super::tests::validation::world(&root, false);
    let real = root.join(match home {
        Home::Beside => "nuget",
        Home::InSdk => "dotnet/sdk/10.0.100/packages",
        Home::InPack => "dotnet/packs/Some.Pack/1.0.0/packages",
    });
    let defines = |what: &str| {
        format!(
            "<Project><PropertyGroup><DefineConstants>$(DefineConstants);{what}\
             </DefineConstants></PropertyGroup></Project>"
        )
    };
    let here = "$(MSBuildThisFileDirectory)";
    let another = "$(MSBuildThisFileDirectory)../../../other/1.0.0/build/x.props";
    let build = real.join("pkg/1.0.0/build");
    let props = match changed {
        Changed::Itself => defines("HALF"),
        Changed::Imported => format!(r#"<Project><Import Project="{here}more.props" /></Project>"#),
        Changed::OfAnother => format!(r#"<Project><Import Project="{another}" /></Project>"#),
        Changed::Asked => defines("ASKED").replace(
            "<DefineConstants>",
            &format!("<DefineConstants Condition=\"Exists('{here}flag')\">"),
        ),
        Changed::Listed => {
            format!(r#"<Project><ItemGroup><Compile Include="{here}*.fs" /></ItemGroup></Project>"#)
        }
    };
    write(&build.join("pkg.props"), &props);
    write(&build.join("more.props"), &defines("HALF"));
    write(&build.join("one.fs"), "module One\n");
    let others = real.join("other/1.0.0/build/x.props");
    write(&others, &defines("HALF"));
    let folder = match linked {
        Linked::Nowhere => real.clone(),
        Linked::Folder | Linked::Version => root.join("spelt"),
    };
    match linked {
        Linked::Nowhere => {}
        Linked::Folder => std::os::unix::fs::symlink(&real, &folder).unwrap(),
        Linked::Version => {
            for id in ["pkg", "other"] {
                std::fs::create_dir_all(folder.join(id)).unwrap();
                let version = Path::new(id).join("1.0.0");
                std::os::unix::fs::symlink(real.join(&version), folder.join(&version)).unwrap();
            }
        }
    }
    write(
        &project,
        &format!(
            r#"<Project Sdk="Microsoft.NET.Sdk"><Import Project="{}/pkg/1.0.0/build/pkg.props" /></Project>"#,
            folder.display()
        ),
    );
    // What NuGet needs to say which folder is the project's.
    write(
        &root.join("home/.nuget/NuGet/NuGet.Config"),
        "<configuration />",
    );
    env.home_dir = Some(root.join("home"));
    env.nuget_packages_dir = Some(folder.clone());

    let evaluated = |ws: &mut super::Workspace, at: i128| {
        ws.begin_generation(Nanos(i128::MAX / 2 + at));
        let symbols: BTreeSet<String> = ws
            .symbols_for_project(&project)
            .iter()
            .map(|symbol| symbol.to_string())
            .collect();
        let items = format!("{:?}", ws.project(&project).unwrap().items);
        ws.end_generation();
        (symbols, items)
    };
    let mut ws = super::Workspace::with_env(env.clone());
    let first = evaluated(&mut ws, 0);
    let cached = ws.projects.values().next().unwrap();
    assert_eq!(
        cached.immutable.nuget,
        [folder],
        "precondition: its folder is known"
    );
    let reads = cached.reads.reads().reads().reads();
    let versions = cached.immutable.versions(reads);
    let below = |path: &Path| path.strip_prefix(&root).unwrap_or(path).to_path_buf();
    let shown: Vec<String> = reads
        .iter()
        .filter(|read| {
            let path = below(&read.path);
            ["packages/", "spelt/", "nuget/"]
                .iter()
                .any(|part| path.to_str().unwrap().contains(part))
        })
        .map(|read| {
            let kind = format!("{:?}", read.observation);
            let version = versions
                .containing(&read.path)
                .map(|version| below(&version));
            format!(
                "  {} {} in {version:?}",
                &kind[..kind.find('(').unwrap()],
                below(&read.path).display()
            )
        })
        .collect();

    match changed {
        Changed::Itself => write(&build.join("pkg.props"), &defines("WHOLE")),
        Changed::Imported => write(&build.join("more.props"), &defines("WHOLE")),
        Changed::Asked => write(&build.join("flag"), ""),
        Changed::Listed => write(&build.join("two.fs"), "module Two\n"),
        Changed::OfAnother => write(&others, &defines("WHOLE")),
    }
    for id in ["pkg", "other"] {
        write(&real.join(id).join("1.0.0/.nupkg.metadata"), "{}");
    }
    let served = evaluated(&mut ws, 1);
    let fresh = evaluated(&mut super::Workspace::with_env(env), 1);
    assert_ne!(
        first, fresh,
        "precondition: finishing it changes the evaluation"
    );
    (served != fresh).then(|| shown.join("\n"))
}
