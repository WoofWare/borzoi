//! What an **unread reference** makes the resolver get wrong: a closed table
//! of programs, each resolved against an env holding an assembly `X` and
//! against the same env without `X`, lacking an unread reference instead
//! ([`Gap::UnreadReference`]), as a host builds it when it cannot read one.
//!
//! The property: removing an assembly never adds a commit. It is asked of
//! each identifier a probe holds, so of `Shape` and of `Foo` in `Shape.Foo`,
//! and what is compared is what the language server serves with the cursor
//! there: the smallest recorded range around it. Each gets one label:
//!
//! - `wrong`: without `X` we commit to one target, with `X` to another;
//! - `unsupported`: without `X` we commit, with `X` we decline;
//! - `lost`: with `X` we commit, without `X` we decline;
//! - `agrees`: both commit to the same target, or both decline.
//!
//! `wrong` and `unsupported` fail the property. They are kept apart because
//! an `unsupported` row may only show that our env with `X` is cautious: the
//! labels compare our own two answers, and nothing here asks FCS.
//!
//! `X` is synthetic ([`assembly_x`]): its namespace `Ns` declares a name of
//! every kind the table uses, so `open Ns` may rebind each. The table is
//! every program of [`programs`], over an env that holds nothing else and
//! over one that also holds an unrelated assembly. Every identifier's two
//! answers and label are pinned in `tests/manifests/unread_reference_table.txt`.

use std::path::PathBuf;

use borzoi_assembly::{
    Access, CaseFields, Entity, EntityKind, Member, MethodLike, MethodSignature, Nullability,
    NullableType, Primitive, TypeRef, UnionCase, UnionCases, ValMeasures,
};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};

use crate::assembly_env::AssemblyEnv;
use crate::assembly_env::from_views_tests::{module_entity, static_int_prop};
use crate::recovery::SyntaxRecovery;
use crate::resolve::{ProjectFile, Resolution, ResolvedProject, SourceFile, resolve_project_files};
use crate::test_support::missing::{Gap, lacking};
use crate::test_support::unread_reference_rows::{Probe, ProbeKind, Program, programs};

/// A public static method of `X`, returning `int`.
fn static_method(name: &str) -> Member {
    method_returning(name, TypeRef::Primitive(Primitive::I4))
}

/// An active pattern of `X` that takes no parameters and returns `int option`.
fn partial_pattern(name: &str) -> Member {
    let int = NullableType::oblivious(TypeRef::Primitive(Primitive::I4));
    let option = TypeRef::Named {
        assembly: None,
        namespace: ["Microsoft", "FSharp", "Core"].map(String::from).to_vec(),
        name: "FSharpOption".to_string(),
        type_args: vec![int],
        segment_arities: vec![1],
    };
    method_returning(name, option)
}

/// A public static method of `X` with one argument group.
fn method_returning(name: &str, return_type: TypeRef) -> Member {
    Member::Method(Box::new(MethodLike {
        val_facts: borzoi_assembly::ValFacts::NotFSharp,
        definition_range: None,
        name: name.to_owned(),
        access: Access::Public,
        signature: MethodSignature {
            parameters: vec![],
            return_type,
            return_nullability: Nullability::Oblivious,
        },
        arg_group_count: Some(1),
        arg_groups: borzoi_assembly::ArgGroups::NotFSharp,
        is_static: true,
        is_virtual: false,
        is_abstract: false,
        is_final: false,
        is_newslot: false,
        is_hide_by_sig: false,
        is_constructor: false,
        is_extension_method: false,
        augmentation: borzoi_assembly::Augmentation::No,
        module_value: None,
        is_module_value_binding: false,
        generic_parameters: vec![],
        obsolete: None,
        experimental: None,
        sets_required_members: false,
        compiler_feature_required: vec![],
        source_name: None,
        custom_attrs: vec![],
        metadata_token: 0,
        implements: Vec::new(),
        unclassified_impls: Vec::new(),
        xml_doc_sig: None,
        drops_optional_modifier: false,
        custom_operation: None,
        has_other_method_impl: false,
    }))
}

fn case(name: &str, index: u32, count: usize) -> UnionCase {
    UnionCase {
        name: name.to_string(),
        declaration_index: index,
        fields: CaseFields::Read {
            count,
            measures: ValMeasures::NoDirectMeasure { heads: Vec::new() },
            attributed: false,
        },
        obsolete: None,
        compiler_message: None,
    }
}

/// The assembly `X`: in `Ns`, a name of every kind the rows use, the values and
/// the active pattern in an `[<AutoOpen>]` module, and `Statics`, whose
/// statics an `open type` brings in.
fn assembly_x() -> Vec<Entity> {
    const X: &str = "X";
    let class = |name: &str, members: Vec<Member>| Entity {
        kind: EntityKind::Class,
        members,
        ..module_entity(X, &["Ns"], name)
    };
    vec![
        Entity {
            is_auto_open: true,
            members: vec![
                static_int_prop("limit"),
                static_method("twice"),
                partial_pattern("|Even|_|"),
                partial_pattern("|Foo|_|"),
            ],
            ..module_entity(X, &["Ns"], "Vals")
        },
        class("Widget", vec![static_method("Make")]),
        class(
            "Statics",
            vec![
                static_int_prop("limit"),
                static_method("twice"),
                static_method("Make"),
            ],
        ),
        Entity {
            members: vec![static_int_prop("go")],
            ..module_entity(X, &["Ns"], "Helpers")
        },
        Entity {
            kind: EntityKind::Union,
            union_cases: UnionCases::Known(vec![case("Foo", 0, 1), case("Bar", 1, 0)]),
            ..module_entity(X, &["Ns"], "Shape")
        },
        Entity {
            kind: EntityKind::Exception,
            ..module_entity(X, &["Ns"], "Boom")
        },
        Entity {
            nested_types: vec![Entity {
                kind: EntityKind::Class,
                members: vec![static_int_prop("Side")],
                ..module_entity(X, &["Ns"], "Sq")
            }],
            ..module_entity(X, &["Ns"], "Shapes")
        },
    ]
}

/// An assembly that declares nothing any row names.
fn unrelated() -> Vec<Entity> {
    vec![Entity {
        members: vec![static_int_prop("elsewhere")],
        ..module_entity("Unrelated", &["Elsewhere"], "Things")
    }]
}

/// Builds the entities of an assembly.
type Assembly = fn() -> Vec<Entity>;

/// What the env holds besides `X`.
const BASES: &[(&str, Assembly)] = &[("alone", Vec::new), ("unrelated", unrelated)];

/// One identifier's answer, rendered: a project name by file and declaration
/// range, an assembly name by assembly and full name, or a decline.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Commit(String),
    Decline(String),
}

impl Answer {
    fn render(&self) -> String {
        match self {
            Answer::Commit(target) => target.clone(),
            Answer::Decline(why) => format!("decline({why})"),
        }
    }
}

/// The identifiers of the dotted path at `range` in `text`.
fn identifiers(text: &str, range: TextRange) -> Vec<TextRange> {
    let mut start = range.start();
    text[range]
        .split('.')
        .map(|name| {
            let ident = TextRange::at(start, TextSize::of(name));
            start = ident.end() + TextSize::of('.');
            ident
        })
        .collect()
}

/// The answer at `ident`, an identifier of `probe`: that of the smallest
/// recorded range holding it, a decline included, as the language server's
/// `smallest_resolution_at` reads it.
fn answer(env: &AssemblyEnv, proj: &ResolvedProject, probe: &Probe, ident: TextRange) -> Answer {
    let rf = proj.file(probe.file);
    if let ProbeKind::Binder = probe.kind {
        if rf.defs().any(|d| d.range == probe.range) {
            return Answer::Commit("binder".to_string());
        }
        if rf.opaque_binders().contains(&probe.range) {
            return Answer::Decline("opaque_binder".to_string());
        }
    }
    let recorded = rf
        .resolutions()
        .iter()
        .filter(|(range, _)| range.contains_range(ident))
        .min_by_key(|(range, _)| (range.len(), range.start()))
        .map(|(_, &res)| res)
        .or_else(|| rf.attribute_resolution_at(ident));
    let Some(res) = recorded else {
        return Answer::Decline("unrecorded".to_string());
    };
    let project = |file: usize, range: TextRange| {
        Answer::Commit(format!(
            "File{file}.fs:{}-{}",
            u32::from(range.start()),
            u32::from(range.end())
        ))
    };
    let entity = |h| {
        format!(
            "{}:{}",
            env.entity(h).assembly.name,
            env.entity_full_name(h)
        )
    };
    match res {
        Resolution::Local(_) => match rf.resolved_def(res) {
            Some(def) => project(probe.file, def.range),
            None => Answer::Commit("local?".to_string()),
        },
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => match proj.item_def(res) {
            Some((file, def)) => project(file, def.range),
            None => Answer::Commit("item?".to_string()),
        },
        Resolution::Entity(h) => Answer::Commit(entity(h)),
        Resolution::Member { parent, idx } => Answer::Commit(format!(
            "{}.{}",
            entity(parent),
            crate::assembly_env::member_name(env.member_at(parent, idx))
        )),
        Resolution::UnionCase { union, case } => Answer::Commit(format!(
            "{}.{}",
            entity(union),
            env.union_case_name(union, case)
        )),
        Resolution::Unresolved => Answer::Commit("unresolved".to_string()),
        Resolution::Deferred(why) => Answer::Decline(format!("{why:?}")),
    }
}

fn label(with: &Answer, without: &Answer) -> &'static str {
    match (with, without) {
        (Answer::Commit(a), Answer::Commit(b)) if a == b => "agrees",
        (Answer::Commit(_), Answer::Commit(_)) => "wrong",
        (Answer::Decline(_), Answer::Commit(_)) => "unsupported",
        (Answer::Commit(_), Answer::Decline(_)) => "lost",
        (Answer::Decline(_), Answer::Decline(_)) => "agrees",
    }
}

fn resolve(program: &Program, env: &AssemblyEnv) -> ResolvedProject {
    let parses: Vec<_> = program.files.iter().map(|s| parse(s)).collect();
    for (p, text) in parses.iter().zip(&program.files) {
        assert!(
            p.errors.is_empty(),
            "{}: parse errors in {text:?}: {:?}",
            program.id,
            p.errors
        );
    }
    let source_files: Vec<SourceFile> = parses
        .iter()
        .map(|p| SourceFile::Impl(ImplFile::cast(p.root.clone()).expect("an impl file")))
        .collect();
    let paths: Vec<PathBuf> = (0..source_files.len())
        .map(|i| PathBuf::from(format!("/probe/File{i}.fs")))
        .collect();
    let qnofs = crate::qualified_names(&source_files, &paths);
    let project: Vec<ProjectFile> = source_files
        .into_iter()
        .zip(qnofs)
        .zip(&parses)
        .map(|((file, qnof), p)| ProjectFile::new(file, qnof, SyntaxRecovery::of(p)))
        .collect();
    resolve_project_files(&project, env)
}

/// Every identifier of every row's probes, resolved with and without `X`:
/// the manifest's entries, and the keys of those the env without `X` commits
/// at. An identifier of a qualified name is keyed by its own spelling too.
fn table() -> (Vec<(String, String)>, Vec<String>) {
    let programs = programs();
    let mut entries = Vec::new();
    let mut committed_without = Vec::new();
    for &(base_id, base) in BASES {
        let with_x = AssemblyEnv::from_entities(base().into_iter().chain(assembly_x()).collect());
        let without_x = lacking(&AssemblyEnv::from_entities(base()), &[Gap::UnreadReference]);
        for program in &programs {
            let with = resolve(program, &with_x);
            let without = resolve(program, &without_x);
            for probe in &program.probes {
                let text = &program.files[probe.file];
                let idents = identifiers(text, probe.range);
                let qualified = idents.len() > 1;
                for ident in idents {
                    let a = answer(&with_x, &with, probe, ident);
                    let b = answer(&without_x, &without, probe, ident);
                    let label = label(&a, &b);
                    let mut key = format!("{base_id}/{}/{}", program.id, probe.label);
                    if qualified {
                        key.push_str(&format!("/{}", &text[ident]));
                    }
                    if let Answer::Commit(_) = b {
                        committed_without.push(key.clone());
                    }
                    entries.push((
                        key,
                        format!("{label} with={} without={}", a.render(), b.render()),
                    ));
                }
            }
        }
    }
    (entries, committed_without)
}

/// The table, pinned: each identifier's two answers and its label. A row that
/// fails the property is pinned as a known wrong answer until the
/// resolver stops committing without `X`.
#[test]
fn unread_reference_table_is_pinned() {
    use borzoi_oracle_harness::manifest::{Manifest, check};
    let (entries, committed_without) = table();
    // Without `X`, no use commits to a declaration of its own file that an
    // `open` in scope follows: the smallest such input of #1000 is the file's
    // own `Widget`, declared before an `open` that brings `X`'s. Asserted of the
    // env without `X` alone, so it holds whatever `X` models.
    let same_file_opened_over = [
        "/before_open/",
        "/nested_open_use_inside/",
        "/before_open_type/",
        "/global_block/",
        "/extra/applied_case_before_open/head",
        "/extra/applied_active_pattern_before_open/head",
        "/extra/nullary_case_before_open/",
        "/extra/attribute_before_open/",
        "/extra/attribute_after_global_block_open/",
    ];
    let offending: Vec<&String> = committed_without
        .iter()
        .filter(|k| same_file_opened_over.iter().any(|p| k.contains(p)))
        .collect();
    assert!(
        offending.is_empty(),
        "a same-file declaration an `open` follows still commits: {offending:?}"
    );
    // A nullary pattern head the use may not commit to may be a variable to
    // FCS, so it is a declined binder, hiding whatever the name meant
    // outside the pattern.
    for base in ["alone", "unrelated"] {
        let key = format!("{base}/extra/nullary_case_before_open/head");
        let entry = entries
            .iter()
            .find(|(k, _)| *k == key)
            .unwrap_or_else(|| panic!("the row {key}"));
        assert!(
            entry.1.ends_with("without=decline(opaque_binder)"),
            "{key}: {}",
            entry.1
        );
    }
    let manifest = Manifest::from_keyed(entries).expect("valid entries");
    check(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/manifests/unread_reference_table.txt"),
        &manifest,
        "BORZOI_UPDATE_MANIFESTS=1 nix develop -c cargo test -p borzoi-sema --lib unread_reference",
    );
}
