//! Snapshot tests for `src/fsproj` against real `.fsproj` files vendored
//! from the F# compiler tree (see `tests/fixtures/fsproj-corpus/SOURCES.md`).
//!
//! Each test renders a deterministic textual summary of what the parser
//! produced — items in compile order, their `<Link>` metadata, project-
//! defined property names, and diagnostics — and compares it to a checked-in
//! `.snap` file. To refresh the snapshots after intentional parser changes
//! or after re-vendoring upstream sources, run:
//!
//! ```text
//! UPDATE_FSPROJ_SNAPSHOTS=1 cargo test -p borzoi-msbuild --test all fsproj_corpus::
//! ```
//!
//! In addition to the snapshot match, each case asserts two invariants the
//! parser must hold on real code:
//!
//! 1. `ParsedProject::items` contains only Compile-flavoured items; project
//!    references stay in `ParsedProject::project_references`.
//! 2. No `Include` path appears twice within a single resolved config. The
//!    `FSharp.Core` Proto/Release pair is the motivating case: naive
//!    `[CompileBefore…, Compile…]` concatenation that ignored the Proto-vs-
//!    Release condition gates would duplicate `prim-types-prelude.fs`.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::common;

use crate::common::parse_fsproj_with_imports;
use borzoi_msbuild::observed::soundness::sweep;
use borzoi_msbuild::{
    GlobResolver, ItemKind, ParsedProject, ResolvedItem, glob_resolver, parse_fsproj, resolve_sdk,
    workloads,
};

fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fsproj-corpus")
}

#[test]
fn assembly_check() {
    run_snapshot(
        "AssemblyCheck/AssemblyCheck.fsproj",
        &[],
        "AssemblyCheck.snap",
    );
}

#[test]
fn fslex() {
    run_snapshot("fslex/fslex.fsproj", &[], "fslex.snap");
}

#[test]
fn fsharp_core_proto() {
    run_snapshot(
        "FSharp.Core/FSharp.Core.fsproj",
        &[("Configuration", "Proto")],
        "FSharp.Core.Proto.snap",
    );
}

#[test]
fn fsharp_core_release() {
    run_snapshot(
        "FSharp.Core/FSharp.Core.fsproj",
        &[("Configuration", "Release")],
        "FSharp.Core.Release.snap",
    );
}

#[test]
fn fsharp_compiler_service_release() {
    run_snapshot(
        "FSharp.Compiler.Service/FSharp.Compiler.Service.fsproj",
        &[("Configuration", "Release")],
        "FSharp.Compiler.Service.Release.snap",
    );
}

/// The read-set soundness oracle (`borzoi_msbuild::observed::soundness`)
/// over each fixture, copied into a temporary directory and evaluated through
/// the real SDK chain with the glob resolver: every perturbation of the copy
/// that leaves the read set standing leaves the evaluation unchanged.
#[test]
fn fixture_read_sets_are_sound_through_the_real_sdk_chain() {
    let dotnet_root = common::dotnet_root_from_env();
    let (user_dotnet_root, overrides_present) = common::workload_env_from_process();
    let resolver = |name: &str, observer: &borzoi_msbuild::observed::Observer| {
        resolve_sdk(
            &dotnet_root,
            None,
            name,
            None,
            None,
            &workloads::WorkloadEnvironment {
                user_dotnet_root: user_dotnet_root.as_deref(),
                overrides_present,
                global_json: Default::default(),
                process_architecture: None,
            },
            observer,
        )
    };
    let glob: &GlobResolver<'_> = &glob_resolver::resolve;
    for (rel, extras) in [
        ("AssemblyCheck/AssemblyCheck.fsproj", vec![]),
        ("fslex/fslex.fsproj", vec![]),
        (
            "FSharp.Core/FSharp.Core.fsproj",
            vec![("Configuration", "Release")],
        ),
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = borzoi_msbuild::observed::host_fs::canonicalize(tmp.path()).unwrap();
        let project = root.join(rel);
        std::fs::create_dir_all(project.parent().unwrap()).unwrap();
        let source =
            borzoi_msbuild::observed::host_fs::read_to_string(fixtures_root().join(rel)).unwrap();
        std::fs::write(&project, &source).unwrap();
        std::fs::write(project.parent().unwrap().join("Local.fs"), "module M\n").unwrap();
        let extras: HashMap<String, String> = extras
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let evaluate = || {
            parse_fsproj_with_imports(
                &borzoi_msbuild::ProjectFile::buffer(&project, &source)
                    .expect("a project path spelt as its full path"),
                &extras,
                &common::oracle_environment(),
                Some(&resolver as &borzoi_msbuild::SdkResolver<'_>),
                Some(glob),
            )
            .unwrap_or_else(|e| panic!("parse {rel}: {e}"))
        };
        let parsed = evaluate();
        assert!(
            parsed.read_set.len() > 100,
            "{rel}: the SDK chain was not reached ({} reads)",
            parsed.read_set.len()
        );
        sweep(&root, &evaluate, &[]);
    }
}

fn run_snapshot(rel_fsproj: &str, extras: &[(&str, &str)], snap_name: &str) {
    let root = fixtures_root();
    let fsproj_path = root.join(rel_fsproj);
    let project_dir = fsproj_path
        .parent()
        .expect("fsproj path has a parent")
        .to_path_buf();
    let source = borzoi_msbuild::observed::host_fs::read_to_string(&fsproj_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", fsproj_path.display()));

    let mut props: HashMap<String, String> = HashMap::new();
    for (k, v) in extras {
        props.insert((*k).into(), (*v).into());
    }
    let project = parse_fsproj(
        &borzoi_msbuild::ProjectFile::buffer(&fsproj_path, &source)
            .expect("a project path spelt as its full path"),
        &props,
        &HashMap::new(),
    )
    .unwrap_or_else(|e| panic!("parse {}: {e}", fsproj_path.display()));

    let compile = crate::common::walked_compile_items(&project);
    assert_compile_items_only(compile, rel_fsproj);
    assert_no_duplicate_includes(compile, &project_dir, rel_fsproj);
    #[expect(
        clippy::disallowed_methods,
        reason = "no list the walk holds repeats an item, whatever its verdict"
    )]
    let references = project.best_guess().project_references;
    assert_no_duplicate_includes(references, &project_dir, rel_fsproj);

    let actual = render_snapshot(&project, &project_dir);
    let snap_path = root.join(snap_name);
    compare_or_bless(&actual, &snap_path);
}

/// `ParsedProject::items` is documented to hold only Compile-flavoured
/// inputs. It is no longer rank-checkable by `ItemKind`: F#'s
/// `CompileOrder` metadata can put a `<Compile CompileOrder="CompileFirst">`
/// before explicit `<CompileBefore>` items while preserving `kind=Compile`
/// as provenance.
fn assert_compile_items_only(items: &[ResolvedItem], fixture: &str) {
    for item in items {
        if item.kind == ItemKind::ProjectReference {
            panic!(
                "{fixture}: ProjectReference appeared in ParsedProject::items — it belongs in project_references"
            );
        }
    }
}

fn assert_no_duplicate_includes(items: &[ResolvedItem], project_dir: &Path, fixture: &str) {
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    for item in items {
        let rel = relative_to(&item.include, project_dir);
        if !seen.insert(rel.clone()) {
            panic!(
                "{fixture}: duplicate Include {} within a single resolved config",
                rel.display()
            );
        }
    }
}

fn render_snapshot(project: &ParsedProject, project_dir: &Path) -> String {
    let mut out = String::new();
    writeln!(out, "is_partial: {}", project.is_partial).unwrap();

    let mut prop_names: Vec<&String> = project.properties.keys().collect();
    prop_names.sort();
    writeln!(out, "properties ({}):", prop_names.len()).unwrap();
    for name in prop_names {
        writeln!(out, "  {name}").unwrap();
    }

    let compile = crate::common::walked_compile_items(project);
    writeln!(out, "items ({}):", compile.len()).unwrap();
    for item in compile {
        let rel = relative_to(&item.include, project_dir);
        let kind = match item.kind {
            ItemKind::CompileBefore => "CompileBefore",
            ItemKind::Compile => "Compile      ",
            ItemKind::CompileAfter => "CompileAfter ",
            ItemKind::ProjectReference => {
                unreachable!("ProjectReference must not appear in ParsedProject::items")
            }
        };
        let path = to_forward_slashes(&rel);
        writeln!(out, "  {kind} {path}").unwrap();
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the snapshot pins the walk's own list, whatever its verdict"
    )]
    let references = project.best_guess().project_references;
    writeln!(out, "project_references ({}):", references.len()).unwrap();
    for item in references {
        let rel = relative_to(&item.include, project_dir);
        let path = to_forward_slashes(&rel);
        writeln!(out, "  {path}").unwrap();
    }

    writeln!(
        out,
        "package_references ({}, uncertain={}):",
        project.package_references.len(),
        project.package_references_uncertain
    )
    .unwrap();
    for pr in &project.package_references {
        let version = pr.version.as_deref().unwrap_or("<none>");
        writeln!(out, "  {:?} {} version={version}", pr.op, pr.id).unwrap();
    }

    writeln!(
        out,
        "framework_references ({}):",
        project.framework_references.len()
    )
    .unwrap();
    for fr in &project.framework_references {
        writeln!(out, "  {}", fr.name).unwrap();
    }

    writeln!(out, "diagnostics ({}):", project.diagnostics.len()).unwrap();
    for diag in &project.diagnostics {
        writeln!(out, "  {:?}", diag.kind).unwrap();
    }

    out
}

/// A parser-produced include path (a full path) relative to the project
/// directory: `X` below it, `../X` beside it, and so on up, short of the
/// file-system root, so the snapshot does not depend on where the corpus is
/// checked out. A path only the root holds in common with the project
/// (`/ilpars.fs`, from an empty property) is kept as it is.
fn relative_to(path: &Path, project_dir: &Path) -> PathBuf {
    let mut up = PathBuf::new();
    for ancestor in project_dir.ancestors().filter(|a| a.parent().is_some()) {
        if let Ok(below) = path.strip_prefix(ancestor) {
            return up.join(below);
        }
        up.push("..");
    }
    path.to_path_buf()
}

/// Render with forward slashes so the snapshot is byte-identical on Unix
/// and Windows.
fn to_forward_slashes(path: &Path) -> String {
    let s = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' {
        s.into_owned()
    } else {
        s.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

fn compare_or_bless(actual: &str, snap_path: &Path) {
    if std::env::var_os("UPDATE_FSPROJ_SNAPSHOTS").is_some() {
        fs::write(snap_path, actual)
            .unwrap_or_else(|e| panic!("write {}: {e}", snap_path.display()));
        return;
    }
    let expected = match borzoi_msbuild::observed::host_fs::read_to_string(snap_path) {
        Ok(s) => s,
        Err(_) => panic!(
            "snapshot {} missing — run `UPDATE_FSPROJ_SNAPSHOTS=1 cargo test -p borzoi-msbuild --test all fsproj_corpus::` to create it",
            snap_path.display()
        ),
    };
    if actual != expected {
        panic!(
            "snapshot mismatch at {}\n\
             --- expected ---\n{expected}\n\
             --- actual ---\n{actual}\n\
             run `UPDATE_FSPROJ_SNAPSHOTS=1 cargo test -p borzoi-msbuild --test all fsproj_corpus::` to bless",
            snap_path.display(),
        );
    }
}
