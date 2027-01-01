//! Live MSBuild oracle for the fsproj stage-3.3 reference set.
//!
//! Stage 3.3 resolves an entry F# project's references from four sources:
//! the assets file's package + framework DLLs (3.3 base), F#
//! `<ProjectReference>` output DLLs (3.3a), and C# `<ProjectReference>`
//! metadata DLLs via the sidecar (3.3b), under the entry-TFM selection policy
//! (3.3c); the project-reference *edges* driving the last two come from the
//! parsed `<ProjectReference>` graph, not the assets file (plan E1).
//! Each source has its own unit / e2e coverage, but nothing pinned the
//! *composed set* against ground truth. This test does: it builds synthetic
//! mixed-language project trees in a tempdir and diffs
//! [`SemanticState::reference_dlls_for_project`] — the DLL list the runtime
//! assembly env is built from, before its version unification (below) —
//! against MSBuild's own resolved
//! reference set (`dotnet msbuild -t:ResolveReferences -getItem:ReferencePath`)
//! for the same entry project.
//!
//! ## Comparison currency: identities and files
//!
//! Each side is projected to a set of [`Reference`]s: the DLL's manifest
//! identity ([`ManifestIdentity`]: simple name, version, culture and
//! public-key token, the fields a binder compares, read from the DLL's
//! `Assembly` row by `borzoi-assembly`) and, for every reference but a C#
//! project's, the DLL's canonical path. A simple name alone cannot tell two
//! assemblies of one name apart (a package resolved at another version, a
//! producer's output for another target framework, one side of a same-name
//! conflict), and an identity alone cannot tell two files of one identity
//! apart (a framework pack of another patch release, a stale copy of a
//! producer's output). Compared as a *set*, not a multiset — "is assembly X
//! referenced, from this file" is the question; the env build tolerates a
//! file reached via two routes.
//!
//! A C# project reference is compared by identity alone: on our side it
//! resolves to the sidecar's content-addressed metadata DLL
//! (`obj/borzoi/csharp-sidecar/<hash>.dll`), while MSBuild points at the
//! referenced project's build output. Our side tells it apart by that
//! directory, MSBuild's by the item's `MSBuildSourceProjectFile` naming a
//! `.csproj`; a reference the two sides classify apart has two different
//! keys, so it diverges.
//!
//! MSBuild's side is read from each `ReferencePath` item's `FullPath`, and the
//! identity read is held to the item's own `FusionName` (the identity
//! `ResolveAssemblyReference` read from the same file), so a reader defect
//! cannot agree with itself across the two sides. A DLL either side cannot
//! read an identity from fails the test: it has nothing to compare.
//!
//! ### Which fields are comparable, by kind of reference
//!
//! - **Framework-pack and package DLLs**: our side folds the very files
//!   MSBuild references (the targeting pack's `ref/<tfm>/`, the assets file's
//!   compile assets), so all four fields are the same file's and must agree.
//! - **F# `<ProjectReference>` outputs**: our locator picks the producer's
//!   built `bin/<config>/<tfm>/<name>.dll`, the file MSBuild's item names, so
//!   all four fields must agree. A producer that builds several target
//!   frameworks has one output per framework; when they differ in identity
//!   (`fsharp_multi_target_ref_version_matches_msbuild` gives each its own
//!   version) only the framework NuGet selected for the entry matches.
//! - **C# `<ProjectReference>`s**: our DLL is the sidecar's metadata-only
//!   emission of the Roslyn compilation `MSBuildWorkspace` loads for the
//!   project (`tools/csharp-sidecar/BuildService.cs`, `EmitOrCache`), not the
//!   build's output. That compilation is formed from the compiler arguments
//!   the project's own build hands `csc`, so its manifest identity is the real
//!   output's: the name from the evaluated `AssemblyName`, the version and
//!   culture from the assembly attributes among its sources (the SDK's
//!   generated `AssemblyInfo` file included), the public key from the
//!   signing arguments. All four fields must agree; only the file differs.
//!
//! The public-key token is graded on the framework and package DLLs, and on
//! one public-signed F# producer and one public-signed C# producer, the
//! latter through the sidecar's DLL (`public_signed_producers_match_msbuild`).
//! Every fixture assembly is culture-neutral.
//!
//! ### What the comparison does not see
//!
//! - **Which file of a C# project**, where identities coincide: the sidecar's
//!   DLL is never the build's output, so only its identity is compared. Two C#
//!   projects of one identity are one key, so one of them missing on our side
//!   would not show.
//! - **A producer's reference assembly**: the file compared is
//!   `ReferencePath`'s, the producer's implementation output, which
//!   `ReferencePathWithRefAssemblies` replaces with the producer's
//!   `obj/<config>/<tfm>/ref/` assembly where it builds one. An F# project
//!   from `net7.0` and a C# one from `net5.0` build one by default, so for
//!   the `net10.0` project references here the compiler is given that file,
//!   not the one compared.
//! - **Contents**: two sides naming one path name one file.
//! - **Which framework pack of several patch releases**: the devshell's
//!   `DOTNET_ROOT`, which every fixture is built and read with, holds one
//!   `Microsoft.NETCore.App.Ref` (10.0.12), so no fixture offers our locator
//!   a choice between patch releases.
//! - **Version unification.** The subject is the composed list
//!   ([`SemanticState::reference_dlls_for_project`]), before the env build
//!   drops a lower version of a same-named, same-token assembly
//!   (`semantic.rs`'s `unified_reference_keep_mask`). `ReferencePath` is the
//!   same stage: MSBuild keeps both sides of an unresolved same-name conflict
//!   on it (MSB3243), and so must our list
//!   (`fsharp_same_name_conflict_keeps_both_sides_matches_msbuild`). Which
//!   side the compiler then resolves through is outside what `ReferencePath`
//!   says; `same_name_unification_diff` grades the env's choice against FCS.
//!
//! ## What a divergence means
//!
//! - **MSBuild-only references**: under-resolution — a reference the binder
//!   should see but won't (a missing project-ref fold, a dropped assets
//!   section). D5 tolerates this *degradation* at runtime, but in this oracle
//!   every fixture is fully restored and built, so there is nothing legitimate
//!   to degrade about: it is a bug.
//! - **Ours-only references**: fabrication — worse; the env claims an assembly
//!   the real build never referenced.
//!
//! A reference on each side sharing a simple name is the wrong assembly of
//! the right name, and one on each side sharing an identity is the right
//! assembly read from the wrong file: both at once.
//!
//! ## Hermetic invocation
//!
//! The `dotnet` children run with a stripped
//! environment (only `PATH`/`HOME`/`TMPDIR` and `DOTNET_*`/`NUGET_*`), and the
//! fixtures live under `CARGO_TARGET_TMPDIR` with no `global.json` /
//! `Directory.Build.*` above them, so MSBuild uses the host SDK and the
//! vendored NuGet feed. Requires the .NET SDK — run under `nix develop`.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use borzoi::sdk_discovery::SdkDiscoveryEnv;
use borzoi::semantic::SemanticState;
use borzoi_assembly::{Ecma335Assembly, EcmaView, Version};
use borzoi_spawn::BoundedCommand;
use serde::Deserialize;

#[derive(Deserialize)]
struct MsbuildOutput {
    #[serde(rename = "Items")]
    items: MsbuildItems,
}

#[derive(Deserialize, Default)]
struct MsbuildItems {
    #[serde(default, rename = "ReferencePath")]
    reference_path: Vec<MsbuildItem>,
}

#[derive(Deserialize)]
struct MsbuildItem {
    #[serde(rename = "FullPath")]
    full_path: PathBuf,
    /// The identity `ResolveAssemblyReference` read from the file, in .NET's
    /// display form (`Name, Version=…, Culture=…, PublicKeyToken=…`).
    #[serde(rename = "FusionName")]
    fusion_name: Option<String>,
    /// The project a project reference's item came from; absent on a
    /// framework or package reference.
    #[serde(rename = "MSBuildSourceProjectFile")]
    source_project: Option<PathBuf>,
}

/// An assembly's manifest identity: the fields of its `Assembly` row a binder
/// compares. Ordered by name first, so a diff lists one name's identities
/// together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ManifestIdentity {
    name: String,
    version: Version,
    /// Empty for a culture-neutral assembly.
    culture: String,
    /// `None` for an unsigned assembly.
    public_key_token: Option<[u8; 8]>,
}

/// .NET's display form, the one MSBuild writes as an item's `FusionName`.
impl fmt::Display for ManifestIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Version {
            major,
            minor,
            build,
            revision,
        } = self.version;
        let culture = if self.culture.is_empty() {
            "neutral"
        } else {
            &self.culture
        };
        write!(
            f,
            "{}, Version={major}.{minor}.{build}.{revision}, Culture={culture}, PublicKeyToken=",
            self.name
        )?;
        match self.public_key_token {
            Some(token) => token.iter().try_for_each(|b| write!(f, "{b:02x}")),
            None => f.write_str("null"),
        }
    }
}

/// The manifest identity of the DLL at `dll`. Panics on a file with no
/// readable `Assembly` row: it has no identity to compare.
fn manifest_identity(dll: &Path) -> ManifestIdentity {
    let bytes = crate::common::host_fs::read(dll)
        .unwrap_or_else(|e| panic!("read referenced DLL {}: {e}", dll.display()));
    let asm = Ecma335Assembly::parse(&bytes).unwrap_or_else(|e| {
        panic!(
            "cannot read the manifest of referenced DLL {}: {e:?}",
            dll.display()
        )
    });
    let culture = borzoi_assembly::test_support::manifest_culture(&asm)
        .unwrap_or_else(|| panic!("referenced DLL {} has no Assembly row", dll.display()))
        .to_owned();
    let identity = asm.identity();
    ManifestIdentity {
        name: identity.name.clone(),
        version: identity.version,
        culture,
        public_key_token: identity.public_key_token,
    }
}

/// What a reference is, for what of it is compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferenceKind {
    /// A framework-pack DLL, a package DLL or an F# project's output: the
    /// two sides name the same file.
    File,
    /// A C# project's: our side's DLL is the sidecar's, never the build's.
    CsharpProject,
}

/// One reference as the comparison sees it: an identity and, for a
/// [`ReferenceKind::File`], the canonical path of the file it was read from.
/// Ordered by identity first, so a diff lists one name's references together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Reference {
    identity: ManifestIdentity,
    file: Option<PathBuf>,
}

impl Reference {
    /// `dll`'s identity and, unless `kind` is a C# project's, its canonical
    /// path. Panics on a path that does not canonicalise: the file was just
    /// read, so it exists.
    fn of(dll: &Path, kind: ReferenceKind) -> Reference {
        let file = match kind {
            ReferenceKind::File => Some(
                crate::common::host_fs::canonicalize(dll)
                    .unwrap_or_else(|e| panic!("canonicalise {}: {e}", dll.display())),
            ),
            ReferenceKind::CsharpProject => None,
        };
        Reference {
            identity: manifest_identity(dll),
            file,
        }
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.identity)?;
        match &self.file {
            Some(file) => write!(f, " at {}", file.display()),
            None => f.write_str(" (C# project)"),
        }
    }
}

/// The simple names of `references`, for the fixtures' presence and absence
/// checks.
fn names(references: &BTreeSet<Reference>) -> BTreeSet<&str> {
    references
        .iter()
        .map(|r| r.identity.name.as_str())
        .collect()
}

/// The identities of `references` in display form.
fn identities(references: &[&Reference]) -> Vec<String> {
    references.iter().map(|r| r.identity.to_string()).collect()
}

/// Budget for one `dotnet` invocation here (a build, or an MSBuild evaluation
/// that restores and resolves references).
///
/// A cold run fetches packages and runs a compiler, which is legitimately
/// minutes, so the bound sits far above the driver's per-child default: it is
/// there to stop a run that has *stalled* — blocked on a NuGet lock held by a
/// concurrent run in a sibling worktree, say — from hanging the suite forever,
/// not to police a slow one.
const MSBUILD_TIMEOUT: Duration = Duration::from_secs(1800);

/// A `dotnet` command in `dir` with the stripped, reproducible environment.
fn dotnet_command(dir: &Path) -> Command {
    let mut cmd = Command::new("dotnet");
    cmd.current_dir(dir);
    cmd.env_clear();
    for var in ["PATH", "HOME", "TMPDIR"] {
        if let Ok(value) = std::env::var(var) {
            cmd.env(var, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("DOTNET_") || key.starts_with("NUGET_") {
            cmd.env(key, value);
        }
    }
    cmd
}

/// `dotnet build` the entry project (implicit restore included): materialises
/// `obj/project.assets.json` for every project in the graph and the referenced
/// projects' output DLLs — the state stage 3.3 is specified against (a
/// restored, built tree; un-restored trees are the `RestoreStale` diagnostic's
/// domain, not this oracle's).
fn build_entry(fsproj: &Path) {
    let mut cmd = dotnet_command(fsproj.parent().unwrap());
    cmd.args(["build", "-nologo", "-v:q"]).arg(fsproj);
    BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!(
            "`dotnet build` of {} (run under `nix develop`)",
            fsproj.display()
        ));
}

/// Build the entry (implicit restore + the `Build` target) *and* read MSBuild's
/// resolved reference set, as [`Reference`]s, in a single `dotnet`
/// invocation.
///
/// `-restore -t:Build` does exactly what [`build_entry`] does — materialises
/// `obj/project.assets.json` and the referenced projects' output DLLs — while
/// `-getItem:ReferencePath` reports the set `ResolveReferences` (a `Build`
/// dependency) populated. Reporting it costs nothing extra: the resolve has
/// already run inside `Build`, so the separate `-t:ResolveReferences` evaluation
/// the entry used to pay was pure process overhead (a whole second `dotnet`
/// startup per fixture). The item JSON is written to a result file
/// (`-getResultOutputFile`) rather than stdout, so the interleaved build log
/// can't corrupt it. Leaves the tree built for [`our_reference_dlls`].
///
/// `ReferencePath` (populated by `ResolveReferences`) is the item fsc's command
/// line is derived from, but not the item itself:
/// `ReferencePathWithRefAssemblies` swaps an item for its producer's reference
/// assembly where one exists. The file compared is `ReferencePath`'s
/// `FullPath`, the resolved file before that swap (a project's
/// implementation output), which for a project that builds a reference
/// assembly is not the file the compiler reads.
///
/// Each item's identity is read from its file and held to the item's
/// `FusionName`, so our reader agrees with MSBuild's on every identity this
/// side contributes.
fn build_and_msbuild_references(fsproj: &Path) -> BTreeSet<Reference> {
    let dir = fsproj.parent().unwrap();
    let result_file = dir.join("borzoi-reference-path.json");
    let mut cmd = dotnet_command(dir);
    cmd.args([
        "msbuild",
        "-nologo",
        "-restore",
        "-t:Build",
        "-getItem:ReferencePath",
    ])
    .arg(format!("-getResultOutputFile:{}", result_file.display()))
    .arg(fsproj);
    BoundedCommand::new(cmd)
        .timeout(MSBUILD_TIMEOUT)
        .run_ok(format_args!(
            "`dotnet msbuild -restore -t:Build -getItem:ReferencePath` of {} \
             (run under `nix develop`)",
            fsproj.display()
        ));
    let json = crate::common::host_fs::read_to_string(&result_file).unwrap_or_else(|e| {
        panic!(
            "read reference-path result file {}: {e}",
            result_file.display()
        )
    });
    let parsed: MsbuildOutput = serde_json::from_str(&json).unwrap_or_else(|e| {
        panic!(
            "could not parse msbuild getItem JSON for {}: {e}\n--- json ---\n{json}",
            fsproj.display()
        )
    });
    parsed
        .items
        .reference_path
        .into_iter()
        .map(|item| {
            let kind = match &item.source_project {
                Some(p) if p.extension().is_some_and(|e| e == "csproj") => {
                    ReferenceKind::CsharpProject
                }
                _ => ReferenceKind::File,
            };
            let reference = Reference::of(&item.full_path, kind);
            let fusion_name = item.fusion_name.unwrap_or_else(|| {
                panic!(
                    "ReferencePath item {} carries no FusionName to hold its identity to",
                    item.full_path.display()
                )
            });
            assert_eq!(
                reference.identity.to_string(),
                fusion_name,
                "the manifest identity read from {} differs from MSBuild's reading of it",
                item.full_path.display()
            );
            reference
        })
        .collect()
}

/// Our resolved reference list for the entry: the real runtime composition
/// ([`SemanticState::reference_dlls_for_project`] — assets package/framework
/// DLLs + F# project-ref outputs + C# sidecar metadata DLLs). The wiring
/// (workspace env, `dotnet_root`, entry-TFM selection) mirrors the server's
/// own request path with C# project references opted into, so this measures
/// what the LSP serves a host that trusts the workspace.
fn our_reference_dlls(fsproj: &Path) -> Vec<PathBuf> {
    // The process's MSBuild property environment, as the server builds it:
    // without its `MSBuildUserExtensionsPath` the SDK's import chain is
    // opaque, and no reference list is certain.
    let mut workspace = server_workspace();
    let dotnet_root = workspace.dotnet_root_for_project(fsproj);
    assert!(
        dotnet_root.is_some(),
        "test needs a resolvable dotnet_root (DOTNET_ROOT or `dotnet` on PATH) — run under `nix develop`"
    );
    let target_framework = workspace.served_tfm_for_project(fsproj);

    let mut sema = SemanticState::new();
    // The fixtures are this test's own, so it trusts them: C# references are
    // read through the sidecar, as a host that opted in would read them.
    sema.set_csharp_project_references_enabled(true);
    let dlls = sema.reference_dlls_for_project(
        fsproj,
        dotnet_root.as_deref(),
        &target_framework,
        &workspace,
    );
    assert!(
        !dlls.is_empty(),
        "our reference set for {} is empty — the fixture should at least resolve \
         the framework pack",
        fsproj.display()
    );
    dlls
}

/// A workspace over the process's MSBuild property environment, as the server
/// builds it.
fn server_workspace() -> borzoi::workspace::Workspace {
    match std::env::var_os("DOTNET_ROOT").map(PathBuf::from) {
        Some(root) => crate::common::workspace(SdkDiscoveryEnv {
            dotnet_root: Some(root),
            ..SdkDiscoveryEnv::from_process_env()
        }),
        None => crate::common::workspace(SdkDiscoveryEnv::from_process_env()),
    }
}

/// `dlls` as [`Reference`]s: one under the sidecar's output directory is a C#
/// project's, every other a file's.
fn our_references(dlls: &[PathBuf]) -> BTreeSet<Reference> {
    let sidecar = Path::new("obj/borzoi/csharp-sidecar");
    dlls.iter()
        .map(|dll| {
            let in_sidecar = dll.ancestors().skip(1).any(|a| a.ends_with(sidecar));
            let kind = if in_sidecar {
                ReferenceKind::CsharpProject
            } else {
                ReferenceKind::File
            };
            Reference::of(dll, kind)
        })
        .collect()
}

/// Both sides' references for the built entry: MSBuild's, then ours.
fn both_references(fsproj: &Path) -> (BTreeSet<Reference>, BTreeSet<Reference>) {
    let theirs = build_and_msbuild_references(fsproj);
    let ours = our_references(&our_reference_dlls(fsproj));
    (theirs, ours)
}

/// The references in `left` and not in `right`, in display form.
fn only_in(left: &BTreeSet<Reference>, right: &BTreeSet<Reference>) -> Vec<String> {
    left.difference(right).map(ToString::to_string).collect()
}

/// Whether the two sides name the same references, each read from the same
/// file where its kind compares files; the divergence otherwise, naming both
/// sides' references.
fn compare_references(
    theirs: &BTreeSet<Reference>,
    ours: &BTreeSet<Reference>,
) -> Result<(), String> {
    let missing = only_in(theirs, ours);
    let extra = only_in(ours, theirs);
    if missing.is_empty() && extra.is_empty() {
        return Ok(());
    }
    Err(format!(
        "msbuild-only (we under-resolve): {missing:#?}\n\
         ours-only (we fabricate): {extra:#?}\n\
         (ours: {} references, msbuild: {} references)",
        ours.len(),
        theirs.len(),
    ))
}

/// Build the fixture's entry, assert our composed reference set and MSBuild's
/// agree, and return ours for the fixture's own checks.
fn matching_references(fsproj: &Path) -> BTreeSet<Reference> {
    let (theirs, ours) = both_references(fsproj);
    if let Err(divergence) = compare_references(&theirs, &ours) {
        panic!(
            "reference set diverges from MSBuild for {}\n{divergence}",
            fsproj.display()
        );
    }
    ours
}

/// Build the fixture's entry, then assert our composed reference set and
/// MSBuild's agree. `expected` are the fixture's own library names: asserting
/// they landed in the (already equal) sets keeps the test non-vacuous —
/// equality alone could also mean both sides missed a fixture project, which
/// would silently prove nothing about the ref folds.
fn assert_reference_sets_match(fsproj: &Path, expected: &[&str]) -> BTreeSet<Reference> {
    let ours = matching_references(fsproj);
    let ours_names = names(&ours);
    for name in expected {
        assert!(
            ours_names.contains(name),
            "expected fixture reference {name:?} in the (matching) sets for {} — \
             the comparison would be vacuous for it",
            fsproj.display()
        );
    }
    // Every fixture is an SDK net10.0 project, so the framework pack and the
    // implicit FSharp.Core must both be present — a second vacuity guard.
    for name in ["FSharp.Core", "System.Runtime"] {
        assert!(
            ours_names.contains(name),
            "baseline reference {name:?} missing"
        );
    }
    ours
}

/// A fresh fixture root under `CARGO_TARGET_TMPDIR`. Nonce-suffixed so reruns
/// (and the sidecar's per-workspace publish dirs) never collide across test
/// processes.
fn fixture_root(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock running")
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("refset-{label}-{nonce}"));
    std::fs::create_dir_all(&root).expect("mkdir fixture root");
    root
}

/// Write `<root>/<name>/<name>.fsproj` (TFM net10.0) with one `Compile` file
/// and the given `<ProjectReference>` includes (relative to the project dir).
fn write_fsproj(root: &Path, name: &str, refs: &[&str]) -> PathBuf {
    write_fsproj_ext(root, name, refs, "")
}

/// [`write_fsproj`] with extra raw `<PropertyGroup>` lines (already-indented
/// XML, e.g. an `<AssemblyName>` override).
fn write_fsproj_ext(root: &Path, name: &str, refs: &[&str], extra_props: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("mkdir project dir");
    let refs_xml: String = refs
        .iter()
        .map(|r| format!("    <ProjectReference Include=\"{r}\" />\n"))
        .collect();
    let fsproj = dir.join(format!("{name}.fsproj"));
    std::fs::write(
        &fsproj,
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             \x20 <PropertyGroup>\n\
             \x20   <TargetFramework>net10.0</TargetFramework>\n\
             {extra_props}\
             \x20 </PropertyGroup>\n\
             \x20 <ItemGroup>\n\
             \x20   <Compile Include=\"{name}.fs\" />\n\
             {refs_xml}\
             \x20 </ItemGroup>\n\
             </Project>\n"
        ),
    )
    .expect("write fsproj");
    std::fs::write(
        dir.join(format!("{name}.fs")),
        format!("module {name}\n\nlet marker = 1\n"),
    )
    .expect("write fs source");
    fsproj
}

/// Write `<root>/<name>/<name>.csproj` (TFM net10.0, default compile globs)
/// with one C# source and the given `<ProjectReference>` includes.
fn write_csproj(root: &Path, name: &str, refs: &[&str]) -> PathBuf {
    write_csproj_ext(root, name, refs, "")
}

/// [`write_csproj`] with extra raw `<PropertyGroup>` lines.
fn write_csproj_ext(root: &Path, name: &str, refs: &[&str], extra_props: &str) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("mkdir project dir");
    let refs_xml: String = refs
        .iter()
        .map(|r| {
            format!("  <ItemGroup>\n    <ProjectReference Include=\"{r}\" />\n  </ItemGroup>\n")
        })
        .collect();
    let csproj = dir.join(format!("{name}.csproj"));
    std::fs::write(
        &csproj,
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             \x20 <PropertyGroup>\n\
             \x20   <TargetFramework>net10.0</TargetFramework>\n\
             {extra_props}\
             \x20 </PropertyGroup>\n\
             {refs_xml}\
             </Project>\n"
        ),
    )
    .expect("write csproj");
    std::fs::write(
        dir.join(format!("{name}.cs")),
        format!("namespace {name};\n\npublic sealed class Marker {{ public int X => 1; }}\n"),
    )
    .expect("write cs source");
    csproj
}

/// No references at all: pins the base composition — the framework pack and
/// the implicit FSharp.Core package — before any project-ref folding.
#[test]
fn plain_project_matches_msbuild() {
    let root = fixture_root("plain");
    let app = write_fsproj(&root, "App", &[]);
    assert_reference_sets_match(&app, &[]);
}

/// The web and worker SDKs give every project reference a default
/// `GlobalPropertiesToRemove`. It changes nothing: a web project is compiled
/// against what we say, and we're sure of it.
#[test]
fn web_and_worker_project_refs_match_msbuild() {
    for sdk in ["Microsoft.NET.Sdk.Web", "Microsoft.NET.Sdk.Worker"] {
        let root = fixture_root("fs-web-ref");
        write_fsproj(&root, "Deep", &[]);
        write_fsproj(&root, "Lib", &["../Deep/Deep.fsproj"]);
        let app = write_fsproj(&root, "App", &["../Lib/Lib.fsproj"]);
        let project = crate::common::host_fs::read_to_string(&app).expect("read App.fsproj");
        std::fs::write(
            &app,
            project.replace("Microsoft.NET.Sdk\"", &format!("{sdk}\"")),
        )
        .expect("write App.fsproj");
        assert_reference_sets_match(&app, &["Lib", "Deep"]);
        let workspace = server_workspace();
        let graph = workspace.project_graph_with_producer_tfms(
            &app,
            &std::collections::BTreeMap::new(),
            &workspace.reads_begin(),
        );
        assert!(
            !graph.nodes[0].references_incomplete && !graph.nodes[0].references_uncertain,
            "{sdk}: we're sure of App's references"
        );
    }
}

/// F# → F# → F# chain: pins 3.3a *including* the transitive edge — NuGet
/// flattens `<ProjectReference>` closures into the entry's assets, and the
/// .NET SDK makes project references transitive for compilation, so both
/// sides must surface `LibA` *and* `LibB`.
#[test]
fn fsharp_project_ref_chain_matches_msbuild() {
    let root = fixture_root("fs-chain");
    write_fsproj(&root, "LibB", &[]);
    write_fsproj(&root, "LibA", &["../LibB/LibB.fsproj"]);
    let app = write_fsproj(&root, "App", &["../LibA/LibA.fsproj"]);
    assert_reference_sets_match(&app, &["LibA", "LibB"]);
}

/// F# → C# → C# chain: pins 3.3b — the direct C# ref *and* its transitive C#
/// closure arrive via the sidecar's metadata DLLs, whose hash-named files
/// must still project to the right assembly names.
#[test]
fn csharp_project_ref_transitive_matches_msbuild() {
    let root = fixture_root("cs-chain");
    write_csproj(&root, "CsLibB", &[]);
    write_csproj(&root, "CsLibA", &["../CsLibB/CsLibB.csproj"]);
    let app = write_fsproj(&root, "App", &["../CsLibA/CsLibA.csproj"]);
    assert_reference_sets_match(&app, &["CsLibA", "CsLibB"]);
}

/// Mixed direct references: the F# fold (3.3a) and the C# sidecar fold (3.3b)
/// compose in one entry without dropping or duplicating either side.
#[test]
fn mixed_fsharp_and_csharp_refs_match_msbuild() {
    let root = fixture_root("mixed");
    write_fsproj(&root, "FsLib", &[]);
    write_csproj(&root, "CsLib", &[]);
    let app = write_fsproj(
        &root,
        "App",
        &["../FsLib/FsLib.fsproj", "../CsLib/CsLib.csproj"],
    );
    assert_reference_sets_match(&app, &["FsLib", "CsLib"]);
}

/// A C# ref overriding `<AssemblyName>`: the sidecar evaluates the real
/// project (Roslyn `MSBuildWorkspace`), so — unlike the F# locator below — the
/// override must resolve to the *overridden* assembly name, not the project
/// stem.
#[test]
fn csharp_assembly_name_override_matches_msbuild() {
    let root = fixture_root("cs-asmname");
    write_csproj_ext(
        &root,
        "CsLib",
        &[],
        "    <AssemblyName>RenamedCs</AssemblyName>\n",
    );
    let app = write_fsproj(&root, "App", &["../CsLib/CsLib.csproj"]);
    assert_reference_sets_match(&app, &["RenamedCs"]);
}

/// A `ReferenceOutputAssembly="false"` project reference is a build-order
/// dependency: MSBuild builds the target but keeps its output off
/// `ReferencePath`, and the compile-closure graph walk drops the edge — both
/// sides must therefore agree the tool project is *absent* while the normal
/// ref is present.
#[test]
fn fsharp_reference_output_assembly_false_matches_msbuild() {
    let root = fixture_root("fs-roa-false");
    write_fsproj(&root, "FsLib", &[]);
    write_fsproj(&root, "BuildTool", &[]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../FsLib/FsLib.fsproj\" />\n\
         \x20   <ProjectReference Include=\"../BuildTool/BuildTool.fsproj\" ReferenceOutputAssembly=\"false\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let ours = matching_references(&app);
    let ours = names(&ours);
    assert!(ours.contains("FsLib"), "the normal ref must resolve");
    assert!(
        !ours.contains("BuildTool"),
        "a ReferenceOutputAssembly=false ref must not be a compile reference"
    );
}

/// `ReferenceOutputAssembly` decides two things, and they read it apart: the
/// common targets keep the entry's direct output under `'%(...)'=='true'`
/// (an MSBuild `==`, untrimmed, after empty defaults to `true`), and NuGet's
/// restore keeps the reference in the restore graph, through which what the
/// target references flows, when the trimmed value is empty or `true` in any
/// case. So `on` references OnLib and not its OnDeep, `0` references neither
/// ZeroLib nor its ZeroDeep, and `" true "` references PadDeep and not PadLib
/// (probed, SDK 10.0.401).
///
/// No edge kind is the target's subtree without the target, so the graph
/// follows nothing through the `" true "` reference and marks the entry
/// incomplete: our set is MSBuild's less PadDeep, which it leaves out on
/// purpose.
#[test]
fn fsharp_reference_output_assembly_vocabulary_matches_msbuild() {
    let root = fixture_root("fs-roa-vocab");
    write_fsproj(&root, "OnDeep", &[]);
    write_fsproj(&root, "OnLib", &["../OnDeep/OnDeep.fsproj"]);
    write_fsproj(&root, "ZeroDeep", &[]);
    write_fsproj(&root, "ZeroLib", &["../ZeroDeep/ZeroDeep.fsproj"]);
    write_fsproj(&root, "PadDeep", &[]);
    write_fsproj(&root, "PadLib", &["../PadDeep/PadDeep.fsproj"]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../OnLib/OnLib.fsproj\" ReferenceOutputAssembly=\"on\" />\n\
         \x20   <ProjectReference Include=\"../ZeroLib/ZeroLib.fsproj\" ReferenceOutputAssembly=\"0\" />\n\
         \x20   <ProjectReference Include=\"../PadLib/PadLib.fsproj\" ReferenceOutputAssembly=\" true \" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let (theirs, ours) = both_references(&app);
    let their_names = names(&theirs);
    assert!(
        their_names.contains("OnLib"),
        "`on` compares true to `true`"
    );
    assert!(
        !their_names.contains("OnDeep"),
        "NuGet's restore refuses `on`, so nothing flows through it"
    );
    assert!(!their_names.contains("ZeroLib") && !their_names.contains("ZeroDeep"));
    assert!(
        their_names.contains("PadDeep") && !their_names.contains("PadLib"),
        "`\" true \"` flows through NuGet's restore but keeps its own output off: \
         {their_names:?}"
    );
    let missing = only_in(&theirs, &ours);
    let extra = only_in(&ours, &theirs);
    assert!(extra.is_empty(), "ours-only (we fabricate): {extra:#?}");
    assert!(
        missing.len() == 1 && missing[0].starts_with("PadDeep,"),
        "msbuild-only should be PadDeep alone: {missing:#?}"
    );
    let workspace = server_workspace();
    let graph = workspace.project_graph_with_producer_tfms(
        &app,
        &std::collections::BTreeMap::new(),
        &workspace.reads_begin(),
    );
    let entry = &graph.nodes[0];
    assert!(
        entry.references_incomplete,
        "the entry's env leaves PadDeep out, so it is marked incomplete"
    );
}

/// The common targets also emit a reference's output into the item type
/// `OutputItemType` names, whatever `ReferenceOutputAssembly` says, and
/// `Reference` feeds `ResolveAssemblyReference`: under
/// `ReferenceOutputAssembly="false"` it still puts RefLib on `ReferencePath`,
/// while `Analyzer` puts nothing there (probed, SDK 10.0.401). We follow no
/// edge for RefLib and mark the entry incomplete; our set is MSBuild's less
/// RefLib.
#[test]
fn fsharp_output_item_type_matches_msbuild() {
    let root = fixture_root("fs-output-item-type");
    write_fsproj(&root, "RefLib", &[]);
    write_fsproj(&root, "AnalyzerLib", &[]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../RefLib/RefLib.fsproj\" ReferenceOutputAssembly=\"false\" OutputItemType=\"Reference\" />\n\
         \x20   <ProjectReference Include=\"../AnalyzerLib/AnalyzerLib.fsproj\" ReferenceOutputAssembly=\"false\" OutputItemType=\"Analyzer\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let (theirs, ours) = both_references(&app);
    let their_names = names(&theirs);
    assert!(
        their_names.contains("RefLib") && !their_names.contains("AnalyzerLib"),
        "{their_names:?}"
    );
    let missing = only_in(&theirs, &ours);
    let extra = only_in(&ours, &theirs);
    assert!(extra.is_empty(), "ours-only (we fabricate): {extra:#?}");
    assert!(
        missing.len() == 1 && missing[0].starts_with("RefLib,"),
        "msbuild-only should be RefLib alone: {missing:#?}"
    );
    let workspace = server_workspace();
    let graph = workspace.project_graph_with_producer_tfms(
        &app,
        &std::collections::BTreeMap::new(),
        &workspace.reads_begin(),
    );
    assert!(
        graph.nodes[0].references_incomplete,
        "the entry's env leaves RefLib out, so it is marked incomplete"
    );
}

/// `Properties` on a `<ProjectReference>` to an F# project replaces the global
/// properties MSBuild hands the reference (`SetConfiguration`, `SetPlatform`,
/// `SetTargetFramework` and those it inherits): `Configuration=Release` makes
/// the build compile against a single-framework Lib's Release build, and
/// `TargetFramework=net8.0` against a multi-framework Lib's `net8.0` one
/// (probed, SDK 10.0.401). Lib's Debug `net10.0`
/// output is on disk too, built on its own as a user's build of it leaves it,
/// and is the one the walk would locate for an ordinary edge. We follow no
/// edge for Lib and mark the entry incomplete: our set is MSBuild's less Lib.
#[test]
fn fsharp_reference_properties_metadata_matches_msbuild() {
    for (label, properties, multi, theirs_lib) in [
        (
            "config",
            "Configuration=Release",
            false,
            "Lib/bin/Release/net10.0/Lib.dll",
        ),
        (
            "tfm",
            "TargetFramework=net8.0",
            true,
            "Lib/bin/Debug/net8.0/Lib.dll",
        ),
    ] {
        let root = fixture_root(&format!("fs-properties-{label}"));
        let lib = write_fsproj(&root, "Lib", &[]);
        if multi {
            std::fs::write(
                &lib,
                crate::common::host_fs::read_to_string(&lib)
                    .expect("read Lib.fsproj")
                    .replace(
                        "<TargetFramework>net10.0</TargetFramework>",
                        "<TargetFrameworks>net8.0;net10.0</TargetFrameworks>",
                    ),
            )
            .expect("write Lib.fsproj");
        }
        build_entry(&lib);
        let dir = root.join("App");
        std::fs::create_dir_all(&dir).expect("mkdir App");
        std::fs::write(
            dir.join("App.fsproj"),
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
                 \x20 <PropertyGroup>\n\
                 \x20   <TargetFramework>net10.0</TargetFramework>\n\
                 \x20 </PropertyGroup>\n\
                 \x20 <ItemGroup>\n\
                 \x20   <Compile Include=\"App.fs\" />\n\
                 \x20   <ProjectReference Include=\"../Lib/Lib.fsproj\" Properties=\"{properties}\" />\n\
                 \x20 </ItemGroup>\n\
                 </Project>\n"
            ),
        )
        .expect("write App.fsproj");
        std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
        let app = dir.join("App.fsproj");
        let (theirs, ours) = both_references(&app);
        let their_lib: Vec<&Reference> = theirs
            .iter()
            .filter(|r| r.to_string().starts_with("Lib,"))
            .collect();
        assert!(
            their_lib.len() == 1 && their_lib[0].to_string().contains(theirs_lib),
            "{label}: MSBuild compiles against {theirs_lib}: {their_lib:#?}"
        );
        let missing = only_in(&theirs, &ours);
        let extra = only_in(&ours, &theirs);
        assert!(
            extra.is_empty(),
            "{label}: ours-only (we fabricate): {extra:#?}"
        );
        assert!(
            missing.len() == 1 && missing[0].starts_with("Lib,"),
            "{label}: msbuild-only should be Lib alone: {missing:#?}"
        );
        let workspace = server_workspace();
        let graph = workspace.project_graph_with_producer_tfms(
            &app,
            &std::collections::BTreeMap::new(),
            &workspace.reads_begin(),
        );
        assert!(
            graph.nodes[0].references_incomplete,
            "{label}: the entry's env leaves Lib out, so it is marked incomplete"
        );
    }
}

/// What a project can do to make MSBuild compile it against something else
/// than the ordinary build of Lib: each row's name, App's properties, its
/// references, the end of its file, and `App/Directory.Build.targets` (or
/// nothing). `borzoi_msbuild::reference_build` lists the names that matter,
/// and `reference_build_register` in the `borzoi-msbuild` crate checks that
/// list against the SDK's own targets. This table shows what they do.
///
/// `LIB` stands for a reference to Lib, whose ordinary build for App is the
/// Debug one for `net10.0`.
const OTHER_BUILDS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "ReferringTargetFrameworkForProjectReferences",
        "<ReferringTargetFrameworkForProjectReferences>.NETCoreApp,Version=v8.0</ReferringTargetFrameworkForProjectReferences>",
        "<LIB />",
        "",
        "",
    ),
    (
        "NuGetTargetMoniker",
        "<NuGetTargetMoniker>.NETCoreApp,Version=v8.0</NuGetTargetMoniker>",
        "<LIB />",
        "",
        "",
    ),
    (
        "dynamic platform",
        "<EnableDynamicPlatformResolution>true</EnableDynamicPlatformResolution><Platform>x64</Platform>",
        "<LIB />",
        "",
        "",
    ),
    (
        "solution contents",
        "<CurrentSolutionConfigurationContents>&lt;SolutionConfiguration&gt;\
         &lt;ProjectConfiguration Project=\"{11111111-1111-1111-1111-111111111111}\" \
         AbsolutePath=\"$([System.IO.Path]::GetFullPath('$(MSBuildThisFileDirectory)../Lib/Lib.fsproj'))\"&gt;\
         Release|AnyCPU&lt;/ProjectConfiguration&gt;&lt;/SolutionConfiguration&gt;\
         </CurrentSolutionConfigurationContents>",
        "<LIB />",
        "",
        "",
    ),
    (
        "global properties taken away",
        "<_GlobalPropertiesToRemoveFromProjectReferences>TargetFramework</_GlobalPropertiesToRemoveFromProjectReferences>",
        "<LIB />",
        "",
        "",
    ),
    (
        "MSBuild 10",
        "<VisualStudioVersion>10.0</VisualStudioVersion><BuildProjectReferences>false</BuildProjectReferences>",
        "<LIB />",
        "",
        "",
    ),
    (
        "PrepareProjectReferencesDependsOn",
        "",
        "<LIB />",
        "",
        "<PropertyGroup><PrepareProjectReferencesDependsOn>AssignProjectConfiguration;\
         _SplitProjectReferencesByFileExistence</PrepareProjectReferencesDependsOn></PropertyGroup>",
    ),
    (
        "a target of the SDK replaced",
        "",
        "<LIB />",
        "",
        "<Target Name=\"_GetProjectReferenceTargetFrameworkProperties\" />",
    ),
    (
        "a property set in a target",
        "",
        "<LIB />",
        "<Target Name=\"T\" BeforeTargets=\"AssignProjectConfiguration\"><PropertyGroup>\
         <NuGetTargetMoniker>.NETCoreApp,Version=v8.0</NuGetTargetMoniker></PropertyGroup></Target>",
        "",
    ),
    (
        "restore's property set in a target",
        "",
        "<LIB />",
        "<Target Name=\"T\" BeforeTargets=\"_GetProjectReferenceTargetFrameworkProperties\"><PropertyGroup>\
         <NuGetTargetMoniker /><TargetFrameworkMoniker>.NETCoreApp,Version=v8.0</TargetFrameworkMoniker>\
         </PropertyGroup></Target>",
        "",
    ),
    (
        "a reference changed in a target",
        "",
        "<LIB />",
        "<Target Name=\"T\" BeforeTargets=\"AssignProjectConfiguration\"><ItemGroup><ProjectReference>\
         <SetConfiguration>Configuration=Release</SetConfiguration></ProjectReference></ItemGroup></Target>",
        "",
    ),
    (
        "the targets' own items changed",
        "",
        "<LIB />",
        "<Target Name=\"T\" AfterTargets=\"_SplitProjectReferencesByFileExistence\"><ItemGroup>\
         <_MSBuildProjectReferenceExistent><SetTargetFramework>TargetFramework=net8.0</SetTargetFramework>\
         </_MSBuildProjectReferenceExistent></ItemGroup></Target>",
        "",
    ),
    (
        "defaults for the targets' own items",
        "",
        "<LIB />",
        "<ItemDefinitionGroup><_MSBuildProjectReferenceExistent>\
         <SetConfiguration>Configuration=Release</SetConfiguration>\
         </_MSBuildProjectReferenceExistent></ItemDefinitionGroup>",
        "",
    ),
    (
        "defaults for the projects that restore adds",
        "",
        "<ProjectReference Include=\"../Mid/Mid.fsproj\" />",
        "<ItemDefinitionGroup><_TransitiveProjectReferences>\
         <SetConfiguration>Configuration=Release</SetConfiguration>\
         </_TransitiveProjectReferences></ItemDefinitionGroup>",
        "",
    ),
    (
        "one of the targets' own items added",
        "",
        "<ProjectReference Include=\"../Mid/Mid.fsproj\" />\
         <_TransitiveProjectReferences Include=\"../Lib/Lib.fsproj\" SetConfiguration=\"Configuration=Release\" />",
        "",
        "",
    ),
    (
        "names with an escape in them",
        "",
        "<LIB />",
        "<Target Name=\"T\" BeforeTargets=\"AssignProjectConfiguration\">\
         <CreateProperty Value=\".NETCoreApp,Version=v8.0\">\
         <Output TaskParameter=\"Value\" PropertyName=\"NuGetTargetMonike%72\" /></CreateProperty></Target>",
        "",
    ),
    (
        "metadata that no list of ours names",
        "",
        "<LIB ResolveableAssembly=\"false\" />",
        "",
        "",
    ),
    (
        "two references, the second for Release",
        "",
        "<LIB /><LIB SetConfiguration=\"Configuration=Release\" />",
        "",
        "",
    ),
    (
        "two references, the second for net8.0, spelt another way",
        "",
        "<LIB /><ProjectReference Include=\"../App/../Lib/Lib.fsproj\" AdditionalProperties=\"TargetFramework=net8.0\" />",
        "",
        "",
    ),
    (
        "Release here, and plain through Mid",
        "",
        "<LIB SetConfiguration=\"Configuration=Release\" /><ProjectReference Include=\"../Mid/Mid.fsproj\" />",
        "",
        "",
    ),
    (
        "a list of items that we don't read, for Release",
        "",
        "<LIB /><More Include=\"$([System.IO.Path]::Combine('../Lib', 'Lib.fsproj'))\" />\
         <ProjectReference Include=\"@(More)\" SetConfiguration=\"Configuration=Release\" />",
        "",
        "",
    ),
    (
        "items that bring their own metadata",
        "",
        "<LIB /><More Include=\"$([System.IO.Path]::Combine('../Lib', 'Lib.fsproj'))\" \
         SetConfiguration=\"Configuration=Release\" /><ProjectReference Include=\"@(More)\" />",
        "",
        "",
    ),
    (
        "a reference that only a condition of ours is unsure of, for Release",
        "",
        "<LIB /><LIB Condition=\"$([MSBuild]::IsOSPlatform('Linux')) or $([MSBuild]::IsOSPlatform('OSX'))\" \
         SetConfiguration=\"Configuration=Release\" />",
        "",
        "",
    ),
    (
        "another moniker for the build than for restore",
        "<TargetFrameworkMoniker Condition=\"'$(MSBuildIsRestoring)' != 'true'\">.NETCoreApp,Version=v8.0</TargetFrameworkMoniker>",
        "<LIB />",
        "",
        "",
    ),
    (
        "nothing read from the assets file",
        "<SkipResolvePackageAssets>true</SkipResolvePackageAssets>",
        "<ProjectReference Include=\"../Mid/Mid.fsproj\" />",
        "",
        "",
    ),
    (
        "two references to Mid, and only the first keeps Lib away",
        "",
        "<ProjectReference Include=\"../Mid/Mid.fsproj\" ExcludeAssets=\"compile\" />\
         <ProjectReference Include=\"../App/../Mid/Mid.fsproj\" />",
        "",
        "",
    ),
    (
        "the same, where we can't read the first",
        "",
        "<ProjectReference Include=\"../Mid/Mid.fsproj\" ExcludeAssets=\"compile\" \
         Condition=\"$([MSBuild]::Add(1, 1)) == 2\" /><ProjectReference Include=\"../Mid/Mid.fsproj\" />",
        "",
        "",
    ),
    (
        "a property written only before the SDK picks a configuration",
        "<Platform>x64</Platform>",
        "<LIB />",
        "",
        "",
    ),
    (
        "Mid names Lib twice, and only the first keeps it from App",
        "",
        "<ProjectReference Include=\"../Mid/Mid.fsproj\" />",
        "",
        "",
    ),
    (
        "a target adds the only reference",
        "",
        "",
        "<Target Name=\"T\" BeforeTargets=\"_GenerateRestoreProjectPathItemsPerFramework;\
         _GenerateProjectRestoreGraphPerFramework;AssignProjectConfiguration\"><ItemGroup>\
         <ProjectReference Include=\"../Lib/Lib.fsproj\" SetConfiguration=\"Configuration=Release\" />\
         </ItemGroup></Target>",
        "",
    ),
];

/// Files that a row of [`OTHER_BUILDS`] has besides or instead of the usual
/// ones: the row's name, the file, and its text.
const MORE_FILES: &[(&str, &str, &str)] = &[
    (
        "a property written only before the SDK picks a configuration",
        "App/Directory.Build.props",
        "<Project><PropertyGroup Condition=\"'$(Configuration)' == ''\">\
         <EnableDynamicPlatformResolution>true</EnableDynamicPlatformResolution></PropertyGroup></Project>",
    ),
    (
        "Mid names Lib twice, and only the first keeps it from App",
        "Mid/Mid.fsproj",
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework>\
         </PropertyGroup><ItemGroup><Compile Include=\"Code.fs\" />\
         <ProjectReference Include=\"../Lib/Lib.fsproj\" ExcludeAssets=\"compile\" />\
         <ProjectReference Include=\"../App/../Lib/Lib.fsproj\" /></ItemGroup></Project>",
    ),
];

/// Write App with `properties`, `references` and `tail` in `root`, where Lib
/// and Mid (which references Lib) are too.
fn write_other_build_fixture(
    root: &Path,
    (properties, references, tail, targets): (&str, &str, &str, &str),
) -> PathBuf {
    let sources = |name: &str, project: String| {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("create the project's directory");
        std::fs::write(
            dir.join("Code.fs"),
            format!("module {name}\n\nlet marker = 1\n"),
        )
        .expect("write the source");
        let path = dir.join(format!("{name}.fsproj"));
        std::fs::write(&path, project).expect("write the project");
        path
    };
    let project = |properties: &str, items: &str, tail: &str| {
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             <PropertyGroup>{properties}</PropertyGroup>\n\
             <ItemGroup><Compile Include=\"Code.fs\" />{items}</ItemGroup>\n{tail}\n</Project>\n"
        )
    };
    let lib = "<ProjectReference Include=\"../Lib/Lib.fsproj\"";
    sources(
        "Lib",
        project(
            "<TargetFrameworks>net8.0;net10.0</TargetFrameworks><Platforms>AnyCPU;x64</Platforms>",
            "",
            "",
        ),
    );
    let single = "<TargetFramework>net10.0</TargetFramework>";
    sources("Mid", project(single, &format!("{lib} />"), ""));
    if !targets.is_empty() {
        std::fs::create_dir_all(root.join("App")).expect("create App's directory");
        std::fs::write(
            root.join("App/Directory.Build.targets"),
            format!("<Project>{targets}</Project>"),
        )
        .expect("write App's targets");
    }
    sources(
        "App",
        project(
            &format!("{single}{properties}"),
            &references.replace("<LIB", lib),
            tail,
        ),
    )
}

/// In every row of [`OTHER_BUILDS`], a real build doesn't compile App against
/// the ordinary build of Lib. Lib's ordinary build is on disk too, as a user's
/// own build of Lib leaves it, and that's the one we'd read. So we must leave
/// Lib out and say that App's references are incomplete. The first row is
/// plain: there both sides have Lib's ordinary build.
#[test]
fn fsharp_references_asking_for_another_build_match_msbuild() {
    let root = fixture_root("fs-other-build");
    let prebuilt = root.join("prebuilt");
    write_other_build_fixture(&prebuilt, ("", "<LIB />", "", ""));
    build_entry(&prebuilt.join("Lib/Lib.fsproj"));
    let ordinary = "Lib/bin/Debug/net10.0/Lib.dll";

    let plain = ("plain", "", "<LIB />", "", "");
    let rows: Vec<_> = std::iter::once(&plain).chain(OTHER_BUILDS).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    let check = |at: usize| -> Result<(), String> {
        let &(name, properties, references, tail, targets) = rows[at];
        let dir = root.join(format!("row{at}"));
        let app = write_other_build_fixture(&dir, (properties, references, tail, targets));
        for (_, file, text) in MORE_FILES.iter().filter(|(row, ..)| *row == name) {
            std::fs::write(dir.join(file), text).expect("write the row's own file");
        }
        for file in ["Lib.dll", "Lib.pdb"] {
            let to = dir.join(ordinary).with_file_name(file);
            std::fs::create_dir_all(to.parent().unwrap()).expect("create Lib's output directory");
            std::fs::copy(prebuilt.join(ordinary).with_file_name(file), to)
                .expect("copy Lib's ordinary build");
        }
        let (theirs, ours) = both_references(&app);
        let lib_files = |side: &BTreeSet<Reference>| -> Vec<String> {
            side.iter()
                .map(ToString::to_string)
                .filter(|reference| reference.starts_with("Lib,"))
                .map(|reference| {
                    let (_, file) = reference.split_once(" at ").expect("a file");
                    Path::new(file)
                        .strip_prefix(crate::common::host_fs::canonicalize(&dir).expect("the row"))
                        .expect("Lib's output is in the row's directory")
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        };
        let (their_lib, our_lib) = (lib_files(&theirs), lib_files(&ours));
        let workspace = server_workspace();
        let graph = workspace.project_graph_with_producer_tfms(
            &app,
            &std::collections::BTreeMap::new(),
            &workspace.reads_begin(),
        );
        // Doubt about any project in the graph is doubt about App.
        let incomplete = (graph.nodes.iter())
            .any(|node| node.references_incomplete || node.references_uncertain);
        let is_plain = at == 0;
        if (their_lib == [ordinary]) != is_plain {
            return Err(format!("the build compiles against {their_lib:?}"));
        }
        let mut extra = only_in(&ours, &theirs);
        if properties.contains("SkipResolvePackageAssets") {
            // A known gap: this build has no packages either, and we still
            // list them. FSharp.Core is the only one here.
            let gap = extra.len() == 1 && extra[0].starts_with("FSharp.Core,");
            if !gap {
                return Err(format!("the gap in the packages has moved: {extra:?}"));
            }
            extra.clear();
        }
        if !extra.is_empty() {
            return Err(format!("the build has {their_lib:?}, and we add {extra:?}"));
        }
        if is_plain && (our_lib != their_lib || incomplete) {
            return Err(format!("we have {our_lib:?}, incomplete: {incomplete}"));
        }
        if !is_plain && !(our_lib.is_empty() && incomplete) {
            return Err(format!("we have {our_lib:?}, incomplete: {incomplete}"));
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    if at >= rows.len() {
                        break;
                    }
                    if let Err(why) = check(at) {
                        let row = format!("{}: {why}", rows[at].0);
                        failures.lock().expect("no row panics here").push(row);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().expect("no row panics here");
    assert!(failures.is_empty(), "{:#?}", failures);
}

/// The names and values that `borzoi_msbuild::reference_build` calls harmless
/// are: with all of them set, a real build uses the ordinary build of every
/// library, and we agree and call it exact.
///
/// Each metadatum on the list gets a library of its own, and App is built with
/// one value on all of them, then another. The properties are set all at once.
/// Two can't be: the SDK we have can't make a self-contained build without
/// downloading a runtime, and MSBuild reserves the names of its own.
#[test]
fn fsharp_harmless_metadata_and_properties_match_msbuild() {
    use borzoi_msbuild::reference_build::HARMLESS_METADATA;
    let root = fixture_root("fs-harmless");
    for name in HARMLESS_METADATA {
        write_fsproj(&root, &format!("Lib{name}"), &[]);
    }
    let properties = "<BuildInParallel>false</BuildInParallel>\
        <ContinueOnError>true</ContinueOnError>\
        <ErrorOnMissingProjectReference>true</ErrorOnMissingProjectReference>\
        <IsTestProject>true</IsTestProject>\
        <IsTestingPlatformApplication>true</IsTestingPlatformApplication>\
        <ValidateExecutableReferencesMatchSelfContained>false</ValidateExecutableReferencesMatchSelfContained>\
        <OutputType>Exe</OutputType>\
        <Platform>x64</Platform>\
        <PlatformLookupTable>AnyCPU=x64</PlatformLookupTable>\
        <UseDefaultPlatformLookupTables>false</UseDefaultPlatformLookupTables>\
        <DefaultToVcxPlatformMapping>AnyCPU=Win32</DefaultToVcxPlatformMapping>\
        <VcxToDefaultPlatformMapping>Win32=x86</VcxToDefaultPlatformMapping>\
        <OnlyReferenceAndBuildProjectsEnabledInSolutionConfiguration>false</OnlyReferenceAndBuildProjectsEnabledInSolutionConfiguration>\
        <AddSyntheticProjectReferencesForSolutionDependencies>true</AddSyntheticProjectReferencesForSolutionDependencies>\
        <CopyLocalRuntimeTargetAssets>false</CopyLocalRuntimeTargetAssets>\
        <DisableLockFileFrameworks>true</DisableLockFileFrameworks>\
        <DisablePackageAssetsCache>true</DisablePackageAssetsCache>\
        <DisableTransitiveFrameworkReferences>true</DisableTransitiveFrameworkReferences>\
        <EmitAssetsLogMessages>false</EmitAssetsLogMessages>\
        <EnsureNETCoreAppRuntime>false</EnsureNETCoreAppRuntime>\
        <EnsureRuntimePackageDependencies>false</EnsureRuntimePackageDependencies>\
        <MarkPackageReferencesAsExternallyResolved>false</MarkPackageReferencesAsExternallyResolved>\
        <SatelliteResourceLanguages>en</SatelliteResourceLanguages>\
        <VerifyMatchingImplicitPackageVersion>false</VerifyMatchingImplicitPackageVersion>";
    let mut failures = Vec::new();
    // Nothing is left to build after the first, so the second also shows that
    // `BuildProjectReferences` doesn't matter.
    for (value, more) in [
        ("true", ""),
        (
            "false",
            "<BuildProjectReferences>false</BuildProjectReferences>",
        ),
    ] {
        let references: String = HARMLESS_METADATA
            .iter()
            .map(|name| {
                let value = match *name {
                    // MSBuild wants an identifier here.
                    "Project" => "{11111111-1111-1111-1111-111111111111}",
                    _ => value,
                };
                format!("<ProjectReference Include=\"../Lib{name}/Lib{name}.fsproj\" {name}=\"{value}\" />\n")
            })
            .collect();
        let label = format!("App{value}");
        let dir = root.join(&label);
        std::fs::create_dir_all(&dir).expect("create App's directory");
        std::fs::write(
            dir.join("App.fsproj"),
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>\
                 <TargetFramework>net10.0</TargetFramework>{properties}{more}</PropertyGroup>\n\
                 <ItemGroup><Compile Include=\"App.fs\" />\n{references}</ItemGroup></Project>\n"
            ),
        )
        .expect("write App.fsproj");
        std::fs::write(
            dir.join("App.fs"),
            "module App\n\n[<EntryPoint>]\nlet main _ = 0\n",
        )
        .expect("write App.fs");
        let app = dir.join("App.fsproj");
        let (theirs, ours) = both_references(&app);
        for name in HARMLESS_METADATA {
            let lib = format!("Lib{name}");
            if !names(&theirs).contains(lib.as_str()) {
                failures.push(format!(
                    "{name}=\"{value}\": the build doesn't use the library"
                ));
            }
        }
        if let Err(divergence) = compare_references(&theirs, &ours) {
            failures.push(format!("{value}: {divergence}"));
        }
        let workspace = server_workspace();
        let graph = workspace.project_graph_with_producer_tfms(
            &app,
            &std::collections::BTreeMap::new(),
            &workspace.reads_begin(),
        );
        if graph.nodes[0].references_incomplete || graph.nodes[0].references_uncertain {
            failures.push(format!("{value}: we call App's references incomplete"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A project file that is a symlink is built as it is spelt: MSBuild's
/// `$(MSBuildProjectDirectory)` is the link's directory, so `ws/R/R.fsproj`,
/// a link to `vault/Q/Q.fsproj`, compiles the sources beside the link and
/// writes `R.dll` under `ws/R/bin`. Our locator looks there too, never under
/// the link target's `vault/Q/bin`.
#[cfg(unix)]
#[test]
fn fsharp_symlinked_project_file_matches_msbuild() {
    let root = fixture_root("fs-symlinked-fsproj");
    let target = write_fsproj(&root.join("vault"), "Q", &[]);
    let link_dir = root.join("ws/R");
    std::fs::create_dir_all(&link_dir).expect("mkdir ws/R");
    std::os::unix::fs::symlink(&target, link_dir.join("R.fsproj")).expect("link R.fsproj");
    std::fs::write(link_dir.join("Q.fs"), "module Q\n\nlet marker = 1\n").expect("write Q.fs");
    let app = write_fsproj(&root.join("ws"), "App", &["../R/R.fsproj"]);
    assert_reference_sets_match(&app, &["R"]);
}

/// An `ExcludeAssets="compile"` project reference keeps the referenced
/// project's **own** output on `ReferencePath` (the build adds direct
/// `<ProjectReference>` outputs itself; the asset exclusion filters what
/// flows *through* the reference) while excluding the target's transitive
/// closure. Both sides must agree: `Mid` present, `Deep` absent.
#[test]
fn fsharp_exclude_assets_compile_keeps_direct_output_matches_msbuild() {
    let root = fixture_root("fs-excl-compile");
    write_fsproj(&root, "Deep", &[]);
    write_fsproj(&root, "Mid", &["../Deep/Deep.fsproj"]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../Mid/Mid.fsproj\" ExcludeAssets=\"compile\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let ours = matching_references(&app);
    let ours = names(&ours);
    assert!(
        ours.contains("Mid"),
        "the excluded ref's own output must still be a compile reference"
    );
    assert!(
        !ours.contains("Deep"),
        "nothing flows through an ExcludeAssets=compile reference"
    );
}

/// `PrivateAssets="all"` on a **transitive** project reference: `Mid`
/// compiles against `Deep`, but nothing of `Deep` flows to `App` — following
/// the edge anyway would *fabricate* a reference the real build omits (the
/// worse divergence direction). Both sides must agree: `Mid` in, `Deep` out.
#[test]
fn fsharp_transitive_private_assets_matches_msbuild() {
    let root = fixture_root("fs-private-assets");
    write_fsproj(&root, "Deep", &[]);
    let mid_dir = root.join("Mid");
    std::fs::create_dir_all(&mid_dir).expect("mkdir Mid");
    std::fs::write(
        mid_dir.join("Mid.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"Mid.fs\" />\n\
         \x20   <ProjectReference Include=\"../Deep/Deep.fsproj\" PrivateAssets=\"all\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write Mid.fsproj");
    std::fs::write(mid_dir.join("Mid.fs"), "module Mid\n\nlet marker = 1\n").expect("write Mid.fs");
    let app = write_fsproj(&root, "App", &["../Mid/Mid.fsproj"]);
    let ours = matching_references(&app);
    let ours = names(&ours);
    assert!(ours.contains("Mid"), "the direct ref must resolve");
    assert!(
        !ours.contains("Deep"),
        "a privately-referenced transitive project must not be fabricated"
    );
}

/// A `<ProjectReference Update>` writing `ReferenceOutputAssembly=false`
/// after the `Include`: MSBuild strips the reference; our evaluator doesn't
/// model item mutation, so it must refuse the un-mutated list (empty edge
/// set) rather than fold `Mid.dll` from it — both sides agree `Mid` is
/// absent.
#[test]
fn fsharp_project_reference_update_matches_msbuild() {
    let root = fixture_root("fs-ref-update");
    write_fsproj(&root, "Mid", &[]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../Mid/Mid.fsproj\" />\n\
         \x20   <ProjectReference Update=\"../Mid/Mid.fsproj\" ReferenceOutputAssembly=\"false\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let ours = matching_references(&app);
    let ours = names(&ours);
    assert!(
        !ours.contains("Mid"),
        "an Update-disabled project reference must not be fabricated"
    );
}

/// `BuildReference="false"` and `Targets="Clean"` remove the target from
/// `ReferencePath` even with its DLL prebuilt (probed, dotnet 10). We don't
/// model either; the capture surfaces them as unmodelled significant
/// metadata and the walk drops the edge — both sides agree `Mid` is absent.
#[test]
fn fsharp_build_suppressing_reference_metadata_matches_msbuild() {
    for (label, metadata) in [
        ("fs-ref-buildref", "BuildReference=\"false\""),
        ("fs-ref-targets-clean", "Targets=\"Clean\""),
    ] {
        let root = fixture_root(label);
        let mid = write_fsproj(&root, "Mid", &[]);
        build_entry(&mid);
        let dir = root.join("App");
        std::fs::create_dir_all(&dir).expect("mkdir App");
        std::fs::write(
            dir.join("App.fsproj"),
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
                 \x20 <PropertyGroup>\n\
                 \x20   <TargetFramework>net10.0</TargetFramework>\n\
                 \x20 </PropertyGroup>\n\
                 \x20 <ItemGroup>\n\
                 \x20   <Compile Include=\"App.fs\" />\n\
                 \x20   <ProjectReference Include=\"../Mid/Mid.fsproj\" {metadata} />\n\
                 \x20 </ItemGroup>\n\
                 </Project>\n"
            ),
        )
        .expect("write App.fsproj");
        std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
        let app = dir.join("App.fsproj");
        let ours = matching_references(&app);
        let ours = names(&ours);
        assert!(
            !ours.contains("Mid"),
            "{metadata}: a build-suppressed reference must not be fabricated"
        );
    }
}

/// An **explicitly empty** `IncludeAssets=""` on a project reference is the
/// same as absent — the default (everything flows), NOT an empty allow-list
/// (probed, dotnet 10: the transitive Leaf still lands on `ReferencePath`).
/// Pins the `Known(None)` collapse of unset/empty/cleared in
/// `compile_edge_kind`: both sides must agree Mid AND Leaf are referenced.
#[test]
fn fsharp_empty_include_assets_matches_msbuild() {
    let root = fixture_root("fs-ref-empty-include-assets");
    write_fsproj(&root, "Leaf", &[]);
    write_fsproj(&root, "Mid", &["../Leaf/Leaf.fsproj"]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../Mid/Mid.fsproj\" IncludeAssets=\"\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let ours = matching_references(&app);
    let ours = names(&ours);
    assert!(
        ours.contains("Mid") && ours.contains("Leaf"),
        "an explicitly empty IncludeAssets is the default, not an empty allow-list"
    );
}

/// An `<ItemDefinitionGroup>` default of `ReferenceOutputAssembly=false`:
/// MSBuild applies item-definition defaults to every `<ProjectReference>`
/// (pass 2 precedes pass 3) and strips the reference. We don't thread
/// defaults into captured items, so the evaluator must mark the list
/// uncertain and the walk must refuse it rather than fold `Mid.dll` — both
/// sides agree `Mid` is absent.
#[test]
fn fsharp_item_definition_default_matches_msbuild() {
    let root = fixture_root("fs-ref-item-definition");
    write_fsproj(&root, "Mid", &[]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemDefinitionGroup>\n\
         \x20   <ProjectReference>\n\
         \x20     <ReferenceOutputAssembly>false</ReferenceOutputAssembly>\n\
         \x20   </ProjectReference>\n\
         \x20 </ItemDefinitionGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../Mid/Mid.fsproj\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let ours = matching_references(&app);
    let ours = names(&ours);
    assert!(
        !ours.contains("Mid"),
        "an item-definition-disabled project reference must not be fabricated"
    );
}

/// A `<ProjectReference Update>` writing `ReferenceOutputAssembly=false`
/// inside an `<ItemGroup>` whose `Condition` is an equality whose case
/// folding is outside ASCII — legal MSBuild (true in the real build, without
/// throwing), outside what we model. MSBuild executes the update and strips
/// the reference; we skip the whole group, so the evaluator must distrust the
/// un-mutated Include rather than fold `Mid.dll` from it — both sides agree
/// `Mid` is absent.
#[test]
fn fsharp_condition_gated_reference_update_matches_msbuild() {
    let root = fixture_root("fs-ref-gated-update");
    write_fsproj(&root, "Mid", &[]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../Mid/Mid.fsproj\" />\n\
         \x20 </ItemGroup>\n\
         \x20 <ItemGroup Condition=\"'É' == 'é'\">\n\
         \x20   <ProjectReference Update=\"../Mid/Mid.fsproj\" ReferenceOutputAssembly=\"false\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let ours = matching_references(&app);
    let ours = names(&ours);
    assert!(
        !ours.contains("Mid"),
        "an update hidden behind an unsupported group condition must not be fabricated"
    );
}

/// A **restored, built** multi-targeted F# producer: producer-TFM recovery
/// seeds the graph walk and the output locator with NuGet's selection, so the
/// multi-TFM machinery (seeded walk + TFM-matched locate) composes to a set
/// that matches MSBuild exactly.
#[test]
fn fsharp_multi_target_ref_matches_msbuild() {
    let root = fixture_root("fs-multitfm");
    let dir = root.join("MultiLib");
    std::fs::create_dir_all(&dir).expect("mkdir MultiLib");
    std::fs::write(
        dir.join("MultiLib.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFrameworks>net10.0;net8.0</TargetFrameworks>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"MultiLib.fs\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write MultiLib.fsproj");
    std::fs::write(
        dir.join("MultiLib.fs"),
        "module MultiLib\n\nlet marker = 1\n",
    )
    .expect("write MultiLib.fs");
    let app = write_fsproj(&root, "App", &["../MultiLib/MultiLib.fsproj"]);
    assert_reference_sets_match(&app, &["MultiLib"]);
}

/// A multi-targeted F# producer whose two outputs are two versions of one
/// simple name: `MultiLib` 8.0.0.0 for `net8.0`, 10.0.0.0 for `net10.0`.
/// Both are built and both are in reach of the locator, which must take the
/// variant NuGet selected for the `net10.0` entry, as MSBuild does; the other
/// one has the right name and the wrong identity. The producer is built on its own first, as a developer
/// building the solution would, so both variants are on disk.
#[test]
fn fsharp_multi_target_ref_version_matches_msbuild() {
    let root = fixture_root("fs-multitfm-version");
    let dir = root.join("MultiLib");
    std::fs::create_dir_all(&dir).expect("mkdir MultiLib");
    std::fs::write(
        dir.join("MultiLib.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFrameworks>net10.0;net8.0</TargetFrameworks>\n\
         \x20   <Version Condition=\"'$(TargetFramework)' == 'net8.0'\">8.0.0</Version>\n\
         \x20   <Version Condition=\"'$(TargetFramework)' == 'net10.0'\">10.0.0</Version>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"MultiLib.fs\" />\n\
         \x20 </ItemGroup>\n\
         </Project>\n",
    )
    .expect("write MultiLib.fsproj");
    std::fs::write(
        dir.join("MultiLib.fs"),
        "module MultiLib\n\nlet marker = 1\n",
    )
    .expect("write MultiLib.fs");
    // The entry's build builds only the variant it references; building the
    // producer itself puts both on disk.
    build_entry(&dir.join("MultiLib.fsproj"));
    let app = write_fsproj(&root, "App", &["../MultiLib/MultiLib.fsproj"]);
    let ours = assert_reference_sets_match(&app, &["MultiLib"]);
    let multi_lib: Vec<String> = ours
        .iter()
        .filter(|r| r.identity.name == "MultiLib")
        .map(|r| r.identity.to_string())
        .collect();
    assert_eq!(
        multi_lib,
        ["MultiLib, Version=10.0.0.0, Culture=neutral, PublicKeyToken=null"],
        "the net10.0 entry references the net10.0 output"
    );
    // Both variants must be on disk, or the choice was never offered.
    for tfm in ["net8.0", "net10.0"] {
        let output = dir.join(format!("bin/Debug/{tfm}/MultiLib.dll"));
        assert!(
            crate::common::host_fs::metadata(&output).is_ok_and(|m| m.is_file()),
            "the {tfm} output must be built for the choice to be made: {}",
            output.display()
        );
    }
}

/// Two F# producers with one `AssemblyName`, `Shared`, at versions 1.0.0.0
/// and 2.0.0.0, both referenced by the entry. MSBuild cannot resolve the
/// conflict (MSB3243) and keeps both on `ReferencePath`; our composed list
/// must hold both too. Which one the compiler resolves through is the env
/// build's unification, a later stage than either list (module docs).
#[test]
fn fsharp_same_name_conflict_keeps_both_sides_matches_msbuild() {
    let root = fixture_root("fs-same-name");
    for (project, version) in [("SharedV1", "1.0.0"), ("SharedV2", "2.0.0")] {
        write_fsproj_ext(
            &root,
            project,
            &[],
            &format!("    <AssemblyName>Shared</AssemblyName>\n    <Version>{version}</Version>\n"),
        );
    }
    let app = write_fsproj(
        &root,
        "App",
        &["../SharedV1/SharedV1.fsproj", "../SharedV2/SharedV2.fsproj"],
    );
    let ours = assert_reference_sets_match(&app, &["Shared"]);
    let shared: Vec<String> = ours
        .iter()
        .filter(|r| r.identity.name == "Shared")
        .map(|r| r.identity.to_string())
        .collect();
    assert_eq!(
        shared,
        [
            "Shared, Version=1.0.0.0, Culture=neutral, PublicKeyToken=null",
            "Shared, Version=2.0.0.0, Culture=neutral, PublicKeyToken=null",
        ],
        "both sides of the conflict are references"
    );
}

/// **Pinned known gap**: an F# project referenced *by a C# project* breaks
/// that whole C# subtree out of our set. Two residuals compose here, both
/// under-resolutions (D5), neither fabrication:
///
/// - `CsMid` (pre-existing 3.3b limitation, unchanged by graph-sourced
///   edges — the sidecar drive's inputs are identical either way): the
///   sidecar pre-opens a Roslyn workspace for every project in the
///   closure-TFM map, and `MSBuildWorkspace` cannot load an `.fsproj` (no F#
///   language service), so the *boundary project's own* metadata build fails
///   and the ref is skipped.
/// - `FsLeaf` (graph-sourced edges): the parsed graph treats `.csproj` as a
///   terminal boundary (plan E3), so an F# project behind it is invisible to
///   the F# output-DLL fold. (Pre-graph, the flattened assets closure
///   happened to surface it.) MSBuild, by contrast, makes both transitive
///   `ReferencePath` items.
///
/// Closing this lives in the sidecar: skip (or metadata-reference) non-C#
/// closure members instead of hard-failing, and report them to the caller so
/// the F# locator can fold their outputs. When that lands, this flips to a
/// plain [`assert_reference_sets_match`].
#[test]
fn fsharp_behind_csharp_boundary_is_a_pinned_gap() {
    let root = fixture_root("fs-behind-cs");
    write_fsproj(&root, "FsLeaf", &[]);
    write_csproj(&root, "CsMid", &["../FsLeaf/FsLeaf.fsproj"]);
    let app = write_fsproj(&root, "App", &["../CsMid/CsMid.csproj"]);
    let (theirs, ours) = both_references(&app);
    let missing: Vec<&Reference> = theirs.difference(&ours).collect();
    let extra = only_in(&ours, &theirs);
    assert_eq!(
        identities(&missing),
        [
            "CsMid, Version=1.0.0.0, Culture=neutral, PublicKeyToken=null",
            "FsLeaf, Version=1.0.0.0, Culture=neutral, PublicKeyToken=null",
        ],
        "the C#-boundary gap should under-resolve exactly the F# leaf and the \
         C# project referencing it — a different missing set means a residual \
         moved"
    );
    assert!(
        extra.is_empty(),
        "the gap must stay an *under*-resolution; ours-only references would be \
         fabrication: {extra:?}"
    );
}

/// An F# ref overriding `<AssemblyName>` (formerly the pinned 3.3a gap): the
/// locator resolves the producer's *evaluated* output assembly name from the
/// entry's assets file (NuGet records it as the project-kind entry's `compile`
/// asset, `bin/placeholder/<AssemblyName>.dll`), so the renamed output must
/// resolve like any other F# reference.
#[test]
fn fsharp_assembly_name_override_matches_msbuild() {
    let root = fixture_root("fs-asmname");
    write_fsproj_ext(
        &root,
        "FsLib",
        &[],
        "    <AssemblyName>RenamedFs</AssemblyName>\n",
    );
    let app = write_fsproj(&root, "App", &["../FsLib/FsLib.fsproj"]);
    assert_reference_sets_match(&app, &["RenamedFs"]);
}

/// `TargetName` (not `AssemblyName`) names the output file — MSBuild writes
/// `$(TargetName)$(TargetExt)` and `TargetName` merely *defaults* to
/// `AssemblyName` (probed, dotnet 10.0.301: `AssemblyName=Identity` +
/// `TargetName=FsFileName` builds `FsFileName.dll`, and fsc stamps the
/// manifest identity from the output path too — the built DLL's assembly
/// name is `FsFileName`, matching MSBuild's `FusionName` for the item).
/// NuGet's assets meanwhile record `bin/placeholder/Identity.dll`
/// (probed), so locating by the assets-recovered name would miss — only
/// the graph node's evaluated `target_name` finds the real file.
#[test]
fn fsharp_target_name_override_matches_msbuild() {
    let root = fixture_root("fs-targetname");
    write_fsproj_ext(
        &root,
        "FsLib",
        &[],
        "    <AssemblyName>Identity</AssemblyName>\n    <TargetName>FsFileName</TargetName>\n",
    );
    let app = write_fsproj(&root, "App", &["../FsLib/FsLib.fsproj"]);
    assert_reference_sets_match(&app, &["FsFileName"]);
}

/// The comparison sees files, for each kind compared by file: App's list
/// with one DLL swapped for a byte-identical copy elsewhere names the same
/// identities as MSBuild's, and must still diverge, naming both paths. The
/// DLLs swapped are Lib's output (MSBuild references the build's own
/// `bin/Debug/net10.0/Lib.dll`), the framework pack's `System.Runtime.dll`
/// and the FSharp.Core package's DLL.
#[test]
fn a_copy_of_the_right_assembly_elsewhere_diverges() {
    let root = fixture_root("fs-copied-output");
    write_fsproj(&root, "Lib", &[]);
    let app = write_fsproj(&root, "App", &["../Lib/Lib.fsproj"]);
    let theirs = build_and_msbuild_references(&app);
    let dlls = our_reference_dlls(&app);
    compare_references(&theirs, &our_references(&dlls))
        .unwrap_or_else(|d| panic!("the unplanted list must match MSBuild's\n{d}"));

    for name in ["Lib.dll", "System.Runtime.dll", "FSharp.Core.dll"] {
        let named: Vec<&PathBuf> = dlls
            .iter()
            .filter(|d| d.file_name().is_some_and(|f| f == name))
            .collect();
        assert_eq!(named.len(), 1, "our list names one {name}: {named:?}");
        let original = crate::common::host_fs::canonicalize(named[0])
            .unwrap_or_else(|e| panic!("canonicalise {}: {e}", named[0].display()));
        let copy = root.join("elsewhere").join(name);
        std::fs::create_dir_all(copy.parent().unwrap()).expect("mkdir elsewhere");
        std::fs::write(
            &copy,
            crate::common::host_fs::read(&original).expect("read the original"),
        )
        .expect("write the copy");
        let planted: Vec<PathBuf> = dlls
            .iter()
            .map(|dll| {
                if dll.file_name().is_some_and(|f| f == name) {
                    copy.clone()
                } else {
                    dll.clone()
                }
            })
            .collect();
        let divergence = compare_references(&theirs, &our_references(&planted))
            .expect_err("a copy elsewhere is not the file MSBuild references");
        let copy = crate::common::host_fs::canonicalize(&copy).expect("canonicalise the copy");
        for path in [&original, &copy] {
            assert!(
                divergence.contains(&path.display().to_string()),
                "swapping {name}, the divergence names {}:\n{divergence}",
                path.display()
            );
        }
    }
}

/// A public key alone, as a `.snk` file holds it: the 12-byte
/// `PublicKeyBlob` header, then a 1024-bit RSA `PUBLICKEYBLOB`. `PublicSign`
/// needs no private key.
const PUBLIC_KEY_HEX: &str = "\
    002400000480000094000000060200000024000052534131000400000100010025e9d43e6cf6\
    6856633bea3dc18c913ed32a0cb57f25e8a0dfab1734de1614740e86697f41f393dfddb306bf\
    4a3d389a2f20dbe2bf657f8df52500b637334cbb09e7d4c54a0de86780e7b88d4c5a61ffd528\
    8ab50eac0e7f9ab0b1a003d1571e7d405a246cbb1cd0a29ae7cddf8cb1e5f761f2f3ed5992f5\
    1cd6bef1137b96b1";

/// Write [`PUBLIC_KEY_HEX`] to `<root>/public.snk`.
fn write_public_key(root: &Path) -> PathBuf {
    let hex = PUBLIC_KEY_HEX.as_bytes();
    let bytes: Vec<u8> = hex
        .chunks(2)
        .map(|pair| {
            u8::from_str_radix(std::str::from_utf8(pair).expect("ASCII hex"), 16)
                .expect("hex digit pair")
        })
        .collect();
    let key = root.join("public.snk");
    std::fs::write(&key, bytes).expect("write public.snk");
    key
}

/// A public-signed F# producer and a public-signed C# producer, both with one
/// key: MSBuild references each with that key's token, and so must we, the
/// C# one through the sidecar's metadata DLL.
#[test]
fn public_signed_producers_match_msbuild() {
    let root = fixture_root("public-signed");
    let key = write_public_key(&root);
    let signing = format!(
        "    <SignAssembly>true</SignAssembly>\n    <PublicSign>true</PublicSign>\n    \
         <AssemblyOriginatorKeyFile>{}</AssemblyOriginatorKeyFile>\n",
        key.display()
    );
    write_fsproj_ext(&root, "FsSigned", &[], &signing);
    write_csproj_ext(&root, "CsSigned", &[], &signing);
    let app = write_fsproj(
        &root,
        "App",
        &["../FsSigned/FsSigned.fsproj", "../CsSigned/CsSigned.csproj"],
    );
    let ours = assert_reference_sets_match(&app, &["FsSigned", "CsSigned"]);
    let tokens: Vec<Option<[u8; 8]>> = ["FsSigned", "CsSigned"]
        .iter()
        .map(|name| {
            let signed: Vec<&Reference> =
                ours.iter().filter(|r| r.identity.name == *name).collect();
            assert_eq!(signed.len(), 1, "{name} is referenced once: {signed:?}");
            signed[0].identity.public_key_token
        })
        .collect();
    assert!(
        tokens[0].is_some() && tokens[0] == tokens[1],
        "both producers carry the key's token: {tokens:?}"
    );
}

/// A target that runs before restore's graph targets and rewrites a
/// reference's metadata changes what NuGet's restore reads. Here one sets
/// `ReferenceOutputAssembly="false"` before
/// `_GenerateProjectRestoreGraphPerFramework`, so the restore graph lacks Lib
/// and Deep doesn't flow, while the build references Lib's output. We don't run
/// the target, but we see that it changes the project's references, so we leave
/// them out and say that the list is incomplete.
///
/// The same target in Lib would still mislead us about App: what flows
/// through a reference is wrong wherever restore reads another project
/// differently from the build (#2138).
#[test]
fn a_restore_time_target_rewriting_a_reference_leaves_the_references_out() {
    let root = fixture_root("restore-time-target");
    write_fsproj(&root, "Deep", &[]);
    write_fsproj(&root, "Lib", &["../Deep/Deep.fsproj"]);
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    std::fs::write(
        dir.join("App.fsproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
         \x20 <PropertyGroup>\n\
         \x20   <TargetFramework>net10.0</TargetFramework>\n\
         \x20 </PropertyGroup>\n\
         \x20 <ItemGroup>\n\
         \x20   <Compile Include=\"App.fs\" />\n\
         \x20   <ProjectReference Include=\"../Lib/Lib.fsproj\" />\n\
         \x20 </ItemGroup>\n\
         \x20 <Target Name=\"RewriteForRestore\" BeforeTargets=\"_GenerateProjectRestoreGraphPerFramework\">\n\
         \x20   <ItemGroup>\n\
         \x20     <ProjectReference Update=\"@(ProjectReference)\" ReferenceOutputAssembly=\"false\" />\n\
         \x20   </ItemGroup>\n\
         \x20 </Target>\n\
         </Project>\n",
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let app = dir.join("App.fsproj");
    let (theirs, ours) = both_references(&app);
    let their_names = names(&theirs);
    assert!(
        their_names.contains("Lib") && !their_names.contains("Deep"),
        "{their_names:?}"
    );
    let extra = only_in(&ours, &theirs);
    assert!(extra.is_empty(), "ours-only (we fabricate): {extra:#?}");
    let missing = only_in(&theirs, &ours);
    assert!(
        missing.len() == 1 && missing[0].starts_with("Lib,"),
        "msbuild-only should be Lib alone: {missing:#?}"
    );
    let workspace = server_workspace();
    let graph = workspace.project_graph_with_producer_tfms(
        &app,
        &std::collections::BTreeMap::new(),
        &workspace.reads_begin(),
    );
    assert!(
        graph.nodes[0].references_incomplete,
        "the entry's env leaves Lib out, so it is marked incomplete"
    );
}

/// One `<ProjectReference>` shape of [`edge_grid_matches_msbuild`]: its
/// metadata as written (attribute text, so `%25` is an escaped `%`), and the
/// kind of project it names.
#[derive(Debug, Clone, Copy)]
struct GridCell {
    reference_output_assembly: Option<&'static str>,
    /// Child elements written inside the reference (a metadatum under a
    /// condition, which an attribute cannot carry).
    children: &'static str,
    metadata: &'static [(&'static str, &'static str)],
    output_item_type: Option<&'static str>,
    csharp: bool,
}

impl GridCell {
    /// The cell's attributes, as written on its `<ProjectReference>`.
    fn attributes(&self) -> String {
        let mut out = String::new();
        if let Some(v) = self.reference_output_assembly {
            out.push_str(&format!(" ReferenceOutputAssembly=\"{v}\""));
        }
        for (name, value) in self.metadata {
            out.push_str(&format!(" {name}=\"{value}\""));
        }
        if let Some(v) = self.output_item_type {
            out.push_str(&format!(" OutputItemType=\"{v}\""));
        }
        out
    }
}

/// `ReferenceOutputAssembly` as the grid writes it: absent, the vocabulary
/// the common targets and NuGet's restore read apart (`on`, `" true "`), and
/// a residual escape (`%2574rue` evaluates to `%74rue`, which the restore
/// decodes again).
const GRID_REFERENCE_OUTPUT_ASSEMBLY: [Option<&str>; 6] = [
    None,
    Some("true"),
    Some("false"),
    Some("on"),
    Some(" true "),
    Some("%2574rue"),
];

/// The other metadata the grid writes: NuGet's asset filters (each as a
/// plain value, an empty list, and a residual escape the restore decodes
/// again), and `BuildReference`, which borzoi does not model.
const GRID_METADATA: [&[(&str, &str)]; 10] = [
    &[],
    &[("IncludeAssets", ";")],
    &[("IncludeAssets", "runtime")],
    &[("IncludeAssets", "co%256dpile")],
    &[("ExcludeAssets", "compile")],
    &[("ExcludeAssets", "co%256dpile")],
    &[("PrivateAssets", "all")],
    &[("PrivateAssets", "co%256dpile")],
    &[("IncludeAssets", ";"), ("ExcludeAssets", "co%256dpile")],
    &[("BuildReference", "false")],
];

/// `OutputItemType` as the grid writes it: absent, one that feeds
/// `ResolveAssemblyReference`, and the item types a project copies or embeds
/// another's output by.
const GRID_OUTPUT_ITEM_TYPE: [Option<&str>; 5] = [
    None,
    Some("Reference"),
    Some("Content"),
    Some("None"),
    Some("EmbeddedResource"),
];

/// `ReferenceOutputAssembly="on"` written only where restore does not
/// evaluate it, under each global restore sets: the build reads `on`, NuGet's
/// restore the default.
const GRID_RESTORE_ONLY: [&str; 2] = [
    "<ReferenceOutputAssembly Condition=\"'$(ExcludeRestorePackageImports)' != 'true'\">on</ReferenceOutputAssembly>",
    "<ReferenceOutputAssembly Condition=\"'$(MSBuildIsRestoring)' != 'true'\">on</ReferenceOutputAssembly>",
];

/// Every grid cell: each `ReferenceOutputAssembly`, crossed with each other
/// metadata row, each `OutputItemType`, and an F# or C# target; and each
/// restore-only `ReferenceOutputAssembly`, otherwise plain.
fn grid_cells() -> Vec<GridCell> {
    let mut cells = Vec::new();
    for csharp in [false, true] {
        for reference_output_assembly in GRID_REFERENCE_OUTPUT_ASSEMBLY {
            for metadata in GRID_METADATA {
                for output_item_type in GRID_OUTPUT_ITEM_TYPE {
                    cells.push(GridCell {
                        reference_output_assembly,
                        children: "",
                        metadata,
                        output_item_type,
                        csharp,
                    });
                }
            }
        }
        for children in GRID_RESTORE_ONLY {
            cells.push(GridCell {
                reference_output_assembly: None,
                children,
                metadata: &[],
                output_item_type: None,
                csharp,
            });
        }
    }
    cells
}

/// What reaches the entry's `ReferencePath` through one grid cell: the
/// cell's own target, and the project the target references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GridReach {
    target: bool,
    deep: bool,
}

impl GridReach {
    /// Whether everything `self` folds the build references too.
    fn within(self, build: GridReach) -> bool {
        (!self.target || build.target) && (!self.deep || build.deep)
    }
}

/// What reaches the entry's env through `target`: the target node, and the
/// project it references, `deep`, as the compile-closure graph the env is
/// folded from holds them (a C# node stands for its whole subtree, which the
/// sidecar expands).
fn graph_reach(
    graph: &borzoi::project_graph::ProjectGraph,
    target: &Path,
    deep: &Path,
) -> GridReach {
    use borzoi::project_graph::ProjectKind;
    let node = graph.nodes.iter().find(|n| n.path == target);
    GridReach {
        target: node.is_some(),
        deep: node.is_some_and(|n| n.kind == ProjectKind::CSharp)
            || graph.nodes.iter().any(|n| n.path == deep),
    }
}

/// The compile-closure edge a graph node follows to `target`, if any.
fn grid_edge(
    graph: &borzoi::project_graph::ProjectGraph,
    from: &Path,
    target: &Path,
) -> Option<borzoi::project_graph::EdgeKind> {
    let node = graph
        .nodes
        .iter()
        .find(|n| n.path == from)
        .unwrap_or_else(|| panic!("{} is not in the graph", from.display()));
    assert!(
        !node.references_uncertain,
        "{}'s reference list is withheld, so the grid would grade nothing",
        from.display()
    );
    node.references
        .iter()
        .find(|e| e.target == target)
        .map(|e| e.kind)
}

/// The file stems of the references `project`'s evaluation calls inexact,
/// read as an entry's or not as `is_entry` says.
fn grid_inexact(
    workspace: &mut borzoi::workspace::Workspace,
    project: &Path,
    is_entry: bool,
) -> BTreeSet<String> {
    workspace
        .project_evaluation(project)
        .inexact_references(is_entry)
        .into_iter()
        .map(|item| {
            item.include
                .file_stem()
                .expect("a reference names a file")
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// Where a grid cell is graded: on the entry's own edge, one step in, or
/// both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GridPositions {
    Entry,
    Transitive,
    Both,
}

impl GridPositions {
    fn includes(self, is_entry: bool) -> bool {
        match self {
            GridPositions::Entry => is_entry,
            GridPositions::Transitive => !is_entry,
            GridPositions::Both => true,
        }
    }
}

/// Builds the grid of `graded_cells` under one fixture root and holds each
/// cell, in the positions it is graded in, to the real build: an F# or a C#
/// project `L<n>` that references a project `D<n>` of its own, referenced
/// by `Entry` (on the entry's own edge) or by `Mid`, which `Transitive`
/// references plainly (one step in). One real build of each entry gives its
/// `ReferencePath`, and each cell is held to whether `L<n>` and `D<n>` are on
/// it:
///
/// - what the env folds through a cell is never more than the build
///   references through it;
/// - where the classifier calls a cell's contribution exact, it is exactly
///   what the build references through it.
///
/// A decline is always allowed; the run prints how many cells decline, and
/// how many of those the build would have let it answer.
fn run_edge_grid(label: &str, graded_cells: &[(GridCell, GridPositions)]) {
    let root = fixture_root(label);
    let cells: Vec<GridCell> = graded_cells.iter().map(|(cell, _)| *cell).collect();
    let graded_in = |n: usize, is_entry: bool| graded_cells[n].1.includes(is_entry);
    let projects: Vec<(String, String)> = (0..cells.len())
        .map(|n| (format!("L{n:03}"), format!("D{n:03}")))
        .collect();
    for (cell, (lib, deep)) in cells.iter().zip(&projects) {
        write_csproj(&root, deep, &[]);
        let deep_ref = format!("../{deep}/{deep}.csproj");
        if cell.csharp {
            write_csproj(&root, lib, &[&deep_ref]);
        } else {
            write_fsproj(&root, lib, &[&deep_ref]);
        }
    }
    let lib_path = |n: usize| {
        let (lib, _) = &projects[n];
        let ext = if cells[n].csharp { "csproj" } else { "fsproj" };
        root.join(lib).join(format!("{lib}.{ext}"))
    };
    let references_xml = |is_entry: bool| -> String {
        (0..cells.len())
        .filter(|&n| graded_in(n, is_entry))
        .map(|n| {
            let (lib, _) = &projects[n];
            let ext = if cells[n].csharp { "csproj" } else { "fsproj" };
            if cells[n].children.is_empty() {
                format!(
                    "    <ProjectReference Include=\"../{lib}/{lib}.{ext}\"{} />\n",
                    cells[n].attributes()
                )
            } else {
                format!(
                    "    <ProjectReference Include=\"../{lib}/{lib}.{ext}\"{}>{}</ProjectReference>\n",
                    cells[n].attributes(),
                    cells[n].children
                )
            }
        })
        .collect()
    };
    let write_project = |name: &str, properties: &str, references: &str| -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).expect("mkdir grid project");
        let path = dir.join(format!("{name}.fsproj"));
        std::fs::write(
            &path,
            format!(
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
                 \x20 <PropertyGroup>\n\
                 \x20   <TargetFramework>net10.0</TargetFramework>\n\
                 {properties}\
                 \x20 </PropertyGroup>\n\
                 \x20 <ItemGroup>\n\
                 \x20   <Compile Include=\"{name}.fs\" />\n\
                 {references}\
                 \x20 </ItemGroup>\n\
                 </Project>\n"
            ),
        )
        .expect("write grid project");
        std::fs::write(
            dir.join(format!("{name}.fs")),
            format!("module {name}\n\nlet marker = 1\n"),
        )
        .expect("write grid source");
        path
    };
    let mid = write_project("Mid", "", &references_xml(false));

    let mut failures = Vec::new();
    let mut graded = 0usize;
    let mut exact = 0usize;
    let mut declined_answerable = 0usize;
    {
        for is_entry in [true, false] {
            let name = if is_entry { "Entry" } else { "Transitive" };
            if !(0..cells.len()).any(|n| graded_in(n, is_entry)) {
                continue;
            }
            let references = if is_entry {
                references_xml(true)
            } else {
                "    <ProjectReference Include=\"../Mid/Mid.fsproj\" />\n".to_string()
            };
            let app = write_project(name, "", &references);
            let theirs = build_and_msbuild_references(&app);
            let their_names = names(&theirs);
            let mut workspace = server_workspace();
            let graph = workspace.project_graph_with_producer_tfms(
                &app,
                &std::collections::BTreeMap::new(),
                &workspace.reads_begin(),
            );
            let app_inexact = grid_inexact(&mut workspace, &app, true);
            // The entry's edge to Mid, on a transitive entry.
            let (mid_edge, mid_exact) = if is_entry {
                (None, true)
            } else {
                (grid_edge(&graph, &app, &mid), !app_inexact.contains("Mid"))
            };
            let mid_inexact = if is_entry || mid_edge != Some(borzoi::project_graph::EdgeKind::Full)
            {
                BTreeSet::new()
            } else {
                grid_inexact(&mut workspace, &mid, false)
            };
            for (n, cell) in cells.iter().enumerate() {
                if !graded_in(n, is_entry) {
                    continue;
                }
                let (lib, deep) = &projects[n];
                let build = GridReach {
                    target: their_names.contains(lib.as_str()),
                    deep: their_names.contains(deep.as_str()),
                };
                let ours = graph_reach(
                    &graph,
                    &lib_path(n),
                    &root.join(deep).join(format!("{deep}.csproj")),
                );
                let cell_exact = if is_entry {
                    !app_inexact.contains(lib.as_str())
                } else if mid_edge == Some(borzoi::project_graph::EdgeKind::Full) {
                    mid_exact && !mid_inexact.contains(lib.as_str())
                } else {
                    mid_exact
                };
                graded += 1;
                let case = format!(
                    "{name} -> {lib} ({}{}{}): ours {ours:?} exact={cell_exact}, the build \
                     {build:?}",
                    if cell.csharp { "C#" } else { "F#" },
                    cell.attributes(),
                    cell.children,
                );
                if !ours.within(build) {
                    failures.push(format!("unsound: {case}"));
                } else if cell_exact && ours != build {
                    failures.push(format!("exact but wrong: {case}"));
                }
                if cell_exact {
                    exact += 1;
                } else if ours == build {
                    declined_answerable += 1;
                }
            }
        }
    }
    eprintln!(
        "edge grid ({label}): {graded} cells graded, {exact} exact, {} declined, of which the edge \
         followed was already the build's in {declined_answerable}",
        graded - exact
    );
    assert!(exact > 0, "no cell is exact, so the grid grades nothing");
    assert!(
        failures.is_empty(),
        "{} of {graded} cells disagree with MSBuild:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Every `<ProjectReference>` shape of the closed grid ([`grid_cells`]: each
/// `ReferenceOutputAssembly` of [`GRID_REFERENCE_OUTPUT_ASSEMBLY`] crossed
/// with each metadata row of [`GRID_METADATA`], each `OutputItemType` of
/// [`GRID_OUTPUT_ITEM_TYPE`] and an F# or a C# target, and each restore-only
/// spelling of [`GRID_RESTORE_ONLY`]), each on the entry's own edge and one
/// step in, held to real builds by [`run_edge_grid`]. Ignored: it builds some
/// 1200 projects (about 12 minutes on four cores) and no CI job runs it yet.
/// [`edge_grid_pairs_match_msbuild`] runs in the ordinary suite over a
/// covering set of the same table.
#[test]
#[ignore = "builds some 1200 projects with real MSBuild (about 12 minutes on four cores)"]
fn edge_grid_matches_msbuild() {
    let cells: Vec<(GridCell, GridPositions)> = grid_cells()
        .into_iter()
        .map(|cell| (cell, GridPositions::Both))
        .collect();
    run_edge_grid("edge-grid", &cells);
}

/// The settings the grid crosses, each by its number of values: the
/// `ReferenceOutputAssembly`, the other metadata row, the `OutputItemType`,
/// the target's kind and the edge's position.
const GRID_FACTORS: [usize; 5] = [
    GRID_REFERENCE_OUTPUT_ASSEMBLY.len(),
    GRID_METADATA.len(),
    GRID_OUTPUT_ITEM_TYPE.len(),
    2,
    2,
];

/// A covering set of rows over factors of `sizes` values each, chosen
/// greedily: each row the one of every combination that covers most pairs
/// of values of two factors not yet covered (the first, on a tie), until
/// every pair is.
fn pairwise_cover(sizes: &[usize]) -> Vec<Vec<usize>> {
    let mut combinations: Vec<Vec<usize>> = vec![Vec::new()];
    for &size in sizes {
        combinations = combinations
            .into_iter()
            .flat_map(|prefix| {
                (0..size).map(move |v| {
                    let mut row = prefix.clone();
                    row.push(v);
                    row
                })
            })
            .collect();
    }
    let pairs_of = |row: &[usize]| -> Vec<(usize, usize, usize, usize)> {
        let mut pairs = Vec::new();
        for i in 0..row.len() {
            for j in i + 1..row.len() {
                pairs.push((i, row[i], j, row[j]));
            }
        }
        pairs
    };
    let mut uncovered: BTreeSet<(usize, usize, usize, usize)> =
        combinations.iter().flat_map(|row| pairs_of(row)).collect();
    let mut rows = Vec::new();
    while !uncovered.is_empty() {
        // `max_by_key` keeps the last of equals; reversed, the first wins.
        let best = combinations
            .iter()
            .rev()
            .max_by_key(|row| {
                pairs_of(row)
                    .iter()
                    .filter(|p| uncovered.contains(p))
                    .count()
            })
            .expect("a combination")
            .clone();
        for pair in pairs_of(&best) {
            uncovered.remove(&pair);
        }
        rows.push(best);
    }
    rows
}

/// Whether `rows` hold every pair of values of every two of the factors of
/// `sizes`, checked pair by pair.
fn covers_every_pair(sizes: &[usize], rows: &[Vec<usize>]) -> bool {
    (0..sizes.len()).all(|i| {
        (i + 1..sizes.len()).all(|j| {
            (0..sizes[i])
                .all(|a| (0..sizes[j]).all(|b| rows.iter().any(|row| row[i] == a && row[j] == b)))
        })
    })
}

/// A covering set of the grid of [`edge_grid_matches_msbuild`], in the
/// ordinary suite: rows chosen by [`pairwise_cover`] from the same table, so
/// that every pair of values of any two settings ([`GRID_FACTORS`]) appears
/// in some cell, checked by [`covers_every_pair`], and each restore-only
/// spelling of [`GRID_RESTORE_ONLY`] on both kinds of target and both edges;
/// each held to real builds by [`run_edge_grid`]. The full grid, every
/// combination, is ignored and run by hand.
#[test]
fn edge_grid_pairs_match_msbuild() {
    let rows = pairwise_cover(&GRID_FACTORS);
    assert!(
        covers_every_pair(&GRID_FACTORS, &rows),
        "the covering set misses a pair"
    );
    let mut cells: Vec<(GridCell, GridPositions)> = rows
        .iter()
        .map(|row| {
            let cell = GridCell {
                reference_output_assembly: GRID_REFERENCE_OUTPUT_ASSEMBLY[row[0]],
                children: "",
                metadata: GRID_METADATA[row[1]],
                output_item_type: GRID_OUTPUT_ITEM_TYPE[row[2]],
                csharp: row[3] == 1,
            };
            let positions = if row[4] == 0 {
                GridPositions::Entry
            } else {
                GridPositions::Transitive
            };
            (cell, positions)
        })
        .collect();
    cells.extend(
        grid_cells()
            .into_iter()
            .filter(|cell| !cell.children.is_empty())
            .map(|cell| (cell, GridPositions::Both)),
    );
    eprintln!("edge grid pairs: {} rows cover every pair", rows.len());
    run_edge_grid("edge-grid-pairs", &cells);
}

/// App → Lib → Deep, with `App` written with `properties` (raw
/// `<PropertyGroup>` lines) and `extra` (raw XML after its items), `Lib` C# or
/// F#: built, and both sides' references and whether the entry's env is
/// marked incomplete.
fn transitive_policy_case(
    label: &str,
    csharp_lib: bool,
    properties: &str,
    extra: &str,
) -> (BTreeSet<Reference>, BTreeSet<Reference>, bool) {
    let root = fixture_root(label);
    let lib = if csharp_lib {
        write_csproj(&root, "Deep", &[]);
        write_csproj(&root, "Lib", &["../Deep/Deep.csproj"]);
        "../Lib/Lib.csproj"
    } else {
        write_fsproj(&root, "Deep", &[]);
        write_fsproj(&root, "Lib", &["../Deep/Deep.fsproj"]);
        "../Lib/Lib.fsproj"
    };
    let dir = root.join("App");
    std::fs::create_dir_all(&dir).expect("mkdir App");
    let app = dir.join("App.fsproj");
    std::fs::write(
        &app,
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n\
             \x20 <PropertyGroup>\n\
             \x20   <TargetFramework>net10.0</TargetFramework>\n\
             {properties}\
             \x20 </PropertyGroup>\n\
             \x20 <ItemGroup>\n\
             \x20   <Compile Include=\"App.fs\" />\n\
             \x20   <ProjectReference Include=\"{lib}\" />\n\
             \x20 </ItemGroup>\n\
             {extra}\
             </Project>\n"
        ),
    )
    .expect("write App.fsproj");
    std::fs::write(dir.join("App.fs"), "module App\n\nlet marker = 1\n").expect("write App.fs");
    let (theirs, ours) = both_references(&app);
    let workspace = server_workspace();
    let graph = workspace.project_graph_with_producer_tfms(
        &app,
        &std::collections::BTreeMap::new(),
        &workspace.reads_begin(),
    );
    (theirs, ours, graph.nodes[0].references_incomplete)
}

const DISABLED: &str =
    "    <DisableTransitiveProjectReferences>true</DisableTransitiveProjectReferences>\n";

/// With the entry's `DisableTransitiveProjectReferences` literally `true`, the
/// build references a plain F# reference's own output and nothing through it
/// (probed, SDK 10.0.401), and so do we, exactly: the env is complete.
#[test]
fn a_disabled_transitive_policy_keeps_an_fsharp_references_output_alone() {
    let (theirs, ours, incomplete) =
        transitive_policy_case("transitive-disabled-fs", false, DISABLED, "");
    compare_references(&theirs, &ours).unwrap_or_else(|divergence| panic!("{divergence}"));
    let ours = names(&ours);
    assert!(ours.contains("Lib") && !ours.contains("Deep"), "{ours:?}");
    assert!(!incomplete, "the entry's env is exactly the build's");
}

/// The setting's two words are read in any case, as the build reads them:
/// `True` is on and `False` is off, and the entry is complete under either.
#[test]
fn the_transitive_policy_is_read_in_any_case() {
    for (word, deep) in [("True", false), ("False", true)] {
        let property = format!(
            "    <DisableTransitiveProjectReferences>{word}</DisableTransitiveProjectReferences>\n"
        );
        let label = format!("transitive-spelt-{word}");
        let (theirs, ours, incomplete) = transitive_policy_case(&label, false, &property, "");
        compare_references(&theirs, &ours)
            .unwrap_or_else(|divergence| panic!("{word}: {divergence}"));
        let ours = names(&ours);
        assert!(
            ours.contains("Lib") && ours.contains("Deep") == deep,
            "{word}: {ours:?}"
        );
        assert!(!incomplete, "{word}");
    }
}

/// A C# reference's node stands for its whole subtree, so under the same
/// setting it is not followed, and the entry is marked incomplete: ours is
/// the build's less the reference's output.
#[test]
fn a_disabled_transitive_policy_follows_no_csharp_reference() {
    let (theirs, ours, incomplete) =
        transitive_policy_case("transitive-disabled-cs", true, DISABLED, "");
    let (their_names, our_names) = (names(&theirs), names(&ours));
    assert!(
        their_names.contains("Lib") && !their_names.contains("Deep"),
        "{their_names:?}"
    );
    assert!(only_in(&ours, &theirs).is_empty(), "we fabricate nothing");
    let missing: Vec<&str> = their_names.difference(&our_names).copied().collect();
    assert_eq!(missing, ["Lib"], "Lib alone is missing");
    assert!(incomplete);
}

/// A target that writes a property under a computed name, as
/// Nerdbank.GitVersioning's do, does not make the policy unknown: with the
/// setting absent the entry follows Deep, as the build does, and stays
/// complete. Only a target that spells the name out counts.
#[test]
fn a_computed_target_write_leaves_the_transitive_policy_off() {
    let target = "  <ItemGroup>\n    <X Include=\"Version\" />\n  </ItemGroup>\n\
                  \x20 <Target Name=\"WriteComputed\">\n\
                  \x20   <CreateProperty Value=\"1\">\n\
                  \x20     <Output TaskParameter=\"Value\" PropertyName=\"%(X.Identity)\" />\n\
                  \x20   </CreateProperty>\n\
                  \x20 </Target>\n";
    let (theirs, ours, incomplete) =
        transitive_policy_case("transitive-computed", false, "", target);
    compare_references(&theirs, &ours).unwrap_or_else(|divergence| panic!("{divergence}"));
    let ours = names(&ours);
    assert!(ours.contains("Lib") && ours.contains("Deep"), "{ours:?}");
    assert!(!incomplete, "a computed write leaves the env complete");
}

/// Under a setting of `true`, a target that turns it off again is seen
/// whatever way it writes the name: spelt out, escaped, or computed. The build
/// has Deep, so an entry that leaves it out must be incomplete.
#[test]
fn a_target_turning_the_transitive_policy_off_is_seen_under_any_name() {
    for (label, name) in [
        ("named", "DisableTransitiveProjectReferences"),
        ("escaped", "%44isableTransitiveProjectReferences"),
        ("computed", "%(X.Identity)"),
    ] {
        let target = format!(
            "  <ItemGroup>\n    <X Include=\"DisableTransitiveProjectReferences\" />\n  </ItemGroup>\n\
             \x20 <Target Name=\"TurnOff\" BeforeTargets=\"ResolvePackageAssets;IncludeTransitiveProjectReferences\">\n\
             \x20   <CreateProperty Value=\"false\">\n\
             \x20     <Output TaskParameter=\"Value\" PropertyName=\"{name}\" />\n\
             \x20   </CreateProperty>\n\
             \x20 </Target>\n"
        );
        let (theirs, ours, incomplete) =
            transitive_policy_case(&format!("transitive-off-{label}"), false, DISABLED, &target);
        assert!(names(&theirs).contains("Deep"), "{label}: {theirs:?}");
        assert!(
            only_in(&ours, &theirs).is_empty(),
            "{label}: we fabricate nothing"
        );
        assert!(names(&ours).contains("Lib"), "{label}: {ours:?}");
        assert!(incomplete, "{label}");
    }
}

/// A target that names `DisableTransitiveProjectReferences` may set it before
/// the build reads it, so the policy is unknown: we follow only Lib's own
/// output, which every setting references, and mark the entry incomplete. The
/// target never runs here, so the build has Deep too.
#[test]
fn a_target_naming_the_transitive_policy_leaves_it_unknown() {
    let target = "  <Target Name=\"MaySet\">\n\
                  \x20   <PropertyGroup>\n\
                  \x20     <DisableTransitiveProjectReferences>true</DisableTransitiveProjectReferences>\n\
                  \x20   </PropertyGroup>\n\
                  \x20 </Target>\n";
    let (theirs, ours, incomplete) = transitive_policy_case("transitive-named", false, "", target);
    let (their_names, our_names) = (names(&theirs), names(&ours));
    assert!(their_names.contains("Deep"), "{their_names:?}");
    assert!(
        our_names.contains("Lib") && !our_names.contains("Deep"),
        "{our_names:?}"
    );
    assert!(only_in(&ours, &theirs).is_empty(), "we fabricate nothing");
    assert!(incomplete);
}
