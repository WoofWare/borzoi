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
//! one or two goes in every shape and every context, and every one of
//! [`LAYOUTS`]. A run of three goes in every shape, with the contexts taken in
//! turn. A run of one or two also goes before every single character with a
//! space between. [`VALID`] has what F# accepts around such a range.
//!
//! We must accept what F# accepts, with its tree, and reject what it rejects.
//! In a file that F# rejects, we don't claim the tree, or how many errors there
//! are. What F# keeps there and we lose, and an error of ours in a declaration
//! after the broken one, are in the manifest
//! (`tests/manifests/range_operator_grid.txt`), and none of them may be new
//! ([`check_no_worse_than_base`]).

use std::io::Write as _;

use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::{check_no_worse_than_base, manifest_path};
use crate::common::recovery::losses;
use crate::common::{fcs_ast_batch, fcs_parse_had_errors, normalised_ast, par_map};

const GRID: &str = "range_operator_grid";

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

/// The file around a binding, `@` standing for the bound expression.
const LAYOUTS: &[&str] = &[
    "let x = @\nlet after = 1\n",
    // An offside declaration, which the lex filter ends the binding for.
    "let x = @\n  let y = 1\nlet after = 1\n",
    "let f () =\n    let x = @\n    let y = 1\n    y\nlet after = 1\n",
    "type T() =\n    let x = @\n    member _.M = 1\nlet after = 1\n",
];

/// Files that F# accepts, with an operator after an open range.
const VALID: &[&str] = &[
    "let x =\n    1..\n    |> f\n",
    "for a in 1..=3 do ()\n",
    "let x = [for a in 1..=3 do yield a]\n",
    "let x = [for a in b -> 1..=3]\n",
    "let x =\n    match b with\n    | c -> 1..=3\n",
    "let x = [lazy ..1..=3]\n",
    "let x = [1.. mod 3]\n",
    "let x = [1.. := 3]\n",
    "let x = [1..= fun a -> a]\n",
    "let x = [1..=3 <- 4]\n",
    "let x = [1..:>t]\n",
    "let x = [1..:?>t]\n",
    "let x = [1..:?t]\n",
    "let x = [1..::t]\n",
    "let x = [1..=2..=3]\n",
    "let x = [1..<m>10]\n",
    "let x = (1..) = 3\n",
];

fn source(layout: &str, context: &str, shape: &str, run: &str) -> String {
    let range = shape.replace('@', run);
    layout.replace('@', &context.replace('@', &range))
}

/// The grid's sources, each with its context's index in [`CONTEXTS`].
fn sources() -> Vec<(usize, String)> {
    let mut sources = Vec::new();
    let short: Vec<String> = (1..=2).flat_map(runs).collect();
    for (i, run) in short.iter().enumerate() {
        for (c, context) in CONTEXTS.iter().enumerate() {
            for shape in SHAPES {
                sources.push((c, source(LAYOUTS[0], context, shape, run)));
            }
            for (j, layout) in LAYOUTS.iter().enumerate().skip(1) {
                let shape = SHAPES[(i + j) % SHAPES.len()];
                sources.push((c, source(layout, context, shape, run)));
            }
        }
    }
    for (i, run) in runs(3).iter().enumerate() {
        for (j, shape) in SHAPES.iter().enumerate() {
            let c = (i + j) % CONTEXTS.len();
            sources.push((c, source(LAYOUTS[0], CONTEXTS[c], shape, run)));
        }
    }
    for (i, first) in short.iter().enumerate() {
        for (j, second) in runs(1).iter().enumerate() {
            let c = (i + j) % CONTEXTS.len();
            let layout = LAYOUTS[i % LAYOUTS.len()];
            let run = format!("{first} {second}");
            sources.push((c, source(layout, CONTEXTS[c], SHAPES[0], &run)));
        }
    }
    sources
}

/// What we make of a source beside F#.
struct Graded {
    fcs_accepts: bool,
    /// The verdict or the tree, if either is wrong.
    wrong: Option<String>,
    /// [`losses`], in a file that F# rejects.
    losses: Vec<String>,
}

fn grade(source: &str) -> Graded {
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_accepts = !fcs_parse_had_errors(&json);
    let wrong = match (fcs_accepts, parse.errors.is_empty()) {
        (true, false) => Some("F# accepts it, and we don't".to_string()),
        (false, true) => Some("we accept it, and F# doesn't".to_string()),
        (true, true) => (normalised_ast::normalise_parse(&parse)
            != normalised_ast::normalise_fcs_dump(&json))
        .then(|| "the trees differ".to_string()),
        (false, false) => None,
    };
    let losses = if fcs_accepts {
        Vec::new()
    } else {
        // Each declaration after the range's line is on lines of its own.
        let range = source.find("..").unwrap_or(0);
        losses(&parse, &json, source, source[..range].matches('\n').count())
    };
    Graded {
        fcs_accepts,
        wrong: wrong.map(|wrong| format!("{source:?}: {wrong}")),
        losses: losses
            .into_iter()
            .map(|loss| format!("{source:?} | {loss}"))
            .collect(),
    }
}

#[test]
fn an_operator_after_the_dots_of_a_range_matches_fcs() {
    let sources = sources();
    let graded = par_map(sources.len(), |i| grade(&sources[i].1));

    let keys: Vec<String> = graded.iter().flat_map(|g| g.losses.clone()).collect();
    let manifest = Manifest::from_entries(keys.iter().cloned()).expect("one line per loss");
    check(
        &manifest_path(GRID),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             parser_diff_range_operator_grid::"
        ),
    );
    check_no_worse_than_base(GRID, &keys, &[]);

    let wrong: Vec<String> = graded.iter().filter_map(|g| g.wrong.clone()).collect();
    assert!(
        wrong.is_empty(),
        "{} of {} files are wrong:\n{}",
        wrong.len(),
        sources.len(),
        wrong.join("\n"),
    );
    for (c, context) in CONTEXTS.iter().enumerate() {
        let valid =
            |(source, graded): (&(usize, String), &Graded)| source.0 == c && graded.fcs_accepts;
        assert!(
            sources.iter().zip(&graded).any(valid),
            "F# accepts no file with a range in {context:?}"
        );
    }
}

#[test]
fn what_fcs_accepts_around_an_operator_after_the_dots_has_its_tree() {
    let graded = par_map(VALID.len(), |i| grade(VALID[i]));
    for (source, graded) in VALID.iter().zip(graded) {
        assert!(graded.fcs_accepts, "F# rejects {source:?}");
        assert_eq!(graded.wrong, None);
    }
}

/// A cast, a type and an operator after it: after an open range, we read these as
/// we do after a name.
///
/// F# reads some operators in a type: `@` and its like start an exponent, as in
/// `m ^ 2`, so `x :> int @ t` is an error. We take them for infix operators after
/// any cast, with or without a range. So a file is only wrong here if the same file
/// with a name for the range is right.
#[test]
fn a_cast_after_the_dots_ends_as_it_does_after_a_name() {
    const CASTS: &[&str] = &[":>", ":?>", ":?", ":"];
    const TYPES: &[&str] = &[
        "int",
        "int list",
        "'a",
        "(int)",
        "list<int>",
        "int * int",
        "a -> b",
        "_",
    ];
    const AFTER: &[&str] = &[
        "@", "@@", "^", "^^", "+", "-", "*", "**", "/", "%", "=", "<", ">", "|", "||", "|>", "&",
        "&&", "::", ":=", "->", ".", "?", "$", "mod", ":>", ",",
    ];
    let mut cells = Vec::new();
    for cast in CASTS {
        for ty in TYPES {
            for operator in AFTER {
                cells.push(format!("{cast} {ty} {operator} rest"));
            }
        }
    }
    let wrong = |source: String| grade(&source).wrong.is_some();
    let worse: Vec<&String> = par_map(cells.len(), |i| {
        let cell = &cells[i];
        let after_a_range = wrong(format!("let y = [1.. {cell}]\n"));
        (after_a_range && !wrong(format!("let y = [x {cell}]\n"))).then_some(cell)
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(worse.is_empty(), "wrong only after a range: {worse:#?}");

    // We accept these two, and F# doesn't, as after a name.
    for cell in [":> int list @ rest", ":?> int ^^ rest"] {
        for before in ["1..", "x"] {
            let source = format!("let y = [{before} {cell}]\n");
            let graded = grade(&source);
            assert!(!graded.fcs_accepts, "{source:?}");
            assert!(graded.wrong.is_some(), "{source:?} is right now");
        }
    }
}
