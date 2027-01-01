//! Regression guard (3.3d round 19, codex): an ordinary
//! `<Project Sdk="Microsoft.NET.Sdk">` project — no exotic gates, no
//! `<LangVersion>` — must fold (`parses_for_project` returns `Some`).
//!
//! The fold gate for cross-file resolution is an *intersection*:
//! `Parse::shape_depends_on_language_version` (a file whose token stream
//! straddles the F# 8 strict-indentation boundary) AND
//! `ParsedProject::property("LangVersion")` being untrusted (we can't pin
//! which version the real build uses). Either alone folds; only both together
//! refuse. These tests pin every corner of that intersection against a *real*
//! SDK:
//!
//! - [`plain_sdk_project_folds`] — no shape-dependence → folds.
//! - [`plain_project_on_sdk_8_folds`] — the same on SDK 8.0.4xx, whose workload
//!   files and `NuGet.targets` hold what other SDKs' do not.
//! - [`plain_project_on_sdk_8_0_1xx_folds`] — and on SDK 8.0.1xx, whose workload
//!   resolver has rules of its own.
//! - [`plain_project_on_sdk_11_folds`] — and on the released SDK 11.
//! - [`sdk_project_with_straddling_file_and_trusted_langversion_folds`] —
//!   shape-dependence but *trusted* `LangVersion` provenance → folds. With the
//!   server's `MSBuildUserExtensionsPath` seeding, a plain `net10.0` project
//!   evaluates through the whole SDK chain transparently, so `LangVersion` is
//!   knowable (`net10.0` ⇒ the F# 10 default, past the boundary) and the file
//!   parses at the version the compiler actually uses.
//! - [`sdk_project_with_version_straddling_file_refuses_the_fold`] —
//!   shape-dependence AND genuinely-untrusted `LangVersion` provenance (a write
//!   under an unpinnable gate) → refuses.
//!
//! [`ordinary_sdk_projects_have_trusted_langversion_provenance`] asserts the
//! evaluation fact behind the trusted corner directly, over a table of ordinary
//! project shapes: the SDK's own `LangVersion` writes sit under gates the
//! walker decides, so an ordinary project's provenance is trusted and an
//! untrusted one marks a `LangVersion` write the walker could not pin (in the
//! project itself or an import such as `Directory.Build.props`).
//!
//! A fold gate keyed on the provenance mark *alone* would disable cross-file
//! resolution for every file of an untrusted project, however version-invariant;
//! keyed on the shape flag alone it would flicker off during ordinary mid-edit
//! states. The intersection is what makes it precise.
//!
//! Requires the .NET SDK on PATH — the Nix devShell provides it.

use std::time::{SystemTime, UNIX_EPOCH};

use borzoi::project_deferral::{deferral_message, deferrals};
use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::{ProjectId, SemanticState};
use borzoi::uri::UriExt as _;
use lsp_types::{
    HoverContents, HoverParams, Position, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams,
};

/// A unique fixture dir per run, in the system temp so `nix develop` sandboxes
/// and CI caches treat it as scratch.
fn scratch_dir(tag: &str) -> std::path::PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("borzoi-{tag}-{unique}"));
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn folds(fsproj: &std::path::Path) -> bool {
    folds_under(fsproj, SdkDiscoveryEnv::from_process_env())
}

fn folds_under(fsproj: &std::path::Path, env: SdkDiscoveryEnv) -> bool {
    let mut workspace = crate::common::workspace(env);
    let mut sema = SemanticState::new();
    let docs = borzoi::vfs::Vfs::new();
    sema.parses_for_project(fsproj, &mut workspace, &docs)
        .is_some()
}

#[test]
fn plain_sdk_project_folds() {
    let root = scratch_dir("sdk-fold");
    let fsproj = root.join("App.fsproj");
    std::fs::write(
        &fsproj,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="Lib.fs" />
    <Compile Include="Main.fs" />
  </ItemGroup>
</Project>
"#,
    )
    .unwrap();
    std::fs::write(root.join("Lib.fs"), "module Lib\n\nlet answer = 42\n").unwrap();
    std::fs::write(
        root.join("Main.fs"),
        "module Main\n\nlet double = Lib.answer * 2\n",
    )
    .unwrap();

    assert!(
        folds(&fsproj),
        "a plain SDK project must fold; if this regressed, a fold gate is \
         keyed on a signal the SDK machinery trips for every real project"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// A plain project on a stock SDK 8.0.4xx (#1134). Three things in that SDK are
/// not all in any other installed here, and refusing any one withdraws the whole
/// evaluation: a workload set, which ends in a trailing comma; a workload
/// manifest holding a comment; and a condition of `NuGet.targets` that calls
/// `[MSBuild]::ValueOrDefault`.
#[test]
fn plain_project_on_sdk_8_folds() {
    plain_project_folds_on("BORZOI_DOTNET_ROOT_SDK8", "8.0.4", "net8.0");
}

/// A plain project on a stock SDK 8.0.1xx, as a Linux distribution packages it
/// (#1792): that SDK ships the commented manifest and no workload set, and its
/// workload resolver is older than SDK 8.0.4xx's.
#[test]
fn plain_project_on_sdk_8_0_1xx_folds() {
    plain_project_folds_on("BORZOI_DOTNET_ROOT_SDK8_1XX", "8.0.1", "net8.0");
}

/// A plain project on the released SDK 11 (#1926). What MSBuild compiles in is
/// known per SDK major, and a major that is not known withdraws the whole
/// evaluation.
#[test]
fn plain_project_on_sdk_11_folds() {
    plain_project_folds_on("BORZOI_DOTNET_ROOT_SDK11_RELEASE", "11.0.1", "net11.0");
}

/// A plain project for `target_framework` whose `global.json` pins the SDK that
/// `root_variable`'s root holds and whose version starts with `band`: it folds,
/// and nothing about it is declined.
fn plain_project_folds_on(root_variable: &str, band: &str, target_framework: &str) {
    let dotnet_root = std::path::PathBuf::from(
        std::env::var_os(root_variable)
            .unwrap_or_else(|| panic!("{root_variable} is not set; run under nix develop")),
    );
    let sdk = crate::common::host_fs::read_dir(dotnet_root.join("sdk"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .find(|version| version.starts_with(band))
        .unwrap_or_else(|| panic!("{root_variable} holds an SDK {band}xx"));
    let root = scratch_dir(&format!("sdk-{sdk}-fold"));
    std::fs::write(
        root.join("global.json"),
        format!(r#"{{"sdk": {{"version": "{sdk}", "rollForward": "disable"}}}}"#),
    )
    .unwrap();
    let fsproj = root.join("App.fsproj");
    std::fs::write(
        &fsproj,
        format!(
            r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>{target_framework}</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="Lib.fs" />
    <Compile Include="Main.fs" />
  </ItemGroup>
</Project>
"#
        ),
    )
    .unwrap();
    std::fs::write(root.join("Lib.fs"), "module Lib\n\nlet answer = 42\n").unwrap();
    std::fs::write(
        root.join("Main.fs"),
        "module Main\n\nlet double = Lib.answer * 2\n",
    )
    .unwrap();

    let mut env = SdkDiscoveryEnv::from_process_env();
    env.dotnet_root = Some(dotnet_root);
    // The install's workloads alone. Nix marks SDK 8.0.1xx's user-local, so what
    // a developer has in `~/.dotnet` would take part too.
    env.dotnet_cli_home = Some(root.join("home"));
    let mut workspace = crate::common::workspace(env);
    let mut sema = SemanticState::new();
    let docs = borzoi::vfs::Vfs::new();
    let folded = sema
        .parses_for_project(&fsproj, &mut workspace, &docs)
        .is_some();
    let project = ProjectId::new(&fsproj);
    let outcome = sema.fold_outcome(&project, workspace.evaluation_id(&project));
    let declined = deferral_message(
        &fsproj,
        &deferrals(workspace.project_evaluation(&fsproj), outcome),
    );
    assert!(folded, "SDK {sdk}: {declined:?}");
    assert_eq!(declined, None, "SDK {sdk}");

    std::fs::remove_dir_all(&root).ok();
}

/// Hover's text at `needle` in `file` of the project in `root`, asked of a
/// server that has the file open.
fn hover_at(root: &std::path::Path, file: &str, needle: &str) -> String {
    let path = root.join(file);
    let text = crate::common::host_fs::read_to_string(&path).unwrap();
    let uri = Uri::from_file_path(&path).unwrap();
    let mut state = crate::common::state();
    state.docs.insert(uri.clone(), text.clone());
    let at = text.find(needle).expect("the needle is in the file");
    let line = text[..at].matches('\n').count();
    let column = at - text[..at].rfind('\n').map_or(0, |n| n + 1);
    let hover = borzoi::handlers::hover::handle(
        &mut state,
        HoverParams {
            text_document_position_params: TextDocumentPositionParams {
                text_document: TextDocumentIdentifier { uri },
                position: Position::new(line as u32, column as u32),
            },
            work_done_progress_params: WorkDoneProgressParams::default(),
        },
    )
    .expect("a hover");
    match hover.contents {
        HoverContents::Markup(markup) => markup.value,
        other => panic!("markup, not {other:?}"),
    }
}

/// #1779: item metadata MSBuild might throw on, and does not, changes no
/// answer. A `Link` made of the item's own name is a common idiom.
#[test]
fn a_link_made_of_the_items_own_name_changes_no_answer() {
    let answers = ["", "<None Include=\"notes.txt\"><Link>docs\\%(Filename)%(Extension)</Link></None>"].map(|item| {
        let root = scratch_dir("link-idiom");
        let fsproj = root.join("App.fsproj");
        std::fs::write(
            &fsproj,
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    \
                 <TargetFramework>net10.0</TargetFramework>\n  </PropertyGroup>\n  <ItemGroup>\n    \
                 <Compile Include=\"A.fs\" />\n    <Compile Include=\"B.fs\" />\n    {item}\n  \
                 </ItemGroup>\n</Project>\n"
            ),
        )
        .unwrap();
        std::fs::write(root.join("notes.txt"), "").unwrap();
        std::fs::write(root.join("A.fs"), "module A\n\nlet shared = 1\n").unwrap();
        std::fs::write(root.join("B.fs"), "module B\n\nlet y = A.shared\n").unwrap();
        let hover = hover_at(&root, "B.fs", "shared");
        let folds = folds(&fsproj);
        std::fs::remove_dir_all(&root).ok();
        (folds, hover)
    });
    assert!(
        answers[0].0 && answers[0].1.contains("shared : int"),
        "{answers:?}"
    );
    assert_eq!(answers[1], answers[0]);
}

/// A shape-dependent file (`match x with` — the F# 8 strict-indentation
/// boundary) in a project whose `LangVersion` provenance is *trusted* folds:
/// the version is knowable, so there is no ambiguity to guard against. This is
/// the plain `net10.0` case, which the `MSBuildUserExtensionsPath` seeding lets
/// the walker evaluate through the whole SDK chain.
#[test]
fn sdk_project_with_straddling_file_and_trusted_langversion_folds() {
    let root = scratch_dir("sdk-fold-straddle-trusted");
    let fsproj = root.join("App.fsproj");
    std::fs::write(
        &fsproj,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    )
    .unwrap();
    std::fs::write(root.join("A.fs"), "match x with\n").unwrap();

    assert!(
        folds(&fsproj),
        "a version-shape-dependent file must fold when LangVersion is trusted \
         (net10.0 is knowable through the seeded SDK chain)"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// The evaluation fact the folding cases above rest on, asserted directly
/// rather than through the fold: an ordinary SDK project's `LangVersion`
/// provenance is **trusted**. The SDK's own `LangVersion` writes sit under
/// gates the walker evaluates — `Microsoft.FSharp.NetSdk.props` writes `11`
/// only for a preview SDK 11 (`_NETCoreSdkIsPreview`), and
/// `Microsoft.NET.Sdk.Common.targets` writes `Preview` only under
/// `EnablePreviewFeatures` on the latest TFM — so walking the SDK chain does
/// not by itself mark the provenance. The generic seam still marks dozens of
/// *other* properties on these same projects (`DefineConstants`, `OutputPath`,
/// `TargetFrameworkMoniker`, …); `LangVersion` is not among them.
///
/// Each row also pins the evaluated value, so a row whose fixture stopped
/// meaning what its tag says fails here rather than passing vacuously: the
/// `preview-features` row's `Preview` can only come from the SDK's gated write,
/// which shows the walk really reached and decided it. The last row is the
/// control: a write under an unpinnable gate (an item reference in a condition)
/// must read untrusted, or the assertion on the other rows proves nothing.
#[test]
fn ordinary_sdk_projects_have_trusted_langversion_provenance() {
    // (tag, PropertyGroup body, expected evaluated LangVersion, expected untrusted)
    let rows: &[(&str, &str, Option<&str>, bool)] = &[
        (
            "plain-net10",
            "<TargetFramework>net10.0</TargetFramework>",
            None,
            false,
        ),
        (
            "exe-net10",
            "<TargetFramework>net10.0</TargetFramework><OutputType>Exe</OutputType>",
            None,
            false,
        ),
        (
            "net8",
            "<TargetFramework>net8.0</TargetFramework>",
            None,
            false,
        ),
        (
            "netstandard20",
            "<TargetFramework>netstandard2.0</TargetFramework>",
            None,
            false,
        ),
        (
            "multi-target",
            "<TargetFrameworks>net8.0;net10.0</TargetFrameworks>",
            None,
            false,
        ),
        (
            "body-pinned",
            "<TargetFramework>net10.0</TargetFramework><LangVersion>8.0</LangVersion>",
            Some("8.0"),
            false,
        ),
        (
            "preview-features",
            "<TargetFramework>net10.0</TargetFramework>\
             <EnablePreviewFeatures>true</EnablePreviewFeatures>",
            Some("Preview"),
            false,
        ),
        // A pinned `LangVersion` does not survive an untrusted
        // `TargetFramework` (WoofWare/borzoi#499): the SDK imports files under
        // TFM-dependent `<ImportGroup>` gates, so whether those files'
        // writes happen is unknown, and after them an unset
        // `EnablePreviewFeatures` no longer proves the SDK's later
        // `LangVersion=Preview` write is skipped. The cause names the
        // `TargetFramework` gate, not `LangVersion`, which is what the
        // refusal message tells the user.
        (
            "untrusted-tfm-pinned-lang",
            "<TargetFramework Condition=\"'@(NoSuchItem)' == ''\">net10.0</TargetFramework>\
             <LangVersion>10.0</LangVersion>",
            Some("10.0"),
            true,
        ),
        // ...but an untrusted `EnablePreviewFeatures` decides that gate, and a
        // pinned `LangVersion` cannot beat the SDK's later write.
        (
            "untrusted-preview-features-pinned-lang",
            "<TargetFramework>net10.0</TargetFramework>\
             <EnablePreviewFeatures Condition=\"'@(NoSuchItem)' == ''\">true</EnablePreviewFeatures>\
             <LangVersion>10.0</LangVersion>",
            Some("10.0"),
            true,
        ),
        (
            "control-unpinnable-gate",
            "<TargetFramework>net10.0</TargetFramework>\
             <LangVersion Condition=\"'@(NoSuchItem)' == 'yes'\">7.0</LangVersion>",
            None,
            true,
        ),
    ];
    let mut failures = Vec::new();
    for &(tag, props, expected_value, expected_untrusted) in rows {
        let root = scratch_dir(&format!("sdk-langversion-trust-{tag}"));
        let fsproj = root.join("App.fsproj");
        std::fs::write(
            &fsproj,
            format!(
                r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    {props}
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#
            ),
        )
        .unwrap();
        std::fs::write(root.join("A.fs"), "module A\n").unwrap();
        let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
        let parsed = workspace
            .project(&fsproj)
            .unwrap_or_else(|| panic!("{tag}: the project must evaluate"));
        let value = parsed.lang_version.as_deref();
        let untrusted = parsed.property("LangVersion").untrusted_cause().is_some();
        if value != expected_value || untrusted != expected_untrusted {
            failures.push(format!(
                "{tag}: LangVersion {value:?} (untrusted: {untrusted}, because {:?}), \
                 expected {expected_value:?} (untrusted: {expected_untrusted})",
                parsed.property("LangVersion").untrusted_cause()
            ));
        }
        std::fs::remove_dir_all(&root).ok();
    }
    assert!(
        failures.is_empty(),
        "LangVersion provenance moved on an ordinary SDK project:\n{}",
        failures.join("\n")
    );
}

/// An environment whose compiler checks at every version: with
/// `SKIP_VERSION_SUPPORTED_CHECK=1` a compiler that otherwise refuses the
/// versions below 8.0 checks there too, so a file whose tree moves across F# 8
/// straddles a version the build may use whatever SDK the test resolves.
/// Without it, a guess under such a compiler need only be right from 8.0 up,
/// and the same file folds (`sdk_language_diff::a_guessed_version_is_held_to_the_versions_its_compiler_checks_at`).
fn every_version_checked() -> SdkDiscoveryEnv {
    let mut env = SdkDiscoveryEnv::from_process_env();
    env.build_environment
        .insert("SKIP_VERSION_SUPPORTED_CHECK".to_string(), "1".to_string());
    env
}

/// The narrow counterpart: the same shape-dependent file, but `LangVersion` is
/// written under an *unpinnable* gate (an item reference in a condition —
/// permanently unsupported by design), so its provenance is genuinely
/// untrusted. The version we'd fold at could mis-shape the tree, and the
/// compiler may check on either side of F# 8 ([`every_version_checked`]), so
/// the fold must refuse. Together with the two folding cases this pins the intersection
/// gate exactly: untrusted provenance × version-dependent shape does not fold;
/// drop either and it does.
#[test]
fn sdk_project_with_version_straddling_file_refuses_the_fold() {
    let root = scratch_dir("sdk-fold-straddle-untrusted");
    let fsproj = root.join("App.fsproj");
    std::fs::write(
        &fsproj,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <LangVersion Condition="'@(NoSuchItem)' == 'yes'">7.0</LangVersion>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    )
    .unwrap();
    std::fs::write(root.join("A.fs"), "match x with\n").unwrap();

    assert!(
        !folds_under(&fsproj, every_version_checked()),
        "an unknowable LangVersion (written under an unpinnable gate) with a \
         version-shape-dependent file must refuse the fold"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// What the user reads (WoofWare/borzoi#499): a refusal over an untrusted
/// `LangVersion` names what the version rests on. Here that is the gate of
/// the value it is copied from, not `LangVersion`, which is pinned — so
/// pinning it again is not the fix, and the message must not suggest that it
/// is. (The gate is not on `TargetFramework`: the SDK's imports are gated on
/// that, so an untrusted one withdraws the Compile set before the language
/// version is asked.)
#[test]
fn a_language_version_refusal_names_the_condition_it_rests_on() {
    let root = scratch_dir("sdk-fold-langversion-cause");
    let fsproj = root.join("App.fsproj");
    std::fs::write(
        &fsproj,
        r#"<Project Sdk="Microsoft.NET.Sdk">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
    <ChosenLangVersion Condition="'@(NoSuchItem)' == ''">10.0</ChosenLangVersion>
    <LangVersion>$(ChosenLangVersion)</LangVersion>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    )
    .unwrap();
    std::fs::write(root.join("A.fs"), "match x with\n").unwrap();

    let mut workspace = crate::common::workspace(every_version_checked());
    let mut sema = SemanticState::new();
    let docs = borzoi::vfs::Vfs::new();
    assert!(
        sema.parses_for_project(&fsproj, &mut workspace, &docs)
            .is_none(),
        "the straddling file under an untrusted LangVersion must refuse the fold"
    );
    let project = ProjectId::new(&fsproj);
    let outcome = sema.fold_outcome(&project, workspace.evaluation_id(&project));
    let message = deferral_message(
        &fsproj,
        &deferrals(workspace.project_evaluation(&fsproj), outcome),
    )
    .expect("a refused fold is reported");
    for needle in [
        "A.fs",
        "LangVersion",
        "`'@(NoSuchItem)' == ''`",
        "can't evaluate",
    ] {
        assert!(
            message.contains(needle),
            "the refusal must say {needle:?}: {message}"
        );
    }
    assert!(
        !message.contains("isn't pinned"),
        "LangVersion is pinned; the message must not say otherwise: {message}"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// A project that has a target of its own is read at the same language version as one that
/// doesn't. The F# compiler in SDK 10 reads both at F# 10, where `#elif` is an error (FS3350).
#[test]
fn a_target_does_not_change_the_language_version() {
    for target in ["", "<Target Name=\"Mine\" />"] {
        let root = scratch_dir("sdk-target-langversion");
        let fsproj = root.join("App.fsproj");
        std::fs::write(
            &fsproj,
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0\
                 </TargetFramework></PropertyGroup><ItemGroup><Compile Include=\"A.fs\" />\
                 </ItemGroup>{target}</Project>"
            ),
        )
        .unwrap();
        std::fs::write(root.join("A.fs"), "module A\n").unwrap();
        let mut workspace = crate::common::workspace(SdkDiscoveryEnv::from_process_env());
        let version = workspace.lang_version_for_project(&fsproj);
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(
            version,
            borzoi_cst::language_version::LanguageVersion::V10_0,
            "{target:?}"
        );
    }
}

/// One server, across requests.
struct Server {
    workspace: borzoi::workspace::Workspace,
    sema: SemanticState,
    docs: borzoi::vfs::Vfs,
}

impl Server {
    /// Why a new request about the project gets no answer, or `None` if it gets one.
    fn refusal(&mut self, fsproj: &std::path::Path) -> Option<String> {
        let now = borzoi::vfs::Nanos::of(SystemTime::now());
        self.workspace.begin_generation(now);
        self.docs.begin_generation(now);
        self.sema.begin_generation();
        let folded = self
            .sema
            .parses_for_project(fsproj, &mut self.workspace, &self.docs)
            .is_some();
        let project = ProjectId::new(fsproj);
        let outcome = self
            .sema
            .fold_outcome(&project, self.workspace.evaluation_id(&project));
        let message = deferral_message(
            fsproj,
            &deferrals(self.workspace.project_evaluation(fsproj), outcome),
        );
        self.docs.end_generation();
        self.workspace.end_generation();
        assert_eq!(folded, message.is_none(), "{message:?}");
        message
    }
}

/// A project whose `Lexer.fs` FsLex generates in `$(IntermediateOutputPath)`
/// (#1028). We answer while that file is there
/// and no older than its grammar, and otherwise say what to do. One server sees
/// each change with no watch event.
#[test]
fn a_project_with_a_generated_lexer_folds_once_a_build_has_made_it() {
    for (layout, properties, generated) in [
        ("plain", "", "obj/Debug/net10.0/Lexer.fs"),
        (
            "artifacts",
            "<UseArtifactsOutput>true</UseArtifactsOutput>",
            "artifacts/obj/App/debug/Lexer.fs",
        ),
    ] {
        let root = scratch_dir(&format!("sdk-fslex-{layout}"));
        std::fs::write(
            root.join("Directory.Build.props"),
            format!("<Project><PropertyGroup>{properties}</PropertyGroup></Project>"),
        )
        .unwrap();
        // `$(IntermediateOutputPath)` is still empty while the project's own
        // properties are read. The target is what tells us that the project has
        // the FsLexYacc package.
        std::fs::write(
            root.join("Directory.Build.targets"),
            "<Project><PropertyGroup><FsLexOutputFolder>$(IntermediateOutputPath)\
             </FsLexOutputFolder></PropertyGroup><Target Name=\"CallFsLex\" Inputs=\"@(FsLex)\" \
             Outputs=\"@(FsLex->'$(FsLexOutputFolder)%(Filename).fs')\" \
             Condition=\"'@(FsLex)'!=''\" BeforeTargets=\"CoreCompile\" /></Project>",
        )
        .unwrap();
        let fsproj = root.join("App.fsproj");
        std::fs::write(
            &fsproj,
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0\
             </TargetFramework></PropertyGroup><ItemGroup><FsLex Include=\"Lexer.fsl\" />\
             <Compile Include=\"$(IntermediateOutputPath)Lexer.fs\" />\
             <Compile Include=\"Main.fs\" /></ItemGroup></Project>",
        )
        .unwrap();
        std::fs::write(root.join("Main.fs"), "module Main\nlet x = Lexer.token\n").unwrap();
        let grammar = root.join("Lexer.fsl");
        std::fs::write(&grammar, "rule token = parse eof { 0 }\n").unwrap();
        let generated = root.join(generated);
        let write_at = |path: &std::path::Path, text: &str, seconds: u64| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            let time = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + seconds);
            crate::common::host_fs::set_modified(path, time).unwrap();
        };
        let mut server = Server {
            workspace: crate::common::workspace(SdkDiscoveryEnv::from_process_env()),
            sema: SemanticState::new(),
            docs: borzoi::vfs::Vfs::new(),
        };

        let missing = server.refusal(&fsproj).expect("nothing has made Lexer.fs");
        for part in [
            "Lexer.fs",
            "Lexer.fsl",
            "doesn't exist yet",
            "build the project",
        ] {
            assert!(missing.contains(part), "{layout}: {part:?} in {missing}");
        }

        write_at(&grammar, "rule token = parse eof { 0 }\n", 10);
        write_at(&generated, "module Lexer\nlet token = 0\n", 20);
        assert_eq!(server.refusal(&fsproj), None, "{layout}: built");

        write_at(&grammar, "rule token = parse eof { 1 }\n", 30);
        let stale = server.refusal(&fsproj).expect("the grammar is newer");
        for part in [
            "Lexer.fs",
            "Lexer.fsl",
            "is older than",
            "build the project",
        ] {
            assert!(stale.contains(part), "{layout}: {part:?} in {stale}");
        }

        write_at(&generated, "module Lexer\nlet token = 1\n", 40);
        assert_eq!(server.refusal(&fsproj), None, "{layout}: rebuilt");

        std::fs::remove_dir_all(&root).ok();
    }
}
