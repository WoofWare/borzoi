//! Differential test against FCS: an operator written right after the `..` of
//! a range.
//!
//! F# decides such text in two steps, and the grid holds us to both.
//!
//! * **The lexer** (`lex.fsl`) takes the longest token. An operator can start
//!   with any number of dots, so in `s..=t` the operator is `..=` and there is
//!   no range. But `1..` is one token (`int '.' '.'`), so in `1..=t` the
//!   operator is `=`, and it comes after a range.
//! * **The grammar** (`pars.fsy`) reads `declExpr DOT_DOT` as a whole
//!   expression. If the next token can start an expression, it starts the
//!   range's upper bound (`1..-t`, `1..%t`). Any other infix operator takes
//!   the open range as its left operand, so `1..=t` is `(1..) = t`.
//!
//! [`runs`] has every run of one, two and three operator characters. A run of
//! one or two goes in every shape and every context. A run of three goes in
//! every shape, with the contexts taken in turn.
//!
//! Two operators with a space between them are two tokens, and an invalid
//! prefix operator can come before a valid one (`1..@ -t`). So every run of one
//! or two also goes before every single character, with a space between.
//!
//! No error of ours may start in a declaration after the broken one, unless F#
//! has one there too ([`errors_in_later_declarations`]).
//!
//! What follows the range must be read as if F# had reported nothing: it reads
//! on from an invalid prefix operator as it does from a valid one. So every run
//! of one or two goes in every one of [`LAYOUTS`].
//!
//! [`AROUND`] has what can come around an invalid prefix operator: no operand
//! or a broken one, and an operator or a bracket after it.
//!
//! The sources that differ from F# are in the manifest. Our parser differs in
//! each of these ways with no range there, too:
//!
//! * It doesn't take an invalid prefix operator as the operand of another
//!   operator (`1..= @t`, like `1 = @t`: #1639).
//! * It reports the FS1208 for `~- ?t` from the `?`, and F# from the `t`.
//! * It doesn't read a lone `~` (`[~t]`), and an offside declaration after that
//!   is lost.
//! * It loses an offside declaration after a broken binding, too (`(f !)`), or
//!   reports its tokens as unexpected, where F# has no error.
//! * It divides up `seq { 1 &! |t }`, which F# rejects too, in another way.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::io::Write as _;

use borzoi_cst::parser::Parse;
use borzoi_cst::syntax::SyntaxKind;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::manifest_path;
use crate::common::recovery::{self, Relation, Unit};
use crate::common::{fcs_ast_batch, fcs_error_numbers, normalised_ast, par_map};

/// F#'s `op_char`s (`lex.fsl`).
const OP_CHARS: &[u8] = b"!$%&*+-./<=>?@^|~:";

/// Every run of `len` operator characters.
fn runs(len: usize) -> Vec<String> {
    let mut runs = vec![String::new()];
    for _ in 0..len {
        runs = runs
            .iter()
            .flat_map(|r| OP_CHARS.iter().map(move |&c| format!("{r}{}", c as char)))
            .collect();
    }
    runs
}

/// Where a range is written, `@` standing for the range.
const CONTEXTS: &[&str] = &[
    "[@]",
    "[|@|]",
    "seq { @ }",
    "a.[@]",
    // The lex filter drops a closing `)`, so the parser sees the next
    // declaration right after the range.
    "(@)",
    // Nothing closes this one.
    "@",
    // `yield` takes its operand below the range's own level, so an operator
    // that the range leaves behind is taken outside it.
    "[yield @]",
];

/// The range, `@` standing for the run.
const SHAPES: &[&str] = &["1..@t", "s..@t", "1.. ..@t"];

/// Ranges with an invalid prefix operator, `@` standing for it.
const AROUND: &[&str] = &[
    "1..@t + 2",
    "1..@t = 2",
    "1..@t :: u",
    "1..@t, 2",
    "1..@t..3",
    "1..@t <- 2",
    "1..@f t",
    "1..@t.[0]",
    "1..@",
    "(1..@)",
    "(1..@) + t",
    "(1..@) @ t",
    "(1..@) -t",
    "(1.. @ @) @ t",
    "1..@(1 +)",
    "1..@(f !)",
    "1..@[1, ]",
    "1..@(~-t)",
    "1..@lazy t",
    "1..@..3",
];

/// The file around a binding, `@` standing for the bound expression.
const LAYOUTS: &[&str] = &[
    "let x = @\nlet after = 1\n",
    // An offside declaration, which the lex filter ends the binding for.
    "let x = @\n  let y = 1\nlet after = 1\n",
    "let f () =\n    let x = @\n    let y = 1\n    y\nlet after = 1\n",
    "type T() =\n    let x = @\n    member _.M = 1\nlet after = 1\n",
];

fn source(layout: &str, context: &str, shape: &str, run: &str) -> String {
    let range = shape.replace('@', run);
    layout.replace('@', &context.replace('@', &range))
}

/// FCS's number for an invalid prefix operator, and our message for it.
const FS1208: (i64, &str) = (1208, "Invalid prefix operator");

/// Our parse of `source`, and FCS's record of it.
fn parse_both(source: &str) -> (Parse, String) {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    (borzoi_cst::parser::parse(source), json)
}

/// The errors of ours in a declaration after the broken one, where FCS has none
/// in that declaration. The server takes a declaration with an error in it for
/// damaged, and gives no answers there.
fn errors_in_later_declarations(source: &str, parse: &Parse, json: &str) -> Option<String> {
    // Each declaration after the range is one line.
    let line = |offset: usize| source[..offset].matches('\n').count();
    let broken = line(source.find("..").expect("a range"));
    let fcs: BTreeSet<usize> = recovery::fcs_error_spans(json, source, parse)
        .into_iter()
        .map(|span| line(span.start))
        .collect();
    let ours: Vec<String> = parse
        .errors
        .iter()
        .filter(|e| e.span.start < source.len() && line(e.span.start) > broken)
        .filter(|e| !fcs.contains(&line(e.span.start)))
        .map(|e| format!("{} at {:?}", e.message, e.span))
        .collect();
    (!ours.is_empty()).then(|| format!("we report in a later declaration: {}", ours.join(", ")))
}

/// How we differ from FCS on `source`, or `None` if we agree: the verdicts,
/// the trees where both accept, or what is left outside the damage where both
/// reject.
///
/// FCS reports FS1208 once it has read the operand, and reads on. So where that
/// is its only error its tree is whole, and we must report the same errors in
/// the same places and have the same tree. Where it has other errors too, we
/// must keep the same declarations.
fn difference(source: &str) -> Option<String> {
    let (parse, json) = parse_both(source);
    let found = [
        disagreement(source, &parse, &json),
        errors_in_later_declarations(source, &parse, &json),
    ];
    let found: Vec<String> = found.into_iter().flatten().collect();
    (!found.is_empty()).then(|| found.join("; "))
}

/// [`difference`] in the verdicts, the trees and the declarations.
fn disagreement(source: &str, parse: &Parse, json: &str) -> Option<String> {
    let codes = fcs_error_numbers(json);
    match (parse.errors.is_empty(), codes.is_empty()) {
        (true, false) => {
            let mut out = String::from("we accept, F# rejects:");
            for code in codes {
                write!(out, " FS{code:04}").expect("write to a string");
            }
            Some(out)
        }
        (false, true) => Some("we reject, F# accepts".to_string()),
        (false, false) if codes.iter().all(|&code| code == FS1208.0) => {
            let other = parse.errors.iter().find(|e| e.message != FS1208.1);
            if let Some(error) = other {
                return Some(format!(
                    "F# reports only FS1208, we report: {}",
                    error.message
                ));
            }
            let mut fcs = recovery::fcs_error_spans(json, source, parse);
            let mut ours: Vec<_> = parse.errors.iter().map(|e| e.span.clone()).collect();
            fcs.sort_by_key(|span| (span.start, span.end));
            ours.sort_by_key(|span| (span.start, span.end));
            if fcs != ours {
                return Some(format!("FS1208 is at {fcs:?} in F#, and at {ours:?} here"));
            }
            (normalised_ast::normalise_parse(parse) != normalised_ast::normalise_fcs_dump(json))
                .then(|| "both report only FS1208, but the trees differ".to_string())
        }
        (false, false) => {
            let verdict = recovery::grade(parse, &HashSet::new(), json, source);
            let agrees = matches!(verdict.relation, Relation::Exact | Relation::OutsideDamage);
            if !agrees {
                return Some(format!("both reject: {}", verdict.token_with_offenders()));
            }
            let declarations = |units: Vec<Unit>| -> BTreeSet<(usize, String)> {
                units
                    .into_iter()
                    .map(|unit| (unit.key.start, unit.key.kind))
                    .collect()
            };
            let fcs = declarations(recovery::fcs_units(json, source));
            let ours = declarations(recovery::our_units(parse));
            (codes.contains(&FS1208.0) && fcs != ours)
                .then(|| format!("F# keeps {fcs:?}, we keep {ours:?}"))
        }
        (true, true) => (normalised_ast::normalise_parse(parse)
            != normalised_ast::normalise_fcs_dump(json))
        .then(|| "the trees differ".to_string()),
    }
}

#[test]
fn an_operator_after_the_dots_of_a_range_matches_fcs() {
    let mut sources = Vec::new();
    let short: Vec<String> = (1..=2).flat_map(runs).collect();
    for (i, run) in short.iter().enumerate() {
        for context in CONTEXTS {
            for shape in SHAPES {
                sources.push(source(LAYOUTS[0], context, shape, run));
            }
            for (j, layout) in LAYOUTS.iter().enumerate().skip(1) {
                let shape = SHAPES[(i + j) % SHAPES.len()];
                sources.push(source(layout, context, shape, run));
            }
        }
    }
    for (i, run) in runs(3).iter().enumerate() {
        for (j, shape) in SHAPES.iter().enumerate() {
            let context = CONTEXTS[(i + j) % CONTEXTS.len()];
            sources.push(source(LAYOUTS[0], context, shape, run));
        }
    }
    for context in CONTEXTS {
        for shape in AROUND {
            for operator in ["@", "^^", "++", "+-", "?+?"] {
                for layout in LAYOUTS {
                    sources.push(source(layout, context, shape, operator));
                }
            }
        }
    }
    for (i, first) in short.iter().enumerate() {
        for (j, second) in runs(1).iter().enumerate() {
            let context = CONTEXTS[(i + j) % CONTEXTS.len()];
            let layout = LAYOUTS[i % LAYOUTS.len()];
            sources.push(source(
                layout,
                context,
                SHAPES[0],
                &format!("{first} {second}"),
            ));
        }
    }
    let differences = par_map(sources.len(), |i| difference(&sources[i]));
    let manifest = Manifest::from_keyed(
        sources
            .iter()
            .zip(differences)
            .filter_map(|(source, difference)| Some((format!("{source:?}"), difference?))),
    )
    .expect("one line per source");
    check(
        &manifest_path("range_operator_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             parser_diff_range_operator_grid::"
        ),
    );
}

/// A broken operand is reported once, where it is broken, and with no FS1208
/// beside it. An operand that is missing before a `)` is missing at the `)`,
/// whatever follows that.
#[test]
fn a_broken_operand_is_reported_once_and_in_its_place() {
    let missing = "expected operand after prefix operator";
    for (source, message, at) in [
        (
            "let x = [1..@[1, ]]\n",
            "expected expression after `,` in tuple",
            17..18,
        ),
        ("let x = (1..@) @ t\n", missing, 13..14),
        ("let x = (1..@)\nlet y = 42\n", missing, 13..14),
        ("let x = (1..-)\nlet y = 42\n", missing, 13..14),
        ("let x = (1, &)\nlet y = 42\n", missing, 13..14),
    ] {
        let parse = borzoi_cst::parser::parse(source);
        let errors: Vec<_> = parse
            .errors
            .iter()
            .map(|e| (e.message.as_str(), e.span.clone()))
            .collect();
        assert_eq!(errors, [(message, at)], "{source}");
    }
}

/// A keyword after the `)` isn't the operand of an operator before it.
#[test]
fn a_keyword_after_the_bracket_is_no_operand() {
    for operator in ["-", "@"] {
        let source = format!("let x = (1..{operator}) lazy t\n");
        let parse = borzoi_cst::parser::parse(&source);
        let about_lazy = parse
            .errors
            .iter()
            .find(|e| e.message.contains("directly after a prefix operator"));
        assert_eq!(about_lazy, None, "{source}");
    }
}

/// An operator after the bracket around a range stays outside the range.
#[test]
fn a_range_with_no_operand_ends_at_its_bracket() {
    let parse = borzoi_cst::parser::parse("let x = (1..@) @ t\n");
    let parens: Vec<String> = parse
        .root
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::PAREN_EXPR)
        .map(|node| node.text().to_string())
        .collect();
    assert_eq!(parens, ["(1..@)"]);
}
