use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use borzoi::parses::SourceParse;
use borzoi::position::position_to_offset;
use borzoi::sdk_discovery::HostfxrHelper;
use borzoi::semantic::{ParsedItem, ProjectParses};
use borzoi_assembly::{
    Access, AssemblyIdentity, Entity, EntityKind, Field, Member, Nullability, Primitive, TypeRef,
    UnionCases, Version,
};
use borzoi_corpus_diff::deferral_shape::DeferralCause;
use borzoi_corpus_diff::manifest::{ManifestError, project_corpus_manifest};
use borzoi_corpus_diff::{
    Comparison, CorpusRun, CorpusSummary, DeclSite, FcsDiagnostic, FcsErrorFile, FcsPos, FcsRange,
    FileUses, Graded, ItemOutcome, LoadLimits, LoadOptions, LoadSkip, LoadedProject,
    ProjectAssetsStatus, ProjectCandidates, ProjectCorpusRunOptions, ProjectRecord, ProjectSkip,
    ProjectUse, ProjectVerdict, ServedDecline, SetAside, SkippedUses, UseDecl, UsesProjectOracle,
    check_project_corpus_run, compare_project_uses, corpus_runner_config_from_env, explain_token,
    fcs_error_skip_reason, load_lsp_project_with_options, parse_project_uses,
    project_candidates_from_env, project_corpus_run_options_from_env,
    render_project_corpus_run_report, run_project_corpus_diff_with_options, write_json_report_line,
};
use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::parser::FileKind;
use borzoi_cst::syntax::{AstNode, ImplFile, SigFile};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, SourceFile, SyntaxRecovery, qualified_names,
    resolve_project_files,
};
use lsp_types::Position;
use tempfile::TempDir;

// Under this binary's own directory, so Cargo does not take them for test
// targets of their own.
#[path = "project_resolution/fcs_dump_boundary.rs"]
mod fcs_dump_boundary;
#[path = "project_resolution/served_compilation_diff.rs"]
mod served_compilation_diff;
#[path = "project_resolution/source_reference_gen.rs"]
mod source_reference_gen;
#[path = "project_resolution/source_references.rs"]
mod source_references;
#[path = "project_resolution/walk_audit_grid.rs"]
mod walk_audit_grid;

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(path, text).expect("write fixture file");
}

fn tiny_project() -> (TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Tiny.fsproj");
    write(
        &project,
        r#"<Project>
  <PropertyGroup>
    <DefineConstants>LOCAL_TEST</DefineConstants>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(&tmp.path().join("A.fs"), "module A\nlet x = 1\n");
    write(&tmp.path().join("B.fs"), "module B\nlet y = A.x\n");
    (tmp, project)
}

/// A project that changes type under `#if EDITING`. In `A.fs`, `x` is a string
/// when `EDITING` is defined and an integer otherwise. In `B.fs` the type
/// annotation on the use of `A.x` changes to match.
fn editing_branch_project() -> (TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Editing.fsproj");
    write(
        &project,
        r#"<Project>
  <ItemGroup>
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(
        &tmp.path().join("A.fs"),
        "module A\n\n#if EDITING\nlet x = \"\"\n#else\nlet x = 1\n#endif\n",
    );
    write(
        &tmp.path().join("B.fs"),
        "module B\n\n#if EDITING\nlet onlyEditing : string = A.x\n#else\nlet onlyBuild : int = A.x\n#endif\n",
    );
    (tmp, project)
}

/// A project that uses both `[<Base>]` and `[<Alias>]`, where `Alias` is a
/// type abbreviation for `BaseAttribute`. At `Alias`, FCS can report both
/// the abbreviation and the constructor of the underlying type.
fn alias_attribute_project() -> (TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("AliasAttr.fsproj");
    write(
        &project,
        r#"<Project>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    );
    // Both attributes use the same class. Only the second uses its abbreviation.
    write(
        &tmp.path().join("A.fs"),
        "module A\n\ntype BaseAttribute() =\n    inherit System.Attribute()\n\ntype Alias = BaseAttribute\n\n[<Base>]\nlet direct = 1\n\n[<Alias>]\nlet aliased = 2\n",
    );
    (tmp, project)
}

fn arcade_gated_project() -> (TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("ArcadeGated.fsproj");
    write(
        &project,
        r#"<Project>
  <PropertyGroup>
    <DefineConstants>BASE</DefineConstants>
    <DefineConstants Condition="'$(DISABLE_ARCADE)' == 'true'">$(DefineConstants);NO_ARCADE</DefineConstants>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(&tmp.path().join("A.fs"), "module A\nlet x = 1\n");
    (tmp, project)
}

fn text_range(src: &str, needle: &str) -> (usize, usize) {
    let start = src.find(needle).expect("needle appears in source");
    (start, start + needle.len())
}

fn nth_text_range(src: &str, needle: &str, n: usize) -> (usize, usize) {
    let (start, _) = src
        .match_indices(needle)
        .nth(n)
        .expect("needle occurrence appears in source");
    (start, start + needle.len())
}

/// Parse a source or signature file in F# preview with no `#if` symbols.
/// Panic if the file contains a syntax error.
fn source_parse(src: &str, kind: FileKind) -> Arc<SourceParse> {
    let source = SourceParse::new(
        Arc::from(src),
        kind,
        &HashSet::new(),
        LanguageVersion::Preview,
    );
    let parsed = source.parse().expect("the parser does not panic");
    assert!(
        parsed.errors.is_empty(),
        "parse errors in {src:?}: {:?}",
        parsed.errors
    );
    Arc::new(source)
}

fn synthetic_loaded_project(src: &str, env: AssemblyEnv) -> LoadedProject {
    let path = PathBuf::from("/tmp/corpus-diff-synthetic/B.fs");
    let source = source_parse(src, FileKind::Impl);
    let parsed = source.parse().expect("parsed");
    let recovery = SyntaxRecovery::of(parsed);
    let file = ImplFile::cast(parsed.root.clone()).expect("impl file");
    let srcs = vec![SourceFile::Impl(file)];
    let paths = vec![path];
    let qnofs = qualified_names(&srcs, &paths);
    let files: Vec<ProjectFile> = srcs
        .into_iter()
        .zip(qnofs)
        .map(|(file, qnof)| ProjectFile::new(file, qnof, recovery.clone()))
        .collect();
    let env = Arc::new(env);
    let resolved = Arc::new(resolve_project_files(&files, env.as_ref()));
    LoadedProject {
        project: PathBuf::from("/tmp/corpus-diff-synthetic/Synthetic.fsproj"),
        parses: ProjectParses::new(
            files
                .into_iter()
                .zip(paths)
                .map(|(file, path)| ParsedItem {
                    file,
                    path,
                    text: Arc::<str>::from(src),
                    source: Arc::clone(&source),
                })
                .collect(),
        ),
        resolved,
        assembly_env: env,
        project_assets: ProjectAssetsStatus::NotChecked,
        fcs_extra_refs: Vec::new(),
        define_constants: Vec::new(),
        lang_version: None,
    }
}

/// Resolve a project from pairs of relative paths and source text in
/// compilation order. For example, put `A.fsi` directly before `A.fs` to
/// check what a later file can see through the signature.
fn synthetic_multi_file_project(items: &[(&str, &str)]) -> LoadedProject {
    let root = PathBuf::from("/tmp/corpus-diff-synthetic-multi");
    let paths: Vec<PathBuf> = items.iter().map(|(rel, _)| root.join(rel)).collect();
    let sources: Vec<Arc<SourceParse>> = items
        .iter()
        .map(|(rel, src)| {
            let kind = if rel.ends_with(".fsi") {
                FileKind::Sig
            } else {
                FileKind::Impl
            };
            source_parse(src, kind)
        })
        .collect();
    let srcs: Vec<SourceFile> = sources
        .iter()
        .map(|source| {
            let root = source.parse().expect("parsed").root.clone();
            match source.file_kind() {
                FileKind::Sig => SourceFile::Sig(SigFile::cast(root).expect("signature file")),
                FileKind::Impl => SourceFile::Impl(ImplFile::cast(root).expect("impl file")),
            }
        })
        .collect();
    let qnofs = qualified_names(&srcs, &paths);
    let files: Vec<ProjectFile> = srcs
        .into_iter()
        .zip(qnofs)
        .map(|(file, qnof)| ProjectFile::new(file, qnof, SyntaxRecovery::Unretained))
        .collect();
    let env = Arc::new(AssemblyEnv::default());
    let resolved = Arc::new(resolve_project_files(&files, env.as_ref()));
    LoadedProject {
        project: root.join("Synthetic.fsproj"),
        parses: ProjectParses::new(
            files
                .into_iter()
                .zip(paths)
                .zip(items)
                .zip(sources)
                .map(|(((file, path), (_, src)), source)| ParsedItem {
                    file,
                    path,
                    text: Arc::<str>::from(*src),
                    source,
                })
                .collect(),
        ),
        resolved,
        assembly_env: env,
        project_assets: ProjectAssetsStatus::NotChecked,
        fcs_extra_refs: Vec::new(),
        define_constants: Vec::new(),
        lang_version: None,
    }
}

fn synthetic_assembly_env() -> AssemblyEnv {
    let identity = AssemblyIdentity {
        name: "Synthetic.Assembly".to_string(),
        version: Version {
            major: 1,
            minor: 0,
            build: 0,
            revision: 0,
        },
        public_key_token: None,
    };
    let value = Member::Field(Field {
        name: "Value".to_string(),
        access: Access::Public,
        ty: TypeRef::Primitive(Primitive::I4),
        is_static: true,
        is_init_only: false,
        is_volatile: false,
        is_literal: false,
        is_required: false,
        compiler_feature_required: Vec::new(),
        obsolete: None,
        nullability: Nullability::Oblivious,
        custom_attrs: Vec::new(),
    });
    AssemblyEnv::from_entities(vec![Entity {
        extension_member_names: Vec::new(),
        union_cases: UnionCases::Unknowable,
        union_case_makers: Vec::new(),
        static_extension_member_names: Vec::new(),
        is_extension_container: false,
        assembly: identity,
        namespace: vec!["Demo".to_string()],
        name: "Widget".to_string(),
        kind: EntityKind::Class,
        access: Access::Public,
        generic_parameters: Vec::new(),
        base_type: None,
        interfaces: Vec::new(),
        members: vec![value],
        skipped_members: Vec::new(),
        method_def_tokens: Vec::new(),
        is_sealed: false,
        nested_types: Vec::new(),
        is_readonly: false,
        is_byref_like: false,
        is_struct: false,
        is_auto_open: false,
        is_require_qualified_access: false,
        metadata_name: Some("Widget".to_string()),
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
        compiler_feature_required: Vec::new(),
        source_name: None,
        custom_attrs: Vec::new(),
        abbreviation_target: None,
        definition_range: None,
        member_measures: borzoi_assembly::MemberMeasures::NotFSharp,
    }])
}

/// Use the `borzoi-corpus-diff` binary that Cargo built for these tests
/// to ask hostfxr where to find the .NET SDK.
fn hostfxr_helper() -> HostfxrHelper {
    HostfxrHelper::at(PathBuf::from(env!("CARGO_BIN_EXE_borzoi-corpus-diff")))
}

/// Default project settings with the test binary's hostfxr helper.
fn load_options() -> LoadOptions {
    LoadOptions {
        hostfxr_helper: hostfxr_helper(),
        ..LoadOptions::default()
    }
}

/// Default settings for a corpus run with the test binary's hostfxr helper.
fn run_options() -> ProjectCorpusRunOptions {
    ProjectCorpusRunOptions {
        hostfxr_helper: hostfxr_helper(),
        ..ProjectCorpusRunOptions::default()
    }
}

/// Load a project using [the test settings](load_options).
fn load_lsp_project(project: &Path) -> Result<LoadedProject, LoadSkip> {
    load_lsp_project_with_options(project, &load_options())
}

#[test]
fn lsp_loader_loads_plain_compile_order_project() {
    let (_tmp, project) = tiny_project();
    let loaded = load_lsp_project(&project).expect("project should load");
    assert_eq!(loaded.parses.paths().len(), 2);
    assert!(loaded.parses.paths()[0].ends_with("A.fs"));
    assert!(loaded.parses.paths()[1].ends_with("B.fs"));
    assert_eq!(loaded.define_constants, vec!["LOCAL_TEST"]);
    match &loaded.project_assets {
        ProjectAssetsStatus::Missing { path } => {
            assert!(path.ends_with("obj/project.assets.json"));
        }
        other => panic!("expected missing assets for unrestored fixture, got {other:?}"),
    }
}

/// A signature file keeps its place in the compilation order. For
/// example, `A.fsi` must precede `A.fs` when the project lists them in
/// that order.
#[test]
fn lsp_loader_loads_signature_projects() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Sig.fsproj");
    write(
        &project,
        r#"<Project>
  <ItemGroup>
    <Compile Include="A.fsi" />
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(&tmp.path().join("A.fsi"), "module A\n\nval x: int\n");
    write(&tmp.path().join("A.fs"), "module A\n\nlet x = 1\n");
    write(&tmp.path().join("B.fs"), "module B\n\nlet y = A.x\n");
    let loaded = load_lsp_project(&project).expect("load a project with a signature file");
    assert_eq!(
        loaded.parses.paths().len(),
        3,
        "the .fsi keeps its Compile slot"
    );
    assert!(loaded.parses.paths()[0].ends_with("A.fsi"));
    assert!(loaded.parses.paths()[1].ends_with("A.fs"));
}

/// Suppose `A.fsi` declares `val x: int` and `A.fs` defines `let x = 1`.
/// A use of `A.x` in `B.fs` should lead to the declaration in `A.fsi`.
#[test]
fn a_sig_exposed_val_matches_an_oracle_declaring_it_in_the_fsi() {
    let sig = "module A\n\nval x: int\n";
    let imp = "module A\n\nlet x = 1\n";
    let use_src = "module B\n\nlet y = A.x\n";
    let loaded = synthetic_multi_file_project(&[("A.fsi", sig), ("A.fs", imp), ("B.fs", use_src)]);
    let sig_path = loaded.parses.paths()[0].clone();
    let use_path = loaded.parses.paths()[2].clone();
    let (decl_start, decl_end) = text_range(sig, "x");
    let (use_start, use_end) = text_range(use_src, "A.x");

    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: use_path,
            diagnostics: Vec::new(),
            uses: vec![ProjectUse {
                name: "x".to_string(),
                logical_name: None,
                xml_doc_sig: None,
                value: None,
                start: use_start,
                end: use_end,
                is_from_definition: false,
                is_compiler_generated: false,
                signature: UseDecl::Unlocated,
                implementation: UseDecl::Unlocated,
                symbol_kind: None,
                decl: UseDecl::InProject(DeclSite {
                    file: sig_path,
                    start: decl_start,
                    end: decl_end,
                }),
                assembly: None,
                full_name: None,
                generic_arity: None,
                is_constructor: false,
                declaring: None,
            }],
        }],
    );
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(
        (comparison.uses_considered, comparison.matches),
        (1, 1),
        "the sig-exposed val must match the `.fsi` declaration, not defer"
    );
}

/// In `let inline toUnit FakeUnit.FakeUnit = ()`, FCS reports two symbols
/// at `FakeUnit.FakeUnit`. One is the union case in the source. The other
/// is a parameter called `_arg1` that the compiler generated. Count the
/// generated parameter as skipped so we only check the union case.
#[test]
fn a_compiler_generated_value_is_skipped_rather_than_compared() {
    // The helper fixes the path; the oracle's file must be the same one.
    let path = PathBuf::from("/tmp/corpus-diff-synthetic/B.fs");
    let src = "module A\nlet x = 1\n";
    let compared = ProjectUse {
        name: "x".to_string(),
        logical_name: None,
        xml_doc_sig: None,
        value: None,
        start: 13,
        end: 14,
        is_from_definition: false,
        is_compiler_generated: false,
        signature: UseDecl::Unlocated,
        implementation: UseDecl::Unlocated,
        symbol_kind: None,
        decl: UseDecl::Unlocated,
        assembly: None,
        full_name: None,
        generic_arity: None,
        is_constructor: false,
        declaring: None,
    };
    let generated = ProjectUse {
        name: "_arg1".to_string(),
        logical_name: None,
        xml_doc_sig: None,
        value: None,
        is_compiler_generated: true,
        signature: UseDecl::Unlocated,
        implementation: UseDecl::Unlocated,
        symbol_kind: None,
        ..compared.clone()
    };
    let loaded = synthetic_loaded_project(src, AssemblyEnv::from_entities(Vec::new()));
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: path.clone(),
            diagnostics: Vec::new(),
            uses: vec![compared, generated],
        }],
    );
    assert_eq!(comparison.skipped_uses.compiler_generated, 1);
    assert_eq!(
        comparison.skipped_uses.no_oracle_declaration, 1,
        "the author-written use is still adjudicated"
    );
}

/// Find a managed assembly to use as a project's output DLL.
fn system_runtime_dll() -> PathBuf {
    if let Some(explicit) = std::env::var_os("BORZOI_SYSTEM_RUNTIME_DLL") {
        return PathBuf::from(explicit);
    }
    let dotnet_root = std::env::var_os("DOTNET_ROOT")
        .map(PathBuf::from)
        .expect("DOTNET_ROOT unset (run under `nix develop`, or set BORZOI_SYSTEM_RUNTIME_DLL)");
    let packs = dotnet_root.join("packs").join("Microsoft.NETCore.App.Ref");
    fs::read_dir(&packs)
        .unwrap_or_else(|e| panic!("read ref packs dir {}: {e}", packs.display()))
        .filter_map(|e| e.ok())
        .flat_map(|entry| {
            let refs = entry.path().join("ref");
            fs::read_dir(&refs)
                .into_iter()
                .flatten()
                .filter_map(|tfm| tfm.ok())
                .map(|tfm| tfm.path().join("System.Runtime.dll"))
                .collect::<Vec<_>>()
        })
        .find(|dll| dll.is_file())
        .unwrap_or_else(|| panic!("no System.Runtime.dll under {}", packs.display()))
}

/// If `App.fsproj` references `Lib.fsproj`, both FCS and the LSP must
/// see the built `Lib.dll` and agree on the full list of references.
/// Otherwise FCS can report missing types and the runner will skip App.
#[test]
fn the_oracle_reference_set_is_the_set_the_env_is_built_from() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let lib = tmp.path().join("Lib").join("Lib.fsproj");
    write(
        &lib,
        "<Project>\n  <PropertyGroup>\n    <TargetFramework>net8.0</TargetFramework>\n  \
         </PropertyGroup>\n</Project>\n",
    );
    // Use a real assembly. The LSP discards unreadable DLLs before we
    // pass the list to FCS, so an empty file would test a different case.
    let lib_dll = tmp
        .path()
        .join("Lib")
        .join("bin")
        .join("Debug")
        .join("net8.0")
        .join("Lib.dll");
    std::fs::create_dir_all(lib_dll.parent().expect("Lib.dll has a parent")).expect("mkdir");
    std::fs::copy(system_runtime_dll(), &lib_dll).expect("copy a real assembly into place");
    let app = tmp.path().join("App").join("App.fsproj");
    write(
        &app,
        r#"<Project>
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
  <ItemGroup>
    <ProjectReference Include="..\Lib\Lib.fsproj" />
  </ItemGroup>
</Project>
"#,
    );
    write(
        &tmp.path().join("App").join("A.fs"),
        "module A\nlet x = 1\n",
    );
    // A restored project: the env fold declines outright without an assets file,
    // so the reference set would be empty for reasons unrelated to the claim.
    write(
        &tmp.path()
            .join("App")
            .join("obj")
            .join("project.assets.json"),
        &serde_json::to_string_pretty(&serde_json::json!({
            "version": 3,
            "targets": {
                "net8.0": { "Lib/1.0.0": { "type": "project", "framework": "net8.0" } }
            },
            "libraries": {
                "Lib/1.0.0": {
                    "type": "project",
                    "msbuildProject": "../../Lib/Lib.fsproj",
                    "path": "../../Lib/Lib.fsproj"
                }
            },
            "packageFolders": { tmp.path().join("packages").to_str().expect("utf-8 tmp"): {} },
            "project": { "frameworks": { "net8.0": {} } },
        }))
        .expect("assets json"),
    );

    let loaded = load_lsp_project(&app).expect("project should load");
    assert!(
        loaded
            .fcs_extra_refs
            .iter()
            .any(|p| p.ends_with("Lib/bin/Debug/net8.0/Lib.dll")),
        "the oracle must see the project reference's built output; got {:?} (assets {:?})",
        loaded.fcs_extra_refs,
        loaded.project_assets
    );

    // Resolve the references independently and compare them with the
    // cached list the loader passes to FCS. Checking for Lib.dll above
    // rules out two empty lists.
    let mut workspace = borzoi_corpus_diff::workspace_with(Default::default(), hostfxr_helper());
    let mut semantic = borzoi_corpus_diff::corpus_semantic_state();
    let dotnet_root = workspace.dotnet_root_for_project(&app);
    let tfm = workspace.served_tfm_for_project(&app);
    let env_refs =
        semantic.reference_dlls_for_project(&app, dotnet_root.as_deref(), &tfm, &workspace);
    assert_eq!(
        loaded.fcs_extra_refs, env_refs,
        "FCS and the LSP must see the same list of references"
    );
}

/// If the LSP cannot read an assembly, the runner must exclude it from
/// the list of references it gives FCS too.
#[test]
fn the_oracle_set_excludes_a_reference_we_could_not_read() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let lib = tmp.path().join("Lib").join("Lib.fsproj");
    write(
        &lib,
        "<Project>\n  <PropertyGroup>\n    <TargetFramework>net8.0</TargetFramework>\n  \
         </PropertyGroup>\n</Project>\n",
    );
    // Present where the built output belongs, and not an assembly.
    write(
        &tmp.path()
            .join("Lib")
            .join("bin")
            .join("Debug")
            .join("net8.0")
            .join("Lib.dll"),
        "MZ but nothing else",
    );
    let app = tmp.path().join("App").join("App.fsproj");
    write(
        &app,
        r#"<Project>
  <PropertyGroup>
    <TargetFramework>net8.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
  <ItemGroup>
    <ProjectReference Include="..\Lib\Lib.fsproj" />
  </ItemGroup>
</Project>
"#,
    );
    write(
        &tmp.path().join("App").join("A.fs"),
        "module A\nlet x = 1\n",
    );
    write(
        &tmp.path()
            .join("App")
            .join("obj")
            .join("project.assets.json"),
        &serde_json::to_string_pretty(&serde_json::json!({
            "version": 3,
            "targets": {
                "net8.0": { "Lib/1.0.0": { "type": "project", "framework": "net8.0" } }
            },
            "libraries": {
                "Lib/1.0.0": {
                    "type": "project",
                    "msbuildProject": "../../Lib/Lib.fsproj",
                    "path": "../../Lib/Lib.fsproj"
                }
            },
            "packageFolders": { tmp.path().join("packages").to_str().expect("utf-8 tmp"): {} },
            "project": { "frameworks": { "net8.0": {} } },
        }))
        .expect("assets json"),
    );

    let loaded = load_lsp_project(&app).expect("project should load");
    assert!(
        !loaded
            .fcs_extra_refs
            .iter()
            .any(|p| p.ends_with("Lib/bin/Debug/net8.0/Lib.dll")),
        "an unreadable DLL is in neither side's reference set; got {:?}",
        loaded.fcs_extra_refs
    );
}

#[test]
fn lsp_loader_refuses_projects_over_max_files_before_semantic_load() {
    let (_tmp, project) = tiny_project();
    match load_lsp_project_with_options(
        &project,
        &LoadOptions {
            limits: LoadLimits {
                max_files: NonZeroUsize::new(1),
            },
            ..load_options()
        },
    ) {
        Err(LoadSkip::TooManyFiles { files, max_files }) => {
            assert_eq!(files, 2);
            assert_eq!(max_files, NonZeroUsize::new(1).expect("non-zero"));
        }
        other => panic!("expected too-large skip, got {other:?}"),
    }
}

#[test]
fn lsp_loader_applies_explicit_msbuild_properties() {
    let (_tmp, project) = arcade_gated_project();

    let loaded = load_lsp_project_with_options(
        &project,
        &LoadOptions {
            build_properties: HashMap::from([("DISABLE_ARCADE".to_string(), "true".to_string())]),
            ..load_options()
        },
    )
    .expect("project should load");

    assert!(loaded.define_constants.iter().any(|d| d == "BASE"));
    assert!(
        loaded.define_constants.iter().any(|d| d == "NO_ARCADE"),
        "DISABLE_ARCADE=true did not reach project evaluation: {:?}",
        loaded.define_constants
    );
}

/// A two-file project with `b` as the text of `B.fs`. The loader cannot
/// tell whether the build defines `MAYBE` because that depends on the
/// value of `RoslynTargetsPath`.
fn undecided_symbols_project(b: &str) -> (TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Undecided.fsproj");
    write(
        &project,
        r#"<Project>
  <PropertyGroup>
    <DefineConstants Condition="'$(RoslynTargetsPath)' == 'x'">MAYBE</DefineConstants>
  </PropertyGroup>
  <ItemGroup>
    <Compile Include="A.fs" />
    <Compile Include="B.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(&tmp.path().join("A.fs"), "module A\nlet x = 1\n");
    write(&tmp.path().join("B.fs"), b);
    (tmp, project)
}

/// Two versions of `B.fs` whose meaning is independent of `MAYBE`.
/// The second uses `#if COMPILED`, which every build defines.
const SOURCES_INDEPENDENT_OF_MAYBE: [&str; 2] = [
    "module B\nlet y = A.x\n",
    "module B\n#if COMPILED\nlet y = A.x\n#endif\n",
];

/// If no file uses `#if MAYBE`, we can compare the project even when
/// we don't know whether the build defines `MAYBE`.
#[test]
fn undecided_symbols_no_file_asks_about_leave_the_project_loaded() {
    for b in SOURCES_INDEPENDENT_OF_MAYBE {
        let (_tmp, project) = undecided_symbols_project(b);
        let loaded = load_lsp_project(&project).expect("the LSP serves this project");
        assert_eq!(loaded.parses.paths().len(), 2);
        assert_eq!(loaded.define_constants, Vec::<String>::new());
    }
}

#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn a_project_with_undecided_symbols_is_compared_with_fcs() {
    for b in SOURCES_INDEPENDENT_OF_MAYBE {
        let (_tmp, project) = undecided_symbols_project(b);
        let loaded = load_lsp_project(&project).expect("the LSP serves this project");
        let json = UsesProjectOracle::for_fixtures()
            .uses_project(&loaded)
            .expect("FCS answers");
        let sources: Vec<(PathBuf, Arc<str>)> = loaded
            .parses
            .paths()
            .iter()
            .cloned()
            .zip(loaded.parses.texts().iter().cloned())
            .collect();
        let fcs = parse_project_uses(&json, &sources).expect("parse FCS uses");
        let comparison = compare(&loaded, &fcs);
        assert_eq!(comparison.fcs_error_files, Vec::<FcsErrorFile>::new());
        assert_eq!(comparison.divergences, Vec::new());
        assert_eq!(comparison.assembly_divergences, Vec::new());
        assert_eq!(comparison.reverse_divergences, Vec::new());
        assert!(comparison.matches > 0, "`A.x` is compared: {b:?}");
    }
}

#[test]
fn an_undecided_symbol_a_file_asks_about_skips_the_project() {
    let (_tmp, project) =
        undecided_symbols_project("module B\n#if MAYBE\nlet y = A.x\n#endif\nlet z = 1\n");
    match load_lsp_project(&project) {
        Err(LoadSkip::DefineConstantsUncertain { details }) => {
            let details = details.to_string();
            assert!(details.contains("B.fs"), "{details}");
            assert!(details.contains("MAYBE"), "{details}");
            assert!(details.contains("RoslynTargetsPath"), "{details}");
        }
        other => panic!("expected a define-constants-uncertain skip, got {other:?}"),
    }
}

#[test]
fn lsp_loader_reports_import_failure_for_uncertain_compile_items() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Import.fsproj");
    write(
        &project,
        r#"<Project>
  <Import Project="Missing.props" />
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(&tmp.path().join("A.fs"), "module A\nlet x = 1\n");

    match load_lsp_project(&project) {
        Err(LoadSkip::ItemsUncertain { details }) => {
            let details = details.to_string();
            assert!(details.contains("failed to follow import"), "{details}");
            assert!(details.contains("Missing.props"), "{details}");
        }
        other => panic!("expected detailed items-uncertain skip, got {other:?}"),
    }
}

#[test]
fn lsp_loader_reports_condition_details_for_uncertain_compile_items() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Condition.fsproj");
    write(
        &project,
        r#"<Project>
  <ItemGroup Condition="'$(RoslynTargetsPath)' == 'net8.0'">
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(&tmp.path().join("A.fs"), "module A\nlet x = 1\n");

    match load_lsp_project(&project) {
        Err(LoadSkip::ItemsUncertain { details }) => {
            let details = details.to_string();
            assert!(details.contains("compile conditions"), "{details}");
            assert!(details.contains("RoslynTargetsPath"), "{details}");
            assert!(details.contains("unresolved property"), "{details}");
        }
        other => panic!("expected detailed items-uncertain skip, got {other:?}"),
    }
}

#[test]
fn lsp_loader_reports_causal_details_for_uncertain_compile_items() {
    // Vehicles: `RoslynTargetsPath` is a toolset name the walk does not seed
    // here (never provably unset), so the import path stays unresolved; the
    // `VisualStudioVersion` read is another, which still diagnoses but must
    // not mask the causal import detail.
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Import.fsproj");
    write(
        &project,
        r#"<Project>
  <PropertyGroup>
    <Noise>$(VisualStudioVersion)</Noise>
  </PropertyGroup>
  <Import Project="$(RoslynTargetsPath)/Shared.props" />
  <ItemGroup>
    <Compile Include="A.fs" />
  </ItemGroup>
</Project>
"#,
    );
    write(&tmp.path().join("A.fs"), "module A\nlet x = 1\n");

    match load_lsp_project(&project) {
        Err(LoadSkip::ItemsUncertain { details }) => {
            let details = details.to_string();
            assert!(details.contains("causes:"), "{details}");
            assert!(details.contains("dropped <Import Project="), "{details}");
            assert!(details.contains("RoslynTargetsPath"), "{details}");
            assert!(
                !details.contains("VisualStudioVersion"),
                "unrelated broad diagnostics should not mask causal details: {details}"
            );
        }
        other => panic!("expected causal items-uncertain skip, got {other:?}"),
    }
}

/// In `| A _n | B _n -> _n`, both alternatives bind the same variable.
/// FCS reports the first `_n` as a definition and the last as a use.
/// It omits the second `_n` because the name starts with an underscore.
/// Count that omission separately and still check the use in the body.
#[test]
fn an_unoracled_or_pattern_alias_is_not_a_reverse_divergence() {
    let src = "module B\n\ntype T =\n    | A of int\n    | B of int\n\nlet f (t: T) =\n    match t with\n    | A _n\n    | B _n -> _n\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let file = loaded.parses.paths()[0].clone();
    // FCS's view: the binder is declared at the *first* alternative, and the
    // body use points there. Nothing at all is reported for the second
    // alternative's `_n`.
    let first = src.find("| A _n").expect("first alternative") + 6 - 2;
    let body = src.rfind("_n").expect("body use");
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file.clone(),
            diagnostics: Vec::new(),
            uses: vec![
                ProjectUse {
                    name: "_n".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: first,
                    end: first + 2,
                    is_from_definition: true,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: first,
                        end: first + 2,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "_n".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: body,
                    end: body + 2,
                    is_from_definition: false,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: first,
                        end: first + 2,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
            ],
        }],
    );
    // The body use is the one occurrence the oracle *does* report, and it names
    // the first alternative's binder — so it is graded, and it matches.
    assert_eq!(
        comparison.divergences,
        Vec::new(),
        "the body use points at the alternative FCS declares"
    );
    assert_eq!(comparison.matches, 1, "the body use is compared and agrees");

    // The fixture's oracle deliberately lists only the binder's two FCS uses,
    // so other names in the file have no covering oracle either; this asserts
    // about the second alternative's `_n` specifically.
    let second = src.find("| B _n").expect("second alternative") + 4;
    assert!(
        !comparison
            .reverse_divergences
            .iter()
            .any(|d| d.range == (second, second + 2)),
        "the second alternative's spelling has no covering oracle, so it is not \
         a divergence: {:?}",
        comparison.reverse_divergences
    );
    assert_eq!(
        comparison.unoracled_or_pattern_aliases, 1,
        "the silently-skipped alias must still be counted"
    );
    assert!(
        comparison.unoracled_definitions > 0,
        "the file's other binders are unoracled definitions, counted separately"
    );
}

/// In `fun (A _n | B _n) -> _n`, FCS reports a generated `_arg1` for
/// the entire pattern. That record tells us nothing about the second
/// `_n`, even though its range includes the name.
#[test]
fn an_enclosing_synthetic_use_does_not_defeat_the_alias_exemption() {
    let src =
        "module B\n\ntype T =\n    | A of int\n    | B of int\n\nlet f = fun (A _n | B _n) -> _n\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let file = loaded.parses.paths()[0].clone();
    let pattern_start = src.find("A _n").expect("pattern start");
    let pattern_end = src.find(") ->").expect("pattern end");
    let first = src.find("A _n").expect("first alternative") + 2;
    let body = src.rfind("_n").expect("body use");
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file.clone(),
            diagnostics: Vec::new(),
            uses: vec![
                // FCS's synthetic parameter, spanning the whole pattern.
                ProjectUse {
                    name: "_arg1".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: pattern_start,
                    end: pattern_end,
                    is_from_definition: false,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: pattern_start,
                        end: pattern_end,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "_n".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: first,
                    end: first + 2,
                    is_from_definition: true,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: first,
                        end: first + 2,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "_n".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: body,
                    end: body + 2,
                    is_from_definition: false,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: first,
                        end: first + 2,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
            ],
        }],
    );

    let second = src.find("| B _n").expect("second alternative") + 4;
    assert!(
        !comparison
            .reverse_divergences
            .iter()
            .any(|d| d.range == (second, second + 2)),
        "an enclosing synthetic use is not speech about this range: {:?}",
        comparison.reverse_divergences
    );
    assert_eq!(comparison.unoracled_or_pattern_aliases, 1);
}

#[test]
fn comparison_reports_skipped_oracle_categories() {
    let src = "module B\nlet _ = 1\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let file = loaded.parses.paths()[0].clone();
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file.clone(),
            diagnostics: Vec::new(),
            uses: vec![
                ProjectUse {
                    name: "x".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: 0,
                    end: 1,
                    is_from_definition: true,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: 0,
                        end: 1,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "x".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: 4,
                    end: 4,
                    is_from_definition: false,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: 0,
                        end: 1,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "printfn".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: 0,
                    end: 7,
                    is_from_definition: false,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::Unlocated,
                    assembly: Some("FSharp.Core".to_string()),
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "intrinsic".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: 0,
                    end: 9,
                    is_from_definition: false,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::Unlocated,
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
            ],
        }],
    );
    assert_eq!(comparison.files_compared, 1);
    assert_eq!(comparison.uses_reported, 4);
    assert_eq!(comparison.uses_considered, 0);
    assert_eq!(comparison.assembly_uses_considered, 0);
    assert_eq!(comparison.assembly_matches, 0);
    assert_eq!(comparison.assembly_deferrals, 0);
    assert_eq!(
        comparison.skipped_uses,
        SkippedUses {
            definitions: 1,
            zero_width: 1,
            compiler_generated: 0,
            non_project_declarations: 1,
            out_of_project_declarations: 0,
            no_oracle_declaration: 1,
            ambiguous_oracle_range: 0,
            shadowed_constructor_use: 0,
        }
    );
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
}

#[test]
fn comparison_matches_assembly_oracle_declarations() {
    let src = "module B\nlet _ = Demo.Widget.Value\n";
    let loaded = synthetic_loaded_project(src, synthetic_assembly_env());
    let file = loaded.parses.paths()[0].clone();
    let (start, end) = text_range(src, "Demo.Widget.Value");
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file,
            diagnostics: Vec::new(),
            uses: vec![ProjectUse {
                name: "Value".to_string(),
                logical_name: Some("Value".to_string()),
                xml_doc_sig: None,
                value: None,
                start,
                end,
                is_from_definition: false,
                is_compiler_generated: false,
                signature: UseDecl::Unlocated,
                implementation: UseDecl::Unlocated,
                symbol_kind: Some("member".to_string()),
                decl: UseDecl::Unlocated,
                assembly: Some("Synthetic.Assembly".to_string()),
                full_name: Some("Demo.Widget.Value".to_string()),
                generic_arity: None,
                is_constructor: false,
                declaring: None,
            }],
        }],
    );

    assert_eq!(comparison.uses_considered, 0);
    assert_eq!(comparison.assembly_uses_considered, 1);
    assert_eq!(comparison.assembly_matches, 1);
    assert_eq!(comparison.assembly_deferrals, 0);
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
}

/// When the cursor is on `Mark` in `[<Mark>]`, the LSP can find the
/// attribute's type even though it records attribute types separately
/// from ordinary names. The comparison must check that answer against FCS.
#[test]
fn comparison_diffs_an_attribute_type_the_main_resolution_map_never_sees() {
    let src = "\
module B

type MarkAttribute () =
    inherit System.Attribute ()

[<Mark>]
let value = 1
";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let file = loaded.parses.paths()[0].clone();
    // Occurrence 0 is the type's own declaration; occurrence 1 is the written
    // attribute name, which is where FCS reports the use.
    let (use_start, use_end) = nth_text_range(src, "Mark", 1);
    let (decl_start, decl_end) = text_range(src, "MarkAttribute");
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file.clone(),
            diagnostics: Vec::new(),
            uses: vec![ProjectUse {
                // FCS names the suffixed type, as it resolves it.
                name: "MarkAttribute".to_string(),
                logical_name: None,
                xml_doc_sig: None,
                value: None,
                start: use_start,
                end: use_end,
                is_from_definition: false,
                is_compiler_generated: false,
                signature: UseDecl::Unlocated,
                implementation: UseDecl::Unlocated,
                symbol_kind: None,
                decl: UseDecl::InProject(DeclSite {
                    file,
                    start: decl_start,
                    end: decl_end,
                }),
                assembly: None,
                full_name: None,
                generic_arity: None,
                is_constructor: false,
                declaring: None,
            }],
        }],
    );

    assert_eq!(comparison.uses_considered, 1);
    assert_eq!(comparison.matches, 1);
    assert_eq!(comparison.deferrals, 0);
    assert_eq!(comparison.attribute_commits_compared, 1);
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
}

/// For a call such as `Foo()`, FCS can report both the type and its
/// constructor at `Foo`. The LSP resolves the type, so we compare its
/// answer with the type declaration and set the constructor record aside.
#[test]
fn a_constructor_record_steps_aside_for_the_name_the_author_wrote() {
    let src = "module B\nlet x = 1\nlet y = x\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let file = loaded.parses.paths()[0].clone();
    let (x_def_start, x_def_end) = nth_text_range(src, "x", 0);
    let (y_def_start, y_def_end) = text_range(src, "y");
    let (use_start, use_end) = nth_text_range(src, "x", 1);
    let named = ProjectUse {
        name: "x".to_string(),
        logical_name: None,
        xml_doc_sig: None,
        value: None,
        start: use_start,
        end: use_end,
        is_from_definition: false,
        is_compiler_generated: false,
        signature: UseDecl::Unlocated,
        implementation: UseDecl::Unlocated,
        symbol_kind: None,
        decl: UseDecl::InProject(DeclSite {
            file: file.clone(),
            start: x_def_start,
            end: x_def_end,
        }),
        assembly: None,
        full_name: None,
        generic_arity: None,
        is_constructor: false,
        declaring: None,
    };
    // Same range, a *different* declaration, and flagged as the constructor —
    // the shape a multi-constructor type produces.
    let constructor = ProjectUse {
        is_constructor: true,
        decl: UseDecl::InProject(DeclSite {
            file: file.clone(),
            start: y_def_start,
            end: y_def_end,
        }),
        ..named.clone()
    };
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file,
            diagnostics: Vec::new(),
            uses: vec![named, constructor],
        }],
    );

    assert_eq!(comparison.skipped_uses.shadowed_constructor_use, 1);
    assert_eq!(comparison.skipped_uses.ambiguous_oracle_range, 0);
    assert_eq!(comparison.uses_considered, 1);
    assert_eq!(comparison.matches, 1);
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
}

/// A second FCS record at the same range only creates ambiguity if we
/// can check it. A record with neither a declaration in this project
/// nor a complete assembly identity leaves the first answer unambiguous.
#[test]
fn an_ungradable_oracle_record_does_not_make_its_range_ambiguous() {
    let src = "module B\nlet x = 1\nlet y = x\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let file = loaded.parses.paths()[0].clone();
    let (x_def_start, x_def_end) = nth_text_range(src, "x", 0);
    let (use_start, use_end) = nth_text_range(src, "x", 1);
    let gradable = ProjectUse {
        name: "x".to_string(),
        logical_name: None,
        xml_doc_sig: None,
        value: None,
        start: use_start,
        end: use_end,
        is_from_definition: false,
        is_compiler_generated: false,
        signature: UseDecl::Unlocated,
        implementation: UseDecl::Unlocated,
        symbol_kind: None,
        decl: UseDecl::InProject(DeclSite {
            file: file.clone(),
            start: x_def_start,
            end: x_def_end,
        }),
        assembly: None,
        full_name: None,
        generic_arity: None,
        is_constructor: false,
        declaring: None,
    };
    // Same range, but no declaration and no assembly identity: the forward pass
    // counts this one as `no_oracle_declaration`.
    let ungradable = ProjectUse {
        name: "x".to_string(),
        logical_name: None,
        xml_doc_sig: None,
        value: None,
        decl: UseDecl::Unlocated,
        ..gradable.clone()
    };
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file,
            diagnostics: Vec::new(),
            uses: vec![gradable, ungradable],
        }],
    );

    assert_eq!(comparison.skipped_uses.ambiguous_oracle_range, 0);
    assert_eq!(comparison.skipped_uses.no_oracle_declaration, 1);
    assert_eq!(comparison.uses_considered, 1);
    assert_eq!(comparison.matches, 1);
    assert_eq!(comparison.divergences, Vec::new());
}

/// An expression where we need to infer the type of `s` before we
/// can resolve `s.Length` to a property on `System.String`.
fn member_access_source() -> &'static str {
    "module B\nlet s = \"hi\"\nlet n = s.Length\n"
}

fn bcl_loaded_project(src: &str) -> LoadedProject {
    let bytes = fs::read(system_runtime_dll()).expect("read System.Runtime.dll");
    let bcl = borzoi_assembly::Ecma335Assembly::parse(&bytes).expect("parse System.Runtime.dll");
    synthetic_loaded_project(
        src,
        AssemblyEnv::from_views(&[bcl]).expect("build AssemblyEnv"),
    )
}

/// Make an FCS record for `System.String.Length` at `span`.
fn string_length_use(span: (usize, usize)) -> ProjectUse {
    ProjectUse {
        name: "Length".to_string(),
        logical_name: Some("Length".to_string()),
        xml_doc_sig: None,
        value: None,
        start: span.0,
        end: span.1,
        is_from_definition: false,
        is_compiler_generated: false,
        signature: UseDecl::Unlocated,
        implementation: UseDecl::Unlocated,
        symbol_kind: Some("member".to_string()),
        decl: UseDecl::Unlocated,
        assembly: Some("System.Runtime".to_string()),
        full_name: Some("System.String.Length".to_string()),
        generic_arity: None,
        is_constructor: false,
        declaring: None,
    }
}

/// The LSP can offer go-to-definition on `s.Length` once it infers
/// the type of `s`. Check that answer even though name resolution alone
/// couldn't find the member.
#[test]
fn a_member_answer_inference_supplies_is_put_to_the_oracle() {
    let src = member_access_source();
    let loaded = bcl_loaded_project(src);
    let file = loaded.parses.paths()[0].clone();
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file,
            diagnostics: Vec::new(),
            uses: vec![string_length_use(text_range(src, "Length"))],
        }],
    );

    assert_eq!(comparison.assembly_uses_considered, 1);
    assert_eq!(comparison.member_commits_compared, 1);
    assert_eq!(comparison.assembly_matches, 1);
    assert_eq!(comparison.assembly_deferrals, 0);
    assert_eq!(comparison.assembly_divergences, Vec::new());
    // The one oracle record here is about `Length`, so only that range's answer
    // is confirmed; `let s` is reported unconfirmed for want of a record, which
    // is this fixture's doing and not the member surface's.
    let length = text_range(src, "Length");
    assert!(
        !comparison
            .reverse_divergences
            .iter()
            .any(|d| d.range == length),
        "the member answer is confirmed by the record covering it: {:?}",
        comparison.reverse_divergences
    );
}

/// FCS reports the whole expression `s.Length`, while the LSP records
/// the member at `Length`. The two ranges end at the same byte. Use
/// that shared endpoint to compare the answers.
#[test]
fn a_member_answer_is_graded_against_the_oracle_span_it_ends() {
    let src = member_access_source();
    let loaded = bcl_loaded_project(src);
    let file = loaded.parses.paths()[0].clone();
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file,
            diagnostics: Vec::new(),
            uses: vec![string_length_use(text_range(src, "s.Length"))],
        }],
    );

    assert_eq!(comparison.member_commits_compared, 1);
    assert_eq!(comparison.assembly_matches, 1);
    assert_eq!(comparison.assembly_deferrals, 0);
}

/// A member that type inference resolves incorrectly counts as a divergence.
#[test]
fn a_wrong_member_answer_is_a_divergence() {
    let src = member_access_source();
    let loaded = bcl_loaded_project(src);
    let file = loaded.parses.paths()[0].clone();
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file,
            diagnostics: Vec::new(),
            uses: vec![ProjectUse {
                full_name: Some("System.String.Chars".to_string()),
                ..string_length_use(text_range(src, "Length"))
            }],
        }],
    );

    assert_eq!(comparison.member_commits_compared, 1);
    assert_eq!(comparison.assembly_matches, 0);
    assert_eq!(comparison.assembly_divergences.len(), 1);
    assert_eq!(
        comparison.assembly_divergences[0].actual,
        "assembly System.Runtime full_name System.String.Length"
    );
}

/// If the LSP resolves a member and FCS reports no corresponding use,
/// record the missing use as a reverse divergence.
#[test]
fn a_member_answer_the_oracle_is_silent_about_is_a_reverse_divergence() {
    let src = member_access_source();
    let loaded = bcl_loaded_project(src);
    let file = loaded.parses.paths()[0].clone();
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file.clone(),
            diagnostics: Vec::new(),
            uses: Vec::new(),
        }],
    );

    let (start, end) = text_range(src, "Length");
    assert!(
        comparison
            .reverse_divergences
            .iter()
            .any(|d| d.file == file && d.range == (start, end)),
        "FCS reported no use of the member the LSP resolved: {:?}",
        comparison.reverse_divergences
    );
}

/// For `System.Object.ReferenceEquals`, the resolver records the whole
/// path and type inference records the method name. The LSP serves the
/// first answer, so a missing FCS record counts as one discrepancy.
#[test]
fn a_member_entry_the_resolver_answers_over_is_not_reported_twice() {
    let src = "module B\nlet b = System.Object.ReferenceEquals (\"a\", \"b\")\n";
    let loaded = bcl_loaded_project(src);
    let file = loaded.parses.paths()[0].clone();
    let path = text_range(src, "System.Object.ReferenceEquals");
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file.clone(),
            diagnostics: Vec::new(),
            uses: Vec::new(),
        }],
    );

    let member: Vec<_> = comparison
        .reverse_divergences
        .iter()
        .filter(|d| d.range.1 == path.1)
        .map(|d| d.range)
        .collect();
    assert_eq!(
        member,
        vec![path],
        "the whole-path answer is the served one, and the only one reported"
    );
}

#[test]
fn comparison_reports_wrong_assembly_resolution() {
    let src = "module B\nlet _ = Demo.Widget.Value\n";
    let loaded = synthetic_loaded_project(src, synthetic_assembly_env());
    let file = loaded.parses.paths()[0].clone();
    let (start, end) = text_range(src, "Demo.Widget.Value");
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file,
            diagnostics: Vec::new(),
            uses: vec![ProjectUse {
                name: "Value".to_string(),
                logical_name: Some("Value".to_string()),
                xml_doc_sig: None,
                value: None,
                start,
                end,
                is_from_definition: false,
                is_compiler_generated: false,
                signature: UseDecl::Unlocated,
                implementation: UseDecl::Unlocated,
                symbol_kind: Some("member".to_string()),
                decl: UseDecl::Unlocated,
                assembly: Some("Synthetic.Assembly".to_string()),
                full_name: Some("Demo.Widget.Other".to_string()),
                generic_arity: None,
                is_constructor: false,
                declaring: None,
            }],
        }],
    );

    assert_eq!(comparison.assembly_uses_considered, 1);
    assert_eq!(comparison.assembly_matches, 0);
    assert_eq!(comparison.assembly_deferrals, 0);
    assert_eq!(comparison.assembly_divergences.len(), 1);
    assert_eq!(
        comparison.assembly_divergences[0].actual,
        "assembly Synthetic.Assembly full_name Demo.Widget.Value"
    );
}

/// Make an FCS record for a use of `name` declared in this project.
fn project_use(name: &str, at: (usize, usize), decl: DeclSite) -> ProjectUse {
    ProjectUse {
        name: name.to_string(),
        logical_name: None,
        xml_doc_sig: None,
        value: None,
        start: at.0,
        end: at.1,
        is_from_definition: false,
        is_compiler_generated: false,
        signature: UseDecl::Unlocated,
        implementation: UseDecl::Unlocated,
        symbol_kind: None,
        decl: UseDecl::InProject(decl),
        assembly: None,
        full_name: None,
        generic_arity: None,
        is_constructor: false,
        declaring: None,
    }
}

/// A cursor on `Shared` in `Shared.foo` must never lead to `foo`.
/// FCS gives the module its own range but reports `foo` over the whole
/// path. Check what the LSP actually returns on `Shared`. It may decline
/// to answer there.
#[test]
fn a_qualifier_is_graded_at_the_answer_served_there() {
    let lib = "module Shared\nlet foo = 1\n";
    let using = "module Other\nlet bar = Shared.foo\n";
    let loaded = synthetic_multi_file_project(&[("A.fs", lib), ("B.fs", using)]);
    let a = loaded.parses.paths()[0].clone();
    let b = loaded.parses.paths()[1].clone();
    let module_decl = DeclSite {
        file: a.clone(),
        start: text_range(lib, "Shared").0,
        end: text_range(lib, "Shared").1,
    };
    let foo_decl = DeclSite {
        file: a.clone(),
        start: text_range(lib, "foo").0,
        end: text_range(lib, "foo").1,
    };
    let comparison = compare(
        &loaded,
        &[
            FileUses {
                in_no_file: std::sync::Arc::default(),
                path: a,
                diagnostics: Vec::new(),
                uses: Vec::new(),
            },
            FileUses {
                in_no_file: std::sync::Arc::default(),
                path: b,
                diagnostics: Vec::new(),
                uses: vec![
                    project_use("Shared", text_range(using, "Shared"), module_decl),
                    project_use("foo", text_range(using, "Shared.foo"), foo_decl),
                ],
            },
        ],
    );

    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.uses_considered, 2, "both records are graded");
    assert_eq!(comparison.matches, 1, "the leaf is served `foo`");
    assert_eq!(comparison.deferrals, 1, "the qualifier is served nothing");
    assert_eq!(comparison.skipped_uses.ambiguous_oracle_range, 0);
}

/// For each file, we can recover the number of matches from the manifest
/// by subtracting definitions and listed records from the FCS total.
/// Reject incomplete data so a missing record cannot count as a match.
#[test]
fn the_manifest_derives_every_files_matches() {
    use borzoi_corpus_diff::{AnswerSurface, ComparedFile, LedgerItem};
    use proptest::prelude::*;
    use proptest::test_runner::{Config, TestRunner};

    let texts = [
        ("A.fs", "module A\nlet a = 1\n"),
        ("B.fs", "module B\nlet b = A.a\n"),
    ];
    let loaded = synthetic_multi_file_project(&texts);
    let root = PathBuf::from("/tmp/corpus-diff-synthetic-multi");
    let outcomes = vec![
        ItemOutcome::Match(Graded::Project, AnswerSurface::Resolver),
        ItemOutcome::Match(Graded::Assembly, AnswerSurface::Resolver),
        ItemOutcome::Match(Graded::Assembly, AnswerSurface::Attribute),
        ItemOutcome::Match(Graded::Project, AnswerSurface::Member),
        ItemOutcome::Deferral {
            graded: Graded::Project,
            served: ServedDecline::Unrecorded,
            cause: DeferralCause::Unexplained,
        },
        ItemOutcome::Divergence(Graded::Assembly),
        ItemOutcome::SetAside(SetAside::Definition),
        ItemOutcome::SetAside(SetAside::ShadowedConstructorUse),
        ItemOutcome::SetAside(SetAside::AmbiguousOracleRange),
        ItemOutcome::UnoracledDefinition,
        ItemOutcome::UnoracledOrPatternAlias,
        ItemOutcome::ReverseDivergence,
    ];
    let item = (
        0..2usize,
        0..8usize,
        1..4usize,
        prop::sample::select(vec!["a", "b"]),
        prop::sample::select(outcomes),
    );
    let render = |ledger: &[LedgerItem], compared: Vec<ComparedFile>| {
        let comparison = Comparison {
            ledger: ledger.to_vec(),
            compared_files: compared,
            ..Comparison::default()
        };
        project_corpus_manifest(
            &[ProjectRecord {
                project: loaded.project.clone(),
                verdict: ProjectVerdict::Comparable {
                    assets: ProjectAssetsStatus::NotChecked,
                    sources: loaded
                        .parses
                        .paths()
                        .iter()
                        .cloned()
                        .zip(loaded.parses.texts().iter().cloned())
                        .collect(),
                    comparison: Box::new(comparison),
                    handlers: Box::default(),
                },
            }],
            &root,
        )
    };
    TestRunner::new(Config::with_cases(256))
        .run(&prop::collection::vec(item, 0..24), |items| {
            let ledger: Vec<LedgerItem> = items
                .iter()
                .map(|&(file, start, len, name, outcome)| LedgerItem {
                    file: loaded.parses.paths()[file].clone(),
                    range: (start, start + len),
                    name: name.to_string(),
                    outcome,
                })
                .collect();
            let oracle = |file: usize, keep: &dyn Fn(ItemOutcome) -> bool| {
                ledger
                    .iter()
                    .filter(|i| i.file == loaded.parses.paths()[file] && keep(i.outcome))
                    .count()
            };
            let of_oracle = |o: ItemOutcome| {
                !matches!(
                    o,
                    ItemOutcome::UnoracledDefinition
                        | ItemOutcome::UnoracledOrPatternAlias
                        | ItemOutcome::ReverseDivergence
                )
            };
            let compared = |extra: usize| -> Vec<ComparedFile> {
                (0..2)
                    .map(|file| ComparedFile {
                        path: loaded.parses.paths()[file].clone(),
                        records: oracle(file, &of_oracle) + if file == 1 { extra } else { 0 },
                        definitions: oracle(file, &|o| {
                            o == ItemOutcome::SetAside(SetAside::Definition)
                        }),
                    })
                    .collect()
            };
            let text = render(&ledger, compared(0)).expect("renders").render("");
            for (file, (name, _)) in texts.iter().enumerate() {
                prop_assert_eq!(
                    resolver_matches(&text, &format!("Synthetic.fsproj {name}")),
                    oracle(file, &|o| matches!(
                        o,
                        ItemOutcome::Match(_, AnswerSurface::Resolver)
                    )),
                    "{}",
                    text
                );
            }
            prop_assert!(
                matches!(
                    render(&ledger, compared(1)),
                    Err(ManifestError::Unaccounted { .. })
                ),
                "a record the ledger does not account for must be refused"
            );
            Ok(())
        })
        .expect("every file's matches follow from its lines");
}

/// Check the manifest line by line, including the reasons for skipping
/// projects, the counts for each file and the records that didn't match.
/// Paths are relative to the corpus root so the same inputs produce the
/// same manifest on every machine.
#[test]
fn the_manifest_lists_each_verdict_and_every_non_match() {
    let lib = "module Shared\nlet foo = 1\n";
    let using = "module Other\nlet bar = Shared.foo\n";
    let loaded = synthetic_multi_file_project(&[("A.fs", lib), ("B.fs", using)]);
    let root = PathBuf::from("/tmp/corpus-diff-synthetic-multi");
    let (a, b) = (
        loaded.parses.paths()[0].clone(),
        loaded.parses.paths()[1].clone(),
    );
    let decl = |needle: &str| DeclSite {
        file: a.clone(),
        start: text_range(lib, needle).0,
        end: text_range(lib, needle).1,
    };
    let comparison = compare(
        &loaded,
        &[
            FileUses {
                in_no_file: std::sync::Arc::default(),
                path: a.clone(),
                diagnostics: Vec::new(),
                uses: Vec::new(),
            },
            FileUses {
                in_no_file: std::sync::Arc::default(),
                path: b.clone(),
                diagnostics: Vec::new(),
                uses: vec![
                    project_use("Shared", text_range(using, "Shared"), decl("Shared")),
                    project_use("foo", text_range(using, "Shared.foo"), decl("foo")),
                    ProjectUse {
                        is_from_definition: true,
                        ..project_use(
                            "bar",
                            text_range(using, "bar"),
                            DeclSite {
                                file: b.clone(),
                                start: text_range(using, "bar").0,
                                end: text_range(using, "bar").1,
                            },
                        )
                    },
                ],
            },
        ],
    );
    let projects = vec![
        ProjectRecord {
            project: loaded.project.clone(),
            verdict: ProjectVerdict::Comparable {
                assets: ProjectAssetsStatus::NotChecked,
                sources: loaded
                    .parses
                    .paths()
                    .iter()
                    .cloned()
                    .zip(loaded.parses.texts().iter().cloned())
                    .collect(),
                comparison: Box::new(comparison),
                handlers: Box::default(),
            },
        },
        ProjectRecord {
            project: root.join("Erroring/Erroring.fsproj"),
            verdict: ProjectVerdict::Skipped(ProjectSkip::FcsErrors {
                files: vec![FcsErrorFile {
                    path: root.join("Erroring/E.fs"),
                    errors: vec![
                        fcs_error(39, "not defined", 3, 4),
                        fcs_error(39, "not defined", 3, 4),
                    ],
                }],
                in_no_file: vec![fcs_error(708, "no Yield", 1, 0)],
            }),
        },
        ProjectRecord {
            project: root.join("Uncertain/Uncertain.fsproj"),
            verdict: ProjectVerdict::Skipped(ProjectSkip::Load(LoadSkip::ProjectEvaluationFailed)),
        },
    ];
    let manifest = project_corpus_manifest(&projects, &root).expect("renders");
    assert_eq!(
        manifest.entries(),
        [
            "Erroring/Erroring.fsproj\tskipped fcs-errors files=1 errors=3",
            "Erroring/Erroring.fsproj E.fs:3:5 fcs-error\tFS0039 x2",
            "Erroring/Erroring.fsproj fcs-error in no file\tFS0708",
            "Synthetic.fsproj\tcomparable assets=not_checked",
            "Synthetic.fsproj A.fs\tcompared records=0 definitions=0",
            // Our own binder, which the oracle (given nothing for `A.fs`) is
            // silent about.
            "Synthetic.fsproj A.fs:2:5-8 \"foo\"\tunoracled-definition",
            // Three records: `bar`'s definition, the deferred `Shared` listed
            // below, and `foo`, which is unlisted and so a match.
            "Synthetic.fsproj B.fs\tcompared records=3 definitions=1",
            "Synthetic.fsproj B.fs:2:11-17 \"Shared\"\tproject-deferral qualified-access qualifier",
            "Uncertain/Uncertain.fsproj\tskipped load project-evaluation-failed",
        ]
        .map(String::from)
    );

    // Two projects compiling one file are separate facts: swapping their
    // results — a regression in one offset by an improvement in the other —
    // must move the manifest.
    let ProjectVerdict::Comparable {
        assets,
        sources,
        comparison,
        ..
    } = &projects[0].verdict
    else {
        unreachable!("built comparable above")
    };
    let mut declined = (**comparison).clone();
    for item in &mut declined.ledger {
        if let ItemOutcome::Match(graded, _) = item.outcome {
            item.outcome = ItemOutcome::Deferral {
                graded,
                served: ServedDecline::Unrecorded,
                cause: DeferralCause::Unexplained,
            };
        }
    }
    let pair = |first: &Comparison, second: &Comparison| {
        [("P.fsproj", first), ("Q.fsproj", second)]
            .map(|(name, comparison)| ProjectRecord {
                project: root.join(name),
                verdict: ProjectVerdict::Comparable {
                    assets: assets.clone(),
                    sources: sources.clone(),
                    comparison: Box::new(comparison.clone()),
                    handlers: Box::default(),
                },
            })
            .to_vec()
    };
    assert_ne!(
        project_corpus_manifest(&pair(comparison, &declined), &root),
        project_corpus_manifest(&pair(&declined, comparison), &root),
    );

    // A key is only host-independent relative to the root it was taken from,
    // so a project outside that root is refused rather than keyed absolutely.
    assert_eq!(
        project_corpus_manifest(&projects, Path::new("/elsewhere")),
        Err(ManifestError::OutsideRoot {
            path: loaded.project.clone(),
            root: PathBuf::from("/elsewhere"),
        })
    );
}

/// Count resolver matches for `file` by subtracting definitions and
/// listed FCS records from the file's total.
fn resolver_matches(manifest: &str, file: &str) -> usize {
    let compared = manifest
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{file}\tcompared ")))
        .unwrap_or_else(|| panic!("no compared line for {file} in {manifest}"));
    let field = |name: &str| -> usize {
        compared
            .split(' ')
            .find_map(|f| f.strip_prefix(&format!("{name}=")))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no {name}= in {compared:?}"))
    };
    let mut listed = 0;
    for line in manifest.lines() {
        let Some((key, values)) = line.split_once('\t') else {
            continue;
        };
        let Some(rest) = key.strip_prefix(&format!("{file}:")) else {
            continue;
        };
        if [
            " handlers ",
            " hover-type ",
            " references whole list",
            " fcs-error",
        ]
        .iter()
        .any(|kind| rest.contains(kind))
        {
            continue;
        }
        for value in values.split('\t') {
            let (outcome, n) = match value.rsplit_once(" x") {
                Some((outcome, n)) if n.parse::<usize>().is_ok() => {
                    (outcome, n.parse().expect("checked"))
                }
                _ => (value, 1),
            };
            let ours = ["unoracled-", "reverse-divergence"]
                .iter()
                .any(|p| outcome.starts_with(p));
            if !ours {
                listed += n;
            }
        }
    }
    field("records") - field("definitions") - listed
}

/// Compare the LSP's answers with FCS and check that the individual
/// results account for the totals in the report.
fn compare(loaded: &LoadedProject, fcs: &[FileUses]) -> Comparison {
    let comparison = compare_project_uses(loaded, fcs);
    assert_ledger_accounts_for_counts(loaded, &comparison);
    comparison
}

/// Check that the results in the manifest add up to the report's counts.
fn assert_ledger_accounts_for_counts(loaded: &LoadedProject, comparison: &Comparison) {
    // Recount independently of Comparison::record so that a mistake
    // in how it classifies a record shows up as a disagreement.
    let of = |pred: &dyn Fn(&ItemOutcome) -> bool| {
        comparison
            .ledger
            .iter()
            .filter(|item| pred(&item.outcome))
            .count()
    };
    let graded = |kind: Graded| {
        move |o: &ItemOutcome| {
            matches!(o, ItemOutcome::Match(g, _) | ItemOutcome::Divergence(g) if *g == kind)
                || matches!(o, ItemOutcome::Deferral { graded, .. } if *graded == kind)
        }
    };
    let set_aside = |kind: SetAside| move |o: &ItemOutcome| *o == ItemOutcome::SetAside(kind);
    assert_eq!(comparison.uses_considered, of(&graded(Graded::Project)));
    assert_eq!(
        comparison.assembly_uses_considered,
        of(&graded(Graded::Assembly))
    );
    assert_eq!(
        comparison.matches,
        of(&|o| matches!(o, ItemOutcome::Match(Graded::Project, _)))
    );
    assert_eq!(
        comparison.assembly_matches,
        of(&|o| matches!(o, ItemOutcome::Match(Graded::Assembly, _)))
    );
    assert_eq!(
        comparison.deferrals,
        of(&|o| matches!(
            o,
            ItemOutcome::Deferral {
                graded: Graded::Project,
                ..
            }
        ))
    );
    assert_eq!(
        comparison.assembly_deferrals,
        of(&|o| matches!(
            o,
            ItemOutcome::Deferral {
                graded: Graded::Assembly,
                ..
            }
        ))
    );
    assert_eq!(
        comparison.divergences.len(),
        of(&|o| *o == ItemOutcome::Divergence(Graded::Project))
    );
    assert_eq!(
        comparison.assembly_divergences.len(),
        of(&|o| *o == ItemOutcome::Divergence(Graded::Assembly))
    );
    assert_eq!(
        comparison.reverse_divergences.len(),
        of(&|o| *o == ItemOutcome::ReverseDivergence)
    );
    assert_eq!(
        comparison.unoracled_definitions,
        of(&|o| *o == ItemOutcome::UnoracledDefinition)
    );
    assert_eq!(
        comparison.unoracled_or_pattern_aliases,
        of(&|o| *o == ItemOutcome::UnoracledOrPatternAlias)
    );
    let s = &comparison.skipped_uses;
    for (count, kind) in [
        (s.definitions, SetAside::Definition),
        (s.zero_width, SetAside::ZeroWidth),
        (s.compiler_generated, SetAside::CompilerGenerated),
        (s.non_project_declarations, SetAside::NonProjectDeclaration),
        (
            s.out_of_project_declarations,
            SetAside::OutOfProjectDeclaration,
        ),
        (s.no_oracle_declaration, SetAside::NoOracleDeclaration),
        (s.ambiguous_oracle_range, SetAside::AmbiguousOracleRange),
        (s.shadowed_constructor_use, SetAside::ShadowedConstructorUse),
    ] {
        assert_eq!(count, of(&set_aside(kind)), "{kind:?}");
    }
    assert!(
        comparison
            .ledger
            .iter()
            .all(|item| loaded.parses.paths().contains(&item.file)),
        "every item is keyed by the loaded project's spelling of its file"
    );
}

#[test]
fn comparison_reports_reverse_only_project_resolution() {
    let src = "module B\nlet x = 1\nlet y = x\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let file = loaded.parses.paths()[0].clone();
    let (module_start, module_end) = text_range(src, "B");
    let (x_def_start, x_def_end) = nth_text_range(src, "x", 0);
    let (y_def_start, y_def_end) = text_range(src, "y");
    let (x_use_start, x_use_end) = nth_text_range(src, "x", 1);
    let comparison = compare(
        &loaded,
        &[FileUses {
            in_no_file: std::sync::Arc::default(),
            path: file.clone(),
            diagnostics: Vec::new(),
            uses: vec![
                ProjectUse {
                    name: "B".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: module_start,
                    end: module_end,
                    is_from_definition: true,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: module_start,
                        end: module_end,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "x".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: x_def_start,
                    end: x_def_end,
                    is_from_definition: true,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: x_def_start,
                        end: x_def_end,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
                ProjectUse {
                    name: "y".to_string(),
                    logical_name: None,
                    xml_doc_sig: None,
                    value: None,
                    start: y_def_start,
                    end: y_def_end,
                    is_from_definition: true,
                    is_compiler_generated: false,
                    signature: UseDecl::Unlocated,
                    implementation: UseDecl::Unlocated,
                    symbol_kind: None,
                    decl: UseDecl::InProject(DeclSite {
                        file: file.clone(),
                        start: y_def_start,
                        end: y_def_end,
                    }),
                    assembly: None,
                    full_name: None,
                    generic_arity: None,
                    is_constructor: false,
                    declaring: None,
                },
            ],
        }],
    );

    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences.len(), 1);
    assert_eq!(
        comparison.reverse_divergences[0].range,
        (x_use_start, x_use_end)
    );
    assert_eq!(
        comparison.reverse_divergences[0].covering_oracles,
        Vec::<String>::new()
    );
}

/// A skip reason should include the FCS diagnostics that explain it.
/// For example, “The type 'DumpedAssembly' is not defined” points to
/// a missing project reference even if many files failed to compile.
#[test]
fn an_oracle_error_skip_quotes_the_diagnostics() {
    let reason = fcs_error_skip_reason(
        &[
            FcsErrorFile {
                path: PathBuf::from("/proj/Corelib.fs"),
                errors: vec![
                    fcs_error(39, "The type 'DumpedAssembly' is not defined.", 10, 19),
                    fcs_error(39, "The type 'TypeInfo' is not defined.", 13, 10),
                ],
            },
            FcsErrorFile {
                path: PathBuf::from("/proj/CliType.fs"),
                errors: vec![fcs_error(
                    72,
                    "Lookup on object of indeterminate type",
                    4,
                    2,
                )],
            },
        ],
        &[],
    );
    assert!(
        reason.starts_with("2 files had FCS error diagnostics (3 errors): "),
        "the counts lead: {reason}"
    );
    assert!(
        reason.contains("Corelib.fs:10:19 FS0039 The type 'DumpedAssembly' is not defined."),
        "the first error is quoted with its site: {reason}"
    );
    assert!(
        reason.contains("CliType.fs:4:2 FS0072"),
        "a later file's error is quoted too, so one noisy file cannot crowd out \
         the rest: {reason}"
    );
}

/// If FCS reports an error without a file, count it once for the
/// project and quote it without a source location.
#[test]
fn an_oracle_error_in_no_file_is_counted_once() {
    let in_no_file: Arc<[FcsDiagnostic]> = Arc::from(vec![fcs_error(
        708,
        "This control construct may only be used if the computation expression builder defines a 'Yield' method",
        1,
        0,
    )]);
    let a = FileUses {
        path: PathBuf::from("/proj/A.fs"),
        diagnostics: Vec::new(),
        uses: Vec::new(),
        in_no_file: Arc::clone(&in_no_file),
    };
    assert!(
        a.has_error_diagnostics() && a.error_diagnostics().next().is_none(),
        "a file with no error of its own is erroring through the project's"
    );
    let files = [FcsErrorFile {
        path: PathBuf::from("/proj/B.fs"),
        errors: vec![fcs_error(39, "The type 'X' is not defined.", 3, 4)],
    }];
    let reason = fcs_error_skip_reason(&files, &in_no_file);
    assert!(
        reason.starts_with("1 files had FCS error diagnostics (2 errors): "),
        "the error in no file is counted once: {reason}"
    );
    assert_eq!(reason.matches("FS0708").count(), 1, "quoted once: {reason}");
    assert!(
        reason.contains("(in no file) FS0708") && !reason.contains("A.fs"),
        "quoted without a site: {reason}"
    );
    assert!(reason.contains("B.fs:3:4 FS0039"), "{reason}");
}

/// Quote only the first few FCS errors and count the rest.
#[test]
fn an_oracle_error_skip_bounds_what_it_quotes() {
    let files: Vec<FcsErrorFile> = (0..20)
        .map(|i| FcsErrorFile {
            path: PathBuf::from(format!("/proj/F{i}.fs")),
            errors: vec![fcs_error(39, &format!("undefined thing {i}"), 1, 1)],
        })
        .collect();
    let reason = fcs_error_skip_reason(&files, &[]);
    assert!(
        reason.starts_with("20 files had FCS error diagnostics (20 errors): "),
        "{reason}"
    );
    let quoted = reason.matches(" FS0039 ").count();
    assert!(
        (1..=5).contains(&quoted),
        "expected a bounded quote, got {quoted} in {reason}"
    );
    assert!(
        reason.ends_with(&format!("(+{} more)", 20 - quoted)),
        "the unquoted tail must be counted: {reason}"
    );
}

fn fcs_error(number: i32, message: &str, line: u32, col: u32) -> FcsDiagnostic {
    FcsDiagnostic {
        severity: "Error".to_string(),
        message: message.to_string(),
        error_number: number,
        range: FcsRange {
            file: String::new(),
            start: FcsPos { line, col },
            end: FcsPos { line, col },
        },
    }
}

/// A single oracle can check the same project twice. If the inputs
/// haven't changed, both requests must give the same result.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn one_oracle_answers_every_real_project_of_a_run() {
    let (_tmp, project) = tiny_project();
    let loaded = load_lsp_project(&project).expect("project should load");
    let mut oracle = UsesProjectOracle::default();
    let first = oracle.uses_project(&loaded).expect("the first project");
    let second = oracle.uses_project(&loaded).expect("the next project");
    assert_eq!(
        first, second,
        "repeating the check should give the same result"
    );
}

/// Replace a referenced DLL between requests and restore its original
/// modification time. The second check should report that a type from the
/// first DLL is missing, even though the file's path and timestamp match.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn a_real_projects_reference_rewritten_in_place_is_read() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("Real.fsproj");
    write(
        &project,
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"A.fs\" />\n  </ItemGroup>\n</Project>\n",
    );
    write(
        &tmp.path().join("A.fs"),
        "module A\nlet z = FSharp.Compiler.Text.Range.Zero\n",
    );
    let mut loaded = load_lsp_project(&project).expect("project should load");
    let mut oracle = UsesProjectOracle::default();
    let dotnet_root = PathBuf::from(
        std::env::var_os("DOTNET_ROOT").expect("DOTNET_ROOT (run under `nix develop`)"),
    );
    // The newest of `dir`'s entries for which `pick` names a directory.
    let newest = |dir: PathBuf, pick: &dyn Fn(PathBuf) -> PathBuf| -> PathBuf {
        fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .map(|e| pick(e.expect("an entry").path()))
            .filter(|p| p.is_dir())
            .max()
            .unwrap_or_else(|| panic!("no .NET 10 entry under {}", dir.display()))
    };
    let pack = newest(
        dotnet_root.join("packs").join("Microsoft.NETCore.App.Ref"),
        &|v| v.join("ref").join("net10.0"),
    );
    let fsharp = newest(dotnet_root.join("sdk"), &|v| {
        if v.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("10."))
        {
            v.join("FSharp")
        } else {
            PathBuf::new()
        }
    });
    let lib = tmp.path().join("lib").join("Lib.dll");
    fs::create_dir_all(lib.parent().expect("a parent")).expect("mkdir");
    // Bytes, not a copy: a copy keeps the SDK's read-only mode, and the file
    // is rewritten below.
    let put = |from: &str| {
        fs::write(
            &lib,
            fs::read(fsharp.join(from)).expect("read an SDK assembly"),
        )
        .expect("write the referenced assembly");
    };
    put("FSharp.Compiler.Service.dll");
    let stamp = fs::metadata(&lib)
        .and_then(|m| m.modified())
        .expect("modification time");
    loaded.fcs_extra_refs = fs::read_dir(&pack)
        .expect("read the reference pack")
        .map(|e| e.expect("an entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "dll"))
        .chain([fsharp.join("FSharp.Core.dll"), lib.clone()])
        .collect();
    let errors = |json: &str| -> Vec<i64> {
        let v: serde_json::Value = serde_json::from_str(json).expect("JSON");
        v["Files"]
            .as_array()
            .expect("Files")
            .iter()
            .chain(std::iter::once(&v))
            .flat_map(|f| f["Diagnostics"].as_array().cloned().unwrap_or_default())
            .filter(|d| d["Severity"] == "Error")
            .map(|d| d["ErrorNumber"].as_i64().expect("ErrorNumber"))
            .collect()
    };
    let before = oracle.uses_project(&loaded).expect("the first check");
    assert_eq!(
        errors(&before),
        Vec::<i64>::new(),
        "the type resolves in the reference: {before}"
    );
    put("FSharp.Core.dll");
    fs::File::options()
        .write(true)
        .open(&lib)
        .and_then(|f| f.set_modified(stamp))
        .expect("restore the modification time");
    let after = oracle.uses_project(&loaded).expect("the second check");
    assert!(
        errors(&after).contains(&39),
        "the rewritten reference does not hold the type: {after}"
    );
}

#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn tiny_project_matches_fcs() {
    let (_tmp, project) = tiny_project();
    let loaded = load_lsp_project(&project).expect("project should load");
    let json = UsesProjectOracle::default()
        .uses_project(&loaded)
        .expect("fcs-dump uses-project-batch");
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources).expect("parse FCS uses");
    let comparison = compare(&loaded, &fcs);
    assert_eq!(comparison.fcs_error_files, Vec::<FcsErrorFile>::new());
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
    assert!(
        comparison.uses_considered > 0,
        "fixture should exercise at least one project-declared use"
    );
    assert!(
        comparison.matches > 0,
        "fixture should produce at least one exact match"
    );
}

/// Compare the branches the build compiles. FCS defines `EDITING`
/// when it checks a single file. In [this project](editing_branch_project),
/// checking `B.fs` that way would require a string where the build of
/// `A.fs` provides an integer.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn uses_project_records_read_the_branch_the_build_compiled() {
    let (_tmp, project) = editing_branch_project();
    let loaded = load_lsp_project(&project).expect("project should load");
    let json = UsesProjectOracle::default()
        .uses_project(&loaded)
        .expect("fcs-dump uses-project-batch");
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources).expect("parse FCS uses");
    let errors: Vec<_> = fcs
        .iter()
        .flat_map(|f| f.error_diagnostics().chain(f.errors_in_no_file()))
        .collect();
    assert!(
        errors.is_empty(),
        "no file record holds an error: {errors:?}"
    );
    let named = |n: &str| {
        fcs.iter()
            .flat_map(|f| f.uses.iter())
            .any(|u| u.full_name.as_deref() == Some(&format!("B.{n}")))
    };
    assert!(
        named("onlyBuild"),
        "the build's branch is recorded: {fcs:#?}"
    );
    assert!(!named("onlyEditing"), "the EDITING branch is not: {fcs:#?}");

    let comparison = compare(&loaded, &fcs);
    assert_eq!(comparison.fcs_error_files, Vec::<FcsErrorFile>::new());
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
    assert!(
        comparison.matches > 0,
        "the LSP and FCS should agree on `A.x` in the build of `B.fs`"
    );
}

/// Several tests can start `fcs-dump` at once and get an answer from each
/// process.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn concurrent_callers_each_get_a_working_oracle() {
    // A separate build per caller could replace FSharp.Core on disk
    // while another process was trying to load it.
    const CALLERS: usize = 8;
    let (_tmp, project) = tiny_project();
    let start = std::sync::Barrier::new(CALLERS);
    std::thread::scope(|s| {
        let calls: Vec<_> = (0..CALLERS)
            .map(|_| {
                s.spawn(|| {
                    // A `LoadedProject` holds syntax trees, which are not `Sync`.
                    let loaded = load_lsp_project(&project).expect("project should load");
                    start.wait();
                    UsesProjectOracle::default()
                        .uses_project(&loaded)
                        .map(|_| ())
                })
            })
            .collect();
        for call in calls {
            call.join()
                .expect("oracle thread panicked")
                .expect("fcs-dump uses-project-batch");
        }
    });
}

/// At `[<Alias>]` the general symbol report can include both the type
/// abbreviation and the underlying constructor. Check that the runner
/// can compare the attribute without treating that pair as ambiguous.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn alias_attribute_project_matches_fcs() {
    let (_tmp, project) = alias_attribute_project();
    let loaded = load_lsp_project(&project).expect("project should load");
    let json = UsesProjectOracle::default()
        .uses_project(&loaded)
        .expect("fcs-dump uses-project-batch");
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources).expect("parse FCS uses");
    let comparison = compare(&loaded, &fcs);
    assert_eq!(comparison.fcs_error_files, Vec::<FcsErrorFile>::new());
    assert_eq!(comparison.divergences, Vec::new());
    assert_eq!(comparison.assembly_divergences, Vec::new());
    assert_eq!(comparison.reverse_divergences, Vec::new());
    assert!(
        comparison.attribute_commits_compared > 0,
        "expected to compare the attribute type with FCS"
    );
    assert!(
        comparison.skipped_uses.shadowed_constructor_use > 0,
        "expected the comparison to skip the constructor when FCS also reports the type"
    );
    assert_eq!(
        comparison.skipped_uses.ambiguous_oracle_range, 0,
        "each range should have one answer after we exclude the constructor"
    );
}

/// Check the actual ranges FCS gives us. The record for `s.Length`
/// covers the entire expression, and the inferred member occupies
/// just `Length`. The runner should still compare them.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn fcs_reports_a_member_access_over_a_span_our_key_ends() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("B.fs");
    let src = member_access_source();
    write(&path, src);
    let mut loaded = bcl_loaded_project(src);
    loaded.project = tmp.path().join("Synthetic.fsproj");
    loaded.parses = ProjectParses::new(vec![ParsedItem {
        file: loaded.parses.files()[0].clone(),
        path: path.clone(),
        text: loaded.parses.texts()[0].clone(),
        source: loaded.parses.sources()[0].clone(),
    }]);

    let json = UsesProjectOracle::default()
        .uses_project(&loaded)
        .expect("fcs-dump uses-project-batch");
    let sources = vec![(path.clone(), loaded.parses.texts()[0].clone())];
    let fcs = parse_project_uses(&json, &sources).expect("parse FCS uses");

    let member = text_range(src, "Length");
    let reported: Vec<(usize, usize)> = fcs
        .iter()
        .flat_map(|f| f.uses.iter())
        .filter(|u| u.name == "Length")
        .map(|u| (u.start, u.end))
        .collect();
    assert_eq!(
        reported,
        vec![text_range(src, "s.Length")],
        "FCS reports the member over the whole access, not the name alone"
    );
    assert!(
        reported[0].0 < member.0 && reported[0].1 == member.1,
        "the spans share their end and nothing else: oracle {reported:?}, ours {member:?}"
    );

    // Check the comparison count here. FCS uses netstandard by default
    // while this fixture uses System.Runtime. The corpus runner checks
    // assembly identity with the same references on both sides.
    let comparison = compare(&loaded, &fcs);
    assert_eq!(comparison.fcs_error_files, Vec::<FcsErrorFile>::new());
    assert_eq!(
        comparison.member_commits_compared, 1,
        "expected to compare the inferred member with FCS"
    );
}

/// FCS distinguishes `s.Substring(1)` from `s.Substring(1, 1)` by
/// including parameter types in each overload's XML documentation ID.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn fcs_names_the_overload_a_referenced_member_use_bound() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("B.fs");
    let src = "module B\nlet s = \"hi\"\nlet t = s.Substring(1)\nlet u = s.Substring(1, 1)\n";
    write(&path, src);
    let mut loaded = bcl_loaded_project(src);
    loaded.project = tmp.path().join("Synthetic.fsproj");
    loaded.parses = ProjectParses::new(vec![ParsedItem {
        file: loaded.parses.files()[0].clone(),
        path: path.clone(),
        text: loaded.parses.texts()[0].clone(),
        source: loaded.parses.sources()[0].clone(),
    }]);

    let json = UsesProjectOracle::default()
        .uses_project(&loaded)
        .expect("fcs-dump uses-project-batch");
    let sources = vec![(path.clone(), loaded.parses.texts()[0].clone())];
    let fcs = parse_project_uses(&json, &sources).expect("parse FCS uses");
    let signatures: Vec<Option<&str>> = fcs
        .iter()
        .flat_map(|f| f.uses.iter())
        .filter(|u| u.name == "Substring")
        .map(|u| u.xml_doc_sig.as_deref())
        .collect();
    assert_eq!(
        signatures,
        vec![
            Some("M:System.String.Substring(System.Int32)"),
            Some("M:System.String.Substring(System.Int32,System.Int32)"),
        ]
    );
}

/// Compare the LSP and FCS on real projects using the same settings as
/// the command-line runner. Set `BORZOI_PROJECT_CORPUS` to a directory
/// or `BORZOI_PROJECT_LIST` to a list of project paths. See
/// `docs/project-corpus-diff-runner.md` for the optional limits.
#[test]
#[ignore = "project corpus sweep; set BORZOI_PROJECT_CORPUS or BORZOI_PROJECT_LIST"]
fn project_corpus_resolution_diff() {
    let config =
        corpus_runner_config_from_env().expect("invalid limits for the project comparison");
    let projects = project_candidates_from_env().expect("project corpus runner settings are valid");
    let options = ProjectCorpusRunOptions {
        hostfxr_helper: hostfxr_helper(),
        ..project_corpus_run_options_from_env().expect("project corpus options are valid")
    };
    let run = run_project_corpus_diff_with_options(projects, options);
    eprint!("{}", render_project_corpus_run_report(&run));
    write_json_report_if_requested(&run.summary);

    check_project_corpus_run(&run, &config).unwrap_or_else(|err| {
        panic!("{err}\n{}", run.summary.render_text_report());
    });
}

fn write_json_report_if_requested(summary: &CorpusSummary) {
    let Some(path) = std::env::var_os("BORZOI_PROJECT_REPORT_JSONL") else {
        return;
    };
    write_json_report_line(&PathBuf::from(path), summary)
        .expect("write BORZOI_PROJECT_REPORT_JSONL");
}

/// When resolution of `Foo.Bar.baz` stops at `Foo`, show which `open`
/// declarations could affect the result. In this example the trace flags
/// `open type Opaque` and records no effect for `open System`.
#[test]
fn explain_token_reports_the_opaque_open_of_a_deferred_head() {
    let src = "module M\nopen System\nopen type Opaque\nlet v = Foo.Bar.baz\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let (head, _) = text_range(src, "Foo.Bar.baz");
    let exp = explain_token(&loaded, 0, head);

    assert!(
        matches!(exp.resolution, Some(Resolution::Deferred(_))),
        "the dotted head must defer; got {:?}",
        exp.resolution
    );
    assert_eq!(exp.opens.len(), 2, "two opens in the file");

    let system = &exp.opens[0];
    assert_eq!(system.path, vec!["System".to_string()]);
    assert!(!system.is_type);
    assert!(
        !system.opacity.perturbs_resolution(),
        "expected no flags for `open System` in this project"
    );

    let opaque = &exp.opens[1];
    assert!(opaque.is_type);
    assert_eq!(opaque.path, vec!["Opaque".to_string()]);
    assert!(opaque.opacity.perturbs_resolution());

    // List candidates even if their scope doesn't include this token.
    let perturbing = exp.perturbing_opens();
    assert_eq!(perturbing.len(), 1);
    assert_eq!(perturbing[0].path, vec!["Opaque".to_string()]);

    let report = exp.render();
    assert!(
        report.contains("open type Opaque") && report.contains("PERTURBS"),
        "the rendered dump must name the perturbing open:\n{report}"
    );
    assert!(
        report.contains("HEAD") && report.contains("TAIL"),
        "explain the difference between the first name and a later member in a path:\n{report}"
    );
    // An open with no flags can still affect how a particular name resolves.
    assert!(
        report.contains("no modeled per-open effect"),
        "report that the trace saw no effect for this open:\n{report}"
    );
    assert!(
        !report.contains("— clean"),
        "the render must not claim an open is `clean`:\n{report}"
    );
}

/// The LSP needs the type of `value` before it can resolve `value.Member`.
/// The trace should list `open type Opaque` and explain that it can't
/// tell whether an earlier `open` affected this use or was even in scope.
#[test]
fn explain_token_does_not_blame_an_open_for_a_member_tail_defer() {
    let src = "module M\nopen type Opaque\nlet f value = value.Member\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let (tail, _) = text_range(src, "Member");
    let exp = explain_token(&loaded, 0, tail);

    // The member tail defers pending inference — not because of the open.
    assert!(
        matches!(exp.resolution, Some(Resolution::Deferred(_))),
        "the member tail defers; got {:?}",
        exp.resolution
    );

    // The trace still lists the earlier open.
    assert_eq!(
        exp.perturbing_opens().len(),
        1,
        "expected `open type Opaque` in the list of candidates"
    );

    let report = exp.render();
    assert!(
        report.contains("TAIL") && report.contains("regardless"),
        "explain that `value.Member` needs type inference even without any opens:\n{report}"
    );
    assert!(
        report.contains("block"),
        "explain that an earlier `open` may be in a different block:\n{report}"
    );
}

/// Even in a file without any `open` declarations, the trace should
/// explain why `value.Member` might have to wait for type inference.
#[test]
fn explain_token_notes_a_deferred_tail_even_with_no_opens() {
    let src = "module M\nlet f value = value.Member\n";
    let loaded = synthetic_loaded_project(src, AssemblyEnv::default());
    let (tail, _) = text_range(src, "Member");
    let exp = explain_token(&loaded, 0, tail);

    assert!(
        matches!(exp.resolution, Some(Resolution::Deferred(_))),
        "the member tail defers; got {:?}",
        exp.resolution
    );
    assert!(exp.opens.is_empty(), "the file has no opens");

    let report = exp.render();
    assert!(
        report.contains("opens: (none)"),
        "the dump must record that there are no opens:\n{report}"
    );
    // The note still fires and carries the per-token caveats.
    assert!(
        report.contains("Deferred") && report.contains("TAIL") && report.contains("regardless"),
        "the deferred-token note must fire even with no opens:\n{report}"
    );
}

/// After `open Demo`, `Widget.Value` can mean `Demo.Widget.Value`.
/// The trace calls this change to the lookup order `added_reading`,
/// and should show it even when no other flag applies.
#[test]
fn explain_token_flags_a_reading_adding_namespace_open() {
    let src = "module M\nopen Demo\nlet v = Widget.Value\n";
    let loaded = synthetic_loaded_project(src, synthetic_assembly_env());
    let (tok, _) = text_range(src, "Widget.Value");
    let exp = explain_token(&loaded, 0, tok);

    let demo = exp
        .opens
        .iter()
        .find(|o| o.path == vec!["Demo".to_string()])
        .expect("open Demo is traced");
    assert!(
        demo.opacity.added_reading,
        "open Demo added the reading `Demo`"
    );
    assert!(
        demo.opacity.perturbs_resolution(),
        "the trace should flag `open Demo` because it changes the lookup order"
    );
    // Only the lookup order changed.
    assert!(!demo.opacity.opaque_value);
    assert!(!demo.opacity.opaque_dotted);
    assert!(!demo.opacity.unmodelled);
    assert!(!demo.opacity.staled_earlier);
    assert!(!demo.opacity.imported_deferred);

    let report = exp.render();
    assert!(
        report.contains("open Demo") && report.contains("added_reading"),
        "the report should show `added_reading` for `open Demo`:\n{report}"
    );
}

/// Print the LSP's resolution of a token and the effects of each `open`
/// in the file to stderr. The trace lists possible explanations. To
/// check one, try removing an earlier `open` in scope and run it again.
///
/// For example, to inspect line 42, column 17 of `Orders.fs` in a
/// restored project, run the following from the repository root.
///
/// ```sh
/// BORZOI_EXPLAIN_PROJECT=/path/to/Shop.fsproj BORZOI_EXPLAIN_FILE=Orders.fs \
/// BORZOI_EXPLAIN_LINE=42 BORZOI_EXPLAIN_COL=17 \
///   nix develop -c cargo test -p borzoi-corpus-diff --test project_resolution \
///   explain_token_at_position -- --ignored --nocapture
/// ```
///
/// Lines and UTF-16 columns start at 1. If several files have the same
/// name, include enough of the path to identify one, e.g. `src/Orders.fs`.
#[test]
#[ignore = "explain one token; set BORZOI_EXPLAIN_PROJECT/FILE/LINE/COL"]
fn explain_token_at_position() {
    let Some(project) = std::env::var_os("BORZOI_EXPLAIN_PROJECT") else {
        eprintln!(
            "set BORZOI_EXPLAIN_PROJECT to a restored .fsproj and BORZOI_EXPLAIN_FILE \
             to a unique source path or suffix. Set BORZOI_EXPLAIN_LINE and \
             BORZOI_EXPLAIN_COL to the line and UTF-16 column, both starting at 1."
        );
        return;
    };
    // The MSBuild evaluator requires an absolute project path.
    let project = std::fs::canonicalize(PathBuf::from(&project))
        .unwrap_or_else(|e| panic!("canonicalize {}: {e}", PathBuf::from(&project).display()));
    let file_arg = std::env::var("BORZOI_EXPLAIN_FILE").expect("set BORZOI_EXPLAIN_FILE");
    let line: u32 = std::env::var("BORZOI_EXPLAIN_LINE")
        .expect("set BORZOI_EXPLAIN_LINE")
        .parse()
        .expect("BORZOI_EXPLAIN_LINE is a 1-based line number");
    let col: u32 = std::env::var("BORZOI_EXPLAIN_COL")
        .expect("set BORZOI_EXPLAIN_COL")
        .parse()
        .expect("BORZOI_EXPLAIN_COL is a 1-based column");

    let loaded = load_lsp_project(&project)
        .unwrap_or_else(|skip| panic!("load {}: {skip:?}", project.display()));

    let file_idx = select_explain_file(loaded.parses.paths(), &file_arg);

    let text = &loaded.parses.texts()[file_idx];
    let pos = Position {
        line: line.saturating_sub(1),
        character: col.saturating_sub(1),
    };
    let byte = position_to_offset(text, pos);
    let exp = explain_token(&loaded, file_idx, byte);
    eprintln!(
        "{} @ {line}:{col} (byte {byte})\n{}",
        loaded.parses.paths()[file_idx].display(),
        exp.render()
    );
}

/// Find a unique file by its trailing path components. For example,
/// `Foo.fs` takes priority over `MyFoo.fs`. If no path ends with the
/// given components, try a substring search. Panic if neither search
/// finds a file or the first search with results finds several.
fn select_explain_file(paths: &[PathBuf], file_arg: &str) -> usize {
    let matching = |pred: &dyn Fn(&PathBuf) -> bool| -> Vec<usize> {
        paths
            .iter()
            .enumerate()
            .filter(|(_, p)| pred(p))
            .map(|(i, _)| i)
            .collect()
    };
    let names = |idxs: &[usize]| -> Vec<&PathBuf> { idxs.iter().map(|&i| &paths[i]).collect() };

    let suffix = matching(&|p| p.ends_with(file_arg));
    match suffix.as_slice() {
        [i] => return *i,
        [] => {}
        many => panic!(
            "BORZOI_EXPLAIN_FILE={file_arg:?} matches {} files by path suffix: {:?}",
            many.len(),
            names(many)
        ),
    }

    let substr = matching(&|p| p.to_string_lossy().contains(file_arg));
    match substr.as_slice() {
        [i] => *i,
        [] => panic!("no file matching {file_arg:?}; files: {paths:?}"),
        many => panic!(
            "BORZOI_EXPLAIN_FILE={file_arg:?} matches {} files by substring: {:?}; \
             pass a more specific path suffix",
            many.len(),
            names(many)
        ),
    }
}

/// Return the byte range of the name between `[<` and `>]`.
fn attribute_name_range(src: &str) -> (usize, usize) {
    let open = src.find("[<").expect("cell has an attribute");
    let start = open + 2;
    let end = src[start..].find(">]").expect("attribute is closed") + start;
    (start, end)
}

/// A generated project with one source file and one attribute use.
struct AttrCell {
    /// The declaration under test, such as `multi-ctor`.
    kind: &'static str,
    label: String,
    src: String,
}

/// Build an F# declaration for the given name.
type AttrDeclTemplate = fn(&str) -> String;

/// Generate examples for each kind of declaration and each combination
/// of declared and written names. For instance, if both `Mark` and
/// `MarkAttribute` exist, `[<Mark>]` should resolve to `MarkAttribute`.
/// Some examples deliberately contain type errors.
fn attribute_matrix() -> Vec<AttrCell> {
    let decl_kinds: [(&str, AttrDeclTemplate); 5] = [
        ("class", |n| {
            format!("type {n}() =\n    inherit System.Attribute()\n")
        }),
        ("generic", |n| {
            format!("type {n}<'T>() =\n    inherit System.Attribute()\n")
        }),
        // Two constructors: the constructor record at the attribute's range
        // cannot name a unique declaration, so the entity record must be the
        // one that grades the site.
        ("multi-ctor", |n| {
            format!("type {n}(x: int) =\n    inherit System.Attribute()\n    new () = {n}(0)\n")
        }),
        // The #226 shape: the written name is an abbreviation, so the entity
        // record names the abbreviation and the constructor record names the
        // target — two records, two declarations, one range.
        ("abbrev", |n| {
            format!("type {n}Base() =\n    inherit System.Attribute()\n\ntype {n} = {n}Base\n")
        }),
        ("exception", |n| format!("exception {n} of string\n")),
    ];
    let names = ["Mark", "MarkAttribute"];
    let writtens = ["Mark", "MarkAttribute"];

    let mut cells = Vec::new();
    // Declaring both names lets us check which one F# tries first.
    // For [<Mark>], MarkAttribute takes precedence over Mark. For
    // [<MarkAttribute>], lookup of MarkAttributeAttribute fails and
    // F# falls back to MarkAttribute.
    for written in &writtens {
        let mut src = String::from("module Test\n\n");
        src.push_str("type Mark() =\n    inherit System.Attribute()\n\n");
        src.push_str("type MarkAttribute() =\n    inherit System.Attribute()\n\n");
        src.push_str(&format!("[<{written}>]\nlet x = 5\n"));
        cells.push(AttrCell {
            kind: "contested",
            label: format!("contested-written{written}"),
            src,
        });
    }
    for (kind, template) in &decl_kinds {
        for name in &names {
            for written in &writtens {
                let mut src = String::from("module Test\n\n");
                src.push_str(&template(name));
                src.push('\n');
                src.push_str(&format!("[<{written}>]\nlet x = 5\n"));
                cells.push(AttrCell {
                    kind,
                    label: format!("{kind}-decl{name}-written{written}"),
                    src,
                });
            }
        }
    }
    cells
}

/// Ask FCS for the uses in one generated project. Give each project
/// its own directory because FCS caches files by path.
fn fixture_uses_json(loaded: &LoadedProject) -> String {
    // Reuse one process to avoid loading FCS for every example. It
    // pairs replies with requests in order, so send one at a time.
    static ORACLE: OnceLock<Mutex<UsesProjectOracle>> = OnceLock::new();
    ORACLE
        .get_or_init(|| Mutex::new(UsesProjectOracle::for_fixtures()))
        .lock()
        .expect("batch oracle mutex")
        .uses_project(loaded)
        .unwrap_or_else(|e| panic!("fcs-dump uses-project-batch: {e}"))
}

/// Three comparisons of one generated project with FCS.
struct AttrCellOutcome {
    /// The ordinary corpus comparison. It skips files with FCS errors.
    runner: Comparison,
    /// Compare the uses FCS reported even if the file contains errors.
    /// Only check the forward direction for those files. FCS may have
    /// omitted some uses while recovering from errors.
    forward: Comparison,
    /// The same comparison limited to the attribute name, so a use in
    /// the declaration can't make an unchecked attribute look covered.
    forward_at_attr: Comparison,
    fcs: Vec<FileUses>,
}

/// The version of FSharp.Core available in the dev shell's `NUGET_PACKAGES`.
const RESTORED_FSHARP_CORE_VERSION: &str = "10.1.204";

/// A framework whose reference pack is available in the dev shell.
const RESTORED_TFM: &str = "net10.0";

/// Write a project and an assets file under `dir`. The caller supplies
/// `A.fs`. The project uses the framework and FSharp.Core from the
/// dev shell, so it needs no separate restore.
fn write_restored_project(dir: &Path) -> PathBuf {
    let project = dir.join("AttrCell.fsproj");
    write(
        &project,
        &format!(
            "<Project>\n  <PropertyGroup>\n    <TargetFramework>{RESTORED_TFM}</TargetFramework>\n  \
             </PropertyGroup>\n  <ItemGroup>\n    <Compile Include=\"A.fs\" />\n  </ItemGroup>\n\
             </Project>\n"
        ),
    );
    let packages = std::env::var_os("NUGET_PACKAGES")
        .map(PathBuf::from)
        .expect("NUGET_PACKAGES unset (run under `nix develop`, which vendors FSharp.Core there)");
    let fsharp_core = format!("FSharp.Core/{RESTORED_FSHARP_CORE_VERSION}");
    let fsharp_core_dll = "lib/netstandard2.1/FSharp.Core.dll";
    let fsharp_core_dir = format!("fsharp.core/{RESTORED_FSHARP_CORE_VERSION}");
    assert!(
        packages
            .join(&fsharp_core_dir)
            .join(fsharp_core_dll)
            .is_file(),
        "{} holds no {fsharp_core_dir}/{fsharp_core_dll}",
        packages.display()
    );
    write(
        &dir.join("obj").join("project.assets.json"),
        &serde_json::to_string_pretty(&serde_json::json!({
            "version": 3,
            "targets": {
                RESTORED_TFM: {
                    fsharp_core.as_str(): {
                        "type": "package",
                        "compile": { fsharp_core_dll: {} }
                    }
                }
            },
            "libraries": {
                fsharp_core.as_str(): { "type": "package", "path": fsharp_core_dir }
            },
            "packageFolders": { packages.to_str().expect("utf-8 NUGET_PACKAGES"): {} },
            "project": {
                "frameworks": {
                    RESTORED_TFM: { "frameworkReferences": { "Microsoft.NETCore.App": {} } }
                }
            }
        }))
        .expect("assets json"),
    );
    project
}

/// Check that both FCS and the LSP can use the fixture's framework
/// references and FSharp.Core.
fn assert_references_resolved(loaded: &LoadedProject, label: &str) {
    match &loaded.project_assets {
        ProjectAssetsStatus::Resolved {
            package_dlls: 1,
            framework_dlls,
            project_refs: 0,
            ..
        } if *framework_dlls > 0 => {}
        other => panic!(
            "cell {label}: the restore output should resolve to the framework pack and \
             FSharp.Core, got {other:?}"
        ),
    }
    assert!(
        !loaded.assembly_env.identities_incomplete(),
        "cell {label}: the env is incomplete, so its answers rest on references it did not read"
    );
    for dll in ["FSharp.Core.dll", "System.Runtime.dll"] {
        assert!(
            loaded.fcs_extra_refs.iter().any(|p| p.ends_with(dll)),
            "cell {label}: the oracle's reference set has no {dll}: {:?}",
            loaded.fcs_extra_refs
        );
    }
}

/// Compare one attribute example in its own project.
fn run_attribute_cell(cell: &AttrCell) -> AttrCellOutcome {
    // Keep declarations such as [<AutoOpen>] from affecting the next example.
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = write_restored_project(tmp.path());
    write(&tmp.path().join("A.fs"), &cell.src);
    let loaded = load_lsp_project(&project)
        .unwrap_or_else(|e| panic!("cell {} should load: {e:?}", cell.label));
    // A referenced MarkAttribute can take precedence over a local Mark.
    // Both sides must see the same references even for a local declaration.
    assert_references_resolved(&loaded, &cell.label);
    let json = fixture_uses_json(&loaded);
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources)
        .unwrap_or_else(|e| panic!("cell {}: parse FCS uses: {e:?}", cell.label));
    let runner = compare(&loaded, &fcs);
    let mut relaxed = fcs.clone();
    for file in &mut relaxed {
        file.diagnostics.clear();
        file.in_no_file = std::sync::Arc::default();
    }
    let forward = compare(&loaded, &relaxed);
    let attr = attribute_name_range(&cell.src);
    let mut only_attr = relaxed.clone();
    for file in &mut only_attr {
        file.uses.retain(|u| (u.start, u.end) == attr);
    }
    let forward_at_attr = compare(&loaded, &only_attr);
    AttrCellOutcome {
        runner,
        forward,
        forward_at_attr,
        fcs,
    }
}

/// Count FCS records at exactly `range`. Return the number of
/// non-constructors first, then the number of constructors.
fn records_at(fcs: &[FileUses], range: (usize, usize)) -> (usize, usize) {
    let at = fcs
        .iter()
        .flat_map(|f| f.uses.iter())
        .filter(|u| (u.start, u.end) == range);
    let mut constructors = 0;
    let mut named = 0;
    for u in at {
        if u.is_constructor {
            constructors += 1;
        } else {
            named += 1;
        }
    }
    (named, constructors)
}

/// Check attribute names against the same FCS records the corpus runner
/// uses. For example, FCS can report both an abbreviation and a
/// constructor at `[<Alias>]`. The separate `attrs` command only reports
/// the type, so it cannot test how we handle that pair.
///
/// For each example that compiles, check that the LSP resolves the
/// attribute and agrees with FCS. Check the attribute's own range since
/// `inherit System.Attribute()` can also produce a type and a constructor
/// at the same location.
///
/// When an example has type errors, check only the uses FCS reports.
/// For example, if a file declares only `Mark` but uses `[<MarkAttribute>]`,
/// FCS can omit that use entirely. This test cannot detect an incorrect
/// resolution at such a site.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn generated_attribute_shapes_agree_with_the_project_use_stream() {
    let cells = attribute_matrix();
    eprintln!("attribute uses-project sweep: {} cells", cells.len());

    let mut attribute_commits = 0usize;
    let mut crowded_cells = 0usize;
    // Track which kinds we checked with and without type errors.
    let mut clean_kinds: BTreeSet<&str> = BTreeSet::new();
    let mut erroring_kinds: BTreeSet<&str> = BTreeSet::new();
    let all_kinds: BTreeSet<&str> = cells.iter().map(|c| c.kind).collect();
    let mut errored: Vec<&str> = Vec::new();

    for cell in &cells {
        let outcome = run_attribute_cell(cell);
        // Apply each check whenever we have the evidence it needs.
        let clean = outcome.runner.fcs_error_files.is_empty()
            && outcome.runner.fcs_errors_in_no_file.is_empty();
        let attr = attribute_name_range(&cell.src);
        let (named, constructors) = records_at(&outcome.fcs, attr);
        let fcs_reported_attribute = named + constructors > 0;
        let graded_at_attr = outcome.forward_at_attr.uses_considered > 0;

        if !clean {
            errored.push(&cell.label);
        }

        // Check every answer against FCS, even if the file has errors.
        assert_eq!(
            outcome.forward.divergences,
            Vec::new(),
            "cell {}: project-declaration divergence",
            cell.label
        );
        assert_eq!(
            outcome.forward.assembly_divergences,
            Vec::new(),
            "cell {}: assembly-identity divergence",
            cell.label
        );

        // Check each example separately so a well-covered example cannot
        // hide one that the comparison skipped.
        if fcs_reported_attribute {
            assert!(
                graded_at_attr,
                "cell {}: the oracle reports {} record(s) at the attribute \
                 range but the comparison graded none of them, so this cell's \
                 assertions examined nothing",
                cell.label,
                named + constructors
            );
        }

        if clean {
            assert_eq!(
                outcome.runner.reverse_divergences,
                Vec::new(),
                "cell {}: reverse divergence",
                cell.label
            );
            // An ambiguous range would leave the attribute unchecked.
            assert_eq!(
                outcome.runner.skipped_uses.ambiguous_oracle_range, 0,
                "cell {}: the comparison skipped an ambiguous range",
                cell.label
            );
            assert_eq!(
                named, 1,
                "cell {}: the written attribute name must carry exactly one \
                 non-constructor record for the site to have an answer",
                cell.label
            );
            assert!(
                constructors >= 1,
                "cell {}: expected both a constructor and a type at the attribute name",
                cell.label
            );
            // A deferral passes the divergence checks above. Require an
            // actual answer for every example that compiles.
            assert!(
                outcome.runner.attribute_commits_compared >= 1,
                "cell {}: expected the LSP to resolve the attribute",
                cell.label
            );
            crowded_cells += 1;
            attribute_commits += outcome.runner.attribute_commits_compared;
        }

        // Count a kind only if we checked the attribute name itself.
        if graded_at_attr {
            if clean {
                clean_kinds.insert(cell.kind);
            } else {
                erroring_kinds.insert(cell.kind);
            }
        }
    }

    // A new language version might accept a previously invalid example.
    // Require coverage of each kind regardless of whether it compiles.
    for kind in &all_kinds {
        assert!(
            clean_kinds.contains(kind) || erroring_kinds.contains(kind),
            "no {kind} example tested the attribute name. Checked with no errors \
             {clean_kinds:?}, checked despite errors {erroring_kinds:?}. \
             FCS reported errors in {errored:?}"
        );
    }
    // For these three kinds we need a successful type-check to test
    // the interaction between type and constructor records in both
    // directions.
    for kind in ["class", "multi-ctor", "abbrev"] {
        assert!(
            clean_kinds.contains(kind),
            "no {kind} example both compiled and tested the attribute name. \
             Kinds checked without errors {clean_kinds:?}. FCS reported errors in {errored:?}"
        );
    }

    eprintln!(
        "attribute uses-project sweep: {} examples compiled ({crowded_cells} with both \
         type and constructor records), {} had FCS errors. Compared {attribute_commits} \
         attribute resolutions. Kinds checked without errors {clean_kinds:?}, \
         kinds checked despite errors {erroring_kinds:?}",
        cells.len() - errored.len(),
        errored.len(),
    );
    eprintln!("attribute uses-project sweep: FCS reported errors in {errored:?}");
}

/// How the example declares the outermost module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QualRoot {
    /// Declare `Alpha` at the top level or inside the module that uses it.
    TopModule,
    /// Declare `Alpha` in `namespace Ns`. A different file can then
    /// refer to `Ns.Alpha.v`.
    Namespace,
}

/// Whether the declaration and use occur in different files or in the same file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QualPlacement {
    CrossFile,
    SameFile,
}

/// One generated two-file project that uses a qualified name.
struct QualCell {
    /// How the code uses the last name in the path, e.g. as a pattern.
    leaf: &'static str,
    label: String,
    /// `(file name, source)` in Compile order.
    files: Vec<(&'static str, String)>,
}

/// Declarations for the innermost module in each example.
const QUAL_DECLS: &[&str] = &[
    "let v = 1",
    "let f x = x + 1",
    "type Color = Red | Green",
    "type Rec = { X : int }",
];

/// Use a qualified name in expressions, type annotations and patterns.
/// For example, substituting `Alpha.Beta` for `P` in `P.f 1` gives
/// `Alpha.Beta.f 1`.
const QUAL_LEAVES: &[(&str, &str)] = &[
    ("value", "let u = P.v"),
    ("apply", "let u = P.f 1"),
    ("case", "let u = P.Color.Red"),
    ("annotation", "let u (r : P.Rec) = r.X"),
    (
        "pattern",
        "let u c = match c with | P.Color.Red -> 1 | _ -> 0",
    ),
];

/// Module names in order from the outermost to the innermost.
const QUAL_MODULES: &[&str] = &["Alpha", "Beta", "Gamma"];

/// `names` as nested `module X =` blocks around [`QUAL_DECLS`], starting at
/// column `indent`.
fn nested_modules(names: &[&str], indent: usize) -> String {
    let mut out = String::new();
    for (level, name) in names.iter().enumerate() {
        out.push_str(&" ".repeat(indent + 4 * level));
        out.push_str(&format!("module {name} =\n"));
    }
    for decl in QUAL_DECLS {
        out.push_str(&" ".repeat(indent + 4 * names.len()));
        out.push_str(decl);
        out.push('\n');
    }
    out
}

/// Generate each combination of module depth, outer declaration,
/// file placement and use of the qualified name.
fn qualifier_matrix() -> Vec<QualCell> {
    let mut cells = Vec::new();
    for depth in 1..=QUAL_MODULES.len() {
        let modules = &QUAL_MODULES[..depth];
        for root in [QualRoot::TopModule, QualRoot::Namespace] {
            for placement in [QualPlacement::CrossFile, QualPlacement::SameFile] {
                for (leaf, template) in QUAL_LEAVES {
                    let written = match root {
                        QualRoot::TopModule => modules.join("."),
                        QualRoot::Namespace => format!("Ns.{}", modules.join(".")),
                    };
                    let binding = template.replace("P.", &format!("{written}."));
                    let lib = match (root, placement) {
                        (QualRoot::TopModule, QualPlacement::CrossFile) => format!(
                            "module {}\n\n{}",
                            modules[0],
                            nested_modules(&modules[1..], 0)
                        ),
                        (QualRoot::Namespace, QualPlacement::CrossFile) => {
                            format!("namespace Ns\n\n{}", nested_modules(modules, 0))
                        }
                        (_, QualPlacement::SameFile) => {
                            String::from("module Lib\n\nlet unrelated = 0\n")
                        }
                    };
                    let using = match (root, placement) {
                        (_, QualPlacement::CrossFile) => format!("module Use\n\n{binding}\n"),
                        (QualRoot::TopModule, QualPlacement::SameFile) => {
                            format!("module Use\n\n{}\n{binding}\n", nested_modules(modules, 0))
                        }
                        // A namespace's own name is not in scope for a later
                        // declaration of the same file (FS0039), so the
                        // same-file namespace cell writes the path from the
                        // namespace's inside, through a sibling module.
                        (QualRoot::Namespace, QualPlacement::SameFile) => format!(
                            "namespace Ns\n\n{}\nmodule Use =\n    {}\n",
                            nested_modules(modules, 0),
                            template.replace("P.", &format!("{}.", modules.join(".")))
                        ),
                    };
                    cells.push(QualCell {
                        leaf,
                        label: format!("depth{depth}-{root:?}-{placement:?}-{leaf}"),
                        files: vec![("Lib.fs", lib), ("Use.fs", using)],
                    });
                }
            }
        }
    }
    cells
}

/// Return the loaded project, the uses FCS reports and how they
/// compare with the LSP's answers.
fn run_qualifier_cell(cell: &QualCell) -> (LoadedProject, Vec<FileUses>, Comparison) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("QualCell.fsproj");
    let mut fsproj = String::from("<Project>\n  <ItemGroup>\n");
    for (name, src) in &cell.files {
        fsproj.push_str(&format!("    <Compile Include=\"{name}\" />\n"));
        write(&tmp.path().join(name), src);
    }
    fsproj.push_str("  </ItemGroup>\n</Project>\n");
    write(&project, &fsproj);
    let loaded = load_lsp_project(&project)
        .unwrap_or_else(|e| panic!("cell {} should load: {e:?}", cell.label));
    let json = fixture_uses_json(&loaded);
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(&json, &sources)
        .unwrap_or_else(|e| panic!("cell {}: parse FCS uses: {e:?}", cell.label));
    let comparison = compare(&loaded, &fcs);
    (loaded, fcs, comparison)
}

/// Find uses whose ranges end immediately before a dot. For example,
/// in `Ns.Alpha.v`, this selects the records for `Ns` and `Alpha`.
fn qualifier_records(loaded: &LoadedProject, fcs: &[FileUses]) -> Vec<(PathBuf, ProjectUse)> {
    let mut out = Vec::new();
    for file in fcs {
        let Some(idx) = loaded.parses.paths().iter().position(|p| p == &file.path) else {
            continue;
        };
        let text = loaded.parses.texts()[idx].as_bytes();
        for u in &file.uses {
            if !u.is_from_definition && u.start < u.end && text.get(u.end) == Some(&b'.') {
                out.push((file.path.clone(), u.clone()));
            }
        }
    }
    out
}

/// Return how much this record contributes to the counts of uses
/// checked and matches found in `full`.
fn record_contribution(
    loaded: &LoadedProject,
    fcs: &[FileUses],
    full: &Comparison,
    path: &Path,
    record: &ProjectUse,
) -> (usize, usize) {
    // Compare again without this record. Checking it in isolation
    // would hide other records that might share the cursor position.
    let without: Vec<FileUses> = fcs
        .iter()
        .map(|f| FileUses {
            in_no_file: std::sync::Arc::clone(&f.in_no_file),
            path: f.path.clone(),
            diagnostics: f.diagnostics.clone(),
            uses: f
                .uses
                .iter()
                .filter(|u| {
                    !(f.path == path
                        && (u.start, u.end, &u.name, u.is_constructor)
                            == (
                                record.start,
                                record.end,
                                &record.name,
                                record.is_constructor,
                            ))
                })
                .cloned()
                .collect(),
        })
        .collect();
    let rest = compare(loaded, &without);
    let graded = |c: &Comparison| c.uses_considered + c.assembly_uses_considered;
    let matched = |c: &Comparison| c.matches + c.assembly_matches;
    (graded(full) - graded(&rest), matched(full) - matched(&rest))
}

/// Check what the LSP serves at each part of a qualified name. For
/// example, in `Ns.Alpha.Beta.v`, FCS reports `v` over the whole path
/// but also gives `Beta` its own range. A cursor on `Beta` should
/// never take the user to `v`.
///
/// Every project must compile. Check each qualifier and require at least
/// one match for each use of the final name that the resolver supports.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn generated_qualifier_cursors_agree_with_the_project_use_stream() {
    let cells = qualifier_matrix();
    eprintln!("qualifier uses-project sweep: {} cells", cells.len());

    let mut qualifiers_graded = 0usize;
    let mut leaf_matched: BTreeSet<&str> = BTreeSet::new();
    // The resolver doesn't export project types as definitions for
    // type annotations. Check only the qualifiers in those examples.
    let answered_leaves: BTreeSet<&str> = cells
        .iter()
        .map(|c| c.leaf)
        .filter(|leaf| *leaf != "annotation")
        .collect();
    for cell in &cells {
        let (loaded, fcs, comparison) = run_qualifier_cell(cell);
        assert_eq!(
            comparison.fcs_error_files,
            Vec::<FcsErrorFile>::new(),
            "cell {}: the generated project should type-check; sources {:#?}",
            cell.label,
            cell.files
        );
        assert_eq!(
            comparison.fcs_errors_in_no_file,
            Vec::<FcsDiagnostic>::new(),
            "cell {}: the generated project should type-check; sources {:#?}",
            cell.label,
            cell.files
        );
        assert_eq!(
            comparison.divergences,
            Vec::new(),
            "cell {}: project-declaration divergence; sources {:#?}",
            cell.label,
            cell.files
        );
        assert_eq!(
            comparison.assembly_divergences,
            Vec::new(),
            "cell {}: assembly-identity divergence",
            cell.label
        );
        assert_eq!(
            comparison.reverse_divergences,
            Vec::new(),
            "cell {}: reverse divergence",
            cell.label
        );

        let qualifiers = qualifier_records(&loaded, &fcs);
        assert!(
            !qualifiers.is_empty(),
            "cell {}: FCS reported no qualifiers to check",
            cell.label
        );
        for (path, q) in &qualifiers {
            let (considered, _) = record_contribution(&loaded, &fcs, &comparison, path, q);
            assert_eq!(
                considered, 1,
                "cell {}: the qualifier record {} at {}..{} was not graded",
                cell.label, q.name, q.start, q.end
            );
            qualifiers_graded += 1;
        }
        // The leaf: the longest use starting where the path does. Its answer
        // is the one the resolver records over the whole path.
        let path_start = qualifiers
            .iter()
            .map(|(_, q)| q.start)
            .min()
            .expect("non-empty");
        let (leaf_path, leaf) = fcs
            .iter()
            .flat_map(|f| f.uses.iter().map(move |u| (&f.path, u)))
            .filter(|(p, u)| {
                !u.is_from_definition && u.start == path_start && **p == qualifiers[0].0
            })
            .max_by_key(|(_, u)| u.end - u.start)
            .expect("the path's leaf has a record");
        let (_, matched) = record_contribution(&loaded, &fcs, &comparison, leaf_path, leaf);
        if matched == 1 {
            leaf_matched.insert(cell.leaf);
        }
    }
    for leaf in &answered_leaves {
        assert!(
            leaf_matched.contains(leaf),
            "no example matched the final name for {leaf}. Matched {leaf_matched:?}"
        );
    }
    eprintln!(
        "qualifier uses-project sweep: {} cells, {qualifiers_graded} qualifier records \
         graded, leaf shapes matched {leaf_matched:?}",
        cells.len()
    );
}

/// For each file and each copy, the manifest should count how many
/// records we selected for all requests. It should also list each
/// request whose result differs from what the comparison predicted.
#[test]
fn the_manifest_lists_every_inconsistent_handler_probe() {
    use borzoi_corpus_diff::AnswerSurface;
    use borzoi_corpus_diff::handler_diff::whole_lists::{
        How, NotCompared, Outcome as ListOutcome, Place, Symbol, WholeLists,
    };
    use borzoi_corpus_diff::handler_diff::{
        Expectation, Handler, HandlerReport, Outcome, PerturbedError, PerturbedSkip, Probe,
        ProbeItem, Selected, Variant,
    };

    let lib = "module Shared\nlet foo = 1\n";
    let using = "module Other\nlet bar = Shared.foo\n";
    let loaded = synthetic_multi_file_project(&[("A.fs", lib), ("B.fs", using)]);
    let root = PathBuf::from("/tmp/corpus-diff-synthetic-multi");
    let b = loaded.parses.paths()[1].clone();
    // The perturbed copy is longer, so a span in it is not the original's.
    let perturbed_using = "module Other\nlet bar = (* 𝔸 *) Shared.foo\n";
    let probe = |variant, range, handler, probe, expectation, outcome| ProbeItem {
        variant,
        file: b.clone(),
        range,
        name: "foo".to_string(),
        handler,
        probe,
        expectation,
        outcome,
        hover_type: None,
    };
    let served = Expectation::Served(Graded::Project, AnswerSurface::Resolver);
    let foo = text_range(using, "Shared.foo");
    let perturbed_foo = text_range(perturbed_using, "Shared.foo");
    let handlers = HandlerReport {
        probes: vec![
            probe(
                Variant::Plain,
                foo,
                Handler::Definition,
                Probe::Last,
                served,
                Outcome::Located,
            ),
            probe(
                Variant::Plain,
                foo,
                Handler::Definition,
                Probe::First,
                served,
                Outcome::Declined,
            ),
            probe(
                Variant::Plain,
                foo,
                Handler::Hover,
                Probe::Last,
                served,
                Outcome::Described,
            ),
            probe(
                Variant::Perturbed,
                perturbed_foo,
                Handler::References,
                Probe::Middle,
                served,
                Outcome::ReferencedDifferently,
            ),
        ],
        divergences: Vec::new(),
        perturbed_skip: Some(PerturbedSkip::FcsErrors(vec![
            PerturbedError::Located {
                file: b.clone(),
                line: 2,
                col: 5,
                number: 39,
            },
            PerturbedError::InNoFile { number: 708 },
        ])),
        perturbed_texts: vec![Arc::from(lib), Arc::from(perturbed_using)],
        owned_elsewhere: vec![loaded.parses.paths()[0].clone()],
        // The perturbed run was skipped, so only the plain copy's is a line.
        selected: [(
            b.clone(),
            Selected {
                plain: 2,
                perturbed: 0,
            },
        )]
        .into(),
        whole_lists: WholeLists {
            symbols: vec![
                Symbol {
                    file: loaded.parses.paths()[0].clone(),
                    range: text_range(lib, "foo"),
                    name: "foo".to_string(),
                    outcome: ListOutcome::Differs,
                },
                Symbol {
                    file: loaded.parses.paths()[0].clone(),
                    range: text_range(lib, "Shared"),
                    name: "Shared".to_string(),
                    outcome: ListOutcome::NotCompared(NotCompared::Unclear(
                        ["module".to_string()].into(),
                    )),
                },
                Symbol {
                    file: b.clone(),
                    range: text_range(using, "bar"),
                    name: "bar".to_string(),
                    outcome: ListOutcome::Declined(format!(
                        "written at {}/B.fs:2\n\nso not known\nhere",
                        root.display()
                    )),
                },
                Symbol {
                    file: b.clone(),
                    range: text_range(using, "Other"),
                    name: "Other".to_string(),
                    outcome: ListOutcome::Same,
                },
            ],
            places: vec![Place {
                file: loaded.parses.paths()[0].clone(),
                range: text_range(lib, "foo"),
                name: "foo".to_string(),
                at: (
                    b.clone(),
                    text_range(using, "foo").0,
                    text_range(using, "foo").1,
                ),
                how: How::Missing,
            }],
        },
    };
    let projects = vec![ProjectRecord {
        project: loaded.project.clone(),
        verdict: ProjectVerdict::Comparable {
            assets: ProjectAssetsStatus::NotChecked,
            sources: loaded
                .parses
                .paths()
                .iter()
                .cloned()
                .zip(loaded.parses.texts().iter().cloned())
                .collect(),
            comparison: Box::new(Comparison::default()),
            handlers: Box::new(handlers),
        },
    }];
    let manifest = project_corpus_manifest(&projects, &root).expect("renders");
    let lines: Vec<&String> = manifest
        .entries()
        .iter()
        .filter(|line| line.contains(" handlers"))
        .collect();
    assert_eq!(
        lines,
        [
            "Synthetic.fsproj A.fs handlers\tskipped owned-by-another-project",
            "Synthetic.fsproj B.fs handlers plain\tselected=2",
            "Synthetic.fsproj B.fs:2:11-21 \"foo\" handlers plain definition first\tdeclined \
             expected served-project",
            "Synthetic.fsproj B.fs:2:19-29 \"foo\" handlers perturbed references middle\t\
             referenced-differently expected served-project",
            "Synthetic.fsproj B.fs:2:5 handlers perturbed fcs-error\tFS0039",
            "Synthetic.fsproj handlers perturbed\tskipped fcs-errors errors=2",
            "Synthetic.fsproj handlers perturbed fcs-error in no file\tFS0708",
        ]
        .map(String::from)
        .iter()
        .collect::<Vec<_>>()
    );
    let lists: Vec<&String> = manifest
        .entries()
        .iter()
        .filter(|line| line.contains("whole list"))
        .collect();
    assert_eq!(
        lists,
        [
            "Synthetic.fsproj A.fs:1:8-14 \"Shared\" references whole list\tnot compared: its \
             place holds records of module",
            "Synthetic.fsproj A.fs:2:5-8 \"foo\" references whole list\tdiffers",
            "Synthetic.fsproj A.fs:2:5-8 \"foo\" references whole list missing \
             Synthetic.fsproj B.fs:2:18-21\t-",
            "Synthetic.fsproj B.fs:1:8-13 \"Other\" references whole list\tsame",
            "Synthetic.fsproj B.fs:2:5-8 \"bar\" references whole list\tdeclined: written at \
             B.fs:2 ¶ so not known here",
        ]
        .map(String::from)
        .iter()
        .collect::<Vec<_>>()
    );
}

/// Run the whole-list check end to end, with the server, over four projects:
/// - one file with every kind of declaration F# has ([`KINDS`]), plus a
///   namespace split over two more files;
/// - a signature file with its implementation ([`LINKED_FSI`], [`LINKED_FS`],
///   [`LINKED_USE`]): a property whose signature has only a setter, one with
///   both accessors, overloads, an abstract member with a default, a
///   parameter the signature names differently, a union, a record, a
///   function, and a generic function;
/// - the two sibling projects that compile the same `B.fs`.
///
/// Every symbol's outcome and every place where a list differs are pinned in
/// `tests/manifests/whole_list_outcomes.txt`. We also check, from the
/// report's own types, that each kind of outcome happens at least once.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn every_symbol_has_one_pinned_outcome() {
    use borzoi_corpus_diff::handler_diff::whole_lists::{NotCompared, Outcome};
    use borzoi_oracle_harness::manifest::{Manifest, check};

    let root = tempfile::tempdir().expect("tempdir");
    let kinds = root.path().join("kinds");
    write(
        &kinds.join("Kinds.fsproj"),
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"Kinds.fs\" />\n    \
         <Compile Include=\"Space.fs\" />\n    <Compile Include=\"Space2.fs\" />\n  \
         </ItemGroup>\n</Project>\n",
    );
    write(&kinds.join("Kinds.fs"), KINDS);
    write(&kinds.join("Space.fs"), KINDS_NAMESPACE);
    write(&kinds.join("Space2.fs"), KINDS_NAMESPACE_AGAIN);
    let linked = root.path().join("linked");
    write(
        &linked.join("Linked.fsproj"),
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"X.fsi\" />\n    \
         <Compile Include=\"X.fs\" />\n    <Compile Include=\"Use.fs\" />\n  \
         </ItemGroup>\n</Project>\n",
    );
    write(&linked.join("X.fsi"), LINKED_FSI);
    write(&linked.join("X.fs"), LINKED_FS);
    write(&linked.join("Use.fs"), LINKED_USE);
    // Add the handler fixtures' two sibling projects, which both compile
    // `B.fs`. The server answers `B.fs` as only one project's.
    let siblings: Vec<PathBuf> = write_handler_fixtures(&root.path().join("fixtures"), "")
        .into_iter()
        .filter(|p| p.to_string_lossy().contains("siblings"))
        .collect();
    assert_eq!(siblings.len(), 2, "{siblings:?}");
    // A signature file that declares nothing F# links: it still pairs with
    // its implementation, so the implementation's members and their
    // arguments are outside the claim.
    let bare = root.path().join("bare");
    write(
        &bare.join("Bare.fsproj"),
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"G.fsi\" />\n    \
         <Compile Include=\"G.fs\" />\n  </ItemGroup>\n</Project>\n",
    );
    write(&bare.join("G.fsi"), "namespace global\n");
    write(
        &bare.join("G.fs"),
        "namespace global\ntype Box(seed: int) =\n    member _.M(x: int) = x + seed\n",
    );
    let mut projects = vec![
        kinds.join("Kinds.fsproj"),
        linked.join("Linked.fsproj"),
        bare.join("Bare.fsproj"),
    ];
    projects.extend(siblings);
    let run = run_handler_fixtures(projects);
    // Other handlers' divergences belong to their own tests; this test checks
    // only the whole-list check's.
    let whole: Vec<&String> = run
        .divergence_details
        .iter()
        .filter(|d| d.contains("references, whole list"))
        .collect();
    assert_eq!(whole, Vec::<&String>::new());
    let mut outcomes: Vec<&Outcome> = Vec::new();
    for record in &run.projects {
        let ProjectVerdict::Comparable { handlers, .. } = &record.verdict else {
            panic!("{} was not comparable", record.project.display());
        };
        outcomes.extend(handlers.whole_lists.symbols.iter().map(|s| &s.outcome));
    }
    let reached = |pred: &dyn Fn(&Outcome) -> bool| outcomes.iter().any(|o| pred(o));
    assert!(reached(&|o| *o == Outcome::Same), "a list is the same");
    assert!(
        reached(&|o| matches!(o, Outcome::Differs | Outcome::Declined(_))),
        "a list differs or is declined"
    );
    for (why, pred) in [
        (
            "unclear",
            &(|o: &Outcome| matches!(o, Outcome::NotCompared(NotCompared::Unclear(_))))
                as &dyn Fn(&Outcome) -> bool,
        ),
        ("signature", &|o: &Outcome| {
            *o == Outcome::NotCompared(NotCompared::Signature)
        }),
        ("no implementation", &|o: &Outcome| {
            *o == Outcome::NotCompared(NotCompared::NoImplementation)
        }),
        ("not served", &|o: &Outcome| {
            *o == Outcome::NotCompared(NotCompared::NotServed)
        }),
        ("no declaration", &|o: &Outcome| {
            *o == Outcome::NotCompared(NotCompared::NoDeclaration)
        }),
        ("shared place", &|o: &Outcome| {
            *o == Outcome::NotCompared(NotCompared::SharedPlace)
        }),
        ("shared name", &|o: &Outcome| {
            *o == Outcome::NotCompared(NotCompared::SharedName)
        }),
        ("no probe", &|o: &Outcome| {
            *o == Outcome::NotCompared(NotCompared::NoProbe)
        }),
    ] {
        assert!(reached(pred), "a symbol not compared: {why}");
    }
    let manifest = project_corpus_manifest(&run.projects, root.path()).expect("renders");
    let lines: Vec<String> = manifest
        .entries()
        .iter()
        .filter(|line| line.contains(" references whole list"))
        .cloned()
        .collect();
    check(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/manifests/whole_list_outcomes.txt"),
        &Manifest::from_entries(lines).expect("one line a key"),
        "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-corpus-diff --test project_resolution \
         every_symbol_has_one_pinned_outcome -- --ignored",
    );
}

/// One source with every kind of declaration F# has, each used once.
const KINDS: &str = "module Kinds
[<Measure>]
type m
type Abbrev = int
type Record<'T> = { Field: 'T }
type Union =
    | Case1
    | Case2 of payload: int
type Enum =
    | One = 1
    | Two = 2
exception Problem of string
type Class(seed: int) =
    let hidden = seed
    new() = Class(0)
    member val Auto = 0 with get, set
    member _.Method(x: int) = x + hidden
    member _.Property = seed
    static member Static = 1
    abstract Virtual: unit -> int
    default _.Virtual() = 0
    interface System.IDisposable with
        member _.Dispose() = ()
type Interface =
    abstract Do: unit -> unit
[<Struct>]
type Point =
    val X: int
type Delegate = delegate of int -> int
type System.String with
    member s.Shout = s.ToUpper()
let doIt (i: Interface) = i.Do ()
let value = 1
let mutable variable = 2
let func (p: int) = p
let generic<'G> (g: 'G) = g
let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
let (|Small|_|) n = if n < 10 then Some n else None
let (+++) a b = a + b
let (|>>) a b = a - b
let ``a|b`` = 5
type Holder() =
    member _.Do(a: int) = a
    member c.O(a2: 'U) : 'U = a2
type Split() =
    let mutable v = 0
    member _.P with get () = v
    member _.P with set (x: int) = v <- x
    override _.ToString() = \"split\"
let anon () = {| Alpha = 1; Beta = \"b\" |}
[<Struct>]
type Single = | Single
let ofSingle Single.Single = ()
[<Literal>]
let Lit = 3
module Nested =
    let inner = 4
let uses () =
    let local = value + variable + func 1 + generic 2 + Lit + Nested.inner + (1 +++ 2)
    let r: Record<int<m>> = { Field = 1<m> }
    let a: Abbrev = 0
    let u = Case2 5
    match u with
    | Case1 -> ()
    | Case2 payload -> ignore payload
    match local with
    | Even -> ()
    | Odd -> ()
    match local with
    | Small s -> ignore s
    | _ -> ()
    let c = Class(1)
    ignore (c.Method 1, c.Property, Class.Static, c.Auto, Enum.One, r.Field, \"a\".Shout, a)
    let d = Delegate(fun i -> i)
    ignore (d.Invoke 1, Point().X, u.IsCase1, (fun (x, _) -> x) (1, 2))
    let w = new System.IO.BinaryWriter(System.IO.Stream.Null, System.Text.Encoding.UTF8, leaveOpen = true)
    w.Dispose()
    try raise (Problem \"x\") with :? Problem as e -> ignore e.Data0
    ignore (1 |>> 2, ``a|b``, Holder().Do(a = 2), ofSingle Single.Single)
    let split = Split()
    split.P <- 3
    ignore (split.P, split.ToString(), {| anon () with Beta = \"c\" |}.Beta)
let inline zero< ^Z when ^Z: (static member Zero: ^Z)> () = (^Z: (static member Zero: ^Z) ())
";

/// A second file of the kinds fixture, headed by a namespace.
const KINDS_NAMESPACE: &str = "namespace Space.Name
type InSpace = { V: int }
";

/// A third, headed by the same namespace.
const KINDS_NAMESPACE_AGAIN: &str = "namespace Space.Name
type AlsoInSpace = { W: InSpace }
";

/// A signature for [`LINKED_FS`].
const LINKED_FSI: &str = r#"module X

type Box =
    new: unit -> Box
    member R: int with set
    member P: int with get, set
    member M: x: int -> int
    member M: s: string -> int
    member Named: renamed: int -> int
    member Gen<'a> : x: 'a -> 'a

[<AbstractClass>]
type Shape =
    new: unit -> Shape
    abstract Area: unit -> float
    default Area: unit -> float
    abstract Snap<'U> : x: 'U -> 'U
    default Snap: x: 'U -> 'U

type U =
    | A
    | B of payload: int

type Rec = { F: int }
type Wrap<'A> = { Item: 'A }

val f: other: int -> int
val g: int -> int
val ident: x: 'T -> 'T
val anonV: {| Value: int |}
"#;

/// An implementation [`LINKED_FSI`] declares.
const LINKED_FS: &str = r#"module X

type Box() =
    let mutable r = 0
    let mutable p = 0
    member _.R with get () = r and set (v: int) = r <- v
    member _.P with get () = p and set (v: int) = p <- v
    member _.M(x: int) = x
    member _.M(s: string) = s.Length
    member _.Named(original: int) = original
    member _.Gen<'a>(x: 'a) = x

[<AbstractClass>]
type Shape() =
    abstract Area: unit -> float
    default _.Area() = 0.0
    abstract Snap<'V> : x: 'V -> 'V
    default _.Snap<'V>(x: 'V) = x

type U =
    | A
    | B of payload: int

type Rec = { F: int }
type Wrap<'A> = { Item: 'A }

let f (original: int) = original
let g (x: int) = x
let ident (x: 'T) = x
let anonV = {| Value = 1 |}
"#;

/// A later file that uses [`LINKED_FS`].
const LINKED_USE: &str = r#"module Use

let b = X.Box()
b.R <- 1
b.P <- b.P + 1
let m = b.M 1 + b.M "s" + b.Named(renamed = 2)
let s = { new X.Shape() with member _.Area() = 1.0 }
let u = X.B 3
let r: X.Rec = { F = 1 }
let v = X.f 1 + X.g (r.F)
match u with
| X.A -> ()
| X.B payload -> ignore payload
"#;

/// Write the projects under `root`, adding `prefix` to the start of
/// each source file. Return the project paths in visit order.
fn write_handler_fixtures(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let file = |rel: &str, src: &str| write(&root.join(rel), &format!("{prefix}{src}"));
    for (name, a) in [("Alpha", "A1.fs"), ("Zeta", "A2.fs")] {
        write(
            &root.join("siblings").join(format!("{name}.fsproj")),
            &format!(
                "<Project>\n  <ItemGroup>\n    <Compile Include=\"{a}\" />\n    \
                 <Compile Include=\"B.fs\" />\n  </ItemGroup>\n</Project>\n"
            ),
        );
    }
    file("siblings/A1.fs", "module A\nlet x = 1\n");
    file("siblings/A2.fs", "module A\nlet x = 2\n");
    file("siblings/B.fs", "module B\nlet y = A.x\n");

    let single = |dir: &str, name: &str, src: &str| {
        let project = root.join(dir).join("P.fsproj");
        write(
            &project,
            &format!(
                "<Project>\n  <ItemGroup>\n    <Compile Include=\"{name}\" />\n  \
                 </ItemGroup>\n</Project>\n"
            ),
        );
        file(&format!("{dir}/{name}"), src);
        project
    };
    let strings = single(
        "strings",
        "M.fs",
        "module M\n\nmodule String =\n    let length (s : string) = s.Length\n\n\
         let n = (* count *) String.length \"ab\"\n",
    );
    let quoted = single(
        "quoted",
        "Q.fs",
        "module Q\n\nlet ``a : b`` = 1\nlet c = (* quoted *) ``a : b`` + 1\n",
    );

    // Every kind of declaration and use the handlers answer for, across two
    // files, with comments on the lines whose uses the perturbed run should
    // re-ask.
    write(
        &root.join("zoo").join("Zoo.fsproj"),
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"Zoo.fs\" />\n    \
         <Compile Include=\"Use.fs\" />\n  </ItemGroup>\n</Project>\n",
    );
    file("zoo/Zoo.fs", ZOO_SOURCE);
    file("zoo/Use.fs", ZOO_USE_SOURCE);

    // Graded uses and a declaration on line 1, where a byte-order mark sits:
    // a last file needs no module header, so its first line can be code.
    write(
        &root.join("lineone").join("P.fsproj"),
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"A.fs\" />\n    \
         <Compile Include=\"B.fs\" />\n  </ItemGroup>\n</Project>\n",
    );
    file("lineone/A.fs", "module A\nlet x = 1\n");
    file("lineone/B.fs", "let y = A.x + A.x\nlet z = y\n");

    // A statically resolved type parameter, which the source spells `^Z`, FCS
    // names `Z` and FCS's tooltip shows as `'Z`.
    write(
        &root.join("srtp").join("Srtp.fsproj"),
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"Kinds.fs\" />\n  </ItemGroup>\n</Project>\n",
    );
    file(
        "srtp/Kinds.fs",
        "module Kinds\nlet inline zero< ^Z when ^Z: (static member Zero: ^Z)> () = (^Z: (static member Zero: ^Z) ())\n",
    );

    vec![
        root.join("siblings").join("Alpha.fsproj"),
        root.join("siblings").join("Zeta.fsproj"),
        strings,
        quoted,
        root.join("zoo").join("Zoo.fsproj"),
        root.join("lineone").join("P.fsproj"),
        root.join("srtp").join("Srtp.fsproj"),
    ]
}

/// Run the corpus comparison with all requests enabled for every record.
fn run_handler_fixtures(visited: Vec<PathBuf>) -> CorpusRun {
    run_project_corpus_diff_with_options(
        ProjectCandidates {
            discovered: visited.len(),
            exhaustive: false,
            max_files: None,
            visited,
            discovery_errors: Vec::new(),
        },
        ProjectCorpusRunOptions {
            // A stride of one selects every record in these small projects.
            handler_sample_stride: Some(NonZeroUsize::MIN),
            ..run_options()
        },
    )
}

/// Check the request handlers on projects where it is easy to compare
/// the right answer with the wrong FCS record.
///
/// For example, suppose two projects compile `B.fs`, each with its own
/// definition of `A.x`. The LSP chooses one project for `B.fs`. We
/// should only compare its answers with FCS's records for that project.
///
/// The other examples cover new references to a local `String.length`
/// in the modified copy, a quoted name containing ` : `, uses across
/// files, and `^Z`, which FCS calls `Z`.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn handler_fixtures_agree_with_fcs() {
    use borzoi_corpus_diff::handler_diff::Variant;

    let root = tempfile::tempdir().expect("tempdir");
    let run = run_handler_fixtures(write_handler_fixtures(root.path(), ""));
    assert_eq!(run.divergence_details, Vec::<String>::new());
    let mut owned_elsewhere = 0;
    for record in &run.projects {
        let ProjectVerdict::Comparable { handlers, .. } = &record.verdict else {
            panic!(
                "{} was not comparable: {:?}",
                record.project.display(),
                record.verdict
            );
        };
        assert_eq!(
            handlers.perturbed_skip,
            None,
            "{}",
            record.project.display()
        );
        assert!(
            handlers
                .probes
                .iter()
                .any(|p| p.variant == Variant::Perturbed),
            "{} was not asked about its perturbed copy",
            record.project.display()
        );
        owned_elsewhere += handlers.owned_elsewhere.len();
    }
    assert_eq!(
        owned_elsewhere, 1,
        "the LSP should handle `B.fs` in only one of the two projects"
    );
}

/// Adding a byte-order mark to each file should leave the manifest
/// unchanged. FCS skips the mark before counting columns, so the LSP's
/// byte offsets must still identify the same names on line one.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn a_byte_order_mark_moves_no_handler_fixture_verdict() {
    let manifest = |prefix: &str| {
        let root = tempfile::tempdir().expect("tempdir");
        let run = run_handler_fixtures(write_handler_fixtures(root.path(), prefix));
        assert_eq!(
            run.divergence_details,
            Vec::<String>::new(),
            "prefix {prefix:?}"
        );
        project_corpus_manifest(&run.projects, root.path())
            .unwrap_or_else(|e| panic!("prefix {prefix:?}: {e}"))
            .render("")
    };
    let plain = manifest("");
    // Check that we actually compared all three uses on the first line.
    assert_eq!(
        resolver_matches(&plain, "lineone/P.fsproj B.fs"),
        3,
        "{plain}"
    );
    assert_eq!(
        manifest("\u{feff}"),
        plain,
        "adding a byte-order mark changed the manifest"
    );
}

/// Check the type shown on hover for each kind of symbol across two
/// files. A type should agree with FCS when we can compare it. If
/// the LSP omits a type, check the reason it gives or that the symbol
/// has no value type.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn hover_types_are_graded_per_kind() {
    use borzoi_corpus_diff::handler_diff::{
        Handler, HoverType, SymbolClass as C, TypeVerdict as V, ValueLabel as L, Variant,
        Withheld as W,
    };
    use borzoi_corpus_diff::{ProjectCandidates, ProjectCorpusRunOptions};

    let dir = tempfile::tempdir().expect("tempdir");
    write(
        &dir.path().join("Kinds.fsproj"),
        "<Project>\n  <ItemGroup>\n    <Compile Include=\"Lib.fs\" />\n    \
         <Compile Include=\"Use.fs\" />\n  </ItemGroup>\n</Project>\n",
    );
    write(&dir.path().join("Lib.fs"), KINDS_LIB_SOURCE);
    write(&dir.path().join("Use.fs"), KINDS_USE_SOURCE);
    let run = run_project_corpus_diff_with_options(
        ProjectCandidates {
            discovered: 1,
            exhaustive: false,
            max_files: None,
            visited: vec![dir.path().join("Kinds.fsproj")],
            discovery_errors: Vec::new(),
        },
        ProjectCorpusRunOptions {
            handler_sample_stride: Some(NonZeroUsize::MIN),
            ..run_options()
        },
    );
    assert_eq!(run.divergence_details, Vec::<String>::new());
    let ProjectVerdict::Comparable {
        handlers, sources, ..
    } = &run.projects[0].verdict
    else {
        panic!("not comparable: {:?}", run.projects[0].verdict);
    };
    // Each plain record's grades, by file name, line and name.
    let mut graded: std::collections::BTreeMap<(String, usize, String), BTreeSet<HoverType>> =
        std::collections::BTreeMap::new();
    for probe in &handlers.probes {
        let (Variant::Plain, Handler::Hover, Some(grade)) =
            (probe.variant, probe.handler, probe.hover_type)
        else {
            continue;
        };
        let text = &sources
            .iter()
            .find(|(path, _)| *path == probe.file)
            .expect("a source")
            .1;
        let line = text[..probe.range.0].matches('\n').count() + 1;
        let file = probe.file.file_name().expect("named").to_string_lossy();
        graded
            .entry((file.into_owned(), line, probe.name.clone()))
            .or_default()
            .insert(grade);
    }
    let at = |file: &str, line: usize, name: &str| -> Vec<(C, V)> {
        graded
            .get(&(file.to_string(), line, name.to_string()))
            .unwrap_or_else(|| panic!("no hover probe of {name:?} on {file}:{line}"))
            .iter()
            .map(|g| (g.class, g.verdict))
            .collect()
    };
    let pins = [
        // Shown, and FCS's: a literal-bound value, a local, a generic function.
        (("Lib.fs", 14, "answer"), (C::InFileValue, V::Agrees)),
        (("Lib.fs", 18, "y"), (C::Local, V::Agrees)),
        (("Lib.fs", 20, "unannotated"), (C::InFileValue, V::Agrees)),
        // Withheld by this file's inference: a parameter, a function whose
        // body applies a statically resolved operator, a record construction,
        // a static member.
        (
            ("Lib.fs", 4, "x"),
            (C::Local, V::Withheld(W::InFile(L::Parameter))),
        ),
        (
            ("Lib.fs", 15, "twice"),
            (C::InFileValue, V::Withheld(W::InFile(L::Function))),
        ),
        (
            ("Lib.fs", 21, "origin"),
            (C::InFileValue, V::Withheld(W::InFile(L::Value))),
        ),
        (
            ("Lib.fs", 23, "Zero"),
            (C::ProjectMember, V::Withheld(W::InFile(L::StaticMember))),
        ),
        // An earlier file's binder: typed where it is declared, and so at
        // its use; typed where it is declared but withheld at its use (an
        // `inline` one); and not typed at all.
        (("Use.fs", 5, "answer"), (C::EarlierFileValue, V::Agrees)),
        (
            ("Use.fs", 9, "seven"),
            (
                C::EarlierFileValue,
                V::Withheld(W::EarlierFileTypedAtDefinition),
            ),
        ),
        (
            ("Use.fs", 6, "twice"),
            (
                C::EarlierFileValue,
                V::Withheld(W::EarlierFileUntypedAtDefinition),
            ),
        ),
        // No value type to show.
        (
            ("Lib.fs", 22, "Circle"),
            (C::ProjectUnionCase, V::NotAValue),
        ),
        (("Lib.fs", 23, "Counter"), (C::ProjectEntity, V::NotAValue)),
        // The resolver names nothing: a record field's access, and — with no
        // referenced assemblies — a constructor.
        (("Lib.fs", 21, "X"), (C::ProjectField, V::ResolverDeclined)),
        (
            ("Lib.fs", 24, "StringBuilder"),
            (C::Constructor, V::ResolverDeclined),
        ),
    ];
    for ((file, line, name), expected) in pins {
        assert_eq!(at(file, line, name), [expected], "{name} on {file}:{line}");
    }

    // The premises the `Agrees` pins rest on, asked of FCS rather than assumed:
    // it does type these, and as the hover shows them.
    let loaded = load_lsp_project(&dir.path().join("Kinds.fsproj")).expect("loads");
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let fcs = parse_project_uses(
        &UsesProjectOracle::default()
            .uses_project(&loaded)
            .expect("FCS answers"),
        &sources,
    )
    .expect("parses");
    let canon = |line: usize, name: &str| -> Option<String> {
        let (file, text) = (&fcs[0], &sources[0].1);
        file.uses
            .iter()
            .find(|u| {
                u.name == name
                    && !u.is_from_definition
                    && text[..u.start].matches('\n').count() + 1 == line
            })
            .and_then(|u| u.value.as_ref()?.type_canon.clone())
    };
    assert_eq!(canon(14, "answer").as_deref(), Some("System.Int32"));
    assert_eq!(canon(18, "y").as_deref(), Some("System.Int32"));
    assert_eq!(canon(20, "unannotated").as_deref(), Some("'a -> 'a"));
}

const KINDS_LIB_SOURCE: &str = r#"module Lib

let answer = 42
let twice (x : int) = x * 2
let apply f x = f x
type Shape =
    | Circle of float
    | Square of float
type Point = { X : int; Y : int }
type Counter() =
    member _.Next() = 1
    static member Zero = 0
let origin = { X = 0; Y = 0 }
let useAnswer = answer + 1
let useTwice = twice 3
let local () =
    let y = 5
    y + 1
let unannotated z = z
let useUnannotated = unannotated 1
let fieldUse = origin.X
let caseUse = Circle 1.0
let memberUse = Counter.Zero
let sb = System.Text.StringBuilder()
let len = "abc".Length
let mapped = List.map twice [ 1 ]
let write () = System.Console.WriteLine "x"
let inline seven () = 7
"#;

const KINDS_USE_SOURCE: &str = r#"module Use

open Lib

let a = answer + 1
let b = twice 4
let c = apply twice 5
let d = useTwice
let e = seven ()
"#;

const ZOO_SOURCE: &str = r#"module Zoo

/// A union, a record, a generic struct record, a class, an exception, and the
/// active patterns, each declared and used.
type Shape =
    | Circle of radius : float
    | Square of side : float

type Point = { X : int; Y : int }

[<Struct>]
type Pair<'a> = { First : 'a; Second : 'a }

type Counter() =
    let mutable n = 0
    member _.Next() =
        n <- n + 1
        n
    static member Zero = 0

exception Oops of string

let (|Even|Odd|) n = if n % 2 = 0 then Even else Odd
let (|Positive|_|) n = if n > 0 then Some n else None

let classify n =
    match n with
    | Even -> (* even *) "even"
    | Odd -> "odd"

let positive n =
    match (* n *) n with
    | Positive p -> p
    | _ -> 0

let area s =
    match s with
    | Circle r -> (* circle *) 3.14 * r * r
    | Square side -> side * side

let origin = { X = 0; Y = 0 }
let moved = { origin with X = 1 }
let sum = (* sum *) origin.X + moved.Y
let pair = { First = 1; Second = 2 }
let (+.) a b = a + b + 1
let opResult = 1 +. (* op *) 2
let ``quoted name`` = 3
let useQuoted = (* q *) ``quoted name`` + 1
let generic<'t> (x : 't) : 't = x
let applied = generic<int> 4
let counter = Counter()
let next = (* next *) counter.Next()
let zero = Counter.Zero
let fail () = raise (Oops "no")
let rec fact n = if n <= 1 then 1 else n * fact (n - 1)
let nested = List.map (fun x -> x + 1) [ 1; 2 ]
let lambda = fun (a, b) -> a + b
let tupled = lambda (1, 2)

type Holder<'a> =
    static member Empty : 'a list = []

let functions = Holder<int -> string>.Empty
let ints = (* holder *) Holder<int>.Empty
let comparable (x : System.IComparable) (y : System.IComparable<int>) = x.CompareTo y + y.CompareTo 1
"#;

const ZOO_USE_SOURCE: &str = r#"module Use

open Zoo

let a = Zoo.area (Circle 1.0)
let b = (* shape *) area (Shape.Square 2.0)
let c = classify 3 + (* positive *) string (positive 4)
let d : Point = { origin with Y = sum }
let e = Zoo.fact 5 + fact 3
let f = (* counter *) Counter.Zero + counter.Next()
let g : int Pair = pair
let h = match 5 with Even -> 0 | Odd -> 1
let i = ``quoted name`` + Zoo.``quoted name``
let j = (* holders *) Holder<int -> int>.Empty, Holder<string>.Empty
"#;

/// Swapping the outcomes of two requests keeps the totals unchanged,
/// but must change the manifest. Check every pair of distinct outcomes
/// for each handler and each pair of expected answers.
#[test]
fn no_two_handler_probes_can_trade_outcomes_unseen() {
    use borzoi_corpus_diff::AnswerSurface;
    use borzoi_corpus_diff::handler_diff::{
        Expectation, Handler, HandlerReport, Outcome, Probe, ProbeItem, Variant,
    };

    let lib = "module Shared\nlet foo = 1\nlet bar = foo + foo\n";
    let loaded = synthetic_multi_file_project(&[("A.fs", lib)]);
    let root = PathBuf::from("/tmp/corpus-diff-synthetic-multi");
    let a = loaded.parses.paths()[0].clone();
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let (first, second) = (nth_text_range(lib, "foo", 1), nth_text_range(lib, "foo", 2));
    let expectations = [
        Expectation::Served(Graded::Project, AnswerSurface::Resolver),
        Expectation::Served(Graded::Project, AnswerSurface::Member),
        Expectation::Served(Graded::Assembly, AnswerSurface::Resolver),
        Expectation::Served(Graded::Assembly, AnswerSurface::Attribute),
        Expectation::Declined(Graded::Project),
        Expectation::Declined(Graded::Assembly),
        Expectation::Fresh(Graded::Project),
        Expectation::Fresh(Graded::Assembly),
    ];
    let outcomes = [
        Outcome::Declined,
        Outcome::Located,
        Outcome::LocatedElsewhere,
        Outcome::Described,
        Outcome::DescribedUnread,
        Outcome::Explained,
        Outcome::Other,
        Outcome::Referenced,
        Outcome::ReferencedDifferently,
        Outcome::Wrong,
    ];
    let manifest = |handler, probes: [(usize, usize, Expectation, Outcome); 2]| {
        let probes = probes
            .into_iter()
            .map(|(start, end, expectation, outcome)| ProbeItem {
                variant: Variant::Plain,
                file: a.clone(),
                range: (start, end),
                name: "foo".to_string(),
                handler,
                probe: Probe::Last,
                expectation,
                outcome,
                hover_type: None,
            })
            .collect();
        project_corpus_manifest(
            &[ProjectRecord {
                project: loaded.project.clone(),
                verdict: ProjectVerdict::Comparable {
                    assets: ProjectAssetsStatus::NotChecked,
                    sources: sources.clone(),
                    comparison: Box::default(),
                    handlers: Box::new(HandlerReport {
                        probes,
                        ..HandlerReport::default()
                    }),
                },
            }],
            &root,
        )
        .expect("renders")
    };
    let mut pairs = 0;
    for handler in [Handler::Definition, Handler::Hover, Handler::References] {
        for &e1 in &expectations {
            for &e2 in &expectations {
                for &o1 in &outcomes {
                    for &o2 in &outcomes {
                        if o1 == o2 {
                            continue;
                        }
                        let before = manifest(
                            handler,
                            [(first.0, first.1, e1, o1), (second.0, second.1, e2, o2)],
                        );
                        let after = manifest(
                            handler,
                            [(first.0, first.1, e1, o2), (second.0, second.1, e2, o1)],
                        );
                        assert_ne!(
                            before, after,
                            "{handler:?}: {e1:?}/{e2:?} trading {o1:?} and {o2:?} moves no line"
                        );
                        pairs += 1;
                    }
                }
            }
        }
    }
    assert_eq!(pairs, 3 * 8 * 8 * 10 * 9);
}

/// Translate a verdict about the displayed type into the outcome
/// of the hover request.
fn hover_outcome_of(
    verdict: borzoi_corpus_diff::handler_diff::TypeVerdict,
) -> borzoi_corpus_diff::handler_diff::Outcome {
    use borzoi_corpus_diff::handler_diff::{Outcome as O, TypeVerdict as V};
    match verdict {
        V::Agrees | V::ShownUngraded | V::ShownSignature | V::Withheld(_) | V::NotAValue => {
            O::Described
        }
        V::Wrong => O::Wrong,
        V::Unread => O::DescribedUnread,
        V::ResolverDeclined => O::Explained,
        V::NoHover => O::Declined,
        V::NotASymbol => O::Other,
    }
}

/// Render the manifest for two hover requests with the given grades.
fn hover_type_manifest(
    grades: [(
        borzoi_corpus_diff::handler_diff::Expectation,
        borzoi_corpus_diff::handler_diff::HoverType,
    ); 2],
) -> Vec<String> {
    use borzoi_corpus_diff::handler_diff::{Handler, HandlerReport, Probe, ProbeItem, Variant};

    let lib = "module Shared\nlet foo = 1\nlet bar = foo + foo\n";
    let loaded = synthetic_multi_file_project(&[("A.fs", lib)]);
    let root = PathBuf::from("/tmp/corpus-diff-synthetic-multi");
    let a = loaded.parses.paths()[0].clone();
    let sources: Vec<_> = loaded
        .parses
        .paths()
        .iter()
        .cloned()
        .zip(loaded.parses.texts().iter().cloned())
        .collect();
    let spans = [nth_text_range(lib, "foo", 1), nth_text_range(lib, "foo", 2)];
    let probes = spans
        .into_iter()
        .zip(grades)
        .map(|((start, end), (expectation, grade))| ProbeItem {
            variant: Variant::Plain,
            file: a.clone(),
            range: (start, end),
            name: "foo".to_string(),
            handler: Handler::Hover,
            probe: Probe::Last,
            expectation,
            outcome: hover_outcome_of(grade.verdict),
            hover_type: Some(grade),
        })
        .collect();
    project_corpus_manifest(
        &[ProjectRecord {
            project: loaded.project.clone(),
            verdict: ProjectVerdict::Comparable {
                assets: ProjectAssetsStatus::NotChecked,
                sources,
                comparison: Box::default(),
                handlers: Box::new(HandlerReport {
                    probes,
                    ..HandlerReport::default()
                }),
            },
        }],
        &root,
    )
    .expect("renders")
    .entries()
    .to_vec()
}

/// One hover could gain a type while another loses one. Swapping
/// the results leaves the counts unchanged, but must change the
/// manifest for every class of symbol and every expected answer.
#[test]
fn no_two_hover_probes_can_trade_type_verdicts_unseen() {
    use borzoi_corpus_diff::AnswerSurface;
    use borzoi_corpus_diff::handler_diff::{Expectation, HoverType, SymbolClass, TypeVerdict};

    // One that expects a description and one that expects "No definition
    // available": the type listing must not lean on which outcome is expected.
    let expectations = [
        Expectation::Served(Graded::Project, AnswerSurface::Resolver),
        Expectation::Declined(Graded::Project),
    ];
    let verdicts = TypeVerdict::all();
    let mut pairs = 0;
    for class in SymbolClass::ALL {
        for &expectation in &expectations {
            for &v1 in &verdicts {
                for &v2 in &verdicts {
                    if v1 == v2 {
                        continue;
                    }
                    let grade = |verdict| (expectation, HoverType { class, verdict });
                    let before = hover_type_manifest([grade(v1), grade(v2)]);
                    let after = hover_type_manifest([grade(v2), grade(v1)]);
                    assert_ne!(
                        before, after,
                        "{class:?} under {expectation:?}: trading {v1:?} and {v2:?} moves no line"
                    );
                    pairs += 1;
                }
            }
        }
    }
    assert_eq!(
        pairs,
        SymbolClass::ALL.len() * expectations.len() * verdicts.len() * (verdicts.len() - 1)
    );
}

/// An unexpected hover result should have its own manifest entry
/// with the symbol's class, the type verdict and the relevant requests.
#[test]
fn the_manifest_lists_every_unexpected_hover_type() {
    use borzoi_corpus_diff::handler_diff::{
        Expectation, HoverType, SymbolClass, TypeVerdict, ValueLabel, Withheld,
    };

    let served = Expectation::Served(Graded::Project, borzoi_corpus_diff::AnswerSurface::Resolver);
    let lines = hover_type_manifest([
        (
            served,
            HoverType {
                class: SymbolClass::InFileValue,
                verdict: TypeVerdict::Agrees,
            },
        ),
        (
            served,
            HoverType {
                class: SymbolClass::InFileValue,
                verdict: TypeVerdict::Withheld(Withheld::InFile(ValueLabel::Function)),
            },
        ),
    ]);
    let hover_types: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| line.contains("hover-type"))
        .collect();
    assert_eq!(
        hover_types,
        [
            "Synthetic.fsproj A.fs:3:17-20 \"foo\" hover-type plain\tin-file-value \
          withheld-in-file-function at last"
        ]
    );
}
