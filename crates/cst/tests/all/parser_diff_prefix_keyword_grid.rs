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
//! grammar's productions, and keeps the ones spelt as keywords. Of every
//! keyword spelling, the parser must report exactly those after a prefix
//! ([`parser_set_is_the_grammars`]). Nor is the keyword's expression a `minusExpr` that a `<-` can assign to,
//! which the bodies with a `<-` grade. The cells without a prefix are the
//! neighbours, most of which FCS accepts.
//!
//! Each cell is graded by [`outcome`]: FCS decides whether it parses, a cell
//! both accept has its tree compared, and a cell both reject has its
//! recovered trees graded. A cell with a prefix must agree with FCS and have
//! an error at the keyword, from FCS and from us, except that a binding
//! keyword's recovery is declined ([`RECOVERY_DECLINED_TOKENS`]). A declined
//! recovery, and a neighbour that diverges from FCS, are outside this grid's
//! claim and pinned in `tests/manifests/prefix_keyword_grid.txt`. The
//! neighbours there are `do`/`do!` as an operand (#1394), a non-block binder
//! as an operand (#1395), `extern … in` at module level (#1404), and an
//! incomplete `fun` or parenthesised `try` (#1405). A pinned verdict
//! divergence, or a declaration FCS keeps that we lose, may be pinned only
//! where `main`'s parser has it too (`prefix_keyword_grid.base.txt`,
//! `tools/cst-grid-base.sh`).
//!
//! FCS's `__token_*` keyword spellings are outside the grid: borzoi's lexer
//! does not have them (#1412).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;

use borzoi_cst::parser::{Parse, parse};
use borzoi_oracle_harness::manifest::Manifest;
use borzoi_oracle_harness::panic_silence::{catch_unwind_silent, take_silenced_panic};
use tempfile::NamedTempFile;

use crate::common::corpus_manifest::{check_manifest, check_no_worse_than_base, regenerate};
use crate::common::fcs_grammar::{self, Grammar};
use crate::common::normalised_ast::{normalise_fcs_dump, normalise_parse};
use crate::common::recovery::{
    Relation, fcs_error_spans, fcs_units, grade as grade_recovery, our_units,
};
use crate::common::{
    fcs_ast_batch, fcs_parse_had_errors, fcs_tokens_parser_stream_batch, parse_fcs_dump,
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
/// are exactly the scanned keywords ([`keyword_bodies`] asserts it), and
/// [`keyword_bodies`] adds the empty body, which leaves every construct
/// incomplete.
const BODIES: &[(&str, &[&str])] = &[
    ("assert", &[" x", " f x"]),
    ("do", &[" x", " f x"]),
    ("do!", &[" x", " f x"]),
    ("extern", &[" int f()", " int f() in x"]),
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
/// with a declaration after it, a module header's attribute (where LexFilter
/// leaves every keyword raw), a `let` body, parentheses, a parenthesised
/// argument, a computation expression, and an infix operand.
const CONTEXTS: &[&str] = &[
    "@\n",
    "module M\n@\nlet after = 1\n",
    "module [<A(@)>] M\n",
    "let v = @\n",
    "let v = (@)\n",
    "let v = f (@)\n",
    "let v = seq { @ }\n",
    "let v = a + @\n",
];

/// What follows each context: the end of the file, or a declaration, which
/// recovery from an incomplete construct must leave in place, as FCS does.
const FOLLOWING: &[&str] = &["", "let after = 2\n"];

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

/// The scanned keywords' spellings, each with the empty body and its
/// [`BODIES`], every body with each [`TAILS`] entry unless it is a yield
/// operand.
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
            let yields = *bodies == YIELD_OPERANDS;
            let bodies = std::iter::once("").chain(bodies.iter().copied());
            let forms = if yields {
                bodies.map(str::to_owned).collect()
            } else {
                bodies
                    .flat_map(|body| TAILS.iter().map(move |tail| format!("{body}{tail}")))
                    .collect()
            };
            ((*keyword).to_owned(), forms)
        })
        .collect()
}

/// Where [`parser_set_is_the_grammars`] puts each keyword after a prefix: a
/// `let` body, and a module header's attribute, where LexFilter leaves every
/// keyword raw.
const SET_CONTEXTS: &[&str] = &["let v = - @\n", "module [<A(- @)>] M\n"];

/// Of every name-like spelling FCS's lexer has (keywords, `let!`-style
/// binders, and `__LINE__`-style keyword strings), the parser reports exactly
/// the `declExpr`-only ones as a keyword after a prefix operator, in each of
/// [`SET_CONTEXTS`].
#[test]
fn parser_set_is_the_grammars() {
    let scanned: BTreeSet<String> = declexpr_only_keywords().into_values().flatten().collect();
    let every: BTreeSet<String> = fcs_grammar::spellings()
        .into_values()
        .flatten()
        .filter(|t| t.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
        .collect();
    assert!(
        scanned.is_subset(&every)
            && every.len() > scanned.len()
            && every.iter().any(|t| t.starts_with("__")),
        "the name-like spellings {every:?} should strictly include the scanned ones \
         {scanned:?} and the keyword strings"
    );
    for context in SET_CONTEXTS {
        let reported: BTreeSet<String> = every
            .iter()
            .filter(|keyword| {
                let message = format!("`{keyword}` {AFTER_PREFIX}");
                parse(&context.replace(HOLE, keyword))
                    .errors
                    .iter()
                    .any(|e| e.message.starts_with(&message))
            })
            .cloned()
            .collect();
        assert_eq!(
            reported, scanned,
            "in {context:?}, the keywords we report after a prefix differ from \
             FIRST(declExpr) - FIRST(minusExpr) in pars.fsy"
        );
    }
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

/// The FCS tokens of the keywords whose recovery after a prefix this grid
/// declines: a binding (`let`, `use`, `let!`, `use!`), which LexFilter opens
/// there as a non-block `CtxtLetDecl`. We do not parse a non-block binding
/// soundly in that position: left unparsed, a complete one's `in` closes the
/// enclosing `let`, and parsed, an incomplete one reads past an enclosing `)`
/// into the next declaration (#1401; #1395 without a prefix). The verdict and
/// the error at the keyword are still held to FCS; a divergent recovery is
/// pinned in the grid's manifest.
const RECOVERY_DECLINED_TOKENS: &[&str] = &["LET", "BINDER"];

/// The spellings of [`RECOVERY_DECLINED_TOKENS`], each of which must be among
/// the scanned keywords.
fn recovery_declined_keywords() -> BTreeSet<String> {
    let keywords = declexpr_only_keywords();
    RECOVERY_DECLINED_TOKENS
        .iter()
        .flat_map(|token| {
            keywords
                .get(*token)
                .unwrap_or_else(|| panic!("{token} is not among {:?}", keywords.keys()))
                .iter()
                .cloned()
        })
        .collect()
}

/// One cell of the grid.
struct Cell {
    source: String,
    /// Where the keyword starts and how it is spelt, when a prefix precedes
    /// it.
    after_prefix: Option<(usize, String)>,
    /// Whether the keyword's recovery after a prefix is declined
    /// ([`RECOVERY_DECLINED_TOKENS`]).
    recovery_declined: bool,
}

/// How a cell's parse differs from FCS's ([`outcome`]).
struct Divergence {
    kind: DivergenceKind,
    /// The declarations FCS keeps that are not ours with the same scope,
    /// start and kind, whatever the verdicts.
    lost: Vec<String>,
}

/// How the verdicts and trees of a [`Divergence`] differ.
enum DivergenceKind {
    /// The verdicts differ, or both accept and the trees or their
    /// declarations differ.
    Verdict(&'static str),
    /// Both reject, and the recovered trees are graded divergent (the grade's
    /// token), or a declaration is lost.
    Recovery(String),
}

impl Divergence {
    /// What `main`'s parser must diverge on too: a verdict divergence, and
    /// each declaration lost. A placement difference, which the grade alone
    /// sees, is pinned but not held to `main` (`docs/parser-recovery-oracle.md`,
    /// "What recovery must match").
    fn gated(&self) -> Vec<String> {
        let verdict = match &self.kind {
            DivergenceKind::Verdict(what) => Some((*what).to_owned()),
            DivergenceKind::Recovery(_) => None,
        };
        verdict
            .into_iter()
            .chain(self.lost.iter().map(|k| format!("loses {k}")))
            .collect()
    }
}

impl std::fmt::Display for Divergence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let lost = &self.lost;
        match &self.kind {
            DivergenceKind::Verdict(what) if lost.is_empty() => f.write_str(what),
            DivergenceKind::Verdict(what) => write!(f, "{what}, losing {lost:?}"),
            DivergenceKind::Recovery(grade) => {
                write!(f, "both reject, recovery {grade}, losing {lost:?}")
            }
        }
    }
}

/// How our parse of `source` relates to FCS's `json` record of it: `Ok` with
/// whether FCS accepts, when we agree, else the [`Divergence`]. Every
/// declaration FCS keeps must be ours too, whatever the verdicts and whatever
/// damage covers it: losing one is a regression
/// (`docs/parser-recovery-oracle.md`, "What recovery must match"), which the
/// recovery grade, excusing damaged units, does not see. Where both reject,
/// the recovered trees must also not be graded divergent.
fn outcome(source: &str, json: &str, ours: &Parse) -> Result<bool, Divergence> {
    let kept: HashSet<String> = our_units(ours).iter().map(|u| u.key.to_string()).collect();
    let lost: Vec<String> = fcs_units(json, source)
        .iter()
        .map(|u| u.key.to_string())
        .filter(|k| !kept.contains(k))
        .collect();
    let fcs_accepts = !fcs_parse_had_errors(json);
    let we_accept = ours.errors.is_empty();
    let kind = match (fcs_accepts, we_accept) {
        (true, false) => DivergenceKind::Verdict("FCS accepts, we reject"),
        (false, true) => DivergenceKind::Verdict("FCS rejects, we accept"),
        (true, true) if !lost.is_empty() || normalise_parse(ours) != normalise_fcs_dump(json) => {
            DivergenceKind::Verdict("both accept, the trees differ")
        }
        (true, true) => return Ok(true),
        (false, false) => {
            let verdict = grade_recovery(ours, &HashSet::new(), json, source);
            if verdict.relation != Relation::Divergent && lost.is_empty() {
                return Ok(false);
            }
            DivergenceKind::Recovery(verdict.token())
        }
    };
    Err(Divergence { kind, lost })
}

/// The tail of our diagnostic for a keyword directly after a prefix operator.
const AFTER_PREFIX: &str = "cannot appear directly after a prefix operator";

/// Each diagnostic of ours, in `ours` of `source`, for a keyword directly
/// after a prefix operator ([`AFTER_PREFIX`]) at an offset where FCS's `json`
/// record has no error. Wherever we give that diagnostic, FCS must reject
/// there too.
fn unfounded_keyword_diagnostics(json: &str, source: &str, ours: &Parse) -> Vec<String> {
    let fcs_spans = fcs_error_spans(json, source, ours);
    ours.errors
        .iter()
        .filter(|e| e.message.contains(AFTER_PREFIX))
        .filter(|e| !fcs_spans.iter().any(|s| s.start == e.span.start))
        .map(|e| {
            format!(
                "we report {:?} at {} in {source:?}, where FCS has no error: {fcs_spans:?}",
                e.message, e.span.start,
            )
        })
        .collect()
}

/// One graded cell: its [`outcome`], and each check it fails.
struct Graded {
    outcome: Result<bool, Divergence>,
    /// Where a prefix precedes the keyword, FCS must report an error at the
    /// keyword, and so must we, as the keyword after a prefix operator; and
    /// each such diagnostic of ours must be founded
    /// ([`unfounded_keyword_diagnostics`]).
    problems: Vec<String>,
}

/// Grade one cell, from one FCS record and one parse of it.
fn grade(cell: &Cell) -> Graded {
    let mut tmp = NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(cell.source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let ours = parse(&cell.source);
    let mut problems = unfounded_keyword_diagnostics(&json, &cell.source, &ours);
    if let Some((at, keyword)) = &cell.after_prefix {
        let fcs_spans = fcs_error_spans(&json, &cell.source, &ours);
        if !fcs_spans.iter().any(|s| s.start == *at) {
            problems.push(format!(
                "FCS reports no error at the `{keyword}` of {:?}: {fcs_spans:?}",
                cell.source,
            ));
        }
        let message = format!("`{keyword}` {AFTER_PREFIX}");
        if !ours
            .errors
            .iter()
            .any(|e| e.span.start == *at && e.message.starts_with(&message))
        {
            problems.push(format!(
                "we report no {message:?} at {at} in {:?}: {:?}",
                cell.source, ours.errors,
            ));
        }
    }
    Graded {
        outcome: outcome(&cell.source, &json, &ours),
        problems,
    }
}

/// What grading every cell found: how many FCS accepts, each cell that
/// panicked before it was graded, each failure, each pinned divergence, and
/// each [`Divergence::gated`] item of every divergent cell.
#[derive(Default)]
struct Tally {
    accepted: usize,
    ungraded: Vec<String>,
    failures: Vec<String>,
    pinned: Vec<String>,
    gated: Vec<String>,
}

impl Tally {
    fn add(mut self, other: Tally) -> Tally {
        self.accepted += other.accepted;
        self.ungraded.extend(other.ungraded);
        self.failures.extend(other.failures);
        self.pinned.extend(other.pinned);
        self.gated.extend(other.gated);
        self
    }

    fn record(&mut self, cell: &Cell, graded: Graded) {
        self.failures.extend(graded.problems);
        let divergence = match graded.outcome {
            Ok(accepted) => {
                self.accepted += usize::from(accepted);
                return;
            }
            Err(divergence) => divergence,
        };
        self.gated.extend(
            divergence
                .gated()
                .into_iter()
                .map(|item| format!("{:?} | {item}", cell.source)),
        );
        let pinned = cell.after_prefix.is_none()
            || (cell.recovery_declined && matches!(divergence.kind, DivergenceKind::Recovery(_)));
        if pinned {
            self.pinned
                .push(format!("{:?} | {divergence}", cell.source));
        } else {
            self.failures
                .push(format!("{:?}: {divergence}", cell.source));
        }
    }
}

/// Grade every cell, collecting (rather than stopping at) divergences. A cell
/// with a prefix must agree with FCS, except that the recovery of a
/// [`RECOVERY_DECLINED_TOKENS`] keyword is pinned; a neighbour's divergence of
/// either kind is pinned. The pinned divergences are exactly the grid's
/// manifest, and every [`Divergence::gated`] item must be `main`'s too. Both
/// verdicts must be exercised.
fn sweep(cells: Vec<Cell>) {
    let total = cells.len();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let chunk = total.div_ceil(threads);
    let mut tally = std::thread::scope(|scope| {
        let workers: Vec<_> = cells
            .chunks(chunk)
            .map(|chunk| {
                scope.spawn(move || {
                    let mut tally = Tally::default();
                    for cell in chunk {
                        match catch_unwind_silent(|| grade(cell)) {
                            Ok(graded) => tally.record(cell, graded),
                            Err(_) => {
                                let message =
                                    take_silenced_panic().map_or_else(String::new, |p| p.message);
                                let first_line = message.lines().next().unwrap_or_default();
                                tally
                                    .ungraded
                                    .push(format!("{:?}: {first_line}", cell.source));
                            }
                        }
                    }
                    tally
                })
            })
            .collect();
        workers.into_iter().fold(Tally::default(), |all, w| {
            all.add(w.join().expect("a sweep worker panicked"))
        })
    });
    // A cell that panicked has no outcome, so no base is complete without it,
    // and none is written.
    tally.ungraded.sort();
    assert!(
        tally.ungraded.is_empty(),
        "{} of {total} cells were not graded:\n{}",
        tally.ungraded.len(),
        tally.ungraded.join("\n"),
    );
    // Before the checks below, so that `tools/cst-grid-base.sh`, running this
    // over `main`'s parser, writes the base even where `main` fails them.
    check_no_worse_than_base("prefix_keyword_grid", &tally.gated, &[]);
    tally.failures.sort();
    assert!(
        tally.failures.is_empty(),
        "{} failures over {total} cells:\n{}",
        tally.failures.len(),
        tally.failures.join("\n"),
    );
    assert!(
        tally.accepted > 0 && tally.accepted < total,
        "the sweep should both accept and reject, but accepted {} of {total}",
        tally.accepted,
    );
    let pinned = Manifest::from_entries(tally.pinned).expect("one line per cell");
    check_manifest(
        "prefix_keyword_grid",
        &pinned,
        &regenerate("parser_diff_prefix_keyword_grid::"),
    );
}

/// Every prefix, keyword and body in every context, with each thing after it.
#[test]
fn diff_prefix_keyword_grid() {
    let keywords = keyword_bodies();
    let declined = recovery_declined_keywords();
    let mut cells = Vec::new();
    for (context, following) in CONTEXTS
        .iter()
        .flat_map(|c| FOLLOWING.iter().map(move |f| (c, f)))
    {
        assert!(context.contains(HOLE), "{context:?} has no hole");
        for prefix in PREFIXES {
            for (keyword, forms) in &keywords {
                let at = context.find(HOLE).expect("checked above") + prefix.len();
                for form in forms {
                    let filler = format!("{prefix}{keyword}{form}");
                    cells.push(Cell {
                        source: format!("{}{following}", context.replace(HOLE, &filler)),
                        after_prefix: (!prefix.is_empty()).then(|| (at, keyword.clone())),
                        recovery_declined: declined.contains(keyword),
                    });
                }
            }
        }
    }
    sweep(cells);
}

/// Brackets a prefix operator can be left alone inside, so that the token
/// after the prefix in the filtered stream is past the closer, which LexFilter
/// may swallow.
const BRACKETS: &[(&str, &str)] = &[
    ("(", ")"),
    ("begin ", " end"),
    ("[", "]"),
    ("[|", "|]"),
    ("{ ", " }"),
];

/// A prefix operator alone in a bracket, then a keyword: each prefix, bracket
/// and scanned keyword (with the empty body and its first body) as an
/// argument after the bracket, and the `do` of a `while` or `for` after it.
/// The keyword is not directly after the prefix, so wherever we still report
/// it as being so, FCS must reject there too
/// ([`unfounded_keyword_diagnostics`]).
#[test]
fn diff_prefix_before_closer() {
    let mut sources = Vec::new();
    for prefix in PREFIXES.iter().filter(|p| !p.is_empty()) {
        for (open, close) in BRACKETS {
            let operand = format!("{open}{prefix}{close}");
            sources.push(format!("let v = while {operand} do y\n"));
            sources.push(format!("let v = for x in {operand} do y\n"));
            for (keyword, bodies) in BODIES {
                for body in std::iter::once(&"").chain(bodies.first()) {
                    sources.push(format!("let v = f {operand} {keyword}{body}\n"));
                }
            }
        }
    }
    let total = sources.len();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let (rejected, mut failures) = std::thread::scope(|scope| {
        let workers: Vec<_> = sources
            .chunks(total.div_ceil(threads))
            .map(|chunk| {
                scope.spawn(move || {
                    let mut rejected = 0;
                    let mut failures = Vec::new();
                    for source in chunk {
                        let graded = catch_unwind_silent(|| {
                            let mut tmp =
                                NamedTempFile::with_suffix(".fs").expect("create tempfile");
                            tmp.write_all(source.as_bytes()).expect("write source");
                            let json = fcs_ast_batch(tmp.path());
                            let ours = parse(source);
                            (
                                fcs_parse_had_errors(&json),
                                unfounded_keyword_diagnostics(&json, source, &ours),
                            )
                        });
                        match graded {
                            Ok((fcs_rejects, problems)) => {
                                rejected += usize::from(fcs_rejects);
                                failures.extend(problems);
                            }
                            Err(_) => {
                                let message =
                                    take_silenced_panic().map_or_else(String::new, |p| p.message);
                                let first_line = message.lines().next().unwrap_or_default();
                                failures.push(format!("{source:?}: {first_line}"));
                            }
                        }
                    }
                    (rejected, failures)
                })
            })
            .collect();
        workers.into_iter().fold((0, Vec::new()), |(r, mut f), w| {
            let (rejected, failures) = w.join().expect("a worker panicked");
            f.extend(failures);
            (r + rejected, f)
        })
    });
    failures.sort();
    assert!(
        failures.is_empty(),
        "{} failures over {total} cells:\n{}",
        failures.len(),
        failures.join("\n"),
    );
    assert!(
        rejected > 0,
        "FCS should reject some of the {total} cells, so the property has cells to bite on"
    );
}
