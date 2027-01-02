//! Type arguments written after the name of a library's function, compared with F#.
//!
//! ```fsharp
//! let a () = Lib.Functions.two<int, string>
//! let b () = Lib.Functions.two<int>
//! ```
//!
//! F# accepts the first. In the second it reports FS0687 and finds nothing at `two`, and so
//! must borzoi. At a method, or at a function without type parameters, F# reports another
//! error and finds the name. Wherever it finds one, an answer must stay.
//!
//! Each function and method of the library (`tests/fixtures/type_arguments_env`), and some
//! of FSharp.Core's and .NET's, gets every number of type arguments from none to four. A
//! function's name there starts with how many it takes.

use std::collections::BTreeSet;
use std::path::Path;

use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange, TextSize};
use borzoi_sema::{AssemblyEnv, ProjectItems, Resolution, SyntaxRecovery, resolve_file};

use crate::common::use_grade::{FileBuilder, OurVerdict, Site, grade_project_with_refs};
use crate::common::{
    FileUses, NormalisedProjectUse, ensure_system_runtime_dll, ensure_type_arguments_built,
    fixture_tree, fsharp_core_bytes, invoke_fcs_dump_project_with_refs, parse_fcs_uses_project,
};

/// The functions and methods, each with its type parameters: `t` for a type and `m` for a
/// unit of measure.
const FUNCTIONS: [(&str, &[(&str, &str)]); 4] = [
    (
        "Lib.Functions",
        &[
            ("none", ""),
            ("one", "t"),
            ("two", "tt"),
            ("three", "ttt"),
            ("oneWritten", "t"),
            ("twoWritten", "tt"),
            ("oneUnused", "t"),
            ("twoUnused", "tt"),
            ("oneValue", "t"),
            ("noneValue", ""),
            ("noneMutable", ""),
            ("oneResult", "t"),
            ("oneInline", "t"),
            ("twoMember", "tt"),
            ("oneCompared", "t"),
            ("twoRenamed", "tt"),
            ("noneLiteral", ""),
        ],
    ),
    (
        "Lib.Measures",
        &[
            ("none", ""),
            ("one", "m"),
            ("two", "tm"),
            ("twoBoth", "mm"),
            ("oneUnused", "m"),
            ("oneBeside", "t"),
        ],
    ),
    ("Lib.Aliased", &[("none", ""), ("one", "t")]),
    (
        "Lib.Methods",
        &[
            ("None", ""),
            ("One", "t"),
            ("Two", "tt"),
            ("OneWritten", "t"),
            ("OneMeasure", "m"),
            ("Property", ""),
        ],
    ),
];

/// Functions of other libraries.
const OTHERS: [(&str, &str); 10] = [
    ("List.map", "tt"),
    ("List.empty", "t"),
    ("List.length", "t"),
    ("id", "t"),
    ("not", ""),
    ("fst", "tt"),
    ("typeof", "t"),
    ("nameof", "t"),
    ("System.Array.Empty", "t"),
    ("System.Math.Sign", ""),
];

/// FSharp.Core, the runtime's types and the library.
fn env() -> AssemblyEnv {
    let dll = ensure_type_arguments_built();
    let runtime = ensure_system_runtime_dll();
    let bytes: Vec<Vec<u8>> = [&runtime, dll]
        .map(|path: &Path| std::fs::read(path).expect("read a library"))
        .into();
    let views: Vec<Ecma335Assembly> = std::iter::once(fsharp_core_bytes())
        .chain(bytes.iter().map(Vec::as_slice))
        .map(|bytes| Ecma335Assembly::parse(bytes).expect("parse a library"))
        .collect();
    AssemblyEnv::from_views(&views).expect("read the libraries")
}

#[test]
fn a_function_with_a_wrong_number_of_type_arguments_has_no_answer() {
    let mut names: Vec<(String, String, &'static str)> = Vec::new();
    for (owner, functions) in FUNCTIONS {
        let open = if owner == "Lib.Methods" {
            "open type"
        } else {
            "open"
        };
        for &(name, parameters) in functions {
            names.push((String::new(), format!("{owner}.{name}"), parameters));
            names.push((format!("{open} {owner}"), name.to_string(), parameters));
        }
    }
    names.extend(OTHERS.map(|(name, parameters)| (String::new(), name.to_string(), parameters)));

    let mut file = FileBuilder::new(0);
    file.line("module Use");
    let mut sites = Vec::new();
    for (i, (open, name, parameters)) in names.iter().enumerate() {
        file.line(&format!("module M{i} ="));
        if !open.is_empty() {
            file.line(&format!("    {open}"));
        }
        for written in [None, Some(1), Some(2), Some(3), Some(4)] {
            let kinds = parameters.chars().chain(std::iter::repeat('t'));
            let arguments: Vec<&str> = kinds
                .take(written.unwrap_or_default())
                .map(|kind| if kind == 'm' { "Lib.Measures.m" } else { "int" })
                .collect();
            let arguments = match written {
                None => String::new(),
                Some(_) => format!("<{}>", arguments.join(", ")),
            };
            let n = sites.len();
            let head = format!("    let u{n} () = ");
            let start = u32::try_from(file.text.len() + head.len()).expect("a short file");
            file.line(&format!("{head}{name}{arguments}"));
            sites.push(Site {
                file: 0,
                range: TextRange::at(start.into(), TextSize::of(name.as_str())),
                label: format!("`{name}{arguments}` after `{open}`"),
            });
        }
    }

    let dll = ensure_type_arguments_built();
    let env = env();
    let files = [("Use.fs", file.text)];
    let graded = grade_project_with_refs("type_arguments", &files, &sites, &[], &env, &[dll]);

    let mut wrong = graded.completeness_failures;
    let (mut found, mut lost, mut left, mut unanswered) = (0, 0, BTreeSet::new(), 0);
    for g in &graded.sites {
        let fsharps = g.record_use.as_ref().and_then(|u| u.full_name.as_deref());
        let fsharps = fsharps.map(|name| name.replace("``", ""));
        let ours = match g.ours {
            OurVerdict::Declined => None,
            OurVerdict::Assembly(Resolution::Member { parent, idx }) => Some(format!(
                "{}.{}",
                env.entity_full_name(parent),
                env.member_display_name(parent, idx)
            )),
            ref other => panic!("{}: {other:?}", g.label),
        };
        match (ours, fsharps) {
            (None, Some(name)) if UNANSWERED.contains(&&*name) => unanswered += 1,
            (ours, Some(fsharps)) if ours.as_ref() == Some(&fsharps) => found += 1,
            (Some(ours), None) => {
                left.insert(ours);
            }
            (None, None) => {
                assert!(g.errors.contains(&687), "{}: {:?}", g.label, g.errors);
                lost += 1;
            }
            (ours, fsharps) => wrong.push(format!("{}: {ours:?}, F#'s {fsharps:?}", g.label)),
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert!(found > 100 && lost > 80, "{found} and {lost}");
    assert_eq!(Vec::from_iter(left), LEFT);
    assert_eq!(unanswered, 5 * UNANSWERED.len());
}

/// What borzoi never answers for, with or without type arguments: a group of overloads.
const UNANSWERED: [&str; 1] = ["System.Math.Sign"];

/// Functions that borzoi still answers for, after a wrong number of type arguments. Their
/// types have a unit of measure, and the metadata doesn't say how many of their type
/// parameters are units.
const LEFT: [&str; 5] = [
    "Lib.Measures.one",
    "Lib.Measures.oneBeside",
    "Lib.Measures.oneUnused",
    "Lib.Measures.two",
    "Lib.Measures.twoBoth",
];

/// What borzoi and F# each have at every site of each of `files`, which may have syntax
/// errors. No file uses another.
fn of_unfinished(
    label: &str,
    files: &[(String, Vec<Site>)],
) -> Vec<Vec<(Option<Resolution>, Option<NormalisedProjectUse>)>> {
    let env = env();
    let names: Vec<String> = (0..files.len()).map(|i| format!("F{i}.fs")).collect();
    let tree: Vec<(&str, &str)> = (names.iter().zip(files))
        .map(|(name, (source, _))| (&**name, &**source))
        .collect();
    let (_, written) = fixture_tree(label, &tree);
    let paths: Vec<&Path> = written.iter().map(|(path, _)| path.as_path()).collect();
    let json = invoke_fcs_dump_project_with_refs(&paths, &[ensure_type_arguments_built()]);
    let uses = parse_fcs_uses_project(&json, &written);
    let of_file = |((source, sites), uses): (&(String, Vec<Site>), &FileUses)| {
        let parsed = parse(source);
        let recovery = SyntaxRecovery::of(&parsed);
        let file = ImplFile::cast(parsed.root).expect("an implementation file");
        let resolved = resolve_file(&file, &ProjectItems::default(), &env, &recovery);
        let at = |range: TextRange| {
            let (start, end) = (range.start().into(), range.end().into());
            let found = uses.uses.iter().find(|u| (u.start, u.end) == (start, end));
            let ours = resolved.resolution_at(range);
            let ours = ours.filter(|ours| !matches!(ours, Resolution::Deferred(_)));
            (ours, found.cloned())
        };
        sites.iter().map(|site| at(site.range)).collect()
    };
    assert_eq!(uses.len(), files.len());
    files.iter().zip(&uses).map(of_file).collect()
}

/// The argument keeps its answers, whatever the type arguments. To a method, `flag = true`
/// would be a named argument.
#[test]
fn an_argument_after_a_wrong_number_of_type_arguments_keeps_its_answer() {
    let mut file = FileBuilder::new(0);
    file.line("module Use");
    let mut sites = Vec::new();
    for (n, arguments) in ["<int, int>", "<int>", "<int,>"].into_iter().enumerate() {
        let declaration =
            format!("let u{n} (flag: bool) = Lib.Functions.twoUnused{arguments}(flag = true)");
        let label = format!("`flag` after `{arguments}`");
        file.probe(&declaration, "flag = ", label, &mut sites);
        let site = sites.last_mut().expect("a site");
        site.range = TextRange::at(site.range.start(), TextSize::of("flag"));
    }
    let found = of_unfinished("type_arguments_then", &[(file.text, sites.clone())]);
    for (found, site) in found[0].iter().zip(&sites) {
        assert!(
            matches!(found.0, Some(Resolution::Local(_))),
            "{}",
            site.label
        );
    }
}

/// Only a list right after the name counts. F# rejects one anywhere else, and finds the name.
#[test]
fn type_arguments_that_arent_the_names_take_no_answer_back() {
    let mut file = FileBuilder::new(0);
    file.line("module Use");
    let mut sites = Vec::new();
    let name = "Lib.Functions.two";
    for use_ in [
        "(@)<int>",
        "(@)<int, int>",
        "@<int, int><int>",
        "(@<int, int>)<int>",
        "(@ 1)<int>",
        "(@ 1 2)<int>",
    ] {
        let line = format!("let u{} () = {}", sites.len(), use_.replace('@', name));
        file.probe(&line, name, line.clone(), &mut sites);
    }
    let found = of_unfinished("type_arguments_elsewhere", &[(file.text, sites.clone())]);
    for ((ours, fsharps), site) in found[0].iter().zip(&sites) {
        println!("{}: {} {}", site.label, ours.is_some(), fsharps.is_some());
        assert_eq!(ours.is_some(), fsharps.is_some(), "{}", site.label);
    }
}

/// What can stand between the angle brackets while one types.
const PIECES: [&str; 12] = [
    "int",
    ",",
    "*",
    "->",
    "_",
    "'a",
    "#",
    "1",
    "[]",
    "List<int>",
    ":>",
    ";",
];

/// Whatever up to three pieces are between the brackets, no answer is lost where F# finds the
/// function, or where our parser doesn't get to the end of the list.
#[test]
fn a_list_with_errors_loses_no_answer() {
    let mut lists = vec![String::new()];
    let mut last = lists.clone();
    for _ in 0..3 {
        let longer = last
            .iter()
            .flat_map(|list| PIECES.map(|piece| format!("{list} {piece}")));
        last = longer.collect();
        lists.extend_from_slice(&last);
    }
    let names = ["one", "two", "three"].map(|name| format!("Lib.Functions.{name}"));
    let mut files = Vec::new();
    for (list, name) in (lists.iter()).flat_map(|list| names.iter().map(move |name| (list, name))) {
        let mut file = FileBuilder::new(files.len());
        file.line(&format!("module F{}", files.len()));
        let mut sites = Vec::new();
        let line = format!("let u () = {name}<{list}>");
        file.probe(&line, name, line.clone(), &mut sites);
        files.push((file.text, sites));
    }
    let (mut lost, mut withheld, mut answered) = (Vec::new(), 0, 0);
    for (found, (_, sites)) in of_unfinished("type_lists", &files).iter().zip(&files) {
        match &found[0] {
            (None, Some(_)) => lost.push(&sites[0].label),
            // At a `;` our parser stops, so we don't know what we counted.
            (None, None) if sites[0].label.contains(';') => lost.push(&sites[0].label),
            (None, None) => withheld += 1,
            (Some(_), _) => answered += 1,
        }
    }
    assert!(lost.is_empty(), "{} lost: {lost:#?}", lost.len());
    println!("{withheld} withheld, {answered} answered");
    assert!(withheld > 300 && answered > 5000);
}
