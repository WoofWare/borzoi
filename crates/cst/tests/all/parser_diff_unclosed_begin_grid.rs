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

/// How [`check_begin_key`] found one source.
enum BeginKey {
    /// A `begin` was claimed, and no unit from the first claimed one on is
    /// reported.
    Claimed,
    /// None was, and the verdict is the one the relation gives without the
    /// key.
    AsWithout,
}

/// `source` graded with the unclosed-`begin` key and without it
/// ([`grade_units`]): where FCS's record claims no `begin`, the two verdicts,
/// offenders included, must be the same, so the key changes nothing it does not
/// claim; where it claims one, no unit from that `begin` on may be reported,
/// so a claimed declaration is not split. `Err` says how it failed.
fn check_begin_key(source: &str) -> Result<BeginKey, String> {
    let (json, ours) = both(source);
    let mut fcs = fcs_units(&json, source);
    let mut units = our_units(&ours);
    let claimed = key_unclosed_begins_at_the_begin(&mut fcs, &mut units, &json, source, &ours);
    let with = grade(&ours, &Default::default(), &json, source);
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
            Ok(BeginKey::AsWithout)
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
        Ok(BeginKey::Claimed)
    } else {
        Err(format!(
            "{source:?}: claims the `begin` at {first}, but reports {offenders:?}: {}",
            with.first_divergence.as_deref().unwrap_or(""),
        ))
    }
}

/// Each of [`CLASS_BODIES`] in an unclosed `begin` after each of
/// [`EARLIER_ERRORS`]: [`check_begin_key`] holds of each, so an earlier error
/// neither splits a declaration the key claims nor makes it claim one it
/// should not. Most cells are claimed.
#[test]
fn an_earlier_error_does_not_split_an_unclosed_begin() {
    let mut failures = Vec::new();
    let mut claimed = 0;
    let mut cells = 0;
    for body in CLASS_BODIES {
        for prefix in EARLIER_ERRORS {
            cells += 1;
            match check_begin_key(&format!("{prefix}begin {body}\n")) {
                Ok(BeginKey::Claimed) => claimed += 1,
                Ok(BeginKey::AsWithout) => {}
                Err(failure) => failures.push(failure),
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        claimed * 2 > cells,
        "only {claimed} of {cells} cells claim their `begin`"
    );
}

/// The expression keywords that can be cut short around an unclosed `begin`,
/// for [`a_cut_short_keyword_changes_only_what_the_key_claims`].
const CUT_SHORT: &[&str] = &["match", "if", "while", "try", "fun", "lazy", "do", "not"];

/// What can sit between two unclosed `begin`s, or between one and its body,
/// for [`a_cut_short_keyword_changes_only_what_the_key_claims`]: a space, a
/// block comment and a line comment.
const GAPS: &[&str] = &[" ", " (* c *) ", " // c\n  "];

/// Each of [`CUT_SHORT`] (or none) before, between and after one or two
/// unclosed `begin`s, around a name, with each of [`GAPS`] between the
/// `begin`s and before the name: [`check_begin_key`] holds of each, so where
/// another recovery shares the declaration with the `begin`'s, or the
/// `begin`s nest, the key claims nothing and the relation grades as it does
/// without it.
#[test]
fn a_cut_short_keyword_changes_only_what_the_key_claims() {
    let keywords: Vec<String> = std::iter::once(String::new())
        .chain(CUT_SHORT.iter().map(|k| format!("{k} ")))
        .collect();
    let mut sources = std::collections::BTreeSet::new();
    for before in &keywords {
        for after in &keywords {
            for gap in GAPS {
                sources.insert(format!("{before}begin{gap}{after}x\n"));
                for between in &keywords {
                    sources.insert(format!("{before}begin{gap}{between}begin{gap}{after}x\n"));
                }
            }
        }
    }
    let mut failures = Vec::new();
    let mut claimed = 0;
    for source in &sources {
        match check_begin_key(source) {
            Ok(BeginKey::Claimed) => claimed += 1,
            Ok(BeginKey::AsWithout) => {}
            Err(failure) => failures.push(failure),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        claimed > 0,
        "no cell of {} claims its `begin`",
        sources.len()
    );
}

/// Our declaration that opens with an unclosed `begin` the key claims, moved
/// to where FCS ranges it (the body), is reported, after each of
/// [`EARLIER_ERRORS`] or none: keying FCS's at the `begin` does not hide a
/// parser that starts the declaration in the wrong place. Where the body
/// starts inside the damage (an unfinished `fun` or `if`, an unclosed `[`) the
/// relation compares no start, so only bodies that start outside it are
/// claimed.
#[test]
fn a_declaration_moved_off_its_begin_is_reported() {
    let mut failures = Vec::new();
    let mut moved = 0;
    for body in CLASS_BODIES {
        for prefix in std::iter::once(&"").chain(EARLIER_ERRORS) {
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
                continue;
            }
            let Some(fcs_start) = fcs_units(&json, &source)
                .iter()
                .filter(|u| u.key.kind == "Expr" && u.key.start > begin)
                .map(|u| u.key.start)
                .min()
            else {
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
                continue;
            }
            // Our declaration where FCS ranges it, and not where `range_audit`
            // or the key would put it: a parser that dropped the `begin`.
            let mut units = our_units(&ours);
            let Some(unit) = units.iter_mut().find(|u| {
                u.key.kind == "Expr" && (u.key.start == begin || u.unclosed_begin == Some(begin))
            }) else {
                continue;
            };
            unit.key.start = fcs_start;
            unit.unclosed_begin = None;
            moved += 1;
            let verdict = grade_units(&ours, &Default::default(), &json, &source, units, true);
            if verdict.relation != Relation::Divergent {
                failures.push(format!("{source:?}: {}", verdict.token()));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        moved >= CLASS_BODIES.len() * (EARLIER_ERRORS.len() + 1) / 2,
        "only {moved} declarations were moved",
    );
}

/// Bodies an unclosed `begin` must be keyed at, written by hand rather than
/// read off the rule: one for each kind of token that can start an
/// expression. Each is a complete expression after the `begin`, so FCS reports
/// the `begin` unmatched (FS0553) and starts its recovered expression at the
/// body, and the rule has to claim it.
const MUST_BE_CLAIMED: &[&str] = &[
    // Names.
    "x",
    "``x y``",
    "global.x",
    "base.X",
    "__LINE__",
    // Literals.
    "1",
    "1L",
    "0x1",
    "1.0",
    "1.0f",
    "1M",
    "1I",
    "'c'",
    "\"s\"",
    "@\"s\"",
    "\"\"\"s\"\"\"",
    "true",
    "null",
    // Interpolated strings.
    "$\"a\"",
    "$\"a{1}\"",
    // Brackets.
    "(1)",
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
    // Keywords that start an expression.
    "fun x -> x",
    "function _ -> 1",
    "if a then b",
    "match a with _ -> 1",
    "let x = 1 in x",
    "lazy x",
    "assert x",
    "upcast x",
    "downcast x",
    "try a with _ -> 1",
    "try a finally b",
    "while a do b",
    "for i in 1..2 do ()",
    "new T()",
    "do x",
    "yield",
];

#[test]
fn each_kind_of_body_is_keyed_at_the_begin() {
    let unclaimed: Vec<&str> = MUST_BE_CLAIMED
        .iter()
        .copied()
        .filter(|body| {
            let source = format!("begin {body}\n");
            let (json, ours) = both(&source);
            key_unclosed_begins_at_the_begin(
                &mut fcs_units(&json, &source),
                &mut our_units(&ours),
                &json,
                &source,
                &ours,
            )
            .is_empty()
        })
        .collect();
    assert!(
        unclaimed.is_empty(),
        "the unclosed `begin` before these bodies is not keyed at the `begin`: {unclaimed:?}"
    );
}
