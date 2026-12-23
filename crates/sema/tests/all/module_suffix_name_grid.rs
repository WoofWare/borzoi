//! The **module-suffix name grid**: every chain of one to three modules, each
//! plain, explicitly suffixed (`[<CompilationRepresentation(ModuleSuffix)>]`)
//! or implicitly suffixed (beside a type of its name), holding a module value,
//! a union, an exception and a record, each used from another assembly and
//! graded against FCS's record of the use.
//!
//! FCS names a module, a module's value, a union case and an exception through
//! the logical names of the enclosing entities' compilation path
//! (`SymbolHelpers.FullNameOfItem`), and a suffixed module's logical name is
//! its compiled one, so the same declaration reads `Grid.G4aModule.G4b.v` to
//! FCS where its F# name is `Grid.G4a.G4b.v`. Each record the consumer file
//! produces in the fixture assembly is one line of an exact manifest
//! (`tests/manifests/module_suffix_name_grid.txt`): FCS's full name and sort,
//! and whether our answer at the use is one the shared comparator
//! ([`assembly_answer_agrees`]) accepts (`agree`), one it refuses (`reject`),
//! or none (`decline`). A `reject` is either a wrong answer or a comparator
//! that does not accept FCS's spelling of a right one; the manifest pins
//! which cells are which, so a change to either moves a line.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::common::corpus_manifest::{check_manifest, regenerate};
use crate::common::{
    NormalisedProjectUse, ensure_fsharp_core_dll, fixture_tree, invoke_fcs_dump_project_with_refs,
    lock_fixture_builds, parse_fcs_uses_project,
};
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::env_of;
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_sema::test_support::{
    AssemblyDecl, DeclaringEntity, StructuralName, ValueKind, assembly_answer_agrees,
    assembly_resolution_decl,
};
use borzoi_sema::{AssemblyEnv, Resolution, resolve_project_files};

/// The fixture assembly's simple name.
const FIXTURE_ASM: &str = "SemaModuleSuffixFixture";

/// How one module of a chain is compiled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// Compiled under its own name.
    Plain,
    /// `[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]`.
    Explicit,
    /// Beside a type of its own name, which suffixes it implicitly.
    Implied,
}

impl Spelling {
    const ALL: [Spelling; 3] = [Spelling::Plain, Spelling::Explicit, Spelling::Implied];

    fn label(self) -> &'static str {
        match self {
            Spelling::Plain => "plain",
            Spelling::Explicit => "explicit",
            Spelling::Implied => "implied",
        }
    }
}

/// Every chain of one to three modules, outermost first.
fn chains() -> Vec<Vec<Spelling>> {
    let mut chains: Vec<Vec<Spelling>> = Spelling::ALL.iter().map(|&s| vec![s]).collect();
    let mut frontier = chains.clone();
    for _ in 1..3 {
        frontier = frontier
            .iter()
            .flat_map(|chain| {
                Spelling::ALL.iter().map(move |&s| {
                    let mut longer = chain.clone();
                    longer.push(s);
                    longer
                })
            })
            .collect();
        chains.extend(frontier.iter().cloned());
    }
    chains
}

/// The F# name of module `depth` of chain `index`.
fn module_name(index: usize, depth: usize) -> String {
    format!("G{index}{}", ["a", "b", "c"][depth])
}

/// The chain's label in the manifest.
fn chain_label(chain: &[Spelling]) -> String {
    chain
        .iter()
        .map(|s| s.label())
        .collect::<Vec<_>>()
        .join(".")
}

/// The fixture's source: one top-level chain per [`chains`] entry, its
/// innermost module holding every leaf.
fn fixture_source() -> String {
    let mut out = String::from("namespace Grid\n\n");
    for (index, chain) in chains().iter().enumerate() {
        emit_module(&mut out, index, chain, 0);
        out.push('\n');
    }
    out
}

fn emit_module(out: &mut String, index: usize, chain: &[Spelling], depth: usize) {
    let indent = "    ".repeat(depth);
    let name = module_name(index, depth);
    match chain[depth] {
        Spelling::Plain => {}
        Spelling::Explicit => out.push_str(&format!(
            "{indent}[<CompilationRepresentation(CompilationRepresentationFlags.ModuleSuffix)>]\n"
        )),
        Spelling::Implied => out.push_str(&format!("{indent}type {name} = class end\n")),
    }
    out.push_str(&format!("{indent}module {name} =\n"));
    if depth + 1 < chain.len() {
        emit_module(out, index, chain, depth + 1);
    } else {
        let inner = "    ".repeat(depth + 1);
        for line in [
            "let v = 1",
            "type U = Ca | Cb",
            "exception E of int",
            "type R = { F : int }",
        ] {
            out.push_str(&format!("{inner}{line}\n"));
        }
    }
}

/// The consumer file: one `let` per leaf of each chain, each naming the leaf
/// by its full F# path, and the union's second case through its type.
fn probe_source() -> String {
    let mut out = String::from("module Probe\n\n");
    for (index, chain) in chains().iter().enumerate() {
        let path = std::iter::once("Grid".to_string())
            .chain((0..chain.len()).map(|depth| module_name(index, depth)))
            .collect::<Vec<_>>()
            .join(".");
        out.push_str(&format!("let v{index} = {path}.v\n"));
        out.push_str(&format!("let c{index} = {path}.Ca\n"));
        out.push_str(&format!("let u{index} = {path}.U.Cb\n"));
        out.push_str(&format!("let e{index} = {path}.E 1\n"));
        out.push_str(&format!("let r{index} = {{ {path}.F = 1 }}\n"));
    }
    for (index, (_, expr)) in TWIN_PROBES.iter().enumerate() {
        out.push_str(&format!("let t{index} = {expr}\n"));
    }
    out
}

/// Uses of the twin modules of `Twins.fs`, `CrossA.fs` and `CrossB.fs`,
/// where FCS renders two declarations alike: a suffixed `Dup` (compiled
/// `DupModule`) beside a suffixed `DupModule` (compiled `DupModuleModule`),
/// and, across two files, a plain `X` holding a suffixed `B` beside a
/// suffixed `X` holding a plain `BModule`. The later `X` takes the name, so
/// `B`'s exception, which FCS renders as it prints the class, is reachable by
/// no use; the class is. Each is `(label, expression)`.
const TWIN_PROBES: &[(&str, &str)] = &[
    ("twin Dup exception", "Grid.Dup.E 1"),
    ("twin Dup value", "Grid.Dup.v"),
    ("twin DupModule class", "Grid.DupModule.E()"),
    (
        "twin DupModule type",
        "Unchecked.defaultof<Grid.DupModule.E>",
    ),
    ("twin DupModule exception", "Grid.DupModule.X 1"),
    ("cross X.BModule class", "Grid.X.BModule.E()"),
    (
        "cross X.BModule type",
        "Unchecked.defaultof<Grid.X.BModule.E>",
    ),
];

/// Build the fixture (`tests/fixtures/module_suffix_env`) once per test
/// binary from [`fixture_source`], and return its `.dll` path.
fn ensure_fixture_built() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let project =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/module_suffix_env");
            let mut builds = lock_fixture_builds();
            std::fs::write(project.join("Generated.fs"), fixture_source())
                .expect("write Generated.fs");
            builds.dotnet_build(&project, "dotnet build module-suffix fixture");
            project
                .join("bin")
                .join("Release")
                .join("net10.0")
                .join(format!("{FIXTURE_ASM}.dll"))
        })
        .as_path()
}

/// FCS's record `u`, in the currency the shared comparator reads.
fn assembly_decl(u: &NormalisedProjectUse) -> Option<AssemblyDecl> {
    let (Some(assembly), Some(full_name)) = (&u.assembly, &u.full_name) else {
        return None;
    };
    Some(AssemblyDecl {
        assembly: assembly.clone(),
        full_name: full_name.clone(),
        leaf: u.name.clone(),
        kind: u.kind.clone(),
        value_kind: match u.value_kind.as_deref() {
            Some("local") => Some(ValueKind::Local),
            Some("module") => Some(ValueKind::Module),
            Some("member") => Some(ValueKind::Member),
            _ => None,
        },
        is_constructor: u.is_constructor,
        structural: u
            .declaring_path
            .as_ref()
            .filter(|path| !path.is_empty())
            .map(|path| StructuralName {
                declaring: DeclaringEntity {
                    namespace: u
                        .declaring_namespace
                        .iter()
                        .flat_map(|namespace| namespace.split('.'))
                        .map(str::to_string)
                        .collect(),
                    path: path.clone(),
                    is_constructor: u.is_constructor,
                },
                leaf: u.name.clone(),
                leaf_arity: None,
            }),
    })
}

/// Our answer `res` for a manifest line: its sort and F# full name.
fn ours_rendered(env: &AssemblyEnv, res: Resolution) -> String {
    let sort = match res {
        Resolution::Entity(handle) if env.is_module(handle) => "module",
        Resolution::Entity(_) => "type",
        Resolution::Member { .. } => "member",
        Resolution::UnionCase { .. } => "unioncase",
        Resolution::Local(_)
        | Resolution::Item(_)
        | Resolution::EarlierFileType { .. }
        | Resolution::Deferred(_)
        | Resolution::Unresolved => return format!("{res:?}"),
    };
    format!("{}:{sort}", assembly_resolution_decl(env, res).full_name)
}

/// The label of the line of [`probe_source`] holding byte `offset`: its
/// chain and leaf, or its twin probe.
fn probe_line(src: &str, offset: usize, chains: &[Vec<Spelling>]) -> String {
    let line = src[..offset].rsplit('\n').next().unwrap_or_default();
    let head = line.split_whitespace().nth(1).expect("a let binding");
    let (leaf, index) = head.split_at(1);
    let index: usize = index.parse().expect("a probe index");
    let leaf = match leaf {
        "v" => "value",
        "c" => "case",
        "u" => "typed-case",
        "e" => "exception",
        "r" => "field",
        "t" => return TWIN_PROBES[index].0.to_string(),
        other => panic!("unexpected probe binding {other}"),
    };
    format!("{} {leaf}", chain_label(&chains[index]))
}

/// Every record the probe file produces in the fixture assembly, graded.
#[test]
fn module_suffix_names_agree_with_fcs() {
    let fixture = ensure_fixture_built();
    let fsharp_core = ensure_fsharp_core_dll();
    let env = env_of(&[fsharp_core.as_path(), fixture]);
    let src = probe_source();
    let (_, written) = fixture_tree("module_suffix_name_grid", &[("Probe.fs", src.as_str())]);
    let paths: Vec<&Path> = written.iter().map(|(p, _)| p.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[fixture]);
    let fcs = parse_fcs_uses_project(&json, &written);
    let errors: Vec<_> = fcs.iter().flat_map(|f| &f.errors).collect();
    assert!(errors.is_empty(), "FCS reports errors: {errors:?}");
    let uses = &fcs
        .iter()
        .find(|f| f.path.file_name() == written[0].0.file_name())
        .expect("FCS uses of Probe.fs")
        .uses;

    let proj = resolve_project_files(&project(&[("Probe.fs", src.as_str())]), &env);
    let resolutions = proj.file(0).resolutions();
    let chains = chains();
    let mut entries = Vec::new();
    for u in uses {
        if u.is_from_definition
            || u.assembly.as_deref() != Some(FIXTURE_ASM)
            || u.kind.as_deref() == Some("namespace")
        {
            continue;
        }
        let decl = assembly_decl(u).expect("a fixture record names its declaration");
        // Our answer for the record: the widest resolution inside its span
        // that ends where it ends (FCS spans a module value's whole path).
        let ours = resolutions
            .iter()
            .filter(|(range, res)| {
                usize::from(range.start()) >= u.start
                    && usize::from(range.end()) == u.end
                    && !matches!(res, Resolution::Deferred(_) | Resolution::Unresolved)
            })
            .min_by_key(|(range, _)| range.start())
            .map(|(_, res)| *res);
        let verdict = match ours {
            Some(res) if assembly_answer_agrees(&env, res, &decl) => "agree".to_string(),
            Some(res) => format!("reject {}", ours_rendered(&env, res)),
            None => "decline".to_string(),
        };
        entries.push(format!(
            "{} {}\tfcs {}:{} | ours {verdict}",
            probe_line(&src, u.start, &chains),
            u.name,
            decl.full_name,
            decl.kind.as_deref().unwrap_or("?"),
        ));
    }
    assert!(
        entries.iter().any(|e| e.ends_with("ours agree")),
        "no record agrees: the grid has stopped exercising the comparator"
    );
    check_manifest(
        "module_suffix_name_grid",
        &Manifest::from_entries(entries).expect("manifest entries"),
        &regenerate("module_suffix_name_grid::module_suffix_names_agree_with_fcs"),
    );
}
