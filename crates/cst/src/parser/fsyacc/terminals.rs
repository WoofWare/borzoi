//! The terminal stream FCS's parser reads, rebuilt from ours: the filtered
//! stream, the tokens the lex filter swallowed
//! ([`crate::lexfilter::filter_collect_swallowed`]),
//! and the token-layer rewrites FCS's lex filter makes that ours leaves to
//! the parser (the sign fold, `ADJACENT_PREFIX_OP`, `BAR_JUST_BEFORE_NULL`).
//! Each terminal is named as FsYacc's `token_to_string` names it, which is
//! [`super::tables::TERMINALS`]' spelling.
//!
//! The mapping is an exhaustive match on [`TokenKind`] and [`Virtual`], so a
//! new token kind is a compile error here. Where our stream and FCS's
//! disagree, `tests/all/fsyacc_terminals.rs` pins the source with its first
//! differing terminal.

use std::collections::HashSet;
use std::ops::Range;

use super::super::sign_fold::folds_rightward;
use crate::language_version::{LanguageFeature, LanguageVersion};
use crate::lexer::TokenKind;
use crate::lexfilter::{FilterRun, Swallowed, SwallowedKind, Virtual, filter_collect_swallowed};
use crate::tokens::{FilteredKind, FilteredTokens, RawKind, RawTokens, lex_full_trivia_at};

/// One terminal of the stream FCS's parser reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    /// Its name in [`super::tables::TERMINALS`].
    pub name: &'static str,
    /// The source it stands for: a swallowed token's copies and a block
    /// end's carry the span of the token they stand for, a context closed at
    /// the end of the file the file's last line (empty after a final line
    /// break), and the end of the file an empty span at the end.
    pub span: Range<usize>,
    /// The index in our filtered stream of the token it comes from: a
    /// dropped token's copies, the filtered token they come before; the end
    /// of the file, the stream's length. Where it lines up with our lex
    /// filter's own stream, so a difference from FCS's can be told apart
    /// from one the lex filter already makes.
    pub filtered_index: usize,
}

/// The terminals FCS's parser reads for `source` at `lang` with the
/// conditional-compilation `symbols` defined, ending with `EOF`.
pub fn terminals(source: &str, symbols: &HashSet<String>, lang: LanguageVersion) -> Vec<Terminal> {
    let raw = lex_full_trivia_at(source, symbols, lang).tokens;
    let (run, swallowed) = filter_collect_swallowed(&raw, lang);
    terminals_of(&raw, &run, &swallowed, lang)
}

/// [`terminals`] over a lexed and filtered source, with the tokens the
/// filter swallowed from it.
pub fn terminals_of(
    raw: &RawTokens<'_>,
    run: &FilterRun<'_>,
    swallowed: &[Swallowed],
    lang: LanguageVersion,
) -> Vec<Terminal> {
    let filtered = &run.tokens;
    let mut out = Vec::new();
    let mut swallowed = swallowed.iter().peekable();
    let mut i = 0;
    loop {
        let mark = out.len();
        let here = i;
        while let Some(s) = swallowed.next_if(|s| s.filtered_index <= i) {
            let (coming_soon, is_here) = match s.kind {
                SwallowedKind::RParen => ("RPAREN_COMING_SOON", "RPAREN_IS_HERE"),
                SwallowedKind::RBrace => ("RBRACE_COMING_SOON", "RBRACE_IS_HERE"),
                SwallowedKind::Type => ("TYPE_COMING_SOON", "TYPE_IS_HERE"),
                SwallowedKind::Module => ("MODULE_COMING_SOON", "MODULE_IS_HERE"),
            };
            push_coming_soon(&mut out, coming_soon, is_here, raw.span(s.raw_index));
        }
        if i >= filtered.len() {
            for t in &mut out[mark..] {
                t.filtered_index = here;
            }
            break;
        }
        let span = filtered.span(i);
        match filtered.kind(i) {
            FilteredKind::Virtual(v) => {
                match virtual_terminal(v) {
                    VirtualTerminal::One(name) => out.push(Terminal {
                        filtered_index: 0,
                        name,
                        span: span.clone(),
                    }),
                    VirtualTerminal::BlockEnd => push_coming_soon(
                        &mut out,
                        "OBLOCKEND_COMING_SOON",
                        "OBLOCKEND_IS_HERE",
                        span.clone(),
                    ),
                }
                // A relabel the filter keeps the raw token behind (`OWITH`,
                // `JOIN_IN`): FCS's parser reads the relabel alone.
                if relabels(v)
                    && i + 1 < filtered.len()
                    && matches!(filtered.kind(i + 1), FilteredKind::Token(_))
                    && filtered.span(i + 1) == span
                {
                    i += 1;
                }
            }
            FilteredKind::Token(TokenKind::Op)
                if folds_rightward(filtered, i) && !after_atomic_end(&out, raw, span.start) =>
            {
                // FCS folds the adjacent sign into the literal
                // (LexFilter.fs:2716): one literal terminal over both.
                let FilteredKind::Token(literal) = filtered.kind(i + 1) else {
                    unreachable!("a sign folds into a literal token")
                };
                let folded = span.start..filtered.span(i + 1).end;
                for name in token_terminals(literal, filtered.text(i + 1)) {
                    out.push(Terminal {
                        filtered_index: 0,
                        name,
                        span: folded.clone(),
                    });
                }
                i += 1;
            }
            FilteredKind::Token(kind) => {
                if is_adjacent_prefix(&out, raw, filtered, i, kind) {
                    out.push(Terminal {
                        filtered_index: 0,
                        name: "ADJACENT_PREFIX_OP",
                        span,
                    });
                } else if kind == TokenKind::Bar
                    && lang.supports(LanguageFeature::NullnessChecking)
                    && next_significant(raw, span.end).map(|j| raw.kind(j))
                        == Some(RawKind::Lexed(TokenKind::Null))
                {
                    out.push(Terminal {
                        filtered_index: 0,
                        name: "BAR_JUST_BEFORE_NULL",
                        span,
                    });
                } else if kind == TokenKind::Op && is_typar_tail(raw, filtered, i) {
                    out.push(Terminal {
                        filtered_index: 0,
                        name: typar_tail_terminal(filtered.text(i)),
                        span,
                    });
                } else {
                    for name in token_terminals(kind, filtered.text(i)) {
                        out.push(Terminal {
                            filtered_index: 0,
                            name,
                            span: span.clone(),
                        });
                    }
                }
            }
            FilteredKind::TyparLess => out.push(Terminal {
                filtered_index: 0,
                name: "LESS",
                span,
            }),
            FilteredKind::TyparGreater => out.push(Terminal {
                filtered_index: 0,
                name: "GREATER",
                span,
            }),
            FilteredKind::UnknownToken => out.push(Terminal {
                filtered_index: 0,
                name: "LEX_FAILURE",
                span,
            }),
            // FCS's lexer reports an unterminated string or comment and
            // hands the lex filter the end of the file, which closes the
            // open contexts: the block ends our filter writes after the
            // error token, before the `EOF` below.
            FilteredKind::UnterminatedString | FilteredKind::UnterminatedComment => {}
        }
        for t in &mut out[mark..] {
            t.filtered_index = here;
        }
        i += 1;
    }
    // The contexts FCS's lex filter closes at the end of input end there with
    // a span over the file's last line: empty after a final line break, the
    // whole line when the file ends without one. Only a line feed starts a
    // line, and the first line starts after a byte-order mark. Every
    // terminal ours writes at the end of the file, empty, is one of those.
    // `EOF` itself is empty.
    let source = raw.source();
    let end = source.len();
    let first_line = if source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let last_line = source.rfind('\n').map_or(first_line, |at| at + 1);
    for t in &mut out {
        if t.span == (end..end) && closes_a_context(t.name) {
            t.span = last_line..end;
        }
    }
    out.push(Terminal {
        filtered_index: filtered.len(),
        name: "EOF",
        span: end..end,
    });
    out
}

/// Whether `name` is a token FCS's lex filter writes when it closes a
/// context (`endTokenForACtxt`, LexFilter.fs:1527), with a block end's
/// copies: the ones that take the last line's span at the end of input.
fn closes_a_context(name: &str) -> bool {
    matches!(
        name,
        "OEND"
            | "ODECLEND"
            | "OBLOCKEND_COMING_SOON"
            | "OBLOCKEND_IS_HERE"
            | "ORIGHT_BLOCK_END"
            | "OBLOCKSEP"
    )
}

/// FCS's outer lex filter's replacement for a `)`, `}` or `OBLOCKEND`: six
/// look-ahead copies, then the token itself.
fn push_coming_soon(
    out: &mut Vec<Terminal>,
    coming_soon: &'static str,
    is_here: &'static str,
    span: Range<usize>,
) {
    for _ in 0..6 {
        out.push(Terminal {
            filtered_index: 0,
            name: coming_soon,
            span: span.clone(),
        });
    }
    out.push(Terminal {
        filtered_index: 0,
        name: is_here,
        span,
    });
}

/// What a virtual token reaches FCS's parser as.
enum VirtualTerminal {
    One(&'static str),
    /// `OBLOCKEND`, which the outer lex filter replaces with its copies.
    BlockEnd,
}

fn virtual_terminal(v: Virtual) -> VirtualTerminal {
    VirtualTerminal::One(match v {
        Virtual::Let => "OLET",
        Virtual::Binder => "OBINDER",
        Virtual::AndBang => "OAND_BANG",
        Virtual::BlockBegin => "OBLOCKBEGIN",
        Virtual::BlockEnd => return VirtualTerminal::BlockEnd,
        Virtual::DeclEnd => "ODECLEND",
        Virtual::BlockSep => "OBLOCKSEP",
        Virtual::Do => "ODO",
        Virtual::DoBang => "ODO_BANG",
        Virtual::Then => "OTHEN",
        Virtual::Else => "OELSE",
        Virtual::Fun => "OFUN",
        Virtual::Function => "OFUNCTION",
        Virtual::Lazy => "OLAZY",
        Virtual::Assert => "OASSERT",
        Virtual::End => "OEND",
        Virtual::With => "OWITH",
        Virtual::JoinIn => "JOIN_IN",
        Virtual::InterfaceMember => "OINTERFACE_MEMBER",
        Virtual::RightBlockEnd => "ORIGHT_BLOCK_END",
        Virtual::HighPrecedenceTyApp => "HIGH_PRECEDENCE_TYAPP",
        Virtual::HighPrecedenceParenApp => "HIGH_PRECEDENCE_PAREN_APP",
        Virtual::HighPrecedenceBrackApp => "HIGH_PRECEDENCE_BRACK_APP",
    })
}

/// Whether `v` replaces the raw token at its span, rather than being
/// inserted between tokens.
fn relabels(v: Virtual) -> bool {
    matches!(
        v,
        Virtual::Let
            | Virtual::Binder
            | Virtual::AndBang
            | Virtual::Do
            | Virtual::DoBang
            | Virtual::Then
            | Virtual::Else
            | Virtual::Fun
            | Virtual::Function
            | Virtual::Lazy
            | Virtual::Assert
            | Virtual::With
            | Virtual::JoinIn
            | Virtual::InterfaceMember
    )
}

/// FCS's `ADJACENT_PREFIX_OP` rewrite (LexFilter.fs:2716): a `-`, `+`,
/// `+.`, `-.`, `%`, `%%`, `&` or `&&` whose next token is adjacent to it and
/// that is not glued to the end of an atomic expression before it, when it
/// does not fold into a literal (the caller tries the fold first).
fn is_adjacent_prefix(
    out: &[Terminal],
    raw: &RawTokens<'_>,
    filtered: &FilteredTokens<'_>,
    i: usize,
    kind: TokenKind,
) -> bool {
    let candidate = match kind {
        TokenKind::Op => matches!(filtered.text(i), "-" | "+" | "+." | "-." | "%" | "%%"),
        TokenKind::Amp | TokenKind::AmpAmp => true,
        _ => false,
    };
    if !candidate {
        return false;
    }
    let span = filtered.span(i);
    next_token_is_adjacent(raw, span.end) && !after_atomic_end(out, raw, span.start)
}

/// FCS's `prevWasAtomicEnd && lastTokenPos = startOfThisToken`
/// (LexFilter.fs:2713): the last token FCS's lex filter returned, which
/// `out` ends with (a swallowed `)` or `}` stands behind its copies as
/// itself), is an atomic expression end (`isAtomicExprEndToken`), and the
/// last token FCS's lexer read ends at `start`. The token returned is the
/// one after the filter's rewrites: `@>|}` ends with `BAR_RBRACE`, a
/// byte-suffixed interpolated string is `BYTEARRAY`.
fn after_atomic_end(out: &[Terminal], raw: &RawTokens<'_>, start: usize) -> bool {
    let returned = out.last().map(|t| match t.name {
        "RPAREN_IS_HERE" => "RPAREN",
        "RBRACE_IS_HERE" => "RBRACE",
        name => name,
    });
    let atomic = returned.is_some_and(|name| {
        matches!(
            name,
            "IDENT"
                | "INT8"
                | "INT16"
                | "INT32"
                | "INT64"
                | "NATIVEINT"
                | "UINT8"
                | "UINT16"
                | "UINT32"
                | "UINT64"
                | "UNATIVEINT"
                | "DECIMAL"
                | "BIGNUM"
                | "STRING"
                | "BYTEARRAY"
                | "CHAR"
                | "IEEE32"
                | "IEEE64"
                | "RPAREN"
                | "RBRACK"
                | "RBRACE"
                | "BAR_RBRACE"
                | "BAR_RBRACK"
                | "END"
                | "NULL"
                | "FALSE"
                | "TRUE"
                | "UNDERSCORE"
        )
    });
    let lexed_last = (0..raw.count_ending_by(start))
        .rev()
        .find(|&j| significant(raw.kind(j)));
    atomic && lexed_last.is_some_and(|j| raw.span(j).end == start)
}

/// Whether filtered token `i` is what follows the `>`s split off an operator
/// that closes a type application (`f<int>?+x`): it starts inside a raw
/// token, after a `>` of the split.
fn is_typar_tail(raw: &RawTokens<'_>, filtered: &FilteredTokens<'_>, i: usize) -> bool {
    // By the raw operator, not the filtered token before it: block ends can
    // come between the `>`s and the rest when the `>` is dedented.
    let start = filtered.span(i).start;
    let Some(j) = raw.count_starting_before(start).checked_sub(1) else {
        return false;
    };
    let op = raw.span(j);
    op.end > start && raw.source()[op.start..start].bytes().all(|b| b == b'>')
}

/// The terminal FCS's `TyparsCloseOp` (LexFilter.fs:543) makes of the text
/// after the `>`s it splits off: a few texts exactly, then by the leading
/// characters, without skipping a leading `.`, `$` or `?` as lex.fsl's rules
/// do (`?+` is PREFIX_OP, `$+` INFIX_COMPARE_OP). Our filter splits the
/// rest only where FCS's pattern names it.
fn typar_tail_terminal(text: &str) -> &'static str {
    match text {
        "-" => return "MINUS",
        "*" => return "STAR",
        "%" | "%%" => return "PERCENT_OP",
        _ => {}
    }
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| text.starts_with(p));
    if starts(&["=", "!=", "<", ">", "$"]) {
        "INFIX_COMPARE_OP"
    } else if starts(&["&"]) {
        "INFIX_AMP_OP"
    } else if starts(&["|"]) {
        "INFIX_BAR_OP"
    } else if starts(&["!", "?", "~"]) {
        "PREFIX_OP"
    } else if starts(&["@", "^"]) {
        "INFIX_AT_HAT_OP"
    } else if starts(&["+", "-"]) {
        "PLUS_MINUS_OP"
    } else if starts(&["**"]) {
        "INFIX_STAR_STAR_OP"
    } else if starts(&["*", "/", "%"]) {
        "INFIX_STAR_DIV_MOD_OP"
    } else {
        op_terminal(text)
    }
}

/// Whether the first significant raw token at or after `end` starts there.
/// An unterminated string or comment is not one: FCS's lexer hands its lex
/// filter the end of the file there.
fn next_token_is_adjacent(raw: &RawTokens<'_>, end: usize) -> bool {
    next_significant(raw, end).is_some_and(|j| {
        raw.span(j).start == end
            && !matches!(
                raw.kind(j),
                RawKind::UnterminatedString | RawKind::UnterminatedComment
            )
    })
}

/// The index of the first significant raw token at or after `end`: the next
/// token FCS's lexer reads, which its lex filter looks ahead to before
/// rewriting the stream (`|` before `null`, an adjacent prefix operator).
fn next_significant(raw: &RawTokens<'_>, end: usize) -> Option<usize> {
    (raw.count_starting_before(end)..raw.len()).find(|&j| significant(raw.kind(j)))
}

/// Whether a raw token reaches the lex filter (FCS's lexer skips the rest).
fn significant(kind: RawKind) -> bool {
    match kind {
        RawKind::Lexed(k) => !RawKind::Lexed(k).is_trivia(),
        RawKind::UnterminatedString | RawKind::UnterminatedComment | RawKind::UnknownToken => true,
        RawKind::HashLine
        | RawKind::WarnDirective
        | RawKind::HashIf
        | RawKind::HashElse
        | RawKind::HashElif
        | RawKind::HashEndif
        | RawKind::InactiveCode => false,
    }
}

/// The terminals FCS's lexer and lex filter make of a token of `kind` with
/// text `text`: one, but two for the quotation closers the lex filter
/// splits (LexFilter.fs:2700, 2770).
fn token_terminals(kind: TokenKind, text: &str) -> Vec<&'static str> {
    let one = match kind {
        // Trivia never reaches the filtered stream.
        TokenKind::Whitespace
        | TokenKind::Newline
        | TokenKind::LineComment
        | TokenKind::BlockComment => {
            unreachable!("the lex filter passes no trivia")
        }
        TokenKind::And => "AND",
        TokenKind::As => "AS",
        TokenKind::Assert => "ASSERT",
        TokenKind::Base => "BASE",
        TokenKind::Begin => "BEGIN",
        TokenKind::Class => "CLASS",
        TokenKind::Do => "DO",
        TokenKind::Done => "DONE",
        TokenKind::DownTo => "DOWNTO",
        TokenKind::Else => "ELSE",
        TokenKind::End => "END",
        TokenKind::Exception => "EXCEPTION",
        TokenKind::False => "FALSE",
        TokenKind::Finally => "FINALLY",
        TokenKind::For => "FOR",
        TokenKind::Fun => "FUN",
        TokenKind::Function => "FUNCTION",
        TokenKind::If => "IF",
        TokenKind::In => "IN",
        TokenKind::Inherit => "INHERIT",
        TokenKind::Lazy => "LAZY",
        TokenKind::Let | TokenKind::Use => "LET",
        TokenKind::Match => "MATCH",
        TokenKind::Mod => "INFIX_STAR_DIV_MOD_OP",
        TokenKind::Module => "MODULE",
        TokenKind::Mutable => "MUTABLE",
        TokenKind::New => "NEW",
        TokenKind::Of => "OF",
        TokenKind::Open => "OPEN",
        TokenKind::Or => "OR",
        TokenKind::Private => "PRIVATE",
        TokenKind::Rec => "REC",
        TokenKind::Sig => "SIG",
        TokenKind::Struct => "STRUCT",
        TokenKind::Then => "THEN",
        TokenKind::To => "TO",
        TokenKind::True => "TRUE",
        TokenKind::Try => "TRY",
        TokenKind::Type => "TYPE",
        TokenKind::Val => "VAL",
        TokenKind::When => "WHEN",
        TokenKind::While => "WHILE",
        TokenKind::With => "WITH",
        TokenKind::Underscore => "UNDERSCORE",
        TokenKind::Abstract => "ABSTRACT",
        TokenKind::Const => "CONST",
        TokenKind::Default => "DEFAULT",
        TokenKind::Delegate => "DELEGATE",
        TokenKind::Downcast => "DOWNCAST",
        TokenKind::Elif => "ELIF",
        TokenKind::Extern => "EXTERN",
        TokenKind::Fixed => "FIXED",
        TokenKind::Global => "GLOBAL",
        TokenKind::Inline => "INLINE",
        TokenKind::Interface => "INTERFACE",
        TokenKind::Internal => "INTERNAL",
        TokenKind::Member => "MEMBER",
        TokenKind::Namespace => "NAMESPACE",
        TokenKind::Null => "NULL",
        TokenKind::Override => "OVERRIDE",
        TokenKind::Public => "PUBLIC",
        // `yield` and `return` are one token, `YIELD`, as are `yield!` and
        // `return!` (lex.fsl:343, LexHelpers.fs's keyword table).
        TokenKind::Return | TokenKind::Yield => "YIELD",
        TokenKind::Static => "STATIC",
        TokenKind::Upcast => "UPCAST",
        TokenKind::Void => "VOID",
        TokenKind::DoBang => "DO_BANG",
        TokenKind::YieldBang | TokenKind::ReturnBang => "YIELD_BANG",
        TokenKind::MatchBang => "MATCH_BANG",
        TokenKind::AndBang => "AND_BANG",
        TokenKind::LetBang | TokenKind::UseBang => "BINDER",
        TokenKind::WhileBang => "WHILE_BANG",
        TokenKind::TripleString | TokenKind::VerbatimString | TokenKind::String => {
            if text.ends_with('B') {
                "BYTEARRAY"
            } else {
                "STRING"
            }
        }
        TokenKind::LParenStarRParen => "LPAREN_STAR_RPAREN",
        TokenKind::LParen => "LPAREN",
        TokenKind::RParen => "RPAREN",
        TokenKind::LBrack => "LBRACK",
        TokenKind::RBrack => "RBRACK",
        TokenKind::LBrackBar => "LBRACK_BAR",
        TokenKind::BarRBrack => "BAR_RBRACK",
        TokenKind::LBrackLess => "LBRACK_LESS",
        TokenKind::GreaterRBrack => "GREATER_RBRACK",
        TokenKind::LQuote | TokenKind::LQuoteRaw => "LQUOTE",
        TokenKind::RQuote | TokenKind::RQuoteRaw => "RQUOTE",
        TokenKind::RQuoteDot | TokenKind::RQuoteRawDot => return vec!["RQUOTE", "DOT"],
        TokenKind::RQuoteBarRBrace | TokenKind::RQuoteRawBarRBrace => {
            return vec!["RQUOTE", "BAR_RBRACE"];
        }
        TokenKind::LBrace => "LBRACE",
        TokenKind::RBrace => "RBRACE",
        TokenKind::LBraceBar => "LBRACE_BAR",
        TokenKind::BarRBrace => "BAR_RBRACE",
        TokenKind::Comma => "COMMA",
        TokenKind::SemiSemi => "SEMICOLON_SEMICOLON",
        TokenKind::Semi => "SEMICOLON",
        TokenKind::DotDotHat => "DOT_DOT_HAT",
        TokenKind::DotDotDot => "DOT_DOT_DOT",
        TokenKind::DotDot => "DOT_DOT",
        TokenKind::Dot => "DOT",
        TokenKind::ColonColon => "COLON_COLON",
        TokenKind::ColonQMarkGreater => "COLON_QMARK_GREATER",
        TokenKind::ColonQMark => "COLON_QMARK",
        TokenKind::ColonGreater => "COLON_GREATER",
        TokenKind::ColonEquals => "COLON_EQUALS",
        TokenKind::Colon => "COLON",
        TokenKind::RArrow => "RARROW",
        TokenKind::LArrow => "LARROW",
        TokenKind::Equals => "EQUALS",
        TokenKind::AmpAmp => "AMP_AMP",
        TokenKind::Amp => "AMP",
        TokenKind::BarBar => "BAR_BAR",
        TokenKind::Bar => "BAR",
        TokenKind::QMarkQMark => "QMARK_QMARK",
        TokenKind::QMark => "QMARK",
        TokenKind::Hash => "HASH",
        TokenKind::Dollar => "DOLLAR",
        // A lone `~` is lex.fsl's `RESERVED` (with an error).
        TokenKind::Tilde => "RESERVED",
        TokenKind::Quote => "QUOTE",
        TokenKind::KeywordString => "KEYWORD_STRING",
        TokenKind::Ident | TokenKind::QuotedIdent => "IDENT",
        TokenKind::XInt | TokenKind::Int => "INT32",
        TokenKind::XIntSuffixed | TokenKind::IntSuffixed => int_suffix_terminal(text),
        TokenKind::XIEEE32 | TokenKind::Float32 => "IEEE32",
        TokenKind::XIEEE64 | TokenKind::Float64 => "IEEE64",
        TokenKind::BigNum => "BIGNUM",
        TokenKind::Decimal => "DECIMAL",
        TokenKind::IntDotDot => "INT32_DOT_DOT",
        // FCS's lexer reports a malformed number and goes on with an
        // integer.
        TokenKind::MalformedNumeric => "INT32",
        // `'a'B` is a byte (lex.fsl's `UINT8`).
        TokenKind::Char => {
            if text.ends_with('B') {
                "UINT8"
            } else {
                "CHAR"
            }
        }
        TokenKind::FunkyOpName => "FUNKY_OPERATOR_NAME",
        TokenKind::Op => op_terminal(text),
        TokenKind::Less => "LESS",
        TokenKind::Greater => "GREATER",
        // FCS reports that a byte string cannot be interpolated, and reads
        // the byte-suffixed string, or its last part, as a byte array.
        TokenKind::InterpBeginEndBytes
        | TokenKind::InterpTripleBeginEndBytes
        | TokenKind::InterpVerbatimBeginEndBytes
        | TokenKind::InterpEndBytes => "BYTEARRAY",
        TokenKind::InterpBeginEnd
        | TokenKind::InterpTripleBeginEnd
        | TokenKind::InterpVerbatimBeginEnd
        | TokenKind::InterpExtendedBeginEnd => "INTERP_STRING_BEGIN_END",
        TokenKind::InterpBegin
        | TokenKind::InterpTripleBegin
        | TokenKind::InterpVerbatimBegin
        | TokenKind::InterpExtendedBegin => "INTERP_STRING_BEGIN_PART",
        TokenKind::InterpPart => "INTERP_STRING_PART",
        TokenKind::InterpEnd => "INTERP_STRING_END",
    };
    vec![one]
}

/// A suffixed integer's terminal, by its suffix (lex.fsl's `int8` …
/// `unativeint`).
fn int_suffix_terminal(text: &str) -> &'static str {
    let digits = text.trim_end_matches(['u', 'U', 'y', 's', 'l', 'L', 'n']);
    match &text[digits.len()..] {
        "y" => "INT8",
        "uy" => "UINT8",
        "s" => "INT16",
        "us" => "UINT16",
        "l" => "INT32",
        "u" | "ul" => "UINT32",
        "L" => "INT64",
        "UL" | "uL" => "UINT64",
        "n" => "NATIVEINT",
        "un" => "UNATIVEINT",
        // Not a suffix lex.fsl has: our lexer and FCS's disagree on the
        // token, and the stream comparison pins it.
        _ => "INT32",
    }
}

/// Whether an operator's text, from a point after its skipped leading
/// characters, starts one of lex.fsl's operator classes.
type StartsClass = fn(&str) -> bool;

/// An operator's terminal, by lex.fsl's rules: a few exact spellings, then
/// the first of the class rules `ignored_op_char* C op_char*` (lex.fsl:961
/// to 989, in that order) that matches, where `ignored_op_char` is `.`, `$`
/// or `?` and `C` the rule's class. A rule may skip any number of the
/// leading ignored characters, so `$!` is a comparison (`$` as its class),
/// not a prefix operator.
fn op_terminal(text: &str) -> &'static str {
    match text {
        "*" => return "STAR",
        "-" => return "MINUS",
        "%" | "%%" => return "PERCENT_OP",
        "$" => return "DOLLAR",
        _ => {}
    }
    let ignored = text.len() - text.trim_start_matches(['.', '$', '?']).len();
    // Each rule, by whether the text from a split point starts its class.
    let rules: [(&str, StartsClass); 9] = [
        ("INFIX_STAR_STAR_OP", |r| r.starts_with("**")),
        ("INFIX_STAR_DIV_MOD_OP", |r| r.starts_with(['*', '/', '%'])),
        ("PLUS_MINUS_OP", |r| r.starts_with(['+', '-'])),
        ("INFIX_AT_HAT_OP", |r| r.starts_with(['@', '^'])),
        ("INFIX_COMPARE_OP", |r| {
            r.starts_with(['=', '<', '$']) || r.starts_with("!=")
        }),
        ("INFIX_COMPARE_OP", |r| r.starts_with('>')),
        ("INFIX_AMP_OP", |r| r.starts_with('&')),
        ("INFIX_BAR_OP", |r| r.starts_with('|')),
        ("PREFIX_OP", |r| r.starts_with(['!', '~'])),
    ];
    rules
        .iter()
        .find(|(_, starts)| (0..=ignored).any(|k| starts(&text[k..])))
        .map_or(
            // Not an operator lex.fsl has: our lexer and FCS's disagree on
            // the token, and the stream comparison pins it.
            "RESERVED",
            |(name, _)| name,
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(source: &str) -> Vec<&'static str> {
        terminals(source, &HashSet::new(), LanguageVersion::DEFAULT)
            .into_iter()
            .map(|t| t.name)
            .collect()
    }

    /// The names these sources' terminals carry are FCS's. The adaptor's
    /// other names are held to FCS's where a graded source has their token
    /// (`tests/all/fsyacc_terminals.rs`).
    #[test]
    fn the_names_of_a_few_sources_are_terminals() {
        for source in [
            "let x = (1)\n",
            "let x = -1 + y\nlet s = $\"a{x}b\"\nif a then b else if c then d\n",
            "let f = function | null -> 1\nyield 1\nreturn 2\n",
            "type T = int\nmodule M = begin end\n",
        ] {
            for name in names(source) {
                assert!(
                    super::super::tables::TERMINALS.contains(&name),
                    "{name} is not a terminal"
                );
            }
        }
    }

    /// lex.fsl tries its operator rules in order, each over every number of
    /// leading `.`, `$` or `?` it may skip.
    #[test]
    fn operators_take_the_first_rule_that_matches() {
        for (op, terminal) in [
            ("$!", "INFIX_COMPARE_OP"),
            ("!", "PREFIX_OP"),
            ("!=", "INFIX_COMPARE_OP"),
            ("?>=", "INFIX_COMPARE_OP"),
            (".**", "INFIX_STAR_STAR_OP"),
            ("|>", "INFIX_BAR_OP"),
            ("<|", "INFIX_COMPARE_OP"),
            (">>=", "INFIX_COMPARE_OP"),
            ("@", "INFIX_AT_HAT_OP"),
            ("+.", "PLUS_MINUS_OP"),
            ("&&&", "INFIX_AMP_OP"),
            ("~~~", "PREFIX_OP"),
        ] {
            assert_eq!(op_terminal(op), terminal, "{op}");
        }
    }

    /// `let x = (1)`: the `)` and the block end each come as six copies and
    /// the token, as FCS's outer lex filter writes them.
    #[test]
    fn a_paren_and_a_block_end_come_with_their_copies() {
        let mut expected = vec!["OLET", "IDENT", "EQUALS", "OBLOCKBEGIN", "LPAREN", "INT32"];
        expected.extend(["RPAREN_COMING_SOON"; 6]);
        expected.push("RPAREN_IS_HERE");
        expected.extend(["OBLOCKEND_COMING_SOON"; 6]);
        expected.extend(["OBLOCKEND_IS_HERE", "ODECLEND", "EOF"]);
        assert_eq!(names("let x = (1)\n"), expected);
    }
}
