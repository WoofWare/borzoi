//! Differential test (`parser::parse` vs FCS): `yield`, `yield!`, `return`
//! and `return!` with no operand, generated as a grid of the places an
//! expression can sit × the four keywords × what follows the keyword.
//!
//! FCS's grammar has an operand-less form of each keyword, `YIELD recover`
//! and `YIELD_BANG recover` (`pars.fsy`), whose `recover` is either `error`
//! or `EOF`. Through `error` the parse has already reported a diagnostic;
//! through `EOF` it reports none, and the keyword's operand is an
//! `ArbitraryAfterError`. So FCS accepts the operand-less keyword exactly when
//! the token its parser reads next is the end of the file: in an anonymous
//! module, with no block-closing token the offside rule inserts in between.
//!
//! Each cell goes to [`assert_parse_verdicts_and_recovery_match`], so FCS
//! decides whether it parses, a cell both accept has its tree compared, and a
//! cell both reject has its recovered trees graded.

use crate::common::assert_parse_verdicts_and_recovery_match;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// The hole a template's keyword fills.
const HOLE: &str = "@";

/// The four keywords: FCS's `YIELD` (`yield`, `return`) and `YIELD_BANG`
/// (`yield!`, `return!`).
const KEYWORDS: &[&str] = &["yield", "yield!", "return", "return!"];

/// The places the keyword sits: a range operand (closed, stepped, open,
/// spaced), an application argument (after a function, a method and a
/// further argument, and as an infix or pipe operand), and a sequential
/// expression (alone, after `;` and after a new line, and before more
/// statements, where it is not last). The neighbours where the keyword has an
/// operand after all (`@ ..1`, `@ 1`) are here too.
const POSITIONS: &[&str] = &[
    // a range operand
    "1..@",
    "1 .. @",
    "1..2..@",
    "1 .. 2 .. @",
    "..@",
    "@ ..1",
    "@..",
    // an application argument
    "f @",
    "f x @",
    "x.M @",
    "f (g @",
    "a + @",
    "a |> @",
    "a, @",
    // a sequential expression
    "@",
    "@ 1",
    "a; @",
    "a;@",
    "a\n@",
    "a;\n@",
    "a; b; @",
    "a\nb\n@",
    "@; a",
    "@\na",
];

/// Further expression contexts around a position, so the rule is graded
/// beyond the three positions above: binders, control flow, a lambda, an
/// assignment, the prefix keywords and the prefix operators (whose operand
/// FCS never lets a keyword be), and the unclosed openers.
const CONTEXTS: &[&str] = &[
    "@",
    "fun x -> @",
    "if a then @",
    "if a then b else @",
    "match a with _ -> @",
    "let x = 1 in @",
    "x <- @",
    "lazy @",
    "assert @",
    "-@",
    "& @",
    "upcast @",
    "try a with _ -> @",
    "try a finally @",
    "while a do @",
    "for i in 1..2 do @",
    "do @",
    "(@",
    "begin @",
    "[@",
    "seq { @",
];

/// What surrounds the expression in the file: the end of an anonymous module
/// (bare, after a new line, after trailing trivia), a named module, a
/// declaration after it, a `let` body, and an `#if` around it.
const FRAMES: &[&str] = &[
    "@",
    "@\n",
    "@  \n// c\n",
    "@ (* c *)",
    "module M\n@\n",
    "@\nlet after = 1\n",
    "let x =\n    @\n",
    "let x = @\n",
    "#if FOO\n#else\n@\n#endif\n",
];

/// Run every cell through the verdict oracle, and every cell both reject
/// through the recovery oracle, collecting (rather than stopping at)
/// divergences, and assert both verdicts were exercised.
fn sweep(what: &str, cells: impl IntoIterator<Item = String>) {
    let mut total = 0;
    let mut accepted = 0;
    let mut failures = Vec::new();
    for source in cells {
        total += 1;
        let graded = catch_unwind_silent(|| assert_parse_verdicts_and_recovery_match(&source));
        match graded {
            Ok(true) => accepted += 1,
            Ok(false) => {}
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                let first_line = message.lines().next().unwrap_or_default().to_owned();
                failures.push(first_line);
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {total} {what} cells diverge from FCS:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert!(
        accepted > 0 && accepted < total,
        "the {what} sweep should both accept and reject, but accepted {accepted} of {total}",
    );
}

/// Fill `template`'s hole with `filler`.
fn fill(template: &str, filler: &str) -> String {
    assert!(template.contains(HOLE), "{template:?} has no hole");
    template.replace(HOLE, filler)
}

/// Every position with every keyword, in every frame.
pub fn position_cells() -> Vec<String> {
    FRAMES
        .iter()
        .flat_map(|frame| {
            POSITIONS.iter().flat_map(move |position| {
                KEYWORDS
                    .iter()
                    .map(move |keyword| fill(frame, &fill(position, keyword)))
            })
        })
        .collect()
}

/// Every context with every keyword as its last token, in every frame.
pub fn context_cells() -> Vec<String> {
    FRAMES
        .iter()
        .flat_map(|frame| {
            CONTEXTS.iter().flat_map(move |context| {
                KEYWORDS
                    .iter()
                    .map(move |keyword| fill(frame, &fill(context, keyword)))
            })
        })
        .collect()
}

#[test]
fn diff_operandless_yield_grid_positions() {
    sweep("position", position_cells());
}

#[test]
fn diff_operandless_yield_grid_contexts() {
    sweep("context", context_cells());
}
