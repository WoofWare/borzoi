//! Tests for [`super::parse_fsproj_with_imports`] — the
//! filesystem-touching variant that follows explicit `<Import>`, the SDK's
//! `Directory.Build.props` / `.targets` import points among them.
//!
//! Each test builds a fresh [`tempfile::TempDir`], writes a small
//! cluster of fsproj/props files into it, and asserts on the merged
//! [`ParsedProject`]. The harness canonicalises every path it
//! constructs because on macOS `tempdir()` returns `/var/folders/...`
//! while [`std::fs::canonicalize`] (which the walker uses for
//! walked-file identity) returns `/private/var/folders/...` —
//! comparing the two directly would spuriously fail.

use crate::observed::host_fs;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::*;
use crate::observed::reuse::same_as_reference;
use crate::observed::{ImportDocuments, Observer};

mod cycles_and_failures;
mod defines_uncertain;
mod directory_build;
mod directory_build_import_point;
mod directory_build_position;
#[cfg(unix)]
mod exists_probes;
mod explicit_imports;
mod foreign_definitions;
mod fsharp_core_netsdk_props;
mod globs;
mod hidden_content_readers;
mod import_dag;
mod items_uncertain;
mod locators;
mod nested_sdk;
mod nuget_props_chain;
mod package_uncertain;
mod pass_ordering;
mod project_reference_remove;
mod read_set;
mod references_uncertain;
mod rejection;
mod resolved_sdk_root;
mod sdk_custom_entry;
mod sdk_resolution;
mod spans;
mod startup_directory;
mod target_framework_reads;
mod this_file_directory;
mod toolset_seed;
mod treat_as_local;

/// Canonicalise `path` (must exist). Paths returned by the walker are
/// canonicalised; tests should canonicalise the expected paths too so
/// the macOS `/var` ↔ `/private/var` symlink doesn't desync them.
fn canon(path: &Path) -> PathBuf {
    host_fs::canonicalize(path).unwrap_or_else(|e| panic!("canonicalize {}: {e}", path.display()))
}

/// Write `contents` at `dir/name`, creating intermediate directories.
fn write_at(dir: &Path, name: &str, contents: &str) -> PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .unwrap_or_else(|e| panic!("create_dir_all {}: {e}", parent.display()));
    }
    std::fs::write(&path, contents).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    path
}

/// Walk `source` as the body of `project_path`, canonicalising the
/// project path first so item include paths come out canonical too.
/// (The walker joins `Include` attributes onto the project's
/// directory verbatim — so tests that compare against canonical paths
/// need a canonical project path to match.)
fn parse(project_path: &Path, source: &str) -> ParsedProject {
    let canon_project = canon(project_path);
    sound(&canon_project, |through| {
        through
            .evaluate(
                source,
                &canon_project,
                &HashMap::new(),
                &HashMap::new(),
                None,
                None,
            )
            .expect("well-formed XML parses")
    })
}

/// Which entry point a helper's evaluation goes through: the reference, which
/// asks every query every time and parses every file it reads
/// ([`parse_fsproj_with_imports_asking_every_time`]), or the one the LSP calls,
/// reusing the documents a test's earlier evaluations parsed
/// ([`parse_fsproj_with_imports_reusing`]).
#[derive(Clone, Copy)]
enum Through<'d> {
    Reference,
    Reusing(&'d RefCell<ImportDocuments>),
}

impl Through<'_> {
    fn evaluate(
        self,
        source: &str,
        project_path: &Path,
        extra_properties: &HashMap<String, String>,
        environment: &HashMap<String, String>,
        sdk_resolver: Option<&SdkResolver<'_>>,
        glob_resolver: Option<&GlobResolver<'_>>,
    ) -> Result<ParsedProject, ParseError> {
        match self {
            Through::Reference => parse_fsproj_with_imports_asking_every_time(
                &crate::ProjectFile::buffer(project_path, source)
                    .expect("a project path spelt as its full path"),
                extra_properties,
                environment,
                sdk_resolver,
                glob_resolver,
            ),
            Through::Reusing(documents) => parse_fsproj_with_imports_reusing(
                &crate::ProjectFile::buffer(project_path, source)
                    .expect("a project path spelt as its full path"),
                extra_properties,
                environment,
                sdk_resolver,
                glob_resolver,
                &mut documents.borrow_mut(),
            ),
        }
    }
}

/// `evaluate`'s result through the reused entry point, after holding it to
/// two oracles over the test's own temporary tree (the directory directly
/// below the system's temporary directory that holds the project; a project
/// outside it is evaluated without them):
///
/// - the read-set soundness sweep ([`crate::observed::soundness`]), with
///   every file of the tree, in turn, a link to a FIFO
///   ([`crate::observed::soundness::fifo_perturbations`]), which no query
///   may open;
/// - at the start and after every perturbation the sweep makes, and after
///   every undo before the next, the reused entry point, with every document
///   the test's evaluations have parsed so far, equals the reference in all
///   but its counts, and asks each query it records exactly once
///   ([`crate::observed::reuse`]).
fn sound(canon_project: &Path, evaluate: impl Fn(Through<'_>) -> ParsedProject) -> ParsedProject {
    let documents = RefCell::new(ImportDocuments::default());
    let checked = || {
        same_as_reference(
            evaluate(Through::Reference),
            evaluate(Through::Reusing(&documents)),
        )
    };
    let temp = canon(&std::env::temp_dir());
    if let Some(first) = canon_project
        .strip_prefix(&temp)
        .ok()
        .and_then(|rest| rest.components().next())
    {
        let root = temp.join(first);
        let fifo = Fifo::new();
        let extra = fifo.as_ref().map_or_else(Vec::new, |fifo| {
            crate::observed::soundness::fifo_perturbations(&root, &fifo.path)
        });
        crate::observed::soundness::sweep(&root, &checked, &extra);
    }
    checked()
}

/// A FIFO in a temporary directory of its own, which `mkfifo` makes since
/// `std` cannot; `None` off Unix.
pub(crate) struct Fifo {
    pub(crate) path: PathBuf,
    _dir: tempfile::TempDir,
}

impl Fifo {
    pub(crate) fn new() -> Option<Fifo> {
        if !cfg!(unix) {
            return None;
        }
        let dir = tempfile::TempDir::new().unwrap();
        let path = canon(dir.path()).join("fifo");
        make_fifo(&path);
        Some(Fifo { path, _dir: dir })
    }
}

/// `f`'s result, computed on a thread of its own, or a panic naming `what`
/// when none comes within two minutes: for a test of a read that would block
/// for good (a FIFO's open), which then fails rather than hangs.
pub(crate) fn within_deadline<T: Send + 'static>(
    what: &str,
    f: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(f());
    });
    match receiver.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(out) => out,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("{what} did not return within two minutes: some read blocked")
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!("{what} panicked"),
    }
}

/// Make a FIFO at `path`.
pub(crate) fn make_fifo(path: &Path) {
    let mut cmd = std::process::Command::new("mkfifo");
    cmd.arg(path);
    borzoi_oracle_harness::BoundedCommand::new(cmd)
        .timeout(std::time::Duration::from_secs(30))
        .run_ok(format_args!("mkfifo {}", path.display()));
}

/// [`parse`], reading the body back from `project_path` on disk. Most
/// tests write the project with [`write_at`] (which returns the path)
/// and immediately walk it; this bundles the re-read so call sites
/// don't repeat `&host_fs::read_to_string(&project_path).unwrap()`.
fn parse_file(project_path: &Path) -> ParsedProject {
    parse(
        project_path,
        &host_fs::read_to_string(project_path).unwrap(),
    )
}

fn paths_of(items: &[ResolvedItem]) -> Vec<PathBuf> {
    items.iter().map(|i| i.include.clone()).collect()
}

/// Variant of [`parse`] that lets the caller supply
/// `extra_properties`. Used for opt-out gating tests where the
/// caller injects `ImportDirectoryBuildProps=false`.
fn parse_with_extras(
    project_path: &Path,
    source: &str,
    extras: HashMap<String, String>,
) -> ParsedProject {
    let canon_project = canon(project_path);
    sound(&canon_project, |through| {
        through
            .evaluate(source, &canon_project, &extras, &HashMap::new(), None, None)
            .expect("well-formed XML parses")
    })
}

/// [`parse_with_extras`], reading the body back from `project_path` on
/// disk (see [`parse_file`]).
fn parse_file_with_extras(project_path: &Path, extras: HashMap<String, String>) -> ParsedProject {
    parse_with_extras(
        project_path,
        &host_fs::read_to_string(project_path).unwrap(),
        extras,
    )
}

/// `Microsoft.Common.props`'s `Directory.Build.props` import block, verbatim
/// from SDK 10.0.401.
const COMMON_PROPS_BLOCK: &str = r#"  <PropertyGroup>
    <ImportDirectoryBuildProps Condition="'$(ImportDirectoryBuildProps)' == ''">true</ImportDirectoryBuildProps>
  </PropertyGroup>
  <PropertyGroup Condition="'$(ImportDirectoryBuildProps)' == 'true' and '$(DirectoryBuildPropsPath)' == ''">
    <_DirectoryBuildPropsFile Condition="'$(_DirectoryBuildPropsFile)' == ''">Directory.Build.props</_DirectoryBuildPropsFile>
    <_DirectoryBuildPropsBasePath Condition="'$(_DirectoryBuildPropsBasePath)' == ''">$([MSBuild]::GetDirectoryNameOfFileAbove($(MSBuildProjectDirectory), '$(_DirectoryBuildPropsFile)'))</_DirectoryBuildPropsBasePath>
    <DirectoryBuildPropsPath Condition="'$(_DirectoryBuildPropsBasePath)' != '' and '$(_DirectoryBuildPropsFile)' != ''">$([System.IO.Path]::Combine('$(_DirectoryBuildPropsBasePath)', '$(_DirectoryBuildPropsFile)'))</DirectoryBuildPropsPath>
  </PropertyGroup>
  <Import Project="$(CustomBeforeDirectoryBuildProps)" Condition="'$(CustomBeforeDirectoryBuildProps)' != ''" />
  <Import Project="$(DirectoryBuildPropsPath)" Condition="'$(ImportDirectoryBuildProps)' == 'true' and exists('$(DirectoryBuildPropsPath)')"/>
  <Import Project="$(CustomAfterDirectoryBuildProps)" Condition="'$(CustomAfterDirectoryBuildProps)' != ''" />
"#;

/// `Microsoft.Common.targets`'s `Directory.Build.targets` import block,
/// verbatim from SDK 10.0.401.
const COMMON_TARGETS_BLOCK: &str = r#"  <PropertyGroup>
    <ImportDirectoryBuildTargets Condition="'$(ImportDirectoryBuildTargets)' == ''">true</ImportDirectoryBuildTargets>
  </PropertyGroup>
  <PropertyGroup Condition="'$(ImportDirectoryBuildTargets)' == 'true' and '$(DirectoryBuildTargetsPath)' == ''">
    <_DirectoryBuildTargetsFile Condition="'$(_DirectoryBuildTargetsFile)' == ''">Directory.Build.targets</_DirectoryBuildTargetsFile>
    <_DirectoryBuildTargetsBasePath Condition="'$(_DirectoryBuildTargetsBasePath)' == ''">$([MSBuild]::GetDirectoryNameOfFileAbove($(MSBuildProjectDirectory), '$(_DirectoryBuildTargetsFile)'))</_DirectoryBuildTargetsBasePath>
    <DirectoryBuildTargetsPath Condition="'$(_DirectoryBuildTargetsBasePath)' != '' and '$(_DirectoryBuildTargetsFile)' != ''">$([System.IO.Path]::Combine('$(_DirectoryBuildTargetsBasePath)', '$(_DirectoryBuildTargetsFile)'))</DirectoryBuildTargetsPath>
  </PropertyGroup>
  <Import Project="$(CustomBeforeDirectoryBuildTargets)" Condition="'$(CustomBeforeDirectoryBuildTargets)' != ''" />
  <Import Project="$(DirectoryBuildTargetsPath)" Condition="'$(ImportDirectoryBuildTargets)' == 'true' and exists('$(DirectoryBuildTargetsPath)')"/>
  <Import Project="$(CustomAfterDirectoryBuildTargets)" Condition="'$(CustomAfterDirectoryBuildTargets)' != ''" />
"#;

/// The SDK `Std`: an `Sdk.props` and `Sdk.targets` holding exactly the
/// `Microsoft.Common.*` blocks that import `Directory.Build.props` and
/// `.targets`, as a real SDK reaches them. A test whose subject is what
/// those imports bring in names it with `<Project Sdk="Std">`, since a
/// project with no SDK imports neither file. Laid out as the .NET SDK is, in a
/// directory of its own under `dir` (`dotnet`); returns its resolution. It has no
/// target that adds to the define list, which is therefore never certain under it:
/// a test of that list takes [`parse_file_std_with_define_targets`].
fn write_standard_sdk(dir: &Path) -> SdkPaths {
    let root = dir.join("dotnet/sdk/10.0.100/Sdks/Std/Sdk");
    SdkPaths {
        props: write_at(
            &root,
            "Sdk.props",
            &format!("<Project>\n{COMMON_PROPS_BLOCK}</Project>\n"),
        ),
        targets: write_at(
            &root,
            "Sdk.targets",
            &format!("<Project>\n{COMMON_TARGETS_BLOCK}</Project>\n"),
        ),
        root,
    }
}

/// `project`, a document, with [`crate::test_support::define_targets`]' after what it
/// holds.
fn with_define_targets(project: &str) -> String {
    let inside = |text: &str| {
        let text = text.trim();
        if text.ends_with("/>") && text.matches('<').count() == 1 {
            return String::new();
        }
        let text = text.strip_prefix("<Project>").expect("a bare <Project>");
        let text = text.strip_suffix("</Project>").expect("one closed");
        text.to_string()
    };
    let targets = inside(&crate::test_support::define_targets());
    format!("<Project>{}{targets}</Project>", inside(project))
}

/// An `Sdk.props` holding only `Microsoft.Common.props`'s
/// `Directory.Build.props` import block.
fn common_props_sdk() -> String {
    format!("<Project>\n{COMMON_PROPS_BLOCK}</Project>\n")
}

/// [`parse_file_with_extras`] with the SDK `Std` ([`write_standard_sdk`])
/// laid out beside the project and resolvable.
fn parse_file_std_with_extras(
    project_path: &Path,
    extras: HashMap<String, String>,
) -> ParsedProject {
    let sdk = write_standard_sdk(project_path.parent().expect("a project has a directory"));
    let resolver = move |name: &str| {
        if name == "Std" {
            Ok(SdkResolution::from(sdk.clone()))
        } else {
            Err(SdkResolveError::NotFound)
        }
    };
    parse_file_with_sdk_env(project_path, resolver, extras, HashMap::new())
}

/// [`parse_file`] with the SDK `Std` ([`write_standard_sdk`]) laid out
/// beside the project and resolvable.
fn parse_file_std(project_path: &Path) -> ParsedProject {
    parse_file_std_with_extras(project_path, HashMap::new())
}

/// What `parsed` publishes of its define list: whether it is certain, or nothing of it is
/// known. `None` between the two, where it is known to hold some symbols.
fn defines_certain(parsed: &ParsedProject) -> Option<bool> {
    match parsed.define_constants() {
        Verdict::Certain(_) => Some(true),
        Verdict::Unknown(DefineConstantsUnknown::Uncertain(_)) => Some(false),
        Verdict::Unknown(DefineConstantsUnknown::Incomplete { .. }) => None,
    }
}

/// [`parse_file_std`], where the SDK has the targets by which a .NET SDK adds to the
/// define list ([`crate::test_support::define_targets`]).
fn parse_file_std_with_define_targets(project_path: &Path) -> ParsedProject {
    let sdk = write_standard_sdk(project_path.parent().expect("a project has a directory"));
    let targets =
        crate::observed::host_fs::read_to_string(&sdk.targets).expect("the SDK was written");
    std::fs::write(&sdk.targets, with_define_targets(&targets)).expect("it is written again");
    parse_file_with_sdk(project_path, |name| match name {
        "Std" => Ok(sdk.clone()),
        _ => Err(SdkResolveError::NotFound),
    })
}

/// Materialise a synthetic SDK with caller-supplied props/targets
/// bodies. Returns the SDK root directory and the two file paths so
/// callers can hand them to a resolver closure.
fn write_synthetic_sdk(
    tmp: &Path,
    sdk_name: &str,
    props_body: &str,
    targets_body: &str,
) -> (PathBuf, PathBuf, PathBuf) {
    let sdk_dir = tmp.join("sdks").join(sdk_name);
    let props = write_at(&sdk_dir, "Sdk.props", props_body);
    let targets = write_at(&sdk_dir, "Sdk.targets", targets_body);
    (sdk_dir, props, targets)
}

/// Run `parse_fsproj_with_imports` with an SDK resolver in place. Keeps
/// the call shape uniform across the SDK tests below. The closure
/// returns plain [`SdkPaths`] (the shape every ordinary-SDK test wants);
/// [`parse_with_sdk_resolution`] is the locator-shaped variant.
fn parse_with_sdk<F>(project_path: &Path, source: &str, resolver: F) -> ParsedProject
where
    F: Fn(&str) -> Result<SdkPaths, SdkResolveError>,
{
    parse_with_sdk_resolution(project_path, source, |name| {
        resolver(name).map(SdkResolution::from)
    })
}

/// [`parse_with_sdk`] for resolvers that produce the full
/// [`SdkResolution`] (multi-root locator results included).
fn parse_with_sdk_resolution<F>(project_path: &Path, source: &str, resolver: F) -> ParsedProject
where
    F: Fn(&str) -> Result<SdkResolution, SdkResolveError>,
{
    let canon_project = canon(project_path);
    let resolver = |name: &str, _: &Observer| resolver(name);
    sound(&canon_project, |through| {
        through
            .evaluate(
                source,
                &canon_project,
                &HashMap::new(),
                &HashMap::new(),
                Some(&resolver),
                None,
            )
            .expect("well-formed XML parses")
    })
}

/// [`parse_with_sdk`], reading the body back from `project_path` on disk
/// (see [`parse_file`]).
fn parse_file_with_sdk<F>(project_path: &Path, resolver: F) -> ParsedProject
where
    F: Fn(&str) -> Result<SdkPaths, SdkResolveError>,
{
    parse_with_sdk(
        project_path,
        &host_fs::read_to_string(project_path).unwrap(),
        resolver,
    )
}

/// [`parse_with_sdk_resolution`], reading the body back from
/// `project_path` on disk.
fn parse_file_with_sdk_resolution<F>(project_path: &Path, resolver: F) -> ParsedProject
where
    F: Fn(&str) -> Result<SdkResolution, SdkResolveError>,
{
    parse_with_sdk_resolution(
        project_path,
        &host_fs::read_to_string(project_path).unwrap(),
        resolver,
    )
}

/// [`parse_file_with_sdk_resolution`] with a caller-supplied environment
/// snapshot and globals. The toolset an SDK resolves to decides whether an
/// environment-supplied `MSBuildExtensionsPath` survives, so those tests need
/// all three inputs at once.
fn parse_file_with_sdk_env<F>(
    project_path: &Path,
    resolver: F,
    extras: HashMap<String, String>,
    environment: HashMap<String, String>,
) -> ParsedProject
where
    F: Fn(&str) -> Result<SdkResolution, SdkResolveError>,
{
    let canon_project = canon(project_path);
    let source = host_fs::read_to_string(project_path).unwrap();
    let resolver = |name: &str, _observer: &crate::observed::Observer| resolver(name);
    sound(&canon_project, |through| {
        through
            .evaluate(
                &source,
                &canon_project,
                &extras,
                &environment,
                Some(&resolver),
                None,
            )
            .expect("well-formed XML parses")
    })
}

/// Materialise a synthetic SDK with the standard `Sdk.{props,targets}`
/// pair plus an arbitrary list of extra entry-point files. Returns the
/// SDK root directory and the two well-known file paths so callers can
/// hand them to a resolver closure; extras live alongside the standard
/// pair under the same root.
fn write_synthetic_sdk_with_extras(
    tmp: &Path,
    sdk_name: &str,
    props_body: &str,
    targets_body: &str,
    extras: &[(&str, &str)],
) -> (PathBuf, PathBuf, PathBuf) {
    let sdk_dir = tmp.join("sdks").join(sdk_name);
    let props = write_at(&sdk_dir, "Sdk.props", props_body);
    let targets = write_at(&sdk_dir, "Sdk.targets", targets_body);
    for (name, body) in extras {
        write_at(&sdk_dir, name, body);
    }
    (sdk_dir, props, targets)
}
