//! A `#` directive's arguments are FCS's `hashDirectiveArg` (`pars.fsy:499`):
//! a `string`, an `INT32`, an `IDENT`, a `pathOp` (`A.B`, `(+)`, `A.(|B|_|)`)
//! or a `sourceIdentifier`. After them FCS's `moduleDefns` lets a module
//! definition follow on the same line (`#I "/tmp" let x = 1`), and any other
//! token is a syntax error.
//!
//! The grid draws one sample of every token kind the lexer has
//! ([`sample`], which a new [`TokenKind`] must extend), and a few paths, as a
//! directive's only argument, before and after a string, before and after
//! a path, and with `(1)` or `[1]` glued after it, on the directive's own
//! line with a declaration on the next. A source FCS accepts must be ours
//! exactly: verdict, diagnostics (span and severity) and tree.
//!
//! What follows a directive's arguments is the declaration loop's question,
//! not this grid's. So the grid also draws, after a few directives
//! ([`HEADS`], `#light` and `#indent` among them), module definitions and
//! other followers on the directive's line or indented on the next
//! ([`FOLLOWERS`], [`DEFINITIONS`], and the samples in
//! [`DEFINITION_STARTS`]), and holds those cells to `main`, not to FCS.
//!
//! Every cell is held to `main` in what it gets wrong. In
//! `tests/manifests/hash_directive_args_grid.txt` it pins each cell that
//! accepts a source FCS rejects, that loses the declaration on the next line
//! (or keeps it as other than a `let`) where FCS rejects, or, among the
//! followers, that differs from a source FCS accepts. Each of those lines
//! must be in `hash_directive_args_grid.base.txt`, which
//! `tools/cst-grid-base.sh` writes from `main`'s parser.

use std::io::Write;
use std::ops::Range;

use borzoi_cst::lexer::{TokenKind, lex};
use borzoi_oracle_harness::manifest::{Manifest, UPDATE_ENV};
use tempfile::NamedTempFile;

use crate::common::recovery::our_units;
use crate::common::{
    fcs_all_diagnostics, fcs_ast_batch, fcs_parse_had_errors, normalised_ast, par_map,
};

/// A source text whose tokens include `kind`, or `None` for the trivia
/// kinds, which are not tokens the parser sees. The `match` names every kind,
/// so a kind the lexer gains must be given a sample here.
fn sample(kind: TokenKind) -> Option<&'static str> {
    use TokenKind as K;
    Some(match kind {
        K::Whitespace | K::Newline | K::LineComment | K::BlockComment => return None,
        K::And => "and",
        K::As => "as",
        K::Assert => "assert",
        K::Base => "base",
        K::Begin => "begin",
        K::Class => "class",
        K::Do => "do",
        K::Done => "done",
        K::DownTo => "downto",
        K::Else => "else",
        K::End => "end",
        K::Exception => "exception",
        K::False => "false",
        K::Finally => "finally",
        K::For => "for",
        K::Fun => "fun",
        K::Function => "function",
        K::If => "if",
        K::In => "in",
        K::Inherit => "inherit",
        K::Lazy => "lazy",
        K::Let => "let",
        K::Match => "match",
        K::Mod => "mod",
        K::Module => "module",
        K::Mutable => "mutable",
        K::New => "new",
        K::Of => "of",
        K::Open => "open",
        K::Or => "or",
        K::Private => "private",
        K::Rec => "rec",
        K::Sig => "sig",
        K::Struct => "struct",
        K::Then => "then",
        K::To => "to",
        K::True => "true",
        K::Try => "try",
        K::Type => "type",
        K::Val => "val",
        K::When => "when",
        K::While => "while",
        K::With => "with",
        K::Underscore => "_",
        K::Abstract => "abstract",
        K::Const => "const",
        K::Default => "default",
        K::Delegate => "delegate",
        K::Downcast => "downcast",
        K::Elif => "elif",
        K::Extern => "extern",
        K::Fixed => "fixed",
        K::Global => "global",
        K::Inline => "inline",
        K::Interface => "interface",
        K::Internal => "internal",
        K::Member => "member",
        K::Namespace => "namespace",
        K::Null => "null",
        K::Override => "override",
        K::Public => "public",
        K::Return => "return",
        K::Static => "static",
        K::Upcast => "upcast",
        K::Use => "use",
        K::Void => "void",
        K::Yield => "yield",
        K::DoBang => "do!",
        K::YieldBang => "yield!",
        K::ReturnBang => "return!",
        K::MatchBang => "match!",
        K::AndBang => "and!",
        K::LetBang => "let!",
        K::UseBang => "use!",
        K::WhileBang => "while!",
        K::TripleString => "\"\"\"s\"\"\"",
        K::VerbatimString => "@\"s\"",
        K::String => "\"s\"",
        K::LParenStarRParen => "(*)",
        K::LParen => "(",
        K::RParen => ")",
        K::LBrack => "[",
        K::RBrack => "]",
        K::LBrackBar => "[|",
        K::BarRBrack => "|]",
        K::LBrackLess => "[<",
        K::GreaterRBrack => ">]",
        K::LQuote => "<@",
        K::LQuoteRaw => "<@@",
        K::RQuote => "@>",
        K::RQuoteRaw => "@@>",
        K::RQuoteDot => "@>.",
        K::RQuoteRawDot => "@@>.",
        K::RQuoteBarRBrace => "@>|}",
        K::RQuoteRawBarRBrace => "@@>|}",
        K::LBrace => "{",
        K::RBrace => "}",
        K::LBraceBar => "{|",
        K::BarRBrace => "|}",
        K::Comma => ",",
        K::SemiSemi => ";;",
        K::Semi => ";",
        K::DotDotHat => "..^",
        K::DotDotDot => "...",
        K::DotDot => "..",
        K::Dot => ".",
        K::ColonColon => "::",
        K::ColonQMarkGreater => ":?>",
        K::ColonQMark => ":?",
        K::ColonGreater => ":>",
        K::ColonEquals => ":=",
        K::Colon => ":",
        K::RArrow => "->",
        K::LArrow => "<-",
        K::Equals => "=",
        K::AmpAmp => "&&",
        K::Amp => "&",
        K::BarBar => "||",
        K::Bar => "|",
        K::QMarkQMark => "??",
        K::QMark => "?",
        K::Hash => "#",
        K::Dollar => "$",
        K::Tilde => "~",
        K::Quote => "'",
        K::KeywordString => "__SOURCE_DIRECTORY__",
        K::Ident => "x",
        K::QuotedIdent => "``a b``",
        K::XInt => "0x1",
        K::XIntSuffixed => "0x1L",
        K::XIEEE32 => "0x1lf",
        K::XIEEE64 => "0x1LF",
        K::IntSuffixed => "1L",
        K::BigNum => "1I",
        K::Decimal => "1m",
        K::Float32 => "1.0f",
        K::Float64 => "1.5",
        K::IntDotDot => "1..",
        K::Int => "1",
        K::MalformedNumeric => "1x",
        K::Char => "'a'",
        K::FunkyOpName => ".[]",
        K::Op => "+",
        K::Less => "<",
        K::Greater => ">",
        K::InterpBeginEnd => "$\"s\"",
        K::InterpBeginEndBytes => "$\"s\"B",
        K::InterpBegin | K::InterpEnd => "$\"a{1}b\"",
        K::InterpPart => "$\"a{1}b{2}c\"",
        K::InterpEndBytes => "$\"a{1}b\"B",
        K::InterpTripleBeginEnd => "$\"\"\"s\"\"\"",
        K::InterpTripleBeginEndBytes => "$\"\"\"s\"\"\"B",
        K::InterpTripleBegin => "$\"\"\"a{1}b\"\"\"",
        K::InterpVerbatimBeginEnd => "$@\"s\"",
        K::InterpVerbatimBeginEndBytes => "$@\"s\"B",
        K::InterpVerbatimBegin => "$@\"a{1}b\"",
        K::InterpExtendedBeginEnd => "$$\"\"\"s\"\"\"",
        K::InterpExtendedBegin => "$$\"\"\"a{{1}}b\"\"\"",
    })
}

/// Arguments beside the token samples: the other spellings of each
/// `hashDirectiveArg` (FCS's `pathOp` in each of its forms, the other source
/// identifiers, an `INT32` with its `l` suffix and in other radixes), the
/// `INT32` look-alikes FCS rejects, and a byte string, which is not a
/// `string`.
const EXTRA_ARGS: &[&str] = &[
    "A.B",
    "A.B.C",
    "``a b``.C",
    "A .B",
    "A. B",
    "A.",
    "A.1",
    "A.\"s\"",
    "(+)",
    "( * )",
    "(|A|_|)",
    "A.(+)",
    "A.(*)",
    "A.( * )",
    "A.(|A|B|)",
    "A.B.(+)",
    "__SOURCE_FILE__",
    "__LINE__",
    "1l",
    "0x1l",
    "0o7",
    "0b1l",
    "1_000",
    "-1",
    "-1l",
    "2147483648",
    "2147483648l",
    "2_147_483_648",
    "02147483648",
    "2147483649",
    "1u",
    "1y",
    "1UL",
    "\"s\"B",
    "@\"s\"B",
];

/// The positions an argument is drawn in, `N` standing for it.
const SHAPES: &[&str] = &[
    "#foo N",
    "#foo N \"hi\"",
    "#foo \"hi\" N",
    "#foo N A.B",
    "#foo A.B N",
    "#foo N(1)",
    "#foo N[1]",
];

/// The directives [`FOLLOWERS`] are drawn after: with no argument, with
/// arguments the parser has always read, and with each kind of argument it
/// reads now (a path, an `l`-suffixed `INT32`, an operator name); and the
/// directives FCS's lexer consumes (`#light`, `#indent`), with a space before
/// the name as a directive it does not consume.
const HEADS: &[&str] = &[
    "#foo",
    "#foo \"hi\"",
    "#foo A.B",
    "#foo 1l",
    "#foo (+)",
    "#light",
    "#light \"on\"",
    "#indent",
    "#indent \"off\"",
    "# light",
];

/// What follows a directive in a [`HEADS`] cell: nothing; each of
/// [`DEFINITIONS`] on its line; an expression on its line; or something on
/// the next line, indented past the directive, or after a comment that ends
/// on the next line.
const FOLLOWERS: &[&str] = &[
    "",
    " let y = 1 in y",
    " [<A>] ()",
    " (1)",
    "(1)",
    " 1 + 2",
    " (+)",
    "\n  do ()",
    "\n  let y = 1",
    "\n  1",
    " (*\n*) let y = 1 in y",
];

/// Module definitions, which FCS's `moduleDefns` lets follow a directive on
/// its own line (`#I "/tmp" let x = 1`).
const DEFINITIONS: &[&str] = &[
    "let y = 1",
    "let rec f () = ()",
    "type T = int",
    "type A.B",
    "open System",
    "module M = begin end",
    "module M = N",
    "exception E",
    "[<A>] let y = 1",
    "do ()",
    "#bar",
    "#bar \"s\"",
    "extern void f()",
];

/// The token samples that start a module definition. In a cell with one of
/// these after the directive, what is graded is the definition, not an
/// argument.
const DEFINITION_STARTS: &[&str] = &[
    "let",
    "type",
    "module",
    "open",
    "exception",
    "do",
    "extern",
    "[<",
    "#",
    "namespace",
];

/// The declaration on the line after the directive.
const NEXT: &str = "let x = 0\n";

fn temp_source(source: &str) -> NamedTempFile {
    let mut tmp = tempfile::Builder::new()
        .prefix("Cell")
        .suffix(".fs")
        .tempfile()
        .expect("create temp .fs file");
    tmp.write_all(source.as_bytes()).expect("write source");
    tmp
}

/// Every argument the grid draws: each sample, checked to lex to a token of
/// its kind, then [`EXTRA_ARGS`].
fn arguments() -> Vec<&'static str> {
    let mut args: Vec<&'static str> = Vec::new();
    for &kind in TokenKind::ALL {
        let Some(text) = sample(kind) else { continue };
        assert!(
            lex(text).any(|(t, _)| t.is_ok_and(|t| t.kind() == kind)),
            "the sample {text:?} for {kind:?} does not lex to a token of that kind"
        );
        if !args.contains(&text) {
            args.push(text);
        }
    }
    args.extend(EXTRA_ARGS);
    args
}

/// Whether our parse of `source` reports FCS's diagnostics (in `json`): the
/// same spans with the same severities, warnings included.
fn diagnostics_agree(
    source: &str,
    json: &str,
    parse: &borzoi_cst::parser::Parse,
) -> Result<(), String> {
    let mut fcs: Vec<(Range<usize>, String)> = fcs_all_diagnostics(json, source)
        .into_iter()
        .map(|(span, _, severity)| (span, severity))
        .collect();
    let mut ours: Vec<(Range<usize>, String)> = parse
        .errors
        .iter()
        .map(|e| (e.span.clone(), "Error".to_string()))
        .chain(
            parse
                .warnings
                .iter()
                .map(|w| (w.span.clone(), "Warning".to_string())),
        )
        .collect();
    for d in [&mut fcs, &mut ours] {
        d.sort_by(|a, b| (a.0.start, a.0.end, &a.1).cmp(&(b.0.start, b.0.end, &b.1)));
    }
    if ours != fcs {
        return Err(format!(
            "{source:?}: diagnostics differ (span, severity)\n  rust: {ours:?}\n  fcs:  {fcs:?}"
        ));
    }
    Ok(())
}

/// Whether our parse of `source`, which FCS accepts, has FCS's diagnostics
/// (in `json`) and tree.
fn matches_fcs(source: &str, json: &str, parse: &borzoi_cst::parser::Parse) -> Result<(), String> {
    diagnostics_agree(source, json, parse)?;
    let fcs = normalised_ast::normalise_fcs_dump(json);
    let Ok(rust) = crate::common::catch_unwind_silent(|| normalised_ast::normalise_parse(parse))
    else {
        return Err(format!("{source:?}: our tree does not normalise"));
    };
    if rust != fcs {
        return Err(format!(
            "{source:?}: tree differs\n  rust: {rust:?}\n  fcs:  {fcs:?}"
        ));
    }
    Ok(())
}

/// What one cell came to.
enum Graded {
    /// Both sides accept, with the same diagnostics and tree.
    Accepted,
    /// Both sides reject; `kept` says whether our tree keeps [`NEXT`] as a
    /// `let`.
    Rejected { kept: bool },
    /// FCS rejects the source and we accept it.
    AcceptsRejected,
    /// FCS accepts the source, and we reject it or differ on its diagnostics
    /// or tree.
    Diverges(String),
}

fn grade(source: &str) -> Graded {
    let tmp = temp_source(source);
    let json = fcs_ast_batch(tmp.path());
    let parse = borzoi_cst::parser::parse(source);
    let fcs_rejects = fcs_parse_had_errors(&json);
    if fcs_rejects && parse.errors.is_empty() {
        return Graded::AcceptsRejected;
    }
    if !fcs_rejects && !parse.errors.is_empty() {
        return Graded::Diverges(format!(
            "{source:?}: FCS accepts, we do not; our errors: {:?}",
            parse.errors,
        ));
    }
    if fcs_rejects {
        let next = source.len() - NEXT.len();
        let kept = our_units(&parse)
            .iter()
            .any(|u| u.key.start == next && u.key.kind == "Let" && u.range.end <= source.len());
        return Graded::Rejected { kept };
    }
    if let Err(e) = matches_fcs(source, &json, &parse) {
        return Graded::Diverges(e);
    }
    Graded::Accepted
}

#[test]
fn hash_directive_arguments_are_fcs_grammar() {
    // Each cell, and whether a module definition follows the directive on
    // its line: there the grid holds us to `main` rather than to FCS.
    let mut cells: Vec<(String, bool)> = arguments()
        .into_iter()
        .flat_map(|arg| {
            SHAPES.iter().map(move |shape| {
                (
                    format!("{}\n{NEXT}", shape.replace('N', arg)),
                    DEFINITION_STARTS.contains(&arg),
                )
            })
        })
        .chain(HEADS.iter().flat_map(|head| {
            FOLLOWERS
                .iter()
                .map(|f| f.to_string())
                .chain(DEFINITIONS.iter().map(|defn| format!(" {defn}")))
                .map(move |follower| (format!("{head}{follower}\n{NEXT}"), true))
        }))
        .collect();
    cells.sort();
    cells.dedup_by(|a, b| a.0 == b.0);
    let graded = par_map(cells.len(), |i| grade(&cells[i].0));
    let (mut accepted, mut rejected) = (0, 0);
    let mut diverges = Vec::new();
    let mut lost = Vec::new();
    for ((cell, definition), graded) in cells.iter().zip(graded) {
        match graded {
            Graded::Accepted => accepted += 1,
            Graded::Rejected { kept } => {
                rejected += 1;
                if !kept {
                    lost.push(format!("{cell:?} | loses the next declaration"));
                }
            }
            Graded::AcceptsRejected => {
                lost.push(format!("{cell:?} | accepts what FCS rejects"));
            }
            Graded::Diverges(_) if *definition => {
                lost.push(format!(
                    "{cell:?} | a definition after the directive diverges"
                ));
            }
            Graded::Diverges(e) => diverges.push(e),
        }
    }
    let actual = Manifest::from_entries(lost.clone()).expect("one line per cell");
    crate::common::corpus_manifest::check_manifest(
        "hash_directive_args_grid",
        &actual,
        &format!(
            "{UPDATE_ENV}=1 nix develop -c cargo test -p borzoi-cst --test all parser_diff_hash_directive_args_grid::"
        ),
    );
    crate::common::corpus_manifest::check_no_worse_than_base(
        "hash_directive_args_grid",
        &lost,
        &[],
    );
    // After the base check, which writes the base over `main`'s parser.
    assert!(
        diverges.is_empty(),
        "{} of {} cells diverge from FCS:\n{}",
        diverges.len(),
        cells.len(),
        diverges.join("\n"),
    );
    assert!(
        accepted > 100 && rejected > 100,
        "the grid should hold both verdicts: {accepted} accepted, {rejected} rejected"
    );
}

/// FCS's lexer consumes `#light` and `#indent` glued to the `#`, with the
/// line end or `"on"` after them, so what follows is the file's first
/// declaration: an indented expression is valid there, and an operator name
/// is an expression, not an argument. The grid's cells end in a
/// declaration, after which FCS rejects these, so they are held to FCS
/// here.
#[test]
fn lexer_consumed_directives_leave_their_line_to_the_declarations() {
    for source in [
        "#light\n  do ()\n",
        "#light\n  (+)\n",
        "#light \"on\" (+)\n",
        "#light\nlet x = 1\n",
    ] {
        let tmp = temp_source(source);
        let json = fcs_ast_batch(tmp.path());
        assert!(!fcs_parse_had_errors(&json), "FCS rejects {source:?}");
        let parse = borzoi_cst::parser::parse(source);
        assert!(parse.errors.is_empty(), "{source:?}: {:?}", parse.errors);
        if let Err(e) = matches_fcs(source, &json, &parse) {
            panic!("{e}");
        }
    }
}
