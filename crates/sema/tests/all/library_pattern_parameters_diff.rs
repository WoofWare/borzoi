//! Names that may be parameters of a library's active pattern.
//!
//! `let (|Above|_|) (p: int) : int -> unit option = id (fun n -> …)` writes one
//! argument and its type takes two, so in `Above limit` F# reads `limit` as a
//! parameter. By what the definition writes, it would be a new name for the
//! result. borzoi gives no answer for a name that the type says may be a
//! parameter.
//!
//! - [`a_name_that_may_be_a_parameter_gets_no_answer`] compares each use with F#.
//! - [`a_count_only_takes_answers_away`] resolves many more programs, including
//!   ones that F# rejects, with the type's count and without. It may take an
//!   answer away, and never changes one or adds one.

use std::collections::BTreeMap;
use std::path::PathBuf;

use borzoi_assembly::Ecma335Assembly;
use borzoi_cst::parser::parse;
use borzoi_cst::syntax::{AstNode, ImplFile, TextRange};
use borzoi_sema::{
    AssemblyEnv, ProjectFile, Resolution, ResolvedProject, SourceFile, SyntaxRecovery,
    infer_project, qualified_names, resolve_project_files,
};

use crate::common::use_grade::{
    FcsVerdict, FileBuilder, OurVerdict, Site, grade_project_with_refs, is_wrong,
};
use crate::common::{ensure_library_pattern_parameters_built, fsharp_core_bytes};

/// A pattern of the library that F# accepts a use of: its name, how many
/// parameters its definition writes, how many its type takes, and whether its
/// result can be given a name and can be left out.
const PATTERNS: [(&str, usize, usize, bool, bool); 19] = [
    ("W0T1", 0, 1, true, false),
    ("W0T2", 0, 2, true, false),
    ("W0T3", 0, 3, true, false),
    ("W1T2", 1, 2, true, false),
    ("W1T3", 1, 3, true, false),
    ("W2T3", 2, 3, true, false),
    ("W1T1", 1, 1, true, false),
    ("W2T2", 2, 2, true, false),
    ("Unit0T1", 0, 1, true, true),
    ("Unit1T2", 1, 2, true, true),
    ("Bool0T1", 0, 1, false, true),
    ("Function0T1", 0, 1, true, false),
    ("Struct0T1", 0, 1, true, false),
    ("Short0T1", 0, 1, true, false),
    ("Inferred0T2", 0, 2, true, false),
    ("Generic0T1", 0, 1, true, false),
    ("Inline0T1", 0, 1, true, false),
    // In a pattern that always matches, the last is the result, whatever the
    // definition writes.
    ("Total0T1", 1, 1, true, false),
    ("Total1T1", 1, 1, true, false),
];

/// The others of the library.
const OTHERS: [&str; 9] = [
    "V1",
    "V2",
    "Renamed0T1",
    "Shared0T1",
    "Gone0T1",
    "Unmade0T1",
    "``A-B``",
    "Even",
    "Missing",
];

fn library() -> AssemblyEnv {
    let bytes = std::fs::read(ensure_library_pattern_parameters_built()).expect("read the library");
    let views = [
        Ecma335Assembly::parse(fsharp_core_bytes()).expect("parse FSharp.Core"),
        Ecma335Assembly::parse(&bytes).expect("parse the library"),
    ];
    AssemblyEnv::from_views(&views).expect("read the libraries")
}

#[test]
fn a_name_that_may_be_a_parameter_gets_no_answer() {
    const NAMES: [&str; 4] = ["a", "b", "c", "d"];
    let mut file = FileBuilder::new(0);
    file.line("module Uses");
    file.line("open FSharp.Quotations");
    file.line("open FSharp.Quotations.Patterns");
    file.line("open FSharp.Quotations.DerivedPatterns");
    file.line("open Pats.Patterns");
    for name in NAMES {
        file.line(&format!("let {name} = 1"));
    }
    let mut sites: Vec<Site> = Vec::new();
    // Whether each site's name may be a parameter that the definition doesn't
    // write, and whether it is the last argument.
    let mut places: Vec<(bool, bool)> = Vec::new();
    let mut uses = 0;
    for (pattern, written, takes, has_result, may_omit) in PATTERNS {
        let counts = may_omit.then_some(takes).into_iter();
        for count in counts.chain(has_result.then_some(takes + 1)) {
            uses += 1;
            let names = &NAMES[..count];
            let body: Vec<String> = names.iter().map(|n| format!("box {n}")).collect();
            let line = format!(
                "let u{uses} (n: int) = match n with {pattern} {} -> [{}] | _ -> []",
                names.join(" "),
                body.join("; ")
            );
            for (at, name) in names.iter().enumerate() {
                for (place, before) in [("pattern", " "), ("body", "box ")] {
                    let start = line.find(" with ").expect("a match");
                    let at_name = match place {
                        "pattern" => {
                            start
                                + line[start..]
                                    .find(&format!("{before}{name} "))
                                    .expect("a name")
                                + 1
                        }
                        _ => line.find(&format!("box {name}")).expect("a use") + 4,
                    };
                    let from = u32::try_from(file.text.len() + at_name).expect("a small file");
                    sites.push(Site {
                        file: 0,
                        range: TextRange::new(from.into(), (from + 1).into()),
                        label: format!("{pattern} with {count}, {name} in the {place}"),
                    });
                    places.push(((written..takes).contains(&at), at + 1 == count));
                }
            }
            file.line(&line);
        }
    }
    // `ProvidedTypes.fs`, which type providers are written with, has this.
    file.line("let pipe = <@@ (|>) @@>");
    let real = "let real (e: Expr) = match e with SpecificCall pipe (None, _, [ operand; _ ]) -> Some operand | _ -> None";
    sites.push(file.site_in_next(real, "pipe", "SpecificCall".into()));
    places.push((true, false));
    file.line(real);

    let files = [("Uses.fs", file.text)];
    let env = library();
    let grade = |tag, env| {
        let refs = [ensure_library_pattern_parameters_built()];
        grade_project_with_refs(tag, &files, &sites, &[], env, &refs)
    };
    let graded = grade("library_pattern_parameters", &env);
    let before = grade(
        "library_pattern_parameters_written",
        &env.clone().ignoring_unwritten_parameters(),
    );
    assert!(
        graded.completeness_failures.is_empty(),
        "{:?}",
        graded.completeness_failures
    );
    let mut taken_away = 0;
    for ((g, before), (may_be, is_last)) in graded.sites.iter().zip(&before.sites).zip(places) {
        assert!(
            g.errors.is_empty(),
            "F# rejects {}: {:?}",
            g.label,
            g.errors
        );
        if may_be {
            assert_eq!(g.ours, OurVerdict::Declined, "{}", g.label);
            // Only the last argument has an answer by the definition alone, and a
            // wrong one. The others can't be a result whatever the pattern is
            // (#2172).
            assert_eq!(is_wrong(before), is_last, "{}: {:?}", g.label, before.ours);
            taken_away += usize::from(is_last);
        } else {
            let (FcsVerdict::Resolved(file, range) | FcsVerdict::FreshBinder(file, range)) = g.fcs
            else {
                panic!("{}: {:?}", g.label, g.fcs)
            };
            assert_eq!(g.ours, OurVerdict::Committed(file, range), "{}", g.label);
            assert_eq!(g.ours, before.ours, "{}", g.label);
        }
    }
    assert_eq!(taken_away, 6);
}

/// What an argument of a pattern can be. Each has names of values, cases or both
/// that the files before it declare.
const ARGUMENTS: [&str; 26] = [
    "a",
    "(a)",
    "b",
    "_",
    "1",
    "None",
    "Case",
    "(Some a)",
    "(Case a)",
    "(Hidden a)",
    "(Old.Hidden a)",
    "Old.Plain",
    "(Shape.Round a)",
    "(Missing a)",
    "(a, b)",
    "(a: int)",
    "(a as b)",
    "(a | a)",
    "(a :: b)",
    "[ a; b ]",
    "{ contents = a }",
    "<@ a @>",
    "(W0T1 a b)",
    "(W1T2 a b r)",
    "(Even a)",
    "(:? string as a)",
];

/// Where a pattern `@` can be, with a use of each name in it. `$` is a number of
/// its own.
const PLACES: [&str; 11] = [
    "    let u$ n = match n with @ -> (a, b, r, r + 1) | _ -> (a, b, 0, 0)",
    "    let u$ n = match n with @ when a = r -> a.Length | r -> r",
    "    let u$ n = match n with (r, 0) | (@, r) -> (a, r) | _ -> (a, 0)",
    "    let u$ n = match n with (@, 0) | (r, a) -> (a, r)",
    "    let u$ n = match n with (@) as b -> (a, b, r)",
    "    let u$ (@) = a.Length + r",
    "    let u$ = fun (@) r -> [ a; r ]",
    "    let u$ n =\n        let (@) = n\n        a + r",
    "    let u$ n = [ for (@) in n do yield (a, r) ]",
    "    let u$ n =\n        async {\n            let! (@) = n\n            return (a, r)\n        }",
    "    let (@) = 5\n    let s$ = a.ToString() + string r",
];

/// The files: what the patterns name, the patterns, and a file that reads what
/// each one exports.
fn programs() -> Vec<(String, String)> {
    let old = "\
module Old
type Shape = Round of int | Flat
type Cases = Case of int | Hidden of int | Plain
let Hidden (n: int) = n
let a = \"old\"
let b = [ 1 ]
let r = 1.0
";
    let mut files = vec![("Old.fs".to_string(), old.to_string())];
    let mut patterns: Vec<&str> = PATTERNS.iter().map(|p| p.0).collect();
    patterns.extend(OTHERS);
    let mut all = 0;
    for (f, pattern) in patterns.into_iter().enumerate() {
        let mut text = format!("module Uses{f}\nopen Old\nopen Pats.Patterns\n");
        let mut reader = format!("module Reads{f}\n");
        // Every argument in every place among up to four, where the others are
        // names, and each of those in every surrounding, in turn.
        for count in 1..=4 {
            for at in 0..count {
                for argument in ARGUMENTS {
                    let arguments: Vec<&str> = (0..count)
                        .map(|i| match i {
                            _ if i == at => argument,
                            _ if i + 1 == count => "r",
                            _ => ["b", "a", "b"][i],
                        })
                        .collect();
                    let pattern = format!("{pattern} {}", arguments.join(" "));
                    for turn in 0..2 {
                        let place = PLACES[(all + turn * 5) % PLACES.len()];
                        let written = place.replace('@', &pattern);
                        text.push_str(&format!("module M{all}x{turn} =\n"));
                        text.push_str(&written.replace('$', &all.to_string()));
                        text.push('\n');
                        if place.starts_with("    let (@)") {
                            reader.push_str(&format!(
                                "let v{all}x{turn} = (Uses{f}.M{all}x{turn}.a, Uses{f}.M{all}x{turn}.r)\n"
                            ));
                        }
                    }
                    all += 1;
                }
            }
        }
        files.push((format!("Uses{f}.fs"), text));
        files.push((format!("Reads{f}.fs"), reader));
    }
    files
}

/// A place in a file, and which kind of answer is there.
type Answer = (usize, u32, u32, &'static str);

/// Every answer about `files`: what each name is, each type, each member, and
/// where each new name is.
fn answers(files: &[(String, String)], env: &AssemblyEnv) -> BTreeMap<Answer, String> {
    let parsed: Vec<(SourceFile, SyntaxRecovery)> = files
        .iter()
        .map(|(name, source)| {
            let p = parse(source);
            assert!(p.errors.is_empty(), "{name}: {:?}", p.errors);
            let recovery = SyntaxRecovery::of(&p);
            let file = ImplFile::cast(p.root).expect("an implementation file");
            (SourceFile::Impl(file), recovery)
        })
        .collect();
    let sources: Vec<SourceFile> = parsed.iter().map(|(file, _)| file.clone()).collect();
    let paths: Vec<PathBuf> = files.iter().map(|(name, _)| name.into()).collect();
    let project: Vec<ProjectFile> = parsed
        .into_iter()
        .zip(qualified_names(&sources, &paths))
        .map(|((file, recovery), name)| ProjectFile::new(file, name, recovery))
        .collect();
    let resolved = resolve_project_files(&project, env);
    let inferred = infer_project(&project, &resolved, env);

    let mut out = BTreeMap::new();
    for f in 0..files.len() {
        let mut add = |range: TextRange, kind, answer: String| {
            let at = (f, range.start().into(), range.end().into(), kind);
            assert_eq!(out.insert(at, answer), None, "{at:?}");
        };
        let file = resolved.file(f);
        for (range, resolution) in file.resolutions() {
            if let Some(answer) = target(&resolved, f, *resolution) {
                add(*range, "name", answer);
            }
        }
        for def in file.defs() {
            // Two can be at one place: a case of an active pattern, say.
            let at = (f, def.range.start().into(), def.range.end().into(), "new");
            out.insert(at, String::new());
        }
        let mut add = |range: TextRange, kind, answer: String| {
            let at = (f, range.start().into(), range.end().into(), kind);
            assert_eq!(out.insert(at, answer), None, "{at:?}");
        };
        let file = inferred.file(f).expect("an inferred file");
        for (range, ty) in file.types() {
            add(*range, "type", ty.render(env));
        }
        for (range, member) in file.member_resolutions() {
            add(*range, "member", format!("{member:?}"));
        }
        for (def, ty) in file.def_types() {
            add(
                resolved.file(f).def(*def).range,
                "type of a new name",
                ty.render(env),
            );
        }
    }
    out
}

/// What `resolution` goes to, in words that two readings of a project share.
fn target(project: &ResolvedProject, file: usize, resolution: Resolution) -> Option<String> {
    Some(match resolution {
        Resolution::Deferred(_) | Resolution::Unresolved => return None,
        Resolution::Local(_) => {
            let def = project
                .file(file)
                .resolved_def(resolution)
                .expect("a local");
            format!("{file} {:?}", def.range)
        }
        Resolution::Item(_) | Resolution::EarlierFileType { .. } => {
            let (file, def) = project.item_def(resolution).expect("an item");
            format!("{file} {:?}", def.range)
        }
        other => format!("{other:?}"),
    })
}

#[test]
fn a_count_only_takes_answers_away() {
    let files = programs();
    let env = library();
    let before = answers(&files, &env.clone().ignoring_unwritten_parameters());
    let after = answers(&files, &env);
    let wrong: Vec<String> = after
        .iter()
        .filter(|(at, answer)| before.get(at) != Some(answer))
        .map(|(at, answer)| {
            let source = &files[at.0].1;
            let start = source[..at.1 as usize].rfind("module ").unwrap_or(0);
            let end = source[at.2 as usize..]
                .find("module ")
                .map_or(source.len(), |e| at.2 as usize + e);
            format!(
                "{at:?}: {answer}, before {:?}\n{}",
                before.get(at),
                &source[start..end]
            )
        })
        .collect();
    let taken_away = before.len() - after.len();
    eprintln!("{} answers, {taken_away} taken away", before.len());
    let some: Vec<&str> = wrong.iter().take(10).map(String::as_str).collect();
    assert!(
        wrong.is_empty(),
        "{} new answers:\n{}",
        wrong.len(),
        some.join("\n")
    );
    assert!(taken_away > 1000, "{taken_away}");
}
