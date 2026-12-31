//! Explain what the evaluator couldn't determine about a project.
//!
//! Use [`Diagnostic::span`] to locate the problem in the project being
//! evaluated. Check [`Diagnostic::origin`] before attributing it to that
//! file. A diagnostic from an import points at the place the project
//! brought that file in.
//!
//! A [`Rejection`] means MSBuild would reject the project. Other diagnostics
//! can affect only part of a result, such as which files to compile.

use std::ops::Range;
use std::path::PathBuf;

use crate::{SdkVersion, UntrustedCause, VersionSpec};

/// One problem found while evaluating the project or its imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub kind: DiagnosticKind,
    /// Byte range in the original project text. For a problem in an
    /// imported file this points at the import site in the entry project.
    /// `0..0` means the diagnostic has no location in the project text.
    pub span: Range<usize>,
    /// Whether the problem occurred in the project itself or in an import.
    pub origin: DiagnosticOrigin,
}

/// Where a diagnostic came from. For example, if `App.fsproj` imports
/// `Shared.props` and the evaluator encounters an unsupported expression
/// in `Shared.props`, the origin is [`Self::Imported`]. [`Diagnostic::span`]
/// still points into `App.fsproj`.
///
/// [`crate::parse_fsproj`] reads only the supplied buffer. To see diagnostics
/// from imported files, use [`crate::parse_fsproj_with_imports`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticOrigin {
    /// The problem occurs in the entry project's XML.
    Buffer,
    /// The problem occurs in an imported file, possibly several imports
    /// deep. An editor can filter these out when showing problems in the
    /// current buffer.
    Imported,
}

/// What went wrong and which part of the project was affected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// [`crate::parse_fsproj`] found an `<Import>` but doesn't read files
    /// from disk. Use [`crate::parse_fsproj_with_imports`] to follow it.
    UnresolvedImport { path: String },
    /// The evaluator couldn't load an explicit or implicit import.
    /// `path` is the path it tried after expanding properties and resolving
    /// relative paths. Later references to properties defined in that file
    /// may produce [`Self::UndefinedProperty`] diagnostics.
    ImportFailed {
        path: PathBuf,
        reason: ImportFailReason,
    },
    /// The evaluator couldn't interpret this element in its current context.
    UnsupportedConstruct { element: String },
    /// The item uses a wildcard such as `*.fs` where the evaluator can't
    /// expand it. See also [`Self::GlobDeclined`].
    UnsupportedGlob { pattern: String },
    /// The glob resolver couldn't determine the exact set of matches after
    /// applying exclusions. The evaluator added no files for this `Include`.
    GlobDeclined {
        include: String,
        reason: crate::GlobDecline,
    },
    /// The evaluator found no definition for `$(Name)` at the point of
    /// use and substituted an empty string. A skipped import, for example,
    /// might contain the missing definition.
    UndefinedProperty { name: String },
    /// The evaluator couldn't compute this `$(...)` expression.
    UnsupportedPropertyExpression { expression: String },
    /// The evaluator couldn't tell whether MSBuild would rewrite a path
    /// on Unix. For example, the answer can depend on whether a directory
    /// exists relative to MSBuild's working directory. `value` is the
    /// escaped text under consideration, which may be just one part of
    /// an expansion.
    PathAdjustmentUndecided { value: String },
    /// The evaluator couldn't expand an item list such as `@(Compile)`
    /// at this location.
    UnresolvedItemReference { reference: String },
    /// The evaluator couldn't expand an item metadata reference such as
    /// `%(Filename)` at this location.
    UnresolvedMetadataReference { reference: String },
    /// The evaluator couldn't decide a `Condition` and skipped the
    /// construct it controls. The actual build may include it.
    UnsupportedCondition { condition: String },
    /// An operation the evaluator can't reproduce may change the set
    /// or order of the items. For example, a `Compile` update that writes
    /// `CompileOrder` can change the order of the source files.
    UnsupportedItemOperation { operation: String },
    /// MSBuild may apply part of a `Compile` update again after adding
    /// more files. For example, `Update="a.fs;a.fs"` repeats a path. The
    /// second `a.fs` interrupts the batch and the first may affect a later
    /// `Include`. `fragment` identifies where the batch stopped. Borzoi
    /// can't guarantee the compile order in this case.
    StrandedUpdatePrefix { update: String, fragment: String },
    /// The evaluator couldn't determine when MSBuild would apply the
    /// parts of a `Compile` update. The compile order may be wrong.
    /// See [`Self::StrandedUpdatePrefix`].
    UnmodelledUpdateBatch { update: String },
    /// The resolver couldn't find the SDK named in `<Project>` or
    /// `<Import>`. The evaluator continued without the SDK's files.
    /// `name` is the identifier as written in the XML.
    SdkNotFound { name: String },
    /// The resolver found the SDK but no installed version satisfied
    /// `spec`. For example, `global.json` may require an earlier version
    /// than any installed one. `available` lists the installed versions in
    /// order. `name` is the SDK identifier as written in the XML.
    SdkVersionNotSatisfied {
        name: String,
        spec: VersionSpec,
        available: Vec<SdkVersion>,
    },
    /// The resolver recognised the SDK but couldn't determine exactly
    /// which files MSBuild would import. The evaluator skipped that import.
    SdkResolutionUnsupported { name: String, reason: String },
    /// The project names an SDK but the caller supplied no SDK resolver.
    /// [`crate::parse_fsproj`] always runs without one. The evaluator also
    /// records the skipped SDK in [`StructuralCompileItemUncertainty`].
    SdkResolverAbsent { name: String },
    /// [`crate::detect_implicit_imports`] found a file that MSBuild can
    /// import automatically, for example `Directory.Build.props`. `path`
    /// is the discovered path before resolving symlinks. This diagnostic
    /// has no source location, so [`Diagnostic::span`] is `0..0`.
    ImplicitImportPresent {
        path: PathBuf,
        kind: ImplicitImportKind,
    },
    /// MSBuild rejects the project. See [`crate::ParsedProject::rejection`].
    Rejected { cause: RejectionCause },
}

/// Why MSBuild rejects the project and where the problem occurred.
/// See [`crate::ParsedProject::rejection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub cause: RejectionCause,
    /// Byte span of the construct in the entry project's source, remapped to
    /// the `<Import>` site for imported files (as [`Diagnostic::span`]).
    pub span: Range<usize>,
    /// Whether the construct lives in the entry project or an imported file.
    pub origin: DiagnosticOrigin,
}

impl Rejection {
    /// Return the [`DiagnosticKind::Rejected`] corresponding to this failure.
    pub fn diagnostic_kind(&self) -> DiagnosticKind {
        DiagnosticKind::Rejected {
            cause: self.cause.clone(),
        }
    }
}

/// What makes MSBuild reject the project.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RejectionCause {
    /// An import that MSBuild tries to load names no file. `project`
    /// contains the `Project` attribute as written or the path that failed
    /// to load. MSBuild reports MSB4019 for a missing file and MSB4020 or
    /// MSB4035 for an empty path.
    Import {
        project: String,
        why: UnloadableImport,
    },
    /// The file violates a rule MSBuild checks before evaluating conditions.
    /// Even a false condition can't prevent this error.
    LoadTime(LoadTimeError),
}

/// A problem found when checking the XML structure. Element and attribute
/// names include any namespace prefix.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LoadTimeError {
    /// A property element (or a task output's `PropertyName`) named for a
    /// reserved property (any case), or for one of the names MSBuild reserves
    /// for its own elements (exact case): MSB4004.
    ReservedProperty { name: String },
    /// An item type, or an item's metadatum, named for one of the names
    /// MSBuild reserves for its own elements (MSB4117, MSB4033).
    ReservedItemName { name: String },
    /// A metadatum named for an item-spec modifier (`FullPath`, `Filename`,
    /// …, any case): MSB4033.
    ReservedMetadata { name: String },
    /// An item specifies an empty `Include`, `Update` or `Remove` (MSB4035),
    /// specifies more than one (MSB4115), or specifies none outside a
    /// `Target` (MSB4232). `item` is the item type.
    ItemWithoutSpec { item: String },
    /// An `<Import>` whose `Project` is absent or empty: MSB4035.
    ImportWithoutProject,
    /// A `<Choose>` whose structure MSBuild refuses: no `<When>` (MSB4085), a
    /// `<When>` without a `Condition` (MSB4035), an `<Otherwise>` out of place
    /// (MSB4082, MSB4084), or nested past MSBuild's ceiling.
    MalformedChoose,
    /// MSBuild doesn't allow this attribute on this element (MSB4066).
    UnrecognizedAttribute { element: String, attribute: String },
    /// MSBuild doesn't allow this child under `parent` (MSB4067).
    /// `child` can be an element name, `#text`, `#cdata-section` or the
    /// target of a processing instruction.
    UnrecognizedChild { parent: String, child: String },
    /// An element named with a character MSBuild does not allow in a
    /// property, item or metadatum name: MSB5016.
    InvalidName { name: String },
    /// The element breaks another XML structure rule. For example, a
    /// required attribute may be missing or a child may occur twice.
    Malformed { element: String, rule: &'static str },
    /// The project root specifies an `xml:space` value other than `default`.
    /// With `preserve`, MSBuild can reject whitespace between elements or
    /// keep whitespace in element values. This alone doesn't establish
    /// that MSBuild will reject the file.
    WhitespaceKept,
}

/// Why an import loads no file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UnloadableImport {
    /// The path is empty, or the import has no `Project` at all.
    NoPath,
    /// The path names no file the walk could load.
    Failed(ImportFailReason),
}

impl DiagnosticKind {
    /// Did this diagnostic arise because an entire file was missing from
    /// the evaluation? Such a file may define properties, add source files
    /// or change project references.
    ///
    /// A false result alone doesn't establish that the evaluator read
    /// everything. For example, when no SDK resolver is available, the
    /// skipped SDK is recorded separately. Check
    /// [`crate::ParsedProject::hidden_content`] for the first possible omission.
    pub fn hides_unseen_content(&self) -> bool {
        // SdkResolverAbsent also produces a structural skip at the same
        // location. Including it here would count that cause twice.
        matches!(
            self,
            DiagnosticKind::ImportFailed { .. }
                | DiagnosticKind::UnresolvedImport { .. }
                | DiagnosticKind::SdkNotFound { .. }
                | DiagnosticKind::SdkVersionNotSatisfied { .. }
                | DiagnosticKind::SdkResolutionUnsupported { .. }
                | DiagnosticKind::ImplicitImportPresent { .. }
        )
    }
}

/// Why the evaluator couldn't follow an import.
/// [`DiagnosticKind::ImportFailed`] also gives the path it tried.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ImportFailReason {
    /// The resolved path doesn't name a regular file. Duplicate imports
    /// are skipped without reporting this error.
    NotFound,
    /// The chain reached the limit of `depth` nested imports.
    DepthLimit { depth: usize },
    /// The imported file contains invalid XML. The message locates the
    /// error inside that file. [`Diagnostic::span`] locates the import in
    /// the entry project.
    MalformedXml { message: String },
    /// The file couldn't be read, for example because access was denied.
    Io { message: String },
}

/// A condition in a project or a non-SDK import may change which source
/// files are compiled. The condition can be on a `Compile`, `CompileBefore`
/// or `CompileAfter` item, or on the enclosing `ItemGroup`.
///
/// For example, if a condition on `Debug.fs` depends on a property from
/// a missing import, the evaluator may get the list of source files wrong.
/// Use this record to explain why the caller can't rely on that list.
/// Conditions in the SDK's own files don't appear here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileConditionUncertainty {
    /// The condition text to show the user.
    pub condition: String,
    /// Why the build might reach a different decision.
    pub reason: CompileConditionReason,
    /// Byte span of the conditioned element in the entry project's source,
    /// remapped to the `<Import>` site for imported files (same contract as
    /// [`Diagnostic::span`]).
    pub span: Range<usize>,
    /// Whether the conditioned element lives in the entry project's own source
    /// or an imported file (same meaning as [`Diagnostic::origin`]).
    pub origin: DiagnosticOrigin,
}

/// Why the condition may include or exclude the wrong source files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileConditionReason {
    /// The result depended on these unresolved properties. The evaluator
    /// used empty strings for them, but the build may supply values.
    UndefinedProperties(Vec<String>),
    /// The result depended on a condition the evaluator couldn't evaluate.
    Unsupported,
}

/// The first place where the evaluator may have missed part of the build.
/// See [`crate::ParsedProject::hidden_content`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenContent {
    /// Why values that depend on the missing content may be wrong.
    pub cause: UntrustedCause,
    /// The construct that could have introduced the missing content.
    pub construct: HidingConstruct,
    /// Byte span of that construct in the entry project's source, remapped to
    /// the `<Import>` site for imported files.
    pub span: Range<usize>,
    /// Whether that construct is the entry project's or an imported file's.
    pub origin: DiagnosticOrigin,
}

/// What prevented the evaluator from seeing part of the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HidingConstruct {
    /// The evaluator reported a failed import or an SDK resolution problem.
    Reported(DiagnosticKind),
    /// The evaluator skipped an entire construct.
    Skipped(StructuralCompileItemUncertainty),
    /// A condition on an import or import group was undecidable.
    /// `tag` contains the opening tag, including its attributes.
    Gate { tag: String },
}

/// One reason the list of source files or their compile order may be wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileItemUncertaintyCause {
    pub kind: CompileItemUncertaintyCauseKind,
    /// Byte span of the causal construct in the entry project's source,
    /// remapped to the `<Import>` site for imported files.
    pub span: Range<usize>,
    /// Whether the causal construct lives in the entry project or an imported
    /// file.
    pub origin: DiagnosticOrigin,
}

/// What made the list of source files or their order uncertain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileItemUncertaintyCauseKind {
    /// A diagnostic that directly made the Compile item set untrustworthy:
    /// for example an undefined property while evaluating a Compile condition,
    /// or a failed user import that could have carried Compile items.
    Diagnostic(DiagnosticKind),
    /// A dropped structural construct whose generic diagnostic does not itself
    /// say why Compile items may be missing.
    Structural(StructuralCompileItemUncertainty),
    /// A value used to select source files may have changed. For example,
    /// a skipped import may have overwritten a property in a later `Include`.
    /// `reference` is the original expression and `hidden_by` identifies
    /// the possible omission.
    StaleValue {
        reference: String,
        hidden_by: crate::UntrustedCause,
    },
}

/// A project construct that may have changed which source files are compiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuralCompileItemUncertainty {
    /// The project root SDK could not be evaluated because no SDK resolver was
    /// available. The SDK may have contributed default Compile items.
    ProjectSdkUnsupported { sdk: String },
    /// An explicit `<Import Sdk="...">` could not be evaluated because no SDK
    /// resolver was available.
    ExplicitSdkUnsupported { sdk: String },
    /// An explicit SDK import's `Project` attribute contained unresolved
    /// property syntax, named no file at all, or used a character outside the
    /// path alphabet the walker models, so the import was dropped.
    SdkImportProjectUnresolved { sdk: String, project: String },
    /// The evaluator couldn't resolve an import path or tell whether
    /// MSBuild would treat it as a duplicate after comparing names
    /// without regard to case.
    ImportProjectUnresolved { project: String },
    /// A `Choose` might add source files in a branch the evaluator couldn't
    /// rule out, or MSBuild might reject the `Choose` itself.
    UnsupportedChoose,
    /// The evaluator couldn't tell whether MSBuild would load a
    /// `Directory.Build.*` file or treat a later import as a duplicate.
    /// `project` is the `Project` attribute. `references` indicates whether
    /// the uncertainty also affects project references.
    DirectoryBuildImportUndecided { project: String, references: bool },
    /// The evaluator couldn't tell whether `TreatAsLocalProperty` allows
    /// later assignments to override a property supplied by the caller.
    /// `attribute` contains the attribute text.
    GlobalOptOutUndecided { attribute: String },
}

impl StructuralCompileItemUncertainty {
    /// Could this construct have changed the project's references too?
    ///
    /// Use this when explaining why the reference list is uncertain.
    /// For example, a `Choose` that only affects source files shouldn't
    /// be blamed for a missing project reference.
    pub fn hides_project_references(&self) -> bool {
        // handle_choose checks possible branches for reference operations
        // separately. A skipped Directory.Build.* import records its own answer.
        match self {
            StructuralCompileItemUncertainty::UnsupportedChoose => false,
            StructuralCompileItemUncertainty::DirectoryBuildImportUndecided {
                references, ..
            } => *references,
            _ => true,
        }
    }
}

/// One reason [`crate::ParsedProject::define_constants()`] couldn't determine
/// which conditional compilation symbols the build defines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefineConstantsUncertaintyCause {
    pub kind: DefineConstantsUncertaintyCauseKind,
    /// Byte span of the causal construct in the entry project's source,
    /// remapped to the `<Import>` site for imported files.
    pub span: Range<usize>,
    /// Whether the causal construct lives in the entry project or an imported
    /// file.
    pub origin: DiagnosticOrigin,
}

/// Why the build might define a different set of symbols.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefineConstantsUncertaintyCauseKind {
    /// A diagnostic raised while resolving a user-authored `<DefineConstants>`
    /// write or the condition gating it: an undefined property in the gating
    /// condition, an unsupported condition or property expression, an
    /// unexpanded item/metadata reference in the value.
    Diagnostic(DiagnosticKind),
    /// A skipped file may assign `DefineConstants` or import another file
    /// that does. Even a later assignment such as `$(DefineConstants);FOO`
    /// can preserve symbols from that earlier file.
    HiddenContent(crate::UntrustedCause),
    /// `DisableDiagnosticTracing` is enabled or its value is uncertain.
    /// When enabled, the SDK removes `TRACE` before compilation and may
    /// also rewrite other symbols.
    DiagnosticTracingDisabled,
    /// A target in `file`, which isn't part of the SDK, sets `property`. This is
    /// either `DefineConstants` or `DisableDiagnosticTracing`, which makes the
    /// SDK change `DefineConstants`. The evaluator doesn't run targets, so it
    /// can't tell what the compiler receives.
    WrittenByTarget {
        property: &'static str,
        file: std::path::PathBuf,
    },
    /// This file defines a target called `CoreCompile`, like the SDK's target that
    /// runs the compiler. MSBuild uses whichever definition it reads last, and we
    /// don't work out which one that is. If it is this file's, the compiler might
    /// receive different symbols.
    CompileMaybeReplaced { file: std::path::PathBuf },
}

/// One reason the package or framework references may differ from the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageReferenceUncertaintyCause {
    pub kind: PackageReferenceUncertaintyCauseKind,
    /// Byte span of the causal construct in the entry project's source,
    /// remapped to the `<Import>` site for imported files when one exists.
    pub span: Range<usize>,
    /// Whether the causal construct lives in the entry project or an imported
    /// file.
    pub origin: DiagnosticOrigin,
}

/// What made the package or framework references uncertain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageReferenceUncertaintyCauseKind {
    /// A diagnostic that directly made the package/framework reference set
    /// untrustworthy: for example an unsupported condition gating a
    /// `PackageReference`, or a failed user import that could have carried
    /// dependency items.
    Diagnostic(DiagnosticKind),
    /// A dropped structural construct whose generic diagnostic does not itself
    /// say why package/framework references may be missing.
    Structural(StructuralPackageReferenceUncertainty),
    /// The evaluator found a `Directory.Packages.props` file in the project
    /// directory or one of its ancestors. The package list may lack version
    /// information supplied there.
    DirectoryPackagesProps { path: PathBuf },
    /// The evaluated `ManagePackageVersionsCentrally` property is true.
    ManagePackageVersionsCentrally,
    /// A `<PackageVersion>` item would contribute central package metadata.
    PackageVersion,
    /// A `<GlobalPackageReference>` item would contribute an implicit package.
    GlobalPackageReference,
    /// An `<ItemDefinitionGroup>` can contribute default package metadata we do
    /// not thread through later `PackageReference` items.
    ItemDefinitionDefault,
    /// The item's metadata or condition uses a property whose value is
    /// uncertain. For example, the assignment may depend on an unsupported
    /// condition. A property can still be reliable if the SDK supplied it.
    SdkDependencyItemPropertyEvaluation,
    /// A `Remove`/unsupported operation can change the dependency item set.
    UnsupportedItemOperation { item: String, operation: String },
    /// A `PackageReference` update names the same package twice, as in
    /// `Update="Gamma;Gamma"`. MSBuild can then apply that update even
    /// to a later `Include`. Borzoi only applies it to earlier items.
    DuplicateUpdateIdentity { id: String },
    /// The evaluator couldn't tell when MSBuild would apply the parts of
    /// this `PackageReference` update. See [`DiagnosticKind::UnmodelledUpdateBatch`].
    UnmodelledUpdateBatch { update: String },
    /// The package/framework identity could not be reduced to literal item
    /// identities.
    UnevaluableIdentity { value: String },
    /// The package/framework identity uses MSBuild glob semantics.
    UnsupportedGlob { pattern: String },
    /// The `Exclude` set could not be reduced to literal item identities.
    UnsupportedExclude { value: String },
    /// A metadata value depended on item/metadata evaluation or substitution we
    /// do not model.
    UnevaluableMetadata { name: String, value: String },
    /// The value Borzoi recorded may differ from the one MSBuild reads.
    /// For example, it may contain surrounding spaces, a backslash that
    /// MSBuild rewrites on Unix, or a `<` in an attribute that MSBuild
    /// interprets as XML. This warning concerns the package list. The
    /// general item tables assess the same metadata separately.
    UnreadableMetadata { name: String, value: String },
    /// A declaring `<PackageReference Include="...">` had no local version or
    /// version override, so the effective version is determined elsewhere.
    VersionlessPackageReference { id: String },
}

/// A project construct may have added, removed or changed dependencies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructuralPackageReferenceUncertainty {
    /// The project root SDK could not be evaluated. The SDK may have
    /// contributed implicit package/framework references.
    ProjectSdkUnsupported { sdk: String },
    /// An explicit `<Import Sdk="...">` could not be evaluated.
    ExplicitSdkUnsupported { sdk: String },
    /// An explicit SDK import's `Project` attribute contained unresolved
    /// property syntax, named no file at all, or used a character outside the
    /// path alphabet the walker models, so the import was dropped.
    SdkImportProjectUnresolved { sdk: String, project: String },
    /// The evaluator couldn't resolve the import path or determine whether
    /// MSBuild would treat it as a duplicate. See
    /// [`StructuralCompileItemUncertainty::ImportProjectUnresolved`].
    ImportProjectUnresolved { project: String },
    /// A possible branch of a `Choose` may affect dependencies, or
    /// MSBuild might reject the `Choose` itself.
    UnsupportedChoose,
    /// `TreatAsLocalProperty` may let the project override a property
    /// supplied by the caller, such as one that selects a package version.
    GlobalOptOutUndecided { attribute: String },
}

/// A file that MSBuild can import automatically. Sorting these values puts
/// the file kinds in the order used by [`crate::detect_implicit_imports`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ImplicitImportKind {
    /// `Directory.Build.props` — imported before the project's own
    /// `PropertyGroup`s. Common carrier for cross-project property
    /// defaults.
    DirectoryBuildProps,
    /// `Directory.Build.targets` — imported after the project body.
    /// Typically defines or overrides build targets.
    DirectoryBuildTargets,
    /// `Directory.Packages.props` — Central Package Management
    /// version file (NuGet feature).
    DirectoryPackagesProps,
}
