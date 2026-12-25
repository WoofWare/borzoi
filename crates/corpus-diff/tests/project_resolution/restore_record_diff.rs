//! The `#if` symbols the LSP serves for a project whose last restore was of what it
//! was before (`borzoi::restore_record`), held to a real build, which restores first.
//!
//! A [`State`] is what a project (`App`) and one it references (`Lib`) say of
//! packages. Each is built once, which gives the symbols a build of it has and a tree
//! restored for it. Then every tree is rewritten as every state, and the LSP asked:
//! so each pair of a last restore and a present project is graded, at the cost of
//! one build a state. The packages change the symbols in the two ways one can: from
//! the evaluation (`Sets`) and from a target (`Adds`).
//!
//! [`damage`] does the same for what may befall the files a restore wrote.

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
    let build = fsc_args(&FscArgsRequest {
        project: &root.join("App/App.fsproj"),
        environment,
        inputs: &inputs(&root),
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
    Built {
        state,
        symbols: symbols.clone(),
        tmp,
    }
}

fn inputs(root: &Path) -> BuildInputs {
    BuildInputs::new()
        .package_source(feed())
        .packages_folder(&root.join("packages"))
}

/// Whether the LSP commits to the symbols of the project at `root`, which must be
/// `symbols` then, `TRACE` aside, or, where it does not, why.
fn served(root: &Path, symbols: &BTreeSet<String>) -> Result<Result<(), String>, String> {
    let mut workspace = workspace_with(HashMap::new(), hostfxr_helper());
    let evaluation = workspace.project_evaluation(&root.join("App/App.fsproj"));
    let ProjectEvaluation::Evaluated { defines, .. } = evaluation else {
        return Err("the project does not evaluate".to_string());
    };
    match defines {
        Verdict::Unknown(why) => {
            // A doubt that names no file of the case's own is one of the fixture's.
            let of_restore = matches!(why, DefinesUnknown::NotRestored(_));
            Ok(Err(format!(
                "{}{why:?}",
                if of_restore { "" } else { "evaluation: " }
            )))
        }
        Verdict::Certain(served) => {
            let served: BTreeSet<String> = served.iter().cloned().collect();
            let mut symbols = symbols.clone();
            if !served.contains("TRACE") {
                symbols.remove("TRACE");
            }
            if served == symbols {
                Ok(Ok(()))
            } else {
                Err(format!("served {served:?}, built {symbols:?}"))
            }
        }
    }
}

/// Whether the walk knows everything about the build of a state, once restored.
fn is_known(state: &State) -> bool {
    let adds = |packages: &[Package]| packages.contains(&ADDS);
    !adds(state.app) && !adds(state.lib) && state.versions != Versions::Global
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
fn a_project_changed_since_its_restore_is_served_the_builds_symbols_or_none() {
    let built = built_states();
    let failures = side_by_side(&built, |before| {
        let root = before.root();
        let mut failures = Vec::new();
        for after in &built {
            write_state(&root, &after.state);
            let served = served(&root, &after.symbols);
            let at = format!("restored for {:?}, now {:?}", before.state, after.state);
            match served {
                Err(wrong) => failures.push(format!("{at}: {wrong}")),
                Ok(Err(why)) if before.state == after.state && is_known(&after.state) => {
                    failures.push(format!("{at}: nothing changed, and it declines: {why}"));
                }
                Ok(_) => {}
            }
        }
        failures
    });
    let failures: Vec<String> = failures.into_iter().flatten().collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // The symbols differ from state to state, so an answer from a restore of
    // another is seen.
    let distinct: BTreeSet<_> = built.iter().map(|built| &built.symbols).collect();
    assert!(distinct.len() >= 5, "{distinct:?}");

    // A project never restored: only one that needs no restore is served any.
    for after in &built {
        let tmp = tempfile::tempdir().expect("a directory");
        let root = std::fs::canonicalize(tmp.path()).expect("its real path");
        write_state(&root, &after.state);
        let served = served(&root, &after.symbols).unwrap_or_else(|wrong| {
            panic!("{:?}, never restored: {wrong}", after.state);
        });
        let needs_none = after.state.app.is_empty()
            && matches!(
                after.state.reference,
                None | Some("ReferenceOutputAssembly=\"false\"")
            );
        assert_eq!(served.is_ok(), needs_none, "{:?}: {served:?}", after.state);
    }
}

/// What may befall the files of a restore, by where, and what does.
#[derive(Clone, Copy, Debug)]
enum Damage {
    Delete(&'static str),
    /// Move the whole tree elsewhere, as a copy of a checkout is.
    Move,
    /// Restore `Lib` on its own, once it has other packages.
    RestoreLibAlone,
}

#[test]
fn a_restore_that_is_damaged_or_of_another_project_is_not_relied_on() {
    let environment = BuildEnvironment::inherited(std::env::vars());
    let sets_below = State {
        lib: &[SETS],
        ..REFERS
    };
    let adds = State {
        app: &[ADDS],
        ..ALONE
    };
    let cases = [
        (adds, Damage::Delete("packages/adds")),
        (adds, Damage::Delete("App/obj/App.fsproj.nuget.g.targets")),
        (adds, Damage::Delete("App/obj/App.fsproj.nuget.g.props")),
        (adds, Damage::Delete("App/obj/project.assets.json")),
        (adds, Damage::Delete("App/obj/project.nuget.cache")),
        (adds, Damage::Delete("App/obj")),
        (sets_below, Damage::Delete("Lib/obj")),
        (sets_below, Damage::Move),
        (sets_below, Damage::RestoreLibAlone),
    ];
    let failures = side_by_side(&cases, |(state, damage)| {
        let built = build(*state, &environment);
        let mut root = built.root();
        let mut symbols = built.symbols.clone();
        let elsewhere = tempfile::tempdir().expect("a directory");
        match damage {
            Damage::Delete(path) => {
                let path = root.join(path);
                let file = path.is_file();
                let deleted = if file {
                    std::fs::remove_file(&path)
                } else {
                    std::fs::remove_dir_all(&path)
                };
                deleted.unwrap_or_else(|why| panic!("{}: {why}", path.display()));
            }
            Damage::Move => {
                let to = std::fs::canonicalize(elsewhere.path()).expect("its real path");
                let to = to.join("moved");
                std::fs::rename(&root, &to).expect("the tree moves");
                root = to;
            }
            Damage::RestoreLibAlone => {
                let after = State {
                    lib: &[SETS_2],
                    ..*state
                };
                symbols = build(after, &environment).symbols;
                write_state(&root, &after);
                let restored = fsc_args(&FscArgsRequest {
                    project: &root.join("Lib/Lib.fsproj"),
                    environment: &environment,
                    inputs: &inputs(&root),
                });
                restored.unwrap_or_else(|decline| panic!("{decline:?}"));
            }
        }
        let served = served(&root, &symbols);
        // The LSP never says yes to one of these, whatever the symbols come to.
        (!matches!(served, Ok(Err(_)))).then(|| format!("{state:?}, {damage:?}: {served:?}"))
    });
    let failures: Vec<String> = failures.into_iter().flatten().collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
