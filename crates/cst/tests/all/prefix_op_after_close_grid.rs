//! Differential test against FCS: an operator after the end of a type
//! application, a unit of measure, an interpolated string, a bracket or a
//! name.
//!
//! F#'s lex filter reads `-`, `+`, `+.`, `-.`, `%`, `%%`, `&` and `&&` as a
//! prefix operator (`ADJACENT_PREFIX_OP`) when it touches the token after it,
//! unless the token before it ends an atomic expression and touches it too.
//! The `>` that closes a type application or a measure, and the end of an
//! interpolated string, don't end an atomic expression, so `f<int>+x` is
//! `f<int>` applied to `+x`. The lexer also joins the `>` to the operator
//! after it (`>+`), and the lex filter splits them again.
//!
//! Each cell puts one of [`OPERATORS`] (every one F# can read as a prefix,
//! and others that can be joined to a `>`) between one of [`LEFTS`] and one
//! of [`RIGHTS`], with and without a space on each side; and each operator
//! F# can read as a prefix straight after a keyword that the lex filter
//! replaces or follows with a layout token ([`AFTER_KEYWORDS`]); and each such
//! operator after a token that F#'s lexer repairs, reporting an error
//! ([`REPAIRED_LEFTS`]), and before a string or comment left unfinished at the
//! end of the file ([`UNFINISHED_RIGHTS`]); and, for the comparison a second
//! `>` can be, each token the search for a closing `>` passes over inside
//! type arguments, with an expression after the `>` ([`INSIDE_TYPE_ARGS`]).
//! We must accept a cell exactly when FCS does, with
//! FCS's tree, and in every cell, accepted or not, read as a prefix exactly
//! the operators FCS's lex filter does. A cell that differs is pinned in
//! `tests/manifests/prefix_op_after_close_grid.txt`, and none may be a file
//! that FCS accepts or a different reading of an operator, but for
//! [`JOINED_TO_THE_CLOSE`].

// The lex filter's record of the prefix operators it reads
// (`FilterRun::adjacent_prefix_ops`) is marked by the test-only
// `filter-prefix-record` feature, which this crate's tests turn on. A revision
// that predates the record has no such feature, so `tools/cst-grid-base.sh`,
// which compiles these tests against an older parser, compiles this group
// empty.
#![cfg(feature = "filter-prefix-record")]

use std::collections::HashSet;
use std::io::Write as _;
use std::path::Path;

use borzoi_cst::language_version::LanguageVersion;
use borzoi_cst::lexer::Token;
use borzoi_cst::lexfilter::filter_collect;
use borzoi_cst::tokens::lex_full_trivia;

use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV, check};

use crate::common::corpus_manifest::manifest_path;
use crate::common::{
    fcs_ast_batch, fcs_parse_had_errors, fcs_terminals_at, normalised_ast, par_map,
};

/// What stands before the operator: a type application, a number with a unit
/// of measure, interpolated strings with and without a hole, a closing
/// bracket, and a name.
const LEFTS: &[&str] = &["f<int>", "1.0<m>", "$\"{p}\"", "$\"a\"", "(p)", "p"];

/// Every operator F# can read as a prefix, then operators that the lexer can
/// join to a `>` before them.
const OPERATORS: &[&str] = &[
    "-", "+", "+.", "-.", "%", "%%", "&", "&&", ".", "..", "?", "??", ":=", "::", "*", "**", "/",
    "->", "<-", "=", "<", ">", "<>", "!=", "$", "|>", "||", "&&&", "!", "~~", "@", "^", ":", ":>",
    ":?", ":?>", ".!", "+=", "?%", "?<", "?+", "?-", "$*", "$+", ".+", ":+",
];

/// Operators that, joined to the `>` that closes a type application or a
/// measure (`f<int>:>x`), FCS reads and we don't. FCS's `TyparsCloseOp`
/// takes any `>`-led token as the close and drops a tail it has no token for
/// (`>:>`, `>:?`, `>:?>`, `>.!`, `>.+`, `>:+`), so that `f<int>:>x` is
/// `f<int> x`; we have no way to drop text from the tree, so our port refuses
/// those tails. And it gives a tail its token by its first character, so a
/// `?`-led one is a prefix operator (`f<int>?+x` applies `f<int>` to `?+x`),
/// where we read the text as on its own, an infix. No real code has either.
/// The cells stay in the manifest, and the test fails once one agrees.
const JOINED_TO_THE_CLOSE: &[&str] = &[":>", ":?", ":?>", ".!", ".+", ":+", "?%", "?<", "?+", "?-"];

/// Whether `key`'s operator is one of [`JOINED_TO_THE_CLOSE`], joined to the
/// `>` of a type application or a measure.
fn is_joined_to_the_close(left: &str, spacing: &str, op: &str) -> bool {
    matches!(left, "f<int>" | "1.0<m>")
        && matches!(spacing, "tight" | "space-after")
        && JOINED_TO_THE_CLOSE.contains(&op)
}

/// A file with `{op}` after a keyword, which FCS reads as the terminal named,
/// whose text is the keyword's: one the lex filter replaces with a layout
/// token (`in` and `done` with `ODECLEND`, `with` with `OWITH`, an
/// augmentation's `end` with `OEND`, `then` with `OTHEN`, `else` with `OELSE`,
/// `do` with `ODO`), or one it reads as itself (`->`, `yield`, `lazy`). None of
/// them ends an atomic expression, so the operator is a prefix. A `begin …
/// end`'s `end` is a real `END`, which does, so the operator after it is
/// infix. Every operator F# can read as a prefix joins a `->` straight before
/// it into one operator (`->-`), so the arrow has a space after it.
/// [`an_operator_after_a_close_matches_fcs`] checks that FCS's terminals hold
/// each keyword's terminal, so that no template misses its aim unseen.
const AFTER_KEYWORDS: &[AfterKeyword] = &[
    AfterKeyword::new("in", "in", "ODECLEND", "let a = let x = 1 in{op}1"),
    AfterKeyword::new(
        "with-match",
        "with",
        "OWITH",
        "let a = match x with{op}1 -> 0 | _ -> 1",
    ),
    AfterKeyword::new("with-try", "with", "OWITH", "let a = try x with{op}1 -> 0"),
    AfterKeyword::new("done", "done", "ODECLEND", "let a = while c do x done{op}1"),
    AfterKeyword::new(
        "end",
        "end",
        "OEND",
        "type T = A\ntype T with member x.M = 1 end{op}1",
    ),
    AfterKeyword::new("begin-end", "end", "END", "let a = begin x end{op}1"),
    AfterKeyword::new("then", "then", "OTHEN", "let a = if c then{op}1 else 0"),
    AfterKeyword::new("else", "else", "OELSE", "let a = if c then 0 else{op}1"),
    AfterKeyword::new("arrow", "->", "RARROW", "let a = fun x -> {op}1"),
    AfterKeyword::new("do", "do", "ODO", "let a = while c do{op}1"),
    AfterKeyword::new("yield", "yield", "YIELD", "let a = seq { yield{op}1 }"),
    AfterKeyword::new("lazy", "lazy", "LAZY", "let a = lazy{op}1"),
];

/// One of [`AFTER_KEYWORDS`].
struct AfterKeyword {
    /// The cell's name.
    name: &'static str,
    /// The keyword's text.
    keyword: &'static str,
    /// The terminal FCS reads for the keyword.
    terminal: &'static str,
    /// The file, with `{op}` where the operator goes.
    template: &'static str,
}

impl AfterKeyword {
    const fn new(
        name: &'static str,
        keyword: &'static str,
        terminal: &'static str,
        template: &'static str,
    ) -> Self {
        Self {
            name,
            keyword,
            terminal,
            template,
        }
    }
}

/// Tokens that F#'s lexer reads with an error and repairs, before an
/// operator: an interpolated string with a byte suffix, which becomes a byte
/// array (FS3377), in each of its forms; a number out of range or with no
/// digits; a byte string that can't be encoded; a bad character escape; a
/// name reserved for the future. Each repaired token ends an atomic
/// expression, as the others do, so the operator after it is infix. Then
/// tokens that don't end one, so the operator is a prefix: `(*)`,
/// `__LINE__`, `base` and `1..`.
const REPAIRED_LEFTS: &[&str] = &[
    "$\"a\"B",
    "$\"{p}\"B",
    "$\"\"\"a\"\"\"B",
    "$\"\"\"{p}\"\"\"B",
    "$@\"a\"B",
    "$@\"{p}\"B",
    "@$\"a\"B",
    "300uy",
    "0x",
    "1e",
    "\"\\u0100\"B",
    "'\\999'",
    "process",
    "(*)",
    "__LINE__",
    "base",
    "1..",
    "x!",
    "x#",
    "`",
];

/// Tokens in [`REPAIRED_LEFTS`] that F#'s lexer repairs into one name
/// (`ident '#'`, and a lone backtick, in `lex.fsl`), which ends an atomic
/// expression, and our lexer splits into a name and a `#`, or doesn't read as
/// a name, so we read the operator after it as a prefix. FCS rejects every
/// such file. The cells stay in the manifest, and the test fails once one
/// agrees.
const SPLIT_BY_OUR_LEXER: &[&str] = &["x#", "`"];

/// The operators F# can read as a prefix.
const PREFIX_CAPABLE: &[&str] = &["-", "+", "+.", "-.", "%", "%%", "&", "&&"];

/// What stands after the operator: a name, a number and a bracket.
const RIGHTS: &[&str] = &["x", "1", "(x)"];

/// What stands after the operator when it runs to the end of the file, one
/// for each kind of token that our lexer reads with an error to the end: an
/// unfinished string, plain or triple-quoted, and an unfinished block comment.
/// FCS's lexer reads nothing more but the end of the file, so no token
/// touches the operator, and it is infix. An unfinished verbatim or
/// interpolated string starts with `@` or `$`, which both lexers join to an
/// operator straight before it (`+@`), so it can't stand there.
/// [`an_operator_after_a_close_matches_fcs`] checks that our lexer reads each
/// as one error that runs to the end, straight after the operator.
const UNFINISHED_RIGHTS: &[(&str, &str)] = &[
    ("string", "\"abc"),
    ("triple", "\"\"\"abc"),
    ("block-comment", "(* abc"),
];

/// Tokens that the lex filter's search for a type application's closing `>`
/// passes over, between `f<int ` and ` x>y` (`f<int - x>y`). Where one can't
/// stand in a type, the type arguments stop before the `>`, and FCS reports
/// FS0010 there; the `>` must not then become a comparison with `y`.
const INSIDE_TYPE_ARGS: &[&str] = &[
    "-", "*", "/", "^", "^-", "=", ";", "..", "&", "|", ":", ":>", "->", "#", "'", "_", ".", ",",
    "null", "true", "false", "default", "struct", "delegate", "and", "when", "new", "global",
    "const", "1", "\"s\"", "'c'", "{|", "|}",
];

/// The space before and after the operator.
const SPACINGS: &[(&str, &str, &str)] = &[
    ("tight", "", ""),
    ("space-before", " ", ""),
    ("space-after", "", " "),
    ("spaced", " ", " "),
];

struct Cell {
    key: String,
    source: String,
    /// [`is_joined_to_the_close`].
    joined_to_the_close: bool,
    /// Its left is one of [`SPLIT_BY_OUR_LEXER`].
    split_by_our_lexer: bool,
}

fn cells() -> Vec<Cell> {
    let mut cells = Vec::new();
    for &left in LEFTS {
        for &op in OPERATORS {
            for &(spacing, before, after) in SPACINGS {
                for &right in RIGHTS {
                    cells.push(Cell {
                        key: format!("{left} {spacing} {op} {right}"),
                        source: format!("let a = {left}{before}{op}{after}{right}\n"),
                        joined_to_the_close: is_joined_to_the_close(left, spacing, op),
                        split_by_our_lexer: false,
                    });
                }
            }
        }
    }
    for &left in LEFTS {
        for &op in PREFIX_CAPABLE {
            for &(spacing, before, after) in SPACINGS {
                for &(kind, right) in UNFINISHED_RIGHTS {
                    cells.push(Cell {
                        key: format!("unfinished {left} {spacing} {op} {kind}"),
                        source: format!("let a = {left}{before}{op}{after}{right}\n"),
                        joined_to_the_close: false,
                        split_by_our_lexer: false,
                    });
                }
            }
        }
    }
    for &token in INSIDE_TYPE_ARGS {
        cells.push(Cell {
            key: format!("inside {token}"),
            source: format!("let a = f<int {token} x>y\n"),
            joined_to_the_close: false,
            split_by_our_lexer: false,
        });
    }
    for &left in REPAIRED_LEFTS {
        for &op in PREFIX_CAPABLE {
            for &(spacing, before, after) in SPACINGS {
                for &right in RIGHTS {
                    cells.push(Cell {
                        key: format!("repaired {left} {spacing} {op} {right}"),
                        source: format!("let a = {left}{before}{op}{after}{right}\n"),
                        joined_to_the_close: false,
                        split_by_our_lexer: SPLIT_BY_OUR_LEXER.contains(&left),
                    });
                }
            }
        }
    }
    for after in AFTER_KEYWORDS {
        for &op in PREFIX_CAPABLE {
            cells.push(Cell {
                key: format!("after-{} {op}", after.name),
                source: format!("{}\n", after.template.replace("{op}", op)),
                joined_to_the_close: false,
                split_by_our_lexer: false,
            });
        }
    }
    cells
}

/// What we and FCS make of a cell.
struct Verdict {
    panics: bool,
    fcs_accepts: bool,
    /// How our verdict or tree differs from FCS's, if it does: `we-accept`,
    /// `we-reject` or `tree`.
    outcome: Option<&'static str>,
    /// Whether our lex filter reads a prefix operator other than where FCS's
    /// does, whatever the outcome.
    prefix_differs: bool,
}

impl Verdict {
    /// How we differ from FCS, if we do: the outcome and the prefix
    /// operators, each when it differs.
    fn difference(&self) -> Option<String> {
        let parts: Vec<&str> = self
            .outcome
            .into_iter()
            .chain(self.prefix_differs.then_some("prefix"))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

fn grade(source: &str) -> Verdict {
    let ours = {
        let _silence = borzoi_oracle_harness::panic_silence::silence_panics_here();
        std::panic::catch_unwind(|| borzoi_cst::parser::parse(source))
    };
    let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
    tmp.write_all(source.as_bytes()).expect("write source");
    let json = fcs_ast_batch(tmp.path());
    let fcs_accepts = !fcs_parse_had_errors(&json);
    let Ok(ours) = ours else {
        return Verdict {
            panics: true,
            fcs_accepts,
            outcome: None,
            prefix_differs: false,
        };
    };
    let we_accept = ours.errors.is_empty();
    let outcome = match (we_accept, fcs_accepts) {
        (true, false) => Some("we-accept"),
        (false, true) => Some("we-reject"),
        (false, false) => None,
        (true, true) => (normalised_ast::normalise_parse(&ours)
            != normalised_ast::normalise_fcs_dump(&json))
        .then_some("tree"),
    };
    Verdict {
        panics: false,
        fcs_accepts,
        outcome,
        prefix_differs: our_prefix_ops(source) != fcs_prefix_ops(tmp.path(), source),
    }
}

/// Where our lex filter starts each operator it reads as a prefix
/// ([`borzoi_cst::lexfilter::FilterRun::adjacent_prefix_ops`]).
fn our_prefix_ops(source: &str) -> Vec<usize> {
    let lexed = lex_full_trivia(source, &HashSet::new());
    filter_collect(&lexed.tokens, LanguageVersion::Preview)
        .adjacent_prefix_ops
        .into_iter()
        .map(|start| usize::try_from(start).expect("a start fits in usize"))
        .collect()
}

/// Where FCS's lex filter starts each operator it reads as a prefix: each
/// `ADJACENT_PREFIX_OP`, and each `-` or `+` it joins to the number after it
/// (`-1`), which then starts the number.
fn fcs_prefix_ops(path: &Path, source: &str) -> Vec<usize> {
    fcs_terminals_at(path, source, "preview")
        .into_iter()
        .filter(|t| {
            t.name == "ADJACENT_PREFIX_OP"
                || (matches!(source.as_bytes().get(t.span.start), Some(b'-' | b'+'))
                    && NUMBERS.contains(&t.name.as_str()))
        })
        .map(|t| t.span.start)
        .collect()
}

/// The numbers FCS's lex filter joins a sign to.
const NUMBERS: &[&str] = &[
    "INT8",
    "INT16",
    "INT32",
    "INT32_DOT_DOT",
    "INT64",
    "NATIVEINT",
    "IEEE32",
    "IEEE64",
    "DECIMAL",
    "BIGNUM",
];

#[test]
fn an_operator_after_a_close_matches_fcs() {
    for &(kind, right) in UNFINISHED_RIGHTS {
        let source = format!("let a = p-{right}\n");
        let tokens: Vec<_> = borzoi_cst::lexer::lex(&source).collect();
        let [.., (Ok(Token::Op("-")), _), (Err(_), last)] = tokens.as_slice() else {
            panic!("{kind}: {source:?} isn't an operator and then an error: {tokens:?}");
        };
        assert_eq!(
            last.end,
            source.len(),
            "{kind}: the error stops short of the end"
        );
    }
    let cells = cells();
    let verdicts = par_map(cells.len(), |i| grade(&cells[i].source));
    let aims: Vec<(&AfterKeyword, &str)> = AFTER_KEYWORDS
        .iter()
        .flat_map(|after| PREFIX_CAPABLE.iter().map(move |&op| (after, op)))
        .collect();
    let missed: Vec<String> = par_map(aims.len(), |i| {
        let (after, op) = aims[i];
        let source = format!("{}\n", after.template.replace("{op}", op));
        let mut tmp = tempfile::NamedTempFile::with_suffix(".fs").expect("create tempfile");
        tmp.write_all(source.as_bytes()).expect("write source");
        let hit = fcs_terminals_at(tmp.path(), &source, "preview")
            .iter()
            .any(|t| t.name == after.terminal && source.get(t.span.clone()) == Some(after.keyword));
        (!hit).then(|| format!("{}: {source:?} has no {}", after.name, after.terminal))
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        missed.is_empty(),
        "FCS doesn't read these templates' keywords as their terminals:\n{}",
        missed.join("\n")
    );
    let panics: Vec<&str> = cells
        .iter()
        .zip(&verdicts)
        .filter(|(_, v)| v.panics)
        .map(|(c, _)| c.source.as_str())
        .collect();
    assert!(panics.is_empty(), "the parser panicked on:\n{panics:#?}");
    let wrong: Vec<String> = cells
        .iter()
        .zip(&verdicts)
        .filter(|(c, v)| {
            !c.joined_to_the_close
                && !(c.split_by_our_lexer && !v.fcs_accepts)
                && (v.prefix_differs || (v.fcs_accepts && v.outcome.is_some()))
        })
        .map(|(c, v)| {
            format!(
                "{}: {}",
                v.difference().unwrap_or_default(),
                c.source.trim_end()
            )
        })
        .collect();
    let joined_and_right: Vec<&str> = JOINED_TO_THE_CLOSE
        .iter()
        .copied()
        .filter(|op| {
            !cells.iter().zip(&verdicts).any(|(c, v)| {
                c.joined_to_the_close
                    && c.key.split(' ').nth(2) == Some(*op)
                    && v.difference().is_some()
            })
        })
        .collect();
    let split_and_right: Vec<&str> = SPLIT_BY_OUR_LEXER
        .iter()
        .copied()
        .filter(|left| {
            !cells.iter().zip(&verdicts).any(|(c, v)| {
                c.split_by_our_lexer && c.key.split(' ').nth(1) == Some(*left) && v.prefix_differs
            })
        })
        .collect();
    let manifest = Manifest::from_keyed(
        cells
            .iter()
            .zip(&verdicts)
            .filter_map(|(c, v)| v.difference().map(|d| (c.key.clone(), d))),
    )
    .expect("one line per cell");
    check(
        &manifest_path("prefix_op_after_close_grid"),
        &manifest,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all \
             prefix_op_after_close_grid::"
        ),
    );
    assert!(
        joined_and_right.is_empty(),
        "we now agree with FCS on these operators joined to a closing `>`, so take them out \
         of JOINED_TO_THE_CLOSE: {joined_and_right:?}"
    );
    assert!(
        split_and_right.is_empty(),
        "we now read the operator after these as FCS does, so take them out of \
         SPLIT_BY_OUR_LEXER: {split_and_right:?}"
    );
    assert!(
        wrong.is_empty(),
        "{} cells that FCS accepts, or where we read an operator differently, where we differ \
         from FCS:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
