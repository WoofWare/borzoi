//! Functions of a library that share a compiled name, compared with F#.
//!
//! ```fsharp
//! [<CompiledName("Add")>]
//! let addInts (a: int) (b: int) = a + b
//!
//! [<CompiledName("Add")>]
//! let addTexts (a: string) (b: string) = a + b
//! ```
//!
//! Both methods are called `Add`, and F# code uses the names `addInts` and
//! `addTexts`. A reader that mixes them up still gives two methods and two
//! names, so these tests compare the type that each name has.
//!
//! - [`each_name_has_its_own_type`] compares every value of every module of the
//!   library (`tests/fixtures/shared_compiled_names_env`).
//! - [`a_use_goes_to_the_library`] uses each name by each way to reach it, a
//!   bare one where an older declaration has the name too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use borzoi_assembly::{
    Access, Ecma335Assembly, EcmaView, Entity, EntityKind, FSharpConstraints, Member, ValFacts,
};
use borzoi_cst::syntax::{TextRange, TextSize};
use borzoi_sema::{AssemblyEnv, Resolution};

use crate::common::type_writer::{fsharp_type, outref_as_byref};
use crate::common::use_grade::{FileBuilder, OurVerdict, Site, grade_project_with_refs};
use crate::common::{
    ensure_shared_compiled_names_built, ensure_system_runtime_dll, fixture_file, fsharp_core_bytes,
    try_fcs_library_members,
};
use crate::infer_operators_diff::{Row, check_against};

fn walk<'a>(entity: &'a Entity, path: &[String], each: &mut impl FnMut(&[String], &'a Entity)) {
    let mut path = path.to_vec();
    // With the suffix that counts type parameters, so that `T` and `T<'a>` are
    // two.
    path.push(
        entity
            .metadata_name
            .as_ref()
            .unwrap_or(&entity.name)
            .clone(),
    );
    each(&path, entity);
    for nested in &entity.nested_types {
        walk(nested, &path, each);
    }
}

/// A module's value: the module's path, the value's F# name and its compiled
/// one.
type Name = (String, String, String);

/// The type of each public value of each module. Extension members are among
/// them, since they compile to methods of the module.
fn ours(dll: &Path) -> BTreeMap<Name, BTreeSet<Option<String>>> {
    let bytes = std::fs::read(dll).expect("read the library");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the library");
    let mut out: BTreeMap<Name, BTreeSet<Option<String>>> = BTreeMap::new();
    for entity in &view
        .enumerate_type_defs()
        .expect("read the library's types")
    {
        walk(entity, &entity.namespace, &mut |path, e| {
            if e.kind != EntityKind::Module {
                return;
            }
            for m in &e.members {
                if let Member::Method(m) = m
                    && m.access == Access::Public
                {
                    let name = m.source_name.as_ref().unwrap_or(&m.name);
                    out.entry((path.join("."), name.clone(), m.name.clone()))
                        .or_default()
                        .insert(fsharp_type(m));
                }
            }
        });
    }
    out
}

/// The types that F# gives each name, each with how many parameters its method has,
/// if F# can count them.
type FSharps = BTreeMap<Name, BTreeSet<(Option<usize>, String)>>;

/// The type of each public value that F# sees in each module.
fn fsharps(dll: &Path, others: &[&Path]) -> Result<FSharps, String> {
    let anchor = fixture_file("shared_compiled_names_anchor", "module Anchor\n");
    let mut out: FSharps = BTreeMap::new();
    for m in try_fcs_library_members(&anchor, dll, others)? {
        // An extension property has no method but its accessors.
        let is_method = matches!(m.kind.as_str(), "method" | "accessor");
        if m.is_public && (m.kind == "value" || m.is_extension && is_method) {
            out.entry((m.path.join("."), m.name, m.compiled_name))
                .or_default()
                .insert((m.parameters, outref_as_byref(&m.ty)));
        }
    }
    Ok(out)
}

/// The types alone.
fn types(of: &BTreeSet<(Option<usize>, String)>) -> BTreeSet<String> {
    of.iter().map(|(_, ty)| ty.clone()).collect()
}

/// The compiled names that borzoi doesn't take back to the F# names that share
/// them, by module, since one of the names is an extension member's or an active
/// pattern's, or F# rejects any use of one. The methods are there by their compiled
/// name.
const NOT_TOLD_APART: [(&str, &str); 9] = [
    ("Lost.Dotted", "String.Bar.Static"),
    ("Lost.Dotted", "String.Foo"),
    ("Lost.Extensions", "Grow"),
    ("Lost.Patterns", "Check"),
    ("Lost.Patterns", "Measure"),
    ("Lost.Rejected", "Gone"),
    ("Lost.Rejected", "Refuse"),
    ("Lost.Swapped", "String.Post"),
    ("Lost.TwoClaims", "String.Bar"),
];

fn is_told_apart(module: &str, compiled: &str) -> bool {
    !NOT_TOLD_APART.contains(&(module, compiled))
}

/// The modules that have a test of their own here: two with types that
/// [`fsharp_type`] can't write ([`a_use_means_what_it_means_to_fsharp`]), and one with
/// two groups of one compiled name ([`the_package_test_groups_names_as_the_reader_does`]).
const TESTED_APART: [&str; 3] = ["Lost.Inline", "Lost.Measures", "Lost.Shapes"];

#[test]
fn each_name_has_its_own_type() {
    let dll = ensure_shared_compiled_names_built();
    let (told, untold): (BTreeMap<_, _>, BTreeMap<_, _>) = ours(dll)
        .into_iter()
        .filter(|((module, ..), _)| !TESTED_APART.contains(&module.as_str()))
        .partition(|((module, _, compiled), _)| is_told_apart(module, compiled));
    let told: BTreeMap<Name, BTreeSet<String>> = told
        .into_iter()
        .map(|(name, types)| {
            let types = types
                .into_iter()
                .map(|ty| ty.unwrap_or_else(|| "unknown".to_string()))
                .collect();
            (name, types)
        })
        .collect();
    let mut fsharps = fsharps(dll, &[]).expect("F# reads the library");
    fsharps.retain(|(module, _, compiled), _| {
        is_told_apart(module, compiled) && !TESTED_APART.contains(&module.as_str())
    });
    assert!(fsharps.len() >= 25, "only {} values", fsharps.len());
    let fsharps: BTreeMap<Name, BTreeSet<String>> = (fsharps.iter())
        .map(|(name, all)| (name.clone(), types(all)))
        .collect();
    assert_eq!(told, fsharps);

    // The others are there, and say that they have no F# name.
    let names: Vec<(&str, &str)> = untold
        .keys()
        .map(|(module, name, compiled)| {
            assert_eq!(name, compiled, "{module}");
            (module.as_str(), compiled.as_str())
        })
        .collect();
    assert_eq!(names, NOT_TOLD_APART);
}

#[test]
fn each_name_has_its_own_documentation_place_and_rules() {
    let dll = ensure_shared_compiled_names_built();
    let anchor = fixture_file("shared_compiled_names_places", "module Anchor\n");
    let places: BTreeMap<(String, String), String> = try_fcs_library_members(&anchor, dll, &[])
        .expect("F# reads the library")
        .into_iter()
        // For a value that a signature file lists, F# gives its place there,
        // and the reader gives the one in the implementation.
        .filter(|m| m.kind == "value" && m.is_public && m.path != ["Lost", "Signed"])
        .filter(|m| is_told_apart(&m.path.join("."), &m.compiled_name))
        .map(|m| ((m.path.join("."), m.name), m.declared))
        .collect();

    let bytes = std::fs::read(dll).expect("read the library");
    let view = Ecma335Assembly::parse(&bytes).expect("parse the library");
    let mut documentation = BTreeSet::new();
    let mut compared = 0;
    let mut rules = BTreeSet::new();
    for entity in &view
        .enumerate_type_defs()
        .expect("read the library's types")
    {
        walk(entity, &entity.namespace, &mut |path, e| {
            for m in &e.members {
                let Member::Method(m) = m else { continue };
                let name = m.source_name.as_ref().unwrap_or(&m.name);
                if path == ["Lost", "Rules"] {
                    let ValFacts::Read(facts) = &m.val_facts else {
                        panic!("{name}: {:?}", m.val_facts)
                    };
                    let free = m
                        .generic_parameters
                        .iter()
                        .all(|p| p.fsharp_constraints == FSharpConstraints::Free);
                    rules.insert((
                        name.clone(),
                        !free,
                        facts.compiler_message.is_some(),
                        facts.requires_explicit_type_arguments,
                    ));
                }
                if let Some(key) = &m.xml_doc_sig {
                    documentation.insert((name.clone(), key.clone()));
                }
                if let Some(theirs) = places.get(&(path.join("."), name.clone())) {
                    let ours = m
                        .definition_range
                        .as_ref()
                        .map(|at| format!("{}:{}:{}", at.file, at.start_line, at.start_column));
                    assert_eq!(ours.as_ref(), Some(theirs), "{name}");
                    compared += 1;
                }
            }
        });
    }
    assert!(compared >= 20, "only {compared} compared");
    let documentation: Vec<(&str, &str)> = documentation
        .iter()
        .map(|(name, key)| (name.as_str(), key.as_str()))
        .collect();
    assert_eq!(
        documentation,
        [
            ("Note", "M:Lost.Documented.Note(System.Boolean)"),
            ("Note", "M:Lost.Documented.Note(System.Char)"),
            ("addFloats", "M:Lost.Sums.Add(System.Double,System.Double)"),
            ("addInts", "M:Lost.Sums.Add(System.Int32,System.Int32)"),
            ("addTexts", "M:Lost.Sums.Add(System.String,System.String)"),
            ("firstPick", "M:Lost.Signed.Pick(System.Int32)"),
            ("lastPick", "M:Lost.Signed.Pick(System.String)"),
            ("noteInt", "M:Lost.Documented.Note(System.Int32)"),
            ("noteText", "M:Lost.Documented.Note(System.String)"),
        ]
    );
    // Whether it has a constraint, a message, and type arguments to write.
    let expected = [
        ("ruleEquality", true, false, false),
        ("ruleExplicit", false, false, true),
        ("ruleNone", false, false, false),
    ];
    assert_eq!(
        rules,
        BTreeSet::from(expected.map(|(name, a, b, c)| (name.to_string(), a, b, c)))
    );
}

/// Set to a folder of packages (`~/.nuget/packages`) to compare the names that
/// share a compiled one in every F# library under it.
const PACKAGES: &str = "BORZOI_FSHARP_LIBRARIES_ROOT";

/// ```sh
/// BORZOI_FSHARP_LIBRARIES_ROOT=~/.nuget/packages nix develop -c \
///   cargo test -p borzoi-sema --test all shared_compiled_names_diff:: \
///   -- --ignored --nocapture
/// ```
#[test]
#[ignore = "reads every F# library in a folder of packages; see BORZOI_FSHARP_LIBRARIES_ROOT"]
fn each_name_in_each_package_has_its_own_type() {
    let root = std::env::var_os(PACKAGES)
        .unwrap_or_else(|| panic!("set {PACKAGES} to a folder of packages"));
    let mut all = Vec::new();
    find_dlls(Path::new(&root), &mut all);
    all.sort();
    // F# reads each library beside one of every other name, which is where its
    // dependencies are.
    let mut one_of_each: BTreeMap<_, &Path> = BTreeMap::new();
    for dll in &all {
        one_of_each.insert(dll.file_name().expect("a file name"), dll);
    }
    let (mut compared, mut unread, mut libraries) = (Compared::default(), Vec::new(), 0);
    for dll in &all {
        let is_fsharp = std::fs::read(dll).is_ok_and(|bytes| {
            Ecma335Assembly::parse(&bytes)
                .and_then(|v| v.fsharp_resources())
                .is_ok_and(|r| !r.is_empty())
        });
        if !is_fsharp {
            continue;
        }
        let others: Vec<&Path> = one_of_each
            .iter()
            .filter(|(name, _)| Some(**name) != dll.file_name() && **name != "FSharp.Core.dll")
            .map(|(_, path)| *path)
            .collect();
        match fsharps(dll, &others) {
            Ok(fsharps) => compared.add(dll, &fsharps),
            Err(e) => {
                unread.push(format!("{}: {e}", dll.display()));
                continue;
            }
        }
        libraries += 1;
    }
    eprintln!(
        "{libraries} libraries: {compared:#?}\n{} that F# can't read alone:\n{}",
        unread.len(),
        unread.join("\n")
    );
    assert!(compared.groups > 0, "no shared name under {root:?}");
    assert_eq!(compared.wrong, Vec::<String>::new());
}

/// The names that share a compiled one, as the reader has them and as F# has.
#[derive(Debug, Default)]
struct Compared {
    groups: usize,
    /// How many F# names have F#'s types.
    agree: usize,
    /// The names of groups of which none has a method.
    untold: Vec<String>,
    /// Those of which [`fsharp_type`] can't write the type as F# does.
    ungraded: Vec<String>,
    wrong: Vec<String>,
}

impl Compared {
    /// Compare the groups of `dll`. Like the reader's, the functions in one share
    /// a compiled name and have as many parameters.
    fn add(&mut self, dll: &Path, fsharps: &FSharps) {
        let ours = ours(dll);
        let mut sharing: BTreeMap<(&str, &str, Option<usize>), BTreeSet<&Name>> = BTreeMap::new();
        for (name, all) in fsharps {
            for (parameters, _) in all {
                let group = (name.0.as_str(), name.2.as_str(), *parameters);
                sharing.entry(group).or_default().insert(name);
            }
        }
        for names in sharing.values().filter(|names| names.len() > 1) {
            self.groups += 1;
            let none_is_told = names
                .iter()
                .all(|name| name.1 == name.2 || !ours.contains_key(*name));
            for &name in names {
                let here = format!("{}: {name:?}", dll.display());
                let theirs = types(&fsharps[name]);
                match ours.get(name) {
                    None if none_is_told => self.untold.push(here),
                    None => self
                        .wrong
                        .push(format!("{here}: the reader doesn't have it")),
                    Some(ours) if ours.iter().flatten().eq(&theirs) => self.agree += 1,
                    // The type of another name, or one that can't be written?
                    Some(ours) => {
                        let of_another = fsharps.iter().any(|(other, all)| {
                            other != name
                                && (&other.0, &other.2) == (&name.0, &name.2)
                                && ours.iter().flatten().eq(&types(all))
                        });
                        let here = format!("{here}: ours {ours:?}, F#'s {theirs:?}");
                        if of_another {
                            self.wrong.push(here);
                        } else {
                            self.ungraded.push(here);
                        }
                    }
                }
            }
        }
    }
}

/// [`each_name_in_each_package_has_its_own_type`] over the library of this file, which
/// has a group that is told apart beside one of the same compiled name that isn't.
#[test]
fn the_package_test_groups_names_as_the_reader_does() {
    let dll = ensure_shared_compiled_names_built();
    let mut compared = Compared::default();
    compared.add(dll, &fsharps(dll, &[]).expect("F# reads the library"));
    assert_eq!(compared.wrong, Vec::<String>::new());
    assert!(compared.agree > 30, "{compared:#?}");
    let untold = |name: &str| compared.untold.iter().any(|here| here.contains(name));
    assert!(untold("|Mixed|_|") && untold("mixTwo"), "{compared:#?}");
    assert!(!untold("mixInt") && !untold("mixText"), "{compared:#?}");
}

fn find_dlls(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read a folder of packages") {
        let path = entry.expect("a folder entry").path();
        if path.is_dir() {
            find_dlls(&path, out);
        } else if path.extension().is_some_and(|e| e == "dll")
            && path.components().any(|c| c.as_os_str() == "lib")
        {
            out.push(path);
        }
    }
}

/// The active patterns of `Lost.Patterns`, each with a use of its parameter.
const PATTERNS: [(&str, &str); 3] = [("IsOver", "1"), ("IsBelow", "1L"), ("IsBetween", "\"one\"")];

/// The functions of [`NOT_TOLD_APART`] whose name borzoi doesn't know that the
/// module has, so a bare use goes to an older function of the name.
const GOES_TO_AN_OLDER_ONE: [&str; 5] = [
    "open Lost.Extensions.growBool",
    "open Lost.TwoClaims.foo",
    "pattern IsOver",
    "pattern IsBelow",
    "pattern IsBetween",
];

/// `name` as F# code writes it.
fn written(name: &str) -> String {
    if name.contains('.') {
        format!("``{name}``")
    } else {
        name.to_string()
    }
}

#[test]
fn a_use_goes_to_the_library() {
    let dll = ensure_shared_compiled_names_built();
    let bytes = std::fs::read(dll).expect("read the library");
    let views = [
        Ecma335Assembly::parse(fsharp_core_bytes()).expect("parse FSharp.Core"),
        Ecma335Assembly::parse(&bytes).expect("parse the library"),
    ];
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");

    // Every function of the library, by its module, and its type if borzoi can
    // tell which method it is.
    let anchor = fixture_file("shared_compiled_names_functions", "module Anchor\n");
    let functions: Vec<(String, String, Option<String>)> =
        try_fcs_library_members(&anchor, dll, &[])
            .expect("F# reads the library")
            .into_iter()
            .filter(|m| m.kind == "value" && m.is_public && !m.name.starts_with('|'))
            // F# rejects a plain use of some of these.
            .filter(|m| {
                let module = m.path.join(".");
                !["Helpers", "Lost.Rules", "Lost.Rejected"].contains(&module.as_str())
                    && !TESTED_APART.contains(&module.as_str())
            })
            .filter(|m| !m.ty.contains('&') && !m.ty.contains("byref<"))
            .map(|m| {
                let module = m.path.join(".");
                let ty = is_told_apart(&module, &m.compiled_name).then_some(m.ty);
                (module, m.name, ty)
            })
            .collect();

    let mut old = FileBuilder::new(0);
    old.line("module Old");
    for (_, name, _) in &functions {
        old.line(&format!("let {} = \"old\"", written(name)));
    }
    let mut old_patterns = FileBuilder::new(1);
    old_patterns.line("module OldPatterns");
    for (case, _) in PATTERNS {
        old_patterns.line(&format!("let (|{case}|_|) (n: int) = Some \"old\""));
    }

    let mut files = vec![
        ("Old.fs".to_string(), old.text),
        ("OldPatterns.fs".to_string(), old_patterns.text),
    ];
    let mut sites: Vec<Site> = Vec::new();
    // What each use should go to, and the name at the end of it, which is
    // where borzoi says what a dotted name is.
    let mut expected: BTreeMap<String, (&str, &str)> = BTreeMap::new();
    let mut last_names: BTreeMap<String, String> = BTreeMap::new();
    let modules: BTreeSet<&String> = functions.iter().map(|(module, ..)| module).collect();
    for (m, module) in modules.into_iter().enumerate() {
        let short = module.strip_prefix("Lost.").expect("a module of Lost");
        // How a file reaches the module, and what goes in front of a name in it.
        let routes = [
            ("open", format!("open {module}"), String::new()),
            ("path", String::new(), format!("{module}.")),
            ("part", "open Lost".to_string(), format!("{short}.")),
        ];
        // F# opens this one with its namespace.
        let by_itself =
            (short == "Auto").then(|| ("itself", "open Lost".to_string(), String::new()));
        for (route, open, prefix) in routes.into_iter().chain(by_itself) {
            let mut file = FileBuilder::new(files.len());
            file.line(&format!("module Use{m}{route}"));
            // A dotted name says which module it means, so the older names
            // matter only to a bare one.
            if prefix.is_empty() {
                file.line("open Old");
            }
            file.line(&open);
            for (i, (_, name, ty)) in functions.iter().filter(|(of, ..)| of == module).enumerate() {
                let label = format!("{route} {module}.{name}");
                let last = written(name);
                let text = format!("{prefix}{last}");
                file.probe(
                    &format!("let u{i} () = {text}"),
                    &text,
                    label.clone(),
                    &mut sites,
                );
                last_names.insert(label.clone(), last);
                if let Some(ty) = ty {
                    expected.insert(label, (name, ty));
                }
            }
            files.push((format!("Use{m}{route}.fs"), file.text));
        }
    }
    let mut file = FileBuilder::new(files.len());
    file.line("module UsePatterns");
    file.line("open OldPatterns");
    file.line("open Lost.Patterns");
    for (i, (case, parameter)) in PATTERNS.into_iter().enumerate() {
        file.probe(
            &format!("let p{i} n = match n with {case} {parameter} m -> m + 1 | _ -> 0"),
            case,
            format!("pattern {case}"),
            &mut sites,
        );
    }
    files.push(("UsePatterns.fs".into(), file.text));
    let files: Vec<(&str, String)> = files.iter().map(|(n, s)| (n.as_str(), s.clone())).collect();
    let graded =
        grade_project_with_refs("shared_compiled_names", &files, &sites, &[], &env, &[dll]);
    let mut failures = graded.completeness_failures;
    let mut answered = 0;
    let mut to_an_older_one = Vec::new();
    for (g, site) in graded.sites.iter().zip(&sites) {
        assert!(
            g.errors.is_empty(),
            "F# rejects {}: {:?}",
            g.label,
            g.errors
        );
        assert_eq!(g.record, None, "{}: F# goes to the older name", g.label);
        let ours = match (&g.ours, last_names.get(&g.label)) {
            (OurVerdict::Declined, Some(last)) => {
                let end = site.range.end();
                let last = TextRange::new(end - TextSize::of(last.as_str()), end);
                graded.proj.file(site.file).resolution_at(last)
            }
            (OurVerdict::Assembly(r), _) => Some(*r),
            (OurVerdict::Declined, None) => None,
            (OurVerdict::Committed(..), _) if expected.contains_key(&g.label) => {
                failures.push(format!("{}: ours {:?}", g.label, g.ours));
                continue;
            }
            (OurVerdict::Committed(..), _) => {
                to_an_older_one.push(g.label.as_str());
                continue;
            }
        };
        match (ours, expected.get(&g.label)) {
            (Some(Resolution::Member { parent, idx }), Some((name, ty))) => {
                let member = env.member_at(parent, idx);
                let Member::Method(m) = member else {
                    panic!("{}: {member:?}", g.label)
                };
                answered += 1;
                let found = (m.source_name.as_deref().unwrap_or(&m.name), fsharp_type(m));
                if found != (*name, Some((*ty).to_string())) {
                    failures.push(format!("{}: ours {found:?}, F#'s {ty}", g.label));
                }
            }
            (None | Some(Resolution::Deferred(_) | Resolution::Unresolved), None) => {}
            (ours, _) => failures.push(format!("{}: ours {ours:?}", g.label)),
        }
    }
    assert_eq!(to_an_older_one, GOES_TO_AN_OLDER_ONE);
    assert!(
        failures.is_empty(),
        "{} of {} uses:\n{}",
        failures.len(),
        graded.sites.len(),
        failures.join("\n")
    );
    assert_eq!(answered, expected.len());
}

/// What a method says of its function besides its name: how its arguments are
/// grouped, what its types must satisfy, whether F# accepts a use at all. borzoi uses
/// each of those once it knows the function, so each is in here, in functions that
/// share a compiled name: the function, its arguments, and one of another type.
const FUNCTIONS: [(&str, &[&str], &str); 31] = [
    ("Sums.addInts", &["1", "2"], "'c'"),
    ("Sums.addTexts", &["\"s\"", "\"t\""], "'c'"),
    ("Results.length", &["[ 1 ]"], "'c'"),
    ("Results.longLength", &["[ 1 ]"], "'c'"),
    ("Groups.joinCurried", &["1", "\"s\""], "'c'"),
    ("Groups.joinTupled", &["(\"s\", 1)"], "'c'"),
    ("Groups.joinLater", &["true", "false"], "'c'"),
    ("Groups.joinUnit", &["()"], "'c'"),
    ("Tuples.packPlain", &["1"], "'c'"),
    ("Tuples.packStruct", &["1"], "'c'"),
    ("Tuples.packOne", &["1"], "'c'"),
    ("Returns.backInt", &["1", "2"], "'c'"),
    ("Returns.backText", &["\"s\"", "\"t\""], "'c'"),
    ("Measures.walkMetres", &["1.0<Lost.Measures.m>"], "1.0"),
    ("Measures.walkDistance", &["1.0<Lost.Measures.m>"], "1.0"),
    ("Measures.walkPlain", &["1.0"], "1.0<Lost.Measures.m>"),
    ("Measures.walkAny", &["1.0<Lost.Measures.m>"], "'c'"),
    ("Marked.markOld", &["1"], "'c'"),
    ("Marked.markNoted", &["\"s\""], "1"),
    ("Marked.markNew", &["'c'"], "1"),
    ("Marked.markNone", &["true"], "1"),
    ("Constraints.needComparison", &["1"], "id"),
    ("Constraints.needStruct", &["1"], "\"s\""),
    ("Constraints.needNull", &["\"s\""], "1"),
    ("Inline.needAdd", &["1"], "true"),
    ("Capitals.First", &["1"], "'c'"),
    ("Capitals.Second", &["\"s\""], "'c'"),
    ("Generics.makeOne", &["1"], "1"),
    ("Generics.makePair", &["(1, 'c')"], "'c'"),
    ("Generics.makeInt", &["1"], "'c'"),
    ("Rules.ruleEquality", &["1"], "id"),
];

/// More uses, each in a module and with a name that the file has.
const MORE: [(&str, &str); 22] = [
    ("Operators", "1 +++ 2"),
    ("Operators", "\"s\" +-- \"t\""),
    ("Operators", "List.map ((+++) 1) [ 2 ]"),
    ("Operators", "(+--)"),
    ("Operators", "1 +-- 2"),
    ("Rules", "ruleExplicit<int> 1"),
    ("Rules", "ruleExplicit 1"),
    ("Rules", "ruleExplicit"),
    ("Generics", "makeOne<int> 1"),
    ("Generics", "makeInt<int> 1"),
    ("References", "let mutable x = 1 in readReference &x"),
    ("References", "let mutable x = 1 in readValue x"),
    ("References", "readReference 1"),
    ("Capitals", "match 1 with First -> First | _ -> 2"),
    ("Capitals", "match 1 with First x -> x | _ -> 2"),
    (
        "Patterns",
        "match 1 with IsOver limit n -> (limit, n) | _ -> (limit, 2)",
    ),
    ("Patterns", "match 1 with IsBetween text n -> n | _ -> 2"),
    ("Patterns", "(|IsOver|_|) 1 2"),
    ("Rejected", "refuseAny 1"),
    ("Rejected", "refuseNot 1"),
    ("Rejected", "goneAny 1"),
    ("Rejected", "goneNot 1"),
];

/// Each function in every kind of use, compared with F# in the type of each
/// expression and new name, and in where each name goes.
#[test]
fn a_use_means_what_it_means_to_fsharp() {
    let dll = ensure_shared_compiled_names_built();
    let system_runtime = ensure_system_runtime_dll();
    let bytes: Vec<Vec<u8>> = [
        system_runtime.as_path(),
        &system_runtime.with_file_name("netstandard.dll"),
        dll,
    ]
    .into_iter()
    .map(|path| std::fs::read(path).expect("read a library"))
    .collect();
    let views: Vec<Ecma335Assembly> = std::iter::once(fsharp_core_bytes())
        .chain(bytes.iter().map(Vec::as_slice))
        .map(|bytes| Ecma335Assembly::parse(bytes).expect("parse a library"))
        .collect();
    let env = AssemblyEnv::from_views(&views).expect("read the libraries");

    // The uses of each module, and the application to one argument in them, which
    // is where borzoi gives a type.
    let mut programs: BTreeMap<&str, Vec<(String, Option<String>)>> = BTreeMap::new();
    for (path, arguments, other) in FUNCTIONS {
        let (module, f) = path.split_once('.').expect("a function of a module");
        let (one, all) = (format!("{f} {}", arguments[0]), arguments.join(" "));
        let uses = programs.entry(module).or_default();
        uses.push((one.clone(), Some(one.clone())));
        for text in [
            f.to_string(),
            format!("{f} {all}"),
            format!("({f}) {all}"),
            format!("{} |> {f}", arguments[0]),
            format!("List.map {f} [ {} ]", arguments[0]),
            format!("let g = {f} in g {all}"),
            format!("fun p -> ({f} p, p)"),
            format!("match {one} with r -> (r, 1)"),
            format!("({one}, limit)"),
            format!("{f} {other}"),
            format!("{other} |> {f}"),
            format!("fun p -> ({f} p, p = {other})"),
            format!("{f} {all} 'x'"),
        ] {
            uses.push((text, None));
        }
    }
    for (module, text) in MORE {
        programs
            .entry(module)
            .or_default()
            .push((text.into(), None));
    }

    let (mut wrong, mut typed, mut untyped) = (Vec::new(), 0, Vec::new());
    for (module, uses) in programs {
        let mut file = FileBuilder::new(0);
        file.line(&format!("module Use{module}"));
        // Older ones of the same names, and two that a pattern can name.
        file.line("module Old =");
        for (path, ..) in FUNCTIONS.iter().filter(|f| f.0.starts_with(module)) {
            let name = path.rsplit('.').next().expect("a name");
            file.line(&format!("    let {name} (a: decimal) (b: decimal) = a"));
        }
        file.line("    let limit = \"limit\"");
        file.line("    let text = 1.5M");
        file.line("open Old");
        file.line(&format!("open Lost.{module}"));
        let (mut rows, mut sites) = (Vec::new(), Vec::new());
        for (i, (text, application)) in uses.iter().enumerate() {
            let head = format!("let u{i} () = ");
            let start = file.text.len() + head.len();
            if application.is_some() {
                let range = (start, start + text.len());
                rows.push((Row { range, synth: true }, text.clone()));
            }
            // Every name in it.
            let is_name = |c: char| c.is_alphanumeric() || c == '_';
            let mut at = 0;
            for word in text.split(|c| !is_name(c)) {
                if word.starts_with(char::is_alphabetic) {
                    let from = u32::try_from(start + at).expect("a short file");
                    sites.push(Site {
                        file: 0,
                        range: TextRange::at(from.into(), TextSize::of(word)),
                        label: format!("`{word}` in `{text}`"),
                    });
                }
                at += word.len() + 1;
            }
            file.line(&format!("{head}{text}"));
        }
        let only_rows: Vec<Row> = rows.iter().map(|(row, _)| *row).collect();
        let label = format!("shared_compiled_names_{}", module.to_lowercase());
        let checked = check_against((&env, vec![dll]), &label, &file.text, &only_rows, false)
            .expect("F# reads the file");
        for (row, text) in rows {
            if checked.committed_rows.contains(&row.range) {
                typed += 1;
            } else {
                untyped.push(text);
            }
        }

        let files = [("Use.fs", file.text)];
        let graded = grade_project_with_refs(&label, &files, &sites, &[], &env, &[dll]);
        wrong.extend(graded.completeness_failures);
        for g in &graded.sites {
            let fsharps = g.record_use.as_ref().and_then(|u| u.full_name.as_deref());
            let is_right = match g.ours {
                OurVerdict::Declined => true,
                OurVerdict::Committed(file, range) => g.record == Some((file, range)),
                OurVerdict::Assembly(Resolution::Member { parent, idx }) => {
                    let name = env.member_display_name(parent, idx);
                    let parent = env.entity_full_name(parent);
                    !parent.starts_with("Lost.")
                        || fsharps == Some(format!("{parent}.{name}").as_str())
                }
                OurVerdict::Assembly(_) => true,
            };
            if !is_right {
                wrong.push(format!(
                    "{module}: {}: {:?}, F#'s {:?}",
                    g.label, g.ours, g.record_use
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(typed >= 15, "only {typed} have a type");
    assert_eq!(untyped, UNTYPED);
}

/// The applications that borzoi gives no type: F#'s has a constraint, a unit of
/// measure or a tuple that borzoi doesn't read from the method.
const UNTYPED: [&str; 8] = [
    "needStruct 1",
    "needNull \"s\"",
    "needAdd 1",
    "walkMetres 1.0<Lost.Measures.m>",
    "walkDistance 1.0<Lost.Measures.m>",
    "walkAny 1.0<Lost.Measures.m>",
    "packStruct 1",
    "packOne 1",
];
