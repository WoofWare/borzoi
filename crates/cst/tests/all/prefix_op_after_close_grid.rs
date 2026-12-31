//! Differential test against FCS: an operator after the end of a type
//! application, a unit of measure, an interpolated string, a bracket or a
//! name.
//!
//! F#'s lex filter reads `-`, `+`, `+.`, `-.`, `%`, `%%`, `&` and `&&` as a
//! prefix operator (`ADJACENT_PREFIX_OP`) when it touches the token after it,
//! unless the token before it ends an atomic expression and touches it too.
//! The `>` that closes a type application or a measure, and the end of an
//! interpolated string, don't end an atomic expression, so `f<int>+x` is
//! `f<int>` applied to `+x`. The lexer also joins the `>` to the operator
//! after it (`>+`), and the lex filter splits them again.
//!
//! Each cell puts one of [`OPERATORS`] (every one F# can read as a prefix,
//! and others that can be joined to a `>`) between one of [`LEFTS`] and one
//! of [`RIGHTS`], with and without a space on each side; and each operator
//! F# can read as a prefix straight after a keyword that the lex filter
//! replaces or follows with a layout token ([`AFTER_KEYWORDS`]). We must accept a
//! cell exactly when FCS does, with FCS's tree. A cell that differs is pinned
//! in `tests/manifests/prefix_op_after_close_grid.txt`, and none may be a file
//! that FCS accepts, but for [`JOINED_TO_THE_CLOSE`].

use std::io::Write as _;

use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::manifest_path;
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, normalised_ast, par_map};

/// What stands before the operator: a type application, a number with a unit
/// of measure, interpolated strings with and without a hole, a closing
/// bracket, and a name.
const LEFTS: &[&str] = &["f<int>", "1.0<m>", "$\"{p}\"", "$\"a\"", "(p)", "p"];

/// Every operator F# can read as a prefix, then operators that the lexer can
/// join to a `>` before them.
const OPERATORS: &[&str] = &[
    "-", "+", "+.", "-.", "%", "%%", "&", "&&", ".", "..", "?", "??", ":=", "::", "*", "**", "/",
    "->", "<-", "=", "<", ">", "<>", "!=", "$", "|>", "||", "&&&", "!", "~~", "@", "^", ":", ":>",
    ":?", ":?>", ".!", "+=",
];

/// Operators that, joined to the `>` that closes a type application or a
/// measure (`f<int>:>x`), FCS reads and we don't yet. FCS's `TyparsCloseOp`
/// takes any `>`-led token as the close, splitting off `:` (`>:`) and
/// dropping a tail it has no token for (`>:>`, `>:?`, `>:?>`, `>.!`), and
/// its grammar compares with a second closing `>` (`>>`); our port of
/// `TyparsCloseOp` refuses those tails, and our parser refuses that `>`.
/// The cells stay in the manifest, and the test fails once one agrees.
const JOINED_TO_THE_CLOSE: &[&str] = &[">", ":", ":>", ":?", ":?>", ".!"];

/// Whether `key`'s operator is one of [`JOINED_TO_THE_CLOSE`], joined to the
/// `>` of a type application or a measure.
fn is_joined_to_the_close(left: &str, spacing: &str, op: &str) -> bool {
    matches!(left, "f<int>" | "1.0<m>")
        && matches!(spacing, "tight" | "space-after")
        && JOINED_TO_THE_CLOSE.contains(&op)
}

/// Expressions with `{op}` straight after a keyword: one the lex filter
/// replaces with a layout token (`in`, `done`, `end`, `with`), or one it
/// follows with one (`then`, `else`, `->`, `do`, `yield`, `lazy`). None of
/// them ends an atomic expression, so the operator is a prefix.
const AFTER_KEYWORDS: &[(&str, &str)] = &[
    ("in", "let x = 1 in{op}1"),
    ("with-match", "match x with{op}1 -> 0 | _ -> 1"),
    ("with-try", "try x with{op}1 -> 0"),
    ("done", "while c do x done{op}1"),
    ("end", "begin x end{op}1"),
    ("then", "if c then{op}1 else 0"),
    ("else", "if c then 0 else{op}1"),
    ("arrow", "fun x ->{op}1"),
    ("do", "while c do{op}1"),
    ("yield", "seq { yield{op}1 }"),
    ("lazy", "lazy{op}1"),
];

/// The operators F# can read as a prefix.
const PREFIX_CAPABLE: &[&str] = &["-", "+", "+.", "-.", "%", "%%", "&", "&&"];

/// What stands after the operator: a name, a number and a bracket.
const RIGHTS: &[&str] = &["x", "1", "(x)"];

/// The space before and after the operator.
const SPACINGS: &[(&str, &str, &str)] = &[
    ("tight", "", ""),
    ("space-before", " ", ""),
    ("space-after", "", " "),
    ("spaced", " ", " "),
];

struct Cell {
    key: String,
    source: String,
    /// [`is_joined_to_the_close`].
    joined_to_the_close: bool,
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for &left in LEFTS {
        for &op in OPERATORS {
            for &(spacing, before, after) in SPACINGS {
                for &right in RIGHTS {
                    cells.push(Cell {
                        key: format!("{left} {spacing} {op} {right}"),
                        source: format!("let a = {left}{before}{op}{after}{right}\n"),
                        joined_to_the_close: is_joined_to_the_close(left, spacing, op),
                    });
                }
            }
        }
    }
    for &(keyword, template) in AFTER_KEYWORDS {
        for &op in PREFIX_CAPABLE {
            cells.push(Cell {
                key: format!("after-{keyword} {op}"),
                source: format!("let a = {}\n", template.replace("{op}", op)),
                joined_to_the_close: false,
            });
        }
    }
    cells
}

/// What we and FCS make of a cell.
struct Verdict {
    panics: bool,
    fcs_accepts: bool,
    /// How we differ from FCS, if we do.
    difference: Option<&'static str>,
}

fn grade(source: &str) -> Verdict {
    let ours = {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(|| borzoi_cst::parser::parse(source))
    };
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let fcs_accepts = !fcs_parse_had_errors(&json);
    let Ok(ours) = ours else {
        return Verdict {
            panics: true,
            fcs_accepts,
            difference: None,
        };
    };
    let we_accept = ours.errors.is_empty();
    let difference = match (we_accept, fcs_accepts) {
        (true, false) => Some("we-accept"),
        (false, true) => Some("we-reject"),
        (false, false) => None,
        (true, true) => (normalised_ast::normalise_parse(&ours)
            != normalised_ast::normalise_fcs_dump(&json))
        .then_some("tree"),
    };
    Verdict {
        panics: false,
        fcs_accepts,
        difference,
    }
}

#[test]
fn an_operator_after_a_close_matches_fcs() {
    let cells = cells();
    let verdicts = par_map(cells.len(), |i| grade(&cells[i].source));
    let panics: Vec<&str> = cells
        .iter()
        .zip(&verdicts)
        .filter(|(_, v)| v.panics)
        .map(|(c, _)| c.source.as_str())
        .collect();
    assert!(panics.is_empty(), "the parser panicked on:\n{panics:#?}");
    let wrong_on_valid: Vec<String> = cells
        .iter()
        .zip(&verdicts)
        .filter(|(c, v)| v.fcs_accepts && v.difference.is_some() && !c.joined_to_the_close)
        .map(|(c, v)| {
            format!(
                "{}: {}",
                v.difference.unwrap_or_default(),
                c.source.trim_end()
            )
        })
        .collect();
    let joined_and_right: Vec<&str> = JOINED_TO_THE_CLOSE
        .iter()
        .copied()
        .filter(|op| {
            !cells.iter().zip(&verdicts).any(|(c, v)| {
                c.joined_to_the_close
                    && c.key.split(' ').nth(2) == Some(*op)
                    && v.difference.is_some()
            })
        })
        .collect();
    let manifest = Manifest::from_keyed(
        cells
            .iter()
            .zip(&verdicts)
            .filter_map(|(c, v)| v.difference.map(|d| (c.key.clone(), d.to_string()))),
    )
    .expect("one line per cell");
    check(
        &manifest_path("prefix_op_after_close_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             prefix_op_after_close_grid::"
        ),
    );
    assert!(
        joined_and_right.is_empty(),
        "we now agree with FCS on these operators joined to a closing `>`, so take them out \
         of JOINED_TO_THE_CLOSE: {joined_and_right:?}"
    );
    assert!(
        wrong_on_valid.is_empty(),
        "{} cells that FCS accepts, where we differ:\n{}",
        wrong_on_valid.len(),
        wrong_on_valid.join("\n")
    );
}
