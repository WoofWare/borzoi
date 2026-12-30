//! The `#if` symbols the LSP serves for a project whose packages may have changed
//! since its last restore. What is served is of the project as last restored
//! (`borzoi::restore_record`), so it is held to a real build of the project as it was
//! then, whatever the project says of packages now.
//!
//! A [`State`] is what a project (`App`) and one it references (`Lib`) say of
//! packages. Each is built once, which gives the symbols a build of it has and a tree
//! restored for it. Then every tree is rewritten as every state, and the LSP asked:
//! so each pair of a last restore and a present project is graded, at the cost of
//! one build a state. The packages change the symbols in the two ways one can: from
//! the evaluation (`Sets`) and from a target (`Adds`).
//!
//! [`Damage`] is what may befall a restore as a whole. Each file it needs is deleted
//! by itself too, and there the LSP is held to NuGet: it answers just where the restore
//! of a build finds nothing to do.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use borzoi::project_deferral::{DefinesUnknown, ProjectEvaluation};
use borzoi_corpus_diff::workspace_with;
use borzoi_oracle_harness::msbuild_oracle::{
    BuildEnvironment, BuildInputs, FscArgsRequest, fsc_args,
};
use borzoi_oracle_harness::nupkg::write_package;
use borzoi_verdict::Verdict;

use super::{hostfxr_helper, write};

/// Builds run side by side.
const BUILDS_AT_ONCE: usize = 4;

/// What a project says of a package: its id, its version, and metadata.
type Package = (&'static str, &'static str, &'static str);

const INERT: Package = ("Inert", "1.0.0", "");
const SETS: Package = ("Sets", "1.0.0", "");
const SETS_2: Package = ("Sets", "2.0.0", "");
const ADDS: Package = ("Adds", "1.0.0", "");

/// How a project says the version of its packages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Versions {
    OnTheReference,
    /// By `Directory.Packages.props`.
    Central,
    /// By that, which references them too, for every project.
    Global,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State {
    framework: &'static str,
    versions: Versions,
    app: &'static [Package],
    /// The metadata of `App`'s reference to `Lib`, where it has one.
    reference: Option<&'static str>,
    lib: &'static [Package],
}

const ALONE: State = State {
    framework: "net10.0",
    versions: Versions::OnTheReference,
    app: &[],
    reference: None,
    lib: &[],
};

const REFERS: State = State {
    reference: Some(""),
    ..ALONE
};

fn states() -> Vec<State> {
    let mut states = vec![ALONE];
    let packages: [&'static [Package]; 5] = [&[INERT], &[SETS], &[SETS_2], &[ADDS], &[INERT, SETS]];
    states.extend(packages.map(|app| State { app, ..ALONE }));
    states.extend([
        State {
            app: &[("Sets", "1.0.0", "ExcludeAssets=\"build\"")],
            ..ALONE
        },
        // A build has the assets of these as it has those of `SETS`.
        State {
            app: &[("Sets", "1.0.0", "PrivateAssets=\"all\"")],
            ..ALONE
        },
        State {
            framework: "netstandard2.1",
            ..ALONE
        },
        State {
            framework: "netstandard2.1",
            app: &[SETS],
            ..ALONE
        },
    ]);
    let central: [&'static [Package]; 3] = [&[INERT], &[SETS], &[SETS_2]];
    states.extend(central.map(|app| State {
        versions: Versions::Central,
        app,
        ..ALONE
    }));
    states.push(State {
        versions: Versions::Global,
        app: &[SETS],
        ..ALONE
    });
    let below: [&'static [Package]; 5] = [
        &[],
        &[SETS],
        &[SETS_2],
        &[ADDS],
        &[("Sets", "1.0.0", "PrivateAssets=\"all\"")],
    ];
    states.extend(below.map(|lib| State { lib, ..REFERS }));
    states.extend(
        [
            "ReferenceOutputAssembly=\"false\"",
            "ExcludeAssets=\"build;buildTransitive\"",
            "PrivateAssets=\"all\"",
        ]
        .map(|metadata| State {
            reference: Some(metadata),
            lib: &[SETS],
            ..ALONE
        }),
    );
    states
}

/// The packages, each file of which every way to import a package's finds.
fn feed() -> &'static Path {
    static FEED: OnceLock<tempfile::TempDir> = OnceLock::new();
    FEED.get_or_init(|| {
        let feed = tempfile::tempdir().expect("a directory for the feed");
        let package = |id: &str, version: &str, extension: &str, body: &str| {
            let files = ["build", "buildTransitive"].map(|folder| {
                (
                    format!("{folder}/{id}.{extension}"),
                    format!("<Project>{body}</Project>"),
                )
            });
            write_package(feed.path(), id, version, &files);
        };
        let define = |symbol: &str| {
            format!(
                "<PropertyGroup><DefineConstants>$(DefineConstants);{symbol}</DefineConstants>\
                 </PropertyGroup>"
            )
        };
        package("Inert", "1.0.0", "props", "");
        package("Sets", "1.0.0", "props", &define("SETS_1"));
        package("Sets", "2.0.0", "props", &define("SETS_2"));
        let target = format!(
            "<Target Name=\"AddIt\" BeforeTargets=\"CoreCompile\">{}</Target>",
            define("ADDED")
        );
        package("Adds", "1.0.0", "targets", &target);
        feed
    })
    .path()
}

fn project(framework: &str, versions: Versions, packages: &[Package], reference: &str) -> String {
    let packages: String = packages
        .iter()
        .filter(|_| versions != Versions::Global)
        .map(|(id, version, metadata)| {
            let version = match versions {
                Versions::OnTheReference => format!("Version=\"{version}\""),
                Versions::Central | Versions::Global => String::new(),
            };
            format!("<PackageReference Include=\"{id}\" {version} {metadata} />")
        })
        .collect();
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
         <TargetFramework>{framework}</TargetFramework></PropertyGroup>\
         <ItemGroup><Compile Include=\"A.fs\" />{packages}{reference}</ItemGroup></Project>\n"
    )
}

/// Write `state` over whatever the tree at `root` was.
fn write_state(root: &Path, state: &State) {
    let State {
        framework,
        versions,
        app,
        reference,
        lib,
    } = state;
    let reference = reference.map_or_else(String::new, |metadata| {
        format!("<ProjectReference Include=\"../Lib/Lib.fsproj\" {metadata} />")
    });
    let app_text = project(framework, *versions, app, &reference);
    write(&root.join("App/App.fsproj"), &app_text);
    let lib_text = project(framework, Versions::OnTheReference, lib, "");
    write(&root.join("Lib/Lib.fsproj"), &lib_text);
    for name in ["App", "Lib"] {
        write(
            &root.join(name).join("A.fs"),
            &format!("module {name}\nlet x = 1\n"),
        );
    }
    write(&root.join("Directory.Build.props"), "<Project />\n");
    write(&root.join("Directory.Build.targets"), "<Project />\n");
    let packages_props = root.join("App/Directory.Packages.props");
    let element = match versions {
        Versions::OnTheReference => {
            let _ = std::fs::remove_file(packages_props);
            return;
        }
        Versions::Central => "PackageVersion",
        Versions::Global => "GlobalPackageReference",
    };
    let items: String = app
        .iter()
        .map(|(id, version, _)| format!("<{element} Include=\"{id}\" Version=\"{version}\" />"))
        .collect();
    write(
        &packages_props,
        &format!(
            "<Project><PropertyGroup><ManagePackageVersionsCentrally>true\
             </ManagePackageVersionsCentrally></PropertyGroup>\
             <ItemGroup>{items}</ItemGroup></Project>\n"
        ),
    );
}

/// A tree of a state, built.
struct Built {
    state: State,
    tmp: tempfile::TempDir,
    symbols: BTreeSet<String>,
}

impl Built {
    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.tmp.path()).expect("its real path")
    }
}

fn build(state: State, environment: &BuildEnvironment) -> Built {
    let tmp = tempfile::tempdir().expect("a directory for the state");
    let root = std::fs::canonicalize(tmp.path()).expect("its real path");
    write_state(&root, &state);
    let symbols = compile(&root, &state, environment);
    Built {
        state,
        symbols,
        tmp,
    }
}

/// The symbols that a build of the project at `root`, which is of `state`, compiles
/// it with.
fn compile(root: &Path, state: &State, environment: &BuildEnvironment) -> BTreeSet<String> {
    // What an earlier build compiled is up to date, and this one would not compile it.
    let _ = std::fs::remove_dir_all(root.join("App/obj/Debug"));
    let build = fsc_args(&FscArgsRequest {
        project: &root.join("App/App.fsproj"),
        environment,
        inputs: &inputs(root),
    })
    .unwrap_or_else(|decline| panic!("{state:?}: {decline:?}"));
    assert!(build.succeeded, "{state:?}: {build:?}");
    let of_app = build.invocations.iter().filter_map(|invocation| {
        let arguments = invocation.arguments().expect("fsc's arguments read");
        let output = arguments.output.as_ref()?;
        let is_app = Path::new(output)
            .file_name()
            .is_some_and(|name| name == "App.dll");
        is_app.then(|| arguments.defines.into_iter().collect::<BTreeSet<_>>())
    });
    let symbols: Vec<_> = of_app.collect();
    let [symbols] = &symbols[..] else {
        panic!("{state:?}: one compile of the project: {symbols:?}");
    };
    symbols.clone()
}

fn inputs(root: &Path) -> BuildInputs {
    BuildInputs::new()
        .package_source(feed())
        .packages_folder(&root.join("packages"))
}

/// What the LSP says of the symbols of a project.
pub(super) enum Answer {
    /// That these are all of them.
    All(BTreeSet<String>),
    /// That these are among them, and why it does not say that they are all.
    Some(BTreeSet<String>, String),
}

pub(super) fn ask(project: &Path) -> Result<Answer, String> {
    let mut workspace = workspace_with(HashMap::new(), hostfxr_helper());
    let ProjectEvaluation::Evaluated { defines, .. } = workspace.project_evaluation(project) else {
        return Err("the project does not evaluate".to_string());
    };
    Ok(match defines {
        Verdict::Certain(served) => Answer::All(served.iter().cloned().collect()),
        Verdict::Unknown(why) => {
            let retained = match &why {
                DefinesUnknown::Incomplete { retained, .. } => retained.iter().cloned().collect(),
                _ => BTreeSet::new(),
            };
            Answer::Some(retained, format!("{why:?}"))
        }
    })
}

/// Hold `answer` to a build that has `symbols`: `None` where it says what they all are,
/// and otherwise why it does not. An error where it is wrong, `TRACE` aside.
pub(super) fn judge(answer: Answer, symbols: &BTreeSet<String>) -> Result<Option<String>, String> {
    match answer {
        Answer::All(served) => {
            let mut symbols = symbols.clone();
            // The served list leaves `TRACE` undecided (#1250).
            if !served.contains("TRACE") {
                symbols.remove("TRACE");
            }
            if served == symbols {
                Ok(None)
            } else {
                Err(format!("served {served:?}, built {symbols:?}"))
            }
        }
        Answer::Some(retained, why) => match retained.difference(symbols).next() {
            Some(extra) => Err(format!("`{extra}` is served, and built {symbols:?}")),
            None => Ok(Some(why)),
        },
    }
}

/// [`judge`] what the LSP says of `project`.
fn served(project: &Path, symbols: &BTreeSet<String>) -> Result<Option<String>, String> {
    judge(ask(project)?, symbols)
}

/// Whether the walk knows everything about the build of a state, once restored. The
/// targets of a package that `Lib` references are `App`'s too.
fn is_known(state: &State) -> bool {
    let adds = |packages: &[Package]| packages.contains(&ADDS);
    !adds(state.app) && !adds(state.lib)
}

/// Run `each` on every one of `of`, some side by side.
fn side_by_side<T: Sync, R: Send>(of: &[T], each: impl Fn(&T) -> R + Sync) -> Vec<R> {
    std::thread::scope(|scope| {
        let each = &each;
        let workers: Vec<_> = (0..BUILDS_AT_ONCE)
            .map(|worker| {
                let mine = of.iter().enumerate().skip(worker).step_by(BUILDS_AT_ONCE);
                scope.spawn(move || mine.map(|(at, one)| (at, each(one))).collect::<Vec<_>>())
            })
            .collect();
        let mut all: Vec<_> = workers
            .into_iter()
            .flat_map(|worker| {
                let done = worker.join();
                done.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect();
        all.sort_by_key(|(at, _)| *at);
        all.into_iter().map(|(_, result)| result).collect()
    })
}

fn built_states() -> Vec<Built> {
    let environment = BuildEnvironment::inherited(std::env::vars());
    side_by_side(&states(), |state| build(*state, &environment))
}

#[test]
fn a_project_is_served_the_symbols_of_a_build_as_it_was_last_restored() {
    let built = built_states();
    let failures = side_by_side(&built, |before| {
        let project = before.root().join("App/App.fsproj");
        let mut failures = Vec::new();
        for now in &built {
            write_state(&before.root(), &now.state);
            // Its own framework is the project's to say, and no restore of another
            // is for it.
            let same = before.state.framework == now.state.framework;
            let should_know = same && is_known(&before.state);
            let answer = ask(&project);
            let none = matches!(&answer, Ok(Answer::Some(retained, _)) if retained.is_empty());
            let failure = match answer.and_then(|answer| judge(answer, &before.symbols)) {
                Ok(None) if should_know => continue,
                Ok(Some(why)) if !same && !none => format!("some are served: {why}"),
                Ok(None) => "committed".to_string(),
                Ok(Some(_)) if !should_know => continue,
                Ok(Some(why)) => format!("declined: {why}"),
                Err(wrong) => wrong,
            };
            failures.push(format!(
                "restored for {:?}, now {:?}: {failure}",
                before.state, now.state
            ));
        }
        failures
    });
    let failures: Vec<String> = failures.into_iter().flatten().collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // The symbols differ from state to state, so an answer for another is seen.
    let distinct: BTreeSet<_> = built.iter().map(|built| &built.symbols).collect();
    assert!(distinct.len() >= 5, "{distinct:?}");
}

/// What may befall the files of a restore.
#[derive(Clone, Copy, Debug)]
enum Damage {
    /// There was none.
    NeverRestored,
    /// Move the whole tree elsewhere, as a copy of a checkout is.
    Move,
    /// Restore the project again, asking for a package that there is not.
    FailedRestore,
    /// Take out of what it recorded the hash of what it was of.
    NoHash,
}

#[test]
fn a_restore_that_is_not_whole_or_not_the_projects_is_declined() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let sets = State {
        app: &[SETS],
        ..ALONE
    };
    let cases = [
        (ALONE, Damage::NeverRestored),
        (sets, Damage::NeverRestored),
        (sets, Damage::Move),
        (sets, Damage::FailedRestore),
        (sets, Damage::NoHash),
    ];
    let failures = side_by_side(&cases, |(state, damage)| {
        let built = build(*state, &environment);
        let mut root = built.root();
        let elsewhere = tempfile::tempdir().expect("a directory");
        let to = std::fs::canonicalize(elsewhere.path()).expect("its real path");
        match damage {
            Damage::NeverRestored => {
                write_state(&to, state);
                root = to;
            }
            Damage::NoHash => {
                let cache = root.join("App/obj/project.nuget.cache");
                let text = std::fs::read_to_string(&cache).expect("the cache");
                assert!(text.contains("\"dgSpecHash\""), "{text}");
                write(&cache, &text.replace("\"dgSpecHash\"", "\"other\""));
            }
            Damage::Move => {
                std::fs::rename(&root, to.join("moved")).expect("the tree moves");
                root = to.join("moved");
            }
            Damage::FailedRestore => {
                let none = State {
                    app: &[("NoSuchPackage", "1.0.0", "")],
                    ..ALONE
                };
                write_state(&root, &none);
                let build = fsc_args(&FscArgsRequest {
                    project: &root.join("App/App.fsproj"),
                    environment: &environment,
                    inputs: &inputs(&root),
                });
                let failed = !build.is_ok_and(|build| build.succeeded);
                assert!(failed, "there is no such package");
            }
        }
        match served(&root.join("App/App.fsproj"), &built.symbols) {
            Ok(Some(why)) if why.starts_with("NotRestored") => None,
            other => Some(format!("{state:?}, {damage:?}: {other:?}")),
        }
    });
    let failures: Vec<String> = failures.into_iter().flatten().collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A restore says which of its folders it found a package in, and a build reads the
/// package's files there: a copy in another is not one that it reads.
#[test]
fn a_package_is_looked_for_in_the_folder_the_restore_found_it_in() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let state = State {
        app: &[SETS],
        ..ALONE
    };
    let built = build(state, &environment);
    let root = built.root();
    let [installed, fallback] = ["packages", "fallback"].map(|folder| root.join(folder));
    std::fs::create_dir(&fallback).expect("the fallback folder");
    std::fs::rename(installed.join("sets"), fallback.join("sets")).expect("the package moves");
    let props = "<Project><PropertyGroup><RestoreFallbackFolders>$(MSBuildThisFileDirectory)fallback\
                 </RestoreFallbackFolders></PropertyGroup></Project>\n";
    write(&root.join("Directory.Build.props"), props);
    assert_eq!(compile(&root, &state, &environment), built.symbols);
    assert!(!installed.join("sets").exists(), "it is used where it is");

    let project = root.join("App/App.fsproj");
    assert_eq!(served(&project, &built.symbols), Ok(None));
    std::fs::rename(fallback.join("sets"), installed.join("sets")).expect("the package moves");
    let moved = served(&project, &built.symbols).expect("it is not answered for wrongly");
    let moved = moved.expect("it is declined");
    assert!(moved.starts_with("NotRestored(PackageFile"), "{moved}");
}

/// The files a restore writes in a project's `obj` directory, `{}` being the project's
/// file name.
const WRITTEN: [&str; 5] = [
    "project.assets.json",
    "project.nuget.cache",
    "{}.nuget.g.props",
    "{}.nuget.g.targets",
    "{}.nuget.dgspec.json",
];

/// A project whose symbols say which packages are there: its own, by a generated
/// property and by the folder, and one that only `Lib` references.
fn write_probing(root: &Path) {
    let state = State {
        app: &[SETS],
        lib: &[("Inert", "1.0.0", "PrivateAssets=\"all\"")],
        ..REFERS
    };
    write_state(root, &state);
    let probe = |symbol: &str, folder: &str| {
        format!(
            "<PropertyGroup Condition=\"Exists('{folder}')\"><DefineConstants>\
             $(DefineConstants);{symbol}</DefineConstants></PropertyGroup>"
        )
    };
    let probes = [
        probe("HAS_CORE", "$(PkgFSharp_Core)"),
        probe("HAS_SETS", "$(NuGetPackageRoot)/sets/1.0.0"),
        probe("HAS_INERT", "$(NuGetPackageRoot)/inert/1.0.0"),
    ];
    let path = root.join("App/App.fsproj");
    let text = std::fs::read_to_string(&path).expect("the project");
    let core = "<ItemGroup><PackageReference Update=\"FSharp.Core\" GeneratePathProperty=\"true\" \
                /></ItemGroup>";
    let text = text.replace(
        "</Project>",
        &format!("{core}{}</Project>", probes.concat()),
    );
    write(&path, &text);
    let locked = "<Project><PropertyGroup><RestorePackagesWithLockFile>true\
                  </RestorePackagesWithLockFile></PropertyGroup></Project>\n";
    write(&root.join("Directory.Build.props"), locked);
}

/// Every file that the restore of the project at `root` wrote or installed, but for
/// those deep in a package, and the folder of each package; relative to `root`.
fn restored(root: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for name in ["App", "Lib"] {
        let project = format!("{name}.fsproj");
        all.extend(WRITTEN.map(|file| {
            Path::new(name)
                .join("obj")
                .join(file.replace("{}", &project))
        }));
        all.push(Path::new(name).join("packages.lock.json"));
    }
    let entries = |directory: &Path| {
        let entries = std::fs::read_dir(root.join(directory)).expect("a directory");
        let mut names: Vec<_> = entries
            .map(|entry| directory.join(entry.expect("an entry").file_name()))
            .collect();
        names.sort();
        names
    };
    for package in entries(Path::new("packages")) {
        for version in entries(&package) {
            let files = entries(&version);
            all.extend(files.into_iter().filter(|file| root.join(file).is_file()));
            all.push(version);
        }
    }
    all.push("packages/sets/1.0.0/buildTransitive/Sets.props".into());
    for file in &all {
        assert!(root.join(file).exists(), "{} is there", file.display());
    }
    all
}

/// When the restore of each project last ran, and what it recorded.
fn records(root: &Path) -> Vec<Option<(std::time::SystemTime, String)>> {
    ["App", "Lib"]
        .map(|name| {
            let cache = root.join(name).join("obj/project.nuget.cache");
            let written = std::fs::metadata(&cache).ok()?.modified().expect("a time");
            Some((written, std::fs::read_to_string(&cache).expect("the cache")))
        })
        .into()
}

/// Whatever one file of a restore is gone, the LSP answers just where the restore of a
/// build has nothing to do, and then with the symbols of that build.
#[test]
fn a_restore_is_whole_where_a_build_s_has_nothing_to_do() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let state = REFERS;
    let restore = || {
        let tmp = tempfile::tempdir().expect("a directory");
        let root = std::fs::canonicalize(tmp.path()).expect("its real path");
        write_probing(&root);
        let symbols = compile(&root, &state, &environment);
        (tmp, root, symbols)
    };
    let (_whole, root, symbols) = restore();
    for symbol in ["SETS_1", "HAS_CORE", "HAS_SETS", "HAS_INERT"] {
        assert!(symbols.contains(symbol), "{symbol}: {symbols:?}");
    }
    assert_eq!(served(&root.join("App/App.fsproj"), &symbols), Ok(None));
    let before = records(&root);
    assert_eq!(compile(&root, &state, &environment), symbols);
    assert_eq!(records(&root), before, "a second restore has nothing to do");

    let failures = side_by_side(&restored(&root), |gone| {
        let (_tmp, root, _) = restore();
        let path = root.join(gone);
        let deleted = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        deleted.unwrap_or_else(|why| panic!("{}: {why}", path.display()));
        let answer = ask(&root.join("App/App.fsproj"));
        let before = records(&root);
        let symbols = compile(&root, &state, &environment);
        let nothing_to_do = records(&root) == before;
        // NuGet does not miss the file that says what the restore was of, without which
        // the LSP cannot tell.
        let unsaid = gone
            .to_string_lossy()
            .ends_with("App.fsproj.nuget.dgspec.json");
        let why = match answer.and_then(|answer| judge(answer, &symbols)) {
            Ok(None) if nothing_to_do && !unsaid => return None,
            Ok(Some(why)) if !nothing_to_do || unsaid => {
                if why.starts_with("NotRestored") {
                    return None;
                }
                why
            }
            other => format!("{other:?}, and a restore had nothing to do: {nothing_to_do}"),
        };
        Some(format!("{}: {why}", gone.display()))
    });
    let failures: Vec<String> = failures.into_iter().flatten().collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A project reached by a link is another to MSBuild, with other files above it: a
/// restore of the one is none of the other.
#[test]
fn a_restore_of_a_project_is_none_of_one_that_a_link_makes_of_it() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let tmp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(tmp.path()).expect("its real path");
    let [plain, linked] = ["plain", "linked"].map(|name| root.join(name));
    write_state(&plain, &ALONE);
    std::fs::create_dir(&linked).expect("a directory");
    std::os::unix::fs::symlink("../plain/App", linked.join("App")).expect("the link");
    let sets = "<Project><ItemGroup><PackageReference Include=\"Sets\" Version=\"1.0.0\" />\
                </ItemGroup></Project>\n";
    write(&linked.join("Directory.Build.props"), sets);

    let of = |root: &Path| root.join("App/App.fsproj");
    let without = compile(&plain, &ALONE, &environment);
    assert!(!without.contains("SETS_1"), "{without:?}");
    assert_eq!(served(&of(&plain), &without), Ok(None));
    let of_link = ask(&of(&linked));
    let with = compile(&linked, &ALONE, &environment);
    assert!(with.contains("SETS_1"), "{with:?}");
    let declined = of_link.and_then(|answer| judge(answer, &with));
    assert!(
        matches!(&declined, Ok(Some(why)) if why.starts_with("NotRestored(Elsewhere")),
        "{declined:?}"
    );
    assert_eq!(served(&of(&linked), &with), Ok(None));
    let of_plain = judge(ask(&of(&plain)).expect("an evaluation"), &without);
    assert!(matches!(of_plain, Ok(Some(_))), "{of_plain:?}");
}

/// NuGet takes a `..` out of the path of a lock file before it looks for the file,
/// whatever the directory before it is, or if it is there at all.
#[test]
fn a_lock_file_is_looked_for_where_nuget_looks() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let tmp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(tmp.path()).expect("its real path");
    write_state(&root, &ALONE);
    let props = "<Project><PropertyGroup><RestorePackagesWithLockFile>true\
                 </RestorePackagesWithLockFile><NuGetLockFilePath>between/../Test.lock.json\
                 </NuGetLockFilePath></PropertyGroup></Project>\n";
    write(&root.join("Directory.Build.props"), props);
    let symbols = compile(&root, &ALONE, &environment);
    let project = root.join("App/App.fsproj");
    let lock = root.join("App/Test.lock.json");
    assert!(lock.is_file(), "NuGet wrote it beside the project");
    assert_eq!(served(&project, &symbols), Ok(None), "no `between`");

    // By way of the link, the path is that of another file, which is there.
    write(&root.join("elsewhere/Test.lock.json"), "{}");
    std::fs::create_dir(root.join("elsewhere/in")).expect("a directory");
    std::os::unix::fs::symlink("../elsewhere/in", root.join("App/between")).expect("the link");
    assert_eq!(served(&project, &symbols), Ok(None), "with both there");
    std::fs::remove_file(&lock).expect("it is deleted");
    let gone = served(&project, &symbols);
    let before = records(&root);
    assert_eq!(compile(&root, &ALONE, &environment), symbols);
    assert_ne!(records(&root), before, "NuGet misses the lock file");
    assert!(
        matches!(&gone, Ok(Some(why)) if why.starts_with("NotRestored(Missing")),
        "{gone:?}"
    );

    // A link to nothing is a file to it.
    std::fs::remove_file(&lock).expect("it was written again");
    std::os::unix::fs::symlink("nothing", &lock).expect("the link");
    let before = records(&root);
    assert_eq!(served(&project, &symbols), Ok(None), "a link to nothing");
    assert_eq!(compile(&root, &ALONE, &environment), symbols);
    assert_eq!(records(&root), before, "NuGet does not miss it");
}

/// Where the file system folds case, a project spelt in another is the same one, to NuGet
/// and to the LSP, whichever spelling it meets first.
#[cfg(target_os = "macos")]
#[test]
fn a_project_is_the_one_restored_whatever_the_case_of_its_name() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let built = build(ALONE, &environment);
    for name in ["App/App.fsproj", "App/app.fsproj", "app/APP.fsproj"] {
        let project = built.root().join(name);
        assert!(project.is_file(), "a file system that folds case");
        assert_eq!(served(&project, &built.symbols), Ok(None), "{name}");
    }
}
