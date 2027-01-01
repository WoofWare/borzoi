//! A prefix operator with no operand, right before a `)` or `}`.
//!
//! The lex filter drops a `)` and a `}` from the tokens that it hands the parser
//! ("swallows" them), so the next token that the parser sees is the one after the
//! bracket. An operator that looks for its operand there takes what is outside the
//! bracket, or reports it: in `(1 = -)` and then `let after = 1`, the error stood at
//! the `let`.
//!
//! Each cell puts one of [`OPERATORS`] last in one of [`BRACKETS`], with one of
//! [`FOLLOWERS`] after the bracket. We must accept what F# accepts, with its tree, and
//! reject what it rejects. The bracket must not go on past its closer, and no error
//! after it may be about the operator. What F# keeps and we lose in a file that it
//! rejects, and an error of ours in the declaration after the broken one, are in the
//! manifest (`tests/manifests/operand_before_a_closer_grid.txt`), and none of them may
//! be new ([`check_no_worse_than_base`]), but for the ones that the test names.

use std::io::Write as _;

use borzoi_cst::syntax::SyntaxNode;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::{check_no_worse_than_base, manifest_path};
use crate::common::recovery::losses;
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, normalised_ast, par_map};

const GRID: &str = "operand_before_a_closer_grid";

/// What F#'s grammar takes before an operand.
const OPERATORS: &[&str] = &[
    "-", "+", "-.", "%", "%%", "&", "&&", "^", "!", "!!", "~~~", "~-", "upcast", "downcast",
    "lazy", "assert", "fixed",
];

/// Brackets whose closer the lex filter swallows, `@` standing for the operator.
const BRACKETS: &[&str] = &[
    "(1 = @)",
    "(f @)",
    "(1, @)",
    "(1..@)",
    "(- @)",
    "(& @)",
    "(lazy @)",
    "seq { 1 = @ }",
    "{ @ }",
    "{ A = @ }",
];

/// What comes after the bracket.
const FOLLOWERS: &[&str] = &[
    "",
    " + t",
    " - t",
    " -t",
    " = t",
    " :: t",
    " :> T",
    " |> f",
    " t",
    " (t)",
    ".A",
    ", t",
    " ..3",
    " lazy t",
    " if a then b else c",
    " fun x -> x",
    " let y = 1 in y",
    "\n  |> f",
    "\n  t",
];

/// The cells' sources, each with the bracket's range in it.
fn cells() -> Vec<(String, std::ops::Range<usize>)> {
    let mut cells = Vec::new();
    for operator in OPERATORS {
        for bracket in BRACKETS {
            for follower in FOLLOWERS {
                let bracket = bracket.replace('@', operator);
                let before = "let x = ";
                let open = before.len() + bracket.find(['(', '{']).expect("a bracket");
                let close = before.len() + bracket.len();
                cells.push((
                    format!("{before}{bracket}{follower}\nlet after = 1\n"),
                    open..close,
                ));
            }
        }
    }
    cells
}

/// Whether the node that the opener of `bracket` is in goes on past the closer.
fn goes_past_its_closer(root: &SyntaxNode, bracket: &std::ops::Range<usize>) -> bool {
    let opener = root
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .find(|token| {
            usize::from(token.text_range().start()) == bracket.start
                && !token.text_range().is_empty()
        })
        .expect("the tree has every byte of the source");
    let node = opener.parent().expect("a token is in a node");
    usize::from(node.text_range().end()) > bracket.end
}

#[test]
fn an_operator_before_a_closer_has_no_operand() {
    let cells = cells();
    let found = par_map(cells.len(), |i| {
        let (source, bracket) = &cells[i];
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let json = fcs_ast_batch(tmp.path());
        let parse = borzoi_cst::parser::parse(source);
        let valid = !fcs_parse_had_errors(&json);
        let mut wrong = None;
        if valid != parse.errors.is_empty() {
            wrong = Some(format!("F# accepts: {valid}, we: {}", !valid));
        } else if valid
            && normalised_ast::normalise_parse(&parse) != normalised_ast::normalise_fcs_dump(&json)
        {
            wrong = Some("the trees differ".to_string());
        } else if goes_past_its_closer(&parse.root, bracket) {
            wrong = Some("the bracket goes on past its closer".to_string());
        } else if parse
            .errors
            .iter()
            .any(|e| e.span.start >= bracket.end && e.message.contains("prefix operator"))
        {
            wrong = Some("an error after the bracket is about the operator".to_string());
        }
        let losses = if valid {
            Vec::new()
        } else {
            losses(&parse, &json, source, 0)
        };
        (wrong, losses)
    });
    let wrong: Vec<String> = cells
        .iter()
        .zip(&found)
        .filter_map(|((source, _), (wrong, _))| Some(format!("{source:?}: {}", wrong.as_ref()?)))
        .collect();
    let keys: Vec<String> = cells
        .iter()
        .zip(&found)
        .flat_map(|((source, _), (_, losses))| {
            losses
                .iter()
                .map(move |loss| format!("{source:?} | {loss}"))
        })
        .collect();
    let manifest = Manifest::from_entries(keys.iter().cloned()).expect("one line per loss");
    check(
        &manifest_path(GRID),
        &manifest,
        &format!("{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all {GRID}::"),
    );
    // We read the `let … in` after a whole `seq { … }` as the body of the outer `let`,
    // and lose the `let`, with an operand (`let x = seq { 1 = 2 } let y = 1 in y`) as
    // without one. The base's parser took the `let` for the operand.
    let accepted: Vec<String> = [
        "-", "+", "-.", "%", "%%", "&", "&&", "^", "upcast", "downcast",
    ]
    .iter()
    .map(|operator| {
        let source = format!("let x = seq {{ 1 = {operator} }} let y = 1 in y\nlet after = 1\n");
        format!("{source:?} | loses module[0]/Let@0")
    })
    .collect();
    let accepted: Vec<&str> = accepted.iter().map(String::as_str).collect();
    check_no_worse_than_base(GRID, &keys, &accepted);
    assert!(
        wrong.is_empty(),
        "{} of {} files are wrong:\n{}",
        wrong.len(),
        cells.len(),
        wrong.join("\n"),
    );
}
