//! Differential test (`parser::parse` vs FCS): which declarations survive a
//! bracket left open, generated as a grid of the declaration the bracket is in
//! × the bracket × what it holds × the declaration that follows it × what
//! follows that.
//!
//! While a bracket is open the lex filter keeps every later line in its
//! context, so what follows it reaches the parser as tokens of the bracket's
//! expression, not as declarations; a `do` line still gets its own `ODO …
//! ODECLEND`, and a `let` after that arrives as a raw `LET`. FCS recovers the
//! bracket (`LPAREN typedSequentialExpr recover` and its kin in `pars.fsy`,
//! `FromParseError`), and its LR parser then decides at each `ODECLEND`
//! whether the declaration ends there or the next token is its body.
//!
//! # What is held
//!
//! * **Clean input is exact.** Where FCS accepts a source (a closed or empty
//!   bracket can be valid), ours is the same clean tree, by assertion.
//! * **Each graded declaration FCS keeps is ours too**, of the same kind at
//!   the same depth: the first declaration of the file, and each following
//!   one, at the start of its line. The file's module header is never a
//!   declaration. One we lose or keep as another kind is pinned in
//!   `tests/manifests/open_bracket_recovery.txt`, and may be lost only where
//!   `main`'s parser loses it too (`open_bracket_recovery.base.txt`, from
//!   `tools/cst-grid-base.sh`); where FCS accepts the source, any difference
//!   counts (`docs/parser-recovery-oracle.md`, "What recovery must match").
//! * **The grid both accepts and rejects.**
//!
//! The whole product runs in well under a minute, so it is one ordinary test.

use std::collections::BTreeSet;
use std::io::Write as _;

use borzoi_cst::parser::parse;
use borzoi_oracle_harness::manifest::Manifest;
use tempfile::NamedTempFile;

use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::recovery::{Unit, fcs_units, our_units};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};

/// The declaration the bracket is in: a value's body on its line and on the
/// next, a function's body, a module-level `do`, and an expression standing as
/// a declaration of its own.
const HEADS: &[&str] = &["let v = ", "let v =\n    ", "let f x = ", "do ", ""];

/// What is left open: each kind of bracket, a bracket as an argument and as
/// an infix operand, and an unfinished `if`.
const OPENERS: &[&str] = &[
    "(",
    "[",
    "[|",
    "{| A = ",
    "begin ",
    "g (",
    "a + (",
    "if a then (",
];

/// What the bracket holds: nothing, a name, an infix expression, keyword
/// expressions (`lazy`, `do`, `fun`, `if`), an application, an unfinished
/// tuple and infix operator, and the bracket closed.
const CONTENTS: &[&str] = &[
    "",
    "a",
    "a && b",
    "lazy f",
    "do f",
    "fun x -> x",
    "if a then b",
    "f x",
    "1,",
    "a +",
    "a)",
];

/// The declarations that can follow, one line each: a `let`, a `do`, a type,
/// a module abbreviation, an `open`, an exception, an attributed `let`, an
/// expression, and the end of the file.
const FOLLOWERS: &[&str] = &[
    "let after = 2",
    "do ()",
    "type T = int",
    "module M = List",
    "open System",
    "exception E",
    "[<A>] let z = 3",
    "printfn \"x\"",
    "",
];

/// What can follow the first follower: what FCS's parser decides on there,
/// a `let`, a `do`, an expression, and the end of the file.
const SECOND_FOLLOWERS: &[&str] = &["let after = 2", "do ()", "printfn \"x\"", ""];

/// A source and the declarations it grades: the first, at the start of the
/// file, and each follower, by its start and its text.
struct Source {
    text: String,
    graded: Vec<(usize, &'static str)>,
}

fn source(head: &str, opener: &str, contents: &str, followers: [&'static str; 2]) -> Source {
    let mut text = format!("{head}{opener}{contents}\n");
    let mut graded = vec![(0, "the first declaration")];
    for line in followers {
        if line.is_empty() {
            continue;
        }
        graded.push((text.len(), line));
        text.push_str(line);
        text.push('\n');
    }
    Source { text, graded }
}

/// Every source, each once: each follower, then each of
/// [`SECOND_FOLLOWERS`]. An empty first follower is the file's end, so nothing
/// follows it.
fn sources() -> Vec<Source> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for head in HEADS {
        for opener in OPENERS {
            for contents in CONTENTS {
                for first in FOLLOWERS {
                    for second in SECOND_FOLLOWERS {
                        if first.is_empty() && !second.is_empty() {
                            continue;
                        }
                        let s = source(head, opener, contents, [first, second]);
                        if seen.insert(s.text.clone()) {
                            out.push(s);
                        }
                    }
                }
            }
        }
    }
    out
}

/// The kind and depth of the declaration starting at each of `graded` in
/// `units`, or `nowhere`. The file's module header (a unit with no enclosing
/// scope, whose start is its ordinal) is never a declaration.
fn placements(graded: &[(usize, &str)], units: &[Unit]) -> Vec<String> {
    graded
        .iter()
        .map(|&(at, _)| {
            units
                .iter()
                .find(|u| !u.key.scope.is_empty() && u.key.start == at)
                .map_or("nowhere".to_string(), |u| {
                    format!("{} depth {}", u.key.kind, u.key.scope.len())
                })
        })
        .collect()
}

/// One source graded.
struct Grade {
    fcs_clean: bool,
    /// For each declaration FCS keeps that we do not keep the same way: the
    /// key `main` is held to, if the loss is one it is held to, and the
    /// manifest's line.
    placements: Vec<(Option<String>, String)>,
    /// Where FCS accepts the source: how ours falls short of the same clean
    /// tree, if it does.
    unclean: Option<&'static str>,
}

fn grade(source: &Source) -> Grade {
    let text = &source.text;
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(text.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let fcs_clean = !fcs_parse_had_errors(&json);
    let ours = parse(text);
    let unclean = if !fcs_clean {
        None
    } else if !ours.errors.is_empty() {
        Some("FCS accepts it and we reject it")
    } else if normalise_parse(&ours) != normalise_fcs_dump(&json) {
        Some("both accept it with different trees")
    } else {
        None
    };
    let want = placements(&source.graded, &fcs_units(&json, text));
    let got = placements(&source.graded, &our_units(&ours));
    let mut out = Vec::new();
    for ((&(_, name), want), got) in source.graded.iter().zip(&want).zip(&got) {
        if want == "nowhere" || got == want {
            continue;
        }
        let key = format!("{text:?} | `{name}`: FCS {want}");
        let lost = got.split(' ').next() != want.split(' ').next();
        let held = (fcs_clean || lost).then(|| key.clone());
        out.push((held, format!("{key}, ours {got}")));
    }
    Grade {
        fcs_clean,
        placements: out,
        unclean,
    }
}

/// Every source: clean input is exact, and each declaration FCS keeps is ours
/// too or pinned, and none is lost where `main`'s parser keeps it.
#[test]
fn open_bracket_keeps_declarations() {
    let sources = sources();
    assert!(
        sources.len() > 10_000,
        "the grid shrank to {} sources",
        sources.len()
    );
    let graded = par_map(sources.len(), |i| grade(&sources[i]));
    let fcs_accepted = graded.iter().filter(|g| g.fcs_clean).count();
    let mut held = Vec::new();
    let mut lines = vec![format!("(grid) sources={}", sources.len())];
    let mut unclean = Vec::new();
    for (source, grade) in sources.iter().zip(graded) {
        for (h, line) in grade.placements {
            held.extend(h);
            lines.push(line);
        }
        if let Some(why) = grade.unclean {
            unclean.push(format!("{:?}: {why}", source.text));
        }
    }
    let manifest = Manifest::from_entries(lines).expect("one line per source and declaration");
    check_manifest(
        "open_bracket_recovery",
        &manifest,
        &regenerate("parser_diff_open_bracket_recovery::"),
    );
    check_no_worse_than_base("open_bracket_recovery", &held, &[]);
    // Clean input is held exactly, whatever the manifests say. It is checked
    // after the base so that `tools/cst-grid-base.sh` still writes `main`'s.
    assert!(
        unclean.is_empty(),
        "{} sources FCS accepts are not ours with FCS's tree:\n{}",
        unclean.len(),
        unclean.join("\n")
    );
    assert!(
        fcs_accepted > 0 && fcs_accepted < sources.len(),
        "FCS accepted {fcs_accepted} of {} sources: the grid has degenerated",
        sources.len()
    );
}
