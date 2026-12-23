//! End-to-end for fsproj stage 3.3b: an F# project that `<ProjectReference>`s a
//! sibling C# project gains that project's types in its runtime `AssemblyEnv`.
//!
//! Unlike `csharp_sidecar_bundled_e2e` (which drives the sidecar directly), this
//! exercises the *real runtime path*: `SemanticState::assembly_env_for_project`
//! reads the restored `project.assets.json`, discovers the `.csproj` reference,
//! spawns the sidecar via `SidecarManager` (C# project references opted into,
//! as a host that trusts the workspace would), and folds the emitted metadata
//! DLL into the env. We then assert the C# type is resolvable through the env.
//!
//! Requires the .NET 10 SDK on PATH — the Nix devShell provides it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::SemanticState;
use borzoi::server::State;
use borzoi::uri::UriExt as _;
use borzoi_sema::AssemblyEnv;
use borzoi_spawn::BoundedCommand;
use lsp_types::{FileChangeType, FileEvent, Uri};

#[test]
fn assembly_env_includes_csharp_project_reference_types() {
    let dotnet = find_dotnet();
    let (fsproj, csharp_dir) = make_fixture();

    // Restore the F# entry: this walks the `<ProjectReference>` graph and lands
    // `obj/project.assets.json` for *both* the F# project (recording the C# ref
    // + its TFM) and the C# project (needed for the closure-TFM map).
    let mut cmd = Command::new(&dotnet);
    cmd.arg("restore").arg(&fsproj);
    // A cold restore fetches packages, which is legitimately minutes: the bound
    // is there to stop a *stalled* restore (blocked on a NuGet lock held by a
    // concurrent run in a sibling worktree, say) from hanging the suite forever,
    // not to police a slow one.
    BoundedCommand::new(cmd)
        .timeout(Duration::from_secs(1800))
        .run_ok("`dotnet restore` of the fixture");
    let _ = csharp_dir; // restored transitively via the fsproj graph.

    // A workspace wired to the real SDK so `dotnet_root_for_project` resolves the
    // framework packs (and the sidecar's `dotnet`). Mirrors the hover e2e setup.
    let dotnet_root = std::env::var_os("DOTNET_ROOT").map(PathBuf::from);
    let mut workspace = match &dotnet_root {
        Some(root) => crate::common::workspace(SdkDiscoveryEnv {
            dotnet_root: Some(root.clone()),
            ..SdkDiscoveryEnv::from_process_env()
        }),
        None => crate::common::workspace(SdkDiscoveryEnv::from_process_env()),
    };
    let resolved_root = workspace.dotnet_root_for_project(&fsproj);
    assert!(
        resolved_root.is_some(),
        "test needs a resolvable dotnet_root (DOTNET_ROOT or `dotnet` on PATH) — run inside `nix develop`"
    );

    let target_framework = workspace.served_tfm_for_project(&fsproj);
    let mut sema = SemanticState::new();
    // C# project references are read only when the host opts in.
    sema.set_csharp_project_references_enabled(true);
    let env = sema.assembly_env_for_project(
        &fsproj,
        resolved_root.as_deref(),
        &target_framework,
        &workspace,
    );

    assert!(
        env.has_namespace(&["BundledE2E".to_string()]),
        "expected the C# reference's `BundledE2E` namespace (via the sidecar) in \
         the assembly env; env len = {}",
        env.len()
    );
}

/// C# references keep their event-driven invalidation
/// (`docs/incremental-lsp-plan.md`, Stage 6b) for what the sidecar reads
/// beyond the files it reports compiling (`UNRECORDED_CSHARP`). A `.cs` edit and its watch event
/// re-read the edited project's metadata into the env of the F# project
/// that references it, and leave the env of an F#-only project, which
/// depends on nothing the sidecar read, the same allocation.
#[test]
fn a_cs_edit_and_its_event_rebuild_only_the_env_with_a_csharp_edge() {
    let dotnet = find_dotnet();
    let (fsproj, csharp_dir) = make_fixture();
    let other = fsproj
        .parent()
        .and_then(Path::parent)
        .expect("the fixture root")
        .join("other/Other.fsproj");
    std::fs::create_dir_all(other.parent().unwrap()).expect("mkdir other");
    std::fs::write(
        &other,
        concat!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
            "  <PropertyGroup>\n",
            "    <TargetFramework>net10.0</TargetFramework>\n",
            "  </PropertyGroup>\n",
            "  <ItemGroup>\n",
            "    <Compile Include=\"Other.fs\" />\n",
            "  </ItemGroup>\n",
            "</Project>\n",
        ),
    )
    .expect("write Other.fsproj");
    std::fs::write(
        other.with_file_name("Other.fs"),
        "module Other\n\nlet x = 1\n",
    )
    .expect("write Other.fs");
    for project in [&fsproj, &other] {
        let mut cmd = Command::new(&dotnet);
        cmd.arg("restore").arg(project);
        BoundedCommand::new(cmd)
            .timeout(Duration::from_secs(1800))
            .run_ok(format_args!("`dotnet restore` of {}", project.display()));
    }

    let mut state = crate::common::state();
    if let Some(root) = std::env::var_os("DOTNET_ROOT").map(PathBuf::from) {
        state.workspace = crate::common::workspace(SdkDiscoveryEnv {
            dotnet_root: Some(root),
            ..SdkDiscoveryEnv::from_process_env()
        });
    }
    state.semantic.set_csharp_project_references_enabled(true);
    let env_of = |state: &mut State, project: &Path| -> Arc<AssemblyEnv> {
        let root = state.workspace.dotnet_root_for_project(project);
        assert!(root.is_some(), "run inside `nix develop`");
        let tfm = state.workspace.served_tfm_for_project(project);
        state
            .semantic
            .assembly_env_for_project(project, root.as_deref(), &tfm, &state.workspace)
    };
    let app = env_of(&mut state, &fsproj);
    let fsharp_only = env_of(&mut state, &other);
    assert!(
        app.has_namespace(&["BundledE2E".to_string()]),
        "precondition: the C# reference's namespace is in App's env"
    );
    assert!(
        !app.has_namespace(&["BundledE2E".to_string(), "Edited".to_string()]),
        "precondition: the edited namespace is not there yet"
    );

    let source = csharp_dir.join("Lib.cs");
    let edited = format!(
        "{}\nnamespace BundledE2E.Edited\n{{\n    public sealed class Added {{ }}\n}}\n",
        crate::common::host_fs::read_to_string(&source)
            .expect("read Lib.cs")
            .replacen("namespace BundledE2E;", "namespace BundledE2E\n{", 1)
            + "}\n"
    );
    std::fs::write(&source, edited).expect("rewrite Lib.cs");
    state.apply_watched_changes(
        state.workspace.watch_event(),
        &[FileEvent {
            uri: Uri::from_file_path(&source).expect("an absolute path"),
            typ: FileChangeType::CHANGED,
        }],
    );

    let fsharp_only_after = env_of(&mut state, &other);
    let app_after = env_of(&mut state, &fsproj);
    assert!(
        Arc::ptr_eq(&fsharp_only, &fsharp_only_after),
        "a `.cs` edit rebuilt the env of a project with no C# edge"
    );
    assert!(
        app_after.has_namespace(&["BundledE2E".to_string(), "Edited".to_string()]),
        "the edited C# source's new namespace is not in the referencing env"
    );
}

/// An edit behind App's C# reference, for [`csharp_edits_a_consumer_sees`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CsEdit {
    /// `Lib.cs` gains the `BundledE2E.Edited` namespace.
    LibSource,
    /// `Lib.csproj` defines `EDITED`, under which `Lib.cs` declares it.
    LibProject,
    /// The C# library `Lib` references (`Lib2`) gains it in its `.cs`.
    ReferencedLibSource,
    /// A new `.cs` file beside `Lib.cs`, which the SDK's glob compiles,
    /// declares it.
    NewSource,
    /// A new `Directory.Build.props` beside `Lib.csproj`, where only the C#
    /// projects' evaluations find it, defines `EDITED`. One above both
    /// projects would move App's evaluation too, which drops every env a C#
    /// reference feeds.
    NewDirectoryBuildProps,
    /// The control: `App.fsproj` drops its reference to `Lib`. App's
    /// evaluation, which the server confirms in each generation, moves, and
    /// a moved evaluation drops every env a C# reference feeds, so the env
    /// loses `BundledE2E`.
    ReferenceRemoved,
}

/// Each edit, whether a watch event announces it, and whether, asked in
/// the next generation, the consumer's env is the one a fresh server builds
/// over the same disk. An edit to a file the sidecar reports compiling is
/// seen with no event, and so is the control, whose file the server reads.
/// What the sidecar reads that it does not report (a new file its glob
/// finds, an import beside the project) is seen only through an event.
const CS_EDITS: &[(CsEdit, bool, bool)] = &[
    (CsEdit::LibSource, false, true),
    (CsEdit::LibSource, true, true),
    (CsEdit::LibProject, false, true),
    (CsEdit::LibProject, true, true),
    (CsEdit::ReferencedLibSource, false, true),
    (CsEdit::ReferencedLibSource, true, true),
    (CsEdit::NewSource, false, false),
    (CsEdit::NewSource, true, true),
    (CsEdit::NewDirectoryBuildProps, false, false),
    (CsEdit::NewDirectoryBuildProps, true, true),
    (CsEdit::ReferenceRemoved, false, true),
];

/// The marker each edit's state is read by: the edited namespace, or for the
/// control the referenced library's own.
fn marker(edit: CsEdit) -> Vec<String> {
    match edit {
        CsEdit::ReferenceRemoved => vec!["BundledE2E".to_string()],
        _ => vec!["BundledE2E".to_string(), "Edited".to_string()],
    }
}

/// A server state over the real SDK, with C# references on.
fn csharp_state() -> State {
    let mut state = crate::common::state();
    if let Some(root) = std::env::var_os("DOTNET_ROOT").map(PathBuf::from) {
        state.workspace = crate::common::workspace(SdkDiscoveryEnv {
            dotnet_root: Some(root),
            ..SdkDiscoveryEnv::from_process_env()
        });
    }
    state.semantic.set_csharp_project_references_enabled(true);
    state
}

/// `project`'s env, asked in a generation of its own.
fn env_in_generation(state: &mut State, project: &Path) -> Arc<AssemblyEnv> {
    state.begin_generation();
    let root = state.workspace.dotnet_root_for_project(project);
    assert!(root.is_some(), "run inside `nix develop`");
    let tfm = state.workspace.served_tfm_for_project(project);
    let env =
        state
            .semantic
            .assembly_env_for_project(project, root.as_deref(), &tfm, &state.workspace);
    state.end_generation();
    env
}

/// Whether `project`'s env, asked in a generation of its own, holds the
/// namespace `marker`.
fn env_holds(state: &mut State, project: &Path, marker: &[String]) -> bool {
    env_in_generation(state, project).has_namespace(marker)
}

/// Make `edit` behind `fsproj`'s C# reference. Returns the paths it wrote.
fn make_edit(edit: CsEdit, fsproj: &Path, csharp_dir: &Path) -> Vec<PathBuf> {
    let added = "namespace BundledE2E.Edited\n{\n    public sealed class Added { }\n}\n";
    let write = |path: PathBuf, text: String| {
        std::fs::write(&path, text).expect("write the edit");
        path
    };
    let read = |path: &Path| crate::common::host_fs::read_to_string(path).expect("read");
    match edit {
        CsEdit::LibSource => {
            let source = csharp_dir.join("Lib.cs");
            let text = format!("{}\n{added}", read(&source));
            vec![write(source, text)]
        }
        CsEdit::LibProject => {
            let project = csharp_dir.join("Lib.csproj");
            let text = read(&project).replace(
                "</PropertyGroup>",
                "<DefineConstants>$(DefineConstants);EDITED</DefineConstants>\n  </PropertyGroup>",
            );
            vec![write(project, text)]
        }
        CsEdit::ReferencedLibSource => {
            let source = csharp_dir.parent().unwrap().join("csharp2/Lib2.cs");
            let text = format!("{}\n{added}", read(&source));
            vec![write(source, text)]
        }
        CsEdit::NewSource => vec![write(csharp_dir.join("Added.cs"), added.to_string())],
        CsEdit::NewDirectoryBuildProps => vec![write(
            csharp_dir.join("Directory.Build.props"),
            "<Project>\n  <PropertyGroup>\n    <DefineConstants>$(DefineConstants);EDITED</DefineConstants>\n  </PropertyGroup>\n</Project>\n".to_string(),
        )],
        CsEdit::ReferenceRemoved => {
            let text = read(fsproj).replace(
                "    <ProjectReference Include=\"..\\csharp\\Lib.csproj\" />\n",
                "",
            );
            vec![write(fsproj.to_path_buf(), text)]
        }
    }
}

/// Which edits behind a C# reference the consumer's env sees in the next
/// generation without a watch event, and which only with one: each row of
/// [`CS_EDITS`], on a fixture of its own, asks the long-lived server before
/// and after the edit, each in a generation, and holds its answer to a fresh
/// server's over the same disk. Every row states both answers.
#[test]
fn csharp_edits_a_consumer_sees() {
    let dotnet = find_dotnet();
    let mut failures = Vec::new();
    for &(edit, event, fresh) in CS_EDITS {
        let (fsproj, csharp_dir) = make_fixture_with_referenced_lib();
        let mut cmd = Command::new(&dotnet);
        cmd.arg("restore").arg(&fsproj);
        BoundedCommand::new(cmd)
            .timeout(Duration::from_secs(1800))
            .run_ok("`dotnet restore` of the fixture");
        let marker = marker(edit);
        // The restore just wrote what the evaluations read: within the racy
        // window every stamp is read again, and every evaluation with it,
        // which drops each env a C# reference feeds. An edit comes later.
        std::thread::sleep(
            borzoi_msbuild::observed::STAMP_RACY_WINDOW + Duration::from_millis(200),
        );
        let mut long_lived = csharp_state();
        let first = env_in_generation(&mut long_lived, &fsproj);
        assert!(
            long_lived.semantic.csharp_asks() > 0,
            "the sidecar's asks are counted"
        );
        let before = first.has_namespace(&marker);
        assert_eq!(
            before,
            edit == CsEdit::ReferenceRemoved,
            "{edit:?}: before the edit, App's env holds the reference's namespace and not the edited one"
        );
        // The sidecar's load writes beside the C# project as it answers the
        // first request, which the second confirms and may build the env
        // again for. Asked a third time with nothing changed, the env is the
        // second's.
        let outwait = || {
            std::thread::sleep(
                borzoi_msbuild::observed::STAMP_RACY_WINDOW + Duration::from_millis(200),
            )
        };
        outwait();
        let second = env_in_generation(&mut long_lived, &fsproj);
        assert_eq!(second.has_namespace(&marker), before);
        outwait();
        // Nor is the sidecar asked: what it reported compiling is confirmed
        // by the env's read set, generated files under `obj` among it.
        let asks = long_lived.semantic.csharp_asks();
        assert!(
            Arc::ptr_eq(&second, &env_in_generation(&mut long_lived, &fsproj)),
            "{edit:?}: with nothing changed, the env is served again"
        );
        assert_eq!(
            long_lived.semantic.csharp_asks(),
            asks,
            "{edit:?}: with nothing changed, the sidecar is asked nothing"
        );
        let written = make_edit(edit, &fsproj, &csharp_dir);
        if event {
            long_lived.apply_watched_changes(
                long_lived.workspace.watch_event(),
                &written
                    .iter()
                    .map(|path| FileEvent {
                        uri: Uri::from_file_path(path).expect("an absolute path"),
                        typ: if matches!(edit, CsEdit::NewSource | CsEdit::NewDirectoryBuildProps) {
                            FileChangeType::CREATED
                        } else {
                            FileChangeType::CHANGED
                        },
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let ours = env_holds(&mut long_lived, &fsproj, &marker);
        let theirs = env_holds(&mut csharp_state(), &fsproj, &marker);
        // The edit moves the marker, so the row measures a change.
        assert_ne!(
            before, theirs,
            "{edit:?}: the edit moves what a fresh server sees"
        );
        if (ours == theirs) != fresh {
            failures.push(format!(
                "{edit:?}, event {event}: long-lived {ours}, fresh {theirs}, pinned {}",
                if fresh { "fresh" } else { "stale" }
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Two F# consumers of one C# library, asked in turn with nothing changed
/// once their envs have settled, ask the sidecar nothing: each load of the
/// library for one consumer leaves what the other's env read of it as it
/// was.
#[test]
fn two_consumers_of_one_csharp_library_ask_nothing_in_turn() {
    let dotnet = find_dotnet();
    let (app, csharp_dir) = make_fixture();
    let root = csharp_dir.parent().unwrap();
    let app2 = root.join("fsharp2/App2.fsproj");
    std::fs::create_dir_all(app2.parent().unwrap()).expect("mkdir fsharp2");
    std::fs::write(
        &app2,
        crate::common::host_fs::read_to_string(&app)
            .expect("read App.fsproj")
            .replace("BundledE2E.App", "BundledE2E.App2"),
    )
    .expect("write App2.fsproj");
    std::fs::write(
        app2.with_file_name("App.fs"),
        "module BundledE2E.App2\n\nlet main () = ()\n",
    )
    .expect("write App2's App.fs");
    for project in [&app, &app2] {
        let mut cmd = Command::new(&dotnet);
        cmd.arg("restore").arg(project);
        BoundedCommand::new(cmd)
            .timeout(Duration::from_secs(1800))
            .run_ok(format_args!("`dotnet restore` of {}", project.display()));
    }
    let outwait = || {
        std::thread::sleep(borzoi_msbuild::observed::STAMP_RACY_WINDOW + Duration::from_millis(200))
    };
    outwait();
    let mut state = csharp_state();
    // Settle: each env is built, and confirmed once its reads are past the
    // racy window.
    for _ in 0..2 {
        for project in [&app, &app2] {
            assert!(env_holds(&mut state, project, &["BundledE2E".to_string()]));
        }
        outwait();
    }
    let asks = state.semantic.csharp_asks();
    for _ in 0..3 {
        for project in [&app, &app2] {
            env_in_generation(&mut state, project);
        }
    }
    assert_eq!(
        state.semantic.csharp_asks(),
        asks,
        "with nothing changed, two consumers asked in turn ask the sidecar nothing"
    );
}

/// [`make_fixture`], with `Lib.cs` declaring `BundledE2E.Edited` under
/// `EDITED`, and `Lib` referencing a second C# library, `csharp2/Lib2.csproj`.
fn make_fixture_with_referenced_lib() -> (PathBuf, PathBuf) {
    let (fsproj, csharp) = make_fixture();
    let lib2 = csharp.parent().unwrap().join("csharp2");
    std::fs::create_dir_all(&lib2).expect("mkdir csharp2");
    std::fs::write(
        lib2.join("Lib2.csproj"),
        concat!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
            "  <PropertyGroup>\n",
            "    <TargetFramework>net10.0</TargetFramework>\n",
            "    <AssemblyName>BundledE2E.Lib2</AssemblyName>\n",
            "  </PropertyGroup>\n",
            "</Project>\n",
        ),
    )
    .expect("write Lib2.csproj");
    std::fs::write(
        lib2.join("Lib2.cs"),
        format!(
            "// nonce {}\nnamespace BundledE2E.Two\n{{\n    public sealed class Second {{ }}\n}}\n",
            unique_nonce()
        ),
    )
    .expect("write Lib2.cs");
    let project = csharp.join("Lib.csproj");
    let text = crate::common::host_fs::read_to_string(&project)
        .expect("read Lib.csproj")
        .replace(
            "</Project>",
            "  <ItemGroup>\n    <ProjectReference Include=\"..\\csharp2\\Lib2.csproj\" />\n  </ItemGroup>\n</Project>",
        );
    std::fs::write(&project, text).expect("write Lib.csproj");
    let source = csharp.join("Lib.cs");
    let text = crate::common::host_fs::read_to_string(&source)
        .expect("read Lib.cs")
        .replacen("namespace BundledE2E;", "namespace BundledE2E\n{", 1)
        + "}\n#if EDITED\nnamespace BundledE2E.Edited\n{\n    public sealed class Defined { }\n}\n#endif\n";
    std::fs::write(&source, text).expect("write Lib.cs");
    (fsproj, csharp)
}

/// Materialises an `fsharp/App.fsproj` + `csharp/Lib.csproj` pair under the
/// target tmp dir, with a fresh nonce so the sidecar's content-addressed cache
/// misses. Returns `(fsproj_path, csharp_dir)`.
fn make_fixture() -> (PathBuf, PathBuf) {
    let nonce = unique_nonce();
    let root =
        PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("csharp-ref-env-e2e-{nonce}"));
    let csharp = root.join("csharp");
    let fsharp = root.join("fsharp");
    std::fs::create_dir_all(&csharp).expect("mkdir csharp");
    std::fs::create_dir_all(&fsharp).expect("mkdir fsharp");

    std::fs::write(
        csharp.join("Lib.csproj"),
        concat!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
            "  <PropertyGroup>\n",
            "    <TargetFramework>net10.0</TargetFramework>\n",
            "    <RootNamespace>BundledE2E</RootNamespace>\n",
            "    <AssemblyName>BundledE2E.Lib</AssemblyName>\n",
            "    <Nullable>enable</Nullable>\n",
            "  </PropertyGroup>\n",
            "</Project>\n",
        ),
    )
    .expect("write Lib.csproj");
    std::fs::write(
        csharp.join("Lib.cs"),
        format!(
            "// nonce {nonce}\nnamespace BundledE2E;\n\npublic sealed class Greeter\n{{\n    public string Hello() => \"hi\";\n}}\n",
        ),
    )
    .expect("write Lib.cs");

    std::fs::write(
        fsharp.join("App.fsproj"),
        concat!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
            "  <PropertyGroup>\n",
            "    <TargetFramework>net10.0</TargetFramework>\n",
            "    <RootNamespace>BundledE2E.App</RootNamespace>\n",
            "  </PropertyGroup>\n",
            "  <ItemGroup>\n",
            "    <Compile Include=\"App.fs\" />\n",
            "    <ProjectReference Include=\"..\\csharp\\Lib.csproj\" />\n",
            "  </ItemGroup>\n",
            "</Project>\n",
        ),
    )
    .expect("write App.fsproj");
    std::fs::write(
        fsharp.join("App.fs"),
        "module BundledE2E.App\n\nlet main () = ()\n",
    )
    .expect("write App.fs");

    (fsharp.join("App.fsproj"), csharp)
}

fn find_dotnet() -> PathBuf {
    let mut cmd = Command::new("dotnet");
    cmd.arg("--version");
    BoundedCommand::new(cmd)
        .run_ok("`dotnet --version` (the .NET SDK is required — run inside `nix develop`)");
    PathBuf::from("dotnet")
}

fn unique_nonce() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock running")
        .as_nanos()
}
