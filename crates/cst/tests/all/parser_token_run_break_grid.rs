//! What may stand inside a run of tokens that a production approves together.
//!
//! Some productions look several tokens ahead before they commit: `struct`
//! heads a type only before `{|` or `(`, an access modifier heads a
//! constructor only before `new`. The tokens are found on the *raw* stream and
//! consumed from the *filtered* one, and the two disagree in exactly two ways:
//! LexFilter puts a layout virtual before a token that starts an offside line,
//! and it drops a closer. A production that checks only the raw stream then
//! consumes the virtual in place of its token.
//!
//! So the grid is such runs, each with one gap in it, times what can fill the
//! gap ([`GAPS`]: nothing, trivia, a line break to each side of every column a
//! context opens, and a closer). The runs are the two types `struct` heads, in
//! every place a type is read ([`TYPE_CONTEXTS`]), and the other runs whose
//! production has consumed a virtual ([`OTHER_RUNS`]).
//!
//! Every cell must parse without a panic and round-trip at every file kind and
//! language version, and must get FCS's verdict (and, where both accept, FCS's
//! tree) as an implementation file at the default version.

use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

use crate::common::{assert_parse_verdicts_match, par_map};
use crate::parser_panic_sweep::{Census, assert_no_failures, probe};

/// Where a type context holds its type, and a run its gap.
const HOLE: &str = "@";

/// The places a type is read, the type itself at [`HOLE`]. Each sits in a
/// module body four columns in, so that a line break can land offside of the
/// module, on the declaration's own column, and inside the declaration.
const TYPE_CONTEXTS: &[&str] = &[
    // Annotations and the type operators of expressions.
    "let a = (x : @)",
    "let a = x :> @",
    "let a = x :?> @",
    "let a = x :? @",
    "let a = f<@> x",
    "let a = new List<@>()",
    "let a = { new @ with member _.M = 1 }",
    // Bindings and patterns.
    "let a : @ = x",
    "let f (x : @) = x",
    "let f x : @ = x",
    "let f x = match x with :? @ -> 1 | _ -> 2",
    // Inside another type.
    "let a = (x : int * @)",
    "let a = (x : int -> @)",
    "let a = (x : (@))",
    "let a = (x : list<@>)",
    "let a = (x : #@)",
    "let a = (x : @ list)",
    "let a = (x : {| G : @ |})",
    "let a = (x : struct (int * @))",
    // Constraints.
    "let f (x : 'a when 'a :> @) = x",
    "let f (x : 'a :> @) = x",
    // Type definitions and their members.
    "type T = @",
    "type T = { F : @ }",
    "type T = | A of @",
    "type T = | A of x : @",
    "type T = delegate of @ -> int",
    "type T() =\n        inherit @",
    "type T() =\n        interface I<@> with member _.M = 1",
    "type T() =\n        member _.P : @ = x",
    "type T =\n        abstract M : @",
    "type T =\n        abstract M : x : @ -> int",
    "type T =\n        val F : @",
    "exception E of @",
    "extern @ f()",
    "open type @",
];

/// The runs other than a type's opener, the gap at [`HOLE`].
const OTHER_RUNS: &[&str] = &[
    // An explicit constructor's access modifier, and its self-identifier.
    "type T =\n        val x : int\n        private@new() = { x = 0 }",
    "type T =\n        val x : int\n        [<A>] internal@new() = { x = 0 }",
    "type T =\n        val x : int\n        new() as@self = { x = 0 }",
    // An implicit constructor's, likewise.
    "type T private@() = class end",
    "type T() as@self = class end",
    // An interpolation hole's format.
    "let a = $\"{x@:N2}\"",
    "let a = $\"{x:@N2}\"",
    "let a = $\"\"\"{x@:N2}\"\"\"",
    "let a = $\"\"\"{x:@N2}\"\"\"",
];

/// What fills the gap.
const GAPS: &[&str] = &[
    "",
    " ",
    " (* c *) ",
    "\n",
    "\n  ",
    "\n    ",
    "\n        ",
    "\n            ",
    "\n                                        ",
    " // c\n        ",
    "\n\n        ",
    ")",
    " ) ",
    "\n)",
];

/// The bracket and what follows it: each type `struct` heads, whole, and cut
/// off after the opener.
const BRACKETS: &[&str] = &["{| F : int |}", "{|-", "(int * int)", "(-"];

/// Every cell of the grid, in a module body, with a declaration after it.
fn cells() -> Vec<String> {
    let types = TYPE_CONTEXTS.iter().flat_map(|context| {
        BRACKETS
            .iter()
            .map(move |bracket| context.replace(HOLE, &format!("struct{HOLE}{bracket}")))
    });
    let runs: Vec<String> = types
        .chain(OTHER_RUNS.iter().map(|run| run.to_string()))
        .collect();
    runs.iter()
        .flat_map(|run| GAPS.iter().map(move |gap| run.replace(HOLE, gap)))
        .map(|body| format!("module M =\n    {body}\n    let after = 1\n"))
        .collect()
}

/// The shapes that have panicked, pinned by spelling so that they outlast any
/// narrowing of the grid.
#[test]
fn the_known_broken_run_witnesses_parse() {
    let mut census = Census::default();
    for src in [
        // `parse_anon_recd_type`: the `OBLOCKSEP` before the `{|`. The first
        // was found by `parser_panic_sweep`'s fresh-seed walk (F# 4.6).
        "staticmutable:>struct\n{|-\n",
        "(x : struct\n {| F : int |})\n",
        // `parse_new_ctor_at`: the `OBLOCKEND` before the `new`, and the
        // `OBLOCKSEP` before the self-identifier.
        "type T =\n  val x : int\n  internal\n new() = { x = 0 }\n",
        "type T =\n  val x : int\n  new(a) as\n  self = { x = a }\n",
        // `parse_interp_fill`: the `OBLOCKSEP` before the `:`, and before the
        // format name.
        "$\"{1\n   :N2}\"\n",
        "$\"{1:\n   N2}\"\n",
    ] {
        probe(src, &mut census);
    }
    assert_no_failures("known broken-run witnesses", &census);
}

#[test]
fn every_gap_in_a_token_run_parses_without_panicking() {
    let mut census = Census::default();
    for cell in cells() {
        probe(&cell, &mut census);
    }
    assert_no_failures("token-run gaps", &census);
}

#[test]
fn every_gap_in_a_token_run_gets_fcs_verdict() {
    let cells = cells();
    let graded = par_map(cells.len(), |i| {
        catch_unwind_silent(|| assert_parse_verdicts_match(&cells[i])).map_err(|_| {
            let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
            message.lines().next().unwrap_or_default().to_owned()
        })
    });
    let failures: Vec<&String> = graded.iter().filter_map(|g| g.as_ref().err()).collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures
            .iter()
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let accepted = graded.iter().filter(|g| matches!(g, Ok(true))).count();
    assert!(
        accepted > 0 && accepted < cells.len(),
        "the grid should both accept and reject, but accepted {accepted} of {}",
        cells.len(),
    );
}
