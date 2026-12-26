//! What inference publishes of a type variable the function declares, once
//! something would have fixed it, against FCS.
//!
//! The body of `let f<'r> (r: 'r) = …` may not fix `'r`: FCS reports what would,
//! where it stands, and leaves the variable as it was. So
//! `(if b then r else "s")` does not make `r` a `string`, and a later `r.Length`
//! finds nothing. A variable the function only mentions (`let f (r: 'r) = …`) is
//! fixed, with a warning.
//!
//! The grid is every head in [`HEADS`] × what would fix a variable or merge two in
//! [`FIXES`] × a use after it in [`USES`]. Every type, binder, member and receiver
//! published must be FCS's ([`answers`]). In a function that declares its
//! variables, a use of what does not rest on them must still be published, and in
//! one that mentions them so must what a fix makes known.

use borzoi_oracle_harness::par_map::par_map;

use crate::common::infer_answers::{Kind, answers};

const HEADER: &str = "module Declared\n\
                      let mono (c: bool) = 1\n\
                      let both (x: 'a) (y: 'a) = x\n\
                      let first (x: 'a, y: 'b) = x\n\
                      let pair (x: 'a) (y: 'b) = (x, y)\n";

/// A function's head after its name, and whether it declares its variables.
const HEADS: [(&str, bool); 2] = [
    (
        "<'r, 's> (r: 'r) (k: 's) (g: 'r -> int) (h: 's -> 'r) (l: 'r * int) (b: bool)",
        true,
    ),
    (
        " (r: 'r) (k: 's) (g: 'r -> int) (h: 's -> 'r) (l: 'r * int) (b: bool)",
        false,
    ),
];

/// What a line of [`FIXES`] makes `r`, where nothing declares its variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Makes {
    /// Nothing, or one variable with `k`.
    Nothing,
    /// A `string`, by a relation inference takes.
    String,
    /// Another type, which has no `Length`.
    Other,
}

/// What would fix `'r`, or merge it with `'s`.
const FIXES: [(&str, Makes); 22] = [
    ("()", Makes::Nothing),
    ("ignore (if b then r else \"s\")", Makes::String),
    ("ignore (if b then \"s\" else r)", Makes::String),
    ("ignore (both r \"s\")", Makes::String),
    ("ignore (both \"s\" r)", Makes::String),
    ("ignore (g \"s\")", Makes::String),
    ("ignore (both l (\"s\", 1))", Makes::String),
    ("ignore (if b then (r, 1) else (\"s\", 1))", Makes::String),
    ("ignore (both g (fun (z: string) -> 1))", Makes::String),
    (
        "ignore (match b with true -> r | false -> \"s\")",
        Makes::String,
    ),
    ("ignore (if b then r else k)", Makes::Nothing),
    ("ignore (both l (k, 1))", Makes::Nothing),
    ("ignore (h \"s\")", Makes::Nothing),
    ("ignore (r 1)", Makes::Other),
    // Applied, so that it is a function of known types.
    ("ignore (mono (r 1))", Makes::Other),
    ("ignore (both 1 (r \"s\"))", Makes::Other),
    ("ignore (if r then 1 else 2)", Makes::Other),
    ("ignore (let ((), n) = (r, 1) in n)", Makes::Other),
    ("ignore (match r with () -> 1)", Makes::Other),
    ("ignore (mono r)", Makes::Other),
    ("ignore (both r 1)", Makes::Other),
    ("ignore (both r [ 1 ])", Makes::Other),
];

/// What follows. The first rests on neither variable; the next few read a
/// member off `r` or what holds its type.
const USES: [&str; 14] = [
    "\"t\".Length",
    "r.Length",
    "(let w = r in w.Length)",
    "(first (r, 1)).Length",
    "(first l).Length",
    "(h k).Length",
    "k.Length",
    "(both r \"t\").Length",
    "(if b then r else \"t\").Length",
    "mono r",
    "(let w = pair r k in 1)",
    "(let w = both r r in 1)",
    "g r",
    "(match l with (w, _) -> w.Length)",
];

struct Program {
    text: String,
    /// Whether a member after the fix must be published.
    member: bool,
}

fn grid() -> Vec<Program> {
    let mut programs = Vec::new();
    for (head, declared) in HEADS {
        for (fix, makes) in FIXES {
            for (i, last) in USES.into_iter().enumerate() {
                // FCS records no use of a member that is not there to hold the
                // receiver to.
                if !declared && makes == Makes::Other && i > 0 && last.contains(".Length") {
                    continue;
                }
                programs.push(Program {
                    text: format!("{head} =\n    {fix}\n    {last}\n"),
                    member: i == 0 || i == 1 && makes == Makes::String && !declared,
                });
            }
        }
    }
    programs
}

/// How many functions a file holds.
const PER_FILE: usize = 28;

/// Grade one file of `programs`: what is wrong, and how many answers are right.
fn grade(programs: &[Program]) -> (Vec<String>, usize) {
    let mut source = HEADER.to_owned();
    let mut starts = Vec::with_capacity(programs.len());
    for (i, program) in programs.iter().enumerate() {
        starts.push(source.len());
        source.push_str(&format!("let f{i}{}", program.text));
    }
    let mut failures = Vec::new();
    let mut members = vec![false; programs.len()];
    let mut right = 0;
    for answer in answers(&source).0 {
        let i = starts.partition_point(|&s| s <= answer.at.0).checked_sub(1);
        match &answer.wrong {
            None => right += 1,
            Some(theirs) => failures.push(format!(
                "{:?} `{}`, where FCS has {theirs}, in\n{}",
                answer.kind,
                answer.says,
                i.map_or("the header", |i| &programs[i].text)
            )),
        }
        if let Some(i) = i {
            members[i] |= answer.kind == Kind::Member;
        }
    }
    for (program, member) in programs.iter().zip(members) {
        if program.member && !member {
            failures.push(format!("no member published in\n{}", program.text));
        }
    }
    (failures, right)
}

#[test]
fn nothing_fixes_a_declared_type_variable() {
    let programs = grid();
    let files: Vec<&[Program]> = programs.chunks(PER_FILE).collect();
    let mut failures = Vec::new();
    let mut right = 0;
    for (failed, found) in par_map(files.len(), |i| grade(files[i])) {
        failures.extend(failed);
        right += found;
    }
    println!("{} programs; {right} right answers", programs.len());
    assert!(
        failures.is_empty(),
        "{} failures, the first of them:\n{}",
        failures.len(),
        failures[..failures.len().min(12)].join("\n")
    );
}
