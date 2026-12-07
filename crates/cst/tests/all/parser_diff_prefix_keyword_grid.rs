//! Differential test (`parser::parse` vs FCS): a keyword that heads a
//! `declExpr`-only production directly after a prefix operator, generated as
//! a grid of the prefixes × the keywords × each keyword's bodies × the places
//! the expression sits. Both the keyword axis and the prefix operators come
//! from FCS's grammar (`pars.fsy`, read by [`fcs_grammar`]).
//!
//! A prefix operator's operand is a `minusExpr` (`MINUS minusExpr`, `AMP
//! minusExpr`, `UPCAST minusExpr`, …), so FCS rejects a token that can begin a
//! `declExpr` but not a `minusExpr`, such as the `if` of `- if …` or the `do`
//! of `- do x`, at that token. Those tokens are FIRST(`declExpr`) minus
//! FIRST(`minusExpr`); [`declexpr_only_keywords`] computes them from the
//! grammar's productions, and keeps the ones spelt as keywords. The parser's
//! own set, [`DeclExprKeyword`], must equal it ([`parser_set_is_the_grammars`]).
//! Nor is the keyword's expression a `minusExpr` that a `<-` can assign to,
//! which the bodies with a `<-` grade. The cells without a prefix are the
//! neighbours, most of which FCS accepts.
//!
//! Each cell goes to [`assert_parse_verdicts_and_recovery_match`], so FCS
//! decides whether it parses, a cell both accept has its tree compared, and a
//! cell both reject has its recovered trees graded. A cell with a prefix must
//! also have an error at the keyword, from FCS and from us. The neighbours we
//! decline are pinned in [`declined_neighbour`].

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::parser::{DeclExprKeyword, parse};
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};
use tempfile::NamedTempFile;

use crate::common::fcs_grammar::{self, Grammar};
use crate::common::recovery::{Relation, fcs_error_spans, grade as grade_recovery};
use crate::common::{
    assert_parse_verdicts_and_recovery_match, fcs_ast_batch, fcs_parse_had_errors,
    fcs_tokens_parser_stream_batch, parse_fcs_dump,
};

/// The hole a template's filler goes in.
const HOLE: &str = "@";

/// What comes before the keyword: nothing (the neighbour FCS mostly accepts),
/// spellings of each `minusExpr` prefix of FCS's grammar, glued and spaced,
/// and two prefixes in a row. [`prefixes_cover_the_grammar`] holds this list
/// to cover every prefix terminal of `minusExpr`.
const PREFIXES: &[&str] = &[
    "",
    "-",
    "- ",
    "+",
    "+.",
    "-.",
    "?+",
    "?-",
    "%",
    "%%",
    "% ",
    "&",
    "&&",
    "&& ",
    "& ",
    "^",
    "upcast ",
    "downcast ",
    "- -",
    "upcast -",
];

/// What follows `yield`, `return`, `yield!` or `return!`: a constant, a name,
/// an application, an infix expression, an assignment, and a typed operand
/// with and without a `<-` after it (FCS's `YIELD declExpr COLON typ`).
const YIELD_OPERANDS: &[&str] = &[
    " 1",
    " x",
    " f x",
    " a + b",
    " x <- 1",
    " x : int",
    " x : int <- 1",
];

/// The rest of a construct after its keyword, by the keyword's spelling: the
/// forms that make the construct whole when no prefix precedes it. Its keys
/// are exactly the scanned keywords ([`keyword_bodies`] asserts it).
const BODIES: &[(&str, &[&str])] = &[
    ("assert", &[" x", " f x"]),
    ("do", &[" x", " f x"]),
    ("do!", &[" x", " f x"]),
    ("extern", &[" int f()"]),
    ("fixed", &[" x"]),
    ("for", &[" x in xs do y", " i = 1 to 2 do y"]),
    ("fun", &[" x -> x"]),
    ("function", &[" _ -> x"]),
    ("if", &[" x then y", " x then y else z"]),
    ("lazy", &[" x", " f x"]),
    ("let", &[" x = 1 in x"]),
    ("let!", &[" x = y in x"]),
    ("match", &[" x with _ -> y"]),
    ("match!", &[" x with _ -> y"]),
    ("return", YIELD_OPERANDS),
    ("return!", YIELD_OPERANDS),
    ("try", &[" x with _ -> y", " x finally y"]),
    ("use", &[" x = 1 in x"]),
    ("use!", &[" x = y in x"]),
    ("while", &[" x do y"]),
    ("while!", &[" x do y"]),
    ("yield", YIELD_OPERANDS),
    ("yield!", YIELD_OPERANDS),
];

/// What may follow a body other than a yield operand (which carries its own):
/// nothing, an assignment, and a type annotation then an assignment.
const TAILS: &[&str] = &["", " <- 1", " : int <- 1"];

/// Where the expression sits: the top of an anonymous module, a named module
/// with a declaration after it, a `let` body, a parenthesised argument, a
/// computation expression, and an infix operand.
const CONTEXTS: &[&str] = &[
    "@\n",
    "module M\n@\nlet after = 1\n",
    "let v = @\n",
    "let v = f (@)\n",
    "let v = seq { @ }\n",
    "let v = a + @\n",
];

/// The FCS tokens that can begin a `declExpr` but not a `minusExpr`, each
/// offside relabel (`OLET`, `ODO`, …) counted as the raw token it relabels,
/// mapped to their spellings. Every such token must have a spelling, and the
/// ones spelt as keywords are returned; the others are punctuation (`..`,
/// `*`, `->`), which this grid does not cover.
fn declexpr_only_keywords() -> BTreeMap<String, BTreeSet<String>> {
    let grammar = Grammar::read_pars_fsy();
    let first = grammar.first();
    let spellings = fcs_grammar::spellings();
    let mut keywords = BTreeMap::new();
    for token in first.of("declExpr").difference(first.of("minusExpr")) {
        assert_ne!(token, "error", "`error` heads no declExpr production");
        let raw = match token.strip_prefix('O') {
            Some(raw) if !spellings.contains_key(token.as_str()) => raw,
            _ => token.as_str(),
        };
        let texts = spellings.get(raw).unwrap_or_else(|| {
            panic!(
                "FCS's lexer spells no text as {token} (read as {raw}), which can head a declExpr"
            )
        });
        let is_keyword = |t: &String| t.starts_with(|c: char| c.is_ascii_alphabetic());
        if texts.iter().all(is_keyword) {
            keywords.insert(raw.to_owned(), texts.clone());
        } else {
            assert!(
                !texts.iter().any(is_keyword),
                "{raw} is spelt both as a keyword and not: {texts:?}"
            );
        }
    }
    keywords
}

/// The scanned keywords' spellings, each with its bodies, every body with
/// each [`TAILS`] entry unless it is a yield operand.
fn keyword_bodies() -> Vec<(String, Vec<String>)> {
    let scanned: BTreeSet<String> = declexpr_only_keywords().into_values().flatten().collect();
    let table: BTreeSet<String> = BODIES.iter().map(|(k, _)| (*k).to_owned()).collect();
    assert_eq!(
        table, scanned,
        "BODIES must give bodies for exactly the keywords FCS's grammar has only at declExpr level"
    );
    BODIES
        .iter()
        .map(|(keyword, bodies)| {
            let forms = if *bodies == YIELD_OPERANDS {
                bodies.iter().map(|b| (*b).to_owned()).collect()
            } else {
                bodies
                    .iter()
                    .flat_map(|body| TAILS.iter().map(move |tail| format!("{body}{tail}")))
                    .collect()
            };
            ((*keyword).to_owned(), forms)
        })
        .collect()
}

/// The parser's set of `declExpr`-only keywords, by FCS token, is exactly the
/// one FCS's grammar gives.
#[test]
fn parser_set_is_the_grammars() {
    let scanned: BTreeSet<String> = declexpr_only_keywords().into_keys().collect();
    let ours: BTreeSet<String> = DeclExprKeyword::ALL
        .iter()
        .map(|k| k.fcs_token().to_owned())
        .collect();
    assert_eq!(
        ours, scanned,
        "the parser's DeclExprKeyword set differs from FIRST(declExpr) - FIRST(minusExpr) in pars.fsy"
    );
}

/// Every terminal `T` of a `minusExpr: T minusExpr` production is what some
/// [`PREFIXES`] entry lexes to, by FCS's own token stream.
#[test]
fn prefixes_cover_the_grammar() {
    let grammar = Grammar::read_pars_fsy();
    let wanted: BTreeSet<&str> = grammar
        .productions("minusExpr")
        .iter()
        .filter_map(|p| match p.as_slice() {
            [prefix, operand] if operand == "minusExpr" => Some(prefix.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        !wanted.is_empty(),
        "pars.fsy has no prefix production of minusExpr"
    );
    let public = fcs_grammar::public_kinds();
    let mut covered = BTreeSet::new();
    for prefix in PREFIXES.iter().filter(|p| !p.is_empty()) {
        let source = format!("let v = {prefix}x\n");
        let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let tokens = parse_fcs_dump(&fcs_tokens_parser_stream_batch(tmp.path()), &source);
        // Every token there: the prefix, and the block LexFilter opens before it.
        let at = "let v = ".len();
        let kinds: Vec<String> = tokens
            .iter()
            .filter(|t| t.start == at)
            .map(|t| t.kind.clone())
            .collect();
        assert!(
            !kinds.is_empty(),
            "FCS has no token at the prefix of {source:?}: {tokens:?}"
        );
        covered.extend(kinds);
    }
    for terminal in wanted {
        let kind = public
            .get(terminal)
            .unwrap_or_else(|| panic!("ServiceLexing.fs maps no FSharpTokenKind to {terminal}"));
        assert!(
            covered.contains(kind),
            "no PREFIXES entry lexes to {terminal} ({kind}); FCS lexed them to {covered:?}"
        );
    }
}

/// How a neighbour cell we decline differs from FCS ([`declined_neighbour`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decline {
    /// FCS accepts the cell and we reject it.
    Verdict,
    /// Both reject it, and the recovered trees diverge.
    Recovery,
}

/// Whether the neighbour cell (no prefix) of `keyword` and `form` in
/// `context` is one we decline, because we do not yet parse that construct in
/// that position. Each class is outside this grid's claim, which is the cells
/// with a prefix, and has its own issue:
///
/// - `do` and `do!` as an infix operand (`a + do x`), and `do!` as a
///   parenthesised argument (`f (do! x)`): #1394;
/// - a non-block `use … in`, `let! … in` or `use! … in` as an infix operand or
///   a parenthesised argument (`a + use x = 1 in x`, `f (let! x = y in x)`):
///   #1395.
///
/// FCS rejects a typed body with a `<-` after it (` : int <- 1`), as we do, so
/// those cells are graded as usual, except where the unparsed binder's `in`
/// closes the enclosing `let` and the recovered trees diverge. [`grade`]
/// holds every declined cell to its [`Decline`], so this fails when one is
/// fixed.
fn declined_neighbour(context: &str, prefix: &str, keyword: &str, form: &str) -> Option<Decline> {
    if !prefix.is_empty() {
        return None;
    }
    let (unparsed, binders): (&[&str], &[&str]) = match context {
        "let v = a + @\n" => (
            &["do", "do!", "use", "let!", "use!"],
            &["use", "let!", "use!"],
        ),
        "let v = f (@)\n" => (&["do!", "let!", "use!"], &["let!", "use!"]),
        _ => return None,
    };
    if !form.ends_with(" : int <- 1") {
        unparsed.contains(&keyword).then_some(Decline::Verdict)
    } else {
        binders.contains(&keyword).then_some(Decline::Recovery)
    }
}

/// One cell of the grid.
struct Cell {
    source: String,
    /// [`declined_neighbour`].
    declined: Option<Decline>,
    /// Where the keyword starts and how it is spelt, when a prefix precedes
    /// it.
    after_prefix: Option<(usize, String)>,
}

/// Grade one cell, returning whether FCS accepts it: a declined cell must
/// differ from FCS exactly as its [`Decline`] says; any other goes to
/// [`assert_parse_verdicts_and_recovery_match`]. Where a prefix precedes the
/// keyword, FCS must report an error at the keyword, and so must we, as the
/// keyword after a prefix operator.
fn grade(cell: &Cell) -> bool {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(cell.source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let ours = parse(&cell.source);
    if let Some((at, keyword)) = &cell.after_prefix {
        let fcs_spans = fcs_error_spans(&json, &cell.source, &ours);
        assert!(
            fcs_spans.iter().any(|s| s.start == *at),
            "FCS reports no error at the `{keyword}` of {:?}: {fcs_spans:?}",
            cell.source,
        );
        let message = format!("`{keyword}` cannot appear directly after a prefix operator");
        assert!(
            ours.errors
                .iter()
                .any(|e| e.span.start == *at && e.message.starts_with(&message)),
            "we report no {message:?} at {at} in {:?}: {:?}",
            cell.source,
            ours.errors,
        );
    }
    let Some(decline) = cell.declined else {
        return assert_parse_verdicts_and_recovery_match(&cell.source);
    };
    let fcs_accepts = !fcs_parse_had_errors(&json);
    let we_reject = !ours.errors.is_empty();
    let as_declined = match decline {
        Decline::Verdict => fcs_accepts && we_reject,
        Decline::Recovery => {
            !fcs_accepts
                && we_reject
                && grade_recovery(&ours, &HashSet::new(), &json, &cell.source).relation
                    == Relation::Divergent
        }
    };
    assert!(
        as_declined,
        "declined neighbour {:?} ({decline:?}) no longer differs from FCS that way \
         (FCS {}, we {}); update declined_neighbour",
        cell.source,
        if fcs_accepts { "accepts" } else { "rejects" },
        if we_reject { "reject" } else { "accept" },
    );
    fcs_accepts
}

/// Grade every cell, collecting (rather than stopping at) divergences, and
/// assert both verdicts were exercised.
fn sweep(cells: Vec<Cell>) {
    let total = cells.len();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = total.div_ceil(threads);
    let (accepted, mut failures) = std::thread::scope(|scope| {
        let workers: Vec<_> = cells
            .chunks(chunk)
            .map(|chunk| {
                scope.spawn(move || {
                    let mut accepted = 0;
                    let mut failures = Vec::new();
                    for cell in chunk {
                        let graded = catch_unwind_silent(|| grade(cell));
                        match graded {
                            Ok(true) => accepted += 1,
                            Ok(false) => {}
                            Err(_) => {
                                let message =
                                    take_silenced_panic().map_or_else(String::new, |p| p.message);
                                let first_line = message.lines().next().unwrap_or_default();
                                failures.push(first_line.to_owned());
                            }
                        }
                    }
                    (accepted, failures)
                })
            })
            .collect();
        workers.into_iter().fold((0, Vec::new()), |(a, mut f), w| {
            let (accepted, failures) = w.join().expect("a sweep worker panicked");
            f.extend(failures);
            (a + accepted, f)
        })
    });
    failures.sort();
    assert!(
        failures.is_empty(),
        "{} of {total} cells diverge from FCS:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert!(
        accepted > 0 && accepted < total,
        "the sweep should both accept and reject, but accepted {accepted} of {total}",
    );
}

/// Every prefix, keyword and body in every context.
#[test]
fn diff_prefix_keyword_grid() {
    let keywords = keyword_bodies();
    let mut cells = Vec::new();
    for context in CONTEXTS {
        assert!(context.contains(HOLE), "{context:?} has no hole");
        for prefix in PREFIXES {
            for (keyword, forms) in &keywords {
                let at = context.find(HOLE).expect("checked above") + prefix.len();
                for form in forms {
                    cells.push(Cell {
                        source: context.replace(HOLE, &format!("{prefix}{keyword}{form}")),
                        declined: declined_neighbour(context, prefix, keyword, form),
                        after_prefix: (!prefix.is_empty()).then(|| (at, keyword.clone())),
                    });
                }
            }
        }
    }
    sweep(cells);
}
