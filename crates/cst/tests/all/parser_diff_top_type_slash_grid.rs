//! Differential test (`parser::parse` vs FCS): a `/` in a type. FCS's `typ`
//! reads one as a quotient of measures (`float<m / s>`), and so takes it
//! anywhere, and its `topType`, the type of a signature or of what a binding
//! returns (`val f : int -> int`), has none, so that `val f : int / 's` is an
//! error.
//!
//! FCS decides whether each cell parses, and what its tree is
//! ([`assert_verdicts_match_on`]).

use crate::common::{assert_verdicts_match_on, fcs_ast_batch, par_map};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Where a `topType` stands (`TYPE`), and whether the file is a signature.
const TOP_TYPE_PLACES: &[(bool, &str)] = &[
    (true, "val f : TYPE\n"),
    (true, "val f : TYPE = 1\n"),
    (true, "val f<'a> : TYPE when 'a : null\n"),
    (true, "type T =\n    abstract M : TYPE\n"),
    (true, "type T =\n    abstract P : TYPE with get, set\n"),
    (true, "type T =\n    member M : TYPE\n"),
    (true, "type T =\n    static member M : TYPE\n"),
    (true, "type T =\n    new : TYPE\n"),
    (true, "type T = delegate of TYPE\n"),
    (true, "val f : 'T when 'T : (member M : TYPE)\n"),
    (false, "let f x : TYPE = 1\n"),
    (false, "let f x =\n    let g y : TYPE = 1\n    g\n"),
    (false, "let rec f x : TYPE = 1\nand g x : TYPE = 1\n"),
    (false, "type T() =\n    let f x : TYPE = 1\n"),
    (false, "type T() =\n    member _.M x : TYPE = 1\n"),
    (false, "type T() =\n    member _.P with get () : TYPE = 1\n"),
    (false, "type T =\n    abstract M : TYPE\n"),
    (false, "type T =\n    abstract P : TYPE with get, set\n"),
    (false, "type T = delegate of TYPE\n"),
    (false, "let x = { new A() with member _.M y : TYPE = 1 }\n"),
    (false, "let f (x: 'T when 'T : (member M : TYPE)) = x\n"),
    (false, "let f (x: 'T when 'T : (new : TYPE)) = x\n"),
    (
        false,
        "let f (x: 'T when (^T or ^U) : (static member M : TYPE)) = x\n",
    ),
    (false, "type T<'T when 'T : (member M : TYPE)> = A\n"),
    (false, "let inline f x = ((^T : (member M : TYPE) x))\n"),
];

/// Where a `typ` stands.
const TYPE_PLACES: &[(bool, &str)] = &[
    (true, "type T = { A : TYPE }\n"),
    (true, "type T = | A of TYPE\n"),
    (true, "type T = TYPE\n"),
    (true, "val f : g<TYPE>\n"),
    (true, "val f : (TYPE)\n"),
    (true, "val f : x:(TYPE) -> int\n"),
    (true, "val f : g<TYPE> -> int\n"),
    (false, "let f (x : TYPE) = 1\n"),
    (false, "let x = (y : TYPE)\n"),
    (false, "let x = y :> TYPE\n"),
    (false, "let x = g<TYPE>\n"),
    (false, "let x : g<TYPE> = 1\n"),
    (false, "let x = 1.0<TYPE>\n"),
    (false, "type T = { A : TYPE }\n"),
    (false, "type T = | A of TYPE\n"),
    (false, "type T = TYPE\n"),
    (false, "type T() =\n    member val P : TYPE = 1\n"),
    (false, "let f (x: 'T when 'T :> TYPE) = x\n"),
    (false, "let f (x: 'T when 'T : delegate<TYPE, int>) = x\n"),
];

/// The types, `HEAD` being one of [`HEADS`]: after an arrow, a label or a `*`,
/// and inside brackets, where a `typ` starts afresh.
const TYPES: &[&str] = &[
    "HEAD",
    "int -> HEAD",
    "a:int -> HEAD",
    "HEAD -> int",
    "int * HEAD",
    "a:int * HEAD",
    "int * int -> HEAD",
    "(HEAD)",
    "float<HEAD>",
    "float<HEAD> -> int",
    "a:float<HEAD> -> int",
    "(a:int -> HEAD)",
];

/// A `/` at the start of a type, after one, between two and alone, and the
/// same with `*`.
const HEADS: &[&str] = &[
    "/ 's",
    "/s",
    "/ 2",
    "* 's",
    "m / s",
    "m/s",
    "m / s / t",
    "m * n / s",
    "m / s * n",
    "m^2 / s",
    "1 / s",
    "int / 's",
    "int * 's",
    "a:int / 's",
    "a:int * 's",
    "/ a:int",
    "?a:int / 's",
    "int list / 's",
    "'s",
    "/",
    "*",
    "int /",
    "int *",
    "int (* c *) / 's",
    "",
];

/// Whether FCS accepts `source`, or the first line of how we differ from it.
fn grade(signature: bool, source: &str) -> Result<bool, String> {
    let suffix = if signature { ".fsi" } else { ".fs" };
    let mut tmp = tempfile::NamedTempFile::with_suffix(suffix).expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let parse = if signature {
        borzoi_cst::parser::parse_sig(source)
    } else {
        borzoi_cst::parser::parse(source)
    };
    catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).map_err(|_| {
        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
        assert!(
            message.contains("parse-verdict divergence for")
                || message.contains("AST divergence for source"),
            "{source:?} panicked outside the differential: {message}"
        );
        message.lines().next().unwrap_or_default().to_owned()
    })
}

fn assert_cells_match(places: &[(bool, &str)]) {
    let mut cells = Vec::new();
    for &(signature, place) in places {
        for ty in TYPES {
            for head in HEADS {
                let source = place.replace("TYPE", &ty.replace("HEAD", head));
                cells.push((signature, format!("module M\n{source}")));
            }
        }
    }
    let graded = par_map(cells.len(), |i| grade(cells[i].0, &cells[i].1));
    let failures: Vec<&str> = graded
        .iter()
        .filter_map(|g| g.as_ref().err())
        .map(String::as_str)
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cells differ from FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    let accepted = graded.iter().filter(|g| matches!(g, Ok(true))).count();
    assert!(
        accepted > 0 && accepted < cells.len(),
        "FCS accepts {accepted} of {} cells",
        cells.len(),
    );
}

#[test]
fn a_signatures_type_has_no_slash() {
    assert_cells_match(TOP_TYPE_PLACES);
}

#[test]
fn a_slash_divides_measures_in_every_other_type() {
    assert_cells_match(TYPE_PLACES);
}
