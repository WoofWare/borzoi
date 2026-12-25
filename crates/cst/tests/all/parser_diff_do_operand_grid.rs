//! Differential test (`parser::parse` vs FCS): `do e` and `do! e` as an
//! operand, generated as a grid of what comes before the keyword × the keyword
//! × what follows its body × the line and indentation that follows on × the
//! file around the expression.
//!
//! FCS has `ODO typedSequentialExprBlock` and `ODO_BANG
//! typedSequentialExprBlock ODECLEND` (`pars.fsy`) only at `declExpr` level, so
//! they are an infix operator's right operand and a parenthesised expression,
//! but neither a prefix operator's operand, an application's argument nor an
//! assignment's target. The lex-filter closes the body's block where the
//! offside rule says, and that need not be where the `do`'s own context ends,
//! so what follows the body and on which column it sits decide where FCS's
//! `ODECLEND` falls.
//!
//! # What is held
//!
//! * **Nothing is accepted that FCS rejects**, but for a keyword directly
//!   after a prefix operator (`- do x`), which FCS rejects and we accept
//!   (#1372). Those cells are pinned.
//! * **Our parser against FCS, cell by cell.** The manifest lists every cell
//!   the two do not agree on, with its verdict: where one accepts and the
//!   other rejects, where both accept and the trees differ, and where both
//!   reject and the recovered trees are not equal (the recovery relation's
//!   token, `common::recovery`). It counts the grid's cells (`(grid)`), so
//!   the cells the two agree on are the rest.
//! * **The grid both accepts and rejects.**
//!
//! # Recovery
//!
//! [`diff_do_operand_recovery`] holds what survives around a broken operand:
//! each cell's expression, whole and cut after each of its tokens, with and
//! without the closers it lost (the bracket the keyword sat in, and a `do`'s
//! `done`), in each of [`RECOVERY_HEADS`] and before each of
//! [`RECOVERY_TAILS`]. Where FCS accepts the source we must accept it with
//! FCS's tree: clean input is held exactly, by assertion. Each graded
//! declaration FCS keeps (the first, and the tail's) must be ours too, of the
//! same kind at the same depth; one we lose or keep as another kind is pinned
//! in `tests/manifests/do_operand_recovery.txt`, and may be lost only where
//! `main`'s parser loses it too (`do_operand_recovery.base.txt`, from
//! `tools/cst-grid-base.sh`); where FCS accepts the source, any difference
//! counts (`docs/parser-recovery-oracle.md`, "What recovery must match").

use std::collections::BTreeSet;
use std::io::Write as _;

use borzoi_cst::lexer::{Token, lex};
use borzoi_cst::parser::parse;
use borzoi_oracle_harness::manifest::Manifest;
use tempfile::NamedTempFile;

use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::recovery::{Relation, Unit, fcs_units, grade, our_units};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, par_map};

/// The hole a template's part fills.
const HOLE: &str = "@";

/// The keywords, each with the body it takes.
const KEYWORDS: &[&str] = &["do f", "do! f"];

/// What surrounds the keyword: nothing, each kind of infix operator (an
/// arithmetic one, the pipes, a logical one, `::`, `=`, `:=`, `<-` and the
/// tuple's comma), an application, the prefix operators FCS's `minusExpr`
/// takes (#1372), and each bracket the keyword can be the whole of (a
/// parenthesis alone, as an argument and as an infix operand, `begin`/`end`,
/// a list, an array and an anonymous record's field), and a computation
/// expression's braces, alone and after a statement.
const BEFORES: &[&str] = &[
    "@",
    "a + @",
    "a |> @",
    "a <| @",
    "a && @",
    "a :: @",
    "a = @",
    "a := @",
    "a <- @",
    "a, @",
    "g @",
    "-@",
    "- @",
    "& @",
    "upcast @",
    "(@)",
    "g (@)",
    "g x (@)",
    "a + (@)",
    "begin @ end",
    "[@]",
    "[|@|]",
    "{| A = @ |}",
    "b { @ }",
    "b { a; @ }",
];

/// The prefix operators of [`BEFORES`], after which we accept a keyword FCS
/// rejects (#1372).
const PREFIXED: &[&str] = &["-@", "- @", "& @", "upcast @"];

/// What follows the body: nothing, each kind of infix operator, `<-` (an
/// assignment in the body, or after its `done` one to the `do` itself), `:=`,
/// a type annotation and a cast, `,`, `;`, a further argument, an index, and
/// `done`.
const AFTERS: &[&str] = &[
    "",
    "+ 1",
    "|> h",
    "&& b",
    ":: l",
    "= 1",
    "<- 1",
    ":= 1",
    ": int",
    ":> obj",
    ", 1",
    "; 1",
    "y",
    ".[0]",
    "done",
    "done <- g",
    "done + 1",
];

/// How the follower is set after the body: on its line, and on the next line
/// at each column from the file's left edge past the keyword.
const BREAKS: &[&str] = &[
    " ",
    "\n",
    "\n ",
    "\n  ",
    "\n    ",
    "\n      ",
    "\n        ",
    "\n            ",
    "\n                ",
];

/// The file around the expression: a `let`'s body on its line and on the
/// next, each with a declaration after it.
const FRAMES: &[&str] = &[
    "let v = @\nlet after = 2\n",
    "let v =\n    @\nlet after = 2\n",
];

/// One cell of the grid, as indices into the tables.
#[derive(Clone, Copy)]
struct Cell {
    frame: usize,
    before: usize,
    keyword: usize,
    after: usize,
    brk: usize,
}

impl Cell {
    fn source(&self) -> String {
        let after = AFTERS[self.after];
        let tail = if after.is_empty() {
            String::new()
        } else {
            format!("{}{after}", BREAKS[self.brk])
        };
        let expr = BEFORES[self.before].replace(HOLE, &format!("{}{tail}", KEYWORDS[self.keyword]));
        FRAMES[self.frame].replace(HOLE, &expr)
    }

    fn prefixed(&self) -> bool {
        PREFIXED.contains(&BEFORES[self.before])
    }
}

/// Every cell. An empty follower is set one way only.
fn cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for frame in 0..FRAMES.len() {
        for before in 0..BEFORES.len() {
            for keyword in 0..KEYWORDS.len() {
                for (after, follower) in AFTERS.iter().enumerate() {
                    let breaks = if follower.is_empty() { 1 } else { BREAKS.len() };
                    for brk in 0..breaks {
                        out.push(Cell {
                            frame,
                            before,
                            keyword,
                            after,
                            brk,
                        });
                    }
                }
            }
        }
    }
    out
}

/// How a cell's two parses compare.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Verdict {
    /// Both accept with one tree, or both reject with one recovered tree.
    Agree,
    FcsAcceptsWeReject,
    FcsRejectsWeAccept,
    /// Both accept, with different trees.
    BothAcceptAnotherTree,
    /// Both reject, and the recovered trees differ: the relation's token.
    BothReject(String),
}

impl Verdict {
    fn pin(&self) -> String {
        match self {
            Verdict::Agree => "agree".to_string(),
            Verdict::FcsAcceptsWeReject => "fcs-accepts-we-reject".to_string(),
            Verdict::FcsRejectsWeAccept => "fcs-rejects-we-accept".to_string(),
            Verdict::BothAcceptAnotherTree => "both-accept-another-tree".to_string(),
            Verdict::BothReject(token) => format!("both-reject {token}"),
        }
    }
}

/// `source` through FCS and our parser, and whether FCS accepts it.
fn grade_cell(source: &str) -> (Verdict, bool) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let ours = parse(source);
    let fcs_rejects = fcs_parse_had_errors(&json);
    let verdict = match (fcs_rejects, !ours.errors.is_empty()) {
        (false, false) => {
            if normalise_parse(&ours) == normalise_fcs_dump(&json) {
                Verdict::Agree
            } else {
                Verdict::BothAcceptAnotherTree
            }
        }
        (false, true) => Verdict::FcsAcceptsWeReject,
        (true, false) => Verdict::FcsRejectsWeAccept,
        (true, true) => {
            let graded = grade(&ours, &Default::default(), &json, source);
            if graded.relation == Relation::Exact {
                Verdict::Agree
            } else {
                Verdict::BothReject(graded.token())
            }
        }
    };
    (verdict, !fcs_rejects)
}

/// Every cell: nothing FCS rejects is accepted but after a prefix operator
/// (#1372), the grid both accepts and rejects, and each cell the two do not
/// agree on is pinned.
#[test]
fn diff_do_operand_grid() {
    let cells = cells();
    let graded = par_map(cells.len(), |i| grade_cell(&cells[i].source()));
    let fcs_accepted = graded.iter().filter(|(_, accepts)| *accepts).count();
    let verdicts: Vec<Verdict> = graded.into_iter().map(|(v, _)| v).collect();

    let accepted_wrongly: Vec<String> = cells
        .iter()
        .zip(&verdicts)
        .filter(|(cell, v)| **v == Verdict::FcsRejectsWeAccept && !cell.prefixed())
        .map(|(cell, _)| format!("{:?}", cell.source()))
        .collect();
    assert!(
        accepted_wrongly.is_empty(),
        "{} cells FCS rejects are accepted:\n{}",
        accepted_wrongly.len(),
        accepted_wrongly.join("\n"),
    );

    assert!(
        fcs_accepted > 0 && fcs_accepted < cells.len(),
        "the grid should both accept and reject, but FCS accepted {fcs_accepted} of {}",
        cells.len(),
    );

    let listed = cells
        .iter()
        .zip(&verdicts)
        .filter(|(_, v)| **v != Verdict::Agree)
        .map(|(cell, v)| (format!("{:?}", cell.source()), v.pin()));
    let grid = ("(grid)".to_string(), format!("cells={}", cells.len()));
    let manifest = Manifest::from_keyed(std::iter::once(grid).chain(listed))
        .expect("one line for the grid and one per listed cell");
    check_manifest(
        "do_operand_grid",
        &manifest,
        &regenerate("parser_diff_do_operand_grid::"),
    );
}

/// What stands before a recovery source's expression: a `let`'s body on its
/// line and on the next, and nothing, the expression being a module-level
/// declaration of its own.
const RECOVERY_HEADS: &[&str] = &["let v = ", "let v =\n    ", ""];

/// What follows a recovery source's expression, one line each: two `let`s, a
/// stray `;` before them, and a `do` before one. The lines that start with
/// `let ` or `do ` are the declarations graded after the first.
const RECOVERY_TAILS: &[&[&str]] = &[
    &["let after = 2", "let last = 0"],
    &[";", "let after = 2", "let last = 0"],
    &["do ()", "let after = 2"],
];

/// Every cell's expression cut after each of its tokens, alone and with the
/// closers the cut left out: the rest of the bracket around the keyword, and
/// `done` after a `do` whose own `done` the cut lost. The whole expression is
/// the last cut.
fn recovery_expressions() -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for before in BEFORES {
        let (open, close) = before.split_once(HOLE).expect("a template has a hole");
        for keyword in KEYWORDS {
            for follower in AFTERS {
                let breaks = if follower.is_empty() { 1 } else { BREAKS.len() };
                for brk in BREAKS.iter().take(breaks) {
                    let tail = if follower.is_empty() {
                        String::new()
                    } else {
                        format!("{brk}{follower}")
                    };
                    let inner = format!("{open}{keyword}{tail}");
                    let expr = format!("{inner}{close}");
                    for (tok, span) in lex(&expr) {
                        if matches!(tok, Ok(Token::Whitespace | Token::Newline)) {
                            continue;
                        }
                        let cut = &expr[..span.end];
                        out.insert(cut.to_string());
                        if span.end > inner.len() {
                            continue;
                        }
                        let mut closers = String::new();
                        if span.end > open.len()
                            && keyword.starts_with("do ")
                            && !cut[open.len()..].contains("done")
                        {
                            closers.push_str(" done");
                        }
                        closers.push_str(close);
                        if !closers.is_empty() {
                            out.insert(format!("{cut}{closers}"));
                        }
                    }
                }
            }
        }
    }
    out
}

/// A recovery source, and the declarations it grades: the first, at the
/// start of the file, and each of the tail's, by its start and its text.
struct RecoverySource {
    text: String,
    graded: Vec<(usize, &'static str)>,
}

fn recovery_source(head: &str, expr: &str, tail: &[&'static str]) -> RecoverySource {
    let mut text = format!("{head}{expr}\n");
    let mut graded = vec![(0, "the first declaration")];
    for &line in tail {
        if line.starts_with("let ") || line.starts_with("do ") {
            graded.push((text.len(), line));
        }
        text.push_str(line);
        text.push('\n');
    }
    RecoverySource { text, graded }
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

/// One recovery source graded.
struct RecoveryGrade {
    /// For each declaration FCS keeps that we do not keep the same way: the
    /// key `main` is held to, if the loss is one it is held to, and the
    /// manifest's line.
    placements: Vec<(Option<String>, String)>,
    /// Where FCS accepts the source: how ours falls short of the same clean
    /// tree, if it does.
    unclean: Option<&'static str>,
}

fn grade_recovery(source: &RecoverySource) -> RecoveryGrade {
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
    RecoveryGrade {
        placements: out,
        unclean,
    }
}

/// Every cell's expression, whole and cut, in each head and before each
/// tail: where FCS accepts the source we accept it with FCS's tree, and each
/// declaration FCS keeps is ours too, of the same kind at the same depth, or
/// is pinned, and none is lost where `main`'s parser keeps it.
#[test]
fn diff_do_operand_recovery() {
    let expressions = recovery_expressions();
    // A cut that ends in `;` before the plain tail is the cut before it in
    // front of the stray-`;` tail: one source, graded once.
    let mut seen = BTreeSet::new();
    let mut sources = Vec::new();
    for head in RECOVERY_HEADS {
        for tail in RECOVERY_TAILS {
            for expr in &expressions {
                let source = recovery_source(head, expr, tail);
                if seen.insert(source.text.clone()) {
                    sources.push(source);
                }
            }
        }
    }
    assert!(
        sources.len() > 200_000,
        "the recovery product shrank to {} sources",
        sources.len()
    );
    let graded = par_map(sources.len(), |i| grade_recovery(&sources[i]));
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
        "do_operand_recovery",
        &manifest,
        &regenerate("parser_diff_do_operand_grid::diff_do_operand_recovery"),
    );
    check_no_worse_than_base("do_operand_recovery", &held, &[]);
    // Clean input is held exactly, whatever the manifests say
    // (`docs/parser-recovery-oracle.md`, "What recovery must match"). It is
    // checked last so that `tools/cst-grid-base.sh` still writes `main`'s
    // base.
    assert!(
        unclean.is_empty(),
        "{} sources FCS accepts are not ours with FCS's tree:\n{}",
        unclean.len(),
        unclean.join("\n")
    );
}
