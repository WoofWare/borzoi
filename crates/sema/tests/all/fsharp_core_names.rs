//! The names that we withhold where a host reads no FSharp.Core (#2472).

use std::collections::BTreeSet;

use std::path::Path;

use borzoi_assembly::{Access, Ecma335Assembly, EcmaView, Entity, Member};
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::test_support::{
    AssemblyDecl, DeclaringEntity, FSHARP_CORE_NAMES, StructuralName, assembly_answer_agrees,
    exact_leaf,
};
use borzoi_sema::{
    AssemblyEnv, DeferredReason, ProjectItems, Resolution, ResolvedFile, SyntaxRecovery,
    resolve_file,
};

use crate::common::{
    NormalisedProjectUse, ensure_core_names_fixture_built, ensure_fsharp_core_dll,
    ensure_system_runtime_dll, fixture_tree, invoke_fcs_dump_project_with_refs,
    parse_fcs_uses_project,
};

/// The name that source writes for `entity`.
fn written(entity: &Entity) -> &str {
    entity.source_name.as_deref().unwrap_or(&entity.name)
}

/// The types of the assembly at `dll`.
fn entities(dll: &Path) -> Vec<Entity> {
    let bytes = std::fs::read(dll).unwrap();
    let view = Ecma335Assembly::parse(&bytes).unwrap();
    view.enumerate_type_defs().unwrap()
}

/// Add the name of each public type and module in `entities`, at any depth.
fn collect(entities: &[Entity], out: &mut BTreeSet<String>) {
    for entity in entities {
        if entity.access == Access::Public {
            out.insert(written(entity).to_string());
            collect(&entity.nested_types, out);
        }
    }
}

#[test]
fn the_list_is_fsharp_cores() {
    let mut names = BTreeSet::new();
    collect(&entities(&ensure_fsharp_core_dll()), &mut names);
    let ours: Vec<&str> = names.iter().map(String::as_str).collect();
    let listed: String = ours.iter().map(|n| format!("    {n:?},\n")).collect();
    assert!(
        ours == FSHARP_CORE_NAMES,
        "FSHARP_CORE_NAMES should be:\n{listed}"
    );
}

/// Add to `out` the names of the public static members of each type or module
/// in `entities` that is called `name`, at any depth.
fn members(entities: &[Entity], name: &str, out: &mut BTreeSet<String>) {
    for entity in entities {
        if written(entity) == name {
            out.extend(entity.members.iter().filter_map(|member| {
                let (access, is_static, name) = match member {
                    Member::Method(m) => {
                        let name = m.source_name.as_ref().unwrap_or(&m.name);
                        (m.access, m.is_static, name)
                    }
                    Member::Property(p) => (p.access, p.is_static, &p.name),
                    Member::Field(f) => (f.access, f.is_static, &f.name),
                    Member::Event(_) => return None,
                };
                (access == Access::Public && is_static).then(|| name.clone())
            }));
        }
        members(&entity.nested_types, name, out);
    }
}

/// Before a dot, each name that .NET's types share with FSharp.Core's, with its
/// namespace too, and after it each name that either has: without FSharp.Core,
/// we name a library's type only where F#, which has one, does too. An F#
/// library adds a type that is called `String` in source alone, and one that is
/// called `Array` in metadata alone.
#[test]
fn a_dot_after_a_shared_name_agrees_with_fcs() {
    let runtime = ensure_system_runtime_dll();
    let collections = runtime.with_file_name("System.Collections.dll");
    let renamed = ensure_core_names_fixture_built();
    let dlls = [runtime.as_path(), collections.as_path(), renamed];
    let net: Vec<Entity> = dlls
        .into_iter()
        .flat_map(entities)
        .filter(|e| e.access == Access::Public && !e.namespace.is_empty())
        .filter(|e| {
            let name = written(e);
            FSHARP_CORE_NAMES.contains(&name) || ["DateTime", "MyVec"].contains(&name)
        })
        .collect();
    let core = entities(&ensure_fsharp_core_dll());
    let namespaces: BTreeSet<String> = net.iter().map(|e| e.namespace.join(".")).collect();
    let heads: BTreeSet<&str> = net.iter().map(written).collect();
    assert!(heads.contains("MyVec") && namespaces.contains("CoreNames.Lib"));
    // One module for each order of the `open`s, as the last one's types win.
    let forwards: Vec<&String> = namespaces.iter().collect();
    let backwards: Vec<&String> = namespaces.iter().rev().collect();
    let mut source = "namespace N\n".to_string();
    let mut probes = Vec::new();
    for (module, opens) in [("Forwards", forwards), ("Backwards", backwards)] {
        source += &format!("\nmodule {module} =\n");
        for namespace in opens {
            source += &format!("    open {namespace}\n");
        }
        for &head in &heads {
            let mut names = BTreeSet::new();
            members(&net, head, &mut names);
            members(&core, head, &mut names);
            names.retain(|n| n.chars().all(|c| c.is_ascii_alphanumeric()));
            names.insert("concat".to_string());
            let qualifiers: BTreeSet<String> = net
                .iter()
                .filter(|e| written(e) == head)
                .map(|e| e.namespace.join(".") + ".")
                .chain([String::new()])
                .collect();
            for qualifier in &qualifiers {
                for name in &names {
                    source += &format!("    let p{} = {qualifier}", probes.len());
                    // Only the first name of a path can be a module of FSharp.Core's.
                    let shared = qualifier.is_empty() && FSHARP_CORE_NAMES.contains(&head);
                    probes.push((
                        source.len(),
                        head,
                        format!("{qualifier}{head}.{name}"),
                        shared,
                    ));
                    source += &format!("{head}.{name}\n");
                }
            }
        }
    }

    let (_, files) = fixture_tree("fsharp_core_names", &[("M.fs", &source)]);
    let json = invoke_fcs_dump_project_with_refs(&[files[0].0.as_path()], &[renamed]);
    let fcs = parse_fcs_uses_project(&json, &files);

    let bytes = dlls.map(|dll| std::fs::read(dll).unwrap());
    let views = bytes
        .each_ref()
        .map(|bytes| Ecma335Assembly::parse(bytes).unwrap());
    let env = AssemblyEnv::from_views(&views).unwrap();
    let mut noted = env.clone();
    noted.note_missing_fsharp_core();
    let parsed = parse(&source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).unwrap();
    let [plain, noted] =
        [&env, &noted].map(|env| resolve_file(&file, &ProjectItems::default(), env, &recovery));

    let fixture = renamed.file_stem().unwrap().to_str().unwrap();
    let mut wrong = Vec::new();
    let (mut kept, mut mended, mut of_fixture) = (0, 0, 0);
    for (start, head, path, shared) in probes {
        let end = start + head.len();
        let range = TextRange::new(
            u32::try_from(start).unwrap().into(),
            u32::try_from(end).unwrap().into(),
        );
        // What F# has for the head. It has nothing if it rejects the path.
        let theirs: Vec<AssemblyDecl> = fcs[0]
            .uses
            .iter()
            .filter(|u| u.end == end && matches!(u.kind.as_deref(), Some("type" | "module")))
            .filter_map(decl)
            .collect();
        let agrees = |file: &ResolvedFile| {
            file.resolution_at(range)
                .filter(|res| matches!(res, Resolution::Entity(_)))
                .map(|res| {
                    theirs
                        .iter()
                        .any(|theirs| assembly_answer_agrees(&env, res, theirs))
                })
        };
        let (before, after) = (agrees(&plain), agrees(&noted));
        let withheld =
            noted.resolution_at(range) == Some(Resolution::Deferred(DeferredReason::NoFsharpCore));
        if withheld != (before.is_some() && after.is_none()) || (withheld && !shared) {
            wrong.push(format!("{path}: {before:?} {after:?}, withheld {withheld}"));
        }
        if theirs.is_empty() {
            continue;
        }
        kept += usize::from(after == Some(true));
        mended += usize::from(before == Some(false) && after.is_none());
        of_fixture += usize::from(
            after == Some(true) && theirs.iter().any(|theirs| theirs.assembly == fixture),
        );
        if after == Some(false) || (before == Some(true) && after.is_none()) {
            let ours = noted.resolution_at(range).unwrap();
            wrong.push(format!("{path}: we have {ours:?}, F# {theirs:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(
        kept >= 50 && mended >= 100 && of_fixture >= 4,
        "kept {kept}, mended {mended}, of the fixture {of_fixture}"
    );
}

/// The declaration that F# has for `found`, a type or a module.
fn decl(found: &NormalisedProjectUse) -> Option<AssemblyDecl> {
    let declaring = DeclaringEntity {
        namespace: found
            .declaring_namespace
            .iter()
            .flat_map(|namespace| namespace.split('.'))
            .map(str::to_string)
            .collect(),
        path: found.declaring_path.clone().unwrap_or_default(),
        is_constructor: found.is_constructor,
    };
    Some(AssemblyDecl {
        assembly: found.assembly.clone()?,
        full_name: found.full_name.clone()?,
        leaf: exact_leaf(found.kind.as_deref(), &found.name, None),
        kind: found.kind.clone(),
        is_constructor: found.is_constructor,
        structural: (!declaring.path.is_empty()).then(|| StructuralName {
            declaring,
            leaf: found.name.clone(),
            leaf_arity: found.generic_arity,
        }),
    })
}

/// An env built from types alone, with no list of its assemblies, has an
/// FSharp.Core if some of them are FSharp.Core's.
#[test]
fn types_alone_say_whether_there_is_an_fsharp_core() {
    let source = "module M\n\nopen System\n\nlet x = String.neitherHasThis\n";
    let net = entities(&ensure_system_runtime_dll());
    let core = entities(&ensure_fsharp_core_dll());
    let parsed = parse(source);
    let recovery = SyntaxRecovery::of(&parsed);
    let file = ImplFile::cast(parsed.root).unwrap();
    let start = source.find("String").unwrap();
    let head = TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + "String".len()).unwrap().into(),
    );
    for (with_core, types) in [
        (false, net.clone()),
        (true, net.into_iter().chain(core).collect()),
    ] {
        let mut env = AssemblyEnv::from_entities(types);
        env.note_missing_fsharp_core();
        let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
        let missing = resolved.resolution_at(head)
            == Some(Resolution::Deferred(DeferredReason::NoFsharpCore));
        assert_eq!(missing, !with_core, "with FSharp.Core's types: {with_core}");
    }
}
