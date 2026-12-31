//! Every public entity of F# libraries, named by its full path wherever F#
//! expects a type, against FCS.
//!
//! Metadata has classes that F# does not call types: a module's, and the one
//! nested in a union that a case with fields compiles to. The walk finds a
//! library's types by their metadata, so a path can lead it to a class where FCS
//! finds no type.
//!
//! Each entity is named in every [`PLACES`] row, with no type arguments, with as
//! many as it takes, and with its enclosing type's on that type. Whatever we
//! commit must be what FCS reads there, of the same kind and with as many type
//! parameters, and where we say that no type has a name, FCS must read none. Each
//! place must also answer some entity of every kind, so that declining them all
//! does not pass.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::common::{
    ensure_abbrev_fixture_built, ensure_active_pattern_fixture_built,
    ensure_attribute_alias_fixture_built, ensure_autoopen_fixture_built,
    ensure_contributor_fixture_built, ensure_existence_fixture_built,
    ensure_ext_universe_fixture_built, ensure_fsharp_core_dll, ensure_measure_fixture_built,
    ensure_module_value_fixture_built, ensure_rqa_union_fixture_built, ensure_system_runtime_dll,
    ensure_union_case_autoopen_fixture_built, ensure_union_case_shadow_fixture_built, fixture_tree,
    invoke_fcs_dump_project_with_refs, parse_fcs_uses_project, unmodelled_project_binder_failures,
};
use crate::name_env_grid::names_exactly;
use crate::resolve_signatures::project;
use crate::unmodelled_contributor_grid::{env_of, render_fcs};
use borzoi_assembly::EntityKind;
use borzoi_cst::syntax::TextRange;
use borzoi_oracle_harness::par_map::par_map;
use borzoi_sema::{AssemblyEnv, EntityHandle, Resolution, resolve_project_files};

/// Where a library's type is answered: `@T` is the type, and `@i` a number of the
/// use's own.
const PLACES: &[(&str, &str)] = &[
    ("annotation", "let use@i (x : @T) = ()"),
    ("flexible annotation", "let use@i (x : #@T) = ()"),
    ("abbreviation", "type Use@i = @T"),
    ("interface", "type Use@i() =\n    interface @T"),
    ("construction", "let use@i () = new @T ()"),
    ("type argument", "let use@i () = typeof<@T>"),
    (
        "type test",
        "let use@i (x : obj) = match x with :? @T -> 1 | _ -> 0",
    ),
];

/// The kinds that every place must answer some entity of.
const ANSWERED: &[EntityKind] = &[
    EntityKind::Class,
    EntityKind::Struct,
    EntityKind::Interface,
    EntityKind::Enum,
    EntityKind::Delegate,
    EntityKind::Union,
    EntityKind::Record,
    EntityKind::Abbreviation,
    EntityKind::SignatureOnly,
];

/// The types with one type parameter that is a unit of measure, which F# counts and
/// compiled code does not have.
const OVER_A_MEASURE: &[&str] = &[
    "FSharpMeasure.Vec",
    "FSharpModuleValues.MBox",
    "FSharpModuleValues.MPair",
];

/// A path as a program writes it: what leads up to the end of the entity's name,
/// and the type arguments that follow.
struct Spelling {
    entity: EntityHandle,
    path: String,
    arguments: Vec<&'static str>,
}

/// The name that FCS prints for FSharp.Core's array type `name`, such as `array2d`
/// for `[,]`, which the program has to write.
fn printed_array(name: &str) -> Option<String> {
    let commas = name.strip_prefix('[')?.strip_suffix(']')?;
    commas
        .chars()
        .all(|c| c == ',')
        .then(|| match commas.len() {
            0 => "array".to_string(),
            n => format!("array{}d", n + 1),
        })
}

/// `name` as an identifier.
fn quoted(name: &str) -> String {
    let is_plain = name.chars().all(|c| c.is_alphanumeric() || c == '_');
    match is_plain && name != "lazy" {
        true => name.to_string(),
        false => format!("``{name}``"),
    }
}

/// `entity`'s full path with no type arguments, with as many as it takes (with and
/// without its unit of measure), and with its enclosing type's on that type.
fn spellings(env: &AssemblyEnv, entity: EntityHandle) -> Vec<Spelling> {
    let chain = env.enclosing_chain(entity);
    let mut names: Vec<String> = env
        .entity(chain[0])
        .namespace
        .iter()
        .map(|n| quoted(n))
        .collect();
    names.extend(chain.iter().map(|&e| {
        let e = env.entity(e);
        quoted(e.source_name.as_deref().unwrap_or(&e.name))
    }));
    let path = names.join(".");
    let compiled = vec!["int"; env.entity(entity).generic_parameters.len()];
    let mut out = vec![(path.clone(), vec![])];
    if !compiled.is_empty() {
        out.push((path.clone(), compiled.clone()));
    }
    if OVER_A_MEASURE.contains(&env.entity_full_name(entity).as_str()) {
        out.push((path, [compiled, vec!["1"]].concat()));
    }
    if let [.., outer, _] = chain[..] {
        let outer = env.entity(outer).generic_parameters.len();
        let name = names.pop().expect("the entity's own name");
        if outer > 0 {
            let arguments = vec!["int"; outer].join(", ");
            out.push((format!("{}<{arguments}>.{name}", names.join(".")), vec![]));
        }
    }
    out.into_iter()
        .map(|(path, arguments)| Spelling {
            entity,
            path,
            arguments,
        })
        .collect()
}

/// One program with `spellings` in every place: what we answer there that FCS does
/// not, and the kinds of entity that each place answers.
fn grade(
    env: &AssemblyEnv,
    libraries: &[&Path],
    spellings: &[Spelling],
) -> (Vec<String>, BTreeSet<(usize, String)>) {
    let mut source = String::from("module Probe\n\n");
    let mut uses = Vec::new();
    for spelling in spellings {
        for (place, (_, text)) in PLACES.iter().enumerate() {
            let text = text.replace("@i", &uses.len().to_string());
            let (before, after) = text.split_once("@T").expect("a place for the type");
            uses.push((spelling, place, source.len() + before.len()));
            let applied = match spelling.arguments.as_slice() {
                [] => String::new(),
                arguments => format!("<{}>", arguments.join(", ")),
            };
            let _ = writeln!(source, "{before}{}{applied}{after}", spelling.path);
        }
    }
    let (_, written) = fixture_tree("library_type_paths", &[("Probe.fs", &source)]);
    let paths: Vec<PathBuf> = vec![written[0].0.clone()];
    let json = invoke_fcs_dump_project_with_refs(&[&paths[0]], libraries);
    let mut fcs = parse_fcs_uses_project(&json, &written);
    let proj = resolve_project_files(&project(&[("Probe.fs", &source)]), env);
    let mut failures = unmodelled_project_binder_failures("Probe.fs", &proj, &written, &fcs);
    let mut theirs = fcs.remove(0).uses;
    for u in &mut theirs {
        if u.full_name
            .as_deref()
            .is_some_and(|name| OVER_A_MEASURE.contains(&name))
        {
            u.generic_arity = u.generic_arity.map(|counted| counted - 1);
        }
        let written = source[u.start..u.end].rsplit("``").nth(1);
        if let Some((name, printed)) = written.and_then(|n| Some((n, printed_array(n)?)))
            && let Some(full) = &mut u.full_name
            && let Some(namespace) = full.strip_suffix(&format!(".{printed}"))
        {
            *full = format!("{namespace}.{name}");
        }
    }
    let mut answered = BTreeSet::new();
    for (spelling, place, at) in uses {
        let path = &spelling.path;
        let end = at + path.len();
        let name = end - path.rsplit('.').next().expect("a last name").len();
        // Either side may record a path over the whole of it or its last name.
        let starts = [at, name];
        let recorded: Vec<Resolution> = starts
            .into_iter()
            .filter_map(|start| {
                let range = TextRange::new((start as u32).into(), (end as u32).into());
                proj.file(0).resolution_at(range)
            })
            .collect();
        let declines = |r: &Resolution| matches!(r, Resolution::Deferred(_));
        let ours = recorded.iter().copied().find(|r| !declines(r));
        // Nothing recorded at a name says that no type has it, and at a longer
        // path it says nothing.
        if ours.is_none() && !(recorded.is_empty() && name == at) {
            continue;
        }
        // FCS records both an abbreviation and what it constructs over one name.
        let mut readings = theirs
            .iter()
            .filter(|u| u.end == end && starts.contains(&u.start))
            .peekable();
        let reading = readings.peek().copied();
        match ours {
            None if reading.is_none() => {}
            Some(ours @ Resolution::Entity(answer))
                if readings.any(|u| names_exactly(env, &proj, &paths, ours, u)) =>
            {
                answered.insert((place, format!("{:?}", env.entity(answer).kind)));
            }
            _ => failures.push(format!(
                "`{path}`, a {:?}, as a {}: we say {ours:?}, FCS reads {}",
                env.entity(spelling.entity).kind,
                PLACES[place].0,
                render_fcs(reading)
            )),
        }
    }
    (failures, answered)
}

#[test]
fn a_library_path_is_a_type_only_where_fcs_finds_one() {
    let libraries = [
        ensure_existence_fixture_built(),
        ensure_abbrev_fixture_built(),
        ensure_autoopen_fixture_built(),
        ensure_attribute_alias_fixture_built(),
        ensure_active_pattern_fixture_built(),
        ensure_measure_fixture_built(),
        ensure_module_value_fixture_built(),
        ensure_ext_universe_fixture_built(),
        ensure_union_case_autoopen_fixture_built(),
        ensure_union_case_shadow_fixture_built(),
        ensure_rqa_union_fixture_built(),
        ensure_contributor_fixture_built(),
    ];
    let (core, runtime) = (ensure_fsharp_core_dll(), ensure_system_runtime_dll());
    let mut references: Vec<&Path> = vec![&core, &runtime];
    references.extend(libraries);
    let env = env_of(&references);
    let all: Vec<Spelling> = env
        .all_handles()
        .filter(|&entity| env.entity(entity).assembly.name != "System.Runtime")
        .filter(|&entity| {
            let mut chain = env.enclosing_chain(entity).into_iter();
            chain.all(|e| env.is_public(e))
        })
        .flat_map(|entity| spellings(&env, entity))
        .collect();

    let programs: Vec<&[Spelling]> = all.chunks(32).collect();
    let graded = par_map(programs.len(), |i| grade(&env, &libraries, programs[i]));
    let mut failures = Vec::new();
    let mut answered = BTreeSet::new();
    for (wrong, kinds) in graded {
        failures.extend(wrong);
        answered.extend(kinds);
    }
    eprintln!(
        "library_type_paths: {} paths in {} places",
        all.len(),
        PLACES.len()
    );
    for (place, (what, _)) in PLACES.iter().enumerate() {
        for kind in ANSWERED {
            if !answered.contains(&(place, format!("{kind:?}"))) {
                failures.push(format!("no {kind:?} is answered as a {what}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
