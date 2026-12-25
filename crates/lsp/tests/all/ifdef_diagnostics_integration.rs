//! End-to-end test for Stage 8 of `docs/ifdef-plan.md`.
//!
//! Builds a tempdir-backed F# project whose `.fsproj` sets
//! `<DefineConstants>FOO</DefineConstants>`, and a source file with the
//! shape
//!
//! ```fsharp
//! #if FOO
//! let x = 1
//! #else
//! let y = "unterminated
//! #endif
//! ```
//!
//! With `FOO` defined the unterminated string lives on a dead branch and
//! must produce zero diagnostics. Dropping `FOO` from `DefineConstants`
//! flips the active branch and the diagnostic should appear.
//!
//! The test exercises the runtime data path: project lookup → cached
//! evaluation → symbol-set merge → `lex_with_symbols` → diagnostic
//! generation. It deliberately uses an SDK-less `<Project>` (no
//! `Sdk="..."` attribute) so the test runner doesn't need a working
//! `dotnet` SDK on PATH — Stage 8b will wire `SdkResolver` for real
//! user projects.

use borzoi::observed::Unobserved;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use borzoi::diagnostics::diagnostics_for;
use borzoi::project_deferral::{FoldOutcome, FoldRefusal, ProjectEvaluation, deferrals};
use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv};
use borzoi::semantic::ProjectId;
use borzoi::vfs::Nanos;
use borzoi_msbuild::SdkResolveError;
use borzoi_verdict::Verdict;
use tempfile::TempDir;

const SOURCE_WITH_BAD_ELSE: &str = "\
#if FOO
let x = 1
#else
let y = \"unterminated
#endif
";

/// Variant of [`SOURCE_WITH_BAD_ELSE`] keyed on `FROM_LOCAL` so the
/// repo-local-SDK integration tests can't accidentally pass through a
/// stray `FOO` body define.
const SOURCE_WITH_BAD_ELSE_FROM_LOCAL: &str = "\
#if FROM_LOCAL
let x = 1
#else
let y = \"unterminated
#endif
";

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn fsproj(defines: &str) -> String {
    format!(
        "<Project>\n  <PropertyGroup>\n    <DefineConstants>{defines}</DefineConstants>\n  </PropertyGroup>\n</Project>\n"
    )
}

#[test]
fn active_branch_selection_suppresses_dead_branch_diagnostics() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("Sample.fsproj");
    let file = tmp.path().join("Lib.fs");
    write(&proj, &fsproj("FOO"));
    write(&file, SOURCE_WITH_BAD_ELSE);

    let mut ws = crate::common::host_workspace().with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    assert!(
        symbols.contains("FOO"),
        "FOO should be in the symbol set, got {symbols:?}"
    );

    let diags = diagnostics_for(SOURCE_WITH_BAD_ELSE, &symbols);
    assert!(
        diags.is_empty(),
        "expected no diagnostics with FOO defined (dead branch); got {diags:#?}"
    );
}

#[test]
fn dropping_define_exposes_dead_branch_diagnostic() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("Sample.fsproj");
    let file = tmp.path().join("Lib.fs");
    // No DefineConstants → `#if FOO` is inactive → `#else` arm is live.
    write(&proj, &fsproj(""));
    write(&file, SOURCE_WITH_BAD_ELSE);

    let mut ws = crate::common::host_workspace().with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    assert!(
        !symbols.contains("FOO"),
        "FOO should NOT be in the symbol set, got {symbols:?}"
    );

    let diags = diagnostics_for(SOURCE_WITH_BAD_ELSE, &symbols);
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("unterminated string")),
        "expected an unterminated-string diagnostic from the live `#else` branch, got {diags:#?}"
    );
}

/// An ordinary SDK project, which writes no `DefineConstants`, is parsed from
/// the branch a debug build compiles: the SDK derives `DEBUG` from the
/// configuration, and the LSP evaluates under `Configuration=Debug`; and its
/// targets add the framework's symbols. The broken
/// branch is silent when it is the one the compiler skips, and reported when it
/// is the one it reads.
#[test]
fn an_ordinary_sdk_project_is_read_from_the_branch_its_build_compiles() {
    let tmp = TempDir::new().unwrap();
    write(
        &tmp.path().join("Sample.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\n\
         <ItemGroup><Compile Include=\"Lib.fs\" /></ItemGroup>\n</Project>\n",
    );
    let file = tmp.path().join("Lib.fs");
    let sources = [
        ("DEBUG", false),
        ("!DEBUG", true),
        ("RELEASE", true),
        ("!RELEASE", false),
        ("NET10_0", false),
        ("NET8_0", true),
        ("NET8_0_OR_GREATER", false),
        ("!NET8_0_OR_GREATER", true),
        ("NET11_0_OR_GREATER", true),
        ("NETCOREAPP3_1_OR_GREATER", false),
        ("NETSTANDARD || NETFRAMEWORK", true),
    ]
    .map(|(condition, reads_the_broken_branch)| {
        (
            SOURCE_WITH_BAD_ELSE.replace("#if FOO", &format!("#if {condition}")),
            reads_the_broken_branch,
        )
    });
    write(&file, &sources[0].0);

    let mut ws = crate::common::host_workspace().with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    for (source, reads_the_broken_branch) in &sources {
        let diags = diagnostics_for(source, &symbols);
        assert_eq!(
            diags
                .iter()
                .any(|d| d.message.contains("unterminated string")),
            *reads_the_broken_branch,
            "under {symbols:?}:\n{source}\n{diags:#?}"
        );
    }
}

/// Where the SDK's targets add symbols that are not modelled, for a target
/// platform here, the project keeps those its build is known to define: a file
/// that asks about `DEBUG` is folded and one that asks about any symbol not
/// known to be defined is refused, whether the build defines it (`WINDOWS`) or
/// not (`MINE`).
#[test]
fn a_symbol_the_sdk_may_add_is_the_only_kind_undecided() {
    for (condition, folds) in [
        ("DEBUG", true),
        ("!DEBUG", true),
        ("COMPILED && DEBUG", true),
        ("WINDOWS", false),
        ("NET8_0_OR_GREATER", false),
        ("MINE", false),
        ("DEBUG && MINE", false),
        // `DEBUG` settles it, so `MINE` is never asked about.
        ("DEBUG || MINE", true),
    ] {
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().join("Sample.fsproj");
        write(
            &project,
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             <PropertyGroup><TargetFramework>net10.0</TargetFramework>\
             <TargetPlatformIdentifier>Windows</TargetPlatformIdentifier></PropertyGroup>\n\
             <ItemGroup><Compile Include=\"Lib.fs\" /></ItemGroup>\n</Project>\n",
        );
        write(
            &tmp.path().join("Lib.fs"),
            &format!("module Lib\n#if {condition}\nlet x = 1\n#endif\n"),
        );
        let mut workspace = crate::common::host_workspace().with_ownership_ceiling(tmp.path());
        let symbols = workspace.file_symbols(&tmp.path().join("Lib.fs"));
        assert!(symbols.decided.names("DEBUG") && symbols.symbols.contains("DEBUG"));
        assert!(!symbols.decided.names("WINDOWS") && !symbols.symbols.contains("WINDOWS"));
        let folded = borzoi::semantic::SemanticState::new()
            .parses_for_project(&project, &mut workspace, &borzoi::vfs::Vfs::new())
            .is_some();
        assert_eq!(folded, folds, "#if {condition}");
    }
}

/// `dotnet build` adds the switches in a `Directory.Build.rsp` to the build, which
/// the evaluation does not see: no symbol is decided while there is one, and the
/// reason names it. One that appears or goes is seen by the same workspace, though
/// the project is not touched.
#[test]
fn a_response_file_above_the_project_leaves_every_symbol_undecided() {
    let tmp = TempDir::new().unwrap();
    let root = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let project = root.join("src/Sample.fsproj");
    write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         <PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup>\n\
         <ItemGroup><Compile Include=\"Lib.fs\" /></ItemGroup>\n</Project>\n",
    );
    write(
        &root.join("src/Lib.fs"),
        "module Lib\n#if DEBUG\nlet x = 1\n#endif\n",
    );
    let response_file = root.join("Directory.Build.rsp");
    let mut workspace = crate::common::host_workspace().with_ownership_ceiling(&root);
    for (switches, decided) in [
        (None, true),
        (Some("-p:Configuration=Release"), false),
        (Some("-verbosity:quiet"), false),
        (None, true),
    ] {
        match switches {
            Some(switches) => write(&response_file, switches),
            None => {
                let _ = fs::remove_file(&response_file);
            }
        }
        workspace.begin_generation(Nanos::of(SystemTime::now()));
        workspace.validate(&ProjectId::new(&project));
        let evaluation = workspace.project_evaluation(&project);
        let ProjectEvaluation::Evaluated { defines, .. } = evaluation else {
            panic!("{switches:?}: the project evaluates");
        };
        assert_eq!(
            matches!(defines, Verdict::Certain(_)),
            decided,
            "{switches:?}"
        );
        let why = FoldRefusal::UndecidedSymbols {
            file: root.join("src/Lib.fs"),
            names: vec!["DEBUG".to_string()],
        };
        let said: Vec<String> = deferrals(evaluation, FoldOutcome::Refused(&why))
            .iter()
            .map(|deferral| deferral.clause())
            .collect();
        let path = response_file.to_str().expect("a UTF-8 path");
        let is_named = said.iter().any(|clause| clause.contains(path));
        assert_eq!(is_named, !decided, "{switches:?}: {said:?}");
        let folded = borzoi::semantic::SemanticState::new()
            .parses_for_project(&project, &mut workspace, &borzoi::vfs::Vfs::new())
            .is_some();
        assert_eq!(folded, decided, "{switches:?}");
        workspace.end_generation();
    }
}

/// A project of several frameworks is served as the first, whose symbols are the
/// ones known of the build that the SDK starts for it. A document that only the
/// build that starts them reads may have it start another: then no symbol is
/// decided, and the reason names the document. One that changes is seen by the same
/// workspace, though the project is not touched.
#[test]
fn a_build_of_several_frameworks_is_read_only_where_it_is_the_sdk_s() {
    let tmp = TempDir::new().unwrap();
    let root = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
    let project = root.join("Sample.fsproj");
    write(
        &project,
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         <PropertyGroup><TargetFrameworks>net10.0;netstandard2.0</TargetFrameworks></PropertyGroup>\n\
         <ItemGroup><Compile Include=\"Lib.fs\" /></ItemGroup>\n\
         <Import Project=\"Outer.targets\" Condition=\"'$(TargetFramework)' == ''\" />\n</Project>\n",
    );
    write(
        &root.join("Lib.fs"),
        "module Lib\n#if NET8_0_OR_GREATER\nlet x = 1\n#endif\n",
    );
    let outer = root.join("Outer.targets");
    let mut workspace = crate::common::host_workspace().with_ownership_ceiling(&root);
    let early = "GenerateNETCompatibleDefineConstants";
    let again = format!(
        "<Target Name=\"Again\" BeforeTargets=\"DispatchToInnerBuilds\"><MSBuild \
         Projects=\"$(MSBuildProjectFullPath)\" Properties=\"TargetFramework=net10.0\" \
         Targets=\"{early}\" /></Target>"
    );
    for (inside, decided, named) in [
        (String::new(), true, ""),
        (
            format!("<PropertyGroup><InnerTargets>{early};Build</InnerTargets></PropertyGroup>"),
            false,
            "`InnerTargets`",
        ),
        (
            "<PropertyGroup><InnerTargets>Build</InnerTargets></PropertyGroup>".to_string(),
            false,
            "`InnerTargets`",
        ),
        (
            "<Target Name=\"DispatchToInnerBuilds\" />".to_string(),
            false,
            "`DispatchToInnerBuilds`",
        ),
        (again, false, "`Again`"),
        (String::new(), true, ""),
    ] {
        write(&outer, &format!("<Project>{inside}</Project>"));
        workspace.begin_generation(Nanos::of(SystemTime::now()));
        workspace.validate(&ProjectId::new(&project));
        let evaluation = workspace.project_evaluation(&project);
        let ProjectEvaluation::Evaluated { defines, .. } = evaluation else {
            panic!("{inside}: the project evaluates");
        };
        match defines {
            Verdict::Certain(defines) => {
                assert!(decided, "{inside}");
                let symbol = "NET8_0_OR_GREATER";
                assert!(defines.iter().any(|define| define == symbol), "{inside}");
            }
            Verdict::Unknown(_) => assert!(!decided, "{inside}: {defines:?}"),
        }
        let why = FoldRefusal::UndecidedSymbols {
            file: root.join("Lib.fs"),
            names: vec!["NET8_0_OR_GREATER".to_string()],
        };
        let said: Vec<String> = deferrals(evaluation, FoldOutcome::Refused(&why))
            .iter()
            .map(|deferral| deferral.clause())
            .collect();
        if !decided {
            let is_named = said.iter().any(|clause| clause.contains(named));
            assert!(is_named, "{inside}: {said:?}");
        }
        let folded = borzoi::semantic::SemanticState::new()
            .parses_for_project(&project, &mut workspace, &borzoi::vfs::Vfs::new())
            .is_some();
        assert_eq!(folded, decided, "{inside}");
        workspace.end_generation();
    }
}

#[test]
fn sdk_supplied_define_constants_suppress_dead_branch_diagnostics() {
    // Stage 8b.1 end-to-end: an `<Sdk="...">` whose stubbed
    // Sdk.props contributes `FOO` to `DefineConstants` must suppress
    // the unterminated string in the dead `#else` arm, exactly as a
    // body-level `<DefineConstants>FOO</DefineConstants>` does
    // (covered by `active_branch_selection_suppresses_dead_branch_diagnostics`).
    //
    // The SDK is faked in a tempdir; the test injects the stub path
    // via `SdkDiscoveryEnv.dotnet_root` so we don't depend on a real
    // .NET install. Pre-Stage 8b.1 this test fails because
    // `Workspace` would call `parse_fsproj_with_imports` with
    // `sdk_resolver=None`, leaving `FOO` undefined.
    let tmp = TempDir::new().unwrap();
    let dotnet = tmp.path().join("dotnet");
    let sdk_root = dotnet
        .join("sdk")
        .join("8.0.401")
        .join("Sdks")
        .join("Test.Sdk")
        .join("Sdk");
    fs::create_dir_all(&sdk_root).unwrap();
    borzoi_msbuild::test_support::install_host_sdk_of(&sdk_root);
    crate::common::hostfxr::host(&dotnet);
    fs::write(
        sdk_root.join("Sdk.props"),
        "<Project><PropertyGroup><DefineConstants>FOO</DefineConstants></PropertyGroup></Project>",
    )
    .unwrap();
    fs::write(sdk_root.join("Sdk.targets"), "<Project/>").unwrap();

    let project_dir = tmp.path().join("proj");
    let proj = project_dir.join("Sample.fsproj");
    let file = project_dir.join("Lib.fs");
    write(&proj, r#"<Project Sdk="Test.Sdk"></Project>"#);
    write(&file, SOURCE_WITH_BAD_ELSE);

    let env = SdkDiscoveryEnv {
        dotnet_root: Some(dotnet),
        ..SdkDiscoveryEnv::default()
    };
    let mut ws = crate::common::workspace(env).with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    assert!(
        symbols.contains("FOO"),
        "SDK should have contributed FOO, got {symbols:?}"
    );

    let diags = diagnostics_for(SOURCE_WITH_BAD_ELSE, &symbols);
    assert!(
        diags.is_empty(),
        "expected no diagnostics — SDK-supplied FOO should kill the dead-branch error; got {diags:#?}"
    );
}

/// Build the shared fixture for the `sdk.paths` integration tests:
///
/// ```text
/// <tmp>/
///   global.json                    ← sdk.paths value = `paths_json`
///   dotnet/                        ← env DOTNET_ROOT (empty dir)
///   dotnet-local/                  ← repo-local SDK contributing FROM_LOCAL
///     sdk/8.0.401/Sdks/Test.Sdk/Sdk/Sdk.{props,targets}
///   proj/
///     Sample.fsproj                ← <Project Sdk="Test.Sdk"/>
///     Lib.fs                       ← SOURCE_WITH_BAD_ELSE_FROM_LOCAL
/// ```
///
/// `paths_json` is the JSON array literal for `sdk.paths` (e.g.
/// `r#"["./dotnet-local", "$host$"]"#` or `"[]"`). The empty
/// `<tmp>/dotnet` directory is a valid root: `locate_dotnet_sdk`
/// returns `NotFound` from a directory with no `sdk/` subtree, so
/// `$host$` falls through cleanly to the next entry rather than
/// short-circuiting resolution.
fn build_paths_fixture(tmp: &TempDir, paths_json: &str) -> (PathBuf, SdkDiscoveryEnv) {
    let local_sdk_root = tmp
        .path()
        .join("dotnet-local")
        .join("sdk")
        .join("8.0.401")
        .join("Sdks")
        .join("Test.Sdk")
        .join("Sdk");
    fs::create_dir_all(&local_sdk_root).unwrap();
    borzoi_msbuild::test_support::install_host_sdk_of(&local_sdk_root);
    borzoi_msbuild::test_support::give_sdk_a_runtime(local_sdk_root.ancestors().nth(3).unwrap());
    fs::write(
        local_sdk_root.join("Sdk.props"),
        "<Project><PropertyGroup>\
         <DefineConstants>FROM_LOCAL</DefineConstants>\
         </PropertyGroup></Project>",
    )
    .unwrap();
    fs::write(local_sdk_root.join("Sdk.targets"), "<Project/>").unwrap();

    let host = tmp.path().join("dotnet");
    fs::create_dir_all(&host).unwrap();
    crate::common::hostfxr::host(&host);

    write(
        &tmp.path().join("global.json"),
        &format!(r#"{{ "sdk": {{ "paths": {paths_json} }} }}"#),
    );

    let project_dir = tmp.path().join("proj");
    let proj = project_dir.join("Sample.fsproj");
    let file = project_dir.join("Lib.fs");
    write(&proj, r#"<Project Sdk="Test.Sdk"></Project>"#);
    write(&file, SOURCE_WITH_BAD_ELSE_FROM_LOCAL);

    let env = SdkDiscoveryEnv {
        dotnet_root: Some(host),
        ..SdkDiscoveryEnv::default()
    };
    (file, env)
}

#[test]
fn sdk_paths_resolves_repo_local_sdk_for_defines() {
    // Stage 8b.2b end-to-end: a `global.json` `sdk.paths` list naming
    // a repo-local install before `$host$` must drive
    // `Microsoft.NET.Sdk`-style imports through *that* root, so a
    // `<DefineConstants>FROM_LOCAL</DefineConstants>` baked into the
    // repo-local SDK's `Sdk.props` reaches `lex_with_symbols` and
    // suppresses the bad `#else` arm. The host root is another install, whose
    // `dotnet` runs the repo-local SDK on the repo-local runtime (#1664).
    //
    // The companion test `sdk_paths_empty_list_drops_repo_local_define`
    // pins the inverse — flipping `paths` to `[]` removes
    // `FROM_LOCAL` and re-exposes the diagnostic — and
    // `sdk_paths_repo_local_sdk_without_a_runtime_declines` the repo-local
    // install without a runtime.
    let tmp = TempDir::new().unwrap();
    let (file, env) = build_paths_fixture(&tmp, r#"["./dotnet-local", "$host$"]"#);

    let mut ws = crate::common::workspace(env).with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    assert!(
        symbols.contains("FROM_LOCAL"),
        "repo-local SDK should have contributed FROM_LOCAL, got {symbols:?}"
    );

    let diags = diagnostics_for(SOURCE_WITH_BAD_ELSE_FROM_LOCAL, &symbols);
    assert!(
        diags.is_empty(),
        "expected no diagnostics — FROM_LOCAL should kill the `#else` arm; got {diags:#?}"
    );
}

#[test]
fn sdk_paths_repo_local_sdk_without_a_runtime_declines() {
    // The fixture of `sdk_paths_resolves_repo_local_sdk_for_defines`, its
    // repo-local install without the runtime its SDK names: the host would
    // run the SDK on that install's runtime, so no build starts, and
    // FROM_LOCAL is absent. The verdict is asserted itself: a resolver that
    // skipped the relative entry would answer `NotFound` and drop FROM_LOCAL
    // too.
    let tmp = TempDir::new().unwrap();
    let (file, env) = build_paths_fixture(&tmp, r#"["./dotnet-local", "$host$"]"#);
    fs::remove_dir_all(tmp.path().join("dotnet-local/shared")).unwrap();
    let resolved = SdkDiscovery::for_project(
        &file.with_file_name("Sample.fsproj"),
        &crate::common::hostfxr::checked(env.clone()),
        &Unobserved::Harness.msbuild_observer(),
    )
    .expect("discovery")
    .resolve("Test.Sdk", &Unobserved::Harness.msbuild_observer());
    assert!(
        matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("runs on the runtime")
                && reason.contains("dotnet-local")),
        "no build of the repo-local pick starts, so it must decline as such; got {resolved:?}"
    );

    let mut ws = crate::common::workspace(env).with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    assert!(
        !symbols.contains("FROM_LOCAL"),
        "a pick no build of which starts must decline, so FROM_LOCAL must be absent; got \
         {symbols:?}"
    );
}

#[test]
fn sdk_paths_empty_list_drops_repo_local_define() {
    // Same fixture as `sdk_paths_resolves_repo_local_sdk_for_defines`
    // but with `paths: []` — the explicit opt-out from
    // `docs/ifdef-plan.md`'s "Empty-roots semantics". The resolver
    // returns `NotFound` for every lookup, so the SDK's
    // `<DefineConstants>FROM_LOCAL</DefineConstants>` never reaches
    // the project; the body has no defines of its own; the file's
    // `#if FROM_LOCAL` arm goes inactive and the bad `#else` arm
    // surfaces as one unterminated-string diagnostic. Only `paths` differs
    // from there: the list alone must remove FROM_LOCAL.
    let tmp = TempDir::new().unwrap();
    let (file, env) = build_paths_fixture(&tmp, "[]");
    // FROM_LOCAL is absent because no root is listed, not because a pick
    // declined: with the two listed, the same installs commit it.
    let resolved = SdkDiscovery::for_project(
        &file.with_file_name("Sample.fsproj"),
        &crate::common::hostfxr::checked(env.clone()),
        &Unobserved::Harness.msbuild_observer(),
    )
    .expect("discovery")
    .resolve("Test.Sdk", &Unobserved::Harness.msbuild_observer());
    assert!(
        matches!(resolved, Err(SdkResolveError::NotFound)),
        "paths: [] lists no root, so the SDK is not found: {resolved:?}"
    );

    let mut ws = crate::common::workspace(env);
    let symbols = ws.symbols_for(&file);
    assert!(
        !symbols.contains("FROM_LOCAL"),
        "paths: [] must opt out of every SDK root, so FROM_LOCAL must be absent; got {symbols:?}"
    );

    let diags = diagnostics_for(SOURCE_WITH_BAD_ELSE_FROM_LOCAL, &symbols);
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("unterminated string")),
        "expected an unterminated-string diagnostic from the live `#else` branch, got {diags:#?}"
    );
}

#[test]
fn file_outside_any_project_uses_default_symbol_set() {
    // A file with no owning `.fsproj` gets only the implicit defines
    // (`{COMPILED}`) — never `FOO`. The `#if FOO` arm is therefore
    // inactive and the bad `#else` is live.
    let tmp = TempDir::new().unwrap();
    let file = tmp.path().join("Lib.fs");
    write(&file, SOURCE_WITH_BAD_ELSE);

    let mut ws = crate::common::host_workspace().with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    assert!(
        !symbols.contains("FOO"),
        "FOO should NOT be defined outside any project, got {symbols:?}"
    );

    let diags = diagnostics_for(SOURCE_WITH_BAD_ELSE, &symbols);
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("unterminated string")),
        "{diags:#?}"
    );
}

/// The define verdict of each project named, for measuring what the declines
/// cost on real ones: `BORZOI_DEFINES_CENSUS` lists restored `.fsproj` files,
/// separated by `:`.
#[test]
#[ignore = "a census of the projects BORZOI_DEFINES_CENSUS names"]
fn defines_verdict_census() {
    let projects = std::env::var("BORZOI_DEFINES_CENSUS").expect("BORZOI_DEFINES_CENSUS is set");
    for project in projects.split(':') {
        let mut workspace = crate::common::host_workspace();
        let verdict = match workspace.project_evaluation(Path::new(project)) {
            ProjectEvaluation::Failed => "failed".to_string(),
            ProjectEvaluation::Evaluated { defines, .. } => match defines {
                Verdict::Certain(defines) => format!("certain, {} symbols", defines.len()),
                Verdict::Unknown(why) => format!("{why:?}"),
            },
        };
        println!("{project}: {verdict}");
    }
}
