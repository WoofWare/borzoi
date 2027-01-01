//! `fcs-dump`'s numbering of symbols (`SymbolNumbers`), which the whole-list
//! check groups records by, against the plainest reading of F#'s equality.
//!
//! The numbering compares a use only with the declarations that could be
//! meant by one of its names: its own, and the type its constructor belongs
//! to or its abbreviation names. `fcs-dump symbol-numbers-check` prints, for
//! every use of a project, those numbers beside the numbers a comparison of
//! every pair gives (`IsEffectivelySameAs` between the use and each numbered
//! declaration). They must agree on each project here, which hold
//! abbreviations (of abbreviations, of generic types, written with a path),
//! constructors (primary, explicit, of a struct, through an abbreviation),
//! generic types, union cases named like their type, and module values.

use std::path::PathBuf;
use std::time::Duration;

use borzoi_corpus_diff::fcs_dump_command;
use serde_json::Value;

/// How long a project check may take, even on a busy machine.
const TIMEOUT: Duration = Duration::from_secs(600);

/// Each project: a name, and its files (name, text) in Compile order.
const PROJECTS: &[(&str, &[(&str, &str)])] = &[
    (
        "abbreviations",
        &[
            (
                "Lib.fs",
                "module Lib\n\
                 type T(n: int) =\n    member _.N = n\n\
                 type A = T\n\
                 type B = A\n\
                 let a = A 1\n\
                 let b = B 2\n\
                 let c : A = T 3\n\
                 let d = new A(4)\n\
                 type G<'x>(x: 'x) =\n    member _.X = x\n\
                 type GI = G<int>\n\
                 let g = GI 5\n",
            ),
            (
                "Use.fs",
                "module Use\n\
                 type P = Lib.T\n\
                 let p = P 6\n\
                 let q : Lib.B = Lib.A 7\n",
            ),
        ],
    ),
    (
        "constructors",
        &[(
            "Lib.fs",
            "module Lib\n\
             type C(n: int) =\n    new () = C(0)\n    member _.N = n\n\
             [<Struct>]\n\
             type S =\n    val V : int\n    new (v) = { V = v }\n\
             type E =\n    val V : int\n    new (v) = { V = v }\n    new () = { V = 0 }\n\
             let c = C ()\n\
             let c2 = C 1\n\
             let s = S 2\n\
             let e = E ()\n\
             let e2 = new E(3)\n",
        )],
    ),
    (
        "generics, unions and modules",
        &[
            (
                "Lib.fs",
                "module Lib\n\
                 type G<'a>(x: 'a) =\n    member _.X = x\n\
                 type U =\n    | U of int\n    | V\n\
                 type R = { R : int }\n\
                 module M =\n    let f x = x + 1\n    let G = 3\n\
                 let g = G 1\n\
                 let h = G<string> \"s\"\n\
                 let u = U 2\n\
                 let v = match u with U n -> n | V -> 0\n\
                 let r = { R = M.f M.G }\n\
                 type System.Int32 with\n    member x.Twice = x * 2\n\
                 let t = (3).Twice\n",
            ),
            (
                "Use.fs",
                "module Use\n\
                 open Lib\n\
                 let w = G 4\n\
                 let x = M.f 5\n\
                 let y : U = V\n",
            ),
        ],
    ),
];

/// What checking projects found: the uses whose numbers disagree, and how
/// many uses had one number and how many several.
#[derive(Default)]
struct Found {
    wrong: Vec<String>,
    /// How many uses of a symbol that must have no number were seen.
    unnumbered: usize,
    numbered: usize,
    several: usize,
}

/// Check `project` (its files, name and text, in Compile order) with
/// `fcs-dump symbol-numbers-check` and add what it found to `found`. F#
/// must accept the project, in its files and outside them.
/// A use of a symbol named in `unnumbered` must have no number.
fn check(project: &str, files: &[(String, String)], unnumbered: &[&str], found: &mut Found) {
    let dir = tempfile::tempdir().expect("tempdir");
    let paths: Vec<PathBuf> = files
        .iter()
        .map(|(name, text)| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).expect("write a source");
            path
        })
        .collect();
    let output = borzoi_spawn::BoundedCommand::new(
        fcs_dump_command("symbol-numbers-check").unwrap_or_else(|e| panic!("locate fcs-dump: {e}")),
    )
    .stdin_lines(paths.iter().map(|p| p.display().to_string()))
    .timeout(TIMEOUT)
    .run()
    .unwrap_or_else(|e| panic!("{project}: run fcs-dump: {e}"));
    assert!(
        output.status.success(),
        "{project}: fcs-dump failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let answer: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{project}: the answer is JSON: {e}"));
    let errors = |diagnostics: &Value| -> Vec<Value> {
        diagnostics
            .as_array()
            .expect("diagnostics")
            .iter()
            .filter(|d| d["Severity"] == "Error")
            .cloned()
            .collect()
    };
    let outside = errors(&answer["Diagnostics"]);
    assert!(outside.is_empty(), "{project}: F# rejects it: {outside:?}");
    for file in answer["Files"].as_array().expect("files") {
        let inside = errors(&file["Diagnostics"]);
        assert!(
            inside.is_empty(),
            "{project}: F# rejects it: {inside:?}\n{files:?}"
        );
        for u in file["Uses"].as_array().expect("uses") {
            let numbers = &u["Numbers"];
            if unnumbered.iter().any(|name| u["SymbolName"] == *name) {
                found.unnumbered += 1;
                if numbers.as_array().is_none_or(|n| !n.is_empty()) {
                    found.wrong.push(format!(
                        "{project}: {} at {} must have no number, not {numbers}",
                        u["SymbolName"], u["Range"]
                    ));
                }
            }
            match numbers.as_array().map(Vec::len) {
                Some(1) => found.numbered += 1,
                Some(n) if n > 1 => found.several += 1,
                _ => {}
            }
            if *numbers != u["Pairwise"] {
                found.wrong.push(format!(
                    "{project}: {} at {}: numbered {numbers}, every pair gives {}\n{files:?}",
                    u["SymbolName"], u["Range"], u["Pairwise"]
                ));
            }
        }
    }
}

/// Every use's numbers agree with a comparison of every pair, the projects
/// reach a use with one number and one with two, and a module's extension
/// member, which the check doesn't compare, has no number.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn symbol_numbers_agree_with_a_comparison_of_every_pair() {
    let mut found = Found::default();
    for (project, files) in PROJECTS {
        let files: Vec<(String, String)> = files
            .iter()
            .map(|(name, text)| ((*name).to_string(), (*text).to_string()))
            .collect();
        check(project, &files, &["Twice"], &mut found);
    }
    assert!(found.wrong.is_empty(), "{}", found.wrong.join("\n"));
    assert!(
        found.numbered > 0 && found.several > 0 && found.unnumbered > 0,
        "{} numbered, {} with several, {} that must have none",
        found.numbered,
        found.several,
        found.unnumbered
    );
}

/// A seeded source of choices for [`scenario`].
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// What a generated type is, for writing a use of it.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// Constructed with one `int` (`C 1`), named without type arguments.
    Constructible,
    /// Generic in one argument, constructed with one value of it (`G 1`),
    /// named with one type argument.
    Generic,
    /// Only named (an abbreviation through `Id<_>`), never constructed.
    Named,
}

/// One namespace of [`the_numbering_agrees_on_generated_projects`]: three
/// modules, each declaring up to four types (classes, generic classes,
/// abbreviations of types of its own or of an earlier module, of a generic
/// type's instance, generically, and through `type Id<'a> = 'a`), names
/// drawn from a few so that they repeat across modules, then uses of them:
/// constructor calls and annotations.
fn scenario(rng: &mut SplitMix64, namespace: &str) -> String {
    let mut out = format!("namespace {namespace}\n");
    // Every type declared so far: its module, its name and its shape.
    let mut declared: Vec<(usize, String, Shape)> = Vec::new();
    for m in 0..3 {
        out.push_str(&format!("module M{m} =\n    type Id<'a> = 'a\n"));
        let mut names: Vec<&str> = vec!["A", "B", "C", "G"];
        let path = |(module, name): (usize, &str)| {
            if module == m {
                name.to_string()
            } else {
                format!("M{module}.{name}")
            }
        };
        for _ in 0..1 + rng.below(4) {
            if names.is_empty() {
                break;
            }
            let name = names.remove(rng.below(names.len()));
            let visible: Vec<(usize, String, Shape)> = declared.clone();
            let choice = if visible.is_empty() {
                rng.below(2)
            } else {
                rng.below(6)
            };
            let (decl, shape) = match choice {
                0 => (
                    format!("    type {name}(x: int) =\n        member _.X = x\n"),
                    Shape::Constructible,
                ),
                1 => (
                    format!("    type {name}<'a>(x: 'a) =\n        member _.X = x\n"),
                    Shape::Generic,
                ),
                _ => {
                    let (module, target, shape) = &visible[rng.below(visible.len())];
                    let target = path((*module, target));
                    match (shape, choice) {
                        (Shape::Generic, 2) => (
                            format!("    type {name}<'a> = {target}<'a>\n"),
                            Shape::Generic,
                        ),
                        (Shape::Generic, _) => (
                            format!("    type {name} = {target}<int>\n"),
                            Shape::Constructible,
                        ),
                        (Shape::Constructible, 5) => {
                            (format!("    type {name} = Id<{target}>\n"), Shape::Named)
                        }
                        (shape, _) => (format!("    type {name} = {target}\n"), *shape),
                    }
                }
            };
            out.push_str(&decl);
            declared.retain(|(module, n, _)| !(*module == m && n == name));
            declared.push((m, name.to_string(), shape));
        }
        for (n, (module, name, shape)) in declared.clone().iter().enumerate() {
            let target = path((*module, name));
            match shape {
                Shape::Constructible => {
                    out.push_str(&format!("    let v{n} : {target} = {target} 1\n"))
                }
                Shape::Generic => {
                    out.push_str(&format!("    let v{n} : {target}<int> = {target} 1\n"))
                }
                Shape::Named => out.push_str(&format!(
                    "    let v{n} : {target} = Unchecked.defaultof<_>\n"
                )),
            }
        }
    }
    out
}

/// [`scenario`]'s projects: every use's numbers agree with a comparison of
/// every pair, over 300 namespaces in 30 projects of one file.
#[test]
#[ignore = "builds/runs FCS; use --ignored for oracle smoke"]
fn the_numbering_agrees_on_generated_projects() {
    let mut rng = SplitMix64(0x2208);
    let mut found = Found::default();
    for project in 0..30 {
        let text: String = (0..10)
            .map(|k| scenario(&mut rng, &format!("N{k}")))
            .collect();
        check(
            &format!("generated {project}"),
            &[("Lib.fs".to_string(), text)],
            &[],
            &mut found,
        );
    }
    assert!(found.wrong.is_empty(), "{}", found.wrong.join("\n"));
    assert!(
        found.numbered > 0 && found.several > 0,
        "{} numbered, {} with several",
        found.numbered,
        found.several
    );
}
