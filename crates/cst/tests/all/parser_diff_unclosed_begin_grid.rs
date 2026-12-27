//! Differential test (`parser::parse` vs FCS): a `begin` with no `end`,
//! generated as a grid of what the `begin` holds × what follows it × what
//! precedes it.
//!
//! FCS's grammar recovers an unclosed `begin` with `BEGIN typedSequentialExpr
//! recover` (`pars.fsy`), reporting "Unmatched 'begin'" at the keyword and
//! keeping the body as `FromParseError(body)`, whose range is the body's
//! alone (`exprFromParseError`). Both parsers reject every cell, so each is
//! graded by the recovery relation (`common::recovery`): no cell may diverge,
//! and a cell [`Claim::Exact`] holds must have a whole recovered tree equal to
//! FCS's (`exact`). Each cell's verdict is pinned in
//! `tests/manifests/unclosed_begin_grid.txt`, so a change that damages or
//! drops more of a cell still moves a line.

use std::io::Write as _;

use borzoi_cst::parser::parse;
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};
use tempfile::NamedTempFile;

use crate::common::corpus_manifest::manifest_path;
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::recovery::{
    Damage, Relation, Unit, Verdict, fcs_error_spans, fcs_units, grade, grade_units,
    key_unclosed_begins_at_the_begin, our_units,
};
use crate::common::{fcs_ast_batch, fcs_parse_had_errors};

/// The hole a template's part fills.
const HOLE: &str = "@";

/// What the `begin` holds: a name, an application, a sequence (after `;` and
/// after a new line on the body's column), and keyword expressions (`yield`
/// with and without an operand, `lazy`).
const BODIES: &[&str] = &[
    "x",
    "f x",
    "a; b",
    "a\n      b",
    "yield",
    "yield 1",
    "lazy x",
];

/// What follows the body: the end of the file (bare, after a new line, after
/// trailing trivia), and a following declaration (directly, and after a
/// comment line).
const TRAILERS: &[&str] = &[
    "",
    "\n",
    "  \n// c\n",
    " (* c *)",
    "\nlet after = 1\n",
    "\n// c\nlet after = 1\n",
];

/// What a cell is held to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// The whole recovered tree equals FCS's.
    Exact,
    /// The recovery relation holds (`exact` or `outside-damage`).
    Relation,
}

/// What precedes the `begin`: nothing in the anonymous module and in a named
/// one, both held [`Claim::Exact`]; and a stray `member` line, after which
/// FCS keeps nothing more of the file, so our `begin` declaration starts
/// beyond FCS's reach. It is exempt there only on the module's offside line,
/// which its `begin` is on and its body is not: held to the relation.
const CONTAINERS: &[(&str, Claim)] = &[
    ("@", Claim::Exact),
    ("module M\n@", Claim::Exact),
    ("member\n@", Claim::Relation),
];

/// Every cell: `begin <body><trailer>` in each container, with what it is
/// held to.
fn cells() -> Vec<(String, Claim)> {
    let mut out = Vec::new();
    for &(container, claim) in CONTAINERS {
        for body in BODIES {
            for trailer in TRAILERS {
                let source = container.replace(HOLE, &format!("begin {body}{trailer}"));
                let claim = if not_claimed(body, trailer) {
                    Claim::Relation
                } else {
                    claim
                };
                out.push((source, claim));
            }
        }
    }
    out
}

/// The cells whose recovered tree is not claimed to equal FCS's: an
/// operand-less `yield` with a `let` on the next line, at the `begin`'s own
/// column. Our parser reads the `let` as the `yield`'s operand, and FCS gives
/// the `yield` none (`ArbitraryAfterError`). An unclosed `(` does the same
/// (`(yield⏎let after = 1`), so the defect is in the operand-less `yield`, not
/// the `begin` (#1408). The relation must still hold there.
fn not_claimed(body: &str, trailer: &str) -> bool {
    body == "yield" && trailer.contains("let ")
}

/// Grade one cell: both parsers must reject it, and the recovery relation is
/// graded. A verdict divergence panics, and so does a cell whose trees are
/// equal but whose units are keyed differently
/// ([`keys_agree_where_trees_do`]).
fn grade_cell(source: &str) -> Verdict {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let ours = parse(source);
    assert!(fcs_parse_had_errors(&json), "FCS accepts {source:?}");
    assert!(!ours.errors.is_empty(), "we accept {source:?}");
    keys_agree_where_trees_do(&ours, &json, source);
    grade(&ours, &Default::default(), &json, source)
}

/// Where our recovered tree of `source` equals FCS's and a declaration opens
/// with an unclosed `begin` whose key is reconciled (FCS's record claims the
/// `begin`, [`key_unclosed_begins_at_the_begin`], or `range_audit` claims its
/// body's start, [`Unit::unclosed_begin`]), every unit is keyed as FCS's is (its
/// kind, its enclosing modules and where it starts), as [`grade`] keys them.
/// The verdict alone cannot show this: a unit both sides damage is not
/// compared, so two keys for one declaration can hide behind the damage.
/// Returns whether the keys were checked.
fn keys_agree_where_trees_do(ours: &borzoi_cst::parser::Parse, json: &str, source: &str) -> bool {
    let mut units = our_units(ours);
    let mut fcs = fcs_units(json, source);
    let reconciled_by_main = units.iter().any(|u| u.unclosed_begin.is_some());
    let claimed = key_unclosed_begins_at_the_begin(&mut fcs, &mut units, json, source, ours);
    if !reconciled_by_main && claimed.is_empty() {
        return false;
    }
    let tree = catch_unwind_silent(|| normalise_parse(ours)).ok();
    if tree.is_none() || tree != catch_unwind_silent(|| normalise_fcs_dump(json)).ok() {
        return false;
    }
    let keys =
        |units: &[Unit]| -> Vec<String> { units.iter().map(|u| u.key.to_string()).collect() };
    let (ours, fcs) = (keys(&units), keys(&fcs));
    assert!(
        ours == fcs,
        "the trees of {source:?} are equal but their units are keyed differently: \
         ours {ours:?}, FCS's {fcs:?}",
    );
    true
}

/// The bodies an unclosed `begin` is graded with in
/// [`unclosed_begin_keys_agree_where_trees_do`]: one spelling for each kind of
/// token an expression can start with (`raw_starts_expr` in the parser's
/// `classify.rs`: names, `global`, a typar, the keyword strings, quotations,
/// braces, `struct`, brackets, `(*)`, parentheses, `begin`, each kind of
/// interpolated string, each kind of literal, `null`, `base`, the prefix and
/// minus-level operators, `?`), each keyword that starts an expression, with
/// and without what it needs next, and the compound shapes the body of a
/// `begin` can take (an application, a qualification, an infix, a tuple, a
/// sequence, a type test or annotation, an assignment, a range, an unfinished
/// application or infix), each also on the line after the `begin`.
const CLASS_BODIES: &[&str] = &[
    "x",
    "``x y``",
    "global.x",
    "'T",
    "__LINE__",
    "<@ 1 @>",
    "<@@ 1 @@>",
    "{ 1 }",
    "{| A = 1 |}",
    "struct (1, 2)",
    "[1]",
    "[|1|]",
    "(*)",
    "(1)",
    "begin 1 end",
    "$\"a\"",
    "$\"a{1}\"",
    "$\"\"\"a\"\"\"",
    "$@\"a\"",
    "1",
    "1L",
    "0x1",
    "1.0",
    "1.0f",
    "'c'",
    "\"s\"",
    "@\"s\"",
    "\"\"\"s\"\"\"",
    "1M",
    "1I",
    "true",
    "null",
    "base.X",
    "!x",
    "~~~x",
    "?x",
    "-x",
    "+x",
    "%x",
    "%%x",
    "&x",
    "&&x",
    "fun x -> x",
    "fun",
    "fun x",
    "fun x ->",
    "function _ -> 1",
    "function",
    "if a then b",
    "if a",
    "if",
    "if a then",
    "match a with _ -> 1",
    "match a",
    "match",
    "match a with",
    "let x = 1 in x",
    "let x = 1",
    "let",
    "let x =",
    "lazy x",
    "lazy",
    "assert x",
    "upcast x",
    "downcast x",
    "try a with _ -> 1",
    "try a finally b",
    "try",
    "try a",
    "while a do b",
    "while",
    "while a do",
    "for i in 1..2 do ()",
    "for",
    "for x in xs -> x",
    "do x",
    "do",
    "new T()",
    "new",
    "yield",
    "yield 1",
    "yield!",
    "yield! x",
    "return",
    "return 1",
    "return!",
    "return! x",
    "use x = 1 in x",
    "fixed x",
    "x.y",
    "x.[0]",
    "f x",
    "a; b",
    "a + b",
    "a, b",
    "x : int",
    "x :> obj",
    "x :?> int",
    "x :? int",
    "-1",
    "a <- b",
    "a := b",
    "_.Foo",
    "id<int>",
    "x |> f",
    "..1",
    "1..2",
    "?x..y",
    "x.",
    "f (",
    "a +",
    "?x.y",
    "?x 1",
    "(?x)",
    "x ?y",
    "begin x",
    "begin ?x",
    "-?x",
    "[",
    "[|",
    "{",
    "(",
    "a;",
    "a,",
    "x :",
    "<@",
    "struct",
    "f x y (",
];

/// Bodies whose recovered tree must equal FCS's, so that the key check in
/// [`unclosed_begin_keys_agree_where_trees_do`] is made for them and the
/// check cannot pass by checking nothing: every body of the grid, and each
/// operand-less keyword of the operand-less-keyword grid's `begin` context
/// with and without its operand.
const KEYS_MUST_BE_CHECKED: &[&str] = &[
    "x",
    "f x",
    "a; b",
    "yield",
    "yield 1",
    "lazy x",
    "yield!",
    "yield! x",
    "return",
    "return 1",
    "return!",
    "return! x",
];

/// What a body opens with before one of [`CLASS_BODIES`], so that the class
/// body sits inside a larger one (a sequence, a keyword's operand, an
/// argument) and its own recovery, if any, is nested in it.
const BODY_PREFIXES: &[&str] = &["x; ", "yield ", "lazy ", "f "];

/// Each source [`unclosed_begin_keys_agree_where_trees_do`] grades, with
/// whether its keys must be checked: an unclosed `begin` holding each of
/// [`CLASS_BODIES`], on its line or the next, and each after each of
/// [`BODY_PREFIXES`] on its line, at the end of the file or before a
/// declaration, at the top level and under `module M`.
fn key_cells() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for container in ["@", "module M\n@"] {
        for trailer in ["", "\n", "\nlet after = 1\n"] {
            for body in CLASS_BODIES {
                let must = KEYS_MUST_BE_CHECKED.contains(body) && trailer.is_empty();
                for gap in [" ", "\n  "] {
                    let source = container.replace(HOLE, &format!("begin{gap}{body}{trailer}"));
                    out.push((source, must && gap == " "));
                }
                for prefix in BODY_PREFIXES {
                    let source = container.replace(HOLE, &format!("begin {prefix}{body}{trailer}"));
                    out.push((source, false));
                }
            }
        }
    }
    out
}

/// Each of [`key_cells`]: wherever the recovered trees are equal, the units
/// are keyed alike. A cell whose tree differs from FCS's (FCS's own recovery
/// of an unfinished `fun` or `match` builds a tree of its own, #1417) is not
/// checked.
#[test]
fn unclosed_begin_keys_agree_where_trees_do() {
    let mut failures = Vec::new();
    let mut unchecked = Vec::new();
    for (source, must) in key_cells() {
        let checked = catch_unwind_silent(|| {
            let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
            tmp.write_all(source.as_bytes()).expect("write source");
            let json = fcs_ast_batch(tmp.path());
            keys_agree_where_trees_do(&parse(&source), &json, &source)
        });
        match checked {
            Ok(true) => {}
            Ok(false) if must => unchecked.push(format!("{source:?}")),
            Ok(false) => {}
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                failures.push(message.lines().next().unwrap_or_default().to_owned());
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        unchecked.is_empty(),
        "these trees should equal FCS's, so that their keys are checked:\n{}",
        unchecked.join("\n"),
    );
}

/// Every cell through [`grade_cell`]: no cell may diverge, each
/// [`Claim::Exact`] cell must be `exact`, and each verdict is pinned.
#[test]
fn diff_unclosed_begin_grid() {
    let cells = cells();
    let mut failures = Vec::new();
    let mut pinned = Vec::new();
    for (source, claim) in &cells {
        let source = source.as_str();
        match catch_unwind_silent(|| grade_cell(source)) {
            Ok(verdict) => {
                let agrees = match verdict.relation {
                    Relation::Exact => true,
                    Relation::OutsideDamage => *claim == Claim::Relation,
                    Relation::Divergent => false,
                };
                if !agrees {
                    failures.push(format!(
                        "{source:?}: {} {}",
                        verdict.token(),
                        verdict.first_divergence.as_deref().unwrap_or(""),
                    ));
                }
                pinned.push((format!("{source:?}"), verdict.token()));
            }
            Err(_) => {
                let message = take_silenced_panic().map_or_else(String::new, |p| p.message);
                let first_line = message.lines().next().unwrap_or_default().to_owned();
                failures.push(first_line);
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} unclosed `begin` cells disagree with FCS:\n{}",
        failures.len(),
        cells.len(),
        failures.join("\n"),
    );
    let manifest = Manifest::from_keyed(pinned).expect("one line per cell");
    check(
        &manifest_path("unclosed_begin_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             parser_diff_unclosed_begin_grid::"
        ),
    );
}

/// Declarations FCS rejects, each put before an unclosed `begin` by
/// [`an_earlier_error_does_not_split_an_unclosed_begin`]: a union case
/// undented under a type (the type the `begin` then follows), a `let` and a
/// `type` with nothing after their `=`, an unfinished infix, a stray `)`, an
/// attribute with nothing after it, a nested module whose `let` is
/// unfinished, a `let … in` with no body, and an unclosed `(`, into whose
/// pattern FCS reads the `begin`.
const EARLIER_ERRORS: &[&str] = &[
    "type U =\n  | A\n  type T = int\n",
    "let x =\n",
    "type =\n",
    "let x = 1 +\n",
    "x )\n",
    "[<A>]\n",
    "module M =\n  let y =\n",
    "let a = 1 in\n",
    "let f (a = 1\n",
];

/// FCS's record of `source` and our parse of it.
fn both(source: &str) -> (String, borzoi_cst::parser::Parse) {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    (fcs_ast_batch(tmp.path()), parse(source))
}

/// What one cell of the key's grids must do, written down by hand (from the
/// lists below and the shape of the cell), never read off the rule.
#[derive(Clone, Copy)]
enum Expect {
    /// The `begin` at this offset is claimed, and no unit from it on is
    /// reported.
    Claimed(usize),
    /// No `begin` is claimed, and the verdict is the one the relation gives
    /// without the key.
    Declined,
    /// The grid does not say whether the `begin` is claimed, for this reason:
    /// claimed or not, [`check_begin_key`] holds of what the key does.
    Either(&'static str),
}

/// `source` graded with the unclosed-`begin` key and without it
/// ([`grade_units`]), held to `expect`. Where no `begin` is claimed the two
/// verdicts, offenders included, must be the same, so the key changes nothing
/// it does not claim; where one is, no unit from that `begin` on may be
/// reported, so a claimed declaration is not split. Returns the verdict with
/// the key, or how it failed.
fn check_begin_key(source: &str, expect: Expect) -> Result<Verdict, String> {
    let (json, ours) = both(source);
    let mut fcs = fcs_units(&json, source);
    let mut units = our_units(&ours);
    let claimed = key_unclosed_begins_at_the_begin(&mut fcs, &mut units, &json, source, &ours);
    let with = grade(&ours, &Default::default(), &json, source);
    match (expect, claimed.first()) {
        (Expect::Claimed(begin), _) if !claimed.contains(&begin) => {
            return Err(format!(
                "{source:?}: the `begin` at {begin} must be claimed, but the key claims \
                 {claimed:?}"
            ));
        }
        (Expect::Declined, Some(_)) => {
            return Err(format!(
                "{source:?}: no `begin` may be claimed, but the key claims {claimed:?}"
            ));
        }
        _ => {}
    }
    let Some(&first) = claimed.first() else {
        let without = grade_units(
            &ours,
            &Default::default(),
            &json,
            source,
            our_units(&ours),
            false,
        );
        return if with.token_with_offenders() == without.token_with_offenders() {
            Ok(with)
        } else {
            Err(format!(
                "{source:?}: no `begin` claimed, but {} where the relation without the key \
                 gives {}",
                with.token_with_offenders(),
                without.token_with_offenders(),
            ))
        };
    };
    let offenders: Vec<String> = with
        .offenders
        .iter()
        .filter(|k| k.start >= first)
        .map(|k| k.to_string())
        .collect();
    if offenders.is_empty() {
        Ok(with)
    } else {
        Err(format!(
            "{source:?}: claims the `begin` at {first}, but reports {offenders:?}: {}",
            with.first_divergence.as_deref().unwrap_or(""),
        ))
    }
}

/// Of [`EARLIER_ERRORS`], those whose recovery takes the `begin` after them
/// with it, so that FCS reports no unmatched `begin` and there is nothing to
/// claim: a stray `)`, from which FCS's recovery skips to the end of the
/// file, and an unclosed `(`, into whose pattern FCS reads the `begin`.
const ERRORS_THAT_TAKE_THE_BEGIN: &[&str] = &["x )\n", "let f (a = 1\n"];

/// What the cell `{prefix}begin {body}\n` must do: claimed where `body` is
/// one of [`MUST_BE_CLAIMED`] or [`UNFINISHED_MUST_BE_CLAIMED`], declined
/// where it is one of [`MUST_DECLINE`] or the prefix is one of
/// [`ERRORS_THAT_TAKE_THE_BEGIN`], and otherwise for the reason
/// [`EITHER`] gives.
fn expect_for(prefix: &str, body: &str) -> Expect {
    if ERRORS_THAT_TAKE_THE_BEGIN.contains(&prefix) || MUST_DECLINE.iter().any(|(b, _)| *b == body)
    {
        Expect::Declined
    } else if MUST_BE_CLAIMED.contains(&body) || UNFINISHED_MUST_BE_CLAIMED.contains(&body) {
        Expect::Claimed(prefix.len())
    } else {
        let (_, reason) = EITHER
            .iter()
            .find(|(b, _)| *b == body)
            .unwrap_or_else(|| panic!("{body:?} is in no list of what the key must do"));
        Expect::Either(reason)
    }
}

/// Every body of [`CLASS_BODIES`] is in exactly one of [`MUST_BE_CLAIMED`],
/// [`UNFINISHED_MUST_BE_CLAIMED`], [`MUST_DECLINE`] and [`EITHER`], and each
/// of those lists only bodies of the grid, so every cell's expectation is
/// written down.
#[test]
fn every_body_has_a_written_expectation() {
    let lists: [Vec<&str>; 4] = [
        MUST_BE_CLAIMED.to_vec(),
        UNFINISHED_MUST_BE_CLAIMED.to_vec(),
        MUST_DECLINE.iter().map(|(b, _)| *b).collect(),
        EITHER.iter().map(|(b, _)| *b).collect(),
    ];
    for body in CLASS_BODIES {
        let homes = lists.iter().filter(|l| l.contains(body)).count();
        assert_eq!(
            homes, 1,
            "{body:?} is in {homes} lists of what the key must do"
        );
    }
    for body in lists.iter().flatten() {
        assert!(
            CLASS_BODIES.contains(body),
            "{body:?} is not a body of the grid"
        );
    }
    for prefix in ERRORS_THAT_TAKE_THE_BEGIN {
        assert!(
            EARLIER_ERRORS.contains(prefix),
            "{prefix:?} is not an earlier error"
        );
    }
}

/// Each of [`CLASS_BODIES`] in an unclosed `begin`, alone and after each of
/// [`EARLIER_ERRORS`], held by [`check_begin_key`] to [`expect_for`]: an
/// earlier error neither splits a declaration the key claims nor makes it
/// claim one it should not. The cells whose bodies are in [`EITHER`] are
/// counted, one per body and prefix.
#[test]
fn an_earlier_error_does_not_split_an_unclosed_begin() {
    let mut failures = Vec::new();
    let mut either = 0;
    for body in CLASS_BODIES {
        for prefix in std::iter::once(&"").chain(EARLIER_ERRORS) {
            let expect = expect_for(prefix, body);
            if let Expect::Either(_) = expect {
                either += 1;
            }
            if let Err(failure) = check_begin_key(&format!("{prefix}begin {body}\n"), expect) {
                failures.push(match expect {
                    Expect::Either(reason) => format!("{failure} (no list decides it: {reason})"),
                    _ => failure,
                });
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let kept = EARLIER_ERRORS.len() + 1 - ERRORS_THAT_TAKE_THE_BEGIN.len();
    assert_eq!(
        either,
        EITHER.len() * kept,
        "the cells no list decides are those of `EITHER`'s bodies, after an error that \
         leaves the `begin`"
    );
}

/// The expression keywords that can be cut short around an unclosed `begin`,
/// for [`a_cut_short_keyword_changes_only_what_the_key_claims`].
const CUT_SHORT: &[&str] = &["match", "if", "while", "try", "fun", "lazy", "do", "not"];

/// Of [`CUT_SHORT`], those whose own recovery FCS builds a tree of when they
/// are cut short inside a `begin` (#1417), as with `fun x` and `match a` in
/// [`MUST_DECLINE`].
const RECOVERED_BY_FCS: &[&str] = &["match", "fun"];

/// What can sit between two unclosed `begin`s, or between one and its body,
/// for [`a_cut_short_keyword_changes_only_what_the_key_claims`]: a space, a
/// block comment and a line comment.
const GAPS: &[&str] = &[" ", " (* c *) ", " // c\n  "];

/// Each of [`CUT_SHORT`] (or none) before, between and after one or two
/// unclosed `begin`s, around a name, with each of [`GAPS`] between the
/// `begin`s and before the name, held by [`check_begin_key`] to what the
/// cell's shape says. One `begin` with nothing before it, before a name or a
/// keyword other than those of [`RECOVERED_BY_FCS`], is claimed. Every other
/// cell is declined: a keyword before the `begin` takes it as its operand,
/// so that keyword's recovery shares the declaration; two `begin`s nest; and
/// `fun` or `match` is recovered by FCS on its own.
#[test]
fn a_cut_short_keyword_changes_only_what_the_key_claims() {
    let mut sources = std::collections::BTreeMap::new();
    for before in std::iter::once("").chain(CUT_SHORT.iter().copied()) {
        let before_text = if before.is_empty() {
            String::new()
        } else {
            format!("{before} ")
        };
        for after in std::iter::once("").chain(CUT_SHORT.iter().copied()) {
            let after_text = if after.is_empty() {
                String::new()
            } else {
                format!("{after} ")
            };
            for gap in GAPS {
                let expect = if before.is_empty() && !RECOVERED_BY_FCS.contains(&after) {
                    Expect::Claimed(0)
                } else {
                    Expect::Declined
                };
                sources.insert(format!("{before_text}begin{gap}{after_text}x\n"), expect);
                for between in std::iter::once("").chain(CUT_SHORT.iter().copied()) {
                    let between_text = if between.is_empty() {
                        String::new()
                    } else {
                        format!("{between} ")
                    };
                    sources.insert(
                        format!("{before_text}begin{gap}{between_text}begin{gap}{after_text}x\n"),
                        Expect::Declined,
                    );
                }
            }
        }
    }
    let failures: Vec<String> = sources
        .iter()
        .filter_map(|(source, expect)| check_begin_key(source, *expect).err())
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Our declaration that opens with an unclosed `begin`, moved to where FCS
/// ranges it (the body), is reported, for each of [`MUST_BE_CLAIMED`] alone
/// and after each of [`EARLIER_ERRORS`] that leaves the `begin`: keying FCS's
/// at the `begin` does not hide a parser that starts the declaration in the
/// wrong place. Each of these bodies is a whole expression, so FCS starts its
/// declaration at the body, outside the damage, and every cell is moved.
#[test]
fn a_declaration_moved_off_its_begin_is_reported() {
    let mut failures = Vec::new();
    for body in MUST_BE_CLAIMED {
        for prefix in std::iter::once(&"")
            .chain(EARLIER_ERRORS)
            .filter(|p| !ERRORS_THAT_TAKE_THE_BEGIN.contains(p))
        {
            let source = format!("{prefix}begin {body}\n");
            let begin = prefix.len();
            let (json, ours) = both(&source);
            let mut keyed = our_units(&ours);
            let claimed = key_unclosed_begins_at_the_begin(
                &mut fcs_units(&json, &source),
                &mut keyed,
                &json,
                &source,
                &ours,
            );
            if !claimed.contains(&begin) {
                failures.push(format!("{source:?}: the `begin` is not claimed"));
                continue;
            }
            let Some(fcs_start) = fcs_units(&json, &source)
                .iter()
                .filter(|u| u.key.kind == "Expr" && u.key.start > begin)
                .map(|u| u.key.start)
                .min()
            else {
                failures.push(format!(
                    "{source:?}: FCS has no expression after the `begin`"
                ));
                continue;
            };
            let damage = Damage::new(
                &ours,
                ours.errors
                    .iter()
                    .map(|e| e.span.clone())
                    .chain(fcs_error_spans(&json, &source, &ours)),
            );
            if damage.touches(&(fcs_start..fcs_start)) {
                failures.push(format!(
                    "{source:?}: FCS's start {fcs_start} is in the damage"
                ));
                continue;
            }
            // Our declaration where FCS ranges it, and not where `range_audit`
            // or the key would put it: a parser that dropped the `begin`.
            let mut units = our_units(&ours);
            let Some(unit) = units.iter_mut().find(|u| {
                u.key.kind == "Expr" && (u.key.start == begin || u.unclosed_begin == Some(begin))
            }) else {
                failures.push(format!("{source:?}: we have no declaration at the `begin`"));
                continue;
            };
            unit.key.start = fcs_start;
            unit.unclosed_begin = None;
            let verdict = grade_units(&ours, &Default::default(), &json, &source, units, true);
            if verdict.relation != Relation::Divergent {
                failures.push(format!("{source:?}: {}", verdict.token()));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Bodies an unclosed `begin` must be keyed at, written by hand rather than
/// read off the rule: one for each kind of token that can start an
/// expression, and the compound shapes. Each is a whole expression after the
/// `begin`, so FCS reports the `begin` unmatched (FS0553) and starts its
/// recovered expression at the body, and the rule has to claim it.
const MUST_BE_CLAIMED: &[&str] = &[
    // Names.
    "x",
    "``x y``",
    "global.x",
    "base.X",
    "__LINE__",
    "'T",
    "_.Foo",
    "id<int>",
    // Literals.
    "1",
    "1L",
    "0x1",
    "1.0",
    "1.0f",
    "1M",
    "1I",
    "-1",
    "'c'",
    "\"s\"",
    "@\"s\"",
    "\"\"\"s\"\"\"",
    "true",
    "null",
    // Interpolated strings.
    "$\"a\"",
    "$\"a{1}\"",
    "$\"\"\"a\"\"\"",
    "$@\"a\"",
    // Brackets.
    "(1)",
    "(*)",
    "(?x)",
    "[1]",
    "[|1|]",
    "{ 1 }",
    "{| A = 1 |}",
    "struct (1, 2)",
    "begin 1 end",
    "<@ 1 @>",
    "<@@ 1 @@>",
    // Prefix operators.
    "-x",
    "+x",
    "!x",
    "~~~x",
    "&x",
    "&&x",
    "%x",
    "%%x",
    // Keywords that start an expression.
    "fun x -> x",
    "function _ -> 1",
    "if a then b",
    "match a with _ -> 1",
    "let x = 1 in x",
    "use x = 1 in x",
    "lazy x",
    "assert x",
    "upcast x",
    "downcast x",
    "fixed x",
    "try a with _ -> 1",
    "try a finally b",
    "while a do b",
    "for i in 1..2 do ()",
    "for x in xs -> x",
    "new T()",
    "do x",
    "yield",
    "yield 1",
    "yield! x",
    "return",
    "return 1",
    "return! x",
    // Compound shapes.
    "x.y",
    "x.[0]",
    "?x.y",
    "f x",
    "x ?y",
    "a; b",
    "a + b",
    "a, b",
    "x : int",
    "x :> obj",
    "x :?> int",
    "x :? int",
    "a <- b",
    "a := b",
    "x |> f",
    "..1",
    "1..2",
    "?x..y",
];

/// Unfinished bodies the rule must still claim: FCS reports the `begin`
/// unmatched and starts its recovered expression at the keyword or operand
/// that opens the body, where ours starts at the `begin`, so without the key
/// the relation reports a difference that is only where each parser keys the
/// declaration.
const UNFINISHED_MUST_BE_CLAIMED: &[&str] = &[
    "function",
    "if a then",
    "match a with",
    "try",
    "while a do",
    "for",
    "do",
    "new",
    "a +",
];

/// What has to survive the key in a body of [`MUST_DECLINE`], alone in its
/// `begin`.
#[derive(Clone, Copy)]
enum Survives {
    /// The trees differ, and an expression at this offset from the `begin`
    /// is reported: keying both declarations at the `begin` could hide it.
    DivergentAt(usize),
    /// The difference is in the damage, and the cell stays outside it.
    OutsideDamage,
    /// Nothing differs: the `begin` holds a second unclosed `begin`, and of
    /// two nested `begin`s neither is claimed.
    Nested,
}

/// Bodies after which the rule must claim nothing, written by hand with what
/// the relation must still report with the key:
/// - `?x` alone and applied, or in a second `begin`: the two trees range the
///   expression at the name differently;
/// - `fun`, `fun x` and `match a`, cut short: FCS's own recovery builds a
///   tree of its own (#1417);
/// - `match` and `struct` alone: FCS reports no unmatched `begin` at all;
/// - an unclosed `[`, `[|` and `<@` inside the `begin`: the bracket's
///   recovery and the `begin`'s share the declaration;
/// - a second `begin` round a name, closed by neither.
const MUST_DECLINE: &[(&str, Survives)] = &[
    ("?x", Survives::DivergentAt(7)),
    ("?x 1", Survives::DivergentAt(7)),
    ("fun", Survives::OutsideDamage),
    ("fun x", Survives::DivergentAt(6)),
    ("match a", Survives::DivergentAt(12)),
    ("match", Survives::OutsideDamage),
    ("struct", Survives::OutsideDamage),
    ("[", Survives::OutsideDamage),
    ("[|", Survives::OutsideDamage),
    ("<@", Survives::OutsideDamage),
    ("begin x", Survives::Nested),
    ("begin ?x", Survives::DivergentAt(13)),
];

/// Why the grid sets no expectation for an unfinished body.
const UNFINISHED: &str = "an unfinished body, whose start FCS's own recovery decides: the key \
                          may claim it or not, and the grid pins the verdict \
                          (unclosed_begin_grid.txt)";

/// The bodies of [`CLASS_BODIES`] in no other list, each with why the key may
/// claim it or not: neither changes the verdict, so no answer here is the
/// right one, and [`check_begin_key`] still holds of either.
const EITHER: &[(&str, &str)] = &[
    ("fun x ->", UNFINISHED),
    ("if", UNFINISHED),
    ("if a", UNFINISHED),
    ("let", UNFINISHED),
    ("let x =", UNFINISHED),
    ("let x = 1", UNFINISHED),
    ("lazy", UNFINISHED),
    ("try a", UNFINISHED),
    ("while", UNFINISHED),
    ("yield!", UNFINISHED),
    ("return!", UNFINISHED),
    ("x.", UNFINISHED),
    ("x :", UNFINISHED),
    ("a;", UNFINISHED),
    ("a,", UNFINISHED),
    ("f (", UNFINISHED),
    ("f x y (", UNFINISHED),
    ("(", UNFINISHED),
    ("{", UNFINISHED),
    (
        "-?x",
        "`?x` after a prefix operator is an error inside the body, and the declaration's \
         start is in its damage",
    ),
];

/// Each body of [`MUST_BE_CLAIMED`] and [`UNFINISHED_MUST_BE_CLAIMED`], alone
/// in an unclosed `begin`, is claimed; each of [`MUST_DECLINE`] is not, and
/// the relation with the key reports what it says must survive.
#[test]
fn each_kind_of_body_is_keyed_at_the_begin() {
    let mut failures = Vec::new();
    for body in MUST_BE_CLAIMED.iter().chain(UNFINISHED_MUST_BE_CLAIMED) {
        if let Err(failure) = check_begin_key(&format!("begin {body}\n"), Expect::Claimed(0)) {
            failures.push(failure);
        }
    }
    for (body, survives) in MUST_DECLINE {
        let source = format!("begin {body}\n");
        let with = match check_begin_key(&source, Expect::Declined) {
            Ok(with) => with,
            Err(failure) => {
                failures.push(failure);
                continue;
            }
        };
        let survived = match survives {
            Survives::DivergentAt(at) => {
                with.relation == Relation::Divergent
                    && with
                        .offenders
                        .iter()
                        .any(|k| k.kind == "Expr" && k.start == *at)
            }
            Survives::OutsideDamage => with.relation == Relation::OutsideDamage,
            Survives::Nested => with.relation == Relation::Exact,
        };
        if !survived {
            failures.push(format!(
                "{source:?}: {} does not keep what must survive",
                with.token_with_offenders()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
