//! Compare the names Borzoi resolves in real F# projects with the declarations
//! that F# Compiler Service (FCS) finds.
//!
//! For example, suppose two files each define a function called `parse`.
//! When a third file calls `parse`, the two tools should agree on which
//! declaration the call refers to. If Borzoi gives no answer, we count that
//! separately. If FCS reports an error, we skip the whole project.
//!
//! Use [`run_project_corpus_diff_with_options`] to check a set of projects,
//! then [`check_project_corpus_run`] to check the results against your limits
//! and any configured manifest. See `docs/project-corpus-diff-runner.md` for
//! the command line and a guide to the report.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use borzoi_oracle_harness::fcs_position::LineIndex;
use borzoi_oracle_harness::project_graph::{
    CompileRequest, CompileResponse, GraphRequest, GraphResponse, ResponseError, parse_response,
};
use borzoi_oracle_harness::{BatchChild, BatchFailure};
use borzoi_spawn::{BoundedCommand, ChildFailure};

use borzoi::handlers::{served_resolution_with_range, smallest_resolution_with_range};
use borzoi::project_assets::{
    AssetsFile, resolve_assemblies_for_tfm, resolve_assemblies_root_only,
};
use borzoi::project_deferral::{FoldOutcome, FoldRefusal, ProjectEvaluation};
use borzoi::sdk_discovery::{HostfxrHelper, SdkDiscoveryEnv};
use borzoi::semantic::{ProjectId, ProjectParses, SemanticState};
use borzoi::workspace::{Workspace, implicit_symbols};
use borzoi_msbuild::{
    CompileConditionReason, CompileItemUncertaintyCause, CompileItemUncertaintyCauseKind,
    Diagnostic, DiagnosticKind, DiagnosticOrigin, ImportFailReason, ParsedProject, SdkVersion,
    StructuralCompileItemUncertainty, VersionSpec,
};
use borzoi_sema::test_support::binder_completeness::{
    OracleBinder, OracleBinderClass, UnmodelledBinder, unmodelled_binders,
};
use borzoi_sema::test_support::inference_demand::{
    inference_demand_closures, whole_prefix_facts_divergence,
};
use borzoi_sema::test_support::{
    AssemblyDecl, assembly_answer_agrees, assembly_full_name_agrees_for, assembly_names_agree,
    assembly_resolution_decl, certified_expected as certified_structural, exact_leaf, kind_admits,
    logical_full_name,
};
use borzoi_sema::{
    AssemblyEnv, ContributorKind, DeclineCause, Def, DeferredReason, InferredFile, InferredProject,
    OpenOpacity, PrecedingTypes, Resolution, ResolvedFile, ResolvedProject, infer_named_file,
    infer_project,
};
use borzoi_verdict::Verdict;

use crate::deferral_shape::{DeferralCause, DeferralShape};

pub mod deferral_shape;
pub mod handler_diff;
pub mod lsp_client;
pub mod manifest;
pub mod perturb;
pub mod served_compilation;
pub mod utf16;

// The LSP's single-project test and this runner use the same representation
// of the enclosing types of a declaration.
use borzoi_cst::syntax::TextRange;
pub use borzoi_sema::test_support::{DeclaringEntity, StructuralName};
use serde::{Deserialize, Serialize};

/// An F# project as the language server sees it, together with the inputs
/// FCS needs to check the same code.
#[derive(Debug, Clone)]
pub struct LoadedProject {
    /// Path to the `.fsproj` file.
    pub project: PathBuf,
    /// The source files in compilation order.
    pub parses: ProjectParses,
    /// The declarations Borzoi found for names in the project.
    pub resolved: Arc<ResolvedProject>,
    pub assembly_env: Arc<AssemblyEnv>,
    /// What the loader could read from `obj/project.assets.json`.
    pub project_assets: ProjectAssetsStatus,
    /// The DLLs to pass to FCS. When this list is nonempty, FCS uses only
    /// these references, even if the installed SDK provides others.
    pub fcs_extra_refs: Vec<PathBuf>,
    pub define_constants: Vec<String>,
    pub lang_version: Option<String>,
}

/// What happened when the loader looked for the results of `dotnet restore`.
///
/// The counts in [`Self::Resolved`] describe the assets file. For example,
/// a project reference can appear there even if nobody has built its DLL.
/// See [`LoadedProject::fcs_extra_refs`] for the DLLs FCS receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProjectAssetsStatus {
    NotChecked,
    ProjectDirectoryUnavailable,
    DotnetRootUnavailable {
        path: PathBuf,
    },
    Missing {
        path: PathBuf,
    },
    Resolved {
        path: PathBuf,
        package_dlls: usize,
        framework_dlls: usize,
        project_refs: usize,
    },
    ResolutionFailed {
        path: PathBuf,
        message: String,
    },
}

impl ProjectAssetsStatus {
    fn kind(&self) -> ProjectAssetsStatusKind {
        match self {
            Self::NotChecked => ProjectAssetsStatusKind::NotChecked,
            Self::ProjectDirectoryUnavailable => {
                ProjectAssetsStatusKind::ProjectDirectoryUnavailable
            }
            Self::DotnetRootUnavailable { .. } => ProjectAssetsStatusKind::DotnetRootUnavailable,
            Self::Missing { .. } => ProjectAssetsStatusKind::Missing,
            Self::Resolved { .. } => ProjectAssetsStatusKind::Resolved,
            Self::ResolutionFailed { .. } => ProjectAssetsStatusKind::ResolutionFailed,
        }
    }
}

/// The category used to count each [`ProjectAssetsStatus`] in a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectAssetsStatusKind {
    NotChecked,
    ProjectDirectoryUnavailable,
    DotnetRootUnavailable,
    Missing,
    Resolved,
    ResolutionFailed,
}

impl ProjectAssetsStatusKind {
    /// All categories, including those with a count of zero in this run.
    pub const ALL: [Self; 6] = [
        // Keep this list in sync with the exhaustive match in `json_key`.
        Self::NotChecked,
        Self::ProjectDirectoryUnavailable,
        Self::DotnetRootUnavailable,
        Self::Missing,
        Self::Resolved,
        Self::ResolutionFailed,
    ];

    fn json_key(self) -> &'static str {
        match self {
            Self::NotChecked => "not_checked",
            Self::ProjectDirectoryUnavailable => "project_directory_unavailable",
            Self::DotnetRootUnavailable => "dotnet_root_unavailable",
            Self::Missing => "missing",
            Self::Resolved => "resolved",
            Self::ResolutionFailed => "resolution_failed",
        }
    }
}

impl fmt::Display for ProjectAssetsStatusKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.json_key())
    }
}

/// Why the runner couldn't load a project for comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadSkip {
    ProjectEvaluationFailed,
    /// MSBuild evaluation left the list of files to compile uncertain.
    ItemsUncertain {
        details: LoadUncertaintyDetails,
    },
    /// Borzoi couldn't determine which conditional code to compile.
    /// For example, a file might use `#if DEBUG` when the project evaluation
    /// leaves `DEBUG` undecided.
    DefineConstantsUncertain {
        details: LoadUncertaintyDetails,
    },
    TooManyFiles {
        files: usize,
        max_files: NonZeroUsize,
    },
    /// The language server couldn't parse or resolve the project.
    SemanticUnavailable,
    /// A temporary failure in the C# helper prevented Borzoi from caching
    /// the project's references. A second lookup for FCS might give a
    /// different set of assemblies.
    ReferenceSetUnstable,
}

impl fmt::Display for LoadSkip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ProjectEvaluationFailed => f.write_str("project evaluation failed"),
            Self::ItemsUncertain { details } => {
                write!(f, "Compile items are uncertain: {details}")
            }
            Self::DefineConstantsUncertain { details } => {
                write!(f, "DefineConstants are uncertain: {details}")
            }
            Self::TooManyFiles { files, max_files } => {
                write!(f, "too many Compile items ({files} > {max_files})")
            }
            Self::SemanticUnavailable => {
                f.write_str("the language server couldn't parse or resolve the project")
            }
            Self::ReferenceSetUnstable => f.write_str(
                "a temporary C# helper failure prevented Borzoi from caching the project's \
                 references, so Borzoi and FCS could see different assemblies",
            ),
        }
    }
}

/// A sample of the MSBuild conditions and diagnostics that explain a skip.
/// Use [`Display`](std::fmt::Display) to include it in a report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadUncertaintyDetails {
    causes: Vec<String>,
    compile_conditions: Vec<String>,
    diagnostics: Vec<String>,
    omitted_details: usize,
}

impl fmt::Display for LoadUncertaintyDetails {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if !self.causes.is_empty() {
            parts.push(format!("causes: {}", self.causes.join("; ")));
        }
        if !self.compile_conditions.is_empty() {
            parts.push(format!(
                "compile conditions: {}",
                self.compile_conditions.join("; ")
            ));
        }
        if !self.diagnostics.is_empty() {
            parts.push(format!(
                "MSBuild diagnostics: {}",
                self.diagnostics.join("; ")
            ));
        }
        if self.omitted_details > 0 {
            parts.push(format!(
                "{} further detail(s) omitted",
                self.omitted_details
            ));
        }
        if parts.is_empty() {
            f.write_str("no detailed MSBuild uncertainty was captured")
        } else {
            f.write_str(&parts.join(" | "))
        }
    }
}

/// Limits on how large a project the runner will load.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadLimits {
    /// Skip projects with more than this many `Compile` items.
    /// `None` allows any number of files.
    pub max_files: Option<NonZeroUsize>,
}

/// How to evaluate the project and which projects to skip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadOptions {
    pub limits: LoadLimits,
    /// Extra MSBuild properties to set when evaluating the project.
    pub build_properties: HashMap<String, String>,
    /// An executable that can ask hostfxr to locate the .NET SDK.
    /// Use the runner itself, or `CARGO_BIN_EXE_borzoi-corpus-diff` in
    /// an integration test.
    pub hostfxr_helper: HostfxrHelper,
}

/// Create the semantic state used for both name resolution and LSP requests.
///
/// Use this only with trusted projects. The C# helper can run MSBuild
/// targets to resolve references to C# projects.
pub fn corpus_semantic_state() -> SemanticState {
    let mut semantic = SemanticState::new();
    // The corpus runner already builds these projects and runs their targets.
    semantic.set_csharp_project_references_enabled(true);
    semantic
}

/// Create a workspace with extra MSBuild properties and a helper for .NET SDK
/// discovery. All other SDK settings come from the current environment.
pub fn workspace_with(
    build_properties: HashMap<String, String>,
    hostfxr_helper: HostfxrHelper,
) -> Workspace {
    Workspace::with_env_and_extra_build_properties(
        SdkDiscoveryEnv {
            hostfxr_helper,
            ..SdkDiscoveryEnv::from_process_env()
        },
        build_properties,
    )
}

/// Load a trusted `.fsproj` as the language server would. Supply an absolute path.
///
/// Returns [`LoadSkip`] if the project exceeds the file limit or Borzoi
/// can't determine what to compile. Missing restore data alone doesn't
/// cause a skip. Check [`LoadedProject::project_assets`] for details.
pub fn load_lsp_project_with_options(
    project: &Path,
    options: &LoadOptions,
) -> Result<LoadedProject, LoadSkip> {
    let mut workspace = workspace_with(
        options.build_properties.clone(),
        options.hostfxr_helper.clone(),
    );
    let mut semantic = corpus_semantic_state();
    let docs = borzoi::vfs::Vfs::new();

    let parsed = workspace
        .project(project)
        .cloned()
        .ok_or(LoadSkip::ProjectEvaluationFailed)?;
    eprintln!(
        "STUDY tfm {:?} lang {:?}",
        workspace.served_tfm_for_project(project),
        parsed.lang_version
    );
    if std::env::var_os("BORZOI_STUDY_SYMBOLS").is_some() {
        let known = workspace.file_symbols_for_project(project);
        let lang = workspace.lang_version_for_project(project);
        for item in &parsed.items {
            let Ok(text) = std::fs::read_to_string(&item.include) else {
                eprintln!("STUDY unreadable {}", item.include.display());
                continue;
            };
            let kind = if item.include.extension().is_some_and(|e| e == "fsi") {
                borzoi_cst::parser::FileKind::Sig
            } else {
                borzoi_cst::parser::FileKind::Impl
            };
            let parse =
                borzoi::parses::SourceParse::new(text.into(), kind, &known.symbols, lang);
            let names = parse
                .parse()
                .map(|p| p.preprocessor.queried_symbols.clone())
                .unwrap_or_default();
            for name in names.iter().filter(|n| !known.decided.names(n)) {
                eprintln!("STUDY undecided {name} {}", item.include.display());
            }
        }
    }
    if parsed.items_uncertain {
        return Err(LoadSkip::ItemsUncertain {
            details: items_uncertainty_details(&parsed),
        });
    }
    // If some symbols are undecided, parse with the ones we know. The
    // language server will refuse the project if a file tests an undecided
    // symbol, e.g. `#if DEBUG`. Otherwise the missing values don't matter.
    let (define_constants, defines_decided) = match workspace.project_evaluation(project) {
        ProjectEvaluation::Evaluated {
            defines: Verdict::Certain(defines),
            ..
        } => (defines.to_vec(), true),
        ProjectEvaluation::Evaluated {
            defines: Verdict::Unknown(_),
            ..
        } => {
            let implicit = implicit_symbols(false);
            let mut known: Vec<String> = workspace
                .symbols_for_project(project)
                .into_iter()
                .filter(|symbol| !implicit.contains(symbol))
                .collect();
            known.sort();
            (known, false)
        }
        ProjectEvaluation::Failed => return Err(LoadSkip::ProjectEvaluationFailed),
    };
    let define_constants = match std::env::var("BORZOI_STUDY_DEFINES") {
        Ok(list) => list
            .split(';')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        Err(_) => define_constants,
    };
    if let Some(max_files) = options.limits.max_files
        && parsed.items.len() > max_files.get()
    {
        return Err(LoadSkip::TooManyFiles {
            files: parsed.items.len(),
            max_files,
        });
    }

    let lang_version = parsed.lang_version.clone();
    let (fcs_extra_refs, project_assets) =
        references_and_assets_status(project, &mut workspace, &mut semantic)?;
    let parses = semantic
        .parses_for_project(project, &mut workspace, &docs)
        .cloned();
    let Some(parses) = parses else {
        let id = ProjectId::new(project);
        let asked = match semantic.fold_outcome(&id, workspace.evaluation_id(&id)) {
            FoldOutcome::Refused(FoldRefusal::UndecidedSymbols { file, names, .. }) => Some(
                format!("{} asks about `{}`", file.display(), names.join("`, `")),
            ),
            // The Compile items are certain, so what the evaluation leaves
            // unknown, if anything, is the defines.
            FoldOutcome::Refused(FoldRefusal::ProjectEvaluation) if !defines_decided => None,
            other => {
                eprintln!("STUDY refused {other:?}");
                return Err(LoadSkip::SemanticUnavailable);
            }
        };
        return Err(LoadSkip::DefineConstantsUncertain {
            details: define_constants_uncertainty_details(&parsed, asked),
        });
    };
    let resolved = semantic
        .resolved_project_for(project, &mut workspace, &docs)
        .ok_or(LoadSkip::SemanticUnavailable)?;
    let dotnet_root = workspace.dotnet_root_for_project(project);
    let target_framework = workspace.served_tfm_for_project(project);
    let assembly_env = semantic.assembly_env_for_project(
        project,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace,
    );

    Ok(LoadedProject {
        project: project.to_path_buf(),
        parses,
        resolved,
        assembly_env,
        project_assets,
        fcs_extra_refs,
        define_constants,
        lang_version,
    })
}

/// Return the DLLs for FCS and a separate report on the assets file.
fn references_and_assets_status(
    project: &Path,
    workspace: &mut Workspace,
    semantic: &mut SemanticState,
) -> Result<(Vec<PathBuf>, ProjectAssetsStatus), LoadSkip> {
    let Some(dir) = project.parent() else {
        return Ok((Vec::new(), ProjectAssetsStatus::ProjectDirectoryUnavailable));
    };
    let assets_file = AssetsFile::under_obj(dir);
    let assets = assets_file.path.clone();
    if !assets.is_file() {
        return Ok((Vec::new(), ProjectAssetsStatus::Missing { path: assets }));
    }
    let Some(dotnet_root) = workspace.dotnet_root_for_project(project) else {
        return Ok((
            Vec::new(),
            ProjectAssetsStatus::DotnetRootUnavailable { path: assets },
        ));
    };
    let target_framework = workspace.served_tfm_for_project(project);
    // Use the cached list that Borzoi built its AssemblyEnv from. Rebuilding
    // the list from the assets file alone would omit DLLs from referenced
    // F# projects and metadata from the C# helper. FCS would then report
    // FS0039 for names that Borzoi can resolve.
    let (refs, retryable) = semantic.env_reference_dlls_for_project(
        project,
        Some(dotnet_root.as_path()),
        &target_framework,
        workspace,
    );
    if retryable {
        return Err(LoadSkip::ReferenceSetUnstable);
    }
    // Read the assets file separately for the report, using the same target
    // framework for multi-target projects. We can discard the observations
    // from this read because the cache tracks its own dependencies.
    let observer = borzoi_msbuild::observed::Observer::new();
    let assets_resolve = match target_framework.as_deref() {
        Some(tfm) => resolve_assemblies_for_tfm(&assets_file, &dotnet_root, tfm, &observer),
        None => resolve_assemblies_root_only(&assets_file, &dotnet_root, &observer),
    };
    let status = match assets_resolve {
        Ok(resolved) => ProjectAssetsStatus::Resolved {
            path: assets,
            package_dlls: resolved.package_dlls.len(),
            framework_dlls: resolved.framework_dlls.len(),
            project_refs: resolved.project_ref_tfms.len(),
        },
        Err(err) => ProjectAssetsStatus::ResolutionFailed {
            path: assets,
            message: err.to_string(),
        },
    };
    Ok((refs, status))
}

fn items_uncertainty_details(parsed: &ParsedProject) -> LoadUncertaintyDetails {
    let causes = parsed
        .compile_item_uncertainties
        .iter()
        .take(3)
        .map(render_compile_item_uncertainty_cause)
        .collect::<Vec<_>>();
    let compile_conditions = parsed
        .compile_condition_uncertainties
        .iter()
        .take(3)
        .map(render_compile_condition_uncertainty)
        .collect();
    let diagnostics_source: Vec<&Diagnostic> = if causes.is_empty() {
        let relevant: Vec<_> = parsed
            .diagnostics
            .iter()
            .filter(|diag| item_uncertainty_diagnostic(&diag.kind))
            .collect();
        if relevant.is_empty() {
            parsed.diagnostics.iter().collect()
        } else {
            relevant
        }
    } else {
        Vec::new()
    };
    let diagnostics = diagnostics_source
        .iter()
        .take(3)
        .map(|diag| render_msbuild_diagnostic(diag))
        .collect();
    let omitted_details = parsed.compile_item_uncertainties.len().saturating_sub(3)
        + diagnostics_source.len().saturating_sub(3)
        + parsed
            .compile_condition_uncertainties
            .len()
            .saturating_sub(3);
    LoadUncertaintyDetails {
        causes,
        compile_conditions,
        diagnostics,
        omitted_details,
    }
}

/// Explain why the build's conditional symbols are uncertain. When a file
/// uses one of those symbols, `asked` identifies the file and the symbol.
fn define_constants_uncertainty_details(
    parsed: &ParsedProject,
    asked: Option<String>,
) -> LoadUncertaintyDetails {
    let diagnostics = parsed
        .diagnostics
        .iter()
        .filter(|diag| define_constants_uncertainty_diagnostic(&diag.kind))
        .take(3)
        .map(render_msbuild_diagnostic)
        .collect();
    let omitted_diagnostics = parsed
        .diagnostics
        .iter()
        .filter(|diag| define_constants_uncertainty_diagnostic(&diag.kind))
        .count()
        .saturating_sub(3);
    LoadUncertaintyDetails {
        causes: asked.into_iter().collect(),
        compile_conditions: Vec::new(),
        diagnostics,
        omitted_details: omitted_diagnostics,
    }
}

fn item_uncertainty_diagnostic(kind: &DiagnosticKind) -> bool {
    matches!(
        kind,
        DiagnosticKind::UnresolvedImport { .. }
            | DiagnosticKind::ImportFailed { .. }
            | DiagnosticKind::UnsupportedGlob { .. }
            | DiagnosticKind::UnresolvedItemReference { .. }
            | DiagnosticKind::UnresolvedMetadataReference { .. }
            | DiagnosticKind::UnsupportedItemOperation { .. }
            | DiagnosticKind::SdkNotFound { .. }
            | DiagnosticKind::SdkVersionNotSatisfied { .. }
            | DiagnosticKind::SdkResolutionUnsupported { .. }
            | DiagnosticKind::ImplicitImportPresent { .. }
            | DiagnosticKind::Rejected { .. }
    )
}

fn define_constants_uncertainty_diagnostic(kind: &DiagnosticKind) -> bool {
    matches!(
        kind,
        DiagnosticKind::UndefinedProperty { .. }
            | DiagnosticKind::UnsupportedPropertyExpression { .. }
            | DiagnosticKind::PathAdjustmentUndecided { .. }
            | DiagnosticKind::UnresolvedItemReference { .. }
            | DiagnosticKind::UnresolvedMetadataReference { .. }
            | DiagnosticKind::UnsupportedCondition { .. }
            | DiagnosticKind::Rejected { .. }
    )
}

fn render_compile_condition_uncertainty(
    uncertainty: &borzoi_msbuild::CompileConditionUncertainty,
) -> String {
    let reason = match &uncertainty.reason {
        CompileConditionReason::UndefinedProperties(names) => {
            format!(
                "unresolved propert{} {}",
                if names.len() == 1 { "y" } else { "ies" },
                names.join(", ")
            )
        }
        CompileConditionReason::Unsupported => "unmodeled condition syntax".to_string(),
    };
    format!(
        "{} Condition=\"{}\" ({reason})",
        origin_label(&uncertainty.origin),
        uncertainty.condition,
    )
}

fn render_compile_item_uncertainty_cause(cause: &CompileItemUncertaintyCause) -> String {
    let message = match &cause.kind {
        CompileItemUncertaintyCauseKind::Diagnostic(kind) => msbuild_diagnostic_message(kind),
        CompileItemUncertaintyCauseKind::Structural(kind) => {
            structural_compile_item_uncertainty_message(kind)
        }
        CompileItemUncertaintyCauseKind::StaleValue {
            reference,
            hidden_by,
        } => format!(
            "a Compile value '{reference}' may have been rewritten by content the walk could not see ({hidden_by:?})"
        ),
    };
    format!("{} {message}", origin_label(&cause.origin))
}

fn structural_compile_item_uncertainty_message(kind: &StructuralCompileItemUncertainty) -> String {
    match kind {
        StructuralCompileItemUncertainty::ProjectSdkUnsupported { sdk } => {
            format!("project SDK '{sdk}' was not evaluated and may hide default Compile items")
        }
        StructuralCompileItemUncertainty::ExplicitSdkUnsupported { sdk } => {
            format!("explicit SDK import '{sdk}' was not evaluated and may hide Compile items")
        }
        StructuralCompileItemUncertainty::SdkImportProjectUnresolved { sdk, project } => {
            format!(
                "dropped SDK import '{sdk}' Project=\"{project}\" because the Project path could not be resolved"
            )
        }
        StructuralCompileItemUncertainty::ImportProjectUnresolved { project } => {
            format!(
                "dropped <Import Project=\"{project}\"> because the Project path could not be resolved"
            )
        }
        StructuralCompileItemUncertainty::UnsupportedChoose => {
            "unsupported <Choose> may hide Compile items".to_string()
        }
        StructuralCompileItemUncertainty::DirectoryBuildImportUndecided { project, .. } => {
            format!("the import of {project} could not be decided and may hide Compile items")
        }
        StructuralCompileItemUncertainty::GlobalOptOutUndecided { attribute } => {
            format!("TreatAsLocalProperty=\"{attribute}\" could not be decided")
        }
    }
}

fn render_msbuild_diagnostic(diagnostic: &Diagnostic) -> String {
    format!(
        "{} {}",
        origin_label(&diagnostic.origin),
        msbuild_diagnostic_message(&diagnostic.kind)
    )
}

fn origin_label(origin: &DiagnosticOrigin) -> &'static str {
    match origin {
        DiagnosticOrigin::Buffer => "project",
        DiagnosticOrigin::Imported => "import",
    }
}

fn msbuild_diagnostic_message(kind: &DiagnosticKind) -> String {
    match kind {
        DiagnosticKind::UnresolvedImport { path } => {
            format!("unresolved <Import Project=\"{path}\">")
        }
        DiagnosticKind::ImportFailed { path, reason } => {
            format!(
                "failed to follow import {}: {}",
                path.display(),
                import_fail_message(reason),
            )
        }
        DiagnosticKind::UnsupportedConstruct { element } => {
            format!("unsupported MSBuild construct: <{element}>")
        }
        DiagnosticKind::UnsupportedGlob { pattern } => {
            format!("glob pattern not expanded: {pattern}")
        }
        DiagnosticKind::GlobDeclined { include, reason } => {
            format!("glob not expanded, MSBuild's result is not reproducible: {include} ({reason})")
        }
        DiagnosticKind::UndefinedProperty { name } => {
            format!("$({name}) is not defined")
        }
        DiagnosticKind::UnsupportedPropertyExpression { expression } => {
            format!("$(...) expression not understood: {expression}")
        }
        DiagnosticKind::PathAdjustmentUndecided { value } => {
            format!("Unix path adjustment of {value} depends on where MSBuild runs")
        }
        DiagnosticKind::UnresolvedItemReference { reference } => {
            format!("item reference not expanded: {reference}")
        }
        DiagnosticKind::UnresolvedMetadataReference { reference } => {
            format!("metadata reference not expanded: {reference}")
        }
        DiagnosticKind::UnsupportedCondition { condition } => {
            format!("Condition=\"{condition}\" uses unsupported syntax")
        }
        DiagnosticKind::UnsupportedItemOperation { operation } => {
            format!("item operation not supported: {operation}")
        }
        DiagnosticKind::StrandedUpdatePrefix { update, fragment } => {
            format!("Update=\"{update}\" strands the fragments before `{fragment}`")
        }
        DiagnosticKind::UnmodelledUpdateBatch { update } => {
            format!("Update=\"{update}\" may strand fragments in MSBuild's batch of Updates")
        }
        DiagnosticKind::SdkNotFound { name } => {
            format!("SDK '{name}' not found")
        }
        DiagnosticKind::SdkVersionNotSatisfied {
            name,
            spec,
            available,
        } => {
            format!(
                "SDK '{name}' has no version satisfying {} (available: {})",
                describe_sdk_spec(spec),
                describe_sdk_versions(available),
            )
        }
        DiagnosticKind::SdkResolutionUnsupported { name, reason } => {
            format!("SDK '{name}' resolution declined: {reason}")
        }
        DiagnosticKind::SdkResolverAbsent { name } => {
            format!("SDK '{name}' evaluated without an SDK resolver")
        }
        DiagnosticKind::ImplicitImportPresent { path, kind } => {
            format!("implicit import discovered: {kind:?} at {}", path.display())
        }
        DiagnosticKind::Rejected { cause } => format!("MSBuild rejects the project: {cause:?}"),
    }
}

fn describe_sdk_spec(spec: &VersionSpec) -> String {
    match spec.version() {
        Some(version) => format!(
            "{version} (rollForward={:?}, allowPrerelease={})",
            spec.roll_forward(),
            spec.allow_prerelease()
        ),
        None => format!("any version (allowPrerelease={})", spec.allow_prerelease()),
    }
}

fn describe_sdk_versions(versions: &[SdkVersion]) -> String {
    if versions.is_empty() {
        return "none".to_string();
    }
    versions
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn import_fail_message(reason: &ImportFailReason) -> String {
    match reason {
        ImportFailReason::NotFound => "file does not exist".to_string(),
        ImportFailReason::DepthLimit { depth } => {
            format!("import depth limit hit (depth={depth})")
        }
        ImportFailReason::MalformedXml { message } => format!("malformed XML: {message}"),
        ImportFailReason::Io { message } => format!("I/O error: {message}"),
    }
}

/// Time allowed for FCS to check one project.
const PROJECT_TIMEOUT: Duration = Duration::from_secs(3600);

/// How long to wait for a child to exit after closing its input.
const CHILD_EXIT_GRACE: Duration = Duration::from_secs(30);

/// Time allowed to build `tools/fcs-dump`, including package restore.
const BUILD_TIMEOUT: Duration = Duration::from_secs(1800);

/// Ask FCS which symbols a project uses and where they are declared.
///
/// Use [`UsesProjectOracle::default`] for real projects. Each check runs in
/// a fresh process, so you can rebuild a dependency between checks. For
/// tests with fixed inputs, [`Self::for_fixtures`] can reuse a process.
///
/// The first request builds `fcs-dump` if needed. If a check crashes or
/// times out, you can still check the next project with the same oracle.
#[derive(Default)]
pub struct UsesProjectOracle {
    inputs: OracleInputs,
    /// Only fixture checks can share a child across requests.
    child: Option<BatchChild>,
}

/// Whether it's safe to reuse a process for the next project.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum OracleInputs {
    /// Files that may change during a run: one child per request.
    #[default]
    MayChange,
    /// Fixtures the caller wrote, never rewritten under a path the oracle has
    /// read: one resident child.
    Fixtures,
}

impl UsesProjectOracle {
    /// Reuse one FCS process for test fixtures.
    ///
    /// Give each fixture its own paths and keep its references unchanged.
    /// For example, two test cases can each have a `Library.dll` in separate
    /// directories. If you overwrite the first DLL for the second case, the
    /// oracle can refuse the request. Use [`Self::default`] for real projects.
    pub fn for_fixtures() -> Self {
        UsesProjectOracle {
            inputs: OracleInputs::Fixtures,
            child: None,
        }
    }

    /// Check `loaded` with FCS. Pass the returned JSON and the project's
    /// source files to [`parse_project_uses`] to read the results.
    ///
    /// A successful request can still report F# errors. Check
    /// [`FileUses::has_error_diagnostics`] before comparing answers.
    pub fn uses_project(&mut self, loaded: &LoadedProject) -> Result<String, FcsInvokeError> {
        self.uses_paths(loaded, loaded.parses.paths())
    }

    /// Check `paths` in the given order with the same references, conditional
    /// symbols and language version as `loaded`.
    fn uses_paths(
        &mut self,
        loaded: &LoadedProject,
        paths: &[PathBuf],
    ) -> Result<String, FcsInvokeError> {
        let request = serde_json::json!({
            "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "refs": loaded
                .fcs_extra_refs
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>(),
            // `--define:` with nothing after it is not a symbol.
            "defines": loaded
                .define_constants
                .iter()
                .filter(|d| !d.trim().is_empty())
                .collect::<Vec<_>>(),
            "langversion": loaded.lang_version,
            // When we have the project's references, don't let FCS add the
            // running SDK's framework. For example, FCS might then find
            // `System.IO.File` in `System.Runtime` while Borzoi finds it in
            // the project's `System.IO.FileSystem`. FCS aborts if we ask it
            // to use an empty list of references exclusively.
            "exclusiveRefs": !loaded.fcs_extra_refs.is_empty(),
            "inputsMayChange": self.inputs == OracleInputs::MayChange,
        });
        let answer = match self.inputs {
            OracleInputs::MayChange => {
                // FCS and the CLR cache assemblies for the life of the
                // process. Even a fresh checker can see an older DLL.
                let mut child = spawn_uses_project_batch()?;
                let answer = child.try_request(&request.to_string());
                child.finish(CHILD_EXIT_GRACE);
                answer
            }
            OracleInputs::Fixtures => {
                if self.child.is_none() {
                    self.child = Some(spawn_uses_project_batch()?);
                }
                let child = self.child.as_mut().expect("spawned above");
                child.try_request(&request.to_string())
            }
        };
        let line = answer.map_err(FcsInvokeError::Oracle)?;
        match batch_error(&line) {
            Some(message) => Err(FcsInvokeError::Refused(message)),
            None => Ok(line),
        }
    }
}

/// Start a driver for whole-project symbol checks.
fn spawn_uses_project_batch() -> Result<BatchChild, FcsInvokeError> {
    spawn_project_batch("uses-project-batch")
}

/// Run a batch subcommand with the usual timeout for a whole project.
fn spawn_project_batch(subcommand: &str) -> Result<BatchChild, FcsInvokeError> {
    spawn_project_batch_with(subcommand, PROJECT_TIMEOUT)
}

/// Allow `timeout` for each request to `subcommand`.
fn spawn_project_batch_with(
    subcommand: &str,
    timeout: Duration,
) -> Result<BatchChild, FcsInvokeError> {
    // Build before creating the child. A restart only needs to recreate
    // the command from its program and arguments.
    let built = fcs_dump_command(subcommand)?;
    assert!(
        built.get_envs().next().is_none() && built.get_current_dir().is_none(),
        "a respawn rebuilds the command from its program and arguments alone"
    );
    let program = built.get_program().to_os_string();
    let args: Vec<OsString> = built.get_args().map(OsString::from).collect();
    // Allow large projects time to finish. Killing a healthy check would
    // silently reduce coverage. Make one attempt so a stalled check costs
    // at most one timeout.
    Ok(BatchChild::with_factory(
        Box::new(move || {
            let mut cmd = Command::new(&program);
            cmd.args(&args);
            cmd
        }),
        format!("fcs-dump {subcommand}"),
        timeout,
        1,
    ))
}

/// Check a group of F# projects with references between them, or compile
/// one project to a DLL. The first request starts `fcs-dump`. Subsequent
/// requests reuse the process.
#[derive(Default)]
pub struct ProjectGraphOracle {
    child: Option<BatchChild>,
    /// Use the usual whole-project timeout unless a test overrides it.
    timeout: Option<Duration>,
}

impl ProjectGraphOracle {
    /// Limit each request to `timeout`. Use a short timeout in tests where
    /// a mistake could block a read indefinitely, such as opening a FIFO.
    pub fn with_timeout(timeout: Duration) -> Self {
        ProjectGraphOracle {
            child: None,
            timeout: Some(timeout),
        }
    }

    /// Ask FCS to check the projects and references in `request`.
    pub fn check(&mut self, request: &GraphRequest) -> Result<GraphResponse, FcsInvokeError> {
        let response = self.round_trip(&request.to_json_line())?;
        parse_response(&response).map_err(FcsInvokeError::from)
    }

    /// Send a JSON `check` request directly. This lets a test exercise the
    /// parser with input that [`GraphRequest`] would reject.
    ///
    /// Only `"op": "check"` is allowed. To write a DLL, use [`Self::compile`].
    pub fn check_value(
        &mut self,
        request: &serde_json::Value,
    ) -> Result<GraphResponse, FcsInvokeError> {
        if request.get("op").and_then(serde_json::Value::as_str) != Some("check") {
            return Err(FcsInvokeError::Refused(
                "a raw request must be a check".to_owned(),
            ));
        }
        let response = self.round_trip(&request.to_string())?;
        parse_response(&response).map_err(FcsInvokeError::from)
    }

    /// Ask the F# compiler to build the DLL specified in `request`.
    pub fn compile(&mut self, request: &CompileRequest) -> Result<CompileResponse, FcsInvokeError> {
        let response = self.round_trip(request.as_line())?;
        parse_response(&response).map_err(FcsInvokeError::from)
    }

    fn round_trip(&mut self, line: &str) -> Result<String, FcsInvokeError> {
        if self.child.is_none() {
            self.child = Some(spawn_project_batch_with(
                "uses-project-graph-batch",
                self.timeout.unwrap_or(PROJECT_TIMEOUT),
            )?);
        }
        let child = self.child.as_mut().expect("spawned above");
        child.try_request(line).map_err(FcsInvokeError::Oracle)
    }
}

/// Extract the error message when `fcs-dump` rejected the request.
fn batch_error(line: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Refusal {
        #[serde(rename = "BatchError")]
        message: String,
    }
    // A response is one compact object, `{"Files": …}` or `{"BatchError": …}`,
    // so the key alone tells them apart without parsing the records twice.
    if !line.starts_with(r#"{"BatchError""#) {
        return None;
    }
    Some(serde_json::from_str::<Refusal>(line).map_or_else(
        |e| format!("unreadable BatchError response ({e}): {line}"),
        |r| r.message,
    ))
}

/// Why the runner couldn't get a usable response from `fcs-dump`.
#[derive(Debug)]
pub enum FcsInvokeError {
    BuildFailed {
        status: std::process::ExitStatus,
        stdout: String,
        stderr: String,
    },
    /// The runner couldn't start or finish the build command.
    Harness(ChildFailure),
    /// The batch process failed to start, crashed or timed out.
    Oracle(BatchFailure),
    /// The tool rejected the request. The string contains its explanation.
    Refused(String),
    /// The reply didn't follow the expected format.
    Malformed(String),
}

impl fmt::Display for FcsInvokeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BuildFailed { status, stderr, .. } => {
                write!(
                    f,
                    "dotnet build tools/fcs-dump failed with {status}: {stderr}"
                )
            }
            Self::Harness(e) => write!(f, "could not run the fcs-dump build: {e}"),
            Self::Oracle(e) => write!(f, "fcs-dump didn't answer the batch request: {e}"),
            Self::Refused(message) => write!(f, "fcs-dump rejected the request: {message}"),
            Self::Malformed(message) => {
                write!(f, "unexpected reply from fcs-dump: {message}")
            }
        }
    }
}

impl std::error::Error for FcsInvokeError {}

impl From<ResponseError> for FcsInvokeError {
    fn from(e: ResponseError) -> Self {
        match e {
            ResponseError::Refused(m) => Self::Refused(m),
            ResponseError::Malformed(m) => Self::Malformed(m),
        }
    }
}

/// Prepare a command to run `fcs-dump` with the given subcommand.
///
/// Set `BORZOI_FCS_DUMP` to use an existing executable. Otherwise the
/// first call builds `tools/fcs-dump`. Later calls reuse the DLL after a
/// successful build.
pub fn fcs_dump_command(subcommand: &str) -> Result<Command, FcsInvokeError> {
    if let Some(bin) = std::env::var_os("BORZOI_FCS_DUMP") {
        let mut c = Command::new(bin);
        c.arg(subcommand);
        return Ok(c);
    }

    let mut c = Command::new("dotnet");
    c.arg(ensure_fcs_dump_built()?).arg(subcommand);
    Ok(c)
}

/// Build `fcs-dump` if needed and return the path to its DLL.
fn ensure_fcs_dump_built() -> Result<PathBuf, FcsInvokeError> {
    // Hold the lock across the build. A second build could overwrite
    // dependencies while another thread's child is loading them. Cache
    // only a successful build so a later caller can retry after a failure.
    static BUILT: Mutex<Option<PathBuf>> = Mutex::new(None);
    let mut built = BUILT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(dll) = built.as_ref() {
        return Ok(dll.clone());
    }

    let project = workspace_root().join("tools").join("fcs-dump");
    let mut build = Command::new("dotnet");
    build
        .args(["build", "-c", "Release", "--nologo"])
        .arg(&project);
    let out = BoundedCommand::new(build)
        .timeout(BUILD_TIMEOUT)
        .run()
        .map_err(FcsInvokeError::Harness)?;
    if !out.status.success() {
        return Err(FcsInvokeError::BuildFailed {
            status: out.status,
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(built
        .insert(project.join("bin/Release/net10.0/fcs-dump.dll"))
        .clone())
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/ parent")
        .parent()
        .expect("workspace root parent")
        .to_path_buf()
}

/// Symbols and diagnostics that FCS reported while checking one source file
/// as part of a project.
#[derive(Debug, Clone)]
pub struct FileUses {
    pub path: PathBuf,
    /// Diagnostics that point into this file.
    pub diagnostics: Vec<FcsDiagnostic>,
    pub uses: Vec<ProjectUse>,
    /// Diagnostics that FCS couldn't assign to a file. All files in the
    /// project share this list, so count it only once per project.
    pub in_no_file: Arc<[FcsDiagnostic]>,
}

impl FileUses {
    /// Did FCS report an error in this file or an error with no file?
    pub fn has_error_diagnostics(&self) -> bool {
        self.error_diagnostics().next().is_some() || self.errors_in_no_file().next().is_some()
    }

    /// Errors that FCS located in this file.
    pub fn error_diagnostics(&self) -> impl Iterator<Item = &FcsDiagnostic> {
        errors(&self.diagnostics)
    }

    /// Errors that apply to the project without naming a file.
    pub fn errors_in_no_file(&self) -> impl Iterator<Item = &FcsDiagnostic> {
        errors(&self.in_no_file)
    }
}

fn errors(diagnostics: &[FcsDiagnostic]) -> impl Iterator<Item = &FcsDiagnostic> {
    diagnostics
        .iter()
        .filter(|d| d.severity.eq_ignore_ascii_case("Error"))
}

/// One occurrence of a symbol that FCS found, including occurrences that
/// define a name. The byte range `start..end` refers to the source text
/// of the containing [`FileUses`].
#[derive(Debug, Clone)]
pub struct ProjectUse {
    pub name: String,
    /// The name FCS looks up for a value or member. For example, FCS looks
    /// up the operator `(+)` as `op_Addition`.
    pub logical_name: Option<String>,
    /// The XML documentation ID of a value or member, when available.
    /// For example, `M:System.String.Substring(System.Int32)` identifies
    /// the overload with one argument. Overloads that differ only in their
    /// return type can share an ID.
    pub xml_doc_sig: Option<String>,
    /// The value or field whose type a hover could display.
    pub value: Option<OracleValue>,
    pub start: usize,
    pub end: usize,
    /// Does this occurrence introduce the name?
    pub is_from_definition: bool,
    /// Did FCS create this symbol? For example, FCS may introduce a
    /// parameter called `_arg1` for a function that takes a tuple apart.
    pub is_compiler_generated: bool,
    pub decl: UseDecl,
    /// How FCS classifies the symbol, if known. Possible values are
    /// `member`, `type`, `module`, `namespace`, `unioncase`, `field`,
    /// `activepatterncase` and `genericparameter`.
    pub symbol_kind: Option<String>,
    pub assembly: Option<String>,
    pub full_name: Option<String>,
    /// The enclosing entity of a member, field, union case or nested type,
    /// including each enclosing type's name and generic parameter count.
    pub declaring: Option<DeclaringEntity>,
    /// Number of generic parameters on the entity itself, if known.
    pub generic_arity: Option<usize>,
    /// Does this record describe a constructor call?
    ///
    /// For example, FCS can produce two records for `Foo` in `Foo()`. One
    /// names the type and the other names its constructor. Borzoi resolves
    /// the written name, so we compare the type record and count the other
    /// in [`SkippedUses::shadowed_constructor_use`]. This flag is available
    /// even when FCS supplies no [`Self::declaring`] path.
    pub is_constructor: bool,
}

/// How FCS classifies a value or field and what type it should have in a hover.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OracleValue {
    /// Where the symbol was declared, if known.
    #[serde(rename = "Kind")]
    pub kind: Option<ValueKind>,
    /// The declared type, if FCS could render it. For example, a call
    /// `id 42` can still report the generic type `'a -> 'a` for `id`.
    #[serde(rename = "TypeCanon")]
    pub type_canon: Option<String>,
}

/// Where FCS found the declaration of a value or field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValueKind {
    /// A parameter, a pattern binder or a local `let`.
    Local,
    /// A module-level `let`.
    Module,
    /// A member of a type: a method, property, constructor or event.
    Member,
    /// A record or class field.
    Field,
}

impl ValueKind {
    /// The oracle's own spelling of this kind.
    fn label(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Module => "module",
            Self::Member => "member",
            Self::Field => "field",
        }
    }
}

/// Where FCS found a declaration. For a local declaration we can compare
/// source locations. For other declarations we can still compare names
/// if we know which assembly defines the symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UseDecl {
    /// One of the project's source files declares this symbol.
    InProject(DeclSite),
    /// FCS gave no source location. This includes the special file names
    /// `startup`, `unknown` and `commandLineArgs`. For example, a type from
    /// a referenced assembly can have its declaration at `startup`.
    Unlocated,
    /// FCS named a real file outside this project's compile list. For
    /// example, an F# assembly can retain a path from the machine that
    /// built it, such as the path to `prim-types.fsi` in FSharp.Core.
    OutsideProject(PathBuf),
}

/// FCS's pseudo-file names for a range with no source of its own
/// (`FSharp.Compiler.Text.Range`: `unknownFileName` / `startupFileName` /
/// `commandLineArgsFileName`).
const FCS_PSEUDO_FILES: [&str; 3] = ["unknown", "startup", "commandLineArgs"];

/// The declaration occupies bytes `start..end` in `file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclSite {
    pub file: PathBuf,
    pub start: usize,
    pub end: usize,
}

/// Errors that FCS reported in a single source file. An error in any file
/// prevents the runner from comparing the whole project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FcsErrorFile {
    pub path: PathBuf,
    pub errors: Vec<FcsDiagnostic>,
}

/// How many of an erroring project's diagnostics the skip reason quotes.
/// Bounded because a project missing a reference errors on nearly every line
/// (8473 diagnostics across 113 files, measured on `WoofWare.PawPrint`) and the
/// reason is one line of a report.
const QUOTED_FCS_ERRORS: usize = 3;

/// The longest message body a quote keeps; FS0072's runs past 200 characters of
/// advice that says nothing about *this* project.
const QUOTED_FCS_MESSAGE_CHARS: usize = 110;

/// Explain in one line why FCS couldn't check a project. Pass project-wide
/// errors once in `in_no_file`.
///
/// The report quotes up to three errors. It gives priority to errors with
/// no file, then takes one error per file before quoting a second from
/// any file. It also counts the errors it leaves out.
pub fn fcs_error_skip_reason(error_files: &[FcsErrorFile], in_no_file: &[FcsDiagnostic]) -> String {
    let total: usize = error_files.iter().map(|f| f.errors.len()).sum::<usize>() + in_no_file.len();
    let mut quotes: Vec<String> = in_no_file
        .iter()
        .take(QUOTED_FCS_ERRORS)
        .map(quote_fcs_error_in_no_file)
        .collect();
    // Round-robin over files: rank 0 takes each file's first error, rank 1 its
    // second, and so on.
    let deepest = error_files
        .iter()
        .map(|f| f.errors.len())
        .max()
        .unwrap_or(0);
    'quoting: for rank in 0..deepest {
        for file in error_files {
            if quotes.len() == QUOTED_FCS_ERRORS {
                break 'quoting;
            }
            if let Some(diag) = file.errors.get(rank) {
                quotes.push(quote_fcs_error(&file.path, diag));
            }
        }
    }
    let mut reason = format!(
        "{} files had FCS error diagnostics ({total} errors): {}",
        error_files.len(),
        quotes.join("; ")
    );
    let omitted = total.saturating_sub(quotes.len());
    if omitted > 0 {
        let _ = write!(reason, " (+{omitted} more)");
    }
    reason
}

fn quote_fcs_error(path: &Path, diag: &FcsDiagnostic) -> String {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    format!(
        "{file}:{}:{} FS{:04} {}",
        diag.range.start.line,
        diag.range.start.col,
        diag.error_number,
        quoted_message(diag)
    )
}

fn quote_fcs_error_in_no_file(diag: &FcsDiagnostic) -> String {
    format!(
        "(in no file) FS{:04} {}",
        diag.error_number,
        quoted_message(diag)
    )
}

fn quoted_message(diag: &FcsDiagnostic) -> String {
    let message = diag.message.replace('\n', " ");
    match message.char_indices().nth(QUOTED_FCS_MESSAGE_CHARS) {
        Some((cut, _)) => format!("{}…", &message[..cut]),
        None => message,
    }
}

/// A diagnostic from the FCS project check, with its original source range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FcsDiagnostic {
    pub severity: String,
    pub message: String,
    pub error_number: i32,
    pub range: FcsRange,
}

/// An FCS source range. The end position is exclusive.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FcsRange {
    #[serde(rename = "File")]
    pub file: String,
    #[serde(rename = "Start")]
    pub start: FcsPos,
    #[serde(rename = "End")]
    pub end: FcsPos,
}

/// A position as FCS reports it. Lines start at one. Columns start at zero
/// and count UTF-16 code units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct FcsPos {
    #[serde(rename = "Line")]
    pub line: u32,
    #[serde(rename = "Col")]
    pub col: u32,
}

/// The JSON reply from `fcs-dump uses-project`.
#[derive(Deserialize)]
struct ProjectUsesDump {
    #[serde(rename = "Files")]
    files: Vec<RawFileUses>,
    // Require this field even for an empty list. A missing field could
    // mean the tool silently dropped project-wide errors.
    #[serde(rename = "Diagnostics")]
    diagnostics: Vec<RawDiagnostic>,
}

#[derive(Deserialize)]
struct RawFileUses {
    #[serde(rename = "Path")]
    path: String,
    #[serde(rename = "Diagnostics", default)]
    diagnostics: Vec<RawDiagnostic>,
    #[serde(rename = "Uses")]
    uses: Vec<RawUse>,
}

#[derive(Deserialize)]
struct RawDiagnostic {
    #[serde(rename = "Severity")]
    severity: String,
    #[serde(rename = "Message")]
    message: String,
    #[serde(rename = "ErrorNumber")]
    error_number: i32,
    #[serde(rename = "Range")]
    range: FcsRange,
}

impl RawDiagnostic {
    fn into_fcs(self) -> FcsDiagnostic {
        FcsDiagnostic {
            severity: self.severity,
            message: self.message,
            error_number: self.error_number,
            range: self.range,
        }
    }
}

#[derive(Deserialize)]
struct RawUse {
    #[serde(rename = "SymbolName")]
    symbol_name: String,
    #[serde(rename = "LogicalName", default)]
    logical_name: Option<String>,
    #[serde(rename = "XmlDocSig", default)]
    xml_doc_sig: Option<String>,
    #[serde(rename = "Range")]
    range: FcsRange,
    #[serde(rename = "IsFromDefinition")]
    is_from_definition: bool,
    #[serde(rename = "DeclRange")]
    decl_range: Option<FcsRange>,
    #[serde(rename = "Assembly", default)]
    assembly: Option<String>,
    #[serde(rename = "FullName", default)]
    full_name: Option<String>,
    #[serde(rename = "GenericArity", default)]
    generic_arity: Option<usize>,
    #[serde(rename = "DeclaringPath", default)]
    declaring_path: Option<Vec<RawDeclaringSegment>>,
    #[serde(rename = "DeclaringNamespace", default)]
    declaring_namespace: Option<String>,
    // `Option` although the oracle always emits a boolean: a `null` here would
    // fail the whole dump's parse and skip the project, and "unknown" is worth
    // no more than "not a constructor" — both decline the composition.
    #[serde(rename = "IsConstructor", default)]
    is_constructor: Option<bool>,
    #[serde(rename = "IsCompilerGenerated", default)]
    is_compiler_generated: Option<bool>,
    #[serde(rename = "SymbolKind", default)]
    symbol_kind: Option<String>,
    #[serde(rename = "Value", default)]
    value: Option<OracleValue>,
}

#[derive(Deserialize)]
struct RawDeclaringSegment {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Arity")]
    arity: usize,
}

/// Decode the JSON from [`UsesProjectOracle::uses_project`] and convert
/// symbol ranges to byte offsets in `sources`.
///
/// Supply the full paths and the same text FCS checked. For example, if
/// both `App` and `Tests` contain a `Program.fs`, the full paths identify
/// which file each use belongs to. An unknown source file is an error.
/// An external declaration is valid and becomes [`UseDecl::OutsideProject`]
/// when FCS gives its path.
pub fn parse_project_uses(
    json: &str,
    sources: &[(PathBuf, Arc<str>)],
) -> Result<Vec<FileUses>, ParseProjectUsesError> {
    let dump: ProjectUsesDump = serde_json::from_str(json).map_err(ParseProjectUsesError::Json)?;
    let by_path: HashMap<PathBuf, (&Path, &str)> = sources
        .iter()
        .map(|(p, src)| (path_key(p), (p.as_path(), src.as_ref())))
        .collect();
    let lookup = |fcs_path: &str| -> Option<(&Path, &str)> {
        by_path.get(&path_key(Path::new(fcs_path))).copied()
    };

    let in_no_file: Arc<[FcsDiagnostic]> = dump
        .diagnostics
        .into_iter()
        .map(RawDiagnostic::into_fcs)
        .collect();
    dump.files
        .into_iter()
        .map(|f| {
            let (path, src) = lookup(&f.path)
                .ok_or_else(|| ParseProjectUsesError::UnknownFile(PathBuf::from(&f.path)))?;
            let idx = LineIndex::new(src);
            let diagnostics = f
                .diagnostics
                .into_iter()
                .map(RawDiagnostic::into_fcs)
                .collect();
            let uses = f
                .uses
                .into_iter()
                .map(|u| {
                    let decl = match u.decl_range {
                        None => UseDecl::Unlocated,
                        Some(d) if FCS_PSEUDO_FILES.contains(&d.file.as_str()) => {
                            UseDecl::Unlocated
                        }
                        Some(d) => match lookup(&d.file) {
                            Some((dpath, dsrc)) => {
                                let didx = LineIndex::new(dsrc);
                                UseDecl::InProject(DeclSite {
                                    file: dpath.to_path_buf(),
                                    start: didx.offset(d.start.line, d.start.col),
                                    end: didx.offset(d.end.line, d.end.col),
                                })
                            }
                            // Not a file we loaded, so its line/col cannot be
                            // turned into an offset — and must not be, since
                            // indexing our own source at them would invent a
                            // declaration site.
                            None => UseDecl::OutsideProject(PathBuf::from(&d.file)),
                        },
                    };
                    Ok(ProjectUse {
                        name: u.symbol_name,
                        logical_name: u.logical_name,
                        xml_doc_sig: u.xml_doc_sig.filter(|s| !s.is_empty()),
                        value: u.value,
                        start: idx.offset(u.range.start.line, u.range.start.col),
                        end: idx.offset(u.range.end.line, u.range.end.col),
                        is_from_definition: u.is_from_definition,
                        is_compiler_generated: u.is_compiler_generated.unwrap_or(false),
                        symbol_kind: u.symbol_kind,
                        decl,
                        assembly: u.assembly,
                        full_name: u.full_name,
                        generic_arity: u.generic_arity,
                        is_constructor: u.is_constructor.unwrap_or(false),
                        declaring: match u.declaring_path {
                            Some(path) if !path.is_empty() => Some(DeclaringEntity {
                                // Absent is the **root** namespace, which the
                                // oracle reports as such rather than as the
                                // string `global` — a namespace can be called
                                // that, and the two are different places.
                                namespace: u
                                    .declaring_namespace
                                    .iter()
                                    .flat_map(|namespace| namespace.split('.'))
                                    .map(str::to_string)
                                    .collect(),
                                path: path
                                    .into_iter()
                                    .map(|segment| (segment.name, segment.arity))
                                    .collect(),
                                is_constructor: u.is_constructor.unwrap_or(false),
                            }),
                            Some(_) | None => None,
                        },
                    })
                })
                .collect::<Result<Vec<_>, ParseProjectUsesError>>()?;
            Ok(FileUses {
                in_no_file: Arc::clone(&in_no_file),
                path: path.to_path_buf(),
                diagnostics,
                uses,
            })
        })
        .collect()
}

/// Why the FCS reply couldn't be matched to the loaded sources.
#[derive(Debug)]
pub enum ParseProjectUsesError {
    Json(serde_json::Error),
    UnknownFile(PathBuf),
}

impl fmt::Display for ParseProjectUsesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(e) => write!(f, "invalid fcs-dump uses-project JSON: {e}"),
            Self::UnknownFile(p) => write!(
                f,
                "FCS reported a file outside the loaded project: {}",
                p.display()
            ),
        }
    }
}

impl std::error::Error for ParseProjectUsesError {}

fn path_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Write one JSON object followed by a newline, replacing any previous
/// contents of `path`.
pub fn write_json_report_line(path: &Path, summary: &CorpusSummary) -> std::io::Result<()> {
    let line = summary
        .render_json_report_line()
        .map_err(std::io::Error::other)?;
    std::fs::write(path, line)
}

/// Why Borzoi left names unresolved.
///
/// Sometimes the resolver records which check stopped it and where it was
/// looking, such as in an explicitly opened module. These cases count
/// towards [`Self::attributed`]. For the rest, we try to recognise the
/// surrounding syntax. For example, a use might be a member access on a
/// value. Any cases we still can't explain count towards [`Self::unexplained`].
///
/// The count tables include zeroes so you can compare the same categories
/// across runs.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct DeclineCensus {
    by_cause: BTreeMap<&'static str, usize>,
    by_tier: BTreeMap<&'static str, usize>,
    by_pair: BTreeMap<&'static str, BTreeMap<&'static str, usize>>,
    by_shape: BTreeMap<&'static str, usize>,
    /// How often the resolver left no record of which check stopped it.
    /// This includes both recognised syntax and [`Self::unexplained`] cases.
    pub unattributed: usize,
    /// How often the resolver identified the check that stopped it.
    pub attributed: usize,
    /// How often neither a recorded check nor the syntax explained the result.
    pub unexplained: usize,
}

impl DeclineCensus {
    /// Count one use for which Borzoi gave no answer.
    pub fn observe(&mut self, cause: DeferralCause) {
        match cause {
            DeferralCause::Guard(site) => {
                self.attributed += 1;
                *self.by_cause.entry(site.cause.label()).or_default() += 1;
                *self.by_tier.entry(site.tier.label()).or_default() += 1;
                *self
                    .by_pair
                    .entry(site.cause.label())
                    .or_default()
                    .entry(site.tier.label())
                    .or_default() += 1;
            }
            DeferralCause::Shape(shape) => {
                self.unattributed += 1;
                *self.by_shape.entry(shape.label()).or_default() += 1;
            }
            DeferralCause::Unexplained => {
                self.unattributed += 1;
                self.unexplained += 1;
            }
        }
    }

    /// Count uses with no recorded cause by the syntax we recognised.
    pub fn shapes(&self) -> BTreeMap<&'static str, usize> {
        DeferralShape::ALL
            .iter()
            .map(|s| {
                (
                    s.label(),
                    self.by_shape.get(s.label()).copied().unwrap_or(0),
                )
            })
            .collect()
    }

    fn add_assign(&mut self, other: &DeclineCensus) {
        for (k, v) in &other.by_cause {
            *self.by_cause.entry(k).or_default() += v;
        }
        for (k, v) in &other.by_tier {
            *self.by_tier.entry(k).or_default() += v;
        }
        for (cause, tiers) in &other.by_pair {
            let into = self.by_pair.entry(cause).or_default();
            for (tier, v) in tiers {
                *into.entry(tier).or_default() += v;
            }
        }
        for (k, v) in &other.by_shape {
            *self.by_shape.entry(k).or_default() += v;
        }
        self.unattributed += other.unattributed;
        self.attributed += other.attributed;
        self.unexplained += other.unexplained;
    }

    /// Count uses by the reason the resolver gave for stopping.
    pub fn causes(&self) -> BTreeMap<&'static str, usize> {
        DeclineCause::ALL
            .iter()
            .map(|c| {
                (
                    c.label(),
                    self.by_cause.get(c.label()).copied().unwrap_or(0),
                )
            })
            .collect()
    }

    /// Count uses by where the resolver stopped looking for a declaration.
    pub fn tiers(&self) -> BTreeMap<&'static str, usize> {
        ContributorKind::ALL
            .iter()
            .map(|t| (t.label(), self.by_tier.get(t.label()).copied().unwrap_or(0)))
            .collect()
    }

    /// Look up the count for a reason and a search tier, in that order.
    ///
    /// For example, suppose two checks each stop one lookup. One stops a
    /// search in an opened module and the other stops a search in the
    /// enclosing namespace. If they swap places, the totals by reason and
    /// by tier stay the same. This table shows the change.
    pub fn pairs(&self) -> BTreeMap<&'static str, BTreeMap<&'static str, usize>> {
        // Include every pair. The cause alone doesn't determine which
        // tiers are possible. For example, a caller can reject a successful
        // lookup and attach the winning tier to a new reason for declining.
        // A second list of possible pairs could silently hide new results.
        DeclineCause::ALL
            .iter()
            .map(|c| {
                let tiers = ContributorKind::ALL
                    .iter()
                    .map(|t| {
                        (
                            t.label(),
                            self.by_pair
                                .get(c.label())
                                .and_then(|tiers| tiers.get(t.label()))
                                .copied()
                                .unwrap_or(0),
                        )
                    })
                    .collect();
                (c.label(), tiers)
            })
            .collect()
    }
}

/// How often type inference finished for module-level bindings, and what
/// prevented it from finishing. The text report includes these counts.
/// They don't affect whether a run passes.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InferenceCensus {
    /// Number of module-level bindings examined.
    pub bindings: usize,
    /// Bindings for which inference finished.
    pub complete: usize,
    /// For each reason, how many bindings had only that reason.
    pub only: BTreeMap<String, usize>,
    /// For each reason, how many bindings had that reason at least once,
    /// including bindings with other reasons.
    pub present: BTreeMap<String, usize>,
}

impl InferenceCensus {
    /// Add all the bindings examined in one file.
    pub fn record(&mut self, inferred: &InferredFile) {
        for reasons in inferred.incompleteness() {
            self.bindings += 1;
            let distinct: BTreeSet<String> = reasons.iter().map(|r| format!("{r:?}")).collect();
            match distinct.len() {
                0 => self.complete += 1,
                1 => {
                    let only = distinct.iter().next().expect("one reason").clone();
                    *self.only.entry(only).or_default() += 1;
                }
                _ => {}
            }
            for reason in distinct {
                *self.present.entry(reason).or_default() += 1;
            }
        }
    }

    /// Add the counts from another set of files.
    pub fn add_assign(&mut self, other: &InferenceCensus) {
        self.bindings += other.bindings;
        self.complete += other.complete;
        for (k, v) in &other.only {
            *self.only.entry(k.clone()).or_default() += v;
        }
        for (k, v) in &other.present {
            *self.present.entry(k.clone()).or_default() += v;
        }
    }

    /// List the reasons for incomplete inference, starting with the one
    /// that most often explains an incomplete binding on its own.
    pub fn render_text(&self, label: &str) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        writeln!(
            out,
            "project-corpus-diff inference census ({label}): {} of {} bindings complete",
            self.complete, self.bindings
        )
        .expect("write String");
        let mut rows: Vec<(&String, usize, usize)> = self
            .present
            .iter()
            .map(|(k, &present)| (k, self.only.get(k).copied().unwrap_or(0), present))
            .collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(b.0)));
        for (reason, only, present) in rows {
            writeln!(
                out,
                "project-corpus-diff inference census ({label}):   {reason}: sole reason for {only} bindings, present in {present} overall"
            )
            .expect("write String");
        }
        out
    }
}

/// How Borzoi's answers compare with FCS's for one project.
///
/// For each use we can check, Borzoi can find the same declaration
/// (a match), find a different one (a divergence), or give no answer
/// (a deferral). Counts with the `assembly_` prefix concern declarations
/// in referenced assemblies. The reverse check looks for answers Borzoi
/// gave that FCS couldn't confirm.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// Type inference results when each file can use earlier files in the project.
    pub inference_census: InferenceCensus,
    /// Type inference results when we check each file in isolation.
    pub inference_census_per_file: InferenceCensus,
    pub files_compared: usize,
    pub uses_reported: usize,
    pub uses_considered: usize,
    pub assembly_uses_considered: usize,
    pub matches: usize,
    pub assembly_matches: usize,
    pub deferrals: usize,
    pub assembly_deferrals: usize,
    /// Why Borzoi gave no answer for declarations in this project.
    pub project_decline_census: DeclineCensus,
    /// Why Borzoi gave no answer for declarations in referenced assemblies.
    pub assembly_decline_census: DeclineCensus,
    /// How many answers came from attribute resolution. For example, the
    /// server can resolve `[<Obsolete>]` even if ordinary name lookup
    /// doesn't find `Obsolete`.
    pub attribute_commits_compared: usize,
    /// How many answers came from type inference identifying a member,
    /// such as a property of a value whose type Borzoi inferred.
    pub member_commits_compared: usize,
    pub skipped_uses: SkippedUses,
    /// Definitions that Borzoi found at positions where FCS reported
    /// nothing. A missing definition alone doesn't count as a disagreement.
    pub unoracled_definitions: usize,
    /// Repeated bindings in an or-pattern that FCS didn't report. For
    /// example, in `| A _n | B _n -> _n`, both alternatives bind the same
    /// name. Borzoi treats the second `_n` as a use of the first, but FCS
    /// can omit it because the name starts with an underscore.
    pub unoracled_or_pattern_aliases: usize,
    /// Names that FCS saw being introduced where Borzoi neither recorded
    /// a binding nor explicitly declined to handle one. Each has its own
    /// [`ItemOutcome::UnmodelledBinder`] entry in addition to the definition.
    pub unmodelled_binders: Vec<UnmodelledBinderSite>,
    pub divergences: Vec<Divergence>,
    pub assembly_divergences: Vec<AssemblyDivergence>,
    pub reverse_divergences: Vec<ReverseDivergence>,
    pub fcs_error_files: Vec<FcsErrorFile>,
    /// Project-wide errors from FCS, counted once. Any error prevents a
    /// comparison, even if it has no source location.
    pub fcs_errors_in_no_file: Vec<FcsDiagnostic>,
    /// Files we checked against FCS. [`Self::files_compared`] counts them.
    pub compared_files: Vec<ComparedFile>,
    /// Individual results in the order the runner recorded them.
    pub ledger: Vec<LedgerItem>,
}

/// A declaration FCS recognised that Borzoi didn't account for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmodelledBinderSite {
    pub file: PathBuf,
    pub binder: UnmodelledBinder,
}

/// How many records FCS reported for one file. Each record must have
/// exactly one corresponding outcome in the comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedFile {
    /// Path as it appears in the loaded project.
    pub path: PathBuf,
    /// All FCS records for this file, including definitions.
    pub records: usize,
    /// How many of those records introduce a name.
    pub definitions: usize,
}

impl Comparison {
    /// Count this result and add it to the list used to build the manifest.
    fn record(&mut self, item: LedgerItem) {
        match item.outcome {
            ItemOutcome::Match(Graded::Project, _) => self.matches += 1,
            ItemOutcome::Match(Graded::Assembly, _) => self.assembly_matches += 1,
            ItemOutcome::Deferral { graded, cause, .. } => match graded {
                Graded::Project => {
                    self.deferrals += 1;
                    self.project_decline_census.observe(cause);
                }
                Graded::Assembly => {
                    self.assembly_deferrals += 1;
                    self.assembly_decline_census.observe(cause);
                }
            },
            // Counted by the detailed lists' lengths.
            ItemOutcome::Divergence(_) | ItemOutcome::ReverseDivergence => {}
            ItemOutcome::SetAside(kind) => {
                let skipped = &mut self.skipped_uses;
                *match kind {
                    SetAside::Definition => &mut skipped.definitions,
                    SetAside::ZeroWidth => &mut skipped.zero_width,
                    SetAside::CompilerGenerated => &mut skipped.compiler_generated,
                    SetAside::NonProjectDeclaration => &mut skipped.non_project_declarations,
                    SetAside::OutOfProjectDeclaration => &mut skipped.out_of_project_declarations,
                    SetAside::NoOracleDeclaration => &mut skipped.no_oracle_declaration,
                    SetAside::AmbiguousOracleRange => &mut skipped.ambiguous_oracle_range,
                    SetAside::ShadowedConstructorUse => &mut skipped.shadowed_constructor_use,
                } += 1;
            }
            ItemOutcome::UnoracledDefinition => self.unoracled_definitions += 1,
            ItemOutcome::UnoracledOrPatternAlias => self.unoracled_or_pattern_aliases += 1,
            // Counted by the detailed list's length.
            ItemOutcome::UnmodelledBinder(_) => {}
        }
        if let ItemOutcome::Match(graded, _)
        | ItemOutcome::Deferral { graded, .. }
        | ItemOutcome::Divergence(graded) = item.outcome
        {
            match graded {
                Graded::Project => self.uses_considered += 1,
                Graded::Assembly => self.assembly_uses_considered += 1,
            }
        }
        self.ledger.push(item);
    }

    /// Count answers that came from attribute resolution or type inference.
    fn observe_surface(&mut self, served: ServedAnswer) {
        // Checking only the main resolver would turn these answers into
        // apparent deferrals. The divergence count could stay at zero even
        // if the server gave the wrong answer for every attribute.
        match served {
            ServedAnswer::Committed(_, AnswerSurface::Attribute) => {
                self.attribute_commits_compared += 1;
            }
            ServedAnswer::Committed(_, AnswerSurface::Member) => {
                self.member_commits_compared += 1;
            }
            ServedAnswer::Committed(_, AnswerSurface::Resolver)
            | ServedAnswer::Declined(_)
            | ServedAnswer::Contested => {}
        }
    }
}

/// Counts of FCS records we couldn't use to check a Borzoi answer.
/// Each record counts towards exactly one reason.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedUses {
    pub definitions: usize,
    /// Records with no source text to put the cursor on.
    pub zero_width: usize,
    /// Symbols introduced by the compiler. For example, a parameter called
    /// `_arg1` can cover the same text as the pattern the author wrote.
    pub compiler_generated: usize,
    /// FCS gave no source location and only part of the symbol's identity
    /// in a referenced assembly. We need both the assembly and the full name.
    pub non_project_declarations: usize,
    /// FCS named a source file outside the project and gave too little
    /// information to identify the symbol in an assembly.
    pub out_of_project_declarations: usize,
    /// FCS gave no location, assembly or full name for the declaration.
    pub no_oracle_declaration: usize,
    /// Positions where more than one FCS record could answer the same
    /// question. For example, an attribute name in `[<Alias>]` can refer
    /// to both a type abbreviation and the type it abbreviates.
    ///
    /// Overlapping ranges can also make a cursor position ambiguous. In
    /// `counts.[line]`, the closing bracket ends the indexer expression
    /// and sits immediately after `line`. The server can consider either
    /// record at that position.
    pub ambiguous_oracle_range: usize,
    /// Constructor calls where a separate record names the type at the same
    /// position. We check the name. See [`ProjectUse::is_constructor`].
    pub shadowed_constructor_use: usize,
}

impl SkippedUses {
    /// Number of records skipped across all reasons.
    pub fn total(&self) -> usize {
        self.definitions
            + self.zero_width
            + self.compiler_generated
            + self.non_project_declarations
            + self.out_of_project_declarations
            + self.no_oracle_declaration
            + self.ambiguous_oracle_range
            + self.shadowed_constructor_use
    }

    fn add_assign(&mut self, other: &Self) {
        self.definitions += other.definitions;
        self.zero_width += other.zero_width;
        self.compiler_generated += other.compiler_generated;
        self.non_project_declarations += other.non_project_declarations;
        self.out_of_project_declarations += other.out_of_project_declarations;
        self.no_oracle_declaration += other.no_oracle_declaration;
        self.ambiguous_oracle_range += other.ambiguous_oracle_range;
        self.shadowed_constructor_use += other.shadowed_constructor_use;
    }
}

/// One result in the comparison. The report counts these results and
/// [`manifest::project_corpus_manifest`] records them by file and position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerItem {
    /// Source path as it appears in the loaded project.
    pub file: PathBuf,
    /// Start and exclusive end of the occurrence, in bytes.
    pub range: (usize, usize),
    /// The name FCS reported, or the source text if the reverse check
    /// started from a Borzoi answer.
    pub name: String,
    pub outcome: ItemOutcome,
}

/// How we checked a symbol. For a project declaration we compare source
/// locations. For an assembly declaration we compare symbol identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Graded {
    Project,
    Assembly,
}

/// What the server recorded when it gave no answer at the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServedDecline {
    /// No entry covered this position.
    Unrecorded,
    Unresolved,
    Deferred(DeferredReason),
}

/// Why we skipped an FCS record. See [`SkippedUses`] for examples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SetAside {
    Definition,
    ZeroWidth,
    CompilerGenerated,
    NonProjectDeclaration,
    OutOfProjectDeclaration,
    NoOracleDeclaration,
    AmbiguousOracleRange,
    ShadowedConstructorUse,
}

/// The result for one occurrence, including any reason we couldn't compare it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemOutcome {
    /// Borzoi and FCS identified the same declaration.
    Match(Graded, AnswerSurface),
    /// Borzoi gave no answer. `served` describes what the server recorded
    /// and `cause` gives the reason, if we could identify one.
    Deferral {
        graded: Graded,
        served: ServedDecline,
        cause: DeferralCause,
    },
    /// Borzoi and FCS identified different declarations. See
    /// [`Comparison::divergences`] and [`Comparison::assembly_divergences`].
    Divergence(Graded),
    SetAside(SetAside),
    /// Borzoi found a definition where FCS reported nothing.
    UnoracledDefinition,
    /// FCS omitted a repeated binding in an or-pattern.
    /// See [`Comparison::unoracled_or_pattern_aliases`].
    UnoracledOrPatternAlias,
    /// Borzoi didn't account for a name that FCS saw being introduced.
    /// We record this separately from the definition itself.
    UnmodelledBinder(OracleBinderClass),
    /// No FCS record confirmed Borzoi's answer.
    /// See [`Comparison::reverse_divergences`].
    ReverseDivergence,
}

/// A project we visited but couldn't compare, and the reason we skipped it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CorpusSkip {
    pub project: PathBuf,
    pub reason: String,
}

/// What we found when looking for a project's restored dependencies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectAssetsObservation {
    pub project: PathBuf,
    pub status: ProjectAssetsStatus,
}

/// Totals for a run across projects.
///
/// Suppose we visit two projects. One fails to load. In the other, Borzoi
/// agrees with FCS on three uses and gives no answer on a fourth. Coverage
/// is 75% even though we skipped half the projects. There's no disagreement
/// in the answers we could check.
///
/// ```
/// use borzoi_corpus_diff::{Comparison, CorpusSummary};
///
/// let mut summary = CorpusSummary::new(2);
/// summary.record_project_visited();
/// summary.record_skip("App.fsproj", "project evaluation failed");
/// summary.record_project_visited();
/// summary.record_comparison(&Comparison {
///     files_compared: 1,
///     uses_reported: 4,
///     uses_considered: 4,
///     matches: 3,
///     deferrals: 1,
///     ..Comparison::default()
/// });
///
/// assert_eq!(summary.skipped_projects_percent_string(), "50.00");
/// assert_eq!(summary.coverage_percent_string(), "75.00");
/// assert_eq!(summary.total_divergences(), 0);
/// ```
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct CorpusSummary {
    pub build_properties: BTreeMap<String, String>,
    pub projects_discovered: usize,
    pub projects_visited: usize,
    pub comparable_projects: usize,
    pub skipped_projects: Vec<CorpusSkip>,
    pub skipped_by_reason: BTreeMap<String, usize>,
    pub project_assets: Vec<ProjectAssetsObservation>,
    pub project_assets_by_status: BTreeMap<ProjectAssetsStatusKind, usize>,
    pub project_discovery_errors: Vec<ProjectDiscoveryError>,
    pub project_discovery_errors_by_operation: BTreeMap<ProjectDiscoveryOperation, usize>,
    pub files_compared: usize,
    pub fcs_uses_reported: usize,
    pub project_uses_considered: usize,
    pub assembly_uses_considered: usize,
    pub project_matches: usize,
    pub assembly_matches: usize,
    pub project_deferrals: usize,
    pub assembly_deferrals: usize,
    /// Why Borzoi gave no answer for names declared in these projects.
    pub project_decline_census: DeclineCensus,
    /// Why Borzoi gave no answer for names declared in referenced assemblies.
    pub assembly_decline_census: DeclineCensus,
    /// Aggregate of [`Comparison::attribute_commits_compared`].
    pub attribute_commits_compared: usize,
    /// Aggregate of [`Comparison::member_commits_compared`].
    pub member_commits_compared: usize,
    pub skipped_uses: SkippedUses,
    /// Aggregate of [`Comparison::unoracled_definitions`].
    pub unoracled_definitions: usize,
    /// Aggregate of [`Comparison::unoracled_or_pattern_aliases`].
    pub unoracled_or_pattern_aliases: usize,
    /// Aggregate of [`Comparison::unmodelled_binders`].
    pub unmodelled_binders: usize,
    pub project_divergences: usize,
    pub assembly_divergences: usize,
    pub reverse_divergences: usize,
    /// Which types the server displayed on hover in the original files.
    pub hover_types: handler_diff::HoverTypeCensus,
    /// Inference across files in compilation order. Only the text report includes this.
    #[serde(skip)]
    pub inference_census: InferenceCensus,
    /// Inference for each file in isolation. Only the text report includes this.
    #[serde(skip)]
    pub inference_census_per_file: InferenceCensus,
}

impl CorpusSummary {
    /// Count the hover results for the original files. The checks on the
    /// modified copies repeat many of the same requests, so we exclude them.
    pub fn record_hover_types(&mut self, handlers: &handler_diff::HandlerReport) {
        for probe in &handlers.probes {
            if let (handler_diff::Variant::Plain, Some(grade)) = (probe.variant, probe.hover_type) {
                self.hover_types.record(grade);
            }
        }
    }

    /// Start a report with the number of candidate projects before sampling.
    pub fn new(projects_discovered: usize) -> Self {
        Self {
            projects_discovered,
            ..Self::default()
        }
    }

    /// Start a report that also records the MSBuild properties used for this run.
    pub fn new_with_build_properties(
        projects_discovered: usize,
        build_properties: &HashMap<String, String>,
    ) -> Self {
        Self {
            projects_discovered,
            build_properties: build_properties
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
            ..Self::default()
        }
    }

    /// Count a project selected for this run. Call this once per project,
    /// even if you later skip it.
    pub fn record_project_visited(&mut self) {
        self.projects_visited += 1;
    }

    /// Record why a project we visited couldn't be compared.
    pub fn record_skip(&mut self, project: impl Into<PathBuf>, reason: impl Into<String>) {
        let reason = reason.into();
        *self.skipped_by_reason.entry(reason.clone()).or_default() += 1;
        self.skipped_projects.push(CorpusSkip {
            project: project.into(),
            reason,
        });
    }

    /// Record whether we could read the project's restored dependencies.
    pub fn record_project_assets(
        &mut self,
        project: impl Into<PathBuf>,
        status: ProjectAssetsStatus,
    ) {
        *self
            .project_assets_by_status
            .entry(status.kind())
            .or_default() += 1;
        self.project_assets.push(ProjectAssetsObservation {
            project: project.into(),
            status,
        });
    }

    /// List the errors encountered while finding projects and count them
    /// by the operation that failed.
    pub fn record_project_discovery_errors(
        &mut self,
        errors: impl IntoIterator<Item = ProjectDiscoveryError>,
    ) {
        for error in errors {
            *self
                .project_discovery_errors_by_operation
                .entry(error.operation)
                .or_default() += 1;
            self.project_discovery_errors.push(error);
        }
    }

    /// Add one comparable project's results. Use [`Self::record_skip`]
    /// instead if FCS reported errors.
    pub fn record_comparison(&mut self, comparison: &Comparison) {
        self.comparable_projects += 1;
        self.files_compared += comparison.files_compared;
        self.fcs_uses_reported += comparison.uses_reported;
        self.project_uses_considered += comparison.uses_considered;
        self.assembly_uses_considered += comparison.assembly_uses_considered;
        self.project_matches += comparison.matches;
        self.assembly_matches += comparison.assembly_matches;
        self.project_deferrals += comparison.deferrals;
        self.assembly_deferrals += comparison.assembly_deferrals;
        self.project_decline_census
            .add_assign(&comparison.project_decline_census);
        self.assembly_decline_census
            .add_assign(&comparison.assembly_decline_census);
        self.attribute_commits_compared += comparison.attribute_commits_compared;
        self.member_commits_compared += comparison.member_commits_compared;
        self.skipped_uses.add_assign(&comparison.skipped_uses);
        self.project_divergences += comparison.divergences.len();
        self.assembly_divergences += comparison.assembly_divergences.len();
        self.reverse_divergences += comparison.reverse_divergences.len();
        self.unoracled_definitions += comparison.unoracled_definitions;
        self.unoracled_or_pattern_aliases += comparison.unoracled_or_pattern_aliases;
        self.unmodelled_binders += comparison.unmodelled_binders.len();
        self.inference_census
            .add_assign(&comparison.inference_census);
        self.inference_census_per_file
            .add_assign(&comparison.inference_census_per_file);
    }

    /// Uses we could check against a declaration in a project or assembly.
    pub fn total_uses_considered(&self) -> usize {
        self.project_uses_considered + self.assembly_uses_considered
    }

    /// Uses for which Borzoi and FCS identified the same declaration.
    pub fn total_matches(&self) -> usize {
        self.project_matches + self.assembly_matches
    }

    /// Uses we could check but for which Borzoi gave no answer.
    pub fn total_deferrals(&self) -> usize {
        self.project_deferrals + self.assembly_deferrals
    }

    /// Disagreements about project or assembly declarations, plus answers
    /// from Borzoi that failed the reverse check.
    pub fn total_divergences(&self) -> usize {
        self.project_divergences + self.assembly_divergences + self.reverse_divergences
    }

    /// Percentage of visited projects we skipped, rounded to the nearest
    /// hundredth of a percent. Returns `None` if we visited no projects.
    pub fn skipped_projects_basis_points(&self) -> Option<u64> {
        if self.projects_visited == 0 {
            return None;
        }
        Some(ratio_basis_points(
            self.skipped_projects.len(),
            self.projects_visited,
        ))
    }

    /// Skip rate without the percent sign, or `"n/a"` if we visited no projects.
    pub fn skipped_projects_percent_string(&self) -> String {
        match self.skipped_projects_basis_points() {
            Some(points) => format_basis_points(points),
            None => "n/a".to_string(),
        }
    }

    /// Matches as a share of all uses we could check, rounded to the nearest
    /// hundredth of a percent. Returns `None` if we could check no uses.
    pub fn coverage_basis_points(&self) -> Option<u64> {
        let considered = self.total_uses_considered();
        if considered == 0 {
            return None;
        }
        Some(ratio_basis_points(self.total_matches(), considered))
    }

    /// Coverage without the percent sign, or `"n/a"` if we could check no uses.
    pub fn coverage_percent_string(&self) -> String {
        match self.coverage_basis_points() {
            Some(points) => format_basis_points(points),
            None => "n/a".to_string(),
        }
    }

    /// Did we compare at least one project and stay within the divergence
    /// limit? Use [`check_project_corpus_run`] to check all the run's requirements.
    pub fn passes_soundness_gate(&self, max_divergences: usize) -> bool {
        self.comparable_projects > 0 && self.total_divergences() <= max_divergences
    }

    /// Format the totals, skipped projects and discovery errors for a terminal.
    pub fn render_text_report(&self) -> String {
        let percentage = |points: Option<u64>| match points {
            Some(n) => format!("{}%", format_basis_points(n)),
            None => "n/a".to_string(),
        };
        let mut out = String::new();
        writeln!(
            out,
            "project-corpus-diff: {} discovered | {} visited | {} comparable | {} skipped | {} discovery errors",
            self.projects_discovered,
            self.projects_visited,
            self.comparable_projects,
            self.skipped_projects.len(),
            self.project_discovery_errors.len()
        )
        .expect("write String");
        writeln!(
            out,
            "project-corpus-diff skipped project rate: {}",
            percentage(self.skipped_projects_basis_points())
        )
        .expect("write String");
        writeln!(
            out,
            "project-corpus-diff uses: {} reported by FCS | {} checked in projects | {} checked in assemblies | coverage {}",
            self.fcs_uses_reported,
            self.project_uses_considered,
            self.assembly_uses_considered,
            percentage(self.coverage_basis_points())
        )
        .expect("write String");
        writeln!(
            out,
            "project-corpus-diff matches: {} project | {} assembly | {} total",
            self.project_matches,
            self.assembly_matches,
            self.total_matches()
        )
        .expect("write String");
        writeln!(
            out,
            "project-corpus-diff additional answers checked: attribute lookup {} | members identified by type inference {}",
            self.attribute_commits_compared, self.member_commits_compared
        )
        .expect("write String");
        writeln!(
            out,
            "project-corpus-diff deferrals: {} project | {} assembly | {} total",
            self.project_deferrals,
            self.assembly_deferrals,
            self.total_deferrals()
        )
        .expect("write String");
        for (which, census) in [
            ("project", &self.project_decline_census),
            ("assembly", &self.assembly_decline_census),
        ] {
            let nonzero = |m: BTreeMap<&'static str, usize>| {
                let counts = m
                    .iter()
                    .filter(|(_, n)| **n > 0)
                    .map(|(k, n)| format!("{k}={n}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                if counts.is_empty() {
                    "none".to_owned()
                } else {
                    counts
                }
            };
            writeln!(
                out,
                "project-corpus-diff {which} declines: {} with a recorded reason | {} without one ({} unexplained) | reasons {} | search tiers {} | syntax {}",
                census.attributed,
                census.unattributed,
                census.unexplained,
                nonzero(census.causes()),
                nonzero(census.tiers()),
                nonzero(census.shapes()),
            )
            .expect("write String");
        }
        writeln!(
            out,
            "project-corpus-diff divergences: {} project | {} assembly | {} reverse | {} total",
            self.project_divergences,
            self.assembly_divergences,
            self.reverse_divergences,
            self.total_divergences()
        )
        .expect("write String");
        writeln!(
            out,
            "project-corpus-diff skipped uses: {} definitions | {} empty ranges | {} compiler-generated | \
             {} missing an assembly or symbol name | {} declarations outside the project | {} missing declarations | \
             {} ambiguous FCS ranges | {} constructor records with a separate type record | {} total\n\
             project-corpus-diff bindings missing from FCS records: {} definitions | {} repeated names in or-patterns\n\
             project-corpus-diff FCS bindings Borzoi did not recognise: {}",
            self.skipped_uses.definitions,
            self.skipped_uses.zero_width,
            self.skipped_uses.compiler_generated,
            self.skipped_uses.non_project_declarations,
            self.skipped_uses.out_of_project_declarations,
            self.skipped_uses.no_oracle_declaration,
            self.skipped_uses.ambiguous_oracle_range,
            self.skipped_uses.shadowed_constructor_use,
            self.skipped_uses.total(),
            self.unoracled_definitions,
            self.unoracled_or_pattern_aliases,
            self.unmodelled_binders
        )
        .expect("write String");
        out.push_str(&self.hover_types.render_text());
        out.push_str(
            &self
                .inference_census
                .render_text("files in compilation order"),
        );
        out.push_str(
            &self
                .inference_census_per_file
                .render_text("each file alone"),
        );
        if !self.build_properties.is_empty() {
            let properties = self
                .build_properties
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join("; ");
            writeln!(out, "project-corpus-diff MSBuild properties: {properties}")
                .expect("write String");
        }
        if !self.skipped_by_reason.is_empty() {
            writeln!(out, "project-corpus-diff skipped projects by reason:").expect("write String");
            for (reason, count) in &self.skipped_by_reason {
                writeln!(out, "  {count}: {reason}").expect("write String");
            }
        }
        if !self.project_assets_by_status.is_empty() {
            writeln!(out, "project-corpus-diff project assets by status:").expect("write String");
            for (status, count) in &self.project_assets_by_status {
                writeln!(out, "  {count}: {status}").expect("write String");
            }
        }
        if !self.project_discovery_errors_by_operation.is_empty() {
            writeln!(out, "project-corpus-diff discovery errors by operation:")
                .expect("write String");
            for (operation, count) in &self.project_discovery_errors_by_operation {
                writeln!(out, "  {count}: {operation}").expect("write String");
            }
        }
        out
    }

    /// Return one JSON object followed by a newline.
    pub fn render_json_report_line(&self) -> Result<String, serde_json::Error> {
        let mut line = serde_json::to_string(&self.json_report())?;
        line.push('\n');
        Ok(line)
    }

    fn json_report(&self) -> CorpusJsonReport<'_> {
        CorpusJsonReport {
            kind: "project_corpus_diff_summary",
            build_properties: &self.build_properties,
            projects: CorpusProjectReport {
                discovered: self.projects_discovered,
                visited: self.projects_visited,
                comparable: self.comparable_projects,
                skipped: self.skipped_projects.len(),
                skipped_basis_points: self.skipped_projects_basis_points(),
                skipped_percent: self.skipped_projects_percent_string(),
                discovery_errors: self.project_discovery_errors.len(),
            },
            uses: CorpusUsesReport {
                fcs_reported: self.fcs_uses_reported,
                project_considered: self.project_uses_considered,
                assembly_considered: self.assembly_uses_considered,
                total_considered: self.total_uses_considered(),
                attribute_commits_compared: self.attribute_commits_compared,
                member_commits_compared: self.member_commits_compared,
            },
            matches: CorpusProjectAssemblyCount {
                project: self.project_matches,
                assembly: self.assembly_matches,
                total: self.total_matches(),
            },
            deferrals: CorpusProjectAssemblyCount {
                project: self.project_deferrals,
                assembly: self.assembly_deferrals,
                total: self.total_deferrals(),
            },
            decline_census: CorpusDeclineCensusPair {
                project: CorpusDeclineCensus::of(&self.project_decline_census),
                assembly: CorpusDeclineCensus::of(&self.assembly_decline_census),
            },
            divergences: CorpusTieredCount {
                project: self.project_divergences,
                assembly: self.assembly_divergences,
                reverse: self.reverse_divergences,
                total: self.total_divergences(),
            },
            coverage: CorpusCoverageReport {
                basis_points: self.coverage_basis_points(),
                percent: self.coverage_percent_string(),
            },
            project_assets: CorpusProjectAssetsReport {
                observations: &self.project_assets,
                by_status: self
                    .project_assets_by_status
                    .iter()
                    .map(|(status, count)| (status.json_key(), *count))
                    .collect(),
            },
            skipped_uses: &self.skipped_uses,
            unoracled_definitions: self.unoracled_definitions,
            unoracled_or_pattern_aliases: self.unoracled_or_pattern_aliases,
            unmodelled_binders: self.unmodelled_binders,
            hover_types: &self.hover_types,
            skipped_projects: &self.skipped_projects,
            skipped_by_reason: &self.skipped_by_reason,
            discovery_errors: &self.project_discovery_errors,
            discovery_errors_by_operation: self
                .project_discovery_errors_by_operation
                .iter()
                .map(|(operation, count)| (operation.json_key(), *count))
                .collect(),
        }
    }
}

fn ratio_basis_points(numerator: usize, denominator: usize) -> u64 {
    debug_assert!(denominator > 0);
    let numerator = numerator as u128;
    let denominator = denominator as u128;
    (((numerator * 10_000) + (denominator / 2)) / denominator) as u64
}

fn format_basis_points(points: u64) -> String {
    format!("{}.{:02}", points / 100, points % 100)
}

/// A percentage between 0% and 100%. One basis point is 0.01%.
///
/// ```
/// use borzoi_corpus_diff::BasisPoints;
///
/// let minimum = BasisPoints::new(9_500).unwrap();
/// assert_eq!(minimum.to_string(), "95.00%");
/// assert_eq!(BasisPoints::new(10_001), None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BasisPoints(u16);

impl BasisPoints {
    /// Return `None` if `value` exceeds 10,000 basis points.
    pub fn new(value: u16) -> Option<Self> {
        if value <= 10_000 {
            Some(Self(value))
        } else {
            None
        }
    }

    /// Return the number of basis points. For example, 25% gives `2500`.
    pub fn get(self) -> u16 {
        self.0
    }

    fn percent_string(self) -> String {
        format_basis_points(self.0.into())
    }
}

impl fmt::Display for BasisPoints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.percent_string())
    }
}

/// Where to read or write the expected results for each project, file and
/// symbol use. See [`manifest`] for the file format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestConfig {
    /// The manifest file (`BORZOI_PROJECT_MANIFEST`).
    pub path: PathBuf,
    /// The directory that project and file paths in the manifest are relative
    /// to (`BORZOI_PROJECT_MANIFEST_ROOT`).
    pub root: PathBuf,
}

/// Run this command from the repository root to regenerate the checked-in
/// manifest. The manifest header and any mismatch report include the command.
pub const PROJECT_CORPUS_MANIFEST_REGENERATE: &str =
    "BORZOI_UPDATE_MANIFESTS=1 bash tools/ci/project-corpus-gate.sh";

/// When [`check_project_corpus_run`] should reject a run.
///
/// By default at least one project must reach comparison, and any disagreement
/// with FCS fails the run. An exhaustive run also fails on discovery errors.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CorpusRunnerConfig {
    /// If set, the run must reproduce this manifest exactly. Keep
    /// [`Self::max_divergences`] at zero so a wrong answer fails the run
    /// before it can be recorded in the manifest.
    pub manifest: Option<ManifestConfig>,
    /// How many disagreements to allow across project, assembly and reverse
    /// comparisons combined. A wrong answer from an LSP handler always fails.
    pub max_divergences: usize,
    /// Require at least this many projects to reach comparison with FCS.
    pub min_comparable_projects: Option<NonZeroUsize>,
    /// Allow the runner to skip at most this many of the projects it visits.
    pub max_skipped_projects: Option<usize>,
    /// Limit the percentage of visited projects the runner can skip.
    pub max_skipped_project_rate: Option<BasisPoints>,
    /// Require Borzoi to match FCS on at least this percentage of the uses
    /// compared. Setting this also requires at least one comparison of a use.
    pub min_coverage: Option<BasisPoints>,
}

/// The results of one run. Use [`check_project_corpus_run`] to decide
/// whether they meet your requirements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorpusRun {
    pub summary: CorpusSummary,
    /// Whether the runner was asked to visit every project.
    pub exhaustive: bool,
    /// Each disagreement with FCS, formatted for the text report.
    pub divergence_details: Vec<String>,
    /// One entry per project in the order visited, including skipped projects.
    /// [`manifest::project_corpus_manifest`] takes these entries as input.
    pub projects: Vec<ProjectRecord>,
}

/// A `.fsproj` path and the result of visiting that project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRecord {
    pub project: PathBuf,
    pub verdict: ProjectVerdict,
}

/// What Borzoi and FCS reported for a project, or why we skipped it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectVerdict {
    /// FCS type-checked the project without errors. Inspect `comparison` and
    /// `handlers` to see where Borzoi agreed with FCS.
    Comparable {
        assets: ProjectAssetsStatus,
        /// Source files in MSBuild `Compile` order. Interpret each byte range
        /// in `comparison` against the corresponding file's text here.
        sources: Vec<(PathBuf, Arc<str>)>,
        comparison: Box<Comparison>,
        /// How the server answered definition, hover and references requests.
        handlers: Box<handler_diff::HandlerReport>,
    },
    Skipped(ProjectSkip),
}

/// Why the runner skipped a project. [`CorpusSkip::reason`] gives the text
/// shown in the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectSkip {
    /// The LSP project loader could not load the project for comparison.
    Load(LoadSkip),
    /// The call to `fcs-dump` failed.
    FcsInvoke,
    /// The runner could not interpret the reply from `fcs-dump`.
    FcsParse,
    /// FCS reported errors. Its attempts to recover can affect symbol uses,
    /// so the runner skips the entire project even if only one file has errors.
    FcsErrors {
        files: Vec<FcsErrorFile>,
        /// Errors FCS couldn't associate with a source file.
        in_no_file: Vec<FcsDiagnostic>,
    },
}

/// How to load each project and which LSP requests to send.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectCorpusRunOptions {
    /// Global MSBuild properties to apply to every project.
    pub build_properties: HashMap<String, String>,
    /// Sample roughly one in every `n` FCS records for the full set of
    /// requests. Use `NonZeroUsize::new(1)` to check every eligible record in
    /// a small fixture. `None` selects [`handler_diff::SAMPLE_STRIDE`].
    pub handler_sample_stride: Option<NonZeroUsize>,
    /// The hostfxr helper to use in every workspace.
    /// See [`LoadOptions::hostfxr_helper`].
    pub hostfxr_helper: HostfxrHelper,
}

/// The first check that failed in [`check_project_corpus_run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CorpusRunFailure {
    NoProjectsVisited,
    NoComparableProjects,
    ExhaustiveDiscoveryErrors {
        errors: usize,
    },
    MinComparableProjects {
        min: NonZeroUsize,
        comparable: usize,
    },
    MaxSkippedProjects {
        max: usize,
        skipped: usize,
    },
    MaxSkippedProjectRate {
        max: BasisPoints,
        actual_basis_points: u64,
        skipped: usize,
        visited: usize,
    },
    CoverageUnavailable {
        min: BasisPoints,
    },
    MinCoverage {
        min: BasisPoints,
        actual_basis_points: u64,
    },
    SoundnessGate {
        max_divergences: usize,
        divergences: usize,
    },
    /// The [handler checks](handler_diff) found discrepancies. These include
    /// changes in what FCS resolved in an edited copy, even if the comparison
    /// stopped before the server received a request for that copy.
    HandlerDivergences {
        divergences: usize,
    },
    /// The run could not be rendered as a manifest.
    ManifestUnrenderable(manifest::ManifestError),
    /// The manifest check or update failed. If the contents differ, the
    /// message includes the changed lines.
    ManifestMismatch(String),
}

impl fmt::Display for CorpusRunFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProjectsVisited => write!(
                f,
                "no projects found. Set BORZOI_PROJECT_CORPUS to a directory or BORZOI_PROJECT_LIST to a list of .fsproj paths"
            ),
            Self::NoComparableProjects => write!(
                f,
                "no projects reached comparison with FCS. See the report for the reasons each project was skipped"
            ),
            Self::ExhaustiveDiscoveryErrors { errors } => {
                write!(
                    f,
                    "an exhaustive run requires a complete list of projects. Searching for .fsproj files produced {errors} error(s)"
                )
            }
            Self::MinComparableProjects { min, comparable } => write!(
                f,
                "too few projects reached comparison with FCS ({comparable} < {min})"
            ),
            Self::MaxSkippedProjects { max, skipped } => {
                write!(f, "too many projects were skipped ({skipped} > {max})")
            }
            Self::MaxSkippedProjectRate {
                max,
                actual_basis_points,
                skipped,
                visited,
            } => write!(
                f,
                "skipped {skipped} of {visited} projects ({}%), above the limit of {max}",
                format_basis_points(*actual_basis_points)
            ),
            Self::CoverageUnavailable { min } => {
                write!(
                    f,
                    "no symbol uses were compared, so coverage is unknown. The minimum is {min}"
                )
            }
            Self::MinCoverage {
                min,
                actual_basis_points,
            } => write!(
                f,
                "Borzoi matched FCS on {}% of the uses compared, below the minimum of {min}",
                format_basis_points(*actual_basis_points)
            ),
            Self::SoundnessGate {
                max_divergences,
                divergences,
            } => write!(
                f,
                "too many disagreements with FCS about name resolution ({divergences} > {max_divergences})"
            ),
            Self::HandlerDivergences { divergences } => {
                write!(
                    f,
                    "LSP handler checks failed (total divergences = {divergences})"
                )
            }
            Self::ManifestUnrenderable(e) => write!(f, "manifest: {e}"),
            Self::ManifestMismatch(diff) => f.write_str(diff),
        }
    }
}

impl std::error::Error for CorpusRunFailure {}

/// Compare Borzoi's name resolution and LSP responses with FCS for each
/// selected project. A project that fails to load or type-check is recorded
/// as skipped, and the run continues with the next project.
///
/// Restore the projects first. If one project references another F# project,
/// build the referenced project too so both Borzoi and FCS can read its DLL.
///
/// Use [`render_project_corpus_run_report`] to inspect the results and
/// [`check_project_corpus_run`] to apply your thresholds.
pub fn run_project_corpus_diff_with_options(
    projects: ProjectCandidates,
    options: ProjectCorpusRunOptions,
) -> CorpusRun {
    let ProjectCandidates {
        discovered,
        exhaustive,
        max_files,
        visited,
        discovery_errors,
    } = projects;
    let mut summary =
        CorpusSummary::new_with_build_properties(discovered, &options.build_properties);
    summary.record_project_discovery_errors(discovery_errors);
    let mut divergence_details = Vec::new();
    let load_options = LoadOptions {
        limits: LoadLimits { max_files },
        build_properties: options.build_properties,
        hostfxr_helper: options.hostfxr_helper,
    };
    let stride = options
        .handler_sample_stride
        .unwrap_or(handler_diff::SAMPLE_STRIDE);

    let mut oracle = UsesProjectOracle::default();
    let mut projects = Vec::new();
    for project in visited {
        summary.record_project_visited();
        let verdict =
            match visit_project(&project, &load_options, stride, &mut oracle, &mut summary) {
                Ok((assets, sources, comparison, handlers)) => {
                    summary.record_comparison(&comparison);
                    summary.record_hover_types(&handlers);
                    record_divergence_details(&comparison, &mut divergence_details);
                    divergence_details.extend(handlers.divergences.iter().map(|d| d.render()));
                    ProjectVerdict::Comparable {
                        assets,
                        sources,
                        comparison: Box::new(comparison),
                        handlers: Box::new(handlers),
                    }
                }
                Err((skip, reason)) => {
                    summary.record_skip(project.clone(), reason);
                    ProjectVerdict::Skipped(skip)
                }
            };
        projects.push(ProjectRecord { project, verdict });
    }

    CorpusRun {
        summary,
        exhaustive,
        divergence_details,
        projects,
    }
}

/// The results for one project that reached comparison with FCS.
type ProjectComparison = (
    ProjectAssetsStatus,
    Vec<(PathBuf, Arc<str>)>,
    Comparison,
    handler_diff::HandlerReport,
);

/// Compare one project with FCS. If we have to skip it, return both the
/// reason and the message to include in the report.
fn visit_project(
    project: &Path,
    load_options: &LoadOptions,
    handler_sample_stride: NonZeroUsize,
    oracle: &mut UsesProjectOracle,
    summary: &mut CorpusSummary,
) -> Result<ProjectComparison, (ProjectSkip, String)> {
    let study_started = std::time::Instant::now();
    let loaded = load_lsp_project_with_options(project, load_options).map_err(|reason| {
        let text = reason.to_string();
        (ProjectSkip::Load(reason), text)
    })?;
    eprintln!("STUDY load {:.1?} {}", study_started.elapsed(), project.display());
    for (path, source) in loaded.parses.paths().iter().zip(loaded.parses.sources()) {
        match source.parse() {
            None => eprintln!("STUDY parser-panic {}", path.display()),
            Some(parse) => {
                if let Some(error) = parse.errors.first() {
                    eprintln!("STUDY parse-error {} {error:?}", path.display());
                }
            }
        }
    }
    summary.record_project_assets(loaded.project.clone(), loaded.project_assets.clone());
    if std::env::var_os("BORZOI_STUDY_REFS").is_some() {
        for dll in &loaded.fcs_extra_refs {
            eprintln!("STUDY ref {}", dll.display());
        }
        std::process::exit(0);
    }
    let json = oracle
        .uses_project(&loaded)
        .map_err(|err| (ProjectSkip::FcsInvoke, err.to_string()))?;
    let sources: Vec<(PathBuf, Arc<str>)> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources)
        .map_err(|err| (ProjectSkip::FcsParse, err.to_string()))?;
    let comparison = compare_project_uses(&loaded, &fcs);
    if !comparison.fcs_error_files.is_empty() || !comparison.fcs_errors_in_no_file.is_empty() {
        let reason = fcs_error_skip_reason(
            &comparison.fcs_error_files,
            &comparison.fcs_errors_in_no_file,
        );
        return Err((
            ProjectSkip::FcsErrors {
                files: comparison.fcs_error_files,
                in_no_file: comparison.fcs_errors_in_no_file,
            },
            reason,
        ));
    }
    if std::env::var_os("BORZOI_STUDY_MEMBERS").is_some() {
        study_members(&loaded, &comparison);
    }
    if std::env::var_os("BORZOI_STUDY_COMPARE_ONLY").is_some() {
        return Ok((
            loaded.project_assets,
            sources,
            comparison,
            handler_diff::HandlerReport::default(),
        ));
    }
    let handlers = compare_project_handlers(
        &loaded,
        load_options,
        handler_sample_stride,
        oracle,
        &fcs,
        &comparison,
        std::env::var_os("BORZOI_STUDY_NO_PERTURB").is_none(),
    );
    study_answers("given", &handlers);
    if std::env::var_os("BORZOI_STUDY_TODAY").is_some() {
        use std::sync::atomic::Ordering::SeqCst;
        borzoi::workspace::STUDY_TODAY.store(true, SeqCst);
        // BORZOI_STUDY_ORIGINAL holds the bytes BORZOI_STUDY_CLOSED has in the repository.
        // BORZOI_STUDY_SWAP is `path=original;path=original`.
        let mut swapped = Vec::new();
        for pair in std::env::var("BORZOI_STUDY_SWAP").unwrap_or_default().split(';') {
            if let Some((path, original)) = pair.split_once('=') {
                swapped.push((path.to_owned(), std::fs::read(path).expect("read the edited file")));
                std::fs::copy(original, path).expect("restore the original file");
            }
        }
        let options = LoadOptions {
            build_properties: HashMap::new(),
            ..load_options.clone()
        };
        let today = compare_project_handlers(
            &loaded,
            &options,
            handler_sample_stride,
            oracle,
            &fcs,
            &comparison,
            false,
        );
        for (path, edited) in swapped {
            std::fs::write(path, edited).expect("restore the edited file");
        }
        borzoi::workspace::STUDY_TODAY.store(false, SeqCst);
        study_answers("today", &today);
        let answered = |report: &handler_diff::HandlerReport| {
            use handler_diff::Outcome;
            let mut map: BTreeMap<(PathBuf, (usize, usize), String), bool> = BTreeMap::new();
            for p in &report.probes {
                if p.variant.label() == "plain"
                    && p.handler.label() == "hover"
                    && p.probe.label() == "middle"
                    && !p.expectation.label().starts_with("fresh")
                {
                    map.insert(
                        (p.file.clone(), p.range, format!("{} {}", p.expectation.label(), p.name)),
                        matches!(p.outcome, Outcome::Described | Outcome::DescribedUnread),
                    );
                }
            }
            map
        };
        let (was, now) = (answered(&handlers), answered(&today));
        let mut both: BTreeMap<(&Path, bool), [usize; 4]> = BTreeMap::new();
        for (key, yes) in &now {
            if let Some(given) = was.get(key) {
                let project = key.2.contains("project ");
                let slot = both.entry((&key.0, project)).or_default();
                slot[0] += 1;
                slot[1] += usize::from(*given);
                slot[2] += usize::from(*yes);
                slot[3] += usize::from(*given && *yes);
            }
        }
        for ((file, project), [n, given, now, kept]) in both {
            eprintln!(
                "STUDY both {} {n} {given} {now} {kept} {}",
                if project { "project" } else { "assembly" },
                file.display()
            );
        }
        for d in &today.divergences {
            eprintln!("STUDY today-wrong {}", d.render());
        }
    }
    Ok((loaded.project_assets, sources, comparison, handlers))
}

/// Study only: for each member accessed on a value, say how the value at the
/// front of the path was bound.
fn study_members(loaded: &LoadedProject, comparison: &Comparison) {
    use borzoi_cst::syntax::{SyntaxKind, TextSize};
    let index: HashMap<&Path, usize> = loaded
        .parses
        .paths()
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    for item in &comparison.ledger {
        let ItemOutcome::Deferral {
            cause: DeferralCause::Shape(shape),
            graded,
            ..
        } = item.outcome
        else {
            continue;
        };
        if !matches!(
            shape,
            DeferralShape::MemberAccessOnValue
                | DeferralShape::MemberAccessOnExpression
                | DeferralShape::Indexer
        ) {
            continue;
        }
        let Some(&file) = index.get(item.file.as_path()) else {
            continue;
        };
        let root = loaded.parses.files()[file].file.syntax();
        let rf = loaded.resolved.file(file);
        let at = |offset: usize| {
            root.token_at_offset(TextSize::from(u32::try_from(offset).expect("small file")))
                .right_biased()
        };
        let Some(token) = at(item.range.1.saturating_sub(1)) else {
            continue;
        };
        let mut head = token.clone();
        let mut nth = 0;
        if shape == DeferralShape::MemberAccessOnValue
            && let Some(path) = token.parent()
        {
            let segments: Vec<_> = path
                .children_with_tokens()
                .filter_map(|e| e.into_token())
                .filter(|t| t.kind() == SyntaxKind::IDENT_TOK)
                .collect();
            nth = segments.iter().position(|t| *t == token).unwrap_or(0);
            if let Some(first) = segments.first() {
                head = first.clone();
            }
        }
        let def = rf
            .committed_resolution_at(head.text_range())
            .and_then(|res| resolution_def(loaded, file, res));
        let (kind, own_file, chain, rhs) = match def {
            None => ("none".to_owned(), true, Vec::new(), String::new()),
            Some((f, def)) => {
                let droot = loaded.parses.files()[f].file.syntax();
                let dtok = droot.token_at_offset(def.range.start()).right_biased();
                let mut chain = Vec::new();
                let mut rhs = String::new();
                if let Some(tok) = dtok {
                    for a in tok.parent_ancestors().take(9) {
                        chain.push(format!("{:?}", a.kind()));
                        if a.kind() == SyntaxKind::BINDING && rhs.is_empty() {
                            rhs = a
                                .children()
                                .last()
                                .map_or(String::new(), |e| format!("{:?}", e.kind()));
                        }
                    }
                }
                (format!("{:?}", def.kind).replace(' ', ""), f == file, chain, rhs)
            }
        };
        let around: Vec<String> = token
            .parent_ancestors()
            .take(60)
            .map(|a| {
                if a.kind() == SyntaxKind::IF_THEN_ELSE_EXPR
                    && !a
                        .descendants_with_tokens()
                        .any(|t| t.kind() == SyntaxKind::ELSE_TOK)
                {
                    "ELSELESS_IF_EXPR".to_owned()
                } else {
                    format!("{:?}", a.kind())
                }
            })
            .collect();
        eprintln!(
            "STUDY member {} {kind} own={own_file} nth={nth} rhs={rhs} {} {graded:?} {} | {}.{}",
            shape.label(),
            chain.join(">"),
            around.join(">"),
            head.text(),
            item.name
        );
    }
}

/// Per file, how many sampled uses a hover at the middle character described,
/// didn't describe, and described wrongly.
fn study_answers(which: &str, report: &handler_diff::HandlerReport) {
    use handler_diff::Outcome;
    let mut files: BTreeMap<&Path, [usize; 3]> = BTreeMap::new();
    for probe in &report.probes {
        if probe.variant.label() != "plain"
            || probe.handler.label() != "hover"
            || probe.probe.label() != "middle"
        {
            continue;
        }
        let slot = match probe.outcome {
            Outcome::Described | Outcome::DescribedUnread => 0,
            Outcome::Wrong => 2,
            _ => 1,
        };
        files.entry(&probe.file).or_default()[slot] += 1;
    }
    for (file, [yes, no, wrong]) in files {
        eprintln!("STUDY {which} {yes} {no} {wrong} {}", file.display());
    }
}

/// Check the server's replies against FCS for the original sources and
/// for a copy with extra non-ASCII text (see [`perturb`]).
fn compare_project_handlers(
    loaded: &LoadedProject,
    load_options: &LoadOptions,
    sample_stride: NonZeroUsize,
    oracle: &mut UsesProjectOracle,
    fcs: &[FileUses],
    comparison: &Comparison,
    perturb: bool,
) -> handler_diff::HandlerReport {
    let started = std::time::Instant::now();
    let perturbed = perturbed_project(loaded, if perturb { Some(oracle) } else { None });
    let perturbed_at = started.elapsed();
    let build_properties = load_options.build_properties.clone();
    let hostfxr_helper = load_options.hostfxr_helper.clone();
    // Two projects can compile the same file with different settings. FCS
    // checked this project, so only probe files the server would also treat
    // as part of this project. Start with the same workspace as the server
    // and use its rule for choosing which project owns a file.
    let mut workspace = workspace_with(build_properties.clone(), hostfxr_helper.clone());
    let this_project = path_key(&loaded.project);
    let owned: Vec<bool> = loaded
        .parses
        .paths()
        .iter()
        .map(|path| {
            workspace
                .owning_project(path)
                .is_some_and(|owner| path_key(&owner) == this_project)
        })
        .collect();
    // A `HostfxrAsker` must stay on the thread that created it. Pass the
    // helper's path so the server thread can create its own.
    let helper_path = match &hostfxr_helper {
        HostfxrHelper::At(asker) => Some(asker.helper().to_path_buf()),
        HostfxrHelper::Unset => None,
    };
    let start_server = || {
        let build_properties = build_properties.clone();
        let helper_path = helper_path.clone();
        lsp_client::LspClient::start(move || {
            workspace_with(
                build_properties,
                helper_path.map_or(HostfxrHelper::Unset, HostfxrHelper::at),
            )
        })
    };
    let sample_keys: Vec<String> = loaded
        .parses
        .paths()
        .iter()
        .map(|path| handler_diff::sample_key(&loaded.project, path))
        .collect();
    let report = handler_diff::compare_handlers(
        loaded.parses.paths(),
        loaded.parses.texts(),
        &owned,
        &sample_keys,
        sample_stride,
        fcs,
        comparison,
        &perturbed,
        &start_server,
    );
    // Keep timings out of the report so repeated runs have the same output.
    eprintln!(
        "handler differential: {} — preparing the modified copy and checking it with FCS took {:.1?}, {} probes took {:.1?}",
        loaded.project.display(),
        perturbed_at,
        report.probes.len(),
        started.elapsed() - perturbed_at
    );
    report
}

/// Add non-ASCII text to a copy of the project and ask FCS to check it.
fn perturbed_project(
    loaded: &LoadedProject,
    oracle: Option<&mut UsesProjectOracle>,
) -> handler_diff::PerturbedProject {
    let files: Vec<perturb::Perturbed> = loaded
        .parses
        .files()
        .iter()
        .zip(loaded.parses.texts())
        .enumerate()
        .map(|(index, (file, text))| {
            // The entry point must stay the last declaration of the last file.
            let append = file.file.as_impl().is_some() && !text.contains("EntryPoint");
            perturb::perturb(text, file.file.syntax(), append.then_some(index))
        })
        .collect();
    let fcs = match oracle {
        Some(oracle) => check_modified_sources_with_fcs(loaded, oracle, &files),
        None => Err(handler_diff::PerturbedSkip::Fcs("not asked".into())),
    };
    handler_diff::PerturbedProject { files, fcs }
}

fn check_modified_sources_with_fcs(
    loaded: &LoadedProject,
    oracle: &mut UsesProjectOracle,
    files: &[perturb::Perturbed],
) -> Result<Vec<FileUses>, handler_diff::PerturbedSkip> {
    use handler_diff::{PerturbedError, PerturbedSkip};
    // Copy each source's full path under the temporary directory. Files
    // with the same name stay separate, and F# still infers the same module
    // name from a file with no module header. FCS reuses the references,
    // defines and language version from the original project.
    let dir = tempfile::tempdir().map_err(|e| PerturbedSkip::Fcs(e.to_string()))?;
    let mut copies = Vec::new();
    for (path, file) in loaded.parses.paths().iter().zip(files) {
        let relative = path
            .strip_prefix("/")
            .map_err(|_| PerturbedSkip::Fcs(format!("{} is not absolute", path.display())))?;
        let copy = dir.path().join(relative);
        if let Some(parent) = copy.parent() {
            std::fs::create_dir_all(parent).map_err(|e| PerturbedSkip::Fcs(e.to_string()))?;
        }
        std::fs::write(&copy, &file.text).map_err(|e| PerturbedSkip::Fcs(e.to_string()))?;
        copies.push((copy, Arc::<str>::from(file.text.as_str())));
    }
    let paths: Vec<PathBuf> = copies.iter().map(|(p, _)| p.clone()).collect();
    let json = oracle
        .uses_paths(loaded, &paths)
        .map_err(|e| PerturbedSkip::Fcs(e.to_string()))?;
    let mut fcs =
        parse_project_uses(&json, &copies).map_err(|e| PerturbedSkip::Fcs(e.to_string()))?;
    // The server knows each file by its original path, even when we send
    // it the modified text. Use those same paths in FCS's answers.
    let original: HashMap<&Path, &PathBuf> = paths
        .iter()
        .map(PathBuf::as_path)
        .zip(loaded.parses.paths())
        .collect();
    let restore_source_path = |path: &mut PathBuf| {
        if let Some(original) = original.get(path.as_path()) {
            *path = (*original).clone();
        }
    };
    let mut errors = Vec::new();
    for (i, file) in fcs.iter_mut().enumerate() {
        restore_source_path(&mut file.path);
        for u in &mut file.uses {
            if let UseDecl::InProject(decl) = &mut u.decl {
                restore_source_path(&mut decl.file);
            }
        }
        for error in file.error_diagnostics() {
            errors.push(PerturbedError::Located {
                file: file.path.clone(),
                line: error.range.start.line,
                col: error.range.start.col + 1,
                number: error.error_number,
            });
        }
        // Each file includes the same project-wide errors. Count them once.
        if i == 0 {
            errors.extend(
                file.errors_in_no_file()
                    .map(|error| PerturbedError::InNoFile {
                        number: error.error_number,
                    }),
            );
        }
    }
    if errors.is_empty() {
        Ok(fcs)
    } else {
        Err(PerturbedSkip::FcsErrors(errors))
    }
}

/// Return the first failure, or `Ok(())` if the run passes all checks.
///
/// If you've supplied a manifest, the runner checks it only after the run
/// passes the project, coverage and correctness checks. Setting
/// `BORZOI_UPDATE_MANIFESTS=1` replaces that file with the current results.
/// Any nonempty value other than `0` requests an update.
pub fn check_project_corpus_run(
    run: &CorpusRun,
    config: &CorpusRunnerConfig,
) -> Result<(), CorpusRunFailure> {
    check_project_corpus_run_with(
        run,
        config,
        borzoi_oracle_harness::manifest::update_requested(),
    )
}

fn check_project_corpus_run_with(
    run: &CorpusRun,
    config: &CorpusRunnerConfig,
    update_manifest: bool,
) -> Result<(), CorpusRunFailure> {
    if run.summary.projects_visited == 0 {
        return Err(CorpusRunFailure::NoProjectsVisited);
    }
    if run.summary.comparable_projects == 0 {
        return Err(CorpusRunFailure::NoComparableProjects);
    }
    if run.exhaustive && !run.summary.project_discovery_errors.is_empty() {
        return Err(CorpusRunFailure::ExhaustiveDiscoveryErrors {
            errors: run.summary.project_discovery_errors.len(),
        });
    }
    if let Some(min) = config.min_comparable_projects
        && run.summary.comparable_projects < min.get()
    {
        return Err(CorpusRunFailure::MinComparableProjects {
            min,
            comparable: run.summary.comparable_projects,
        });
    }
    if let Some(max) = config.max_skipped_projects {
        let skipped = run.summary.skipped_projects.len();
        if skipped > max {
            return Err(CorpusRunFailure::MaxSkippedProjects { max, skipped });
        }
    }
    if let Some(max) = config.max_skipped_project_rate {
        let actual_basis_points = run
            .summary
            .skipped_projects_basis_points()
            .expect("projects_visited checked above");
        if actual_basis_points > u64::from(max.get()) {
            return Err(CorpusRunFailure::MaxSkippedProjectRate {
                max,
                actual_basis_points,
                skipped: run.summary.skipped_projects.len(),
                visited: run.summary.projects_visited,
            });
        }
    }
    if let Some(min) = config.min_coverage {
        let Some(actual_basis_points) = run.summary.coverage_basis_points() else {
            return Err(CorpusRunFailure::CoverageUnavailable { min });
        };
        if actual_basis_points < u64::from(min.get()) {
            return Err(CorpusRunFailure::MinCoverage {
                min,
                actual_basis_points,
            });
        }
    }
    if !run.summary.passes_soundness_gate(config.max_divergences) {
        return Err(CorpusRunFailure::SoundnessGate {
            max_divergences: config.max_divergences,
            divergences: run.summary.total_divergences(),
        });
    }
    // The allowance for resolver disagreements never applies to handlers.
    let handler_divergences = handler_divergence_count(run);
    if handler_divergences > 0 {
        return Err(CorpusRunFailure::HandlerDivergences {
            divergences: handler_divergences,
        });
    }
    // Check the manifest last so an update cannot save a failing run as the
    // expected result.
    if let Some(manifest) = &config.manifest {
        let actual = manifest::project_corpus_manifest(&run.projects, &manifest.root)
            .map_err(CorpusRunFailure::ManifestUnrenderable)?;
        borzoi_oracle_harness::manifest::compare_with(
            &manifest.path,
            &actual,
            PROJECT_CORPUS_MANIFEST_REGENERATE,
            update_manifest,
        )
        .map_err(CorpusRunFailure::ManifestMismatch)?;
    }
    Ok(())
}

/// Count discrepancies across comparable projects. One reply can fail
/// several checks, and a change in FCS's results can also count here.
fn handler_divergence_count(run: &CorpusRun) -> usize {
    run.projects
        .iter()
        .map(|record| match &record.verdict {
            ProjectVerdict::Comparable { handlers, .. } => handlers.divergences.len(),
            ProjectVerdict::Skipped(_) => 0,
        })
        .sum()
}

/// Summarise the run as text, including every disagreement with FCS, the
/// first 40 skipped projects and the first 40 errors finding projects.
/// See [`CorpusRun::summary`] for the full lists.
pub fn render_project_corpus_run_report(run: &CorpusRun) -> String {
    let mut out = run.summary.render_text_report();
    let mut probes: BTreeMap<(handler_diff::Variant, handler_diff::Handler), usize> =
        BTreeMap::new();
    for record in &run.projects {
        if let ProjectVerdict::Comparable { handlers, .. } = &record.verdict {
            for probe in &handlers.probes {
                *probes.entry((probe.variant, probe.handler)).or_default() += 1;
            }
        }
    }
    writeln!(
        out,
        "project-corpus-diff handler probes: {} | {} divergences",
        probes
            .iter()
            .map(|((variant, handler), n)| format!("{} {} {n}", variant.label(), handler.label()))
            .collect::<Vec<_>>()
            .join(" | "),
        handler_divergence_count(run)
    )
    .expect("write String");
    for detail in &run.divergence_details {
        writeln!(out, "{detail}").expect("write String");
    }
    for skipped in run.summary.skipped_projects.iter().take(40) {
        writeln!(
            out,
            "skipped {}: {}",
            skipped.project.display(),
            skipped.reason
        )
        .expect("write String");
    }
    for error in run.summary.project_discovery_errors.iter().take(40) {
        writeln!(out, "project discovery error: {error}").expect("write String");
    }
    out
}

fn record_divergence_details(comparison: &Comparison, out: &mut Vec<String>) {
    for div in &comparison.divergences {
        out.push(format!(
            "divergence {}:{}..{} {} expected {}:{}..{}, got {}",
            div.file.display(),
            div.range.0,
            div.range.1,
            div.name,
            div.expected.file.display(),
            div.expected.start,
            div.expected.end,
            div.actual
        ));
    }
    for div in &comparison.assembly_divergences {
        out.push(format!(
            "assembly divergence {}:{}..{} {} expected {}:{}, got {}",
            div.file.display(),
            div.range.0,
            div.range.1,
            div.name,
            div.expected.assembly,
            div.expected.full_name,
            div.actual
        ));
    }
    for div in &comparison.reverse_divergences {
        out.push(format!(
            "reverse divergence {}:{}..{} got {}, FCS records covering this range {:?}",
            div.file.display(),
            div.range.0,
            div.range.1,
            div.actual,
            div.covering_oracles,
        ));
    }
}

#[derive(Debug, Serialize)]
struct CorpusJsonReport<'a> {
    kind: &'static str,
    build_properties: &'a BTreeMap<String, String>,
    projects: CorpusProjectReport,
    uses: CorpusUsesReport,
    matches: CorpusProjectAssemblyCount,
    deferrals: CorpusProjectAssemblyCount,
    /// Why Borzoi deferred a name and at which stage of lookup.
    decline_census: CorpusDeclineCensusPair,
    divergences: CorpusTieredCount,
    coverage: CorpusCoverageReport,
    project_assets: CorpusProjectAssetsReport<'a>,
    skipped_uses: &'a SkippedUses,
    /// Definitions in Borzoi that FCS didn't report, which we can't check.
    unoracled_definitions: usize,
    /// Repeated bindings in or-patterns for which FCS gave no answer.
    unoracled_or_pattern_aliases: usize,
    /// Names that FCS saw being introduced and Borzoi didn't account for.
    unmodelled_binders: usize,
    /// How often hovers showed the type FCS reported.
    hover_types: &'a handler_diff::HoverTypeCensus,
    skipped_projects: &'a [CorpusSkip],
    skipped_by_reason: &'a BTreeMap<String, usize>,
    discovery_errors: &'a [ProjectDiscoveryError],
    discovery_errors_by_operation: BTreeMap<&'static str, usize>,
}

#[derive(Debug, Serialize)]
struct CorpusProjectReport {
    discovered: usize,
    visited: usize,
    comparable: usize,
    skipped: usize,
    skipped_basis_points: Option<u64>,
    skipped_percent: String,
    discovery_errors: usize,
}

#[derive(Debug, Serialize)]
struct CorpusUsesReport {
    fcs_reported: usize,
    project_considered: usize,
    assembly_considered: usize,
    total_considered: usize,
    /// How often the LSP answered using its attribute lookup.
    /// See [`Comparison::attribute_commits_compared`].
    attribute_commits_compared: usize,
    /// How often type inference supplied a member the resolver deferred.
    /// See [`Comparison::member_commits_compared`].
    member_commits_compared: usize,
}

#[derive(Debug, Serialize)]
struct CorpusProjectAssemblyCount {
    project: usize,
    assembly: usize,
    total: usize,
}

/// Reasons for deferring, as shown in the JSON report and published
/// statistics. Each map includes zero counts so the dashboard can track
/// a metric even when no examples occur.
#[derive(Debug, Serialize)]
struct CorpusDeclineCensus {
    attributed: usize,
    unattributed: usize,
    by_cause: BTreeMap<&'static str, usize>,
    by_tier: BTreeMap<&'static str, usize>,
    /// How often each cause occurred at each stage of lookup.
    /// See [`DeclineCensus::pairs`].
    by_pair: BTreeMap<&'static str, BTreeMap<&'static str, usize>>,
    /// When the resolver gave no reason, count each [`DeferralShape`].
    by_shape: BTreeMap<&'static str, usize>,
    /// Deferrals for which neither a cause nor a shape was found.
    unexplained: usize,
}

/// Track project and assembly deferrals separately. Otherwise an increase
/// in one could hide an equal decrease in the other.
#[derive(Debug, Serialize)]
struct CorpusDeclineCensusPair {
    project: CorpusDeclineCensus,
    assembly: CorpusDeclineCensus,
}

impl CorpusDeclineCensus {
    fn of(census: &DeclineCensus) -> CorpusDeclineCensus {
        CorpusDeclineCensus {
            attributed: census.attributed,
            unattributed: census.unattributed,
            by_cause: census.causes(),
            by_tier: census.tiers(),
            by_pair: census.pairs(),
            by_shape: census.shapes(),
            unexplained: census.unexplained,
        }
    }
}

#[derive(Debug, Serialize)]
struct CorpusTieredCount {
    project: usize,
    assembly: usize,
    reverse: usize,
    total: usize,
}

#[derive(Debug, Serialize)]
struct CorpusCoverageReport {
    basis_points: Option<u64>,
    percent: String,
}

#[derive(Debug, Serialize)]
struct CorpusProjectAssetsReport<'a> {
    observations: &'a [ProjectAssetsObservation],
    by_status: BTreeMap<&'static str, usize>,
}

/// The JSON that `borzoi-stats record` publishes to `stats-data`.
/// [`CorpusJsonReport`] also lists individual projects and errors.
///
/// The dashboard plots each number under `statistics` as a separate
/// metric. Keep the same keys across runs. For example, an asset status
/// makes a good key, but a message containing a project path could create
/// a new metric on every run. The recorder also rejects arrays.
///
/// See `docs/continuous-measurements.md` for the format.
#[derive(Debug, Serialize)]
struct GeneratorSummary<'a> {
    schema_version: u32,
    measurement: &'static str,
    configuration: GeneratorConfiguration<'a>,
    statistics: GeneratorStatistics,
}

/// Settings that identify a series of measurements. Keep checkout paths
/// out of the series key, since CI may use a different path for every run.
/// The corpus revision identifies the projects.
#[derive(Debug, Serialize)]
struct GeneratorConfiguration<'a> {
    selection: GeneratorSelection,
    build_properties: &'a BTreeMap<String, String>,
}

/// Which settings affected project selection. An explicit list always
/// visits every project, so changing the default stride or limit mustn't
/// start a new series for that list.
#[derive(Debug, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
enum GeneratorSelection {
    None,
    List {
        max_files: Option<usize>,
    },
    Corpus {
        exhaustive: bool,
        stride: usize,
        limit: Option<usize>,
        max_files: Option<usize>,
    },
}

/// Each number has its own chart, named by its path (for example,
/// `projects.visited`). Removing or renaming a field retires the old chart.
/// Update `manifests/generator_metrics.txt` when changing these paths.
#[derive(Debug, Serialize)]
struct GeneratorStatistics {
    projects: CorpusProjectCounts,
    files_compared: usize,
    uses: CorpusUsesReport,
    matches: CorpusProjectAssemblyCount,
    /// Uses that FCS resolved but Borzoi left unanswered. A rise here
    /// needn't increase the number of wrong answers.
    deferrals: CorpusProjectAssemblyCount,
    /// Reasons for deferring at each stage of lookup, to help explain a
    /// change in the totals.
    decline_census: CorpusDeclineCensusPair,
    divergences: CorpusTieredCount,
    coverage: CorpusCoverageBasisPoints,
    skipped_uses: CorpusSkippedUsesCounts,
    unoracled_definitions: usize,
    /// Repeated bindings in or-patterns that FCS didn't report. Track these
    /// alongside [`Self::unoracled_definitions`] to see when we're checking
    /// fewer answers.
    unoracled_or_pattern_aliases: usize,
    /// Names that FCS saw being introduced and Borzoi didn't account for.
    unmodelled_binders: usize,
    project_assets_by_status: BTreeMap<&'static str, usize>,
    /// How the types in hover replies compare with FCS, by symbol class.
    /// Includes zero counts for every class and outcome.
    hover_types: handler_diff::HoverTypeCensus,
}

#[derive(Debug, Serialize)]
struct CorpusProjectCounts {
    discovered: usize,
    visited: usize,
    comparable: usize,
    skipped: usize,
    /// Zero when the runner visited no projects.
    skipped_basis_points: u64,
    discovery_errors: usize,
}

#[derive(Debug, Serialize)]
struct CorpusCoverageBasisPoints {
    /// Zero when the runner compared no uses.
    basis_points: u64,
}

/// Report zero when there are no projects or uses to measure. Check
/// `projects.visited` or `uses.total_considered` to distinguish 0/0 from 0/5.
fn basis_points_or_zero(ratio: Option<u64>) -> u64 {
    // The dashboard ignores nulls, which would leave a previous run's
    // measurement labelled "Latest".
    ratio.unwrap_or(0)
}

#[derive(Debug, Serialize)]
struct CorpusSkippedUsesCounts {
    definitions: usize,
    zero_width: usize,
    compiler_generated: usize,
    non_project_declarations: usize,
    out_of_project_declarations: usize,
    no_oracle_declaration: usize,
    ambiguous_oracle_range: usize,
    shadowed_constructor_use: usize,
    total: usize,
}

/// The directory name for these measurements on the `stats-data` branch.
/// Changing it starts a separate history.
pub const PROJECT_CORPUS_MEASUREMENT: &str = "project-corpus-diff";

/// Format a run's settings and counts as JSON for `borzoi-stats record`.
/// Pass the same selection settings you used for this run.
///
/// For individual projects, skip reasons and errors, use
/// [`write_json_report_line`].
pub fn render_generator_summary(
    summary: &CorpusSummary,
    settings: &ProjectCandidateSettings,
) -> Result<String, serde_json::Error> {
    let generator = GeneratorSummary {
        schema_version: 1,
        measurement: PROJECT_CORPUS_MEASUREMENT,
        configuration: GeneratorConfiguration {
            selection: match settings.source {
                ProjectCandidateSource::None => GeneratorSelection::None,
                ProjectCandidateSource::List(_) => GeneratorSelection::List {
                    max_files: settings.max_files.map(NonZeroUsize::get),
                },
                ProjectCandidateSource::Corpus(_) => GeneratorSelection::Corpus {
                    exhaustive: settings.exhaustive,
                    stride: settings.stride.get(),
                    limit: settings.limit.map(NonZeroUsize::get),
                    max_files: settings.max_files.map(NonZeroUsize::get),
                },
            },
            build_properties: &summary.build_properties,
        },
        statistics: GeneratorStatistics {
            projects: CorpusProjectCounts {
                discovered: summary.projects_discovered,
                visited: summary.projects_visited,
                comparable: summary.comparable_projects,
                skipped: summary.skipped_projects.len(),
                skipped_basis_points: basis_points_or_zero(summary.skipped_projects_basis_points()),
                discovery_errors: summary.project_discovery_errors.len(),
            },
            files_compared: summary.files_compared,
            uses: CorpusUsesReport {
                fcs_reported: summary.fcs_uses_reported,
                project_considered: summary.project_uses_considered,
                assembly_considered: summary.assembly_uses_considered,
                total_considered: summary.total_uses_considered(),
                attribute_commits_compared: summary.attribute_commits_compared,
                member_commits_compared: summary.member_commits_compared,
            },
            matches: CorpusProjectAssemblyCount {
                project: summary.project_matches,
                assembly: summary.assembly_matches,
                total: summary.total_matches(),
            },
            deferrals: CorpusProjectAssemblyCount {
                project: summary.project_deferrals,
                assembly: summary.assembly_deferrals,
                total: summary.total_deferrals(),
            },
            decline_census: CorpusDeclineCensusPair {
                project: CorpusDeclineCensus::of(&summary.project_decline_census),
                assembly: CorpusDeclineCensus::of(&summary.assembly_decline_census),
            },
            divergences: CorpusTieredCount {
                project: summary.project_divergences,
                assembly: summary.assembly_divergences,
                reverse: summary.reverse_divergences,
                total: summary.total_divergences(),
            },
            coverage: CorpusCoverageBasisPoints {
                basis_points: basis_points_or_zero(summary.coverage_basis_points()),
            },
            skipped_uses: CorpusSkippedUsesCounts {
                definitions: summary.skipped_uses.definitions,
                zero_width: summary.skipped_uses.zero_width,
                compiler_generated: summary.skipped_uses.compiler_generated,
                non_project_declarations: summary.skipped_uses.non_project_declarations,
                out_of_project_declarations: summary.skipped_uses.out_of_project_declarations,
                no_oracle_declaration: summary.skipped_uses.no_oracle_declaration,
                ambiguous_oracle_range: summary.skipped_uses.ambiguous_oracle_range,
                shadowed_constructor_use: summary.skipped_uses.shadowed_constructor_use,
                total: summary.skipped_uses.total(),
            },
            unoracled_definitions: summary.unoracled_definitions,
            unoracled_or_pattern_aliases: summary.unoracled_or_pattern_aliases,
            unmodelled_binders: summary.unmodelled_binders,
            // If a count drops from two to zero, omitting its key would
            // leave the dashboard showing two as the latest count.
            project_assets_by_status: ProjectAssetsStatusKind::ALL
                .into_iter()
                .map(|status| {
                    let count = summary
                        .project_assets_by_status
                        .get(&status)
                        .copied()
                        .unwrap_or(0);
                    (status.json_key(), count)
                })
                .collect(),
            hover_types: summary.hover_types.clone(),
        },
    };
    let mut json = serde_json::to_string_pretty(&generator)?;
    json.push('\n');
    Ok(json)
}

/// Write the JSON from [`render_generator_summary`] to `path`. Create
/// missing parent directories and overwrite any existing file.
pub fn write_generator_summary(
    path: &Path,
    summary: &CorpusSummary,
    settings: &ProjectCandidateSettings,
) -> Result<(), GeneratorSummaryError> {
    let json =
        render_generator_summary(summary, settings).map_err(GeneratorSummaryError::Serialise)?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(GeneratorSummaryError::Write)?;
    }
    std::fs::write(path, json).map_err(GeneratorSummaryError::Write)
}

/// Why [`write_generator_summary`] couldn't save the measurements.
#[derive(Debug)]
pub enum GeneratorSummaryError {
    Serialise(serde_json::Error),
    Write(std::io::Error),
}

impl fmt::Display for GeneratorSummaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Serialise(error) => write!(f, "serialise generator summary: {error}"),
            Self::Write(error) => write!(f, "write generator summary: {error}"),
        }
    }
}

impl std::error::Error for GeneratorSummaryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Serialise(error) => Some(error),
            Self::Write(error) => Some(error),
        }
    }
}

/// The projects we found, including partial results if a directory was
/// unreadable. Check `errors` before treating the list as complete.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FsprojCollection {
    pub projects: Vec<PathBuf>,
    pub errors: Vec<ProjectDiscoveryError>,
}

/// Where a search for projects failed and the error the filesystem reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectDiscoveryError {
    pub path: PathBuf,
    pub operation: ProjectDiscoveryOperation,
    pub message: String,
}

impl ProjectDiscoveryError {
    fn read_dir(path: &Path, error: std::io::Error) -> Self {
        Self::new(path, ProjectDiscoveryOperation::ReadDir, error)
    }

    fn read_entry(path: &Path, error: std::io::Error) -> Self {
        Self::new(path, ProjectDiscoveryOperation::ReadEntry, error)
    }

    fn file_type(path: &Path, error: std::io::Error) -> Self {
        Self::new(path, ProjectDiscoveryOperation::FileType, error)
    }

    fn new(path: &Path, operation: ProjectDiscoveryOperation, error: std::io::Error) -> Self {
        Self {
            path: path.to_path_buf(),
            operation,
            message: error.to_string(),
        }
    }
}

impl fmt::Display for ProjectDiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} failed: {}",
            self.operation,
            self.path.display(),
            self.message
        )
    }
}

/// Which part of the search for `.fsproj` files failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectDiscoveryOperation {
    /// Opening a directory.
    ReadDir,
    /// Reading an entry from an open directory.
    ReadEntry,
    /// Finding out whether an entry is a file, directory or symlink.
    FileType,
}

impl fmt::Display for ProjectDiscoveryOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadDir => f.write_str("read_dir"),
            Self::ReadEntry => f.write_str("read_dir entry"),
            Self::FileType => f.write_str("file_type"),
        }
    }
}

impl ProjectDiscoveryOperation {
    fn json_key(self) -> &'static str {
        match self {
            Self::ReadDir => "read_dir",
            Self::ReadEntry => "read_entry",
            Self::FileType => "file_type",
        }
    }
}

/// Member references the LSP can resolve using type inference. For example,
/// if the resolver defers `Object.ReferenceEquals(x, y)`, inference can look
/// up `ReferenceEquals` once it knows the receiver type. The reverse check
/// must verify that answer against FCS too.
#[derive(Debug, Default)]
struct ServedMembers {
    served: Vec<(TextRange, Resolution)>,
}

impl ServedMembers {
    /// Keep only inferred members the LSP would show to a user.
    fn from_inference(
        entries: impl IntoIterator<Item = (TextRange, Resolution)>,
        concrete_resolver_ranges: &[TextRange],
    ) -> Self {
        // Inference can defer every entry when assembly identities are
        // incomplete. A deferred entry gives us no target to check.
        //
        // If the resolver already answered for `System.Object.ReferenceEquals`
        // as a whole, the LSP uses that answer even on `ReferenceEquals`.
        // Checking the inferred member too would count the same answer twice.
        ServedMembers {
            served: entries
                .into_iter()
                .filter(|(_, res)| is_concrete_resolution(*res))
                .filter(|(member, _)| {
                    !concrete_resolver_ranges.iter().any(|answered| {
                        answered.start() <= member.start() && member.end() <= answered.end()
                    })
                })
                .collect(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = (TextRange, Resolution)> + '_ {
        self.served.iter().copied()
    }
}

/// Retrieve the file's inferred types for checking each FCS use and the
/// member references to check in the other direction. Signature files
/// (`.fsi`) have no implementation to infer types from.
fn inference_for_comparison<'a>(
    loaded: &LoadedProject,
    inferred: &'a InferredProject,
    file_idx: usize,
) -> (Option<&'a InferredFile>, ServedMembers) {
    let Some(inferred) = inferred.file(file_idx) else {
        return (None, ServedMembers::default());
    };
    let rf = loaded.resolved.file(file_idx);
    let answered: Vec<TextRange> = rf
        .resolutions()
        .iter()
        .chain(rf.attribute_resolutions().iter())
        .filter(|(_, res)| is_concrete_resolution(**res))
        .map(|(range, _)| *range)
        .collect();
    let members = ServedMembers::from_inference(
        inferred
            .member_resolutions()
            .iter()
            .map(|(range, res)| (*range, *res)),
        &answered,
    );
    (Some(inferred), members)
}

/// Where the LSP found its answer. Tracking each source separately lets
/// us see when the server stops answering one kind of question, even if
/// all the remaining answers are correct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerSurface {
    /// Name resolution identified the symbol directly.
    Resolver,
    /// The resolver looked up the type of an attribute.
    Attribute,
    /// Type inference identified a member of the receiver's type.
    Member,
}

/// What a cursor on an FCS symbol use would tell the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServedAnswer {
    /// A different FCS range of equal or shorter length also covers the
    /// cursor, so we can't tell which answer to expect.
    Contested,
    /// The LSP gave no concrete answer.
    Declined(ServedDecline),
    /// The LSP gave this answer and we know where it came from.
    Committed(Resolution, AnswerSurface),
}

/// Ask what the LSP would show at the last byte of the FCS use. If another
/// record makes that position ambiguous, return [`ServedAnswer::Contested`].
fn served_answer(
    rf: &ResolvedFile,
    inferred: Option<&InferredFile>,
    file_uses: &FileUses,
    u: &ProjectUse,
) -> ServedAnswer {
    debug_assert!(u.start < u.end, "zero-width uses are skipped before this");
    // FCS can report `s.Length` as a single use of `Length`. Its first
    // character belongs to `s`, which has a record of its own.
    let probe = u.end - 1;
    let len = u.end - u.start;
    // The LSP can resolve a name at the cursor just past its final character.
    // In `counts.[line]` the last byte of the indexer is also just past
    // `line`. Include even records we can't check, except constructor calls,
    // which describe what the written name calls.
    let contested = file_uses.uses.iter().any(|other| {
        (other.start, other.end) != (u.start, u.end)
            && !other.is_constructor
            && other.start <= probe
            && probe <= other.end
            && other.end - other.start <= len
    });
    if contested {
        return ServedAnswer::Contested;
    }
    // Use the LSP's own lookup rule. For `Shared.foo` the resolver can
    // defer `Shared` yet resolve the full path. A lookup at the exact FCS
    // range of `Shared` alone would miss what the LSP actually shows there.
    match served_resolution_with_range(rf, inferred, probe) {
        Some((
            range,
            res @ (Resolution::Local(_)
            | Resolution::Item(_)
            | Resolution::EarlierFileType { .. }
            | Resolution::Entity(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. }),
        )) => {
            let surface = if rf.resolution_at(range) == Some(res) {
                AnswerSurface::Resolver
            } else if rf.attribute_resolution_at(range) == Some(res) {
                AnswerSurface::Attribute
            } else {
                AnswerSurface::Member
            };
            ServedAnswer::Committed(res, surface)
        }
        Some((_, Resolution::Deferred(reason))) => {
            ServedAnswer::Declined(ServedDecline::Deferred(reason))
        }
        Some((_, Resolution::Unresolved)) => ServedAnswer::Declined(ServedDecline::Unresolved),
        None => ServedAnswer::Declined(ServedDecline::Unrecorded),
    }
}

/// FCS identified a declaration in this project and Borzoi disagreed.
/// The special name `<file>` means Borzoi didn't load a file FCS checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    pub file: PathBuf,
    /// Byte range of the use, or `(0, 0)` for a missing file.
    pub range: (usize, usize),
    pub name: String,
    pub expected: DeclSite,
    pub actual: String,
}

/// FCS identified a symbol in a referenced assembly and Borzoi disagreed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssemblyDivergence {
    pub file: PathBuf,
    /// Byte range of the use in `file`.
    pub range: (usize, usize),
    pub name: String,
    pub expected: AssemblyDecl,
    pub actual: String,
}

/// Borzoi resolved a name, but no FCS record confirmed that answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseDivergence {
    pub file: PathBuf,
    /// Byte range Borzoi resolved in `file`.
    pub range: (usize, usize),
    pub actual: String,
    /// What FCS reported at ranges containing the use. This list can be empty.
    pub covering_oracles: Vec<String>,
}

/// Append one tab-separated row per source file that has earlier files in
/// compile order. [`summarise_inference_demand_census`] reads these rows.
fn append_inference_demand_census(path: &Path, loaded: &LoadedProject) {
    use std::io::Write as _;
    let bytes: Vec<usize> = loaded.parses.texts().iter().map(|t| t.len()).collect();
    let closures = inference_demand_closures(&loaded.resolved);
    let mut rows = String::new();
    // The first file has no earlier files, so it has no fraction to measure.
    // Write the project, compile index and source path, then counts of
    // earlier files and bytes, each followed by the subset inference needs.
    for (idx, closure) in closures.iter().enumerate().skip(1) {
        let prefix_bytes: usize = bytes[..idx].iter().sum();
        let closure_bytes: usize = closure.iter().map(|&k| bytes[k]).sum();
        rows.push_str(&format!(
            "{}\t{idx}\t{}\t{idx}\t{}\t{prefix_bytes}\t{closure_bytes}\n",
            loaded.project.display(),
            loaded.parses.paths()[idx].display(),
            closure.len(),
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap_or_else(|err| panic!("cannot open the census at {}: {err}", path.display()));
    file.write_all(rows.as_bytes())
        .unwrap_or_else(|err| panic!("cannot write the census at {}: {err}", path.display()));
}

/// Summarise how much of a project's earlier source code type inference
/// needs for each file. Pass the file written by [`compare_project_uses`]
/// when `BORZOI_INFERENCE_DEMAND_CENSUS` is set.
///
/// For example, suppose `C.fs` follows `A.fs` and `B.fs` in compile order
/// and inference for `C.fs` needs only `A.fs`. Its share by file count is
/// 0.5. If `A.fs` has 100 bytes and `B.fs` has 300, its share by bytes is
/// 0.25. The report gives percentiles and means for both measures.
///
/// # Errors
///
/// Returns an error if the file can't be read or a required count is
/// missing or can't be parsed.
pub fn summarise_inference_demand_census(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read the census at {}: {err}", path.display()))?;
    let mut by_files = Vec::new();
    let mut by_bytes = Vec::new();
    let mut projects = std::collections::BTreeSet::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let number = |i: usize| -> Result<f64, String> {
            fields
                .get(i)
                .and_then(|f| f.parse::<f64>().ok())
                .ok_or_else(|| format!("malformed census row: {line:?}"))
        };
        let [prefix_files, closure_files, prefix_bytes, closure_bytes] =
            [number(3)?, number(4)?, number(5)?, number(6)?];
        projects.insert(fields[0]);
        by_files.push(closure_files / prefix_files);
        if prefix_bytes > 0.0 {
            by_bytes.push(closure_bytes / prefix_bytes);
        }
    }
    let quantiles = |shares: &mut Vec<f64>| -> String {
        if shares.is_empty() {
            return "no files".to_string();
        }
        shares.sort_by(f64::total_cmp);
        let at = |q: f64| shares[((shares.len() - 1) as f64 * q).round() as usize];
        let mean = shares.iter().sum::<f64>() / shares.len() as f64;
        format!(
            "p10 {:.3}  p25 {:.3}  median {:.3}  p75 {:.3}  p90 {:.3}  max {:.3}  mean {:.3}",
            at(0.10),
            at(0.25),
            at(0.50),
            at(0.75),
            at(0.90),
            at(1.0),
            mean
        )
    };
    Ok(format!(
        "inference demand census: {} files with earlier sources in compile order, over {} projects\n\
         fraction of earlier files needed: {}\n\
         fraction of earlier source bytes needed: {}\n",
        by_files.len(),
        projects.len(),
        quantiles(&mut by_files),
        quantiles(&mut by_bytes),
    ))
}

/// Compare Borzoi's answers with the FCS symbol uses for the same project.
/// Pass the records returned by [`parse_project_uses`] for `loaded`.
///
/// For each use we can check, we ask what the LSP would show at the last
/// byte of the use. An answer that disagrees with FCS counts as a divergence.
/// An unanswered question counts as a deferral.
///
/// We also check in the other direction. For each concrete Borzoi answer,
/// we look for an FCS record that confirms it. For example, FCS might record
/// a whole qualified name where Borzoi records one part. We count definitions
/// and repeated bindings in or-patterns separately when FCS reports nothing
/// at their exact ranges.
///
/// Check [`Comparison::fcs_error_files`] and
/// [`Comparison::fcs_errors_in_no_file`] before using the results.
/// If FCS reported any errors, the corpus runner skips the project.
///
/// Set `BORZOI_INFERENCE_DEMAND_CENSUS` to a file path to append measurements
/// for [`summarise_inference_demand_census`].
///
/// # Panics
///
/// Panics if the runner can't write the requested measurements or if the
/// project's inference checks disagree about declarations in earlier files.
pub fn compare_project_uses(loaded: &LoadedProject, fcs: &[FileUses]) -> Comparison {
    let mut comparison = Comparison::default();
    let index_by_path: HashMap<PathBuf, usize> = loaded
        .parses
        .paths()
        .iter()
        .enumerate()
        .map(|(idx, p)| (path_key(p), idx))
        .collect();
    let mut comparable_fcs_files = Vec::new();
    let inferred_project = infer_project(
        loaded.parses.files(),
        &loaded.resolved,
        &loaded.assembly_env,
    );
    // What inference reads of the whole prefix is a fold over the earlier
    // files' declarations (`docs/resolve-what-a-request-reads-plan.md`,
    // Stage 7a): held on every project the gate infers.
    if let Some(divergence) = whole_prefix_facts_divergence(
        loaded.parses.files(),
        &loaded.resolved,
        &loaded.assembly_env,
        &inferred_project,
    ) {
        panic!(
            "{}: the whole-prefix facts inference reads are not a fold over declarations: \
             {divergence}",
            loaded.project.display()
        );
    }
    if let Some(census) = std::env::var_os("BORZOI_INFERENCE_DEMAND_CENSUS") {
        append_inference_demand_census(Path::new(&census), loaded);
    }

    // Every file shares the project's errors in no file; they are taken once.
    if let Some(first) = fcs.first() {
        comparison.fcs_errors_in_no_file = first.errors_in_no_file().cloned().collect();
    }
    for file_uses in fcs {
        let loaded_idx = index_by_path.get(&path_key(&file_uses.path)).copied();
        if file_uses.has_error_diagnostics() {
            if file_uses.error_diagnostics().next().is_none() {
                continue;
            }
            comparison.fcs_error_files.push(FcsErrorFile {
                // Our spelling of the path where we have one, so a manifest keys
                // the file the same way whichever side named it.
                path: loaded_idx.map_or_else(
                    || file_uses.path.clone(),
                    |idx| loaded.parses.paths()[idx].clone(),
                ),
                errors: file_uses.error_diagnostics().cloned().collect(),
            });
            continue;
        }
        let Some(file_idx) = loaded_idx else {
            comparison.divergences.push(Divergence {
                file: file_uses.path.clone(),
                range: (0, 0),
                name: "<file>".to_string(),
                expected: DeclSite {
                    file: file_uses.path.clone(),
                    start: 0,
                    end: 0,
                },
                actual: "FCS file not present in loaded sema project".to_string(),
            });
            continue;
        };
        comparison.files_compared += 1;
        comparison.compared_files.push(ComparedFile {
            path: loaded.parses.paths()[file_idx].clone(),
            records: file_uses.uses.len(),
            definitions: file_uses
                .uses
                .iter()
                .filter(|u| u.is_from_definition)
                .count(),
        });
        comparison.uses_reported += file_uses.uses.len();
        let rf = loaded.resolved.file(file_idx);
        let (inferred, members) = inference_for_comparison(loaded, &inferred_project, file_idx);
        if let (Some(inferred), Some(impl_file)) =
            (inferred, loaded.parses.files()[file_idx].file.as_impl())
        {
            comparison.inference_census.record(inferred);
            comparison
                .inference_census_per_file
                .record(&infer_named_file(
                    impl_file,
                    rf,
                    &loaded.assembly_env,
                    &PrecedingTypes::default(),
                    &loaded.parses.files()[file_idx].qnof,
                ));
        }
        let shape = oracle_shape(file_uses);
        for u in &file_uses.uses {
            let outcome = grade_use(
                loaded,
                file_idx,
                rf,
                inferred,
                file_uses,
                &shape,
                u,
                &mut comparison,
            );
            comparison.record(LedgerItem {
                file: loaded.parses.paths()[file_idx].clone(),
                range: (u.start, u.end),
                name: u.name.clone(),
                outcome,
            });
        }
        add_unmodelled_binders(loaded, file_idx, file_uses, &mut comparison);
        // The reverse direction reads the same three surfaces, so it is handed
        // the member table this file's forward pass already solved rather than
        // inferring it a second time.
        comparable_fcs_files.push((file_idx, file_uses, members));
    }
    add_reverse_divergences(loaded, &comparable_fcs_files, &mut comparison);
    comparison.reverse_divergences.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.range.cmp(&b.range))
            .then(a.actual.cmp(&b.actual))
    });
    comparison
}

/// Compare one FCS record with the LSP's answer. Return the outcome for
/// [`Comparison::record`] to count. Record any disagreement and where the
/// LSP found its answer directly in `comparison`.
#[allow(clippy::too_many_arguments)]
fn grade_use(
    loaded: &LoadedProject,
    file_idx: usize,
    rf: &ResolvedFile,
    inferred: Option<&InferredFile>,
    file_uses: &FileUses,
    shape: &OracleShape,
    u: &ProjectUse,
    comparison: &mut Comparison,
) -> ItemOutcome {
    if u.is_from_definition {
        return ItemOutcome::SetAside(SetAside::Definition);
    }
    if u.start == u.end {
        return ItemOutcome::SetAside(SetAside::ZeroWidth);
    }
    if u.is_compiler_generated {
        return ItemOutcome::SetAside(SetAside::CompilerGenerated);
    }
    if !shape.is_unshadowed(u) {
        return ItemOutcome::SetAside(SetAside::ShadowedConstructorUse);
    }
    if shape.is_ambiguous(u) {
        return ItemOutcome::SetAside(SetAside::AmbiguousOracleRange);
    }
    let range = TextRange::new(
        u32::try_from(u.start).expect("use start fits u32").into(),
        u32::try_from(u.end).expect("use end fits u32").into(),
    );
    let (graded, expected) = match &u.decl {
        UseDecl::InProject(expected) => (Graded::Project, Ok(expected)),
        UseDecl::Unlocated | UseDecl::OutsideProject(_) => match assembly_decl(u) {
            Some(expected) => (Graded::Assembly, Err(expected)),
            // No assembly identity to compare against either. An out-of-project
            // *file* is its own bucket: it says the symbol has a real source we
            // simply do not hold (an F# assembly's embedded ranges, a linked
            // file), which is worth seeing in the report rather than folding
            // into the oracle-said-nothing count.
            None if matches!(u.decl, UseDecl::OutsideProject(_)) => {
                return ItemOutcome::SetAside(SetAside::OutOfProjectDeclaration);
            }
            None if u.assembly.is_some() || u.full_name.is_some() => {
                return ItemOutcome::SetAside(SetAside::NonProjectDeclaration);
            }
            None => return ItemOutcome::SetAside(SetAside::NoOracleDeclaration),
        },
    };
    let served = served_answer(rf, inferred, file_uses, u);
    comparison.observe_surface(served);
    let res = match served {
        ServedAnswer::Contested => return ItemOutcome::SetAside(SetAside::AmbiguousOracleRange),
        ServedAnswer::Declined(served) => {
            return ItemOutcome::Deferral {
                graded,
                served,
                cause: DeferralCause::of(loaded.parses.files()[file_idx].file.syntax(), rf, range),
            };
        }
        ServedAnswer::Committed(res, surface) => {
            if served_answer_agrees(loaded, file_idx, res, &expected) {
                return ItemOutcome::Match(graded, surface);
            }
            res
        }
    };
    match expected {
        Ok(expected) => comparison.divergences.push(Divergence {
            file: file_uses.path.clone(),
            range: (u.start, u.end),
            name: u.name.clone(),
            expected: expected.clone(),
            actual: match res {
                Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
                    match resolution_def(loaded, file_idx, res) {
                        Some((actual_file_idx, def)) => format!(
                            "binder {:?} at {}:{}..{}",
                            def.spelling(&loaded.assembly_env),
                            loaded.parses.paths()[actual_file_idx].display(),
                            u32::from(def.range.start()),
                            u32::from(def.range.end())
                        ),
                        None => format!("{res:?} (no project def)"),
                    }
                }
                other => format!("{other:?}"),
            },
        }),
        Err(expected) => comparison.assembly_divergences.push(AssemblyDivergence {
            file: file_uses.path.clone(),
            range: (u.start, u.end),
            name: u.name.clone(),
            actual: match res {
                Resolution::Entity(_)
                | Resolution::Member { .. }
                | Resolution::UnionCase { .. } => {
                    let actual = assembly_resolution_decl(&loaded.assembly_env, res);
                    format!(
                        "assembly {} full_name {}",
                        actual.assembly, actual.full_name
                    )
                }
                other => format!("{other:?}"),
            },
            expected,
        }),
    }
    ItemOutcome::Divergence(graded)
}

/// Does the LSP answer identify the declaration that FCS reported? Compare
/// the definition site for project code and the symbol for assembly code.
fn served_answer_agrees(
    loaded: &LoadedProject,
    file_idx: usize,
    res: Resolution,
    expected: &Result<&DeclSite, AssemblyDecl>,
) -> bool {
    match (res, expected) {
        (
            Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. },
            Ok(expected),
        ) => resolution_def(loaded, file_idx, res).is_some_and(|(actual_file_idx, def)| {
            path_key(&loaded.parses.paths()[actual_file_idx]) == path_key(&expected.file)
                && range_pair(def.range) == (expected.start, expected.end)
        }),
        (
            Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. },
            Err(expected),
        ) => assembly_answer_agrees(&loaded.assembly_env, res, expected),
        (
            Resolution::Local(_)
            | Resolution::Item(_)
            | Resolution::EarlierFileType { .. }
            | Resolution::Entity(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. }
            | Resolution::Deferred(_)
            | Resolution::Unresolved,
            Ok(_) | Err(_),
        ) => false,
    }
}

/// Which FCS records to use when several refer to the same text, and which
/// ranges still have [conflicting answers](SkippedUses::ambiguous_oracle_range).
struct OracleShape {
    /// Ranges where FCS identified the written name itself, so we can
    /// ignore a second record describing a call to its constructor.
    named_at: HashSet<(usize, usize)>,
    ambiguous: HashSet<(usize, usize)>,
}

/// Does this constructor record describe a call to the name at `named`?
fn constructor_shadowed_by(ctor: &ProjectUse, named: (usize, usize)) -> bool {
    // For `[<Base>]`, FCS can report `BaseAttribute` at `Base` and a
    // constructor call at `ase`. They end at the same cursor position.
    named.1 == ctor.end && named.0 <= ctor.start
}

impl OracleShape {
    /// Keep the record for the name when FCS also reports its constructor.
    /// Borzoi can resolve a type without resolving the call to its constructor.
    fn is_unshadowed(&self, u: &ProjectUse) -> bool {
        !(u.is_constructor
            && self
                .named_at
                .iter()
                .any(|named| constructor_shadowed_by(u, *named)))
    }

    fn is_ambiguous(&self, u: &ProjectUse) -> bool {
        self.ambiguous.contains(&(u.start, u.end))
    }
}

fn oracle_shape(file_uses: &FileUses) -> OracleShape {
    /// The declaration site and, for an external symbol, the assembly
    /// and fully qualified name FCS reported.
    type OracleAnswer<'a> = (&'a UseDecl, Option<&'a str>, Option<&'a str>);

    // Consider only records we can compare. For example, FCS can invent
    // a parameter called `_arg1` whose range coincides with the union case
    // the author wrote in a pattern. That doesn't make the case ambiguous.
    let gradable = |u: &&ProjectUse| {
        !u.is_from_definition
            && u.start != u.end
            && !u.is_compiler_generated
            && (matches!(u.decl, UseDecl::InProject(_)) || assembly_decl(u).is_some())
    };

    let named_at: HashSet<(usize, usize)> = file_uses
        .uses
        .iter()
        .filter(gradable)
        .filter(|u| !u.is_constructor)
        .map(|u| (u.start, u.end))
        .collect();

    let mut answer_at: HashMap<(usize, usize), OracleAnswer<'_>> = HashMap::new();
    let mut ambiguous = HashSet::new();
    for u in file_uses.uses.iter().filter(gradable) {
        if u.is_constructor
            && named_at
                .iter()
                .any(|named| constructor_shadowed_by(u, *named))
        {
            continue;
        }
        let answer = (&u.decl, u.assembly.as_deref(), u.full_name.as_deref());
        match answer_at.entry((u.start, u.end)) {
            Entry::Vacant(slot) => {
                slot.insert(answer);
            }
            Entry::Occupied(slot) => {
                // Repeating the same answer doesn't make it ambiguous.
                if *slot.get() != answer {
                    ambiguous.insert((u.start, u.end));
                }
            }
        }
    }
    OracleShape {
        named_at,
        ambiguous,
    }
}

fn assembly_decl(use_: &ProjectUse) -> Option<AssemblyDecl> {
    match (&use_.assembly, &use_.full_name) {
        (Some(assembly), Some(full_name)) => Some(AssemblyDecl {
            assembly: assembly.clone(),
            kind: use_.symbol_kind.clone(),
            is_constructor: use_.is_constructor,
            // Our names are logical (`op_Addition`), FCS's rendering is not
            // (`Operators.(+)`): compare in our domain.
            full_name: logical_full_name(full_name, &use_.name, use_.logical_name.as_deref()),
            leaf: exact_leaf(
                use_.symbol_kind.as_deref(),
                &use_.name,
                use_.logical_name.as_deref(),
            ),
            structural: use_.declaring.as_ref().map(|declaring| StructuralName {
                declaring: declaring.clone(),
                leaf: use_.name.clone(),
                leaf_arity: use_.generic_arity,
            }),
        }),
        (Some(_), None) | (None, Some(_)) | (None, None) => None,
    }
}

/// Collect FCS records that introduce names available without qualification.
fn oracle_binders(file_uses: &FileUses) -> Vec<OracleBinder> {
    // Look at uses too. FCS reports a type parameter's declaration as a
    // use of the parameter that points back to itself.
    file_uses
        .uses
        .iter()
        .filter(|u| u.start < u.end)
        .filter_map(|u| {
            let value_kind = u.value.as_ref().and_then(|v| v.kind).map(ValueKind::label);
            let class = OracleBinderClass::of_symbol_kind(u.symbol_kind.as_deref(), value_kind)?;
            Some(OracleBinder {
                name: u.name.clone(),
                range: text_range(u.start, u.end),
                class,
                compiler_generated: u.is_compiler_generated,
                decl: match &u.decl {
                    UseDecl::InProject(site)
                        if path_key(&site.file) == path_key(&file_uses.path) =>
                    {
                        Some(text_range(site.start, site.end))
                    }
                    UseDecl::InProject(_) | UseDecl::Unlocated | UseDecl::OutsideProject(_) => None,
                },
            })
        })
        .flat_map(OracleBinder::witnessed)
        .collect()
}

fn text_range(start: usize, end: usize) -> TextRange {
    TextRange::new(
        u32::try_from(start).expect("offset fits u32").into(),
        u32::try_from(end).expect("offset fits u32").into(),
    )
}

/// Record each name FCS saw being introduced that Borzoi didn't account for.
fn add_unmodelled_binders(
    loaded: &LoadedProject,
    file_idx: usize,
    file_uses: &FileUses,
    comparison: &mut Comparison,
) {
    let rf = loaded.resolved.file(file_idx);
    let root = loaded.parses.files()[file_idx].file.syntax();
    for binder in unmodelled_binders(rf, root, &oracle_binders(file_uses)) {
        let path = loaded.parses.paths()[file_idx].clone();
        comparison.record(LedgerItem {
            file: path.clone(),
            range: range_pair(binder.range),
            name: binder.name.clone(),
            outcome: ItemOutcome::UnmodelledBinder(binder.class),
        });
        comparison
            .unmodelled_binders
            .push(UnmodelledBinderSite { file: path, binder });
    }
}

fn add_reverse_divergences(
    loaded: &LoadedProject,
    fcs_files: &[(usize, &FileUses, ServedMembers)],
    comparison: &mut Comparison,
) {
    for (file_idx, file_uses, members) in fcs_files {
        let rf = loaded.resolved.file(*file_idx);
        // Apply the same rule as the forward check. A constructor record
        // can name the constructed type even when the written name refers
        // to something else, so it can't confirm a resolution to that type.
        let shape = oracle_shape(file_uses);
        // Check each source of LSP answers. `ServedMembers::from_inference`
        // already excluded members the resolver covered.
        let mut answers: Vec<(TextRange, Resolution)> = rf
            .resolutions()
            .iter()
            .chain(rf.attribute_resolutions().iter())
            .map(|(range, res)| (*range, *res))
            .chain(members.iter())
            .filter(|(_, res)| is_concrete_resolution(*res))
            .collect();
        answers.sort_by_key(|(range, _)| range_pair(*range));
        for (range, res) in answers {
            let (start, end) = range_pair(range);
            if file_uses
                .uses
                .iter()
                .filter(|u| shape.is_unshadowed(u))
                .any(|u| fcs_use_confirms_resolution(loaded, *file_idx, u, start, end, res))
            {
                continue;
            }
            let covering_oracles: Vec<String> = file_uses
                .uses
                .iter()
                .filter(|u| fcs_use_covers_range(u, start, end))
                .map(describe_fcs_target)
                .collect();
            // FCS can omit a definition or a repeated binding. For example,
            // in `fun (A _n | B _n) -> _n` it can omit the second `_n`
            // because the name starts with an underscore. Count those
            // omissions separately.
            //
            // Check the exact range. FCS also invents an `_arg1` parameter
            // spanning the whole pattern. Its record tells us nothing
            // about either `_n` inside the pattern.
            let fcs_reported_exact_range = file_uses
                .uses
                .iter()
                .any(|u| u.start == start && u.end == end);
            let outcome = if !fcs_reported_exact_range
                && is_defining_occurrence(loaded, *file_idx, res, start, end)
            {
                ItemOutcome::UnoracledDefinition
            } else if !fcs_reported_exact_range && rf.is_or_pattern_alias(range) {
                ItemOutcome::UnoracledOrPatternAlias
            } else {
                comparison.reverse_divergences.push(ReverseDivergence {
                    file: loaded.parses.paths()[*file_idx].clone(),
                    range: (start, end),
                    actual: resolution_summary(loaded, *file_idx, res),
                    covering_oracles,
                });
                ItemOutcome::ReverseDivergence
            };
            comparison.record(LedgerItem {
                file: loaded.parses.paths()[*file_idx].clone(),
                range: (start, end),
                name: loaded.parses.texts()[*file_idx]
                    .get(start..end)
                    .unwrap_or("<out of range>")
                    .to_string(),
                outcome,
            });
        }
    }
}

/// Is `start..end` the definition of the name we resolved there?
fn is_defining_occurrence(
    loaded: &LoadedProject,
    file_idx: usize,
    res: Resolution,
    start: usize,
    end: usize,
) -> bool {
    matches!(
        res,
        Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. }
    ) && resolution_def(loaded, file_idx, res).is_some_and(|(def_file_idx, def)| {
        def_file_idx == file_idx && range_pair(def.range) == (start, end)
    })
}

fn is_concrete_resolution(res: Resolution) -> bool {
    matches!(
        res,
        Resolution::Local(_)
            | Resolution::Item(_)
            | Resolution::EarlierFileType { .. }
            | Resolution::Entity(_)
            | Resolution::Member { .. }
            | Resolution::UnionCase { .. }
    )
}

fn fcs_use_confirms_resolution(
    loaded: &LoadedProject,
    file_idx: usize,
    use_: &ProjectUse,
    start: usize,
    end: usize,
    res: Resolution,
) -> bool {
    if !fcs_use_covers_range(use_, start, end) {
        return false;
    }
    match res {
        Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let UseDecl::InProject(expected) = &use_.decl else {
                return false;
            };
            resolution_def(loaded, file_idx, res).is_some_and(|(actual_file_idx, def)| {
                path_key(&loaded.parses.paths()[actual_file_idx]) == path_key(&expected.file)
                    && range_pair(def.range) == (expected.start, expected.end)
            })
        }
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => {
            assembly_decl(use_).is_some_and(|expected| {
                assembly_resolution_confirms_decl(&loaded.assembly_env, res, &expected)
            })
        }
        Resolution::Deferred(_) | Resolution::Unresolved => false,
    }
}

/// Return an alternative spelling of the expected name when we can verify
/// the declaring type. If FCS supplied no structural name, we can compare
/// only the name as printed.
fn certified_expected(
    env: &AssemblyEnv,
    res: Resolution,
    expected: &AssemblyDecl,
) -> Option<String> {
    certified_structural(env, res, expected.structural.as_ref()?)
}

fn assembly_resolution_confirms_decl(
    env: &AssemblyEnv,
    res: Resolution,
    expected: &AssemblyDecl,
) -> bool {
    let actual = assembly_resolution_decl(env, res);
    if !assembly_names_agree(env, res, &actual, expected) {
        return false;
    }
    // An exact name names the record's own declaration, so the record must be
    // of our answer's sort ([`kind_admits`]) and name it identifier by
    // identifier ([`assembly_full_name_agrees_for`]).
    let exact = kind_admits(env, res, expected)
        && assembly_full_name_agrees_for(env, res, &actual.full_name, expected);
    // The prefix rule: FCS naming a declaration *below* the entity we
    // resolved, whatever its sort. The oracle's rendered name and the
    // structural one it certifies are both candidates, since the rendering is
    // exactly where the arity decoration would break it.
    let mut candidates = vec![expected.full_name.clone()];
    candidates.extend(certified_expected(env, res, expected));
    let below = match res {
        Resolution::Entity(_) => candidates.iter().any(|expected_full| {
            expected_full
                .strip_prefix(&actual.full_name)
                .is_some_and(|tail| tail.starts_with('.'))
        }),
        Resolution::Member { .. }
        | Resolution::UnionCase { .. }
        | Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => false,
    };
    exact || below
}

fn fcs_use_covers_range(use_: &ProjectUse, start: usize, end: usize) -> bool {
    use_.start != use_.end && use_.start <= start && end <= use_.end
}

fn describe_fcs_target(use_: &ProjectUse) -> String {
    match &use_.decl {
        UseDecl::InProject(decl) => {
            return format!(
                "project {}:{}..{}",
                decl.file.display(),
                decl.start,
                decl.end
            );
        }
        UseDecl::OutsideProject(file) if assembly_decl(use_).is_none() => {
            return format!("declared outside the project at {}", file.display());
        }
        UseDecl::OutsideProject(_) | UseDecl::Unlocated => {}
    }
    if let Some(decl) = assembly_decl(use_) {
        return format!("assembly {} full_name {}", decl.assembly, decl.full_name);
    }
    match (&use_.assembly, &use_.full_name) {
        (Some(assembly), None) => format!("partial assembly {assembly} without full_name"),
        (None, Some(full_name)) => format!("partial full_name {full_name} without assembly"),
        (Some(assembly), Some(full_name)) => {
            format!("assembly {assembly} full_name {full_name}")
        }
        (None, None) => "no oracle declaration".to_string(),
    }
}

fn resolution_summary(loaded: &LoadedProject, file_idx: usize, res: Resolution) -> String {
    match res {
        Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            match resolution_def(loaded, file_idx, res) {
                Some((actual_file_idx, def)) => format!(
                    "project {:?} at {}:{}..{}",
                    def.spelling(&loaded.assembly_env),
                    loaded.parses.paths()[actual_file_idx].display(),
                    u32::from(def.range.start()),
                    u32::from(def.range.end())
                ),
                None => format!("{res:?} (no project def)"),
            }
        }
        Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. } => {
            let actual = assembly_resolution_decl(&loaded.assembly_env, res);
            format!(
                "assembly {} full_name {}",
                actual.assembly, actual.full_name
            )
        }
        Resolution::Deferred(_) | Resolution::Unresolved => format!("{res:?}"),
    }
}

/// An `open` in the file and the changes it made to name lookup. This
/// includes implicit opens at namespace headers.
#[derive(Debug, Clone)]
pub struct ExplainedOpen {
    /// Byte offsets from the start of the file. The end is exclusive.
    pub range: (usize, usize),
    /// For `open System.IO`, this is `["System", "IO"]`. For `open type`,
    /// it gives the path to the type. Names use F#'s `idText` spelling.
    pub path: Vec<String>,
    /// Whether the declaration uses `open type`.
    pub is_type: bool,
    /// True when a `namespace N` block brings in earlier declarations
    /// from `N`. In that case, `range` points to `N` in the header.
    pub implicit: bool,
    /// The effects the resolver recorded for this `open`. See [`OpenOpacity`].
    pub opacity: OpenOpacity,
}

/// How Borzoi resolved a name and which `open` declarations appear in its
/// file. [`explain_token`] includes every `open`, even those in other scopes.
///
/// For example, suppose Borzoi deferred resolving `List` in `List.replicate`.
/// Look for an earlier `open` in the same block or an enclosing module.
/// If the trace flags `open TypeEquality`, try removing it in a copy and
/// running the query again. The flag alone can't tell you whether that
/// `open` affected `List`.
///
/// Some deferrals need more context. For instance, resolving `Member` in
/// `value.Member` can require knowing the type of `value` even in a file
/// with no `open` declarations.
#[derive(Debug, Clone)]
pub struct TokenExplanation {
    /// Byte range `start..end` for the smallest recorded resolution at the
    /// requested position, or `None` if the resolver recorded nothing there.
    pub token_range: Option<(usize, usize)>,
    /// Source text in [`Self::token_range`], or an empty string if absent.
    pub token_text: String,
    /// The resolver's answer, including any reason for deferring.
    pub resolution: Option<Resolution>,
    /// The declaration's location in the project, its full name in an
    /// assembly, or a message explaining that no target was found.
    pub resolution_summary: String,
    /// All the file's explicit and implicit opens in source order.
    pub opens: Vec<ExplainedOpen>,
}

impl TokenExplanation {
    /// List the opens that [`OpenOpacity::perturbs_resolution`] flags, in
    /// source order. A flag can mean that an `open` helped resolve a name.
    /// An unflagged `open` can still affect a particular token. For example,
    /// an `open` between an attribute's type definition and a use of the
    /// attribute in the same file can make the resolver defer that use.
    pub fn perturbing_opens(&self) -> Vec<&ExplainedOpen> {
        self.opens
            .iter()
            .filter(|o| o.opacity.perturbs_resolution())
            .collect()
    }

    /// Format the resolution and the list of opens as a multi-line report.
    /// For a deferred name, include suggestions for investigating it.
    pub fn render(&self) -> String {
        let mut out = String::new();
        match self.token_range {
            Some((s, e)) => {
                let _ = writeln!(out, "token {:?} @ {s}..{e}", self.token_text);
            }
            None => {
                let _ = writeln!(out, "(no resolution recorded at this position)");
            }
        }
        let _ = writeln!(out, "  resolution: {}", self.resolution_summary);
        if self.opens.is_empty() {
            let _ = writeln!(out, "  opens: (none)");
        } else {
            let _ = writeln!(out, "  opens (source order):");
            for o in &self.opens {
                let kind = if o.implicit {
                    "implicit open of the enclosing namespace"
                } else if o.is_type {
                    "open type"
                } else {
                    "open"
                };
                let effect = if o.opacity.perturbs_resolution() {
                    let mut flags = Vec::new();
                    if o.opacity.opaque_value {
                        flags.push("opaque_value");
                    }
                    if o.opacity.opaque_dotted {
                        flags.push("opaque_dotted");
                    }
                    if o.opacity.unmodelled {
                        flags.push("unmodelled");
                    }
                    if o.opacity.staled_earlier {
                        flags.push("staled_earlier");
                    }
                    if o.opacity.imported_deferred {
                        flags.push("imported_deferred");
                    }
                    if o.opacity.added_reading {
                        flags.push("added_reading");
                    }
                    format!("PERTURBS [{}]", flags.join(", "))
                } else {
                    // Even an unflagged open can affect an attribute use.
                    "(no modeled per-open effect)".to_string()
                };
                let _ = writeln!(
                    out,
                    "    {kind} {} @ {}..{} — {effect}",
                    o.path.join("."),
                    o.range.0,
                    o.range.1,
                );
            }
        }
        // A member access can defer even in a file with no opens.
        if matches!(self.resolution, Some(Resolution::Deferred(_))) {
            let perturbing = self.perturbing_opens();
            let mut note = String::from("  note: token is Deferred. ");
            if perturbing.is_empty() {
                note.push_str("The resolver flagged no opens.");
            } else {
                let list: Vec<String> = perturbing
                    .iter()
                    .map(|o| format!("{} @ {}..{}", o.path.join("."), o.range.0, o.range.1))
                    .collect();
                note.push_str(&format!(
                    "The resolver flagged {} open(s) [{}].\n    \
                     The flags alone can't tell you why this name was deferred.\n    \
                     For a HEAD like `List` in `List.replicate`, look for an earlier `open` in the \
                     same block or an enclosing module.\n    \
                     Try removing that `open` in a copy of the file and running the query again.",
                    perturbing.len(),
                    list.join(", "),
                ));
            }
            note.push_str(
                "\n    A member TAIL like `Member` in `value.Member` waits for type inference \
                 regardless of any `open`.\n    \
                 For `[<Attr>]`, even an unflagged `open` between the attribute's definition \
                 and its use in the same file can cause a deferral.\n    \
                 Check the scope too. An earlier `open` in a separate block may be out of scope.",
            );
            let _ = writeln!(out, "{note}");
        }
        out
    }
}

/// Look up the smallest resolution covering `byte` and list the file's
/// opens. Both `file_idx` (in compile order) and the byte offset within
/// that file start at zero. The query uses the project as loaded, so reload
/// it before investigating an edit.
///
/// If the resolver recorded nothing at that position,
/// [`TokenExplanation::resolution`] is `None`. You still get the list of opens.
///
/// # Panics
///
/// Panics if `file_idx` is outside the project's file list.
pub fn explain_token(loaded: &LoadedProject, file_idx: usize, byte: usize) -> TokenExplanation {
    let file = loaded.resolved.file(file_idx);
    let text = &loaded.parses.texts()[file_idx];
    let (token_range, token_text, resolution, resolution_summary) =
        match smallest_resolution_with_range(file, byte) {
            Some((range, res)) => {
                let (s, e) = range_pair(range);
                (
                    Some((s, e)),
                    text.get(s..e).unwrap_or("").to_string(),
                    Some(res),
                    resolution_summary(loaded, file_idx, res),
                )
            }
            None => (
                None,
                String::new(),
                None,
                "(no resolution recorded here)".to_string(),
            ),
        };
    let opens = file
        .resolution_trace()
        .opens
        .iter()
        .map(|o| ExplainedOpen {
            range: range_pair(o.range),
            path: o.path.clone(),
            is_type: o.is_type,
            implicit: o.implicit,
            opacity: o.opacity,
        })
        .collect();
    TokenExplanation {
        token_range,
        token_text,
        resolution,
        resolution_summary,
        opens,
    }
}

fn resolution_def(
    loaded: &LoadedProject,
    file_idx: usize,
    res: Resolution,
) -> Option<(usize, &Def)> {
    loaded
        .resolved
        .file(file_idx)
        .resolved_def(res)
        .map(|def| (file_idx, def))
        .or_else(|| loaded.resolved.item_def(res))
}

fn range_pair(range: TextRange) -> (usize, usize) {
    (
        u32::from(range.start()) as usize,
        u32::from(range.end()) as usize,
    )
}

/// Find `.fsproj` files below `root`, in sorted order. This discards errors,
/// so an empty result can also mean that `root` was unreadable.
/// Use [`collect_fsprojs_with_diagnostics`] if you need to check for errors.
pub fn collect_fsprojs(root: &Path) -> Vec<PathBuf> {
    collect_fsprojs_with_diagnostics(root).projects
}

/// List the `.fsproj` files below `root` and any errors encountered while
/// searching. The search skips symlinks and directories named `.git`,
/// `target`, `artifacts`, `bin` or `obj`. Both lists are sorted by path.
pub fn collect_fsprojs_with_diagnostics(root: &Path) -> FsprojCollection {
    let mut collection = FsprojCollection::default();
    collect_fsprojs_into(root, &mut collection);
    collection.projects.sort();
    collection.errors.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then(a.operation.cmp(&b.operation))
            .then(a.message.cmp(&b.message))
    });
    collection
}

/// Which projects [`run_project_corpus_diff_with_options`] should visit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCandidates {
    /// Number of projects found or listed before sampling.
    pub discovered: usize,
    /// Whether discovery errors should fail the run.
    pub exhaustive: bool,
    /// Skip a project if its `Compile` list contains more than this many files.
    pub max_files: Option<NonZeroUsize>,
    /// Projects to visit, in order. The runner can still skip a project
    /// during loading or type checking.
    pub visited: Vec<PathBuf>,
    /// Errors encountered while searching for projects, even in directories
    /// where no projects were selected.
    pub discovery_errors: Vec<ProjectDiscoveryError>,
}

/// Select projects from `BORZOI_PROJECT_LIST` or search the directory in
/// `BORZOI_PROJECT_CORPUS`. Setting neither selects no projects. Setting
/// both is an error. See [`ProjectCandidateSettings`] for sampling options.
pub fn project_candidates_from_env() -> Result<ProjectCandidates, ProjectCandidateSettingsError> {
    ProjectCandidateSettings::from_env().map(project_candidates_from_settings)
}

/// Select every project in an explicit list. For a directory, sort the
/// paths and advance by `stride` entries at a time, starting with the first.
/// Apply `limit` to that sample.
///
/// For example, with five projects `A` to `E`, a stride of two selects
/// `A`, `C` and `E`. A limit of two then leaves `A` and `C`.
pub fn project_candidates_from_settings(settings: ProjectCandidateSettings) -> ProjectCandidates {
    match settings.source {
        ProjectCandidateSource::None => ProjectCandidates {
            discovered: 0,
            exhaustive: settings.exhaustive,
            max_files: settings.max_files,
            visited: Vec::new(),
            discovery_errors: Vec::new(),
        },
        ProjectCandidateSource::List(projects) => ProjectCandidates {
            discovered: projects.len(),
            exhaustive: settings.exhaustive,
            max_files: settings.max_files,
            visited: projects,
            discovery_errors: Vec::new(),
        },
        ProjectCandidateSource::Corpus(root) => {
            let collection = collect_fsprojs_with_diagnostics(&root);
            let discovered = collection.projects.len();
            let visited = collection
                .projects
                .into_iter()
                .step_by(settings.stride.get())
                .take(settings.limit.map(NonZeroUsize::get).unwrap_or(usize::MAX))
                .collect();
            ProjectCandidates {
                discovered,
                exhaustive: settings.exhaustive,
                max_files: settings.max_files,
                visited,
                discovery_errors: collection.errors,
            }
        }
    }
}

/// How to choose the projects to visit.
///
/// By default, a directory search selects one project in 13. Set
/// `BORZOI_PROJECT_EXHAUSTIVE=1` to check every project and fail the run
/// if any part of the directory tree is unreadable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCandidateSettings {
    pub source: ProjectCandidateSource,
    /// For an exhaustive run, set `stride` to one and omit both limits.
    pub exhaustive: bool,
    /// Step size when sampling a directory (`BORZOI_PROJECT_STRIDE`).
    pub stride: NonZeroUsize,
    /// Maximum sample size for a directory (`BORZOI_PROJECT_LIMIT`).
    pub limit: Option<NonZeroUsize>,
    /// Maximum number of `Compile` files per project, including projects
    /// from an explicit list (`BORZOI_PROJECT_MAX_FILES`).
    pub max_files: Option<NonZeroUsize>,
}

impl ProjectCandidateSettings {
    /// Read the selection settings without searching for projects yet.
    pub fn from_env() -> Result<Self, ProjectCandidateSettingsError> {
        Self::from_raw_env(ProjectCandidateRawEnv::current())
    }

    /// Parse supplied values without reading the process environment. For
    /// an exhaustive run, reject either limit or a stride other than one.
    pub fn from_raw_env(
        raw: ProjectCandidateRawEnv,
    ) -> Result<Self, ProjectCandidateSettingsError> {
        let source = match (raw.project_list, raw.project_corpus) {
            (Some(_), Some(_)) => return Err(ProjectCandidateSettingsError::MultipleSources),
            (Some(list), None) => {
                ProjectCandidateSource::List(std::env::split_paths(&list).collect())
            }
            (None, Some(root)) => ProjectCandidateSource::Corpus(PathBuf::from(root)),
            (None, None) => ProjectCandidateSource::None,
        };
        let exhaustive = parse_exhaustive(raw.exhaustive)?;
        let explicit_stride = parse_nonzero("BORZOI_PROJECT_STRIDE", raw.stride)?;
        let stride = explicit_stride.unwrap_or_else(|| {
            if exhaustive {
                NonZeroUsize::new(1).expect("1 is non-zero")
            } else {
                NonZeroUsize::new(13).expect("13 is non-zero")
            }
        });
        let limit = parse_nonzero("BORZOI_PROJECT_LIMIT", raw.limit)?;
        let max_files = parse_nonzero("BORZOI_PROJECT_MAX_FILES", raw.max_files)?;

        if exhaustive {
            if explicit_stride.is_some_and(|s| s.get() != 1) {
                return Err(ProjectCandidateSettingsError::ExhaustiveStride { stride });
            }
            if let Some(limit) = limit {
                return Err(ProjectCandidateSettingsError::ExhaustiveLimit { limit });
            }
            if let Some(max_files) = max_files {
                return Err(ProjectCandidateSettingsError::ExhaustiveMaxFiles { max_files });
            }
        }

        Ok(Self {
            source,
            exhaustive,
            stride,
            limit,
            max_files,
        })
    }
}

/// Where to look for F# projects. Supply an absolute path for each project
/// in a list or for the directory to search. The runner passes the resulting
/// paths straight to the MSBuild evaluator, which requires absolute paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectCandidateSource {
    /// Neither source was set. The runner will visit no projects.
    None,
    /// A list of `.fsproj` paths from `BORZOI_PROJECT_LIST`. Separate paths
    /// with `:` on Unix or `;` on Windows.
    List(Vec<PathBuf>),
    /// The directory in `BORZOI_PROJECT_CORPUS`. See [`collect_fsprojs`].
    Corpus(PathBuf),
}

/// Environment values for [`ProjectCandidateSettings::from_raw_env`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectCandidateRawEnv {
    pub project_list: Option<OsString>,
    pub project_corpus: Option<OsString>,
    pub exhaustive: Option<OsString>,
    pub stride: Option<OsString>,
    pub limit: Option<OsString>,
    pub max_files: Option<OsString>,
}

impl ProjectCandidateRawEnv {
    /// Read the project selection variables without parsing them.
    pub fn current() -> Self {
        Self {
            project_list: std::env::var_os("BORZOI_PROJECT_LIST"),
            project_corpus: std::env::var_os("BORZOI_PROJECT_CORPUS"),
            exhaustive: std::env::var_os("BORZOI_PROJECT_EXHAUSTIVE"),
            stride: std::env::var_os("BORZOI_PROJECT_STRIDE"),
            limit: std::env::var_os("BORZOI_PROJECT_LIMIT"),
            max_files: std::env::var_os("BORZOI_PROJECT_MAX_FILES"),
        }
    }
}

/// The result of reading options for project loading and LSP requests.
pub type ProjectCorpusRunOptionsResult =
    Result<ProjectCorpusRunOptions, ProjectCorpusRunOptionsError>;

/// Read MSBuild properties and the handler sampling interval from the
/// environment. The caller supplies the hostfxr helper separately.
pub fn project_corpus_run_options_from_env() -> ProjectCorpusRunOptionsResult {
    ProjectCorpusRunOptions::from_raw_env(ProjectCorpusRunOptionsRawEnv::current())
}

impl ProjectCorpusRunOptions {
    /// Read the same options as [`project_corpus_run_options_from_env`].
    pub fn from_env() -> ProjectCorpusRunOptionsResult {
        project_corpus_run_options_from_env()
    }

    /// Parse supplied values without reading the process environment.
    /// This leaves [`Self::hostfxr_helper`] unset.
    pub fn from_raw_env(
        raw: ProjectCorpusRunOptionsRawEnv,
    ) -> Result<Self, ProjectCorpusRunOptionsError> {
        Ok(Self {
            build_properties: parse_msbuild_properties(
                "BORZOI_PROJECT_MSBUILD_PROPERTIES",
                raw.msbuild_properties,
            )?,
            handler_sample_stride: parse_handler_stride(raw.handler_sample_stride)?,
            hostfxr_helper: HostfxrHelper::Unset,
        })
    }
}

/// Environment values for [`ProjectCorpusRunOptions::from_raw_env`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectCorpusRunOptionsRawEnv {
    /// `BORZOI_PROJECT_MSBUILD_PROPERTIES` accepts entries such as
    /// `Configuration=Release;Platform=AnyCPU`. Supply each name only
    /// once, even if capitalised differently.
    pub msbuild_properties: Option<OsString>,
    /// `BORZOI_HANDLER_SAMPLE_STRIDE` controls how often the runner sends
    /// the full set of LSP requests. Leave it at the default to reproduce
    /// the sample in the checked-in manifest.
    pub handler_sample_stride: Option<OsString>,
}

impl ProjectCorpusRunOptionsRawEnv {
    /// Read the MSBuild and handler settings without parsing them.
    pub fn current() -> Self {
        Self {
            msbuild_properties: std::env::var_os("BORZOI_PROJECT_MSBUILD_PROPERTIES"),
            handler_sample_stride: std::env::var_os("BORZOI_HANDLER_SAMPLE_STRIDE"),
        }
    }
}

/// Read the thresholds and manifest settings for [`check_project_corpus_run`]
/// from the `BORZOI_PROJECT_*` environment variables.
pub fn corpus_runner_config_from_env() -> Result<CorpusRunnerConfig, CorpusRunnerConfigError> {
    CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv::current())
}

impl CorpusRunnerConfig {
    /// Read the same settings as [`corpus_runner_config_from_env`].
    pub fn from_env() -> Result<Self, CorpusRunnerConfigError> {
        corpus_runner_config_from_env()
    }

    /// Parse supplied values without reading the process environment.
    /// A manifest requires both a root directory and zero allowed
    /// disagreements with FCS.
    ///
    /// ```
    /// use borzoi_corpus_diff::{BasisPoints, CorpusRunnerConfig, CorpusRunnerRawEnv};
    ///
    /// let config = CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
    ///     min_coverage: Some("9500".into()),
    ///     max_skipped_projects: Some("0".into()),
    ///     ..Default::default()
    /// }).unwrap();
    /// assert_eq!(config.min_coverage, BasisPoints::new(9500));
    /// assert_eq!(config.max_skipped_projects, Some(0));
    /// ```
    pub fn from_raw_env(raw: CorpusRunnerRawEnv) -> Result<Self, CorpusRunnerConfigError> {
        let max_divergences =
            parse_runner_usize("BORZOI_PROJECT_MAX_DIVERGENCES", raw.max_divergences)?.unwrap_or(0);
        let manifest = match (raw.manifest, raw.manifest_root) {
            (None, None) => None,
            (Some(path), Some(root)) => Some(ManifestConfig {
                path: PathBuf::from(path),
                root: PathBuf::from(root),
            }),
            (Some(_), None) | (None, Some(_)) => {
                return Err(CorpusRunnerConfigError::ManifestNeedsRoot);
            }
        };
        if manifest.is_some() && max_divergences != 0 {
            return Err(CorpusRunnerConfigError::ManifestWithDivergenceAllowance {
                max_divergences,
            });
        }
        Ok(Self {
            manifest,
            max_divergences,
            min_comparable_projects: parse_runner_nonzero(
                "BORZOI_PROJECT_MIN_COMPARABLE",
                raw.min_comparable_projects,
            )?,
            max_skipped_projects: parse_runner_usize(
                "BORZOI_PROJECT_MAX_SKIPPED",
                raw.max_skipped_projects,
            )?,
            max_skipped_project_rate: parse_runner_basis_points(
                "BORZOI_PROJECT_MAX_SKIPPED_BPS",
                raw.max_skipped_project_rate,
            )?,
            min_coverage: parse_runner_basis_points(
                "BORZOI_PROJECT_MIN_COVERAGE_BPS",
                raw.min_coverage,
            )?,
        })
    }
}

/// Environment values for [`CorpusRunnerConfig::from_raw_env`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CorpusRunnerRawEnv {
    /// `BORZOI_PROJECT_MANIFEST`
    pub manifest: Option<OsString>,
    /// `BORZOI_PROJECT_MANIFEST_ROOT`
    pub manifest_root: Option<OsString>,
    /// `BORZOI_PROJECT_MAX_DIVERGENCES`
    pub max_divergences: Option<OsString>,
    /// `BORZOI_PROJECT_MIN_COMPARABLE`
    pub min_comparable_projects: Option<OsString>,
    /// `BORZOI_PROJECT_MAX_SKIPPED`
    pub max_skipped_projects: Option<OsString>,
    /// `BORZOI_PROJECT_MAX_SKIPPED_BPS` in [`BasisPoints`].
    pub max_skipped_project_rate: Option<OsString>,
    /// `BORZOI_PROJECT_MIN_COVERAGE_BPS` in [`BasisPoints`].
    pub min_coverage: Option<OsString>,
}

impl CorpusRunnerRawEnv {
    /// Read the thresholds and manifest paths without parsing them.
    pub fn current() -> Self {
        Self {
            manifest: std::env::var_os("BORZOI_PROJECT_MANIFEST"),
            manifest_root: std::env::var_os("BORZOI_PROJECT_MANIFEST_ROOT"),
            max_divergences: std::env::var_os("BORZOI_PROJECT_MAX_DIVERGENCES"),
            min_comparable_projects: std::env::var_os("BORZOI_PROJECT_MIN_COMPARABLE"),
            max_skipped_projects: std::env::var_os("BORZOI_PROJECT_MAX_SKIPPED"),
            max_skipped_project_rate: std::env::var_os("BORZOI_PROJECT_MAX_SKIPPED_BPS"),
            min_coverage: std::env::var_os("BORZOI_PROJECT_MIN_COVERAGE_BPS"),
        }
    }
}

/// Why the runner rejected the thresholds or manifest settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CorpusRunnerConfigError {
    /// Only one of `BORZOI_PROJECT_MANIFEST` and `BORZOI_PROJECT_MANIFEST_ROOT`
    /// was set. The runner needs both to interpret paths in the manifest.
    ManifestNeedsRoot,
    /// `BORZOI_PROJECT_MAX_DIVERGENCES` must be zero when using a manifest.
    /// Otherwise an update could record a wrong answer as the expected one.
    ManifestWithDivergenceAllowance {
        max_divergences: usize,
    },
    InvalidUsize {
        key: &'static str,
        value: String,
    },
    InvalidNonZeroUsize {
        key: &'static str,
        value: String,
    },
    InvalidBasisPoints {
        key: &'static str,
        value: String,
    },
}

impl fmt::Display for CorpusRunnerConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ManifestNeedsRoot => write!(
                f,
                "set both BORZOI_PROJECT_MANIFEST and BORZOI_PROJECT_MANIFEST_ROOT, or neither"
            ),
            Self::ManifestWithDivergenceAllowance { max_divergences } => write!(
                f,
                "BORZOI_PROJECT_MANIFEST requires zero divergences, but \
                 BORZOI_PROJECT_MAX_DIVERGENCES={max_divergences}"
            ),
            Self::InvalidUsize { key, value } => {
                write!(f, "{key} must be a non-negative integer, got {value:?}")
            }
            Self::InvalidNonZeroUsize { key, value } => {
                write!(f, "{key} must be a positive integer, got {value:?}")
            }
            Self::InvalidBasisPoints { key, value } => {
                write!(
                    f,
                    "{key} must be a whole number of basis points from 0 to 10000 (9500 means 95%), got {value:?}"
                )
            }
        }
    }
}

impl std::error::Error for CorpusRunnerConfigError {}

/// Why the runner rejected an MSBuild property or handler sampling interval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectCorpusRunOptionsError {
    InvalidMsbuildProperty {
        key: &'static str,
        entry: String,
    },
    DuplicateMsbuildProperty {
        key: &'static str,
        first: String,
        second: String,
    },
    InvalidHandlerSampleStride {
        value: String,
    },
}

impl fmt::Display for ProjectCorpusRunOptionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHandlerSampleStride { value } => write!(
                f,
                "BORZOI_HANDLER_SAMPLE_STRIDE must be a positive integer, got {value:?}"
            ),
            Self::InvalidMsbuildProperty { key, entry } => write!(
                f,
                "{key} contains an invalid entry {entry:?}. Give each property a name and separate entries with semicolons, as in Configuration=Release;Platform=AnyCPU"
            ),
            Self::DuplicateMsbuildProperty { key, first, second } => write!(
                f,
                "{key} sets the same MSBuild property twice. Property names {first:?} and {second:?} match when compared without regard to case"
            ),
        }
    }
}

impl std::error::Error for ProjectCorpusRunOptionsError {}

/// Why the runner could not select projects with the supplied settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectCandidateSettingsError {
    MultipleSources,
    InvalidFlag { key: &'static str, value: String },
    InvalidNonZeroUsize { key: &'static str, value: String },
    ExhaustiveStride { stride: NonZeroUsize },
    ExhaustiveLimit { limit: NonZeroUsize },
    ExhaustiveMaxFiles { max_files: NonZeroUsize },
}

impl fmt::Display for ProjectCandidateSettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MultipleSources => write!(
                f,
                "set only one of BORZOI_PROJECT_LIST or BORZOI_PROJECT_CORPUS"
            ),
            Self::InvalidFlag { key, value } => {
                write!(f, "{key} is set to {value:?}. Unset it or use 0 or 1")
            }
            Self::InvalidNonZeroUsize { key, value } => {
                write!(f, "{key} must be a positive integer, got {value:?}")
            }
            Self::ExhaustiveStride { stride } => {
                write!(
                    f,
                    "BORZOI_PROJECT_EXHAUSTIVE=1 requires BORZOI_PROJECT_STRIDE=1, got {stride}"
                )
            }
            Self::ExhaustiveLimit { limit } => {
                write!(
                    f,
                    "unset BORZOI_PROJECT_LIMIT (currently {limit}) when using BORZOI_PROJECT_EXHAUSTIVE=1"
                )
            }
            Self::ExhaustiveMaxFiles { max_files } => {
                write!(
                    f,
                    "unset BORZOI_PROJECT_MAX_FILES (currently {max_files}) when using BORZOI_PROJECT_EXHAUSTIVE=1"
                )
            }
        }
    }
}

impl std::error::Error for ProjectCandidateSettingsError {}

fn parse_runner_usize(
    key: &'static str,
    value: Option<OsString>,
) -> Result<Option<usize>, CorpusRunnerConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.to_string_lossy();
    value
        .parse::<usize>()
        .map(Some)
        .map_err(|_| CorpusRunnerConfigError::InvalidUsize {
            key,
            value: value.to_string(),
        })
}

fn parse_runner_nonzero(
    key: &'static str,
    value: Option<OsString>,
) -> Result<Option<NonZeroUsize>, CorpusRunnerConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.to_string_lossy();
    value.parse::<NonZeroUsize>().map(Some).map_err(|_| {
        CorpusRunnerConfigError::InvalidNonZeroUsize {
            key,
            value: value.to_string(),
        }
    })
}

fn parse_runner_basis_points(
    key: &'static str,
    value: Option<OsString>,
) -> Result<Option<BasisPoints>, CorpusRunnerConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.to_string_lossy();
    let points = value
        .parse::<u16>()
        .map_err(|_| CorpusRunnerConfigError::InvalidBasisPoints {
            key,
            value: value.to_string(),
        })?;
    BasisPoints::new(points)
        .ok_or_else(|| CorpusRunnerConfigError::InvalidBasisPoints {
            key,
            value: value.to_string(),
        })
        .map(Some)
}

fn parse_msbuild_properties(
    key: &'static str,
    value: Option<OsString>,
) -> Result<HashMap<String, String>, ProjectCorpusRunOptionsError> {
    let Some(value) = value else {
        return Ok(HashMap::new());
    };
    let value = value.to_string_lossy();
    let mut properties = HashMap::new();
    let mut seen: HashMap<String, String> = HashMap::new();
    for raw_entry in value.split(';') {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((name, property_value)) = entry.split_once('=') else {
            return Err(ProjectCorpusRunOptionsError::InvalidMsbuildProperty {
                key,
                entry: entry.to_string(),
            });
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(ProjectCorpusRunOptionsError::InvalidMsbuildProperty {
                key,
                entry: entry.to_string(),
            });
        }
        let lower = name.to_ascii_lowercase();
        if let Some(first) = seen.insert(lower, name.to_string()) {
            return Err(ProjectCorpusRunOptionsError::DuplicateMsbuildProperty {
                key,
                first,
                second: name.to_string(),
            });
        }
        properties.insert(name.to_string(), property_value.trim().to_string());
    }
    Ok(properties)
}

fn parse_exhaustive(value: Option<OsString>) -> Result<bool, ProjectCandidateSettingsError> {
    let Some(value) = value else {
        return Ok(false);
    };
    let value = value.to_string_lossy();
    match value.as_ref() {
        "0" => Ok(false),
        "1" => Ok(true),
        other => Err(ProjectCandidateSettingsError::InvalidFlag {
            key: "BORZOI_PROJECT_EXHAUSTIVE",
            value: other.to_string(),
        }),
    }
}

fn parse_handler_stride(
    value: Option<OsString>,
) -> Result<Option<NonZeroUsize>, ProjectCorpusRunOptionsError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.to_string_lossy();
    value.parse::<NonZeroUsize>().map(Some).map_err(|_| {
        ProjectCorpusRunOptionsError::InvalidHandlerSampleStride {
            value: value.to_string(),
        }
    })
}

fn parse_nonzero(
    key: &'static str,
    value: Option<OsString>,
) -> Result<Option<NonZeroUsize>, ProjectCandidateSettingsError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.to_string_lossy();
    value.parse::<NonZeroUsize>().map(Some).map_err(|_| {
        ProjectCandidateSettingsError::InvalidNonZeroUsize {
            key,
            value: value.to_string(),
        }
    })
}

fn collect_fsprojs_into(dir: &Path, collection: &mut FsprojCollection) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            collection
                .errors
                .push(ProjectDiscoveryError::read_dir(dir, error));
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                collection
                    .errors
                    .push(ProjectDiscoveryError::read_entry(dir, error));
                continue;
            }
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                collection
                    .errors
                    .push(ProjectDiscoveryError::file_type(&path, error));
                continue;
            }
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if matches!(
                path.file_name().and_then(|s| s.to_str()),
                Some(".git" | "target" | "artifacts" | "bin" | "obj")
            ) {
                continue;
            }
            collect_fsprojs_into(&path, collection);
        } else if path.extension().and_then(|s| s.to_str()) == Some("fsproj") {
            collection.projects.push(path);
        }
    }
}

/// Fails, naming the file, if the temporary directory this run's test trees
/// are made in has a `temp_root::SEARCHED_NAMES` entry in or above it. An
/// unfiltered `cargo test -p` runs this library's unit tests first; the
/// harness's `temp_root` states what is and is not claimed (#1193).
#[cfg(test)]
#[test]
fn temp_root_holds_no_searched_file() {
    borzoi_oracle_harness::temp_root::assert_clean();
}

#[cfg(test)]
mod tests {
    use super::*;
    use borzoi_assembly::{EntityKind, UnionCases};
    use borzoi_sema::test_support::{assembly_full_name_agrees, canonical_assembly};
    use borzoi_sema::{DeclineSite, EntityHandle};
    use proptest::prelude::*;
    use std::ffi::OsString;

    fn bps(value: u16) -> BasisPoints {
        BasisPoints::new(value).expect("test basis points are in range")
    }

    fn write_fixture(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent dir");
        }
        std::fs::write(path, text).expect("write fixture file");
    }

    fn range(start: u32, end: u32) -> TextRange {
        TextRange::new(start.into(), end.into())
    }

    /// A concrete answer to stand in for one of inference's. Which *kind* it is
    /// does not matter to the filter under test — it admits or drops an entry on
    /// concreteness and containment alone — so this takes the one the fixture env
    /// can hand out.
    fn concrete_answer(env: &AssemblyEnv) -> Resolution {
        Resolution::Entity(fixture_handle(env, "Holder", 0, false))
    }

    /// A deferred member entry is not a commit.
    ///
    /// Inference's table is sealed wholesale to `Deferred(IncompleteAssemblies)`
    /// when the env's identity set is incomplete. Counting one would report a
    /// site as *compared* in the same breath as the comparison recorded it as a
    /// deferral — a coverage number claiming an answer that was never put to the
    /// oracle.
    #[test]
    fn a_deferred_member_entry_is_not_served() {
        let env = marker_fixture_env();
        let answer = concrete_answer(&env);
        let served = ServedMembers::from_inference(
            [
                (range(10, 16), answer),
                (
                    range(20, 26),
                    Resolution::Deferred(borzoi_sema::DeferredReason::IncompleteAssemblies),
                ),
            ],
            &[],
        );

        assert_eq!(
            served.iter().collect::<Vec<_>>(),
            vec![(range(10, 16), answer)]
        );
    }

    /// A member entry a concrete resolver answer *contains* is not served, so it
    /// is not graded either.
    ///
    /// At `System.Object.ReferenceEquals` the resolver answers across the whole
    /// path and inference also records the member token inside it. The LSP takes
    /// the smallest containing resolver answer first, so the inner entry is
    /// never reached; grading it too would compare one served answer twice and,
    /// where the oracle says nothing, report it as two reverse divergences.
    #[test]
    fn a_member_entry_a_resolver_answer_covers_is_not_served() {
        let env = marker_fixture_env();
        let answer = concrete_answer(&env);
        let covered = ServedMembers::from_inference([(range(43, 58), answer)], &[range(36, 58)]);
        assert_eq!(covered.iter().count(), 0);

        // Merely overlapping is not covering: a resolver answer that stops short
        // of the member name leaves it served.
        let uncovered = ServedMembers::from_inference([(range(43, 58), answer)], &[range(36, 42)]);
        assert_eq!(
            uncovered.iter().collect::<Vec<_>>(),
            vec![(range(43, 58), answer)]
        );
    }

    #[test]
    fn parser_matches_duplicate_basenames_by_full_path() {
        let root = PathBuf::from("/tmp/corpus_diff_parse");
        let a_path = root.join("A").join("Program.fs");
        let b_path = root.join("B").join("Program.fs");
        let a_src: Arc<str> = Arc::from("module A\nlet x = 1\n");
        let b_src: Arc<str> = Arc::from("module B\nlet y = A.x\n");
        let json = format!(
            r#"{{
  "Diagnostics": [],
  "Files": [
    {{
      "Path": "{}",
      "Diagnostics": [],
      "Uses": []
    }},
    {{
      "Path": "{}",
      "Diagnostics": [],
      "Uses": [
        {{
          "SymbolName": "x",
          "Range": {{ "File": "{}", "Start": {{ "Line": 2, "Col": 10 }}, "End": {{ "Line": 2, "Col": 11 }} }},
          "IsFromDefinition": false,
          "DeclRange": {{ "File": "{}", "Start": {{ "Line": 2, "Col": 4 }}, "End": {{ "Line": 2, "Col": 5 }} }},
          "Assembly": null,
          "FullName": null
        }}
      ]
    }}
  ]
}}"#,
            a_path.display(),
            b_path.display(),
            b_path.display(),
            a_path.display(),
        );
        let parsed = parse_project_uses(&json, &[(a_path.clone(), a_src), (b_path.clone(), b_src)])
            .expect("parse project uses");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[1].path, b_path);
        assert_eq!(
            parsed[1].uses[0].decl,
            UseDecl::InProject(DeclSite {
                file: a_path,
                start: 13,
                end: 14,
            })
        );
    }

    /// One `uses-project` file entry with a single use whose `DeclRange`
    /// names `decl_file`.
    fn one_use_json(path: &Path, decl_file: &str) -> String {
        format!(
            r#"{{
  "Diagnostics": [],
  "Files": [
    {{
      "Path": "{}",
      "Diagnostics": [],
      "Uses": [
        {{
          "SymbolName": "x",
          "Range": {{ "File": "{}", "Start": {{ "Line": 3, "Col": 8 }}, "End": {{ "Line": 3, "Col": 9 }} }},
          "IsFromDefinition": false,
          "DeclRange": {{ "File": "{}", "Start": {{ "Line": 2, "Col": 4 }}, "End": {{ "Line": 2, "Col": 5 }} }},
          "Assembly": null,
          "FullName": null
        }}
      ]
    }}
  ]
}}"#,
            path.display(),
            path.display(),
            decl_file.replace('\\', "\\\\"),
        )
    }

    /// A framework-dependent `fcs-dump` names a forwarded corelib type by its
    /// ref-pack facade, a self-contained one by the implementation assembly;
    /// our side always reads the facade. Same entity either way — but nothing
    /// else is folded together.
    #[test]
    fn corelib_facade_and_implementation_name_the_same_assembly() {
        assert_eq!(
            canonical_assembly("System.Private.CoreLib"),
            canonical_assembly("System.Runtime")
        );
        assert_ne!(
            canonical_assembly("System.Runtime"),
            canonical_assembly("System.Collections")
        );
    }

    /// FCS escapes identifiers that need it; that says nothing about which
    /// symbol was bound. Everything else must agree exactly — including the
    /// qualification, which `fcs-dump` supplies for the names FCS reports
    /// bare, and any *interior* backtick, which is part of the identifier.
    #[test]
    fn assembly_full_names_agree_modulo_backtick_quoting_only() {
        assert!(assembly_full_name_agrees(
            "Microsoft.FSharp.Core.Operators.not",
            "Microsoft.FSharp.Core.Operators.``not``"
        ));
        // A double-backtick-quoted identifier may contain a single backtick
        // (`lex.fsl`: only a doubled one closes the quote), so ``a`b`` and
        // ``ab`` are *different* members and must not collapse together.
        assert!(assembly_full_name_agrees("M.a`b", "M.``a`b``"));
        assert!(!assembly_full_name_agrees("M.a`b", "M.``ab``"));
        assert!(!assembly_full_name_agrees("M.ab", "M.``a`b``"));
        assert!(!assembly_full_name_agrees(
            "Microsoft.FSharp.Collections.Seq",
            "Seq"
        ));
        assert!(!assembly_full_name_agrees(
            "Microsoft.FSharp.Collections.Seq",
            "Microsoft.FSharp.Collections.List"
        ));
    }

    /// One `Demo.Holder` name held three ways at once — the generic type, a
    /// same-named non-generic type, and the companion module — plus a
    /// two-parameter `Demo.Pair` and a `Demo.Outer<'a>.Inner`. This is the
    /// candidate set an oracle declaration has to be certified *against*: every
    /// refusal the certification makes has a witness here.
    fn marker_fixture_env() -> AssemblyEnv {
        let generic_holder = fixture_entity("Holder", EntityKind::Class, 1, &["Empty"]);
        let plain_holder = fixture_entity("Holder", EntityKind::Class, 0, &["Empty"]);
        let module_holder = fixture_entity("Holder", EntityKind::Module, 0, &["Empty"]);
        let pair = fixture_entity("Pair", EntityKind::Class, 2, &["Empty"]);
        let mut outer = fixture_entity("Outer", EntityKind::Class, 1, &[]);
        // A nested type re-declares its encloser's type parameters in ECMA-335,
        // so `Inner` carries arity 1 without spelling one of its own.
        outer.nested_types = vec![fixture_entity("Inner", EntityKind::Class, 1, &["Empty"])];
        AssemblyEnv::from_entities(vec![
            generic_holder,
            plain_holder,
            module_holder,
            pair,
            outer,
        ])
    }

    pub(crate) fn fixture_entity(
        name: &str,
        kind: EntityKind,
        arity: usize,
        fields: &[&str],
    ) -> borzoi_assembly::Entity {
        borzoi_assembly::Entity {
            assembly: borzoi_assembly::AssemblyIdentity {
                name: "Demo".to_string(),
                version: borzoi_assembly::Version {
                    major: 1,
                    minor: 0,
                    build: 0,
                    revision: 0,
                },
                public_key_token: None,
            },
            namespace: vec!["Demo".to_string()],
            name: name.to_string(),
            kind,
            access: borzoi_assembly::Access::Public,
            is_sealed: false,
            generic_parameters: (0..arity).map(type_parameter).collect(),
            base_type: None,
            interfaces: vec![],
            members: fields.iter().map(|f| static_field(f)).collect(),
            skipped_members: vec![],
            method_def_tokens: vec![],
            nested_types: vec![],
            is_readonly: false,
            is_byref_like: false,
            is_struct: false,
            is_auto_open: false,
            is_require_qualified_access: false,
            metadata_name: Some(name.to_string()),
            marker_compiled_name: None,
            is_no_equality: false,
            is_no_comparison: false,
            is_structural_equality: false,
            is_structural_comparison: false,
            is_allow_null_literal: false,
            is_no_pia_local: false,
            obsolete: None,
            compiler_message: None,
            experimental: None,
            default_member: None,
            compiler_feature_required: vec![],
            source_name: None,
            extension_member_names: vec![],
            union_cases: UnionCases::Unknowable,
            union_case_makers: Vec::new(),
            static_extension_member_names: Vec::new(),
            is_extension_container: false,
            custom_attrs: vec![],
            abbreviation_target: None,
            definition_range: None,
            member_measures: borzoi_assembly::MemberMeasures::NotFSharp,
        }
    }

    fn type_parameter(index: usize) -> borzoi_assembly::TypeParameter {
        borzoi_assembly::TypeParameter {
            name: format!("T{index}"),
            variance: borzoi_assembly::Variance::Invariant,
            reference_type_constraint: false,
            value_type_constraint: false,
            default_constructor_constraint: false,
            is_unmanaged: false,
            allows_ref_struct: false,
            nullability: borzoi_assembly::Nullability::Oblivious,
            type_constraints: vec![],
            fsharp_constraints: borzoi_assembly::FSharpConstraints::Unknowable,
        }
    }

    fn static_field(name: &str) -> borzoi_assembly::Member {
        borzoi_assembly::Member::Field(borzoi_assembly::Field {
            name: name.to_string(),
            access: borzoi_assembly::Access::Public,
            ty: borzoi_assembly::TypeRef::Primitive(borzoi_assembly::Primitive::I4),
            is_static: true,
            is_init_only: false,
            is_volatile: false,
            is_literal: false,
            is_required: false,
            compiler_feature_required: vec![],
            obsolete: None,
            nullability: borzoi_assembly::Nullability::Oblivious,
            custom_attrs: vec![],
        })
    }

    /// The handle for `Demo.<name>` at `arity`, as a module or as a type.
    fn fixture_handle(env: &AssemblyEnv, name: &str, arity: usize, module: bool) -> EntityHandle {
        env.public_entities_named(&["Demo".to_string()], name)
            .into_iter()
            .find(|h| {
                env.entity(*h).generic_parameters.len() == arity && env.is_module(*h) == module
            })
            .unwrap_or_else(|| panic!("Demo.{name} at arity {arity} (module: {module})"))
    }

    /// An oracle declaration in assembly `Demo`: the name FCS *rendered*, plus
    /// the structural path it reported beside it. `path` is
    /// `(compiled name, arity)` per segment, outermost first. Its kind is
    /// `member`, which is also a constructor's, and its own name is `leaf`
    /// without the quotes FCS displays it in.
    fn oracle_decl(
        rendered: &str,
        path: &[(&str, usize)],
        leaf: &str,
        is_constructor: bool,
    ) -> AssemblyDecl {
        AssemblyDecl {
            assembly: "Demo".to_string(),
            kind: Some("member".to_string()),
            is_constructor,
            full_name: rendered.to_string(),
            leaf: Some(leaf.trim_matches('`').to_string()),
            structural: Some(StructuralName {
                declaring: DeclaringEntity {
                    namespace: vec!["Demo".to_string()],
                    path: path
                        .iter()
                        .map(|(name, arity)| ((*name).to_string(), *arity))
                        .collect(),
                    is_constructor,
                },
                leaf: leaf.to_string(),
                leaf_arity: None,
            }),
        }
    }

    /// A `Resolution::Member` naming `member` on `Demo.<name>`, with the name we
    /// would render for it.
    fn fixture_member(
        env: &AssemblyEnv,
        name: &str,
        arity: usize,
        module: bool,
        member: &str,
    ) -> (Resolution, String) {
        let parent = fixture_handle(env, name, arity, module);
        let idx = env
            .member(parent, member)
            .unwrap_or_else(|| panic!("member {member} on Demo.{name}"));
        let res = Resolution::Member { parent, idx };
        let decl = assembly_resolution_decl(env, res);
        (res, decl.full_name)
    }

    /// The oracle's rendering is never read: whatever type arguments FCS printed
    /// — underscore typars, an instantiation with dots and commas in it, a
    /// function type whose `->` looks like a closing bracket — the declaration
    /// compared is the structural one.
    #[test]
    fn the_rendering_is_ignored_and_the_structural_name_compared() {
        let env = marker_fixture_env();
        let (res, ours) = fixture_member(&env, "Holder", 1, false, "Empty");
        assert_eq!(ours, "Demo.Holder.Empty");
        for rendered in [
            "Demo.Holder<_>.Empty",
            "Demo.Holder<Demo.Thing>.Empty",
            "Demo.Holder<(Microsoft.FSharp.Core.int -> Microsoft.FSharp.Core.string)>.Empty",
            "Demo.Holder<Probe.A,B>.Empty",
        ] {
            let expected = oracle_decl(rendered, &[("Holder`1", 1)], "Empty", false);
            assert_eq!(
                certified_expected(&env, res, &expected).as_deref(),
                Some("Demo.Holder.Empty"),
                "{rendered}"
            );
            assert!(assembly_full_name_agrees_for(&env, res, &ours, &expected));
        }
    }

    /// `ImmutableArray<Probe.A,B>` is *one* argument whose type is named
    /// ``A,B``, and `Holder<(int -> string)>` closes no list at its first `>`.
    /// Reading an arity out of either rendering gets it wrong — 2 and 0 — which
    /// is why the arity comes from the oracle instead. A same-named type of the
    /// wrong arity must not certify.
    #[test]
    fn an_arity_that_only_the_rendering_supports_certifies_nothing() {
        let env = marker_fixture_env();
        let (pair_res, _) = fixture_member(&env, "Pair", 2, false, "Empty");
        // The comma-bearing rendering *looks* like two arguments, and `Pair`
        // does take two — but the oracle says the declaring entity has one.
        assert_eq!(
            certified_expected(
                &env,
                pair_res,
                &oracle_decl(
                    "Demo.Pair<Probe.A,B>.Empty",
                    &[("Holder`1", 1)],
                    "Empty",
                    false
                )
            ),
            None
        );
        // And the right arity on the right entity does certify.
        assert_eq!(
            certified_expected(
                &env,
                pair_res,
                &oracle_decl("Demo.Pair<_,_>.Empty", &[("Pair`2", 2)], "Empty", false)
            )
            .as_deref(),
            Some("Demo.Pair.Empty")
        );
        // A same-named entity of a different arity is a different declaration.
        assert_eq!(
            certified_expected(
                &env,
                pair_res,
                &oracle_decl("Demo.Pair<_>.Empty", &[("Pair`1", 1)], "Empty", false)
            ),
            None
        );
    }

    /// The pin the task asks for: a companion module's member stays a
    /// divergence against a generic declaring entity. A module has no type
    /// parameters, so it can never certify one — which is why the certification
    /// is done against our resolution rather than against a string.
    #[test]
    fn a_module_never_certifies_a_generic_declaring_entity() {
        let env = marker_fixture_env();
        let (module_res, module_ours) = fixture_member(&env, "Holder", 0, true, "Empty");
        assert_eq!(module_ours, "Demo.Holder.Empty");
        assert_eq!(
            certified_expected(
                &env,
                module_res,
                &oracle_decl("Demo.Holder<_>.Empty", &[("Holder`1", 1)], "Empty", false)
            ),
            None
        );
        // Nor does a same-named *type* of the wrong arity — `ImmutableArray`
        // and `ImmutableArray<'T>` are both real, and only one has `Empty`.
        let (plain_res, plain_ours) = fixture_member(&env, "Holder", 0, false, "Empty");
        assert_eq!(plain_ours, "Demo.Holder.Empty");
        assert_eq!(
            certified_expected(
                &env,
                plain_res,
                &oracle_decl("Demo.Holder<_>.Empty", &[("Holder`1", 1)], "Empty", false)
            ),
            None
        );
    }

    /// An *encloser* of the entity we resolved certifies too — the shape a union
    /// case takes, since a case with a field is a type nested in its union, so
    /// FCS declares the case in the union while we resolve the carrier below it.
    #[test]
    fn an_enclosing_entity_certifies_its_own_declaration() {
        let env = marker_fixture_env();
        let outer = fixture_handle(&env, "Outer", 1, false);
        let inner = env
            .children(outer)
            .iter()
            .copied()
            .find(|h| env.entity(*h).name == "Inner")
            .expect("Demo.Outer.Inner");
        let res = Resolution::Entity(inner);
        let ours = assembly_resolution_decl(&env, res).full_name;
        assert_eq!(ours, "Demo.Outer.Inner");
        assert!(assembly_resolution_confirms_decl(
            &env,
            res,
            &oracle_decl(
                "Demo.Outer<_>.Inner",
                // ECMA mangles the *delta*: `Inner` declares none of its own,
                // so it carries no suffix while its arity is the encloser's.
                &[("Outer`1", 1), ("Inner", 1)],
                "Inner",
                true
            )
        ));
        // The encloser's arity is its own, and a contradicting one certifies
        // nothing.
        assert!(!assembly_resolution_confirms_decl(
            &env,
            res,
            &oracle_decl(
                "Demo.Outer<_,_>.Inner",
                &[("Outer`2", 2), ("Inner", 2)],
                "Inner",
                true
            )
        ));
    }

    /// A declaring entity our resolution knows nothing about certifies nothing,
    /// however plausible its name.
    #[test]
    fn a_declaring_entity_outside_the_resolved_chain_is_refused() {
        let env = marker_fixture_env();
        let (res, _) = fixture_member(&env, "Holder", 1, false, "Empty");
        assert_eq!(
            certified_expected(
                &env,
                res,
                &oracle_decl("Demo.Other<_>.Empty", &[("Other`1", 1)], "Empty", false)
            ),
            None
        );
        // A namespace is not an entity we resolved either.
        assert_eq!(
            certified_expected(
                &env,
                res,
                &oracle_decl(
                    "Demo<_>.Holder.Empty",
                    &[("Holder", 1), ("Extra", 1)],
                    "Empty",
                    false
                )
            ),
            None
        );
    }

    /// The certified name is an *extra* accepted name, never a substituted one.
    /// FCS names a **constructor** use by its type — `System.Reflection.AssemblyName`
    /// — while its declaring entity and display name compose to
    /// `…AssemblyName.AssemblyName`; substituting turned 8 agreeing sites on
    /// `WoofWare.PawPrint.Domain` into divergences.
    #[test]
    fn a_certified_name_never_replaces_the_rendered_one() {
        let env = marker_fixture_env();
        let handle = fixture_handle(&env, "Holder", 1, false);
        let res = Resolution::Entity(handle);
        let ours = assembly_resolution_decl(&env, res).full_name;
        assert_eq!(ours, "Demo.Holder");
        let ctor = oracle_decl("Demo.Holder", &[("Holder`1", 1)], "Holder", true);
        // The composed name is not the one FCS gave, and would not match.
        assert_eq!(
            certified_expected(&env, res, &ctor).as_deref(),
            Some("Demo.Holder")
        );
        assert!(assembly_full_name_agrees_for(&env, res, &ours, &ctor));
        assert!(assembly_resolution_confirms_decl(&env, res, &ctor));
    }

    /// A **constructor of a nested type** is where composing declaring-plus-leaf
    /// gets the wrong name: FCS's declaring entity is the type itself, so
    /// `Dictionary`2.Enumerator` + `Enumerator` composes
    /// `Dictionary.Enumerator.Enumerator`. Its *rendering* carries ECMA arity
    /// mangling rather than a decoration, though, so it aligns with our chain
    /// end to end and names the type — measured from FCS on
    /// `System.Collections.Generic.Dictionary<int, string>.Enumerator()`.
    #[test]
    fn a_nested_constructors_rendering_names_its_type() {
        let mut outer = fixture_entity("Outer", EntityKind::Class, 2, &[]);
        outer.nested_types = vec![fixture_entity("Inner", EntityKind::Class, 2, &[])];
        let env = AssemblyEnv::from_entities(vec![outer]);
        let outer_handle = fixture_handle(&env, "Outer", 2, false);
        let inner = env
            .children(outer_handle)
            .iter()
            .copied()
            .find(|h| env.entity(*h).name == "Inner")
            .expect("Demo.Outer.Inner");
        let res = Resolution::Entity(inner);
        let ours = assembly_resolution_decl(&env, res).full_name;
        assert_eq!(ours, "Demo.Outer.Inner");
        let ctor = AssemblyDecl {
            assembly: "Demo".to_string(),
            kind: Some("member".to_string()),
            is_constructor: true,
            full_name: "Demo.Outer`2.Inner".to_string(),
            leaf: Some("Inner".to_string()),
            structural: Some(StructuralName {
                declaring: DeclaringEntity {
                    namespace: vec!["Demo".to_string()],
                    path: vec![("Outer`2".to_string(), 2), ("Inner".to_string(), 2)],
                    is_constructor: true,
                },
                leaf: "Inner".to_string(),
                leaf_arity: None,
            }),
        };
        assert_eq!(
            certified_expected(&env, res, &ctor).as_deref(),
            Some("Demo.Outer.Inner")
        );
        assert!(assembly_full_name_agrees_for(&env, res, &ours, &ctor));
    }

    /// The oracle's structural names are in the **compiled** domain and ours in
    /// the source one: a `[<CompiledName "ClrHolder">] type SourceHolder<'T>`
    /// declares its cases in `Renamed.ClrHolder` (measured), while
    /// `entity_full_name` says `Renamed.SourceHolder`. Both spellings name the
    /// same entity, so both certify — and what comes back is *our* name.
    #[test]
    fn a_compiled_name_still_names_the_entity_we_resolved() {
        let mut renamed = fixture_entity("ClrHolder", EntityKind::Union, 1, &["Case"]);
        renamed.source_name = Some("SourceHolder".to_string());
        let env = AssemblyEnv::from_entities(vec![renamed]);
        // The name index keys on the source spelling, which is how a consumer
        // finds it; the compiled one is what the oracle reports.
        let parent = fixture_handle(&env, "SourceHolder", 1, false);
        let idx = env.member(parent, "Case").expect("SourceHolder.Case");
        let res = Resolution::Member { parent, idx };
        let ours = assembly_resolution_decl(&env, res).full_name;
        assert_eq!(ours, "Demo.SourceHolder.Case");
        let case = AssemblyDecl {
            assembly: "Demo".to_string(),
            kind: Some("member".to_string()),
            is_constructor: false,
            full_name: "Demo.SourceHolder<_>.Case".to_string(),
            leaf: Some("Case".to_string()),
            structural: Some(StructuralName {
                declaring: DeclaringEntity {
                    namespace: vec!["Demo".to_string()],
                    path: vec![("ClrHolder".to_string(), 1)],
                    is_constructor: false,
                },
                leaf: "Case".to_string(),
                leaf_arity: None,
            }),
        };
        assert_eq!(
            certified_expected(&env, res, &case).as_deref(),
            Some("Demo.SourceHolder.Case")
        );
        assert!(assembly_full_name_agrees_for(&env, res, &ours, &case));
    }

    /// A union case agrees only with a record FCS reports **as a union case**.
    /// Its full name is rendered under its union exactly as a member's is under
    /// its type, so with the kind ignored a case committed where FCS bound a
    /// same-named static would read as agreement.
    #[test]
    fn a_union_case_agrees_only_with_a_union_case_record() {
        let mut union = fixture_entity("Holder", EntityKind::Union, 1, &[]);
        union.union_cases = UnionCases::Known(vec![borzoi_assembly::UnionCase::unread("Case", 0)]);
        let env = AssemblyEnv::from_entities(vec![union]);
        let holder = fixture_handle(&env, "Holder", 1, false);
        let res = Resolution::UnionCase {
            union: holder,
            case: env.union_case_index(holder, "Case").expect("Holder.Case"),
        };
        let ours = assembly_resolution_decl(&env, res);
        assert_eq!(ours.full_name, "Demo.Holder.Case");
        let record = |kind: &str| AssemblyDecl {
            kind: Some(kind.to_string()),
            ..oracle_decl("Demo.Holder<_>.Case", &[("Holder`1", 1)], "Case", false)
        };
        assert!(kind_admits(&env, res, &record("unioncase")));
        assert!(assembly_resolution_confirms_decl(
            &env,
            res,
            &record("unioncase")
        ));
        for other in ["member", "type", "field"] {
            assert!(!kind_admits(&env, res, &record(other)), "{other}");
            assert!(
                !assembly_resolution_confirms_decl(&env, res, &record(other)),
                "{other}"
            );
        }
    }

    /// Every oracle record sort the table grades: FCS's `SymbolKind`, and
    /// whether the record is a constructor's (kind `member`, named by its type).
    const RECORD_SORTS: [(Option<&str>, bool); 10] = [
        (Some("module"), false),
        (Some("type"), false),
        (Some("member"), false),
        (Some("member"), true),
        (Some("field"), false),
        (Some("unioncase"), false),
        (Some("namespace"), false),
        (Some("activepatterncase"), false),
        (Some("genericparameter"), false),
        (None, false),
    ];

    /// Our answer `res` against a record of every sort, each with our own
    /// rendered name or, when `structural` is given, with that rendering and
    /// declaring path, so that only the structural route can accept: exactly
    /// the sorts in `admitted` agree, on both comparators.
    fn assert_sorts_admitted(
        env: &AssemblyEnv,
        res: Resolution,
        structural: Option<(&str, &[(&str, usize)])>,
        admitted: &[(Option<&str>, bool)],
    ) {
        let ours = assembly_resolution_decl(env, res).full_name;
        let (rendered, path) = match structural {
            Some((rendered, path)) => (rendered.to_string(), Some(path)),
            None => (ours.clone(), None),
        };
        for (kind, is_constructor) in RECORD_SORTS {
            let structural = path.map(|path| StructuralName {
                declaring: DeclaringEntity {
                    namespace: vec!["Demo".to_string()],
                    path: path
                        .iter()
                        .map(|(name, arity)| ((*name).to_string(), *arity))
                        .collect(),
                    is_constructor,
                },
                leaf: ours.rsplit('.').next().expect("a leaf").to_string(),
                leaf_arity: None,
            });
            let record = AssemblyDecl {
                assembly: "Demo".to_string(),
                kind: kind.map(str::to_string),
                is_constructor,
                full_name: rendered.clone(),
                leaf: Some(ours.rsplit('.').next().expect("a leaf").to_string()),
                structural,
            };
            let want = admitted.contains(&(kind, is_constructor));
            assert_eq!(
                assembly_answer_agrees(env, res, &record),
                want,
                "{ours} against {kind:?} (constructor: {is_constructor})"
            );
            assert_eq!(
                assembly_resolution_confirms_decl(env, res, &record),
                want,
                "reverse: {ours} against {kind:?} (constructor: {is_constructor})"
            );
        }
    }

    /// An answer agrees only with a record of its own sort (#1337). A type and
    /// its companion module render one full name, so the name cannot say
    /// which of them FCS bound; the record's kind can.
    #[test]
    fn a_type_and_its_module_agree_only_with_their_own_sort() {
        let env = marker_fixture_env();
        let module = Resolution::Entity(fixture_handle(&env, "Holder", 0, true));
        let class = Resolution::Entity(fixture_handle(&env, "Holder", 0, false));
        assert_eq!(
            assembly_resolution_decl(&env, module).full_name,
            assembly_resolution_decl(&env, class).full_name
        );
        assert_sorts_admitted(&env, module, None, &[(Some("module"), false)]);
        assert_sorts_admitted(
            &env,
            class,
            None,
            &[(Some("type"), false), (Some("member"), true)],
        );
        // On the structural route, a member of the generic `Holder<'T>`,
        // whose rendering no answer of ours matches.
        let (member, _) = fixture_member(&env, "Holder", 1, false, "Empty");
        assert_sorts_admitted(
            &env,
            member,
            Some(("Demo.Holder<_>.Empty", &[("Holder`1", 1)])),
            &[(Some("member"), false), (Some("field"), false)],
        );
    }

    /// A module value and a nested module of the same name render one full
    /// name (#1337): each agrees only with its own sort.
    #[test]
    fn a_module_value_and_a_same_named_nested_module_agree_only_with_their_own_sort() {
        let mut outer = fixture_entity("Box", EntityKind::Module, 0, &["Twin"]);
        outer.nested_types = vec![fixture_entity("Twin", EntityKind::Module, 0, &[])];
        let env = AssemblyEnv::from_entities(vec![outer]);
        let parent = fixture_handle(&env, "Box", 0, true);
        let value = Resolution::Member {
            parent,
            idx: env.member(parent, "Twin").expect("Box.Twin"),
        };
        let nested = Resolution::Entity(
            env.children(parent)
                .iter()
                .copied()
                .find(|h| env.entity(*h).name == "Twin")
                .expect("module Box.Twin"),
        );
        assert_eq!(
            assembly_resolution_decl(&env, value).full_name,
            "Demo.Box.Twin"
        );
        assert_eq!(
            assembly_resolution_decl(&env, nested).full_name,
            "Demo.Box.Twin"
        );
        assert_sorts_admitted(
            &env,
            value,
            None,
            &[(Some("member"), false), (Some("field"), false)],
        );
        assert_sorts_admitted(&env, nested, None, &[(Some("module"), false)]);
    }

    /// A `Module` kind read from an assembly whose F# signature the projection
    /// could not read is fsc's IL marker, a guess at what FCS sees: such an
    /// entity agrees with no record, of either sort.
    #[test]
    fn a_module_the_projection_only_guessed_agrees_with_no_record() {
        let env = AssemblyEnv::from_assemblies_with_projection_knowability(vec![
            borzoi_sema::AssemblyProjectionInput {
                existence: borzoi_sema::ExistenceInput::Synthetic,
                path: PathBuf::from("Demo.dll"),
                roots: vec![fixture_entity("Holder", EntityKind::Module, 0, &[])],
                abbreviation_visibility: borzoi_sema::AbbreviationVisibility::Modelled,
                extension_index_unknowable: false,
                signature_non_authoritative: true,
                auto_opens: Vec::new(),
                manifest_identity: None,
                type_forwarders: Vec::new(),
                doc_id_dialect: None,
                has_assembly_references: None,
                qualified_names: None,
            },
        ]);
        let guessed = Resolution::Entity(fixture_handle(&env, "Holder", 0, true));
        assert_sorts_admitted(&env, guessed, None, &[]);
    }

    /// A union case agrees with a case record alone, whatever else shares its
    /// name.
    #[test]
    fn a_union_case_agrees_only_with_its_own_sort() {
        let mut union = fixture_entity("Choice", EntityKind::Union, 1, &[]);
        union.union_cases = UnionCases::Known(vec![borzoi_assembly::UnionCase::unread("Case", 0)]);
        let env = AssemblyEnv::from_entities(vec![union]);
        let choice = fixture_handle(&env, "Choice", 1, false);
        let case = Resolution::UnionCase {
            union: choice,
            case: env.union_case_index(choice, "Case").expect("Choice.Case"),
        };
        assert_sorts_admitted(&env, case, None, &[(Some("unioncase"), false)]);
        assert_sorts_admitted(
            &env,
            case,
            Some(("Demo.Choice<_>.Case", &[("Choice`1", 1)])),
            &[(Some("unioncase"), false)],
        );
    }

    /// The reverse check's prefix rule — FCS naming a declaration *below* the
    /// entity we resolved — reads no sort: what lies below a type may be of
    /// any.
    #[test]
    fn the_prefix_rule_reads_no_sort() {
        let env = marker_fixture_env();
        let module = Resolution::Entity(fixture_handle(&env, "Holder", 0, true));
        for kind in ["member", "field", "type"] {
            let below = AssemblyDecl {
                assembly: "Demo".to_string(),
                kind: Some(kind.to_string()),
                is_constructor: false,
                full_name: "Demo.Holder.Empty".to_string(),
                leaf: Some("Empty".to_string()),
                structural: None,
            };
            assert!(
                assembly_resolution_confirms_decl(&env, module, &below),
                "{kind}"
            );
            assert!(!assembly_answer_agrees(&env, module, &below), "{kind}");
        }
    }

    /// A nested type's arity mangling is a **delta** per segment, so
    /// ``Outer`1.Inner`1`` and ``Outer`2.Inner`` are different declarations that
    /// both total two parameters. Dropping the suffixes would collapse them and
    /// let a wrong resolution certify; each segment's running total is checked
    /// against the chain entity it names instead.
    #[test]
    fn nested_arity_is_checked_per_segment_not_in_total() {
        let mut outer = fixture_entity("Outer", EntityKind::Class, 1, &[]);
        outer.nested_types = vec![fixture_entity("Inner", EntityKind::Class, 2, &["Empty"])];
        let env = AssemblyEnv::from_entities(vec![outer]);
        let outer_handle = fixture_handle(&env, "Outer", 1, false);
        let inner = env
            .children(outer_handle)
            .iter()
            .copied()
            .find(|h| env.entity(*h).name == "Inner")
            .expect("Demo.Outer.Inner");
        let idx = env.member(inner, "Empty").expect("Inner.Empty");
        let res = Resolution::Member { parent: inner, idx };
        // Ours is `Outer`1.Inner`1`: one parameter on the encloser, two in total.
        assert_eq!(
            certified_expected(
                &env,
                res,
                &oracle_decl(
                    "Demo.Outer<_>.Inner<_>.Empty",
                    &[("Outer`1", 1), ("Inner`1", 2)],
                    "Empty",
                    false
                )
            )
            .as_deref(),
            Some("Demo.Outer.Inner.Empty")
        );
        // `Outer`2.Inner` has the same total and the same segments, and is a
        // different declaration.
        assert_eq!(
            certified_expected(
                &env,
                res,
                &oracle_decl(
                    "Demo.Outer<_,_>.Inner.Empty",
                    &[("Outer`2", 2), ("Inner", 2)],
                    "Empty",
                    false
                )
            ),
            None
        );
    }

    /// A nested type's *own* arity is not in the declaring path, which names its
    /// encloser: `Outer<T>.Inner<U>` and `Outer<T>.Inner<U,V>` both report the
    /// path `Outer` and the leaf `Inner`. The used symbol's own arity, which the
    /// oracle reports for an entity, is what tells them apart.
    #[test]
    fn a_nested_types_own_arity_separates_two_same_named_ones() {
        let mut outer = fixture_entity("Outer", EntityKind::Class, 1, &[]);
        outer.nested_types = vec![fixture_entity("Inner", EntityKind::Class, 2, &[])];
        let env = AssemblyEnv::from_entities(vec![outer]);
        let outer_handle = fixture_handle(&env, "Outer", 1, false);
        let inner = env
            .children(outer_handle)
            .iter()
            .copied()
            .find(|h| env.entity(*h).name == "Inner")
            .expect("Demo.Outer.Inner");
        let res = Resolution::Entity(inner);
        let nested = |leaf_arity: usize| AssemblyDecl {
            assembly: "Demo".to_string(),
            kind: Some("type".to_string()),
            is_constructor: false,
            full_name: "Demo.Outer<_>.Inner".to_string(),
            leaf: Some("Inner".to_string()),
            structural: Some(StructuralName {
                declaring: DeclaringEntity {
                    namespace: vec!["Demo".to_string()],
                    path: vec![("Outer`1".to_string(), 1)],
                    is_constructor: false,
                },
                leaf: "Inner".to_string(),
                leaf_arity: Some(leaf_arity),
            }),
        };
        // Ours declares one of its own on top of the encloser's: two in total.
        assert_eq!(
            certified_expected(&env, res, &nested(2)).as_deref(),
            Some("Demo.Outer.Inner")
        );
        assert_eq!(certified_expected(&env, res, &nested(3)), None);
    }

    /// A compiled name that merely *looks* mangled is compared whole. With
    /// `[<CompiledName "C`1">] type A` beside `[<CompiledName "C">] type B`,
    /// both non-generic, the projection stores `C` for both; stripping the
    /// suffix unconditionally would let a resolution to one certify against the
    /// other. The suffix is only dropped when it is that segment's arity delta.
    #[test]
    fn a_suffix_that_is_not_the_arity_delta_is_part_of_the_name() {
        let env =
            AssemblyEnv::from_entities(vec![fixture_entity("C", EntityKind::Class, 0, &["X"])]);
        let parent = fixture_handle(&env, "C", 0, false);
        let idx = env.member(parent, "X").expect("C.X");
        let res = Resolution::Member { parent, idx };
        let ours = assembly_resolution_decl(&env, res).full_name;
        assert_eq!(ours, "Demo.C.X");
        // The oracle names a *different* declaration whose compiled name happens
        // to end in a backtick and a digit.
        assert_eq!(
            certified_expected(
                &env,
                res,
                &oracle_decl("Demo.C.X", &[("C`1", 0)], "X", false)
            ),
            None
        );
        // The same suffix on a generic entity is the mangling, and does strip.
        let generic =
            AssemblyEnv::from_entities(vec![fixture_entity("C", EntityKind::Class, 1, &["X"])]);
        let parent = fixture_handle(&generic, "C", 1, false);
        let idx = generic.member(parent, "X").expect("C.X");
        let res = Resolution::Member { parent, idx };
        assert_eq!(
            certified_expected(
                &generic,
                res,
                &oracle_decl("Demo.C<_>.X", &[("C`1", 1)], "X", false)
            )
            .as_deref(),
            Some("Demo.C.X")
        );
    }

    /// `Demo.M` holding a value spelt ``Nested.f`` beside a nested module
    /// `Nested` holding a value `f`: two declarations whose rendered full names
    /// agree once the quotes are dropped (#1344).
    fn quoted_dot_env() -> AssemblyEnv {
        let mut m = fixture_entity("M", EntityKind::Module, 0, &["Nested.f"]);
        m.nested_types = vec![fixture_entity("Nested", EntityKind::Module, 0, &["f"])];
        AssemblyEnv::from_entities(vec![m])
    }

    /// A member record of `Demo`, as `uses` reports it: `rendered` beside the
    /// declaring path and the display leaf.
    fn member_record(rendered: &str, path: &[(&str, usize)], leaf: &str) -> AssemblyDecl {
        AssemblyDecl {
            kind: Some("member".to_string()),
            ..oracle_decl(rendered, path, leaf, false)
        }
    }

    /// Identifier boundaries are compared, not dotted strings (#1344): the
    /// value ``Nested.f`` of `M` and the value `f` of `M.Nested` render alike
    /// without their quotes, and each agrees with its own record only.
    #[test]
    fn a_quoted_dotted_name_agrees_only_with_its_own_record() {
        let env = quoted_dot_env();
        let m = fixture_handle(&env, "M", 0, true);
        let nested = env
            .children(m)
            .iter()
            .copied()
            .find(|h| env.entity(*h).name == "Nested")
            .expect("module M.Nested");
        let quoted = Resolution::Member {
            parent: m,
            idx: env.member(m, "Nested.f").expect("M.``Nested.f``"),
        };
        let plain = Resolution::Member {
            parent: nested,
            idx: env.member(nested, "f").expect("M.Nested.f"),
        };
        let quoted_record = member_record("Demo.M.``Nested.f``", &[("M", 0)], "``Nested.f``");
        let plain_record = member_record("Demo.M.Nested.f", &[("M", 0), ("Nested", 0)], "f");
        for (res, own, other) in [
            (quoted, &quoted_record, &plain_record),
            (plain, &plain_record, &quoted_record),
        ] {
            assert!(assembly_answer_agrees(&env, res, own), "{own:?}");
            assert!(assembly_resolution_confirms_decl(&env, res, own), "{own:?}");
            assert!(!assembly_answer_agrees(&env, res, other), "{other:?}");
            assert!(
                !assembly_resolution_confirms_decl(&env, res, other),
                "{other:?}"
            );
        }
    }

    /// A module whose one name holds a dot, `M.Nested`, beside a module `M`
    /// holding a module `Nested`: each holds a value `f`. FCS prints enclosing
    /// modules unquoted, so both values render `Demo.M.Nested.f` and have the
    /// same leaf; only the count of enclosing identifiers tells them apart.
    #[test]
    fn a_dotted_module_name_agrees_only_with_its_own_records() {
        let mut m = fixture_entity("M", EntityKind::Module, 0, &[]);
        m.nested_types = vec![fixture_entity("Nested", EntityKind::Module, 0, &["f"])];
        let dotted = fixture_entity("M.Nested", EntityKind::Module, 0, &["f"]);
        let env = AssemblyEnv::from_entities(vec![m, dotted]);
        let m = fixture_handle(&env, "M", 0, true);
        let nested = env
            .children(m)
            .iter()
            .copied()
            .find(|h| env.entity(*h).name == "Nested")
            .expect("module M.Nested");
        let dotted = fixture_handle(&env, "M.Nested", 0, true);
        let value = |parent| Resolution::Member {
            parent,
            idx: env.member(parent, "f").expect("f"),
        };
        let nested_record = member_record("Demo.M.Nested.f", &[("M", 0), ("Nested", 0)], "f");
        let dotted_record = member_record("Demo.M.Nested.f", &[("M.Nested", 0)], "f");
        for (res, own, other) in [
            (value(nested), &nested_record, &dotted_record),
            (value(dotted), &dotted_record, &nested_record),
        ] {
            assert!(assembly_answer_agrees(&env, res, own), "{own:?}");
            assert!(assembly_resolution_confirms_decl(&env, res, own), "{own:?}");
            assert!(!assembly_answer_agrees(&env, res, other), "{other:?}");
            assert!(
                !assembly_resolution_confirms_decl(&env, res, other),
                "{other:?}"
            );
        }
    }

    /// The dot inside the leaf, ``` ``B.f`` ``` in module `A`, against the dot
    /// inside the enclosing module's name, `f` in module `A.B`: both render
    /// `Demo.A.B.f` under two identifiers, so only the leaf tells them apart.
    #[test]
    fn a_dot_in_the_leaf_is_not_a_dot_in_the_module() {
        let env = AssemblyEnv::from_entities(vec![
            fixture_entity("A", EntityKind::Module, 0, &["B.f"]),
            fixture_entity("A.B", EntityKind::Module, 0, &["f"]),
        ]);
        let value = |module, name| {
            let parent = fixture_handle(&env, module, 0, true);
            Resolution::Member {
                parent,
                idx: env.member(parent, name).expect("a value"),
            }
        };
        let quoted_record = member_record("Demo.A.``B.f``", &[("A", 0)], "``B.f``");
        let dotted_record = member_record("Demo.A.B.f", &[("A.B", 0)], "f");
        for (res, own, other) in [
            (value("A", "B.f"), &quoted_record, &dotted_record),
            (value("A.B", "f"), &dotted_record, &quoted_record),
        ] {
            assert!(assembly_answer_agrees(&env, res, own), "{own:?}");
            assert!(assembly_resolution_confirms_decl(&env, res, own), "{own:?}");
            assert!(!assembly_answer_agrees(&env, res, other), "{other:?}");
            assert!(
                !assembly_resolution_confirms_decl(&env, res, other),
                "{other:?}"
            );
        }
    }

    /// On the structural route an *encloser* of our member's type certifies,
    /// so the member ``` ``Nested.f`` ``` of a class `C` would certify for the
    /// member `f` of its nested class `C.Nested`, whose name with the quotes
    /// dropped is the same. The leaf is compared as one identifier instead.
    #[test]
    fn an_enclosing_type_certifies_no_member_of_another_name() {
        let mut c = fixture_entity("C", EntityKind::Class, 0, &["Nested.f"]);
        c.nested_types = vec![fixture_entity("Nested", EntityKind::Class, 0, &["f"])];
        let env = AssemblyEnv::from_entities(vec![c]);
        let c = fixture_handle(&env, "C", 0, false);
        let nested = env
            .children(c)
            .iter()
            .copied()
            .find(|h| env.entity(*h).name == "Nested")
            .expect("C.Nested");
        let res = Resolution::Member {
            parent: nested,
            idx: env.member(nested, "f").expect("C.Nested.f"),
        };
        // A rendering no name of ours matches, so that only the structural
        // route is asked.
        let quoted_record = member_record("Demo.C<>.``Nested.f``", &[("C", 0)], "``Nested.f``");
        assert!(!assembly_answer_agrees(&env, res, &quoted_record));
        assert!(!assembly_resolution_confirms_decl(
            &env,
            res,
            &quoted_record
        ));
        let own_record = member_record("Demo.C<>.Nested.f", &[("C", 0), ("Nested", 0)], "f");
        assert!(assembly_answer_agrees(&env, res, &own_record));
        assert!(assembly_resolution_confirms_decl(&env, res, &own_record));
    }

    /// What the identifier comparison must keep accepting: a value FCS renders
    /// quoted (`Operators.``not```), an operator, whose display leaf the
    /// record's logical name replaces, and a constructor, whose full name
    /// (`Demo..ctor`, or its type's through an abbreviation) and leaf need not
    /// be those of the type we answer.
    #[test]
    fn quoted_operator_and_constructor_records_still_agree() {
        let env = AssemblyEnv::from_entities(vec![fixture_entity(
            "Operators",
            EntityKind::Module,
            0,
            &["not", "op_Addition"],
        )]);
        let operators = fixture_handle(&env, "Operators", 0, true);
        let value = |name| Resolution::Member {
            parent: operators,
            idx: env.member(operators, name).expect("an Operators value"),
        };
        let record = |rendered: &str, display: &str, logical: Option<&str>| {
            let mut record = member_record("", &[("Operators", 0)], display);
            record.full_name = logical_full_name(rendered, display, logical);
            record.leaf = exact_leaf(Some("member"), display, logical);
            record
        };
        for display in ["not", "``not``"] {
            let not = record("Demo.Operators.``not``", display, Some("not"));
            assert!(assembly_answer_agrees(&env, value("not"), &not), "{not:?}");
            assert!(
                assembly_resolution_confirms_decl(&env, value("not"), &not),
                "{not:?}"
            );
        }
        let plus = record("Demo.Operators.(+)", "(+)", Some("op_Addition"));
        assert_eq!(plus.full_name, "Demo.Operators.op_Addition");
        assert!(assembly_answer_agrees(&env, value("op_Addition"), &plus));
        assert!(assembly_resolution_confirms_decl(
            &env,
            value("op_Addition"),
            &plus
        ));

        // A constructor record as the builders make it: FCS names it by its
        // type, or by the abbreviation the use wrote, and its logical name is
        // `.ctor`.
        let holder = marker_fixture_env();
        let ctor = |rendered: &str, path: &[(&str, usize)], display: &str| {
            let mut record = oracle_decl("", path, display, true);
            record.full_name = logical_full_name(rendered, display, Some(".ctor"));
            record.leaf = exact_leaf(Some("member"), display, Some(".ctor"));
            record
        };
        let class = Resolution::Entity(fixture_handle(&holder, "Holder", 0, false));
        let generic = Resolution::Entity(fixture_handle(&holder, "Holder", 1, false));
        for (res, record) in [
            (class, ctor("Demo.Holder", &[("Holder", 0)], "Holder")),
            (generic, ctor("Demo.Holder", &[("Holder`1", 1)], "Holder")),
            // Through an abbreviation: `ResizeArray()` names `List<'T>`.
            (generic, ctor("Demo.Holder", &[("Holder`1", 1)], "Box")),
        ] {
            assert!(assembly_answer_agrees(&holder, res, &record), "{record:?}");
            assert!(
                assembly_resolution_confirms_decl(&holder, res, &record),
                "{record:?}"
            );
        }
    }

    /// A name FCS displays in parentheses, though it renders the name itself in
    /// the full name. A property's operator is compared by the record's logical
    /// name. A union case's record has none, and its display name does not say
    /// which of an operator, a word operator and an active pattern it is, so
    /// only its full name is compared. Each agrees with its own record and not
    /// with its neighbour's.
    #[test]
    fn a_name_displayed_in_parentheses_agrees_with_its_own_record() {
        let mut union = fixture_entity("U", EntityKind::Union, 0, &["op_Division", "op_Multiply"]);
        union.union_cases = UnionCases::Known(vec![
            borzoi_assembly::UnionCase::unread("op_Nil", 0),
            borzoi_assembly::UnionCase::unread("op_ColonColon", 1),
            borzoi_assembly::UnionCase::unread("|Foo|", 2),
            borzoi_assembly::UnionCase::unread("|A B|", 3),
            borzoi_assembly::UnionCase::unread("|A.B|", 4),
            borzoi_assembly::UnionCase::unread("op_BooleanOr", 5),
            borzoi_assembly::UnionCase::unread("mod", 6),
        ]);
        let env = AssemblyEnv::from_entities(vec![union]);
        let u = fixture_handle(&env, "U", 0, false);
        let member = |name| Resolution::Member {
            parent: u,
            idx: env.member(u, name).expect("a member of U"),
        };
        let case = |name| Resolution::UnionCase {
            union: u,
            case: env.union_case_index(u, name).expect("a case of U"),
        };
        let record = |name: &str, display: &str, logical: Option<&str>, kind: &str| {
            let rendered = format!("Demo.U.{name}");
            let mut record = member_record("", &[("U", 0)], display);
            record.kind = Some(kind.to_string());
            record.full_name = logical_full_name(&rendered, display, logical);
            record.leaf = exact_leaf(Some(kind), display, logical);
            record
        };
        let answers = [
            (
                member("op_Division"),
                record("op_Division", "(/)", Some("op_Division"), "member"),
            ),
            (
                member("op_Multiply"),
                record("op_Multiply", "( * )", Some("op_Multiply"), "member"),
            ),
            (case("op_Nil"), record("op_Nil", "([])", None, "unioncase")),
            (
                case("op_ColonColon"),
                record("op_ColonColon", "(::)", None, "unioncase"),
            ),
            (case("|Foo|"), record("|Foo|", "(|Foo|)", None, "unioncase")),
            (
                case("|A B|"),
                record("|A B|", "(|``A B``|)", None, "unioncase"),
            ),
            (
                case("|A.B|"),
                record("|A.B|", "(|``A.B``|)", None, "unioncase"),
            ),
            (
                case("op_BooleanOr"),
                record("op_BooleanOr", "(||)", None, "unioncase"),
            ),
            (case("mod"), record("mod", "(mod)", None, "unioncase")),
        ];
        for (i, (res, _)) in answers.iter().enumerate() {
            for (j, (_, record)) in answers.iter().enumerate() {
                let agrees = assembly_answer_agrees(&env, *res, record);
                assert_eq!(agrees, i == j, "{res:?} against {record:?}");
                let confirms = assembly_resolution_confirms_decl(&env, *res, record);
                assert_eq!(confirms, i == j, "{res:?} against {record:?}");
            }
        }
    }

    /// A quoted field of a generic record agrees with its own record: the
    /// rendering, `Lib.R<_>.field name`, matches no name of ours, so the
    /// structural route alone accepts it. A field's record gives no exact name.
    #[test]
    fn a_quoted_field_of_a_generic_record_agrees_with_its_own_record() {
        let mut r = fixture_entity("R", EntityKind::Record, 1, &["field name"]);
        r.namespace = vec!["Lib".to_string()];
        let env = AssemblyEnv::from_entities(vec![r]);
        let parent = env
            .public_entities_named(&["Lib".to_string()], "R")
            .into_iter()
            .next()
            .expect("Lib.R");
        let res = Resolution::Member {
            parent,
            idx: env.member(parent, "field name").expect("R.field name"),
        };
        let record = AssemblyDecl {
            assembly: "Demo".to_string(),
            kind: Some("field".to_string()),
            is_constructor: false,
            full_name: "Lib.R<_>.field name".to_string(),
            leaf: None,
            structural: Some(StructuralName {
                declaring: DeclaringEntity {
                    namespace: vec!["Lib".to_string()],
                    path: vec![("R`1".to_string(), 1)],
                    is_constructor: false,
                },
                leaf: "``field name``".to_string(),
                leaf_arity: None,
            }),
        };
        assert!(assembly_answer_agrees(&env, res, &record));
        assert!(assembly_resolution_confirms_decl(&env, res, &record));
    }

    /// A member's record always gives its logical name, so one without it is
    /// refused, not compared by its full name alone.
    #[test]
    fn a_member_record_without_its_name_is_refused() {
        let env = marker_fixture_env();
        let (res, _) = fixture_member(&env, "Holder", 0, false, "Empty");
        let named = member_record("Demo.Holder.Empty", &[("Holder", 0)], "Empty");
        let unnamed = AssemblyDecl {
            leaf: None,
            ..named.clone()
        };
        assert!(assembly_answer_agrees(&env, res, &named));
        assert!(!assembly_answer_agrees(&env, res, &unnamed));
    }

    /// A use with no declaring entity — a bare type, or an oracle that reported
    /// none — is compared exactly as it arrived.
    #[test]
    fn a_use_without_a_declaring_entity_is_compared_as_given() {
        let env = marker_fixture_env();
        let (res, ours) = fixture_member(&env, "Holder", 1, false, "Empty");
        let bare = AssemblyDecl {
            assembly: "Demo".to_string(),
            kind: Some("member".to_string()),
            is_constructor: false,
            full_name: "Demo.Holder.Empty".to_string(),
            leaf: Some("Empty".to_string()),
            structural: None,
        };
        assert_eq!(certified_expected(&env, res, &bare), None);
        assert!(assembly_full_name_agrees_for(&env, res, &ours, &bare));
    }

    /// One declaration in the generated candidate set: `Demo.<name>.<member>`
    /// held by an entity of `arity` parameters, as a module or a type.
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Decl {
        name: char,
        arity: usize,
        module: bool,
        member: char,
    }

    fn decl_strategy() -> impl Strategy<Value = Decl> {
        ("[A-C]", 0_usize..3, any::<bool>(), "[x-y]").prop_map(|(name, arity, module, member)| {
            Decl {
                name: name.chars().next().expect("one-character name"),
                // A module is never generic, so the pair (module, arity > 0) is
                // not a state the oracle can report.
                arity: if module { 0 } else { arity },
                module,
                member: member.chars().next().expect("one-character member"),
            }
        })
    }

    /// How FCS *renders* `decl`'s enclosing type. Deliberately adversarial —
    /// arguments whose commas are not separators and whose `>`s close nothing —
    /// because the comparison must not depend on this string at all.
    fn fcs_rendering(decl: &Decl, instantiate: bool) -> String {
        if decl.arity == 0 {
            return format!("Demo.{}.{}", decl.name, decl.member);
        }
        let args: Vec<&str> = if instantiate {
            [
                "Probe.A,B",
                "(Microsoft.FSharp.Core.int -> Demo.C)",
                "A.B<C,D>",
            ]
            .into_iter()
            .take(decl.arity)
            .collect()
        } else {
            std::iter::repeat_n("_", decl.arity).collect()
        };
        format!("Demo.{}<{}>.{}", decl.name, args.join(","), decl.member)
    }

    proptest! {
        /// The certification's whole job is to accept a *rendering* difference
        /// without ever equating two different declarations. Stated as a
        /// reference formula over the generated candidate set: an oracle
        /// declaration agrees with our resolution exactly when both name the
        /// same `Demo.<name>.<member>` **and** our entity is a non-module of the
        /// declaring entity's arity. The rendering varies freely underneath and
        /// changes nothing.
        #[test]
        fn certification_never_equates_distinct_declarations(
            ours in decl_strategy(),
            theirs in decl_strategy(),
            instantiate in any::<bool>(),
        ) {
            let entity = fixture_entity(
                &ours.name.to_string(),
                if ours.module { EntityKind::Module } else { EntityKind::Class },
                ours.arity,
                &[&ours.member.to_string()],
            );
            let env = AssemblyEnv::from_entities(vec![entity]);
            let parent = fixture_handle(&env, &ours.name.to_string(), ours.arity, ours.module);
            let idx = env.member(parent, &ours.member.to_string()).expect("planted member");
            let res = Resolution::Member { parent, idx };
            let our_name = assembly_resolution_decl(&env, res).full_name;

            let expected = AssemblyDecl {
                assembly: "Demo".to_string(),
                kind: Some("member".to_string()),
                is_constructor: false,
                full_name: fcs_rendering(&theirs, instantiate),
                leaf: Some(theirs.member.to_string()),
                structural: Some(StructuralName {
                    declaring: DeclaringEntity {
                        namespace: vec!["Demo".to_string()],
                        path: vec![(theirs.name.to_string(), theirs.arity)],
                        is_constructor: false,
                    },
                    leaf: theirs.member.to_string(),
                    leaf_arity: None,
                }),
            };
            let same_declaration = ours.name == theirs.name && ours.member == theirs.member;
            // A *non-generic* declaring entity renders exactly the name we
            // render, so those agree on the name alone — a rendered name cannot
            // tell an arity-0 type's member from its companion module's, and
            // this change does not pretend otherwise (task #39). Where the
            // oracle's entity is generic the rendering can never match, so
            // agreement is the certification's alone: our entity must be a
            // non-module of that arity.
            let want = same_declaration
                && (theirs.arity == 0 || (ours.arity == theirs.arity && !ours.module));
            prop_assert_eq!(
                assembly_full_name_agrees_for(&env, res, &our_name, &expected),
                want,
                "ours {:?} vs oracle {:?}",
                ours,
                expected
            );
        }
    }

    /// FCS's `rangeStartup` sentinel (`range.fs`: `startupFileName = "startup"`)
    /// is the range of the initial type-check environment, so every symbol
    /// imported from a referenced assembly — a BCL namespace, a type — declares
    /// "at startup". It is FCS saying *no source location*, not a file we
    /// failed to load, so it parses as [`UseDecl::Unlocated`] and the use is
    /// adjudicated by assembly identity instead.
    #[test]
    fn a_startup_decl_range_is_unlocated() {
        let path = PathBuf::from("/tmp/corpus_diff_parse_startup/Program.fs");
        let src: Arc<str> = Arc::from("module A\nlet x = 1\nlet y = x\n");
        let parsed = parse_project_uses(&one_use_json(&path, "startup"), &[(path, src)])
            .expect("a startup decl range is not a load failure");
        assert_eq!(parsed[0].uses[0].decl, UseDecl::Unlocated);
    }

    /// An F# assembly carries its *original* source ranges in its signature
    /// data, so FSharp.Core's symbols declare at the build machine's paths.
    /// Those are real files, just not ours: the use keeps the path (so the
    /// report can name it) and is adjudicated by assembly identity.
    #[test]
    fn a_decl_range_outside_the_compile_set_keeps_its_path() {
        let path = PathBuf::from("/tmp/corpus_diff_parse_outside/Program.fs");
        let src: Arc<str> = Arc::from("module A\nlet x = 1\nlet y = x\n");
        let foreign = concat!(
            r"D:\a\_work\1\s\src\fsharp\src\FSharp.Core\",
            "prim-types.fsi"
        );
        let parsed = parse_project_uses(&one_use_json(&path, foreign), &[(path, src)])
            .expect("an out-of-project decl file is not a load failure");
        assert_eq!(
            parsed[0].uses[0].decl,
            UseDecl::OutsideProject(PathBuf::from(foreign))
        );
    }

    /// FCS reads a source with its byte-order mark stripped, so a line-1
    /// column counts from the byte after it; our text keeps the mark. A use
    /// and a declaration on line 1 must land on the bytes of the name, not one
    /// character early.
    #[test]
    fn a_line_one_range_counts_from_after_a_byte_order_mark() {
        let path = PathBuf::from("/tmp/corpus_diff_parse_bom/Program.fs");
        let src: Arc<str> = Arc::from("\u{feff}module A\nlet x = 1\n");
        let json = format!(
            r#"{{
  "Diagnostics": [],
  "Files": [
    {{
      "Path": "{0}",
      "Diagnostics": [],
      "Uses": [
        {{
          "SymbolName": "A",
          "Range": {{ "File": "{0}", "Start": {{ "Line": 1, "Col": 7 }}, "End": {{ "Line": 1, "Col": 8 }} }},
          "IsFromDefinition": true,
          "DeclRange": {{ "File": "{0}", "Start": {{ "Line": 1, "Col": 7 }}, "End": {{ "Line": 1, "Col": 8 }} }},
          "Assembly": null,
          "FullName": null
        }}
      ]
    }}
  ]
}}"#,
            path.display(),
        );
        let parsed =
            parse_project_uses(&json, &[(path.clone(), src.clone())]).expect("parse project uses");
        let a = src.find('A').expect("the module name");
        let u = &parsed[0].uses[0];
        assert_eq!((u.start, u.end), (a, a + 1));
        assert_eq!(
            u.decl,
            UseDecl::InProject(DeclSite {
                file: path,
                start: a,
                end: a + 1,
            })
        );
    }

    #[test]
    fn parser_keeps_an_unknown_decl_file_out_of_the_project_comparison() {
        let root = PathBuf::from("/tmp/corpus_diff_parse_unknown_decl");
        let path = root.join("Program.fs");
        let src: Arc<str> = Arc::from("module A\nlet x = 1\nlet y = x\n");
        let unknown = root.join("Other.fs");
        let json = format!(
            r#"{{
  "Diagnostics": [],
  "Files": [
    {{
      "Path": "{}",
      "Diagnostics": [],
      "Uses": [
        {{
          "SymbolName": "x",
          "Range": {{ "File": "{}", "Start": {{ "Line": 3, "Col": 8 }}, "End": {{ "Line": 3, "Col": 9 }} }},
          "IsFromDefinition": false,
          "DeclRange": {{ "File": "{}", "Start": {{ "Line": 2, "Col": 4 }}, "End": {{ "Line": 2, "Col": 5 }} }},
          "Assembly": null,
          "FullName": null
        }}
      ]
    }}
  ]
}}"#,
            path.display(),
            path.display(),
            unknown.display(),
        );
        let parsed = parse_project_uses(&json, &[(path, src)]).expect("parse project uses");
        assert_eq!(
            parsed[0].uses[0].decl,
            UseDecl::OutsideProject(unknown),
            "an unloadable decl file must not be mistaken for an in-project declaration"
        );
    }

    #[test]
    fn fsproj_collection_reports_missing_root() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = tmp.path().join("missing");

        let collection = collect_fsprojs_with_diagnostics(&missing);

        assert_eq!(collection.projects, Vec::<PathBuf>::new());
        assert_eq!(collection.errors.len(), 1);
        assert_eq!(collection.errors[0].path, missing);
        assert_eq!(
            collection.errors[0].operation,
            ProjectDiscoveryOperation::ReadDir
        );
        assert!(!collection.errors[0].message.is_empty());
    }

    #[test]
    fn project_candidate_settings_rejects_ambiguous_source_env() {
        let err = ProjectCandidateSettings::from_raw_env(ProjectCandidateRawEnv {
            project_list: Some(OsString::from("/tmp/A.fsproj")),
            project_corpus: Some(OsString::from("/tmp/corpus")),
            ..ProjectCandidateRawEnv::default()
        })
        .expect_err("two project sources should be rejected");

        assert_eq!(err, ProjectCandidateSettingsError::MultipleSources);
    }

    #[test]
    fn project_candidate_settings_rejects_invalid_numeric_env() {
        let err = ProjectCandidateSettings::from_raw_env(ProjectCandidateRawEnv {
            project_corpus: Some(OsString::from("/tmp/corpus")),
            stride: Some(OsString::from("0")),
            ..ProjectCandidateRawEnv::default()
        })
        .expect_err("zero stride should be rejected");

        assert_eq!(
            err,
            ProjectCandidateSettingsError::InvalidNonZeroUsize {
                key: "BORZOI_PROJECT_STRIDE",
                value: "0".to_string(),
            }
        );
    }

    #[test]
    fn project_candidate_settings_rejects_exhaustive_limiters() {
        let stride_err = ProjectCandidateSettings::from_raw_env(ProjectCandidateRawEnv {
            project_corpus: Some(OsString::from("/tmp/corpus")),
            exhaustive: Some(OsString::from("1")),
            stride: Some(OsString::from("2")),
            ..ProjectCandidateRawEnv::default()
        })
        .expect_err("exhaustive stride should be rejected");
        assert_eq!(
            stride_err,
            ProjectCandidateSettingsError::ExhaustiveStride {
                stride: NonZeroUsize::new(2).expect("non-zero"),
            }
        );

        let limit_err = ProjectCandidateSettings::from_raw_env(ProjectCandidateRawEnv {
            project_corpus: Some(OsString::from("/tmp/corpus")),
            exhaustive: Some(OsString::from("1")),
            limit: Some(OsString::from("1")),
            ..ProjectCandidateRawEnv::default()
        })
        .expect_err("exhaustive limit should be rejected");
        assert_eq!(
            limit_err,
            ProjectCandidateSettingsError::ExhaustiveLimit {
                limit: NonZeroUsize::new(1).expect("non-zero"),
            }
        );

        let max_files_err = ProjectCandidateSettings::from_raw_env(ProjectCandidateRawEnv {
            project_corpus: Some(OsString::from("/tmp/corpus")),
            exhaustive: Some(OsString::from("1")),
            max_files: Some(OsString::from("1")),
            ..ProjectCandidateRawEnv::default()
        })
        .expect_err("exhaustive max files should be rejected");
        assert_eq!(
            max_files_err,
            ProjectCandidateSettingsError::ExhaustiveMaxFiles {
                max_files: NonZeroUsize::new(1).expect("non-zero"),
            }
        );
    }

    #[test]
    fn project_candidates_apply_stride_limit_and_preserve_max_files() {
        let tmp = tempfile::tempdir().expect("tempdir");
        for name in ["A", "B", "C", "D", "E"] {
            write_fixture(
                &tmp.path().join(name).join(format!("{name}.fsproj")),
                "<Project />",
            );
        }

        let candidates = project_candidates_from_settings(ProjectCandidateSettings {
            source: ProjectCandidateSource::Corpus(tmp.path().to_path_buf()),
            exhaustive: false,
            stride: NonZeroUsize::new(2).expect("non-zero"),
            limit: NonZeroUsize::new(2),
            max_files: NonZeroUsize::new(3),
        });

        assert_eq!(candidates.discovered, 5);
        assert_eq!(candidates.visited.len(), 2);
        assert!(candidates.visited[0].ends_with("A.fsproj"));
        assert!(candidates.visited[1].ends_with("C.fsproj"));
        assert_eq!(candidates.max_files, NonZeroUsize::new(3));
    }

    #[test]
    fn project_candidate_settings_accepts_explicit_list_without_corpus_walk() {
        let project_a = PathBuf::from("A.fsproj");
        let project_b = PathBuf::from("B.fsproj");
        let list = std::env::join_paths([&project_a, &project_b]).expect("paths join");
        let settings = ProjectCandidateSettings::from_raw_env(ProjectCandidateRawEnv {
            project_list: Some(list),
            ..ProjectCandidateRawEnv::default()
        })
        .expect("list settings are valid");

        assert_eq!(
            settings.source,
            ProjectCandidateSource::List(vec![project_a, project_b])
        );
        assert!(!settings.exhaustive);
    }

    #[test]
    fn corpus_runner_config_parses_ratchets() {
        let config = CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
            max_divergences: Some(OsString::from("2")),
            min_comparable_projects: Some(OsString::from("3")),
            max_skipped_projects: Some(OsString::from("4")),
            max_skipped_project_rate: Some(OsString::from("2500")),
            min_coverage: Some(OsString::from("9000")),
            manifest: None,
            manifest_root: None,
        })
        .expect("runner config is valid");

        assert_eq!(config.max_divergences, 2);
        assert_eq!(config.min_comparable_projects, NonZeroUsize::new(3));
        assert_eq!(config.max_skipped_projects, Some(4));
        assert_eq!(config.max_skipped_project_rate, Some(bps(2500)));
        assert_eq!(config.min_coverage, Some(bps(9000)));
    }

    #[test]
    fn project_corpus_run_options_parse_msbuild_properties() {
        let options = ProjectCorpusRunOptions::from_raw_env(ProjectCorpusRunOptionsRawEnv {
            msbuild_properties: Some(OsString::from(
                "DISABLE_ARCADE=true; Configuration = Release ; Empty=",
            )),
            handler_sample_stride: Some(OsString::from("1")),
        })
        .expect("runner options are valid");

        assert_eq!(
            options.build_properties,
            HashMap::from([
                ("DISABLE_ARCADE".to_string(), "true".to_string()),
                ("Configuration".to_string(), "Release".to_string()),
                ("Empty".to_string(), "".to_string()),
            ])
        );
        assert_eq!(options.handler_sample_stride, Some(NonZeroUsize::MIN));
    }

    #[test]
    fn project_corpus_run_options_reject_invalid_msbuild_properties() {
        assert_eq!(
            ProjectCorpusRunOptions::from_raw_env(ProjectCorpusRunOptionsRawEnv {
                msbuild_properties: Some(OsString::from("DISABLE_ARCADE")),
                handler_sample_stride: None,
            }),
            Err(ProjectCorpusRunOptionsError::InvalidMsbuildProperty {
                key: "BORZOI_PROJECT_MSBUILD_PROPERTIES",
                entry: "DISABLE_ARCADE".to_string(),
            })
        );
        assert_eq!(
            ProjectCorpusRunOptions::from_raw_env(ProjectCorpusRunOptionsRawEnv {
                msbuild_properties: Some(OsString::from("Name=1; name=2")),
                handler_sample_stride: None,
            }),
            Err(ProjectCorpusRunOptionsError::DuplicateMsbuildProperty {
                key: "BORZOI_PROJECT_MSBUILD_PROPERTIES",
                first: "Name".to_string(),
                second: "name".to_string(),
            })
        );
        assert_eq!(
            ProjectCorpusRunOptions::from_raw_env(ProjectCorpusRunOptionsRawEnv {
                msbuild_properties: None,
                handler_sample_stride: Some(OsString::from("0")),
            }),
            Err(ProjectCorpusRunOptionsError::InvalidHandlerSampleStride {
                value: "0".to_string(),
            })
        );
    }

    #[test]
    fn corpus_runner_config_rejects_invalid_ratchets() {
        assert_eq!(
            CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
                min_comparable_projects: Some(OsString::from("0")),
                ..CorpusRunnerRawEnv::default()
            }),
            Err(CorpusRunnerConfigError::InvalidNonZeroUsize {
                key: "BORZOI_PROJECT_MIN_COMPARABLE",
                value: "0".to_string(),
            })
        );
        assert_eq!(
            CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
                max_skipped_project_rate: Some(OsString::from("10001")),
                ..CorpusRunnerRawEnv::default()
            }),
            Err(CorpusRunnerConfigError::InvalidBasisPoints {
                key: "BORZOI_PROJECT_MAX_SKIPPED_BPS",
                value: "10001".to_string(),
            })
        );
        assert_eq!(
            CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
                max_divergences: Some(OsString::from("not-a-number")),
                ..CorpusRunnerRawEnv::default()
            }),
            Err(CorpusRunnerConfigError::InvalidUsize {
                key: "BORZOI_PROJECT_MAX_DIVERGENCES",
                value: "not-a-number".to_string(),
            })
        );
    }

    #[test]
    fn corpus_summary_aggregates_counts_and_skip_reasons() {
        let mut summary = CorpusSummary::new(3);
        summary.record_project_visited();
        summary.record_project_visited();
        summary.record_project_visited();
        summary.record_skip("/tmp/SkippedA.fsproj", "project evaluation failed");
        summary.record_skip("/tmp/SkippedB.fsproj", "project evaluation failed");
        summary.record_project_assets(
            "/tmp/MissingAssets.fsproj",
            ProjectAssetsStatus::Missing {
                path: PathBuf::from("/tmp/obj/project.assets.json"),
            },
        );
        summary.record_project_discovery_errors(vec![ProjectDiscoveryError {
            path: PathBuf::from("/tmp/unreadable"),
            operation: ProjectDiscoveryOperation::ReadDir,
            message: "permission denied".to_string(),
        }]);

        let expected = DeclSite {
            file: PathBuf::from("/tmp/A.fs"),
            start: 10,
            end: 11,
        };
        let comparison = Comparison {
            inference_census: InferenceCensus::default(),
            inference_census_per_file: InferenceCensus::default(),
            files_compared: 2,
            uses_reported: 8,
            uses_considered: 4,
            assembly_uses_considered: 2,
            matches: 3,
            assembly_matches: 1,
            deferrals: 1,
            assembly_deferrals: 1,
            project_decline_census: DeclineCensus::default(),
            assembly_decline_census: DeclineCensus::default(),
            attribute_commits_compared: 1,
            member_commits_compared: 2,
            skipped_uses: SkippedUses {
                definitions: 2,
                zero_width: 1,
                compiler_generated: 5,
                non_project_declarations: 3,
                out_of_project_declarations: 0,
                no_oracle_declaration: 4,
                ambiguous_oracle_range: 2,
                shadowed_constructor_use: 3,
            },
            unoracled_definitions: 0,
            unoracled_or_pattern_aliases: 0,
            unmodelled_binders: Vec::new(),
            divergences: vec![Divergence {
                file: PathBuf::from("/tmp/B.fs"),
                range: (20, 21),
                name: "x".to_string(),
                expected: expected.clone(),
                actual: "Deferred".to_string(),
            }],
            assembly_divergences: vec![AssemblyDivergence {
                file: PathBuf::from("/tmp/B.fs"),
                range: (30, 35),
                name: "Value".to_string(),
                expected: AssemblyDecl {
                    assembly: "Synthetic.Assembly".to_string(),
                    kind: None,
                    is_constructor: false,
                    full_name: "Demo.Widget.Value".to_string(),
                    leaf: Some("Value".to_string()),
                    structural: None,
                },
                actual: "assembly Synthetic.Assembly full_name Demo.Widget.Other".to_string(),
            }],
            reverse_divergences: vec![ReverseDivergence {
                file: PathBuf::from("/tmp/B.fs"),
                range: (40, 41),
                actual: "project \"x\" at /tmp/A.fs:10..11".to_string(),
                covering_oracles: vec!["no oracle declaration".to_string()],
            }],
            fcs_error_files: Vec::new(),
            fcs_errors_in_no_file: Vec::new(),
            compared_files: Vec::new(),
            ledger: Vec::new(),
        };

        summary.record_comparison(&comparison);

        assert_eq!(summary.projects_discovered, 3);
        assert_eq!(summary.projects_visited, 3);
        assert_eq!(summary.comparable_projects, 1);
        assert_eq!(summary.skipped_projects.len(), 2);
        assert_eq!(summary.project_assets.len(), 1);
        assert_eq!(
            summary
                .project_assets_by_status
                .get(&ProjectAssetsStatusKind::Missing),
            Some(&1)
        );
        assert_eq!(summary.project_discovery_errors.len(), 1);
        assert_eq!(
            summary
                .project_discovery_errors_by_operation
                .get(&ProjectDiscoveryOperation::ReadDir),
            Some(&1)
        );
        assert_eq!(
            summary.skipped_by_reason.get("project evaluation failed"),
            Some(&2)
        );
        assert_eq!(summary.files_compared, 2);
        assert_eq!(summary.fcs_uses_reported, 8);
        assert_eq!(summary.total_uses_considered(), 6);
        assert_eq!(summary.total_matches(), 4);
        assert_eq!(summary.total_deferrals(), 2);
        assert_eq!(summary.total_divergences(), 3);
        assert_eq!(summary.skipped_uses.total(), 20);
        assert_eq!(summary.coverage_percent_string(), "66.67");
        assert_eq!(summary.skipped_projects_percent_string(), "66.67");

        let report = summary.render_text_report();
        assert!(
            report.contains(
                "3 discovered | 3 visited | 1 comparable | 2 skipped | 1 discovery errors"
            )
        );
        assert!(report.contains("project-corpus-diff skipped project rate: 66.67%"));
        assert!(
            report.contains("additional answers checked: attribute lookup 1 | members identified by type inference 2")
        );
        assert!(report.contains("1 project | 1 assembly | 1 reverse | 3 total"));
        assert!(report.contains("project-corpus-diff discovery errors by operation:"));
        assert!(report.contains("1: read_dir"));
        assert!(report.contains("project-corpus-diff project assets by status:"));
        assert!(report.contains("1: missing"));

        let json = summary
            .render_json_report_line()
            .expect("summary serializes as JSON");
        assert!(json.ends_with('\n'));
        let report: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(report["kind"], "project_corpus_diff_summary");
        assert_eq!(report["build_properties"], serde_json::json!({}));
        assert_eq!(report["projects"]["discovered"], 3);
        assert_eq!(report["projects"]["visited"], 3);
        assert_eq!(report["projects"]["comparable"], 1);
        assert_eq!(report["projects"]["skipped"], 2);
        assert_eq!(report["projects"]["skipped_basis_points"], 6667);
        assert_eq!(report["projects"]["skipped_percent"], "66.67");
        assert_eq!(report["projects"]["discovery_errors"], 1);
        assert_eq!(report["project_assets"]["by_status"]["missing"], 1);
        assert_eq!(
            report["project_assets"]["observations"][0]["project"],
            "/tmp/MissingAssets.fsproj"
        );
        assert_eq!(
            report["project_assets"]["observations"][0]["status"]["kind"],
            "missing"
        );
        assert_eq!(report["uses"]["fcs_reported"], 8);
        assert_eq!(report["uses"]["total_considered"], 6);
        assert_eq!(report["uses"]["attribute_commits_compared"], 1);
        assert_eq!(report["uses"]["member_commits_compared"], 2);
        assert_eq!(report["matches"]["total"], 4);
        assert!(report["matches"].get("reverse").is_none());
        assert_eq!(report["deferrals"]["total"], 2);
        assert_eq!(report["divergences"]["total"], 3);
        assert_eq!(report["coverage"]["basis_points"], 6667);
        assert_eq!(report["coverage"]["percent"], "66.67");
        assert_eq!(
            report["skipped_projects"][0]["project"],
            "/tmp/SkippedA.fsproj"
        );
        assert_eq!(
            report["discovery_errors_by_operation"]["read_dir"],
            serde_json::json!(1)
        );
    }

    #[test]
    fn corpus_summary_reports_build_properties() {
        let summary = CorpusSummary::new_with_build_properties(
            1,
            &HashMap::from([
                ("DISABLE_ARCADE".to_string(), "true".to_string()),
                ("Configuration".to_string(), "Release".to_string()),
            ]),
        );

        let text = summary.render_text_report();
        assert!(text.contains(
            "project-corpus-diff MSBuild properties: Configuration=Release; DISABLE_ARCADE=true"
        ));

        let json = summary
            .render_json_report_line()
            .expect("summary serializes as JSON");
        let report: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(report["build_properties"]["Configuration"], "Release");
        assert_eq!(report["build_properties"]["DISABLE_ARCADE"], "true");
    }

    #[test]
    fn corpus_summary_soundness_gate_requires_comparable_project() {
        let mut summary = CorpusSummary::new(1);
        assert_eq!(summary.coverage_percent_string(), "n/a");
        let text = summary.render_text_report();
        assert!(text.contains("coverage n/a"));
        assert!(!text.contains("n/a%"));
        assert!(text.contains("hover types: 0 probes\n"));
        assert!(!summary.passes_soundness_gate(0));

        summary.record_comparison(&Comparison::default());
        assert!(summary.passes_soundness_gate(0));

        summary.record_comparison(&Comparison {
            reverse_divergences: vec![ReverseDivergence {
                file: PathBuf::from("/tmp/B.fs"),
                range: (5, 6),
                actual: "project \"x\" at /tmp/A.fs:1..2".to_string(),
                covering_oracles: Vec::new(),
            }],
            ..Comparison::default()
        });

        assert!(!summary.passes_soundness_gate(0));
        assert!(summary.passes_soundness_gate(1));
    }

    #[test]
    fn project_corpus_run_gate_reports_runner_failures() {
        let config = CorpusRunnerConfig::default();
        let empty = CorpusRun {
            summary: CorpusSummary::new(0),
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(&empty, &config),
            Err(CorpusRunFailure::NoProjectsVisited)
        );

        let mut no_comparable_summary = CorpusSummary::new(1);
        no_comparable_summary.record_project_visited();
        let no_comparable = CorpusRun {
            summary: no_comparable_summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(&no_comparable, &config),
            Err(CorpusRunFailure::NoComparableProjects)
        );

        let mut discovery_summary = CorpusSummary::new(1);
        discovery_summary.record_project_visited();
        discovery_summary.record_comparison(&Comparison::default());
        discovery_summary.record_project_discovery_errors(vec![ProjectDiscoveryError {
            path: PathBuf::from("/tmp/unreadable"),
            operation: ProjectDiscoveryOperation::ReadDir,
            message: "permission denied".to_string(),
        }]);
        let discovery = CorpusRun {
            summary: discovery_summary,
            exhaustive: true,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(&discovery, &config),
            Err(CorpusRunFailure::ExhaustiveDiscoveryErrors { errors: 1 })
        );

        let mut divergent_summary = CorpusSummary::new(1);
        divergent_summary.record_project_visited();
        divergent_summary.record_comparison(&Comparison {
            divergences: vec![Divergence {
                file: PathBuf::from("/tmp/B.fs"),
                range: (5, 6),
                name: "x".to_string(),
                expected: DeclSite {
                    file: PathBuf::from("/tmp/A.fs"),
                    start: 1,
                    end: 2,
                },
                actual: "Unresolved".to_string(),
            }],
            ..Comparison::default()
        });
        let divergent = CorpusRun {
            summary: divergent_summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(&divergent, &config),
            Err(CorpusRunFailure::SoundnessGate {
                max_divergences: 0,
                divergences: 1,
            })
        );

        // The divergence gate runs before the manifest is consulted, even when
        // regenerating — here into a directory that cannot be created, which
        // would be its own failure — so a regenerated manifest can never record
        // a divergence as state.
        let with_manifest = CorpusRunnerConfig {
            manifest: Some(ManifestConfig {
                path: PathBuf::from("/nonexistent/project_corpus.txt"),
                root: PathBuf::from("/tmp"),
            }),
            ..CorpusRunnerConfig::default()
        };
        assert_eq!(
            check_project_corpus_run_with(&divergent, &with_manifest, true),
            Err(CorpusRunFailure::SoundnessGate {
                max_divergences: 0,
                divergences: 1,
            })
        );
        // A wrong answer from a request handler fails the same way, before the
        // manifest, so a manifest cannot record one either.
        let mut handler_divergent = clean_run();
        handler_divergent.projects.push(ProjectRecord {
            project: PathBuf::from("/tmp/P.fsproj"),
            verdict: ProjectVerdict::Comparable {
                assets: ProjectAssetsStatus::NotChecked,
                sources: Vec::new(),
                comparison: Box::default(),
                handlers: Box::new(handler_diff::HandlerReport {
                    divergences: vec![handler_diff::HandlerDivergence {
                        variant: handler_diff::Variant::Plain,
                        file: PathBuf::from("/tmp/B.fs"),
                        range: (5, 6),
                        name: "x".to_string(),
                        asked: Some((handler_diff::Handler::Hover, handler_diff::Probe::Last)),
                        detail: "names another symbol".to_string(),
                    }],
                    ..handler_diff::HandlerReport::default()
                }),
            },
        });
        assert_eq!(
            check_project_corpus_run_with(&handler_divergent, &with_manifest, true),
            Err(CorpusRunFailure::HandlerDivergences { divergences: 1 })
        );
        // And with the divergence gates passed, the manifest is checked.
        assert!(matches!(
            check_project_corpus_run_with(&clean_run(), &with_manifest, false),
            Err(CorpusRunFailure::ManifestMismatch(message)) if message.contains("no manifest at")
        ));
    }

    /// A run with one comparable project and nothing wrong with it.
    fn clean_run() -> CorpusRun {
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison::default());
        CorpusRun {
            summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        }
    }

    #[test]
    fn a_manifest_needs_its_root_and_a_zero_divergence_gate() {
        let manifest = || Some(OsString::from("m.txt"));
        let root = || Some(OsString::from("/corpus"));
        assert_eq!(
            CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
                manifest: manifest(),
                manifest_root: root(),
                ..CorpusRunnerRawEnv::default()
            })
            .map(|c| c.manifest),
            Ok(Some(ManifestConfig {
                path: PathBuf::from("m.txt"),
                root: PathBuf::from("/corpus"),
            }))
        );
        for (manifest, manifest_root) in [(manifest(), None), (None, root())] {
            assert_eq!(
                CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
                    manifest,
                    manifest_root,
                    ..CorpusRunnerRawEnv::default()
                }),
                Err(CorpusRunnerConfigError::ManifestNeedsRoot)
            );
        }
        assert_eq!(
            CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
                manifest: manifest(),
                manifest_root: root(),
                max_divergences: Some(OsString::from("1")),
                ..CorpusRunnerRawEnv::default()
            }),
            Err(CorpusRunnerConfigError::ManifestWithDivergenceAllowance { max_divergences: 1 })
        );
        // An explicit zero is the gate the manifest requires, so it is accepted.
        assert!(
            CorpusRunnerConfig::from_raw_env(CorpusRunnerRawEnv {
                manifest: manifest(),
                manifest_root: root(),
                max_divergences: Some(OsString::from("0")),
                ..CorpusRunnerRawEnv::default()
            })
            .is_ok()
        );
    }

    #[test]
    fn project_corpus_run_gate_reports_ratchet_failures() {
        let mut min_comparable_summary = CorpusSummary::new(2);
        min_comparable_summary.record_project_visited();
        min_comparable_summary.record_project_visited();
        min_comparable_summary.record_comparison(&Comparison {
            uses_considered: 1,
            matches: 1,
            ..Comparison::default()
        });
        min_comparable_summary.record_comparison(&Comparison {
            uses_considered: 1,
            matches: 1,
            ..Comparison::default()
        });
        let min_comparable = CorpusRun {
            summary: min_comparable_summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(
                &min_comparable,
                &CorpusRunnerConfig {
                    min_comparable_projects: NonZeroUsize::new(3),
                    ..CorpusRunnerConfig::default()
                },
            ),
            Err(CorpusRunFailure::MinComparableProjects {
                min: NonZeroUsize::new(3).expect("non-zero"),
                comparable: 2,
            })
        );

        let mut max_skipped_summary = CorpusSummary::new(3);
        max_skipped_summary.record_project_visited();
        max_skipped_summary.record_project_visited();
        max_skipped_summary.record_project_visited();
        max_skipped_summary.record_skip("/tmp/SkippedA.fsproj", "project evaluation failed");
        max_skipped_summary.record_skip("/tmp/SkippedB.fsproj", "project evaluation failed");
        max_skipped_summary.record_comparison(&Comparison {
            uses_considered: 1,
            matches: 1,
            ..Comparison::default()
        });
        let max_skipped = CorpusRun {
            summary: max_skipped_summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(
                &max_skipped,
                &CorpusRunnerConfig {
                    max_skipped_projects: Some(1),
                    ..CorpusRunnerConfig::default()
                },
            ),
            Err(CorpusRunFailure::MaxSkippedProjects { max: 1, skipped: 2 })
        );

        let mut max_skipped_rate_summary = CorpusSummary::new(2);
        max_skipped_rate_summary.record_project_visited();
        max_skipped_rate_summary.record_project_visited();
        max_skipped_rate_summary.record_skip("/tmp/Skipped.fsproj", "project evaluation failed");
        max_skipped_rate_summary.record_comparison(&Comparison {
            uses_considered: 1,
            matches: 1,
            ..Comparison::default()
        });
        let max_skipped_rate = CorpusRun {
            summary: max_skipped_rate_summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(
                &max_skipped_rate,
                &CorpusRunnerConfig {
                    max_skipped_project_rate: Some(bps(4_999)),
                    ..CorpusRunnerConfig::default()
                },
            ),
            Err(CorpusRunFailure::MaxSkippedProjectRate {
                max: bps(4_999),
                actual_basis_points: 5_000,
                skipped: 1,
                visited: 2,
            })
        );

        let mut coverage_unavailable_summary = CorpusSummary::new(1);
        coverage_unavailable_summary.record_project_visited();
        coverage_unavailable_summary.record_comparison(&Comparison::default());
        let coverage_unavailable = CorpusRun {
            summary: coverage_unavailable_summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(
                &coverage_unavailable,
                &CorpusRunnerConfig {
                    min_coverage: Some(bps(1)),
                    ..CorpusRunnerConfig::default()
                },
            ),
            Err(CorpusRunFailure::CoverageUnavailable { min: bps(1) })
        );

        let mut min_coverage_summary = CorpusSummary::new(1);
        min_coverage_summary.record_project_visited();
        min_coverage_summary.record_comparison(&Comparison {
            uses_considered: 4,
            matches: 3,
            ..Comparison::default()
        });
        let min_coverage = CorpusRun {
            summary: min_coverage_summary,
            exhaustive: false,
            divergence_details: Vec::new(),
            projects: Vec::new(),
        };
        assert_eq!(
            check_project_corpus_run(
                &min_coverage,
                &CorpusRunnerConfig {
                    min_coverage: Some(bps(8_000)),
                    ..CorpusRunnerConfig::default()
                },
            ),
            Err(CorpusRunFailure::MinCoverage {
                min: bps(8_000),
                actual_basis_points: 7_500,
            })
        );
    }

    #[test]
    fn project_corpus_run_report_includes_diagnostics() {
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_skip("/tmp/Skipped.fsproj", "project evaluation failed");
        summary.record_project_discovery_errors(vec![ProjectDiscoveryError {
            path: PathBuf::from("/tmp/unreadable"),
            operation: ProjectDiscoveryOperation::ReadDir,
            message: "permission denied".to_string(),
        }]);
        let run = CorpusRun {
            summary,
            exhaustive: false,
            divergence_details: vec![
                "divergence /tmp/B.fs:5..6 x expected /tmp/A.fs:1..2, got Unresolved".to_string(),
            ],
            projects: Vec::new(),
        };

        let report = render_project_corpus_run_report(&run);

        assert!(report.contains("1 discovered | 1 visited | 0 comparable | 1 skipped"));
        assert!(report.contains("divergence /tmp/B.fs:5..6 x expected"));
        assert!(report.contains("skipped /tmp/Skipped.fsproj: project evaluation failed"));
        assert!(report.contains("project discovery error: read_dir /tmp/unreadable"));
    }

    #[test]
    fn json_report_writer_writes_one_summary_record() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let report_path = tmp.path().join("summary.jsonl");
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison::default());

        write_json_report_line(&report_path, &summary).expect("write report");

        let text = std::fs::read_to_string(report_path).expect("read report");
        assert_eq!(text.lines().count(), 1);
        let report: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(report["kind"], "project_corpus_diff_summary");
        assert_eq!(report["projects"]["discovered"], 1);
        assert_eq!(report["projects"]["visited"], 1);
        assert_eq!(report["projects"]["comparable"], 1);
    }

    /// Every counter the text report shows must reach the JSONL too — machine
    /// consumers ratchet on it, and a silently-absent field reads as "this
    /// never happens" (codex review).
    #[test]
    fn the_json_report_carries_the_unoracled_occurrence_counts() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let report_path = tmp.path().join("summary.jsonl");
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison {
            unoracled_definitions: 7,
            unoracled_or_pattern_aliases: 3,
            unmodelled_binders: vec![unmodelled_binder_site(); 2],
            ..Comparison::default()
        });

        write_json_report_line(&report_path, &summary).expect("write report");

        let text = std::fs::read_to_string(report_path).expect("read report");
        let report: serde_json::Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(report["unoracled_definitions"], 7);
        assert_eq!(report["unoracled_or_pattern_aliases"], 3);
        assert_eq!(report["unmodelled_binders"], 2);
    }

    fn unmodelled_binder_site() -> UnmodelledBinderSite {
        UnmodelledBinderSite {
            file: PathBuf::from("/tmp/A.fs"),
            binder: UnmodelledBinder {
                name: "x".to_string(),
                range: TextRange::new(1.into(), 2.into()),
                class: OracleBinderClass::Value,
                compiler_generated: false,
                site: borzoi_sema::test_support::binder_completeness::BinderSite(
                    "NAMED_PAT".to_string(),
                ),
            },
        }
    }

    /// The generator summary is what `borzoi-stats record` publishes, so a
    /// counter that reaches the JSONL but not `statistics` is invisible in the
    /// continuous measurements — the series simply never exists, which reads as
    /// "this never happens" rather than "nobody plotted it" (codex review).
    #[test]
    fn the_generator_statistics_carry_the_unoracled_occurrence_counts() {
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison {
            unoracled_definitions: 7,
            unoracled_or_pattern_aliases: 3,
            unmodelled_binders: vec![unmodelled_binder_site(); 2],
            ..Comparison::default()
        });

        let rendered = render_generator_summary(&summary, &generator_settings()).expect("render");
        let json: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");

        assert_eq!(json["statistics"]["unoracled_definitions"], 7);
        assert_eq!(json["statistics"]["unoracled_or_pattern_aliases"], 3);
        assert_eq!(json["statistics"]["unmodelled_binders"], 2);
    }

    /// The shapes and the unexplained residue reach all three surfaces — the
    /// text summary, the JSONL report and the generator statistics — on both
    /// sides of the census. A surface that missed one would read as "this never
    /// happens" rather than "nobody plotted it".
    #[test]
    fn every_surface_carries_the_decline_shapes_and_the_unexplained_residue() {
        let mut project = DeclineCensus::default();
        project.observe(DeferralCause::Shape(DeferralShape::Qualifier));
        project.observe(DeferralCause::Shape(DeferralShape::Qualifier));
        project.observe(DeferralCause::Unexplained);
        let mut assembly = DeclineCensus::default();
        assembly.observe(DeferralCause::Shape(DeferralShape::Operator));
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison {
            project_decline_census: project,
            assembly_decline_census: assembly,
            ..Comparison::default()
        });

        let text = summary.render_text_report();
        assert!(
            text.contains(
                "project declines: 0 with a recorded reason | 3 without one (1 unexplained) | reasons none | search tiers none | syntax qualifier=2"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "assembly declines: 0 with a recorded reason | 1 without one (0 unexplained)"
            ),
            "{text}"
        );

        let report: serde_json::Value =
            serde_json::from_str(&summary.render_json_report_line().expect("render"))
                .expect("valid JSON");
        let stats: serde_json::Value = serde_json::from_str(
            &render_generator_summary(&summary, &generator_settings()).expect("render"),
        )
        .expect("valid JSON");
        for census in [
            &report["decline_census"],
            &stats["statistics"]["decline_census"],
        ] {
            assert_eq!(census["project"]["by_shape"]["qualifier"], 2, "{census}");
            assert_eq!(census["project"]["by_shape"]["operator"], 0, "{census}");
            assert_eq!(census["project"]["unexplained"], 1, "{census}");
            assert_eq!(census["assembly"]["by_shape"]["operator"], 1, "{census}");
            assert_eq!(census["assembly"]["unexplained"], 0, "{census}");
            assert_eq!(
                census["project"]["by_shape"]
                    .as_object()
                    .expect("a map")
                    .len(),
                DeferralShape::ALL.len()
            );
        }
    }

    /// The hover-type census reaches all three surfaces — the text report, the
    /// JSONL and the generator statistics — with every class and verdict, the
    /// zeros included, and counts only the plain copy's hover probes (the
    /// perturbed run re-asks records the plain one already graded).
    #[test]
    fn the_hover_type_census_reaches_every_surface() {
        use handler_diff::{
            Expectation, Handler, HandlerReport, HoverType, Outcome, Probe, ProbeItem, SymbolClass,
            TypeVerdict, ValueLabel, Variant, Withheld,
        };
        let probe = |variant, handler, hover_type| ProbeItem {
            variant,
            file: PathBuf::from("/checkout/A.fs"),
            range: (0, 1),
            name: "x".to_string(),
            handler,
            probe: Probe::Last,
            expectation: Expectation::Served(Graded::Project, AnswerSurface::Resolver),
            outcome: Outcome::Described,
            hover_type,
        };
        let agrees = HoverType {
            class: SymbolClass::Local,
            verdict: TypeVerdict::Agrees,
        };
        let withheld = HoverType {
            class: SymbolClass::InFileValue,
            verdict: TypeVerdict::Withheld(Withheld::InFile(ValueLabel::Function)),
        };
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_hover_types(&HandlerReport {
            probes: vec![
                probe(Variant::Plain, Handler::Hover, Some(agrees)),
                probe(Variant::Plain, Handler::Hover, Some(agrees)),
                probe(Variant::Plain, Handler::Hover, Some(withheld)),
                probe(Variant::Perturbed, Handler::Hover, Some(withheld)),
                probe(Variant::Plain, Handler::Definition, None),
            ],
            ..HandlerReport::default()
        });

        let text = summary.render_text_report();
        assert!(
            text.contains(
                "project-corpus-diff hover types: 3 probes | agrees=2 withheld-in-file-function=1"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "project-corpus-diff hover types in-file-value: withheld-in-file-function=1"
            ),
            "{text}"
        );

        let tmp = tempfile::tempdir().expect("tempdir");
        let report_path = tmp.path().join("summary.jsonl");
        write_json_report_line(&report_path, &summary).expect("write report");
        let report: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(report_path).expect("read report"))
                .expect("valid JSON");
        let rendered = render_generator_summary(&summary, &generator_settings()).expect("render");
        let statistics: serde_json::Value = serde_json::from_str(&rendered).expect("valid JSON");
        for census in [
            &report["hover_types"],
            &statistics["statistics"]["hover_types"],
        ] {
            assert_eq!(census["total"], 3, "{census}");
            assert_eq!(census["by_verdict"]["agrees"], 2, "{census}");
            assert_eq!(census["by_verdict"]["wrong"], 0, "{census}");
            assert_eq!(census["by_class"]["local"]["agrees"], 2, "{census}");
            assert_eq!(
                census["by_class"]["in-file-value"]["withheld-in-file-function"], 1,
                "{census}"
            );
            assert_eq!(
                census["by_class"]["assembly-member"]["withheld-assembly-measures"], 0,
                "{census}"
            );
            let verdicts = TypeVerdict::all().len();
            assert_eq!(
                census["by_verdict"].as_object().map(|m| m.len()),
                Some(verdicts)
            );
            assert_eq!(
                census["by_class"].as_object().map(|m| m.len()),
                Some(SymbolClass::ALL.len())
            );
        }
    }

    fn generator_settings() -> ProjectCandidateSettings {
        ProjectCandidateSettings {
            source: ProjectCandidateSource::List(vec![PathBuf::from("/checkout/A.fsproj")]),
            exhaustive: false,
            stride: NonZeroUsize::new(1).expect("non-zero"),
            limit: None,
            max_files: None,
        }
    }

    /// The contract is only worth having if the recorder accepts it, so check
    /// it with the recorder — not with a restatement of its rules here, which
    /// would drift the moment `borzoi-stats` tightened one.
    #[test]
    fn the_generator_summary_is_accepted_by_the_stats_recorder() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let summary_path = tmp.path().join("summary.json");
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison::default());

        write_generator_summary(&summary_path, &summary, &generator_settings())
            .expect("write generator summary");

        let recorded = borzoi_stats::record_observation(&borzoi_stats::RecordInput {
            summary: summary_path,
            history: tmp.path().join("history"),
            repository: "Smaug123/borzoi".into(),
            commit: "0".repeat(40),
            measured_at: "2026-07-25T10:00:00Z".into(),
            run_id: 1,
            run_number: 1,
            run_attempt: 1,
            corpus_source: "Smaug123/borzoi-project-corpus".into(),
            corpus_revision: "1".repeat(40),
            flake_lock_hash: "a".repeat(64),
        })
        .expect("the stats recorder accepts our generator summary");
        assert!(
            recorded
                .to_string_lossy()
                .contains(PROJECT_CORPUS_MEASUREMENT),
            "{recorded:?}"
        );
    }

    /// Two runs that measured the same thing must land in the same series, and
    /// the checkout path is the trap: in CI it is a fresh temp directory every
    /// run, so leaking it into the configuration would file every observation
    /// under a series of one and no trend would ever appear.
    #[test]
    fn the_configuration_records_the_knobs_but_no_checkout_path() {
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison::default());

        let here = render_generator_summary(&summary, &generator_settings()).expect("render");
        let mut elsewhere_settings = generator_settings();
        elsewhere_settings.source =
            ProjectCandidateSource::List(vec![PathBuf::from("/other/run/B.fsproj")]);
        let elsewhere = render_generator_summary(&summary, &elsewhere_settings).expect("render");
        assert_eq!(here, elsewhere);
        assert!(!here.contains("/checkout/"), "{here}");

        let json: serde_json::Value = serde_json::from_str(&here).expect("valid JSON");
        assert_eq!(json["measurement"], PROJECT_CORPUS_MEASUREMENT);
        assert_eq!(json["configuration"]["selection"]["source"], "list");
    }

    /// The configuration is digested into the series key, so it must record
    /// the knobs that *acted* and no others. `stride` and `limit` act only on
    /// a directory walk — [`project_candidates_from_settings`] visits an
    /// explicit list whole — so recording them for a list run would claim an
    /// influence they never had and would split the series if a default moved.
    #[test]
    fn the_configuration_records_only_the_knobs_that_selection_actually_applied() {
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison::default());
        let render = |settings: &ProjectCandidateSettings| -> serde_json::Value {
            serde_json::from_str(&render_generator_summary(&summary, settings).expect("render"))
                .expect("valid JSON")
        };

        // The pinned corpus is an explicit list, and stride is *13* by default
        // even there, so this is the live case rather than a hypothetical.
        let mut listed = generator_settings();
        listed.stride = NonZeroUsize::new(13).expect("non-zero");
        listed.limit = NonZeroUsize::new(4);
        let selection = render(&listed)["configuration"]["selection"].clone();
        assert_eq!(selection["source"], "list");
        assert_eq!(selection["stride"], serde_json::Value::Null);
        assert_eq!(selection["limit"], serde_json::Value::Null);

        // Walking a directory, both knobs select, so both are identity.
        let corpus = |stride: usize, limit: Option<usize>| ProjectCandidateSettings {
            source: ProjectCandidateSource::Corpus(PathBuf::from("/corpus")),
            exhaustive: false,
            stride: NonZeroUsize::new(stride).expect("non-zero"),
            limit: limit.and_then(NonZeroUsize::new),
            max_files: None,
        };
        let walked = render(&corpus(13, None));
        assert_eq!(walked["configuration"]["selection"]["source"], "corpus");
        assert_eq!(walked["configuration"]["selection"]["stride"], 13);
        assert_ne!(walked, render(&corpus(1, None)));
        assert_ne!(walked, render(&corpus(13, Some(4))));

        // A list and a walk are never the same series, whatever the knobs.
        assert_ne!(render(&listed), walked);
    }

    /// A cause that did not occur must still be a key. The null walker below
    /// cannot catch this: a sparse map has no `null` in it, it simply has
    /// fewer entries, so it reads to the dashboard as a measurement with fewer
    /// metrics rather than as a metric that vanished. The only defence is a
    /// census that iterates the variants, and the only check is to observe one
    /// cause and demand every other still be reported as zero.
    #[test]
    fn a_cause_that_did_not_occur_is_still_a_key() {
        let mut census = DeclineCensus::default();
        census.observe(DeferralCause::Guard(DeclineSite {
            cause: DeclineCause::OpaqueOpen,
            tier: ContributorKind::PreWalk,
        }));
        census.observe(DeferralCause::Shape(DeferralShape::TypeParameter));
        census.observe(DeferralCause::Unexplained);

        let causes = census.causes();
        assert_eq!(causes.len(), DeclineCause::ALL.len());
        assert_eq!(causes[DeclineCause::OpaqueOpen.label()], 1);
        assert_eq!(causes[DeclineCause::ContestedRooting.label()], 0);

        let tiers = census.tiers();
        assert_eq!(tiers.len(), ContributorKind::ALL.len());
        assert_eq!(tiers[ContributorKind::PreWalk.label()], 1);
        assert_eq!(tiers[ContributorKind::Root.label()], 0);

        // Serialising is part of the contract, not an afterthought: this type
        // is a field of the `Serialize`-derived summary, and a tuple-keyed map
        // would fail at run time the moment any pair was recorded — after the
        // measurement, which is the worst place to find out.
        serde_json::to_value(&census).expect("a populated census serialises");

        // The pairs are dense on both axes, so an exchange between two causes
        // is visible where the marginals would read identically.
        let pairs = census.pairs();
        assert_eq!(pairs.len(), DeclineCause::ALL.len());
        for tiers in pairs.values() {
            assert_eq!(tiers.len(), ContributorKind::ALL.len());
        }
        assert_eq!(
            pairs[DeclineCause::OpaqueOpen.label()][ContributorKind::PreWalk.label()],
            1
        );
        assert_eq!(
            pairs[DeclineCause::OpaqueOpen.label()][ContributorKind::Root.label()],
            0
        );

        // The shapes are dense too, and only ever count unattributed declines.
        let shapes = census.shapes();
        assert_eq!(shapes.len(), DeferralShape::ALL.len());
        assert_eq!(shapes[DeferralShape::TypeParameter.label()], 1);
        assert_eq!(shapes[DeferralShape::Qualifier.label()], 0);

        // The unattributed declines are carried, not silently dropped into the
        // attributed maps, and the one no shape explains is carried apart — it
        // is the number that says how much of the census is working.
        assert_eq!(
            (census.attributed, census.unattributed, census.unexplained),
            (1, 2, 1)
        );
    }

    /// Every leaf of `statistics` must be a number, on every run, whatever the
    /// input. A `null` is exactly as invisible to the dashboard as a missing
    /// key: it plots one metric per nested *number*, so either way the
    /// observation is skipped and the previous point still reads as "Latest" —
    /// a run that measured nothing masquerading as the last one that did.
    ///
    /// This walks the whole rendered tree rather than naming the fields it
    /// knows about, because the failure it guards against is precisely a field
    /// nobody thought to name: the sparse-map version of this bug was fixed
    /// one release earlier while two `Option` ratios went on serialising as
    /// `null`.
    #[test]
    fn no_statistic_is_ever_null_however_empty_the_run() {
        fn assert_all_numbers(value: &serde_json::Value, path: &str) {
            match value {
                serde_json::Value::Object(fields) => {
                    for (key, child) in fields {
                        assert_all_numbers(child, &format!("{path}.{key}"));
                    }
                }
                serde_json::Value::Number(_) => {}
                other => panic!(
                    "statistics{path} is {other}, not a number — the dashboard \
                     skips the observation and the previous value reads as latest"
                ),
            }
        }

        // The degenerate run: comparable, but with nothing to divide by, which
        // is what sends every ratio down its `None` branch.
        let mut empty = CorpusSummary::new(0);
        empty.record_comparison(&Comparison::default());
        assert_eq!(empty.coverage_basis_points(), None);
        assert_eq!(empty.skipped_projects_basis_points(), None);

        for summary in [&empty, &{
            let mut populated = CorpusSummary::new(1);
            populated.record_project_visited();
            populated.record_comparison(&Comparison {
                uses_considered: 3,
                matches: 1,
                ..Comparison::default()
            });
            populated
        }] {
            let json: serde_json::Value = serde_json::from_str(
                &render_generator_summary(summary, &generator_settings()).expect("render"),
            )
            .expect("valid JSON");
            assert_all_numbers(&json["statistics"], "");
        }
    }

    /// The metric namespace this generator publishes, one line per metric.
    ///
    /// A metric that stops being emitted shows on the dashboard as retired, so
    /// a deliberate drop needs no ceremony beyond this file's diff. What the
    /// pin catches is the accidental one, which is otherwise invisible until
    /// someone wonders where a chart went.
    #[test]
    fn the_metric_namespace_is_pinned() {
        let emitted = generator_metric_paths(&CorpusSummary::new(0));
        let manifest = borzoi_oracle_harness::manifest::Manifest::from_entries(emitted)
            .expect("metric paths are manifest entries");
        borzoi_oracle_harness::manifest::check(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("manifests/generator_metrics.txt"),
            &manifest,
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-corpus-diff --lib the_metric_namespace_is_pinned",
        );
    }

    fn generator_metric_paths(summary: &CorpusSummary) -> std::collections::BTreeSet<String> {
        let json: serde_json::Value = serde_json::from_str(
            &render_generator_summary(summary, &generator_settings()).expect("render"),
        )
        .expect("valid JSON");
        borzoi_stats::metric_paths(&json["statistics"])
    }

    fn every_deferral_cause() -> Vec<DeferralCause> {
        let guards = DeclineCause::ALL.iter().flat_map(|&cause| {
            ContributorKind::ALL
                .iter()
                .map(move |&tier| DeferralCause::Guard(DeclineSite { cause, tier }))
        });
        let shapes = DeferralShape::ALL.iter().map(|&s| DeferralCause::Shape(s));
        guards
            .chain(shapes)
            .chain([DeferralCause::Unexplained])
            .collect()
    }

    fn every_hover_type() -> Vec<handler_diff::HoverType> {
        handler_diff::SymbolClass::ALL
            .iter()
            .flat_map(|&class| {
                handler_diff::TypeVerdict::all()
                    .into_iter()
                    .map(move |verdict| handler_diff::HoverType { class, verdict })
            })
            .collect()
    }

    fn comparison_strategy() -> impl Strategy<Value = Comparison> {
        (
            (0..3usize, 0..4usize, 0..4usize, 0..4usize),
            prop::collection::vec(prop::sample::select(every_deferral_cause()), 0..6),
            prop::collection::vec(prop::sample::select(every_deferral_cause()), 0..6),
            (0..3usize, 0..3usize),
        )
            .prop_map(
                |((files, considered, matches, deferrals), project, assembly, skipped)| {
                    let mut comparison = Comparison {
                        files_compared: files,
                        uses_considered: considered,
                        assembly_uses_considered: considered / 2,
                        matches: matches.min(considered),
                        assembly_matches: matches.min(considered / 2),
                        deferrals,
                        skipped_uses: SkippedUses {
                            definitions: skipped.0,
                            zero_width: skipped.1,
                            ..SkippedUses::default()
                        },
                        ..Comparison::default()
                    };
                    for cause in project {
                        comparison.project_decline_census.observe(cause);
                    }
                    for cause in assembly {
                        comparison.assembly_decline_census.observe(cause);
                    }
                    comparison
                },
            )
    }

    fn assets_status(index: usize) -> ProjectAssetsStatus {
        let path = PathBuf::from("/obj/project.assets.json");
        match index {
            0 => ProjectAssetsStatus::NotChecked,
            1 => ProjectAssetsStatus::ProjectDirectoryUnavailable,
            2 => ProjectAssetsStatus::DotnetRootUnavailable { path },
            3 => ProjectAssetsStatus::Missing { path },
            4 => ProjectAssetsStatus::Resolved {
                path,
                package_dlls: 1,
                framework_dlls: 1,
                project_refs: 0,
            },
            _ => ProjectAssetsStatus::ResolutionFailed {
                path,
                message: "boom".into(),
            },
        }
    }

    proptest! {
        /// Which metrics a run publishes is a function of the code alone. A
        /// map keyed by what occurred, or a ratio that turns `null` on an
        /// empty denominator, makes it depend on the run instead — and then a
        /// metric vanishes from one observation with nothing in the diff to
        /// say so, which [`the_metric_namespace_is_pinned`] cannot see because
        /// it renders only one run.
        #[test]
        fn the_metric_namespace_does_not_depend_on_the_run(
            discovered in 0..4usize,
            visited in 0..4usize,
            skips in prop::collection::vec(0..3usize, 0..3),
            assets in prop::collection::vec(0..6usize, 0..4),
            discovery_errors in prop::collection::vec(0..3usize, 0..3),
            comparisons in prop::collection::vec(comparison_strategy(), 0..3),
            hovers in prop::collection::vec(prop::sample::select(every_hover_type()), 0..6),
        ) {
            let mut summary = CorpusSummary::new(discovered);
            for _ in 0..visited {
                summary.record_project_visited();
            }
            for reason in skips {
                summary.record_skip("/A.fsproj", format!("reason {reason}"));
            }
            for status in assets {
                summary.record_project_assets("/A.fsproj", assets_status(status));
            }
            summary.record_project_discovery_errors(discovery_errors.into_iter().map(|i| {
                ProjectDiscoveryError {
                    path: PathBuf::from("/corpus"),
                    operation: [
                        ProjectDiscoveryOperation::ReadDir,
                        ProjectDiscoveryOperation::ReadEntry,
                        ProjectDiscoveryOperation::FileType,
                    ][i],
                    message: "denied".into(),
                }
            }));
            for comparison in &comparisons {
                summary.record_comparison(comparison);
            }
            for grade in hovers {
                summary.hover_types.record(grade);
            }
            prop_assert_eq!(
                generator_metric_paths(&summary),
                generator_metric_paths(&CorpusSummary::new(0))
            );
        }
    }

    /// A metric that disappears when its count reaches zero reads, on the
    /// dashboard, as if it had never improved: absent values are filtered out,
    /// so the newest observation is skipped and an older nonzero point still
    /// shows as "Latest". Every variant of a closed enumeration is therefore
    /// emitted on every run, whether or not it occurred.
    #[test]
    fn every_asset_status_is_a_metric_even_at_zero() {
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison::default());
        summary.record_project_assets(PathBuf::from("/A.fsproj"), ProjectAssetsStatus::NotChecked);

        let json: serde_json::Value = serde_json::from_str(
            &render_generator_summary(&summary, &generator_settings()).expect("render"),
        )
        .expect("valid JSON");
        let by_status = &json["statistics"]["project_assets_by_status"];

        for status in ProjectAssetsStatusKind::ALL {
            assert!(
                by_status[status.json_key()].is_number(),
                "{} is absent, so a run where it drops to zero would be skipped \
                 and the previous nonzero value would still read as the latest",
                status.json_key()
            );
        }
        assert_eq!(by_status["not_checked"], 1);
        assert_eq!(by_status["resolved"], 0);
        assert_eq!(
            by_status.as_object().expect("object").len(),
            ProjectAssetsStatusKind::ALL.len()
        );
    }

    /// The point of the series: deferrals are counted, never gated, so this is
    /// the only place a rise in them shows up.
    #[test]
    fn the_generator_statistics_carry_deferrals_and_the_counts_that_scale_them() {
        let mut summary = CorpusSummary::new(1);
        summary.record_project_visited();
        summary.record_comparison(&Comparison {
            deferrals: 11,
            assembly_deferrals: 5,
            matches: 3,
            assembly_matches: 1,
            uses_considered: 14,
            assembly_uses_considered: 6,
            ..Comparison::default()
        });

        let json: serde_json::Value = serde_json::from_str(
            &render_generator_summary(&summary, &generator_settings()).unwrap(),
        )
        .expect("valid JSON");
        let statistics = &json["statistics"];
        assert_eq!(statistics["deferrals"]["project"], 11);
        assert_eq!(statistics["deferrals"]["assembly"], 5);
        assert_eq!(statistics["deferrals"]["total"], 16);
        // A deferral count only means something against the population it was
        // drawn from, so the denominators travel with it.
        assert_eq!(statistics["uses"]["total_considered"], 20);
        assert_eq!(statistics["matches"]["total"], 4);
        assert_eq!(statistics["coverage"]["basis_points"], 2000);
        assert_eq!(statistics["projects"]["comparable"], 1);
    }
}
