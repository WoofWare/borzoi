//! Differential test (`parser::parse` vs FCS): every operator name, in every
//! place where F# takes a name in parentheses, with trivia inside the
//! parentheses.
//!
//! FCS writes such a name `opName: LPAREN operatorName rparen`. [`NAMES`] has
//! at least one spelling for each token `operatorName` lists, and near misses
//! that it doesn't list. [`IMPL_PLACES`] and [`SIG_PLACES`] have a template for
//! each production that takes an `opName`: through `identExpr` and `identOrOp`
//! (values, segments after a dot), `pathOp` (patterns, binding and member
//! heads) and `nameop` (`val`, abstract members). Three places are left out: an
//! anonymous record's field, and the two whose operator names we reject, a
//! union or enum case and an optional argument (`?name`), which
//! [`a_case_named_by_an_operator_is_our_error`] and
//! [`an_optional_argument_named_by_an_operator_is_our_error`] pin.
//!
//! FCS decides whether each cell parses, and what its tree is
//! ([`assert_verdicts_match_on`]).

use crate::common::{assert_verdicts_match_on, fcs_ast_batch, fcs_parse_had_errors, par_map};
use borzoi_cst::parser::{Parse, parse, parse_sig};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};

/// Operator names, by the token FCS's `operatorName` takes, then names it
/// doesn't take. Left out, because they are known to differ and have tests of
/// their own: `or` (`docs/fcs-divergences.md`) and the prefix shapes that F#
/// lexes but refuses to define (#1639).
const NAMES: &[&str] = &[
    "!", "~~~", "~-", "!!", // PREFIX_OP
    "**", "**+", // INFIX_STAR_STAR_OP
    "<=", "<>", "|>", "!=", ">>", ".=", // INFIX_COMPARE_OP
    "@", "^", "^^^", "@@",  // INFIX_AT_HAT_OP
    "|||", // INFIX_BAR_OP
    "&&&", // INFIX_AMP_OP
    "+", "+.", "?+", // PLUS_MINUS_OP
    "mod", "/", "*.", ".*", // INFIX_STAR_DIV_MOD_OP
    "$", "&", "-", "*", "=", "<", ">", "?", "&&", "||", ":=", // a token each
    ".[]", ".()", ".()<-", ".[,]", // FUNKY_OPERATOR_NAME
    "%", "%%", // PERCENT_OP
    "..", ".. ..", // DOT_DOT
    "<@ @>", "<@@ @@>", // LQUOTE RQUOTE
    "|A|_|", "|A|", "|A|B|", // active-pattern names
    // Words that were operators in OCaml and are identifiers in F#.
    "land", "lsl", "asr", // Keywords and symbols that name nothing.
    "and", "not", "in", "::", "..^", "|", "??", "->", ":?", "``mod``", "mod mod",
];

/// Where an implementation file takes an operator name. `OP` is the name with
/// its parentheses.
const IMPL_PLACES: &[&str] = &[
    // `identExpr`, and `atomicExprQualification`'s `identOrOp`.
    "let x = OP\n",
    "let x = OP 1 2\n",
    "let x = f OP 1\n",
    "let x = fOP\n",
    "let x = (OP)\n",
    "let x = [ OP; OP ]\n",
    "let x = M.OP\n",
    "let x = M.OP 1 2\n",
    "let x = (f y).OP\n",
    "let x = OP.GetType\n",
    "let x = global.M.OP\n",
    "let x = _.OP\n",
    "let x = nameof OP\n",
    "let x = nameofOP\n",
    "let x = nameof M.OP\n",
    "let x = nameof(OP)\n",
    "let x = f ?OP\n",
    "let x = f?OP\n",
    "let x = !?OP\n",
    "let x = f(1 + ?) OP\n",
    "let x = $\"{OP}\"\n",
    "let x = <@ OP @>\n",
    "let x = { OP = b }\n",
    "let x = { r with OP = b }\n",
    "let x = { M.OP = b }\n",
    // `pathOp`: binding heads and patterns.
    "let OP a b = a\n",
    "let OP = f\n",
    "let inline OP a b = a\n",
    "let private OP a b = a\n",
    "let inline private OP a b = a\n",
    "let rec OP a b = a\nand OP a b = b\n",
    "let OP<'a> (x: 'a) = x\n",
    "let OP : int -> int = f\n",
    "let x =\n    let OP a b = a\n    1\n",
    "let f OP = 1\n",
    "let f a OP b = 1\n",
    "let (OP, y) = p\n",
    "let f = fun OP -> 1\n",
    "let f = function OP -> 1\n",
    "let OP as y = f\n",
    "let mutable OP = f\n",
    "let x = match v with OP -> 1\n",
    "let x = match v with M.OP a -> 1 | OP a -> 2\n",
    "let x = match v with a.b.OP -> 1\n",
    "let x = match v with global.M.OP -> 1\n",
    "let x = seq { for OP in xs do y }\n",
    "let x = async { let! OP = y in return 1 }\n",
    // Members.
    "type T() =\n    member _.OP a = a\n",
    "type T() =\n    member x.OP = 1\n",
    "type T() =\n    member x.OP with get () = 1\n",
    "type T() =\n    static member OP (a, b) = a\n",
    "type T() =\n    static member inline OP (a, b) = a\n",
    "type T() =\n    static member private OP (a, b) = a\n",
    "type T() =\n    let OP a b = a\n",
    "type T() =\n    override x.OP a = a\n",
    "type System.String with\n    static member OP (a, b) = a\n",
    "let x = { new I with member _.OP a = a }\n",
    // `nameop`.
    "type T =\n    abstract OP : int -> int\n",
    "type T =\n    abstract member OP : int -> int\n",
    "type T =\n    abstract OP : int with get, set\n",
    "type T =\n    static abstract OP : T * T -> T\n",
    "let inline f (x: ^T) = ((^T) : (static member OP : ^T * ^T -> ^T) (x, x))\n",
    "let inline f (x: ^T when ^T : (static member OP : ^T * ^T -> ^T)) = x\n",
    // Places that take only an identifier.
    "type T = { OP : int }\n",
    "module OP = begin end\n",
    "type OP = int\n",
    "let f (a: OP) = 1\n",
    "exception OP\n",
];

/// Where a signature file takes an operator name.
const SIG_PLACES: &[&str] = &[
    "val OP : int -> int\n",
    "val inline OP : int -> int\n",
    "val private OP : int -> int\n",
    "val OP<'a> : 'a -> 'a\n",
    "type T =\n    member OP : int -> int\n",
    "type T =\n    static member OP : T * T -> T\n",
    "type T =\n    static member inline OP : T * T -> T\n",
    "type T =\n    abstract OP : int -> int\n",
    "val inline f : x: ^T -> ^T when ^T : (static member OP : ^T * ^T -> ^T)\n",
    "type T = { OP : int }\n",
];

/// What stands before and after the operator inside its parentheses. A line
/// break is followed by enough columns to be inside every place's context.
const INSIDE: &[(&str, &str)] = &[
    ("", ""),
    (" ", " "),
    ("", " "),
    (" ", ""),
    ("(* c *)", " (* c *) "),
    (" (* c *) ", " "),
    (" ", "(* c *)"),
    ("\n                                        ", " "),
    (" ", "\n                                        "),
    (" // c\n                                        ", " "),
];

/// The names graded with every [`INSIDE`]: those that the trivia around them
/// can change (`&` names an operator only when the `)` touches it, `*` makes a
/// comment, and the last three are several tokens), `mod`, and a plain
/// operator beside them. The others are graded alone and between spaces.
const WIDE_NAMES: &[&str] = &["+", "&", "*", "mod", ".. ..", "|A|_|", "mod mod"];

fn fcs_json(suffix: &str, source: &str) -> String {
    let mut tmp = tempfile::NamedTempFile::with_suffix(suffix).expect("create tempfile");
    std::io::Write::write_all(&mut tmp, source.as_bytes()).expect("write source");
    fcs_ast_batch(tmp.path())
}

fn our_parse(suffix: &str, source: &str) -> Parse {
    if suffix == ".fsi" {
        parse_sig(source)
    } else {
        parse(source)
    }
}

/// `place` with `name` in it, `before` and `after` inside the parentheses.
fn cell(place: &str, (before, after): (&str, &str), name: &str) -> String {
    let named = place.replace("OP", &format!("({before}{name}{after})"));
    format!("module M\n{named}")
}

/// Whether FCS accepts `source`, or how we differ from it.
fn grade(suffix: &str, source: &str) -> Result<bool, String> {
    let json = fcs_json(suffix, source);
    let parse = our_parse(suffix, source);
    catch_unwind_silent(|| assert_verdicts_match_on(source, &json, &parse)).map_err(|_| {
        let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
        message.lines().next().unwrap_or_default().to_owned()
    })
}

fn sweep(suffix: &str, places: &[&str]) {
    let mut cells = Vec::new();
    for name in NAMES {
        let inside = if WIDE_NAMES.contains(name) {
            INSIDE
        } else {
            &INSIDE[..2]
        };
        for &around in inside {
            for place in places {
                cells.push(cell(place, around, name));
            }
        }
    }
    let graded = par_map(cells.len(), |i| grade(suffix, &cells[i]));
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
    // All-accept or all-reject would pass every cell while testing nothing
    // about the other verdict.
    let accepted = graded.iter().filter(|g| matches!(g, Ok(true))).count();
    assert!(
        accepted > 0 && accepted < cells.len(),
        "FCS accepts {accepted} of {} cells",
        cells.len(),
    );
}

#[test]
fn operator_names_in_an_implementation_file() {
    sweep(".fs", IMPL_PLACES);
}

#[test]
fn operator_names_in_a_signature_file() {
    sweep(".fsi", SIG_PLACES);
}

/// `mod` and `/./` are one token to FCS's grammar (`INFIX_STAR_DIV_MOD_OP`)
/// and equally long, so the one in place of the other changes nothing but the
/// text: neither our tree nor where our errors are, in a whole declaration or
/// in one cut short at any token's end.
#[test]
fn mod_reads_as_a_slash_operator_does() {
    let shape = |suffix: &str, source: &str| {
        let parse = our_parse(suffix, source);
        let errors: Vec<_> = parse.errors.iter().map(|e| e.span.clone()).collect();
        // `{:#?}` is the whole tree: `{:?}` is only the root's kind and range.
        let tree = format!("{:#?}", parse.root);
        (tree.replace("/./", "mod"), errors)
    };
    let mut compared = 0;
    for (suffix, places) in [(".fs", IMPL_PLACES), (".fsi", SIG_PLACES)] {
        for place in places {
            for &around in INSIDE {
                let with_mod = cell(place, around, "mod");
                let with_slash = cell(place, around, "/./");
                assert_eq!(with_mod.len(), with_slash.len());
                for (_, span) in borzoi_cst::lexer::lex(&with_slash) {
                    for after in ["", "\nlet after = 1\n"] {
                        let cut = |s: &str| format!("{}{after}", &s[..span.end]);
                        assert_eq!(
                            shape(suffix, &cut(&with_mod)),
                            shape(suffix, &cut(&with_slash)),
                            "{:?}",
                            cut(&with_mod),
                        );
                        compared += 1;
                    }
                }
            }
        }
    }
    assert!(compared > 1000, "only {compared} pairs compared");
}

/// Each of `places` is valid F# with each of a few operator names in it, and
/// we report an error.
fn assert_our_error(places: &[(&str, &str)]) {
    for &(suffix, place) in places {
        for name in ["+", "*", "mod", "..", "|A|_|"] {
            let source = cell(place, ("", ""), name);
            assert!(
                !fcs_parse_had_errors(&fcs_json(suffix, &source)),
                "FCS accepts {source:?}"
            );
            assert!(
                !our_parse(suffix, &source).errors.is_empty(),
                "we reject {source:?}"
            );
        }
    }
}

/// FCS's `unionCaseName: nameop` takes any operator name for a union or enum
/// case, and we take only `( :: )` and `([])` (`docs/fcs-divergences.md`).
/// Pinned so that closing the gap is seen.
#[test]
fn a_case_named_by_an_operator_is_our_error() {
    assert_our_error(&[
        (".fs", "type U =\n    | OP of int\n    | B\n"),
        (".fs", "type U =\n    | A\n    | OP\n"),
        (".fs", "type E =\n    | OP = 1\n"),
        (".fs", "type U = OP : int\n"),
        (".fsi", "type U =\n    | OP of int\n"),
    ]);
}

/// FCS's `QMARK nameop` takes any operator name for a caller's optional
/// argument, and we take only an identifier (`docs/fcs-divergences.md`).
/// Pinned so that closing the gap is seen.
#[test]
fn an_optional_argument_named_by_an_operator_is_our_error() {
    assert_our_error(&[
        (".fs", "let x = f(?OP = 1)\n"),
        (".fs", "let x = f(a, ?OP = 1)\n"),
        (".fs", "let x = f(? OP)\n"),
        (".fs", "let x = f(?OP.M)\n"),
        (".fs", "let x = ?OP\n"),
        (".fs", "let x = 1 + ?OP\n"),
    ]);
}
