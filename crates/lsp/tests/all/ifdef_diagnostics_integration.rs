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

use std::fs;
use std::path::{Path, PathBuf};

use borzoi::diagnostics::diagnostics_for;
use borzoi::sdk_discovery::{SdkDiscovery, SdkDiscoveryEnv};
use borzoi_msbuild::SdkResolveError;
use borzoi_msbuild::observed::Observer;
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

/// `env` with the fixture's repo-local install, `<tmp>/dotnet-local`, as its
/// host root, given a launcher and hostfxr of its own: discovery commits a
/// pick only in the host root (#1622).
fn the_local_install_hosts(tmp: &TempDir, env: SdkDiscoveryEnv) -> SdkDiscoveryEnv {
    let local = tmp.path().join("dotnet-local");
    crate::common::hostfxr::host(&local);
    SdkDiscoveryEnv {
        dotnet_root: Some(local),
        ..env
    }
}

#[test]
fn sdk_paths_resolves_repo_local_sdk_for_defines() {
    // Stage 8b.2b end-to-end: a `global.json` `sdk.paths` list naming
    // a repo-local install before `$host$` must drive
    // `Microsoft.NET.Sdk`-style imports through *that* root, so a
    // `<DefineConstants>FROM_LOCAL</DefineConstants>` baked into the
    // repo-local SDK's `Sdk.props` reaches `lex_with_symbols` and
    // suppresses the bad `#else` arm.
    //
    // Discovery commits only a pick in the host root (#1622), so the
    // repo-local install is the host here, `$DOTNET_ROOT`, listed by
    // `sdk.paths` under another spelling.
    //
    // The companion test `sdk_paths_empty_list_drops_repo_local_define`
    // pins the inverse — flipping `paths` to `[]` removes
    // `FROM_LOCAL` and re-exposes the diagnostic — and
    // `sdk_paths_repo_local_sdk_outside_the_host_root_declines` the
    // repo-local install beside another host.
    let tmp = TempDir::new().unwrap();
    let (file, env) = build_paths_fixture(&tmp, r#"["./dotnet-local", "$host$"]"#);
    let env = the_local_install_hosts(&tmp, env);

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
fn sdk_paths_repo_local_sdk_outside_the_host_root_declines() {
    // The fixture of `sdk_paths_resolves_repo_local_sdk_for_defines` with
    // its own host, `<tmp>/dotnet`, which holds no SDK: the pick is the
    // repo-local install's, outside the host root, which a build would
    // start with its own launcher, which the host cross-check cannot
    // confirm runs it (#1622). Discovery declines it as outside the host
    // root, so FROM_LOCAL is absent. The host holds no SDK, so the verdict is
    // asserted itself: a resolver that skipped the relative entry would
    // answer `NotFound` and drop FROM_LOCAL too.
    let tmp = TempDir::new().unwrap();
    let (file, env) = build_paths_fixture(&tmp, r#"["./dotnet-local", "$host$"]"#);
    let resolved = SdkDiscovery::for_project(
        &file.with_file_name("Sample.fsproj"),
        &crate::common::hostfxr::checked(env.clone()),
        &Observer::new(),
    )
    .expect("discovery")
    .resolve("Test.Sdk", &Observer::new());
    assert!(
        matches!(&resolved, Err(SdkResolveError::UnsupportedLayout { reason })
            if reason.contains("outside the .NET host's install")
                && reason.contains("dotnet-local")),
        "the repo-local pick lies outside the host root and must decline as such; got \
         {resolved:?}"
    );

    let mut ws = crate::common::workspace(env).with_ownership_ceiling(tmp.path());
    let symbols = ws.symbols_for(&file);
    assert!(
        !symbols.contains("FROM_LOCAL"),
        "a pick outside the host root must decline, so FROM_LOCAL must be absent; got \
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
    // surfaces as one unterminated-string diagnostic. The host is the
    // repo-local install, as there, so only `paths` differs: the list alone
    // must remove FROM_LOCAL.
    let tmp = TempDir::new().unwrap();
    let (file, env) = build_paths_fixture(&tmp, "[]");
    let env = the_local_install_hosts(&tmp, env);
    // FROM_LOCAL is absent because no root is listed, not because a pick
    // declined: with the host listed, the same host commits it.
    let resolved = SdkDiscovery::for_project(
        &file.with_file_name("Sample.fsproj"),
        &crate::common::hostfxr::checked(env.clone()),
        &Observer::new(),
    )
    .expect("discovery")
    .resolve("Test.Sdk", &Observer::new());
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

/// In a project whose `DefineConstants` are `Certain`, a file whose `#if`
/// reads a name the SDK's targets may add at build time
/// (`NET8_0_OR_GREATER`, which fsc is passed for a net8.0 SDK project) has
/// its syntactic diagnostics withheld, with a notice naming the name: the
/// evaluated list does not decide which branch the build compiles (#1250).
#[test]
fn a_name_the_sdk_may_add_withholds_the_syntax_diagnostics() {
    use borzoi::handlers::diagnostic;
    use lsp_types::{
        DocumentDiagnosticParams, DocumentDiagnosticReport, DocumentDiagnosticReportResult,
        PartialResultParams, TextDocumentIdentifier, Uri, WorkDoneProgressParams,
    };

    let tmp = TempDir::new().unwrap();
    let dir = crate::common::host_fs::canonicalize(tmp.path()).unwrap();
    write(&dir.join("Sample.fsproj"), &fsproj("FOO"));
    let text = "let value = 1\n#if NET8_0_OR_GREATER\nlet y = \"unterminated\n#endif\n";
    let file = dir.join("Lib.fs");
    write(&file, text);
    let mut state = crate::common::state().with_ownership_ceiling(&dir);
    let uri = <Uri as borzoi::uri::UriExt>::from_file_path(&file).unwrap();
    state.docs.insert(uri.clone(), text.to_string());
    let (report, _) = diagnostic::handle(
        &mut state,
        DocumentDiagnosticParams {
            text_document: TextDocumentIdentifier { uri },
            identifier: None,
            previous_result_id: None,
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        },
    );
    let items = match report {
        DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(full)) => {
            full.full_document_diagnostic_report.items
        }
        other => panic!("not a full report: {other:?}"),
    };
    assert!(
        matches!(
            items.as_slice(),
            [only] if only.message.starts_with("syntax diagnostics withheld")
                && only.message.contains("NET8_0_OR_GREATER")
                && only.message.contains("SDK's build targets")
        ),
        "expected only the withheld notice naming NET8_0_OR_GREATER, got {items:#?}"
    );
}
