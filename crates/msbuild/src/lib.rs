//! Read an F# project to find its source files in compile order, the symbols
//! used for conditional compilation and the projects and packages it references.
//!
//! Use [`parse_fsproj`] to evaluate a single file in memory. For example, this
//! project lists a signature file before its implementation.
//!
//! ```
//! use borzoi_msbuild::{ProjectFile, parse_fsproj};
//! use std::{collections::HashMap, path::Path};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let file = ProjectFile::buffer(Path::new("/src/Orders.fsproj"), r#"
//!     <Project>
//!       <ItemGroup>
//!         <Compile Include="Order.fsi" />
//!         <Compile Include="Order.fs" />
//!       </ItemGroup>
//!     </Project>
//! "#)?;
//! let project = parse_fsproj(&file, &HashMap::new(), &HashMap::new())?;
//! assert!(!project.items_uncertain);
//! assert_eq!(project.items[0].include, Path::new("/src/Order.fsi"));
//! assert_eq!(project.items[1].include, Path::new("/src/Order.fs"));
//! # Ok(())
//! # }
//! ```
//!
//! For a project that imports other files or uses an SDK, start with
//! [`parse_fsproj_with_imports`]. You choose how to locate SDKs and expand
//! wildcards. If you evaluate projects repeatedly, you can also
//! [reuse parsed imports](parse_fsproj_with_imports_reusing).
//!
//! # How much of an answer can I use?
//!
//! A successful call can return a partial result. For example, if an import
//! could add a source file, [`ParsedProject::items_uncertain`] warns that the
//! compile list may be incomplete. Check the result you plan to use. A
//! diagnostic about a package needn't affect an unrelated property.
//!
//! * [`ParsedProject::property`] distinguishes a missing value from one
//!   the evaluator couldn't determine.
//! * [`ParsedProject::project_references()`] tells you whether you can rely on
//!   the whole list, only the references it found, or neither.
//! * [`ParsedProject::define_constants()`] describes the evaluated project.
//!   SDK targets can add symbols later when they run the compiler.
//! * [`ParsedProject::diagnostics`] explains problems encountered along the way.

// `document`'s self-reference is `self_cell`'s; nothing here needs its own.
#![forbid(unsafe_code)]

mod build_added_symbols;
mod condition;
mod cost;
mod diagnostic;
pub mod document;
mod dotnet_io;
mod evaluator;
pub mod fsc;
pub mod fsc_arguments;
mod glob;
pub mod glob_resolver;
mod imports;
pub mod observed;
mod project_file;
mod properties;
mod sdk_resolver;
mod target_frameworks;

#[cfg(feature = "test-support")]
pub mod test_support;

pub use build_added_symbols::{AnyNameAdded, BuildAddedSymbols};
pub use diagnostic::{
    CompileConditionReason, CompileConditionUncertainty, CompileItemUncertaintyCause,
    CompileItemUncertaintyCauseKind, DefineConstantsUncertaintyCause,
    DefineConstantsUncertaintyCauseKind, Diagnostic, DiagnosticKind, DiagnosticOrigin,
    HiddenContent, HidingConstruct, ImplicitImportKind, ImportFailReason, LoadTimeError,
    PackageReferenceUncertaintyCause, PackageReferenceUncertaintyCauseKind, Rejection,
    RejectionCause, StructuralCompileItemUncertainty, StructuralPackageReferenceUncertainty,
    UnloadableImport,
};
pub use evaluator::property_reads::{InexactUnset, PropertyRead, PropertyReads};
pub use glob::{GlobDecline, SpecFragment, Unmodelled};
pub use imports::detect_implicit_imports;
pub use project_file::{ProjectFile, ProjectFileError, full_path};
pub use properties::escaping::escape;
pub use properties::trust::UntrustedCause;
pub use sdk_resolver::global_json::{
    GlobalJson, GlobalJsonError, GlobalJsonSettings, GlobalJsonWorkloads, SdkPathEntry, Undecided,
    UndecidedGlobalJson, find_global_json, find_global_json_from, parse_global_json,
};
pub use sdk_resolver::version_spec::{RollForward, VersionSpec};
pub use sdk_resolver::{
    SdkResolveError, SdkVersion, locate_dotnet_sdk, nuget_package_version, resolve_sdk,
    running_sdk_dir, workloads,
};
pub use target_frameworks::target_frameworks;

/// Read a boolean the way MSBuild does when comparing a value with `true`.
/// It accepts `true`, `on`, `yes`, `false`, `off` and `no` in any letter case,
/// with an optional leading `!`. Whitespace matters.
///
/// ```
/// use borzoi_msbuild::msbuild_boolean;
///
/// assert_eq!(msbuild_boolean("YES"), Some(true));
/// assert_eq!(msbuild_boolean("!on"), Some(false));
/// assert_eq!(msbuild_boolean("1"), None);
/// assert_eq!(msbuild_boolean(" true "), None);
/// ```
pub fn msbuild_boolean(value: &str) -> Option<bool> {
    condition::parse_msbuild_bool(value)
}

use borzoi_verdict::Verdict;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The entry files for a single SDK. Supply both files, even for a custom
/// SDK. You can use a file containing just `<Project/>` for an empty one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkPaths {
    /// Base directory for custom imports such as
    /// `<Import Sdk="X" Project="Sdk.Web.props"/>`. Usually the directory
    /// containing `Sdk.props` and `Sdk.targets`.
    ///
    /// Only return a path of the form `…/sdk/<version>/Sdks/<name>/Sdk` for
    /// the running SDK. The evaluator uses that layout to infer toolset
    /// properties such as `MSBuildToolsPath`, regardless of letter case.
    pub root: PathBuf,
    /// The `Sdk.props` file to import before the project body.
    pub props: PathBuf,
    /// The `Sdk.targets` file to import after the project body.
    pub targets: PathBuf,
}

/// Where to look for files imported from an SDK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkResolution {
    /// One SDK with explicit entry files. Use this for `<Project Sdk="…">`.
    Single(SdkPaths),
    /// Resolve the `Project` path in an explicit SDK import against each
    /// directory in order. An empty list means there is nothing to import.
    /// Workload locators can return this form. It supplies no entry files
    /// for the `<Project Sdk="…">` shorthand.
    Roots(Vec<PathBuf>),
}

impl From<SdkPaths> for SdkResolution {
    fn from(paths: SdkPaths) -> Self {
        SdkResolution::Single(paths)
    }
}

/// Find the files for an SDK such as `Microsoft.NET.Sdk`. You can call
/// [`resolve_sdk`] with the .NET installation and package cache you want
/// to use.
///
/// Make all file system queries through the supplied [`observed::Observer`]
/// so the project records them in [`ParsedProject::read_set`].
///
/// If you return an error, the evaluator continues without those SDK files
/// and reports a diagnostic. Distinguish a missing SDK from an incompatible
/// version or an unsupported layout so callers can explain what went wrong.
pub type SdkResolver<'r> =
    dyn Fn(&str, &observed::Observer) -> Result<SdkResolution, SdkResolveError> + 'r;

/// The files to include and exclude for one source or project reference.
/// The evaluator calls the [`GlobResolver`] for a wildcard or an `Exclude`.
///
/// The evaluator has expanded properties, removed unsupported item and
/// metadata references and split both lists. Each [`SpecFragment`] still
/// contains MSBuild escapes. For example, `a%3bb.fs` names one file with a
/// semicolon in its name. Use the fragment's classification before decoding it.
pub struct GlobRequest<'a> {
    /// Absolute directory of the entry project. Resolve relative paths
    /// against it even when an imported file supplied the item.
    pub base_dir: &'a Path,
    /// `Include` fragments in document order. A literal path can name a
    /// file that doesn't exist.
    pub include: &'a [SpecFragment],
    /// `Exclude` fragments in document order. Empty if there is no `Exclude`.
    /// The matching rules depend on whether the include is a literal or
    /// a wildcard. See [`SpecFragment::excludes_from_globs`].
    pub excludes: &'a [SpecFragment],
    /// Use this observer for every file system query.
    pub observer: &'a observed::Observer,
}

/// Expand an item's wildcards and apply its exclusions. Use
/// [`glob_resolver::resolve`] for the built-in file system implementation.
///
/// Return absolute paths in MSBuild order. The evaluator uses that order
/// directly, so it can affect F# compilation. Return an empty list if
/// nothing matches. If you can't determine the list, return [`GlobDecline`]
/// so the evaluator can report the problem and mark the result uncertain.
pub type GlobResolver<'r> = dyn Fn(&GlobRequest<'_>) -> Result<Vec<PathBuf>, GlobDecline> + 'r;

/// The XML element that supplied an item. For compile order, read
/// [`ParsedProject::items`] in order. The evaluator also takes `CompileOrder`
/// metadata into account. Project references have a
/// [separate list](ParsedProject::project_references()).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Compile,
    CompileBefore,
    CompileAfter,
    ProjectReference,
}

/// What the evaluator knows about one metadata value after applying the
/// attribute and any child elements in order. For example, a conditional
/// write to `ReferenceOutputAssembly` can change whether the compiler
/// receives a reference. Check for [`Self::Unknown`] before using a default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemMetadataValue {
    /// The effective value. `None` covers missing, empty and explicitly
    /// cleared metadata. MSBuild reads all three as an empty string.
    Known(Option<String>),
    /// The value could differ in the build. For example, the evaluator
    /// couldn't tell whether the last conditional write applied.
    Unknown,
}

impl ItemMetadataValue {
    /// Construct a known value from a string.
    pub fn known(value: impl Into<String>) -> Self {
        ItemMetadataValue::Known(Some(value.into()))
    }

    /// The metadata is known to be absent or empty.
    pub const ABSENT: ItemMetadataValue = ItemMetadataValue::Known(None);
}

/// A source file or project reference after evaluation. The five metadata
/// values apply to [`ItemKind::ProjectReference`] items. Use them together
/// when deciding whether the compiler receives the referenced assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedItem {
    pub kind: ItemKind,
    /// The absolute path after resolving `Include` against the entry project
    /// directory. On Unix, the evaluator treats backslashes as separators,
    /// collapses repeated separators and resolves `.` and `..` without following
    /// symbolic links. It preserves a trailing separator. On Windows, the
    /// evaluator leaves the joined path as it is.
    pub include: PathBuf,
    /// Whether the build should pass the referenced output to the compiler.
    /// For example, a project can set `ReferenceOutputAssembly="false"` to
    /// build a dependency without referencing its DLL. Check
    /// [`Self::output_item_type`] too, since the DLL can still reach the
    /// compiler through another item. Use [`msbuild_boolean`] for an explicit
    /// value.
    pub reference_output_assembly: ItemMetadataValue,
    /// Kinds of assets to exclude, separated by semicolons. A list containing
    /// `compile` or `all` excludes compile assets from the reference.
    pub exclude_assets: ItemMetadataValue,
    /// Kinds of assets to include. The default is `all`. Omitting `compile`
    /// can stop compile assets from reaching downstream projects even when
    /// the direct reference still reaches this project's compiler.
    pub include_assets: ItemMetadataValue,
    /// Kinds of assets to keep private. For example, `compile` lets this
    /// project use the reference but prevents projects that depend on this
    /// one from inheriting it.
    pub private_assets: ItemMetadataValue,
    /// An additional item type for the referenced project's output.
    /// For example, `OutputItemType="Reference"` can put the DLL on the
    /// compiler's reference path even with `ReferenceOutputAssembly="false"`.
    pub output_item_type: ItemMetadataValue,
    /// The reference carries metadata that could change which output the
    /// compiler sees in a way the evaluator doesn't model. For example,
    /// `Targets="Clean"` can remove the output and `SetConfiguration` can
    /// select a different build. Don't assume this is an ordinary compile
    /// reference when the flag is set.
    ///
    /// This flag also covers `BuildReference`, `SetPlatform`, `SetTargetFramework`,
    /// `AdditionalProperties`, `UndefineProperties`, `Properties`,
    /// `GlobalPropertiesToRemove` and `SkipGetTargetFrameworkProperties`.
    /// It is always false on source files.
    pub unmodelled_reference_metadata: bool,
    /// Byte range in the entry project for the item or the import that
    /// brought it in.
    pub span: Range<usize>,
}

impl ResolvedItem {
    /// The five metadata values for a project reference, paired with the names
    /// MSBuild uses for them.
    pub fn published_metadata(&self) -> [(&'static str, &ItemMetadataValue); 5] {
        // List every field explicitly so new metadata can't escape comparison
        // with MSBuild just because a test doesn't know its name yet.
        let ResolvedItem {
            kind: _,
            include: _,
            reference_output_assembly,
            exclude_assets,
            include_assets,
            private_assets,
            output_item_type,
            unmodelled_reference_metadata: _,
            span: _,
        } = self;
        [
            ("ReferenceOutputAssembly", reference_output_assembly),
            ("ExcludeAssets", exclude_assets),
            ("IncludeAssets", include_assets),
            ("PrivateAssets", private_assets),
            ("OutputItemType", output_item_type),
        ]
    }
}

/// How a `PackageReference` affects the dependency list. `Include` adds an
/// entry. `Update` changes matching entries already in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageRefOp {
    Include,
    Update,
}

/// One package dependency after property expansion and updates. Check
/// [`ParsedProject::package_references_uncertain`] before relying on the
/// version or the dependency list. The caller interprets the NuGet version
/// range and asset lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageReference {
    /// Always [`PackageRefOp::Include`] in the result. The evaluator has
    /// already applied matching updates.
    pub op: PackageRefOp,
    /// One package ID. A semicolon-separated `Include` can produce several
    /// references.
    pub id: String,
    /// The effective version when the evaluator can establish it. Otherwise
    /// this is the local `Version` value, if any. A centrally managed version
    /// can still apply even when there is no local value.
    pub version: Option<String>,
    /// The `VersionOverride` value supplied for a centrally managed package.
    pub version_override: Option<String>,
    /// The expanded `IncludeAssets` list, if supplied.
    pub include_assets: Option<String>,
    /// The expanded `ExcludeAssets` list, if supplied.
    pub exclude_assets: Option<String>,
    /// The expanded `PrivateAssets` list, if supplied.
    pub private_assets: Option<String>,
    /// Byte span of the originating XML element in the entry project source.
    pub span: Range<usize>,
}

/// A centrally managed package version from `<PackageVersion>`.
/// The version string can be a NuGet range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageVersion {
    /// The package id from `Include`, after `$(...)` expansion and
    /// `;`-splitting.
    pub id: String,
    /// `Version` metadata (attribute or child element), `$(...)`-expanded.
    pub version: Option<String>,
    /// Byte span of the originating XML element in the entry project source.
    pub span: Range<usize>,
}

/// A package that Central Package Management adds implicitly. The NuGet
/// resolver combines these entries with the project's own dependencies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalPackageReference {
    /// The package id from `Include`, after `$(...)` expansion and
    /// `;`-splitting.
    pub id: String,
    /// Raw evaluated package metadata.
    pub version: Option<String>,
    pub version_override: Option<String>,
    pub include_assets: Option<String>,
    pub exclude_assets: Option<String>,
    pub private_assets: Option<String>,
    /// Byte span of the originating XML element in the entry project source.
    pub span: Range<usize>,
}

/// A shared framework the project references, for example
/// `Microsoft.AspNetCore.App`. This records the name only. The build
/// selects the targeting pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameworkReference {
    /// The `Include` value, after `$(…)` expansion and `;`-splitting.
    pub name: String,
    /// Byte span of the originating XML element in the entry project source.
    pub span: Range<usize>,
}

/// The result of evaluating a project and any imports the evaluator followed.
///
/// When a result affects a decision, check the field that describes its
/// reliability. For example, check [`Self::items_uncertain`] before using the
/// compile order and call [`Self::property`] to look up a property. The
/// [`Self::is_partial`] flag alone can't tell you which answers are usable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProject {
    /// Source files in F# compile order. Check [`Self::items_uncertain`] before
    /// relying on the list. Read project dependencies separately with
    /// [`Self::project_references()`].
    ///
    /// Read the table from top to bottom. Within each row, items keep
    /// their document order.
    ///
    /// | Element | `CompileOrder` metadata |
    /// | --- | --- |
    /// | `Compile` | `CompileFirst` |
    /// | `CompileBefore` | |
    /// | `Compile` | `CompileBefore` |
    /// | `Compile` | ordinary source files |
    /// | `Compile` | `CompileAfter` |
    /// | `CompileAfter` | |
    /// | `Compile` | `CompileLast` |
    pub items: Vec<ResolvedItem>,
    /// `<ProjectReference Include="...">` items in document order.
    /// Each `include` is the path to a referenced project file (csproj,
    /// fsproj, etc.), resolved against the entry project's directory
    /// the same way `<Compile>` includes are.
    pub(crate) project_references: Vec<ResolvedItem>,
    /// `true` if [`Self::project_references()`] may diverge from MSBuild's
    /// evaluated item list. Consumers deriving *reference semantics* from
    /// the list — the LSP's compile-closure walk — must not trust it when
    /// set. The causes, each verified against `dotnet build`/`dotnet
    /// msbuild` probes:
    ///
    /// - A `<ProjectReference Update="…">` that may run, or a `Remove="…"`
    ///   that may run and that we could not apply exactly (an `Update` is not
    ///   modelled, so earlier `Include`s stand un-mutated in the list). A
    ///   `Remove` is applied when its spec resolves to identities we know —
    ///   literal paths, and the items of `@(Type)` / `@(Type->Exists())` over a
    ///   list known exactly — and each comparison lies in the domain where we
    ///   reproduce MSBuild's path matching (`evaluator::item_spec`). "May run"
    ///   includes a mutation behind a condition we could not evaluate — on the
    ///   element itself, on its enclosing `<ItemGroup>`, or an undecided
    ///   `<Choose>`/`<When>` chain — since the real build may execute it (a
    ///   probed `Update` writing `ReferenceOutputAssembly=false`, or a
    ///   `Remove`, really does strip the reference from `ReferencePath`).
    /// - A gate decided only by an *unpinned* property (one written under a
    ///   condition we couldn't evaluate) or an SDK-tainted read — or an
    ///   `Include` or `Exclude` **value** expanded from one, or from a name
    ///   the walk holds no value of and cannot show undefined (a write it
    ///   refused to compute), whether the walk keeps the item or drops it
    ///   (the captured path may hold a different target, or none, in the
    ///   real build, and a dropped one is an item MSBuild has): the real build may
    ///   take the other branch, running a skipped mutation or dropping a
    ///   captured `Include` (a phantom edge). A cleanly-decided gate over
    ///   undefined-but-never-written properties is trusted: under the
    ///   environment model (`extra_properties` ARE the environment) those
    ///   are genuinely unset. (Untrusted reads in *metadata* gates or
    ///   values degrade that item's metadata to
    ///   [`ItemMetadataValue::Unknown`] instead of flipping this flag.)
    /// - An `<ItemDefinitionGroup>` declaring `<ProjectReference>` metadata
    ///   defaults: probed, the default lands on every ProjectReference item
    ///   (regardless of document order) and e.g. a
    ///   `ReferenceOutputAssembly=false` default empties `ReferencePath`,
    ///   while the captured items still read as full references.
    /// - Content the walk did not enter ([`Self::hidden_content`]): an
    ///   `<Import>` it could not follow (unresolved or failed) or whose gate it
    ///   could not decide, in an SDK file as in a user's. The file may carry
    ///   any of the above, import a user file that does, or import a file a
    ///   later import names again, which MSBuild then skips as a duplicate. And
    ///   an `<Import>` whose gate an untrusted value decided, wherever it is.
    ///
    /// Deliberately out of contract: `<Target>`-time item mutation. This
    /// field describes the *evaluated* (static) item list; whether a target
    /// runs is a build-graph question no static evaluator can settle, and
    /// the same boundary already applies to Compile items from targets.
    ///
    /// A corresponding diagnostic ([`DiagnosticKind::UnsupportedItemOperation`],
    /// [`DiagnosticKind::UnsupportedCondition`],
    /// [`DiagnosticKind::UnresolvedImport`], …) is emitted alongside.
    ///
    /// This flag is about items the list may hold that the build lacks (or
    /// holds at another identity). Items the build has that the list may
    /// *lack* are [`Self::project_references_incomplete`]'s; the list is
    /// MSBuild's exactly only when both are `false`.
    pub(crate) project_references_uncertain: bool,
    /// `true` if [`Self::project_references()`] may lack an item MSBuild's
    /// evaluated list has, while every item it holds is one MSBuild has too
    /// (unless [`Self::project_references_uncertain`] says otherwise). Set when
    /// the walk dropped an `Include` it reached that may run in the real
    /// build:
    ///
    /// - behind a gate, on the element or its `<ItemGroup>`, decided by a read
    ///   the walk doubts (a write it refused to compute, one under a gate it
    ///   could not decide, an SDK-tainted value, a toolset or environment name
    ///   it holds no exact value of), whichever way the gate went for the walk;
    /// - behind a condition the walk does not model;
    /// - in a still-possible branch of a `<Choose>` it could not decide;
    /// - whose value it could not expand (an unevaluable expression, a
    ///   wildcard or item reference it cannot resolve).
    ///
    /// Not claimed: that the flag is set only where MSBuild's list really may
    /// be longer. It over-declines on shapes the walk could decide (#1184): a
    /// `<When>` after an undecided one that a clean write decides false, the
    /// same nested in the undecided branch, an `Exclude` reading a doubted
    /// name from an `Include` that is empty whatever any name holds, a padded
    /// bare read (`$( P)`) in an `Include`, and a proven
    /// `Remove="@(ProjectReference)"` after a dropped `Include` (the mark
    /// carries no position in item order to clear it by). Each costs the
    /// project its env's completeness, not an edge.
    ///
    /// The Compile items and the defines doubt the same gates in both
    /// directions ([`Self::items_uncertain`], [`Self::define_constants_uncertain`]),
    /// and so does the reference list, through this flag: a reference missing
    /// from a list with this set is no proof the build lacks it (#1181). A
    /// consumer that reads the list as the build's whole reference set — a
    /// reference closure claiming completeness — must decline when it is set;
    /// one that reads only the items present (a cycle through captured edges,
    /// a missing target of a captured reference) may still use them.
    pub(crate) project_references_incomplete: bool,
    /// See [`Self::assembly_references()`].
    pub(crate) assembly_references: Verdict<Vec<String>, AssemblyReferencesUnknown>,
    /// Direct package dependencies in document order. An `Update` applies
    /// to every earlier `Include` with the same ID, ignoring case. An update
    /// without a match adds nothing. Check [`Self::package_references_uncertain`]
    /// before resolving dependencies from this list.
    pub package_references: Vec<PackageReference>,
    /// `<PackageVersion>` items in document order. These are central package
    /// versions, not direct dependencies on their own.
    pub package_versions: Vec<PackageVersion>,
    /// `<GlobalPackageReference>` items in document order.
    pub global_package_references: Vec<GlobalPackageReference>,
    /// `<FrameworkReference>` items in document order.
    pub framework_references: Vec<FrameworkReference>,
    /// Properties assigned by the project and its imports. This map excludes
    /// reserved properties and the caller's global inputs. It can contain
    /// tentative values and omit assignments the evaluator couldn't compute.
    /// Use [`Self::property`] to find out whether a value is reliable.
    pub properties: HashMap<String, String>,
    /// F# preprocessor symbols from the evaluated `$(DefineConstants)`,
    /// parsed as a `;`-separated list with whitespace trimmed and empty
    /// segments dropped. Order and duplicates from the source value are
    /// preserved — callers wanting set semantics (e.g. feeding the
    /// preprocessor) can collect into a `HashSet`.
    ///
    /// Unlike [`Self::properties`] this *does* incorporate
    /// `extra_properties` (MSBuild global properties — e.g. when the
    /// caller passes `DefineConstants=DEBUG` to model `-p:DefineConstants=DEBUG`),
    /// so the list reflects the effective evaluated value rather than
    /// only what the project file itself wrote. Property-name lookup is
    /// case-insensitive (MSBuild semantics); individual segment casings
    /// are preserved (F# preprocessor symbols are case-sensitive).
    pub(crate) define_constants: Vec<String>,
    /// The entries in `TargetFrameworks`, or the single `TargetFramework`
    /// when there is no list. Use [`target_frameworks`](fn@target_frameworks)
    /// to read them. Splitting the string in [`Self::properties`] can mistake
    /// an escaped semicolon for a separator.
    pub target_frameworks: Vec<String>,
    /// The `LangVersion` text with surrounding whitespace removed, for
    /// example `8.0` or `preview`. `None` if unset or empty. This includes
    /// values supplied by the caller. Use [`Self::property`] if you need to
    /// know whether the value is reliable.
    pub lang_version: Option<String>,
    /// The same `LangVersion` value with whitespace preserved, as the F#
    /// compiler task takes it. `None` if unset or empty.
    pub lang_version_untrimmed: Option<String>,
    /// The `OtherFlags` text the F# compiler task appends to its arguments.
    /// Preserves whitespace. `None` if unset or empty.
    pub other_flags: Option<String>,
    /// The base name of the output file, without `TargetExt`. For example,
    /// a project with `AssemblyName=Orders` and `TargetName=Store` can produce
    /// `Store.dll`. Spaces in the name count.
    ///
    /// The evaluator uses `TargetName` first and falls back to `AssemblyName`.
    /// `Known(None)` means both were empty or unset, so the project file's
    /// stem supplies the default. `Unknown` means you can't safely choose a
    /// file by name. This includes a value made up entirely of whitespace.
    pub target_name: ItemMetadataValue,
    /// Property values and their reliability at the end of evaluation,
    /// including global and reserved properties. Use [`Self::property`]
    /// to look up a name.
    pub property_reads: PropertyReads,
    /// What the project and imported files outside the entry SDK declare,
    /// even in branches the build wouldn't take. Workload manifests have
    /// their own record in [`Self::workload_definitions`].
    pub foreign_definitions: ForeignDefinitions,
    /// Declarations from the workload manifests the evaluator visited.
    pub workload_definitions: ForeignDefinitions,
    /// Files in the SDK version directory that a file outside it imported
    /// directly, apart from the usual `Sdk.props` and `Sdk.targets`. For
    /// example, the project might import `Microsoft.CSharp.targets` itself.
    pub sdk_files_imported_from_outside: BTreeSet<PathBuf>,
    /// Assignments outside the SDK and its workload manifests that prevent
    /// [`crate::fsc`] from establishing the compiled assembly name.
    ///
    /// For each property, the lowercase key maps to the first value outside
    /// the accepted format, or `None` if the evaluator couldn't determine
    /// the assignment. A later valid assignment doesn't erase this record.
    /// Another property could already have copied the earlier value.
    pub foreign_write_failures: BTreeMap<String, Option<String>>,
    /// Canonical paths of workload manifests loaded from outside the SDK
    /// installation. For example, a `userlocal` marker can direct the
    /// resolver to the user's own manifests.
    pub workload_manifests_outside_install: BTreeSet<PathBuf>,
    /// Files imported from the SDK version directory. Each canonical path
    /// is relative to that directory, even if the import used a symlink.
    pub imported_sdk_files: BTreeSet<PathBuf>,
    /// Workload files read during evaluation. Each path is relative to
    /// `sdk-manifests` and uses `/` separators.
    pub workload_manifest_files: BTreeSet<String>,
    /// Whether MSBuild could take additional command-line arguments from
    /// a response file. The evaluator doesn't apply those arguments.
    pub auto_response_file: AutoResponseFile,
    /// The first place where the evaluator might have missed part of the
    /// project. For example, a skipped import can introduce properties,
    /// source files and references.
    ///
    /// When this is set, [`Self::foreign_definitions`] may be incomplete,
    /// [`Self::items_uncertain`] is true, and [`Self::project_references()`]
    /// and [`Self::define_constants()`] both return `Unknown`.
    pub hidden_content: Option<HiddenContent>,
    /// The first reason the evaluator can establish that MSBuild will
    /// reject the project. For example, an unconditional import can name
    /// a missing file. `None` means no rejection was established. MSBuild
    /// can still reject a construct the evaluator couldn't interpret.
    ///
    /// The parser still returns `Ok` so you can read the diagnostics and
    /// tell when a file change might fix the problem. If this field is set,
    /// no property or item list is a reliable build result. Both uncertainty
    /// flags are set, and the methods for reading references and defines
    /// return `Unknown`. Fields such as [`Self::properties`] and
    /// [`Self::lang_version`] still contain the evaluator's best guesses.
    pub rejection: Option<Rejection>,
    /// Problems encountered while evaluating the project and its imports.
    pub diagnostics: Vec<Diagnostic>,
    /// True if the evaluator reported any diagnostic. For example, an SDK
    /// target can trigger a diagnostic without changing the list of source
    /// files. Use [`Self::items_uncertain`] to check that list.
    pub is_partial: bool,
    /// Whether the source files or their order may differ from MSBuild's
    /// evaluation. For example, a conditional `Compile` item could add a
    /// file, or an import the evaluator couldn't follow could remove one.
    /// [`Self::hidden_content`] always sets this flag.
    ///
    /// The flag covers SDK files too. For example, the SDK can include
    /// `**/*.fs` ahead of the project's own sources. A diagnostic in SDK
    /// code that cannot affect the compile list needn't set the flag.
    ///
    /// Two limits matter even when this flag is false. An earlier property
    /// assignment that expanded a missing name to an empty string can leave
    /// an incorrect path without a diagnostic on the item. Also, targets can
    /// change the list at build time. In particular, the list can omit
    /// generated files such as `AssemblyInfo.fs`.
    pub items_uncertain: bool,
    /// Conditions on source files or their groups that the evaluator couldn't
    /// decide. This explains only some of the reasons for [`Self::items_uncertain`].
    pub compile_condition_uncertainties: Vec<CompileConditionUncertainty>,
    /// Reasons the evaluator couldn't establish the source list or its order.
    pub compile_item_uncertainties: Vec<CompileItemUncertaintyCause>,
    /// Whether package or framework dependencies, versions or metadata may
    /// differ from MSBuild's. If this is set, don't use the lists to resolve
    /// dependencies. You can still inspect the entries the evaluator found.
    ///
    /// This applies to direct and global packages, central versions and
    /// framework references. An unresolved SDK matters here too. For
    /// example, the SDK can add an implicit reference to FSharp.Core.
    pub package_references_uncertain: bool,
    /// Reasons the evaluator set [`Self::package_references_uncertain`].
    pub package_reference_uncertainties: Vec<PackageReferenceUncertaintyCause>,
    /// `true` if the evaluated [`Self::define_constants()`] may diverge from
    /// MSBuild, for one of two reasons:
    ///
    /// - a `<DefineConstants>` write (or the `<PropertyGroup>`
    ///   condition gating one) relied on a property we couldn't resolve (e.g. a
    ///   `'$(TargetFramework)' == …`-conditioned define in a multi-targeted
    ///   project);
    /// - the walk passed content it did not enter ([`Self::hidden_content`]),
    ///   in an SDK file as in a user's. That content may write
    ///   `DefineConstants` or import a user file that does, and no later read
    ///   need see the write: it may be the last, and the
    ///   `$(DefineConstants);FOO` append reads its own name without doubting
    ///   the set (#843, #862). So this is `true` whenever `hidden_content` is
    ///   `Some`, as [`Self::items_uncertain`] is.
    ///
    /// The preprocessor-symbol analogue of [`Self::items_uncertain`]: a
    /// consumer that folds files under these `#if` symbols (cross-file name
    /// resolution) should refuse and fall back when this is set, since the
    /// wrong branches would otherwise be taken.
    ///
    /// A write in an SDK's own files counts as a project's does: one whose gate
    /// or value the walk cannot pin raises this, but for the write of `TRACE`
    /// below. So the
    /// configuration's symbol (`DEBUG`) is in the list, or the list is doubted.
    /// `DisableDiagnosticTracing`, under which a target rewrites the list, raises
    /// it as well.
    ///
    /// **Not in the list, and not flagged** (#1250,
    /// `docs/completed/sdk-implicit-defines-plan.md`): `TRACE`, which the SDK adds in a
    /// `<Choose>` the walk leaves undecided, and the framework's symbols
    /// (`NET8_0`, `NET8_0_OR_GREATER`), which its targets add
    /// ([`Self::build_added_symbols`] recognises these names). Flagging them
    /// would doubt every SDK project. So the list is MSBuild's without the
    /// SDK's symbols, and a `$(DefineConstants)` append's own read is that view
    /// too, unless the walk has hidden content that may have written it. Only a
    /// read of the list as a whole `;`-separated fragment is an append. Text
    /// beside the reference (`$(DefineConstants)MINE`), or a function of the
    /// list, builds a symbol out of the SDK's, which the view lacks, and doubts
    /// the list.
    pub(crate) define_constants_uncertain: bool,
    /// Concrete events that made [`Self::define_constants_uncertain`] true —
    /// the define-axis twin of [`Self::compile_item_uncertainties`], and the
    /// only channel that can say *why* the `#if` symbol set is untrusted.
    ///
    /// The flag is raised at exactly two sites (a diagnostic pushed while in
    /// define context, and the walk's first latch of hidden content), each of
    /// which pushes here at the same moment, so
    /// `define_constants_uncertain == !define_constants_uncertainties.is_empty()`
    /// holds by construction; `define_uncertainty_and_its_causes_agree` pins it.
    pub(crate) define_constants_uncertainties: Vec<DefineConstantsUncertaintyCause>,
    /// The [`SdkPaths::root`] of the entry project's own SDK, declared by
    /// `<Project Sdk="…">` or a leading explicit import of `Sdk.props`.
    /// An SDK reached only through another imported file doesn't count.
    /// `None` if the entry project has no such SDK or it couldn't be resolved.
    pub resolved_sdk_root: Option<PathBuf>,
    /// Names listed in `TreatAsLocalProperty`, in lowercase. A project can
    /// override a global property from the point where it lists that name,
    /// including in later imports. Reserved names stay protected even if
    /// they appear here.
    ///
    /// For example, if you set `TargetFramework` to evaluate one framework,
    /// check whether the project could have replaced your value. An entry
    /// containing `$(` means the evaluator couldn't expand the name. Treat
    /// it as a possible match. A missing entry in [`Self::properties`] alone
    /// can't rule out an override.
    pub locally_overridable_properties: BTreeSet<String>,
    /// File system queries and their answers, including missing paths and
    /// queries made by your resolvers. If the source and arguments are
    /// unchanged and [`observed::ReadSet::first_stale`] returns `None`,
    /// you can reuse the result. [`parse_fsproj`] leaves this set empty.
    pub read_set: observed::ReadSet,
    /// Number of file system queries of each kind, including repeats.
    pub read_counts: observed::ReadCounts,
}

/// Whether MSBuild can get extra switches from a response file. For example,
/// a file can supply another global property with `-p:`. The evaluator doesn't
/// apply these switches. A command line with `-noAutoResponse` skips them.
///
/// MSBuild looks for `MSBuild.rsp` beside MSBuild itself and for the nearest
/// `Directory.Build.rsp` in the project directory or its ancestors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AutoResponseFile {
    /// The evaluator didn't check, either because this was an in-memory
    /// evaluation or because it couldn't identify the SDK running MSBuild.
    #[default]
    Unread,
    /// The evaluator checked both locations and found no response file.
    Absent,
    /// The path of a response file the evaluator found.
    Present(PathBuf),
}

/// Which files declare each name. [`ParsedProject::foreign_definitions`]
/// covers the project and imports outside the SDK, such as
/// `Directory.Build.props` and package build files. Workload manifests have
/// a separate index in [`ParsedProject::workload_definitions`].
///
/// A declaration counts even if its condition is false or it appears inside a
/// target that never runs. Check [`ParsedProject::hidden_content`] to see if
/// the evaluator could have missed other files.
///
/// The maps use lowercase names as written. Prefer the query methods if
/// you're trying to rule out a definition. For example, a task can write
/// `<Output PropertyName="$(Name)" …/>`. [`Self::defines_property`] treats
/// this as a possible definition of any property.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ForeignDefinitions {
    /// Properties: every element directly inside a `<PropertyGroup>`,
    /// wherever the group sits, and every task `<Output PropertyName="…">`.
    pub properties: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Properties that targets can write when the build runs.
    pub build_time_properties: BTreeMap<String, BTreeSet<PathBuf>>,
    /// `<Target Name="…">` definitions.
    pub targets: BTreeMap<String, BTreeSet<PathBuf>>,
    /// `<UsingTask TaskName="…">` registrations, possibly namespace-qualified.
    pub tasks: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Files specifying which targets to run, grouped by the attribute
    /// name (`defaulttargets` or `initialtargets`).
    pub target_selections: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Item types: every element directly inside an `<ItemGroup>`, wherever
    /// the group sits, and every task `<Output ItemName="…">`.
    pub items: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Item types that targets can add to, remove from or update when the
    /// build runs.
    pub build_time_items: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Item types that something removes or updates items of (`Remove` or
    /// `Update`), in a target or not.
    pub altered_items: BTreeMap<String, BTreeSet<PathBuf>>,
    /// The `Content` and `None` items, in targets too, that may be an assembly:
    /// a file name without its extension, or `*` for one that may have any name.
    pub assembly_candidates: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Item types with default metadata in an `ItemDefinitionGroup`.
    /// A default by itself doesn't add anything to [`Self::items`].
    pub item_definitions: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Metadata names in item declarations and defaults, including child
    /// elements and attributes. Attribute names keep their prefixes and
    /// include namespace declarations. Item operations, their modifiers,
    /// `Condition` and `Label` are excluded.
    pub item_metadata: BTreeMap<String, BTreeSet<PathBuf>>,
    /// The documents holding an element with a `Condition` attribute.
    pub conditioned: BTreeSet<PathBuf>,
    /// Files that may expand a property, item or metadata reference.
    /// Includes references split by XML comments, text the evaluator
    /// couldn't read and bodies MSBuild interprets as XML.
    pub expanding: BTreeSet<PathBuf>,
    /// Files with conditions or expansions outside the patterns NuGet uses
    /// in generated `.nuget.g.props` and `.nuget.g.targets` files. For
    /// example, NuGet can condition an import on the existence of a path
    /// under `$(NuGetPackageRoot)`.
    pub unlike_nuget: BTreeSet<PathBuf>,
    /// Files with a wildcard in `Include`, `Exclude`, `Remove` or `Update`.
    /// For example, `sub/../Args*.fs` can give a file the item identity
    /// `sub/../Args.fs` even though the resolved path omits `sub/..`.
    pub globbing: BTreeSet<PathBuf>,
}

/// Could this text contain a property, item or metadata expansion?
fn may_contain_expansion(text: &str) -> bool {
    // MSBuild can join the two halves of Test$<!--a--> <!--b-->(X)
    // after dropping the whitespace between the comments. Ignoring all
    // whitespace catches that case, at the cost of also matching "$ (".
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    text.contains("$(") || text.contains("@(") || text.contains("%(")
}

/// Join the text around XML comments. Return `None` if [`document::text`]
/// can't read a fragment.
fn text_across_comments(node: roxmltree::Node<'_, '_>) -> Option<String> {
    let mut text = String::new();
    for child in document::every_child(node).filter(roxmltree::Node::is_text) {
        text.push_str(&document::text(child)?);
    }
    Some(text)
}

/// The atoms of the conditions on the groups NuGet's restore writes
/// ([`matches_nuget_restore_pattern`]): `'$(name)' op 'value'`, with the value as given, or
/// with any literal holding no quote where `None`.
pub(crate) const NUGET_GUARDS: &[(&str, &str, Option<&str>)] = &[
    ("ExcludeRestorePackageImports", "!=", Some("true")),
    ("TargetFramework", "==", Some("")),
    ("TargetFramework", "==", None),
    ("Language", "==", None),
    ("Language", "!=", None),
];

/// Does this part of a group condition match one of [`NUGET_GUARDS`]?
pub(crate) fn nuget_group_atom(atom: &str) -> bool {
    NUGET_GUARDS.iter().any(|(name, op, value)| {
        // `'$(name)' op 'compared'`, read off by borrowed slices.
        let compared = atom
            .strip_prefix("'$(")
            .and_then(|rest| rest.strip_prefix(*name))
            .and_then(|rest| rest.strip_prefix(")' "))
            .and_then(|rest| rest.strip_prefix(*op))
            .and_then(|rest| rest.strip_prefix(" '"))
            .and_then(|rest| rest.strip_suffix('\''));
        compared.is_some_and(|compared| match value {
            Some(value) => compared == *value,
            None => !may_contain_expansion(compared) && !compared.contains('\''),
        })
    })
}

/// Whether `node`, an element holding a condition or an expansion, is one
/// of the shapes NuGet's restore writes into `obj/*.nuget.g.props` and
/// `.targets` (`BuildAssetsUtils`, NuGet.Client):
///
/// - a `PropertyGroup`, `ItemGroup` or `ImportGroup` of the root whose
///   condition is a conjunction (` AND `) of `'$(ExcludeRestorePackageImports)'
///   != 'true'`, `'$(TargetFramework)' == ''`, `'$(TargetFramework)' == 'x'`,
///   `'$(Language)' == 'x'` and `'$(Language)' != 'x'`, `x` literal;
/// - a property of such a group conditioned `'$(Name)' == ''` on its own
///   name, its text literal or `$(MSBuildThisFileDirectory)` and a literal;
///   each condition compared with only its ends trimmed, as NuGet pads them,
///   so a quoted path's spaces are the path's;
/// - an item of such a group, or an `Import` of one, whose `Include` or
///   `Project` is a literal or `$(NuGetPackageRoot)` and a literal, with no
///   condition or `Exists('…')` of that same text; its metadata literal.
///
/// A literal holds no expansion. Every other element with a condition or an
/// expansion is not NuGet's, which [`ForeignDefinitions::unlike_nuget`]
/// records.
fn matches_nuget_restore_pattern(node: roxmltree::Node<'_, '_>) -> bool {
    // As MSBuild reads them: a literal tab or line break kept, where
    // `roxmltree` turns it into a space.
    let attribute = |name: &str| {
        node.attributes()
            .find(|a| a.name().eq_ignore_ascii_case(name))
            .and_then(|a| document::attribute(node, a.name()))
    };
    let tag = crate::document::element_name(node);
    let parent = node.parent_element();
    let parent_tag = parent
        .map(crate::document::element_name)
        .unwrap_or_default();
    let is_root = |n: Option<roxmltree::Node<'_, '_>>| {
        n.is_some_and(|n| {
            crate::document::element_name(n) == "Project" && n.parent_element().is_none()
        })
    };
    let literal = |text: &str| !may_contain_expansion(text);
    // Declarations and prefixes included: NuGet writes none here.
    let only = |allowed: &[&str]| {
        evaluator::loader::attribute_names(node)
            .iter()
            .all(|a| allowed.iter().any(|n| a.eq_ignore_ascii_case(n)))
    };
    let group_atom = nuget_group_atom;
    let rooted_literal = |text: &str, root: &str| literal(text.strip_prefix(root).unwrap_or(text));
    // One `Exists` of one quoted literal: a path holding a quote could close
    // the literal and add another call (`a') Or Exists('b`).
    let exists_of = |condition: Option<&str>, path: &str| {
        !path.contains('\'') && condition.is_none_or(|c| c.trim() == format!("Exists('{path}')"))
    };
    let group = ["PropertyGroup", "ItemGroup", "ImportGroup"];
    if group.contains(&tag) && is_root(parent) {
        return only(&["Condition"])
            && attribute("Condition").is_some_and(|c| c.trim().split(" AND ").all(group_atom));
    }
    if !(group.contains(&parent_tag) && is_root(parent.and_then(|p| p.parent_element()))) {
        // Item metadata: a child of an item of such a group, literal.
        let item_of_group = parent.is_some_and(|item| {
            item.parent_element().is_some_and(|g| {
                crate::document::element_name(g) == "ItemGroup" && is_root(g.parent_element())
            })
        });
        return item_of_group
            && only(&[])
            && text_across_comments(node).is_some_and(|t| literal(&t));
    }
    match parent_tag {
        "PropertyGroup" => {
            only(&["Condition"])
                && attribute("Condition").is_some_and(|c| c.trim() == format!("'$({tag})' == ''"))
                && text_across_comments(node)
                    .is_some_and(|t| rooted_literal(&t, "$(MSBuildThisFileDirectory)"))
        }
        "ItemGroup" | "ImportGroup" => {
            let (operation, expected) = if parent_tag == "ItemGroup" {
                ("Include", tag != "Import")
            } else {
                ("Project", tag == "Import")
            };
            expected
                && only(&[operation, "Condition"])
                && attribute(operation).is_some_and(|path| {
                    rooted_literal(&path, "$(NuGetPackageRoot)")
                        && exists_of(attribute("Condition").as_deref(), &path)
                })
                && text_across_comments(node).is_some_and(|t| t.trim().is_empty())
        }
        _ => false,
    }
}

/// The operations of an item element.
const ITEM_OPERATIONS: &[&str] = &["Include", "Exclude", "Remove", "Update"];

/// The other attributes of an item element that are not metadata: its
/// operations' modifiers, its condition and its label.
const ITEM_MODIFIERS: &[&str] = &[
    "Condition",
    "Label",
    "KeepMetadata",
    "RemoveMetadata",
    "KeepDuplicates",
    "MatchOnMetadata",
    "MatchOnMetadataOptions",
];

/// What MSBuild reads an element's children as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    /// The document: its child is the root.
    Document,
    /// The root: its children are the project's top level.
    Root,
    PropertyGroup,
    ItemGroup,
    ItemDefinitionGroup,
    /// An item or an item definition, whose children are metadata.
    Item,
    UsingTask,
    /// Any other element.
    Other,
}

/// Could this spelling stand for another name after expansion or decoding?
/// For example, `%56` can become `V`.
fn name_may_change_after_expansion(name: &str) -> bool {
    name.contains("$(") || name.contains("@(") || name.contains('%')
}

impl ForeignDefinitions {
    /// Whether a document outside the SDK may define property `name`.
    pub fn defines_property(&self, name: &str) -> bool {
        Self::matches(&self.properties, name, |key, name| key == name)
    }

    /// Can a file define a property whose lowercase name satisfies `matches`?
    /// A computed name always counts as a possible match.
    pub fn defines_property_where(&self, matches: impl Fn(&str) -> bool) -> bool {
        self.properties
            .keys()
            .any(|key| matches(key) || name_may_change_after_expansion(key))
    }

    /// Does a file define a target, register a task or choose targets for
    /// the build to run?
    pub fn defines_build_code(&self) -> bool {
        !self.targets.is_empty() || !self.tasks.is_empty() || !self.target_selections.is_empty()
    }

    /// Whether a document outside the SDK may write property `name` at build
    /// time, from a target.
    pub fn writes_property_at_build_time(&self, name: &str) -> bool {
        Self::matches(&self.build_time_properties, name, |key, name| key == name)
    }

    /// Does a target name this property explicitly, ignoring case?
    /// Use [`Self::writes_property_at_build_time`] to include possible
    /// matches from computed or escaped names.
    pub fn names_property_at_build_time(&self, name: &str) -> bool {
        self.build_time_properties
            .keys()
            .any(|key| key.trim().eq_ignore_ascii_case(name.trim()))
    }

    /// Does a file name this item type explicitly, ignoring case? Use
    /// [`Self::defines_item`] to include computed or escaped names.
    pub fn names_item(&self, name: &str) -> bool {
        self.items
            .keys()
            .any(|key| key.trim().eq_ignore_ascii_case(name.trim()))
    }

    /// Whether a document outside the SDK may define an item of type `name`.
    pub fn defines_item(&self, name: &str) -> bool {
        Self::matches(&self.items, name, |key, name| key == name)
    }

    /// The documents outside the SDK with a `Content` or `None` item that may be an
    /// assembly's file of this name, whatever its extension. A build looks through
    /// those before it reads the `HintPath` of a `<Reference>`.
    pub fn files_with_candidate(&self, name: &str) -> impl Iterator<Item = &Path> {
        [name.to_ascii_lowercase(), "*".to_owned()]
            .into_iter()
            .filter_map(|key| self.assembly_candidates.get(&key))
            .flatten()
            .map(PathBuf::as_path)
    }

    /// Whether a document outside the SDK may change items of type `name` at
    /// build time, from a target.
    pub fn changes_item_at_build_time(&self, name: &str) -> bool {
        Self::files(&self.build_time_items, name).next().is_some()
    }

    /// Whether a document outside the SDK may remove or update an item of type
    /// `name` that's already there, in a target or not.
    pub fn removes_or_updates_item(&self, name: &str) -> bool {
        Self::files(&self.altered_items, name).next().is_some()
    }

    /// Whether a document outside the SDK may give items of type `name`
    /// default metadata.
    pub fn defines_item_defaults(&self, name: &str) -> bool {
        Self::files(&self.item_definitions, name).next().is_some()
    }

    /// Whether a document outside the SDK may define item metadata `name`.
    pub fn defines_metadata(&self, name: &str) -> bool {
        Self::matches(&self.item_metadata, name, |key, name| key == name)
    }

    /// Whether a document outside the SDK may define target `name`.
    pub fn defines_target(&self, name: &str) -> bool {
        Self::matches(&self.targets, name, |key, name| key == name)
    }

    /// Could a task registered here handle a call to `name`? For example,
    /// a call to `Build` can match `Build`, `Tools.Build` or `Outer+Build`.
    pub fn defines_task(&self, name: &str) -> bool {
        Self::matches(&self.tasks, name, |key, name| {
            key == name
                || key
                    .strip_suffix(name)
                    .is_some_and(|namespace| namespace.ends_with(['.', '+']))
        })
    }

    /// The documents under the keys of `table` that [`Self::matches`] holds of.
    fn files<'a>(
        table: &'a BTreeMap<String, BTreeSet<PathBuf>>,
        name: &str,
    ) -> impl Iterator<Item = &'a Path> {
        let name = name.trim().to_ascii_lowercase();
        table
            .iter()
            .filter(move |(key, _)| key.trim() == name || name_may_change_after_expansion(key))
            .flat_map(|(_, files)| files.iter().map(PathBuf::as_path))
    }

    /// Whether some key of `table` is `name`, blanks at either end of both
    /// aside, or may stand for it ([`name_may_change_after_expansion`]).
    fn matches(
        table: &BTreeMap<String, BTreeSet<PathBuf>>,
        name: &str,
        same: impl Fn(&str, &str) -> bool,
    ) -> bool {
        let name = name.trim().to_ascii_lowercase();
        table
            .keys()
            .any(|key| same(key.trim(), &name) || name_may_change_after_expansion(key))
    }

    /// Record every definition in the document rooted at `root`, read from
    /// `file`.
    ///
    /// MSBuild knows each construct by its exact name, prefix and case
    /// included: `<ITEMGROUP>` in a target is a task, and `<projectextensions>`
    /// in an item a metadatum. So the record reads them so, and what a name
    /// defines is the whole of it, blanks included. `tests/all/definitions_diff.rs`
    /// holds the record to MSBuild's own parse.
    pub(crate) fn record_document(&mut self, root: roxmltree::Node<'_, '_>, file: &Path) {
        // Preorder, on an explicit stack carrying what the node sits within and
        // whether that is inside a `<Target>`, so that each element's name is
        // read once and the pass is linear in the document however deep it
        // nests.
        let mut stack = vec![(root, Within::Document, false)];
        while let Some((node, within, in_target)) = stack.pop() {
            let tag = evaluator::loader::qname(node);
            // MSBuild reads nothing in the project's extensions, their own text
            // included.
            if within == Within::Root && tag == "ProjectExtensions" {
                continue;
            }
            self.record_element(node, tag, within, in_target, file);
            let children = match (within, tag) {
                (Within::Document, _) => Within::Root,
                // MSBuild reads the contents of these as text, not for
                // definitions.
                (Within::PropertyGroup | Within::Item, _) | (Within::UsingTask, "Task") => continue,
                (Within::ItemGroup | Within::ItemDefinitionGroup, _) => Within::Item,
                (_, "PropertyGroup") => Within::PropertyGroup,
                (_, "ItemGroup") => Within::ItemGroup,
                (_, "ItemDefinitionGroup") => Within::ItemDefinitionGroup,
                (_, "UsingTask") => Within::UsingTask,
                _ => Within::Other,
            };
            let in_target = in_target || tag == "Target";
            stack.extend(
                document::every_child(node)
                    .filter(roxmltree::Node::is_element)
                    .map(|child| (child, children, in_target))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev(),
            );
        }
    }

    fn record_element(
        &mut self,
        node: roxmltree::Node<'_, '_>,
        tag: &str,
        within: Within,
        in_target: bool,
        file: &Path,
    ) {
        // Every attribute as MSBuild reads it: by its whole name, a namespace
        // declaration like any other, its value with line breaks kept.
        let attributes: Vec<(&str, Cow<'_, str>)> = evaluator::loader::attribute_sources(node)
            .into_iter()
            .map(|(name, source)| (name, document::decode(source)))
            .collect();
        let attribute = |name: &str| {
            attributes
                .iter()
                .find(|(written, _)| *written == name)
                .map(|(_, value)| value.as_ref())
        };
        let conditioned = attributes
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("Condition"));
        if conditioned {
            self.conditioned.insert(file.to_path_buf());
        }
        // An item's attributes beyond its operations and their modifiers are
        // its metadata, as its children are.
        let is_item = matches!(within, Within::ItemGroup | Within::ItemDefinitionGroup);
        let is_metadata = |name: &&str| {
            is_item && !ITEM_OPERATIONS.contains(name) && !ITEM_MODIFIERS.contains(name)
        };
        // MSBuild reads the contents of a property, a metadatum and an inline
        // task's body as XML where they hold any: an expansion may stand in a
        // comment or a processing instruction. It reads a metadatum's attribute
        // so too, as if its value were an element's contents.
        let read_as_xml = matches!(within, Within::PropertyGroup | Within::Item)
            || (within == Within::UsingTask && tag == "Task");
        let holds_markup = (read_as_xml
            && document::every_child(node).any(|c| !c.is_text() && !c.is_comment()))
            || attributes
                .iter()
                .any(|(name, value)| is_metadata(name) && value.contains('<'));
        let expanding = holds_markup
            || attributes
                .iter()
                .any(|(_, value)| may_contain_expansion(value))
            || text_across_comments(node).is_none_or(|text| may_contain_expansion(&text));
        if expanding {
            self.expanding.insert(file.to_path_buf());
        }
        if holds_markup || ((conditioned || expanding) && !matches_nuget_restore_pattern(node)) {
            self.unlike_nuget.insert(file.to_path_buf());
        }
        if within == Within::Document {
            for selection in ["DefaultTargets", "InitialTargets"] {
                if attribute(selection).is_some_and(|v| !v.trim().is_empty()) {
                    self.target_selections
                        .entry(selection.to_ascii_lowercase())
                        .or_default()
                        .insert(file.to_path_buf());
                }
            }
            return;
        }
        if is_item {
            if attributes
                .iter()
                .any(|(name, value)| ITEM_OPERATIONS.contains(name) && value.contains(['*', '?']))
            {
                self.globbing.insert(file.to_path_buf());
            }
            for (name, _) in &attributes {
                if is_metadata(name) {
                    self.item_metadata
                        .entry(name.to_ascii_lowercase())
                        .or_default()
                        .insert(file.to_path_buf());
                }
            }
        }
        let record = |table: &mut BTreeMap<String, BTreeSet<PathBuf>>, name: Option<&str>| {
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                table
                    .entry(name.to_ascii_lowercase())
                    .or_default()
                    .insert(file.to_path_buf());
            }
        };
        let property = match (within, tag) {
            (Within::PropertyGroup, _) => Some(tag),
            (Within::ItemGroup, _) => {
                record(&mut self.items, Some(tag));
                if in_target {
                    record(&mut self.build_time_items, Some(tag));
                }
                if is_candidate(tag) {
                    for include in attribute("Include").into_iter().flat_map(|i| i.split(';')) {
                        record(&mut self.assembly_candidates, assembly_name(include));
                    }
                }
                if attribute("Remove").is_some() || attribute("Update").is_some() {
                    record(&mut self.altered_items, Some(tag));
                }
                None
            }
            (Within::ItemDefinitionGroup, _) => {
                record(&mut self.item_definitions, Some(tag));
                None
            }
            (Within::Item, _) => {
                record(&mut self.item_metadata, Some(tag));
                None
            }
            // An output may name both, one of them blank.
            (_, "Output") => {
                let item = attribute("ItemName");
                if item.is_some_and(|item| is_candidate(item) || may_contain_expansion(item)) {
                    record(&mut self.assembly_candidates, Some("*"));
                }
                record(&mut self.items, item);
                record(&mut self.build_time_items, attribute("ItemName"));
                attribute("PropertyName")
            }
            (_, "Target") => {
                record(&mut self.targets, attribute("Name"));
                None
            }
            (_, "UsingTask") => {
                record(&mut self.tasks, attribute("TaskName"));
                None
            }
            _ => None,
        };
        record(&mut self.properties, property);
        if in_target {
            record(&mut self.build_time_properties, property);
        }
    }
}

/// Whether a build looks through the items of type `item` for an assembly.
fn is_candidate(item: &str) -> bool {
    let item = item.trim();
    item.eq_ignore_ascii_case("Content") || item.eq_ignore_ascii_case("None")
}

/// The name, without its extension, of the assembly that an item may be if its
/// `Include` holds `include`. It's `*` for any name, and `None` if it can't be one.
fn assembly_name(include: &str) -> Option<&str> {
    let file = include.trim();
    let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
    // This ends with a separator.
    let file = file
        .strip_prefix("$(MSBuildThisFileDirectory)")
        .unwrap_or(file);
    let is_open = |text: &str| text.contains(['*', '?', '$', '@', '%', '(', ')']);
    let (stem, extension) = match file.rsplit_once('.') {
        Some(parts) => parts,
        // A name without an extension is no assembly, unless more comes of it.
        None => return is_open(file).then_some("*"),
    };
    let is_assembly = ["dll", "exe", "winmd"]
        .iter()
        .any(|e| extension.eq_ignore_ascii_case(e));
    match (is_open(extension), is_assembly) {
        (false, false) => None,
        (false, true) if !is_open(stem) => Some(stem),
        _ => Some("*"),
    }
}

/// Why [`ParsedProject::project_references()`] couldn't give an exact list.
/// [`ParsedProject::diagnostics`] gives details about the evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectReferencesUnknown<'a> {
    /// Even the references the evaluator found may be wrong. For example,
    /// an unresolved `Remove` could have removed one of them.
    Uncertain,
    /// The build includes the references in `retained` in this order,
    /// but it may include others. For example, the evaluator might have
    /// skipped a conditional `Include`.
    Incomplete {
        /// The references you can rely on.
        retained: &'a [ResolvedItem],
    },
}

/// Why [`ParsedProject::assembly_references()`] couldn't give the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssemblyReferencesUnknown {
    /// The build may have other `<Reference>` items than the evaluator found.
    List,
    /// Something outside the SDK has a say in the references beyond the
    /// evaluated items. This names it: a property that the build reads as it
    /// looks for them, such as `AssemblySearchPaths`, or an item type that the
    /// SDK makes them from, such as `ReferencePath`.
    ChangedBy(&'static str),
}

/// What the evaluator found, including results it couldn't verify. Use this
/// for a tentative display. To make a decision, check the verdicts from
/// [`ParsedProject::define_constants()`] and [`ParsedProject::project_references()`].
#[derive(Debug, Clone, Copy)]
pub struct BestGuess<'a> {
    /// The preprocessor symbols the evaluator found.
    pub define_constants: &'a [String],
    /// The project references the evaluator found.
    pub project_references: &'a [ResolvedItem],
}

impl ParsedProject {
    /// Read the F# symbols in the evaluated `DefineConstants` property,
    /// including values from the environment and global properties.
    ///
    /// `Certain` covers this property at the end of evaluation. For example,
    /// the SDK can add `NET6_0` later when running targets. The evaluator
    /// also leaves `TRACE` undecided. If a symbol is missing here, call
    /// [`Self::build_added_symbols`] to check whether the build could still
    /// define it.
    ///
    /// `Unknown` lists the reasons the evaluator couldn't establish the value.
    /// For example, a skipped import could assign `DefineConstants`.
    pub fn define_constants(&self) -> Verdict<&[String], &[DefineConstantsUncertaintyCause]> {
        if self.define_constants_uncertain {
            Verdict::Unknown(&self.define_constants_uncertainties)
        } else {
            Verdict::Certain(&self.define_constants)
        }
    }

    /// Work out which symbols the build may define beyond a `Certain` list from
    /// [`Self::define_constants`]. For example, the SDK can add `NET8_0`, so a
    /// list without `NET8_0` doesn't mean that the symbol is undefined.
    pub fn build_added_symbols(&self) -> BuildAddedSymbols {
        BuildAddedSymbols::of(self)
    }

    /// Read the `ProjectReference` items in evaluation order, before any
    /// targets run. `Certain` gives the complete evaluated list.
    ///
    /// For example, suppose a project references `Core.fsproj` and might
    /// also reference `Extras.fsproj`. If only the second inclusion is in
    /// doubt, [`ProjectReferencesUnknown::Incomplete`] lets you keep the
    /// reference to `Core.fsproj`. If a later `Remove` could also drop
    /// `Core.fsproj`, [`ProjectReferencesUnknown::Uncertain`] means you can't
    /// rely on either reference.
    ///
    /// Check each item's metadata separately before deciding whether the
    /// compiler receives its output.
    pub fn project_references(&self) -> Verdict<&[ResolvedItem], ProjectReferencesUnknown<'_>> {
        if self.project_references_uncertain {
            Verdict::Unknown(ProjectReferencesUnknown::Uncertain)
        } else if self.project_references_incomplete {
            Verdict::Unknown(ProjectReferencesUnknown::Incomplete {
                retained: &self.project_references,
            })
        } else {
            Verdict::Certain(&self.project_references)
        }
    }

    /// The names of the `<Reference>` items in evaluation order, before any
    /// targets run: an assembly's name each, or the path of a DLL, with every
    /// backslash a slash on Unix. `Certain` gives every one, those of a package's
    /// build files too, such as the .NET Standard assemblies. It also says that
    /// nothing outside the SDK has a say in what a build makes of them
    /// ([`Self::changes_to_references`]).
    ///
    /// A name doesn't say which file the build finds for it, if any.
    /// [`ForeignDefinitions::items`] has the files that hold such an item.
    pub fn assembly_references(&self) -> Verdict<&[String], AssemblyReferencesUnknown> {
        match self.changes_to_references().next() {
            Some((name, _)) => Verdict::Unknown(AssemblyReferencesUnknown::ChangedBy(name)),
            None => self.assembly_references_despite_changes(),
        }
    }

    /// [`Self::assembly_references`], where the caller has looked at each of
    /// [`Self::changes_to_references`] and found that it does nothing.
    pub fn assembly_references_despite_changes(
        &self,
    ) -> Verdict<&[String], AssemblyReferencesUnknown> {
        match &self.assembly_references {
            Verdict::Certain(names) => Verdict::Certain(names),
            Verdict::Unknown(why) => Verdict::Unknown(*why),
        }
    }

    /// What may change the references that a build makes of the project's items,
    /// and the document outside the SDK that holds it: a property such as
    /// `AssemblySearchPaths`, an item such as `ReferencePath`, or a target in the
    /// place of one of the SDK's.
    pub fn changes_to_references(&self) -> impl Iterator<Item = (&'static str, &Path)> {
        [&self.foreign_definitions, &self.workload_definitions]
            .into_iter()
            .flat_map(evaluator::assembly_references::changes_to_references)
    }

    /// Get the tentative lists even when a verdict is `Unknown`. Use this
    /// only when you can tell the caller the answer may be wrong.
    pub fn best_guess(&self) -> BestGuess<'_> {
        BestGuess {
            define_constants: &self.define_constants,
            project_references: &self.project_references,
        }
    }

    /// Look up a property at the end of evaluation, ignoring case. A value
    /// can be known, definitely unset, possibly set or unreliable. See
    /// [`PropertyRead`] for how to distinguish these outcomes.
    pub fn property(&self, name: &str) -> PropertyRead {
        self.property_reads.read(name)
    }

    /// Does this evaluation dispatch separate builds for each target
    /// framework? Such an outer build compiles no sources itself.
    /// Returns `None` when the evaluator can't establish the value of
    /// `IsCrossTargetingBuild`.
    pub fn is_outer_build(&self) -> Option<bool> {
        match self.property("IsCrossTargetingBuild") {
            PropertyRead::Value(value) => Some(value.eq_ignore_ascii_case("true")),
            PropertyRead::Unset => Some(false),
            _ => None,
        }
    }
}

/// Split the evaluated `DefineConstants` value into preprocessor symbols.
pub(crate) fn define_constants_from_escaped(
    value: &crate::properties::escaping::Escaped,
) -> Vec<String> {
    // Split before decoding so A%3bB stays one symbol containing a semicolon.
    value
        .split_list()
        // An escaped space at the start is part of the symbol. One at the end isn't,
        // because `fsc` reads each argument from its own line of a response file, and
        // trims the line.
        .map(|fragment| fragment.unescape().trim_end().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Why evaluation couldn't start. Once the evaluator has read the project,
/// it reports problems in [`ParsedProject::diagnostics`].
#[derive(Debug)]
pub enum ParseError {
    /// The project file is not well-formed XML.
    Xml(roxmltree::Error),
    /// A global property uses a reserved name such as `MSBuildProjectName`.
    /// The error preserves the caller's spelling.
    ReservedPropertyInExtras(String),
    /// A global property has an invalid name. Start with an ASCII letter
    /// or `_`. The remaining characters can also include digits and `-`.
    InvalidPropertyNameInExtras(String),
    /// Two global property names differ only in case, for example
    /// `Configuration` and `configuration`. The names are returned in
    /// lexicographic order.
    DuplicateExtraProperty { first: String, second: String },
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Xml(e) => write!(f, "malformed XML: {e}"),
            ParseError::ReservedPropertyInExtras(name) => {
                write!(
                    f,
                    "extra_properties contains the reserved MSBuild property name {name:?}"
                )
            }
            ParseError::InvalidPropertyNameInExtras(name) => {
                write!(
                    f,
                    "extra_properties contains {name:?}, which is not a valid MSBuild property name"
                )
            }
            ParseError::DuplicateExtraProperty { first, second } => {
                write!(
                    f,
                    "extra_properties contains case-insensitive duplicate keys {first:?} and {second:?} (MSBuild property names compare OrdinalIgnoreCase)"
                )
            }
        }
    }
}

impl Error for ParseError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            ParseError::Xml(e) => Some(e),
            ParseError::ReservedPropertyInExtras(_) => None,
            ParseError::InvalidPropertyNameInExtras(_) => None,
            ParseError::DuplicateExtraProperty { .. } => None,
        }
    }
}

impl From<roxmltree::Error> for ParseError {
    fn from(e: roxmltree::Error) -> Self {
        ParseError::Xml(e)
    }
}

/// Evaluate a project entirely in memory. Use [`parse_fsproj_with_imports`]
/// if the project needs imports, an SDK or wildcard expansion.
///
/// Supply the project's full path and XML in [`ProjectFile`]. The evaluator
/// uses the directory to resolve relative source paths and the file name to
/// set properties such as `MSBuildProjectName`.
///
/// # Choosing the inputs
///
/// * `extra_properties` supplies global properties, like `-p:Configuration=Debug`
///   on the command line. They take precedence over environment values.
///   The project can override a global only if it lists the name in
///   `TreatAsLocalProperty`. Supply the values with MSBuild escapes.
/// * `environment` supplies the environment the build would see. An empty
///   map means there are no environment variables. The project can overwrite
///   these initial values. Reserved and toolset-defined names are excluded,
///   as are names that collide when compared without regard to case.
///
/// The effect of `MSBuildExtensionsPath` in the environment depends on the
/// SDK version. This function doesn't resolve an SDK, so it leaves that
/// property undefined. To model it, use [`parse_fsproj_with_imports`] with
/// a resolver for the SDK that runs the build.
///
/// # Errors
///
/// Returns [`ParseError`] for malformed XML or invalid global property names.
/// Check [`ParsedProject::diagnostics`] for problems during evaluation.
pub fn parse_fsproj(
    project: &ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
) -> Result<ParsedProject, ParseError> {
    validate_inputs(extra_properties)?;
    let doc = crate::document::parse(project.text())?;
    Ok(evaluator::walk(
        &doc,
        project.path(),
        extra_properties,
        environment,
    ))
}

/// Evaluate a project and the files it imports. The project and property
/// inputs follow the same rules as [`parse_fsproj`].
///
/// For example, `App.fsproj` can import `build/Shared.props` and use a
/// property defined there to choose its source files. The evaluator resolves
/// an import relative to the file containing it. Source paths are relative
/// to `App.fsproj` even when `Shared.props` supplies them.
///
/// ```
/// use borzoi_msbuild::{ProjectFile, glob_resolver, parse_fsproj_with_imports};
/// use std::{collections::HashMap, path::Path};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let file = ProjectFile::buffer(Path::new("/src/App.fsproj"), r#"
///     <Project>
///       <ItemGroup>
///         <Compile Include="Debug.fs" Condition="'$(Configuration)' == 'Debug'" />
///         <Compile Include="Main.fs" />
///       </ItemGroup>
///     </Project>
/// "#)?;
/// let globals = HashMap::from([("Configuration".into(), "Debug".into())]);
/// let project = parse_fsproj_with_imports(
///     &file, &globals, &HashMap::new(), None, Some(&glob_resolver::resolve),
/// )?;
/// assert!(!project.items_uncertain);
/// assert_eq!(project.items.len(), 2);
/// assert_eq!(project.items[0].include, Path::new("/src/Debug.fs"));
/// # Ok(())
/// # }
/// ```
///
/// # Choosing resolvers
///
/// Pass an [`SdkResolver`] for projects that name an SDK. With
/// `<Project Sdk="Microsoft.NET.Sdk">` the evaluator imports `Sdk.props`
/// before the body and `Sdk.targets` afterwards. It uses the same resolver
/// for SDKs named in imported files. Files such as `Directory.Build.props`
/// take effect where the SDK imports them. Merely placing one next to a
/// project doesn't cause this function to load it.
///
/// Pass [`glob_resolver::resolve`] or your own [`GlobResolver`] to handle
/// wildcards and exclusions. You can pass `None` for either resolver. If the
/// project needs a missing resolver, the evaluator records a diagnostic and
/// continues with the parts it can evaluate.
///
/// # Errors
///
/// Invalid inputs give the same [`ParseError`] as [`parse_fsproj`]. A failure
/// to read an imported file appears in [`ParsedProject::diagnostics`]. Check
/// [`ParsedProject::hidden_content`] before relying on a complete result.
/// The evaluator skips duplicate imports, including cycles.
pub fn parse_fsproj_with_imports(
    project: &ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
) -> Result<ParsedProject, ParseError> {
    parse_fsproj_probed(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
        None,
        #[cfg(any(test, feature = "test-support"))]
        None,
    )
    .map(|walked| walked.project)
}

/// Evaluate a project as in [`parse_fsproj_with_imports`], reusing parsed
/// imports from an earlier call. Pass the same [`observed::ImportDocuments`]
/// each time. The evaluator reads each imported file again and reuses a
/// document only if its bytes match. The result, read set and counts are
/// the same as for a fresh evaluation.
pub fn parse_fsproj_with_imports_reusing(
    project: &ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
    documents: &mut observed::ImportDocuments,
) -> Result<ParsedProject, ParseError> {
    let observer = observed::Observer::with_documents(std::mem::take(documents));
    let (walked, kept) = parse_fsproj_observed(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
        None,
        observer,
        #[cfg(any(test, feature = "test-support"))]
        None,
    );
    *documents = kept;
    walked.map(|walked| walked.project)
}

/// Run [`parse_fsproj_with_imports`] without reusing file system answers or
/// parsed imports. Tests use this as a reference for repeat evaluations.
#[cfg(any(test, feature = "test-support"))]
pub fn parse_fsproj_with_imports_asking_every_time(
    project: &ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
) -> Result<ParsedProject, ParseError> {
    parse_fsproj_observed(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
        None,
        observed::Observer::asking_every_time(),
        None,
    )
    .0
    .map(|walked| walked.project)
}

/// [`parse_fsproj_with_imports`] of the build a process started in
/// `startup_directory` runs, when one is given, also answering `probe` from
/// the end of the walk when one is given (see `evaluator::reads`). Only the
/// differential tests pass a probe, so a build without them has neither that
/// module nor the `probe` parameter.
///
/// `startup_directory` is the working directory of a build process the caller
/// itself launches, which MSBuild exposes as `MSBuildStartupDirectory`. It is
/// a host fact, not a global property, and only an evaluation that models such
/// a process may supply it: the restore cone's (A₁ in
/// `docs/nuget-dgspec-boundary-plan.md`). The public entry points, which
/// model a build nobody launched, have no such parameter and pass `None`, so
/// what they return never carries a guessed startup directory.
#[allow(clippy::too_many_arguments)]
pub(crate) fn parse_fsproj_probed(
    project: &ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
    startup_directory: Option<&Path>,
    #[cfg(any(test, feature = "test-support"))] probe: Option<&evaluator::reads::ReadProbe>,
) -> Result<evaluator::Walked, ParseError> {
    parse_fsproj_observed(
        project,
        extra_properties,
        environment,
        sdk_resolver,
        glob_resolver,
        startup_directory,
        observed::Observer::new(),
        #[cfg(any(test, feature = "test-support"))]
        probe,
    )
    .0
}

/// [`parse_fsproj_probed`] through `observer`, handing back the documents it
/// holds when the evaluation ends ([`observed::Observer::finish_with_documents`]).
#[allow(clippy::too_many_arguments)]
fn parse_fsproj_observed(
    project: &ProjectFile,
    extra_properties: &HashMap<String, String>,
    environment: &HashMap<String, String>,
    sdk_resolver: Option<&SdkResolver<'_>>,
    glob_resolver: Option<&GlobResolver<'_>>,
    startup_directory: Option<&Path>,
    observer: observed::Observer,
    #[cfg(any(test, feature = "test-support"))] probe: Option<&evaluator::reads::ReadProbe>,
) -> (
    Result<evaluator::Walked, ParseError>,
    observed::ImportDocuments,
) {
    if let Err(error) = validate_inputs(extra_properties) {
        return (Err(error), observer.finish_with_documents().2);
    }
    let project_path = project.path();
    // Detection only: the walk follows the SDK's own imports of the
    // props/targets files, and holds the files found here as the ones the
    // SDK's discovery names by default. The per-kind `ImplicitImportPresent`
    // diagnostic `detect_implicit_imports` would add is suppressed.
    // `DirectoryPackagesProps` is not imported here either: NuGet's own
    // `NuGet.props` (reached through `Sdk.props` →
    // `Microsoft.Common.props` when an SDK resolves to the canonical
    // dotnet layout) owns that import point, and the walker evaluates
    // those real files. The detected path is passed down so the walk
    // keeps the conservative "central versions not folded in" cause
    // whenever it never reached the file (no resolver, non-SDK project,
    // or a break anywhere along the chain).
    let mut implicit_props = None;
    let mut implicit_targets = None;
    let mut cpm_props_path = None;
    for diag in imports::detect_implicit_imports(project_path, &observer) {
        if let DiagnosticKind::ImplicitImportPresent { path, kind } = diag.kind {
            match kind {
                ImplicitImportKind::DirectoryBuildProps => implicit_props = Some(path),
                ImplicitImportKind::DirectoryBuildTargets => implicit_targets = Some(path),
                ImplicitImportKind::DirectoryPackagesProps => cpm_props_path = Some(path),
            }
        }
    }
    let doc = match crate::document::parse(project.text()) {
        Ok(doc) => doc,
        Err(error) => return (Err(error.into()), observer.finish_with_documents().2),
    };
    let mut walked = evaluator::walk_with_imports(
        &doc,
        project_path,
        extra_properties,
        environment,
        implicit_props.as_deref(),
        implicit_targets.as_deref(),
        cpm_props_path.as_deref(),
        sdk_resolver,
        glob_resolver,
        startup_directory,
        &observer,
        #[cfg(any(test, feature = "test-support"))]
        probe,
    );
    // The MSBuild that builds the project is the resolved SDK's: its
    // version directory.
    // An SDK of another layout (a NuGet SDK, a custom resolver's) names no
    // MSBuild directory, and the search reads nothing.
    let msbuild_dir = walked
        .project
        .resolved_sdk_root
        .as_deref()
        .and_then(evaluator::dotnet_sdk_version_dir)
        .map(Path::to_path_buf);
    walked.project.auto_response_file =
        imports::find_auto_response_file(project_path, msbuild_dir.as_deref(), &observer);
    let (read_set, read_counts, documents) = observer.finish_with_documents();
    walked.project.read_set = read_set;
    walked.project.read_counts = read_counts;
    (Ok(walked), documents)
}

/// Input-validation shared between the pure and with-imports entry
/// points: both reject the same set of malformed `extra_properties` up front,
/// before any XML parsing. The project's path was validated when its
/// [`ProjectFile`] was made.
fn validate_inputs(extra_properties: &HashMap<String, String>) -> Result<(), ParseError> {
    // Property lookup is OrdinalIgnoreCase, but `HashMap<String,_>` is
    // case-sensitive — so the caller can hand us `Configuration` and
    // `configuration` as two distinct entries, then `State::new`
    // inserts whichever HashMap iteration happens to visit last,
    // making `$(Configuration)` non-deterministic across runs. Reject
    // collisions up front. We sort the pair so the error message is
    // stable regardless of iteration order.
    let mut seen: HashMap<String, &String> = HashMap::with_capacity(extra_properties.len());
    for key in extra_properties.keys() {
        let lower = key.to_ascii_lowercase();
        if let Some(prior) = seen.get(&lower) {
            let (first, second) = if prior.as_str() <= key.as_str() {
                ((*prior).clone(), key.clone())
            } else {
                (key.clone(), (*prior).clone())
            };
            return Err(ParseError::DuplicateExtraProperty { first, second });
        }
        seen.insert(lower, key);
    }
    // MSBuild refuses a global property whose name is not a valid property
    // name, or is reserved (`MSB4177` from the command line), and evaluates
    // nothing. Honouring such a key would commit a value the real build never
    // has: the caller's in place of the path-derived `MSBuildProjectName`, or
    // of the seeded `MSBuildAssemblyVersion`. `tests/all/reserved_global_diff.rs`
    // holds this verdict to MSBuild's, name for name. Sorted, so that which
    // key the error names does not depend on the map's iteration order.
    let mut keys: Vec<&String> = extra_properties.keys().collect();
    keys.sort();
    for key in keys {
        if !evaluator::is_valid_name(key) {
            return Err(ParseError::InvalidPropertyNameInExtras(key.clone()));
        }
        if evaluator::is_msbuild_reserved_name(key) {
            return Err(ParseError::ReservedPropertyInExtras(key.clone()));
        }
    }
    Ok(())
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
mod tests;

#[cfg(test)]
mod nuget_guard_tests;

#[cfg(test)]
mod with_imports_tests;
