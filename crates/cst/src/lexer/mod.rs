//! Tokeniser for F# source. First slice of a port of `lex.fsl`.
//!
//! Scope:
//! - Keywords, identifiers (incl. ``backtick-quoted``), integer/float/decimal/bignum literals,
//!   strings (single, verbatim, triple) and char literals — both top-level and as
//!   embedded forms inside `(* ... *)` block comments, so closer detection isn't fooled
//!   by `*)` inside a string.
//! - Single- and (nestable) multi-line comments.
//! - The punctuation/operator table, explicit whitespace + newline tokens.
//!
//! Out of scope for now (callers should expect parser-level handling once added):
//! - Interpolated strings (`$"..."`, `$$"""..."""`)
//! - Preprocessor and `#line` directives — `#` lexes as `Hash`, and recognising
//!   `#if`/`#else`/`#endif`/`#nowarn`/`#line` is a higher-layer concern (the
//!   sequence `#` + ident or `#` + int reaches the parser intact).
//! - `<@ @>` / `<@@ @@>` code-quotation markers
//! - XML doc comments as a distinct token (`///` is currently emitted as `LineComment`)
//! - The full operator-classification taxonomy from `lex.fsl`
//!   (`INFIX_STAR_STAR_OP`, `INFIX_AT_HAT_OP`, etc.) — emitted as `Op(&str)` for now.
//!
//! The token stream is offside-aware-ready: whitespace and newlines are first-class tokens
//! so that a future `LexFilter` port can drive indentation handling without re-tokenising.

mod callbacks;
pub mod interp;
mod kind;
mod numeric;
pub use numeric::is_malformed_numeric;
#[cfg(test)]
mod tests;

use callbacks::{
    lex_block_comment, lex_interp_extended_opener, lex_interp_opener, lex_interp_triple_opener,
    lex_interp_verbatim_opener, lex_single_string, lex_triple_string, lex_verbatim_string,
};
use logos::Logos;
use std::ops::Range;

pub use kind::TokenKind;

pub type Span = Range<usize>;

/// F#'s ML-compatibility *reserved words*: identifiers the language keeps
/// reserved for possible future use. FCS's keyword table maps each to a
/// `RESERVED` token, but `KeywordOrIdentifierToken` immediately turns that back
/// into an ordinary `IDENT` after emitting an FS0046 *warning* ("The identifier
/// '…' is reserved for future use by F#"); the parser therefore only ever sees
/// an identifier and `ParseHadErrors` stays `false`
/// (`dotnet/fsharp/src/Compiler/SyntaxTree/LexHelpers.fs`).
///
/// We mirror that by lexing these as plain [`Token::Ident`]; the FS0046 warning
/// is recovered by a lexeme scan over the token stream (`reserved_ident_diagnostics`
/// in the parser layer). Kept in source-sorted order for readability — callers
/// use [`is_reserved_ident`] rather than assuming an order.
pub const RESERVED_IDENTS: &[&str] = &[
    "break",
    "checked",
    "component",
    "constraint",
    "continue",
    "fori",
    "include",
    "mixin",
    "parallel",
    "params",
    "process",
    "protected",
    "pure",
    "sealed",
    "tailcall",
    "trait",
    "virtual",
];

/// Is `word` one of F#'s ML-compatibility [`RESERVED_IDENTS`] — a bare
/// identifier that FCS accepts with an FS0046 warning?
pub fn is_reserved_ident(word: &str) -> bool {
    RESERVED_IDENTS.contains(&word)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LexError {
    UnterminatedString,
    UnterminatedComment,
    #[default]
    Unknown,
}

/// Which fragment of an interpolated string a [`Token::InterpString`] represents.
///
/// FCS has four distinct tokens for these (`INTERP_STRING_BEGIN_END`,
/// `INTERP_STRING_BEGIN`, `INTERP_STRING_PART`, `INTERP_STRING_END`,
/// `pars.fsy:7055-7092`); the public `FSharpLexer` API collapses all four to
/// `FSharpTokenKind.String` (`ServiceLexing.fs:1573-1577`). We use a single
/// `Token::InterpString` variant carrying this discriminator because Logos
/// can't dispatch one `#[token("$\"")]` regex to multiple variants — but the
/// driver layer also synthesises `Part`/`End` after a fill closes, so the
/// 4-way enum is the natural shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterpKind {
    /// `$"hello"` — bare single-quoted interpolated string with no `{` fills.
    /// Lexer-emitted. FCS: `INTERP_STRING_BEGIN_END` with
    /// `SynStringKind.Regular`. Span covers `$"..."` inclusive of quotes.
    ///
    /// `is_byte` records a trailing `B` suffix (`$"hello"B`). FCS rejects
    /// interpolated byte strings (FS3377) and downgrades the token to a
    /// `BYTEARRAY`; we keep the byte fact here and let the parser recover
    /// to `SynConst.Bytes` with the diagnostic (detected in
    /// `callbacks::lex_interp_opener`).
    BeginEnd { is_byte: bool },
    /// `$"hello {` — opener of a single-quoted interpolated string with at
    /// least one fill. Lexer-emitted. Span includes the opening `$"` *and*
    /// the trailing `{`. FCS: `INTERP_STRING_BEGIN` with
    /// `SynStringKind.Regular`. No byte suffix is possible at an opener.
    Begin,
    /// `} world {` — closer of one fill, opener of the next, in a multi-fill
    /// chain. Driver-emitted only (Logos never sees this in isolation). Span
    /// includes the bracketing `}` *and* `{`. FCS: `INTERP_STRING_PART`.
    /// Style-agnostic: the same variant is synthesised for single- and
    /// triple-quoted parents; the driver carries the style on its frame
    /// stack rather than encoding it on every continuation token. A `Part`
    /// reopens a fill rather than closing the string, so it never carries a
    /// byte suffix.
    Part,
    /// `} world"` — closer of the final fill. Driver-emitted only. Span
    /// includes the bracketing `}` and the closing `"` (single-quoted) or
    /// `"""` (triple-quoted), plus a trailing `B` when `is_byte`. Same
    /// style-agnostic note as `Part`. FCS: `INTERP_STRING_END`. `is_byte`
    /// records a `}…"B` / `}…"""B` closer; FCS has no recovery for a byte
    /// suffix on a fill-bearing interp string, so the parser emits FS3377
    /// but keeps the ordinary interp shape.
    End { is_byte: bool },
    /// `$"""hello"""` — bare triple-quoted interpolated string with no
    /// `{` fills. Lexer-emitted. Distinct from `BeginEnd` so the parser
    /// can attach `SynStringKind.TripleQuote` and the fragment decoder
    /// can strip the 4-byte / 3-byte delimiters. `is_byte` records a
    /// trailing `B` (`$"""hello"""B`); see `BeginEnd`.
    TripleBeginEnd { is_byte: bool },
    /// `$"""hello {` — opener of a triple-quoted interp with at least one
    /// fill. Lexer-emitted. Span includes the opening `$"""` *and* the
    /// trailing `{`. Continuation tokens (`Part`/`End`) carry no style
    /// flag — the driver knows from the matching frame. No byte suffix at
    /// an opener.
    TripleBegin,
    /// `$@"hello"` / `@$"hello"` — bare verbatim interpolated string with
    /// no `{` fills. Lexer-emitted. FCS lexes the `$@"` / `@$"` opener
    /// (`lex.fsl:687`) to `LexerStringStyle.Verbatim`; the resulting
    /// `SynExpr.InterpolatedString` carries `SynStringKind.Verbatim`.
    /// Verbatim bodies use the `""`→`"` quote escape and have no backslash
    /// escapes. Span covers `$@"..."` inclusive of the opener and closer.
    ///
    /// `is_byte` records a trailing `B` (`$@"hello"B`); FCS rejects it
    /// (FS3377) and recovers `SynConst.Bytes(_, SynByteStringKind.Verbatim,
    /// _)` — see `BeginEnd`.
    VerbatimBeginEnd { is_byte: bool },
    /// `$@"hello {` / `@$"hello {` — opener of a verbatim interpolated
    /// string with at least one fill. Lexer-emitted. Span includes the
    /// opening `$@"` / `@$"` *and* the trailing `{`. Continuation tokens
    /// (`Part`/`End`) carry no style flag — the driver knows from the
    /// matching frame. No byte suffix at an opener. There is no
    /// triple-quoted verbatim interp (the `@` makes it single-`"`-delimited
    /// with the `""` escape).
    VerbatimBegin,
    /// `$$"""hello"""` (and `$$$"""…"""`, …) — bare extended (bracket-count)
    /// interpolated string with no fills. Lexer-emitted. FCS's
    /// `('$'+) '"' '"' '"'` rule (`lex.fsl:620`) fires for **N≥2** leading
    /// `$`; `n` records that count (the *interpolation delimiter length* —
    /// the number of `{` that open a fill and `}` that close it). The body
    /// is triple-like (closer `"""`, newlines content, no backslash escape)
    /// but with **no** `{{`/`}}` digraph: a `{`/`}` run shorter than `n` is
    /// literal content. The AST kind is `SynStringKind.TripleQuote`
    /// (`lex.fsl:1645`) — extended is not distinguished from `$"""…"""` in
    /// the tree. Unlike single/triple/verbatim interp, a trailing `B` is
    /// **not** a byte suffix (the `extendedInterpolatedString` closer at
    /// `lex.fsl:1641` has no byte arm), so there is no `is_byte` here — the
    /// `B` lexes as a separate identifier.
    ExtendedBeginEnd { n: usize },
    /// `$$"""hello{{` (and `$$$"""…{{{`, …) — opener of an extended interp
    /// string with at least one fill. Lexer-emitted. `n` is the delimiter
    /// length (count of leading `$`). Span includes the opening `$$"""` *and*
    /// the whole opening `{`-run (run ≥ `n`; the leading `run-n` braces are
    /// literal content, the last `n` open the fill — or, for a run ≥ `2n`,
    /// all are consumed and the parser emits FS1248). Continuation tokens
    /// (`Part`/`End`) carry no style flag — the driver knows `n` from the
    /// matching frame.
    ExtendedBegin { n: usize },
}

#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(error = LexError)]
pub enum Token<'a> {
    // ---- trivia -------------------------------------------------------------
    /// Spaces and tabs. A byte-order mark as the file's first character is
    /// whitespace too, with the spaces and tabs after it: the driver
    /// ([`interp::InterpDriver`]) emits it, since Logos has no file-start
    /// anchor. Anywhere else a mark is FCS's `\Cf`: part of an identifier it
    /// follows, and otherwise an unexpected character.
    ///
    /// A `#:` line (`#:package …`, RFC FS-1337) is whitespace too, as FCS's
    /// lexer reads `"#:" anystring` at every language version, so nothing that
    /// reads comments (the XML-doc collector, say) sees it. FCS reports FS3909
    /// when one does not start its line (the parser's
    /// `colon_directive_diagnostics`).
    #[regex(r"[ \t]+")]
    #[regex(r"#:[^\n\r]*", allow_greedy = true)]
    Whitespace,

    #[regex(r"\r\n|\n|\r")]
    Newline,

    /// `// ...` and `/// ...` to end-of-line. We don't distinguish XML doc
    /// comments yet; both forms lex to the same token. Using a regex that
    /// covers the whole line (rather than a `//` literal + callback) ensures
    /// we beat the generic `Op` regex on lines that start with `//<` etc.
    ///
    /// `#! ...` shebang lines on `.fsx` scripts are also folded in here. See
    /// `lex.fsl` (`"#!" op_char*` → routes to `singleLineComment`). The token
    /// is a comment at any position, as FCS's is, since Logos has no
    /// positional anchor; the directive driver reports the error FCS gives a
    /// shebang that is not at the file's start
    /// ([`PreprocError::ShebangNotFirst`](crate::directives::PreprocError::ShebangNotFirst)).
    #[regex(r"//[^\n\r]*", allow_greedy = true)]
    #[regex(r"#![^\n\r]*", allow_greedy = true)]
    LineComment,

    #[token("(*", lex_block_comment)]
    BlockComment,

    // ---- keywords (ALWAYS) --------------------------------------------------
    #[token("and")]
    And,
    #[token("as")]
    As,
    #[token("assert")]
    Assert,
    #[token("base")]
    Base,
    #[token("begin")]
    Begin,
    #[token("class")]
    Class,
    #[token("do")]
    Do,
    #[token("done")]
    Done,
    #[token("downto")]
    DownTo,
    #[token("else")]
    Else,
    #[token("end")]
    End,
    #[token("exception")]
    Exception,
    #[token("false")]
    False,
    #[token("finally")]
    Finally,
    #[token("for")]
    For,
    #[token("fun")]
    Fun,
    #[token("function")]
    Function,
    #[token("if")]
    If,
    #[token("in")]
    In,
    #[token("inherit")]
    Inherit,
    #[token("lazy")]
    Lazy,
    #[token("let")]
    Let,
    #[token("match")]
    Match,
    #[token("mod")]
    Mod,
    #[token("module")]
    Module,
    #[token("mutable")]
    Mutable,
    #[token("new")]
    New,
    #[token("of")]
    Of,
    #[token("open")]
    Open,
    #[token("or")]
    Or,
    #[token("private")]
    Private,
    #[token("rec")]
    Rec,
    #[token("sig")]
    Sig,
    #[token("struct")]
    Struct,
    #[token("then")]
    Then,
    #[token("to")]
    To,
    #[token("true")]
    True,
    #[token("try")]
    Try,
    #[token("type")]
    Type,
    #[token("val")]
    Val,
    #[token("when")]
    When,
    #[token("while")]
    While,
    #[token("with")]
    With,
    #[token("_", priority = 3)]
    Underscore,

    // ---- keywords (F#-specific) --------------------------------------------
    #[token("abstract")]
    Abstract,
    #[token("const")]
    Const,
    #[token("default")]
    Default,
    #[token("delegate")]
    Delegate,
    #[token("downcast")]
    Downcast,
    #[token("elif")]
    Elif,
    #[token("extern")]
    Extern,
    #[token("fixed")]
    Fixed,
    #[token("global")]
    Global,
    #[token("inline")]
    Inline,
    #[token("interface")]
    Interface,
    #[token("internal")]
    Internal,
    #[token("member")]
    Member,
    #[token("namespace")]
    Namespace,
    #[token("null")]
    Null,
    #[token("override")]
    Override,
    #[token("public")]
    Public,
    #[token("return")]
    Return,
    #[token("static")]
    Static,
    #[token("upcast")]
    Upcast,
    #[token("use")]
    Use,
    #[token("void")]
    Void,
    #[token("yield")]
    Yield,

    // ---- bang forms --------------------------------------------------------
    #[token("do!")]
    DoBang,
    #[token("yield!")]
    YieldBang,
    #[token("return!")]
    ReturnBang,
    #[token("match!")]
    MatchBang,
    #[token("and!")]
    AndBang,
    #[token("let!")]
    LetBang,
    #[token("use!")]
    UseBang,
    #[token("while!")]
    WhileBang,

    // ---- keyword strings ---------------------------------------------------
    /// `__SOURCE_DIRECTORY__`, `__SOURCE_FILE__`, `__LINE__` — three magic
    /// identifiers that FCS surfaces as `KEYWORD_STRING` rather than `IDENT`
    /// (`LexHelpers.fs:434-436`). At parse time they expand to the literal
    /// source directory / file / line; FCS substitutes the value via
    /// `getSourceIdentifierValue` while lexing. We only emit the source
    /// spelling — substitution is the consumer's job, since byte spans alone
    /// don't carry the file path or 1-based line.
    ///
    /// The literals are length 20 / 16 / 8, all longer than the explicit
    /// `priority = 2` on `Ident`, so logos picks the keyword-string variant
    /// without further hinting.
    #[token("__SOURCE_DIRECTORY__")]
    #[token("__SOURCE_FILE__")]
    #[token("__LINE__")]
    KeywordString(&'a str),

    /// FCS's nine `__token_*` words, the last rows of its keyword table
    /// (`LexHelpers.fs`, "for prototyping and explaining offside rule"): each
    /// lexes as the offside or grammar token it names (`__token_ODO` as
    /// `ODO`, `__token_constraint` as `CONSTRAINT`), never as an identifier.
    /// We model no grammar for them, so every use is a parse error over the
    /// word (the parser's `offside_keyword_diagnostics`). Like
    /// [`Token::KeywordString`], the literals beat the identifier regex on
    /// length; with a glued `!` or `#` the identifier is longer and wins, as
    /// in FCS.
    #[token("__token_OBLOCKSEP")]
    #[token("__token_OWITH")]
    #[token("__token_ODECLEND")]
    #[token("__token_OTHEN")]
    #[token("__token_OELSE")]
    #[token("__token_OEND")]
    #[token("__token_ODO")]
    #[token("__token_OLET")]
    #[token("__token_constraint")]
    OffsideKeyword(&'a str),

    // ---- identifiers --------------------------------------------------------
    /// Unicode-aware identifier matching `ident_start_char ident_char*` from
    /// `lex.fsl`: a start of `letter | '_'`, then any of `letter`, `digit`,
    /// `\Pc`, `\Mn`, `\Mc`, `\Cf` and `'`, where `letter` is `\Lu \Ll \Lt \Lm
    /// \Lo \Nl` and `digit` is `\Nd` (not `\No`: `x²` is the identifier `x`
    /// and an unexpected character). Both classes are BMP-only: fslex classes
    /// UTF-16 code units, so a supplementary-plane character is a surrogate
    /// pair, two `\Cs` units, which `lex.fsl` reads as one unexpected
    /// character (`surrogateChar surrogateChar`) and which here is a lex error
    /// over the whole character. `lexer_ident_class_grid`'s sweeps hold both
    /// classes to FCS over every non-ASCII BMP character. We use
    /// `priority = 2` so keyword tokens (literal `#[token("...")]`) win on
    /// length ties.
    ///
    /// One `!` or `#` glued to the end is part of the lexeme: `lex.fsl`'s
    /// `ident '!'` and `ident '#'` rules take the identifier and its suffix as
    /// one `IDENT` (`foo!`, `foo#`) and report FS1141 over it (the parser's
    /// `ident_suffix_diagnostics`). The identifier may be a keyword's spelling
    /// (`if!` is the identifier `if!`), since the longest match wins. The
    /// spellings FCS reads otherwise are this enum's fixed `!` tokens
    /// ([`Token::DoBang`] … [`Token::WhileBang`]), which win the length tie;
    /// among them `let!` and `use!` are FCS's `BINDER`, which its `ident '!'`
    /// rule makes of `let` and `use`. After a `#` whose `lex.fsl` rule takes
    /// the letters glued after it (`#ifdef!`), the driver gives the suffix
    /// back (`crate::directives::driver`'s `split_after_hash`).
    #[regex(
        r"[[\p{L}\p{Nl}_]&&\x{0}-\x{FFFF}][[\p{L}\p{Nl}\p{Nd}\p{Pc}\p{Mn}\p{Mc}\p{Cf}']&&\x{0}-\x{FFFF}]*[!#]?",
        priority = 2
    )]
    Ident(&'a str),

    /// `` ``ident with spaces`` ``
    #[regex(r"``(?:[^`\n\r\t]|`[^`\n\r\t])+``")]
    QuotedIdent(&'a str),

    // ---- numeric literals ---------------------------------------------------
    // Logos finds where a numeric literal starts, as an `Int` over a run of
    // `lex.fsl` `digit`s (`\Nd`, BMP only); the driver ([`interp::InterpDriver`]) then reads the whole
    // lexeme from there with `numeric::scan_numeric`, FCS's longest match
    // over `lex.fsl`'s numeric rules, and emits the variant below it lexes to.
    // So no other numeric variant has a regex.
    /// `0xCAFEBABE`, `0b1010`, `0o755` (`xint`).
    XInt(&'a str),

    /// A suffixed radix integer (`0x..L`, `0x..un`, …).
    XIntSuffixed(&'a str),

    /// `xieee32`, `0x...lf`, in any of the three radixes.
    XIEEE32(&'a str),
    /// `xieee64`, `0x...LF`.
    XIEEE64(&'a str),

    /// A suffixed decimal integer (`1y`, `1uy`, … `1UL`).
    IntSuffixed(&'a str),

    /// `123I`, `42N` — arbitrary-precision / numeric-literal suffixes.
    BigNum(&'a str),

    /// `1.0m`, `1m`, `1e10m` — `System.Decimal`.
    Decimal(&'a str),

    /// `1.0f`, `1.0e5f`, `1f` — IEEE32.
    Float32(&'a str),

    /// `1.0`, `1.`, `1e10`, `1.5e-3` — IEEE64.
    Float64(&'a str),

    /// `int '..'` — decimal int immediately followed by the range operator,
    /// `lex.fsl`'s `INT32_DOT_DOT`: `1..10` is `IntDotDot("1..")`, `Int("10")`.
    IntDotDot(&'a str),

    /// Bare decimal integer (`int`). Logos's match is where every numeric
    /// literal starts (see above); the driver replaces it with the lexeme.
    #[regex(r"[\p{Nd}&&\x{0}-\x{FFFF}]+")]
    Int(&'a str),

    /// FCS's malformed numeric literal: a numeric literal glued to identifier
    /// characters, `(int | xint | float) ident_char+`, where that is longer
    /// than every well-formed reading (`1foo`, `1.0ffoo`, `0x1Lfoo`, `1_`,
    /// `1.ToString`). FCS lexes it as an `INT32` of value `0` and reports
    /// FS1156 over it, so the parser reads it wherever it reads an `Int32`
    /// literal, and the FS1156 is a lexical diagnostic of the parse.
    MalformedNumeric(&'a str),

    // ---- char & string literals --------------------------------------------
    /// `'a'`, `'\n'`, `'\\'`, `'''` (apostrophe), `'\000'` (trigraph),
    /// `'\x7F'`, `'ꯍ'`, `'\U0001F600'`, plus the byte forms `'a'B`.
    ///
    /// The unescaped body class mirrors FCS's `lex.fsl:305` `char` rule
    /// (`[^'\\''\n''\r''\t''\b']`): it excludes backslash, the layout chars
    /// (newline, CR, tab), and backspace (U+0008) — but *not* the apostrophe,
    /// so `'''` is the char literal for `'` (the middle `'` is an ordinary
    /// body char). An escaped apostrophe (`'\''`) matches the first alternative.
    #[regex(r#"'(\\[\\"'afvntbr]|[^\\\n\r\t\u{8}])'B?"#)]
    #[regex(r#"'\\[0-9][0-9][0-9]'B?"#)]
    #[regex(r#"'\\x[0-9A-Fa-f][0-9A-Fa-f]'B?"#)]
    #[regex(r#"'\\u[0-9A-Fa-f]{4}'B?"#)]
    #[regex(r#"'\\U[0-9A-Fa-f]{8}'B?"#)]
    Char(&'a str),

    /// `"""..."""`. The triple-quoted *interpolated* form `$"""..."""`
    /// is routed separately to [`Token::InterpString`] via
    /// `lex_interp_triple_opener` (Logos's longest-literal-wins
    /// resolves the ambiguity between `$"""` and `$"`).
    #[token(r#"""""#, lex_triple_string)]
    TripleString,

    /// `@"..."`. Only escape is `""`.
    #[token("@\"", lex_verbatim_string)]
    VerbatimString,

    /// `"..."`.
    #[token("\"", lex_single_string)]
    String,

    /// Interpolated-string fragment. The [`InterpKind`] payload
    /// distinguishes the FCS shapes recognised by the lexer + driver
    /// (`BeginEnd`, `Begin`, `Part`, `End`, `TripleBeginEnd`,
    /// `TripleBegin`, `VerbatimBeginEnd`, `VerbatimBegin`,
    /// `ExtendedBeginEnd`, `ExtendedBegin`); see the `InterpKind` doc. The
    /// Logos arms below emit openers only — single-quoted (`$"`) →
    /// `BeginEnd` or `Begin`; triple-quoted (`$"""`) → `TripleBeginEnd` or
    /// `TripleBegin`; verbatim (`$@"` / `@$"`) → `VerbatimBeginEnd` or
    /// `VerbatimBegin`; extended (`$$"""`, ≥2 `$`) → `ExtendedBeginEnd` or
    /// `ExtendedBegin`. `Part` and `End` are constructed by the `interp`
    /// state-machine wrapper
    /// around the raw Logos stream — they fire when a fill's matching `}`
    /// is observed in the parent expression stream, at which point the
    /// wrapper byte-walks the next string fragment without re-engaging
    /// Logos. The continuation variants are style-agnostic; the driver's
    /// frame stack carries the style so the byte-walker can pick the
    /// right closer and escape rules.
    ///
    /// Logos's longest-literal-wins rule routes `$"""` to
    /// `lex_interp_triple_opener` in preference to the `$"` arm, and the
    /// 3-char `$@"` / `@$"` verbatim literals beat the 1-char `$`
    /// (`Dollar`) and the `@`/`@$` `Op` regex run. Longer dollar runs
    /// (`$$"""…`, `$$$"""…`, …) take the bracket-count "extended
    /// interpolation" arm: the `\$\$+"""` regex (≥2 `$` then `"""`) beats
    /// both the 1-`$` `$"""` literal (it requires exactly one `$`) and the
    /// `Op("$$")` run (anchored on `"""`, so `$$x` / `$$ ` keep their
    /// `Op`/`Dollar` lexing) → `ExtendedBeginEnd` or `ExtendedBegin`.
    #[token("$\"\"\"", lex_interp_triple_opener)]
    #[token("$\"", lex_interp_opener)]
    #[token("$@\"", lex_interp_verbatim_opener)]
    #[token("@$\"", lex_interp_verbatim_opener)]
    #[regex("\\$\\$+\"\"\"", lex_interp_extended_opener)]
    InterpString(InterpKind),

    // ---- punctuation --------------------------------------------------------
    #[token("(*)")]
    LParenStarRParen,
    #[token("(")]
    LParen,
    #[token(")")]
    RParen,
    #[token("[")]
    LBrack,
    #[token("]")]
    RBrack,
    #[token("[|")]
    LBrackBar,
    #[token("|]")]
    BarRBrack,
    #[token("[<")]
    LBrackLess,
    #[token(">]")]
    GreaterRBrack,
    /// `<@` — typed code-quotation opener. Wins over `Op` (priority 2 > 1).
    /// Shorter than `LQuoteRaw`, so logos maximal-munch selects `LQuoteRaw`
    /// when the next char is `@` (i.e. `<@@`).
    #[token("<@")]
    LQuote,
    /// `<@@` — untyped (raw) code-quotation opener.
    #[token("<@@")]
    LQuoteRaw,
    /// `@>` — typed code-quotation closer (emitted in the filtered stream).
    /// Loses to `Op` when followed immediately by another op character (e.g.
    /// `@>.`), so compound forms `@>.` / `@>|}` are separate tokens below.
    #[token("@>")]
    RQuote,
    /// `@@>` — untyped (raw) code-quotation closer.
    #[token("@@>")]
    RQuoteRaw,
    /// `@>.` — typed closer immediately followed by `.`. FCS's `lex.fsl` emits
    /// this as `RQUOTE_DOT`; `LexFilter` splits it back into `RQUOTE` + `DOT`.
    /// We match the full 3-char string so logos doesn't prefer `Op("@>.")`.
    #[token("@>.")]
    RQuoteDot,
    /// `@@>.` — untyped variant of `RQuoteDot`.
    #[token("@@>.")]
    RQuoteRawDot,
    /// `@>|}` — typed closer inside an anonymous-record expression
    /// (`{| F = <@ 1 @>|}`). FCS emits `RQUOTE_BAR_RBRACE`; we split it into
    /// `RQUOTE` + `BAR_RBRACE` in the lexfilter.
    #[token("@>|}")]
    RQuoteBarRBrace,
    /// `@@>|}` — untyped variant of `RQuoteBarRBrace`.
    #[token("@@>|}")]
    RQuoteRawBarRBrace,
    #[token("{")]
    LBrace,
    #[token("}")]
    RBrace,
    #[token("{|")]
    LBraceBar,
    #[token("|}")]
    BarRBrace,
    #[token(",")]
    Comma,
    #[token(";;")]
    SemiSemi,
    #[token(";")]
    Semi,
    #[token("..^")]
    DotDotHat,
    /// `...` — FCS's `DOT_DOT_DOT`, the record-spread token, lexed at every
    /// language version (`lex.fsl`). Three dots are never an operator.
    #[token("...")]
    DotDotDot,
    #[token("..")]
    DotDot,
    /// F# "funky operator names" — fixed identifier-like operator forms that
    /// can appear in declarations such as `let (.()) x = ...` or
    /// `abstract (.[]) : ...`. `lex.fsl` emits these as `FUNKY_OPERATOR_NAME`
    /// in one bite; without them, `.[]` lexes as `Dot LBrack RBrack`, which
    /// a parser couldn't match against an operator-name production.
    #[token(".[]")]
    #[token(".[]<-")]
    #[token(".()")]
    #[token(".()<-")]
    #[token(".[,]")]
    #[token(".[,]<-")]
    #[token(".[,,]")]
    #[token(".[,,]<-")]
    #[token(".[,,,]")]
    #[token(".[,,,]<-")]
    #[token(".[..]")]
    #[token(".[..,..]")]
    #[token(".[..,..,..]")]
    #[token(".[..,..,..,..]")]
    FunkyOpName(&'a str),
    #[token(".")]
    Dot,
    #[token("::")]
    ColonColon,
    #[token(":?>")]
    ColonQMarkGreater,
    #[token(":?")]
    ColonQMark,
    #[token(":>")]
    ColonGreater,
    #[token(":=")]
    ColonEquals,
    #[token(":")]
    Colon,
    #[token("->")]
    RArrow,
    #[token("<-")]
    LArrow,
    #[token("=")]
    Equals,
    #[token("&&")]
    AmpAmp,
    #[token("&")]
    Amp,
    #[token("||")]
    BarBar,
    #[token("|")]
    Bar,
    #[token("??")]
    QMarkQMark,
    #[token("?")]
    QMark,
    #[token("#")]
    Hash,
    #[token("$")]
    Dollar,
    #[token("~")]
    Tilde,

    /// Standalone `'`. Used in F# type parameter names like `'T`, `'a`. The
    /// `Char` regex consumes proper character literals (`'a'`) before this
    /// fires, so `'` only matches here when it doesn't start a char literal.
    #[token("'")]
    Quote,

    /// Bare `<`. The bool payload mirrors FCS's `LESS of bool`: `false` at lex
    /// time (the lexer doesn't know the context), promoted to `true` by the
    /// lexfilter's `peek_adjacent_typars` when the `<` opens a generic type
    /// application (`f<int>`, `list<string>`). The parser dispatches on the
    /// bool. Explicit `priority = 2` because a single-char `#[token]` would
    /// otherwise tie the `Op` regex's `priority = 1` and logos would refuse
    /// to choose. Multi-char compounds (`<=`, `<-`, `<@`, `[<`) win by length.
    #[token("<", |_| false, priority = 2)]
    Less(bool),

    /// Bare `>`. See [`Token::Less`] for the bool payload semantics. Same priority
    /// reasoning. Multi-char compounds (`>=`, `>>`, `>]`, `->`) win by length.
    #[token(">", |_| false, priority = 2)]
    Greater(bool),

    /// Any other run of operator characters. Loses to specific tokens above
    /// when the lengths tie, otherwise wins by being longer. Classification
    /// into the `INFIX_*` precedence buckets is the parser layer's job.
    ///
    /// Mirrors lex.fsl's general-operator grammar `ignored_op_char* SIG op_char*`
    /// (lines 970-986): an optional `ignored_op_char` (`. $ ?`), then one
    /// *significant* char (the SIG class — every op_char except `:`/`.`/`?`),
    /// then any op_chars (`:` included as a *trailing* char). It deliberately
    /// does NOT match a run starting with `:` (those form the fixed
    /// `Colon`/`ColonColon`/… tokens) nor a run of pure `ignored_op_char`s
    /// (those are `Dot`/`DotDot`/`QMark`/…), so `::!`, `:^`, `...`, `?.` split
    /// exactly as FCS splits them instead of over-munching into one `Op`.
    /// `$` is in both classes — in lex.fsl it is both an `ignored_op_char` and
    /// an `INFIX_COMPARE_OP` head.
    ///
    /// The leading `ignored_op_char` is bounded to *one* (lex.fsl allows `*`):
    /// an unbounded run lets logos greedily consume a pure-dot prefix (`...`)
    /// into a dead, non-accepting path and then fail to fall back to the
    /// shorter `DotDot` accept (it errors instead of splitting). Capping at one
    /// keeps the dead path ≤1 char — never longer than the `DotDot`/`QMarkQMark`
    /// (length-2) accept — so logos always falls back. Unbounded, `*` lex-errors
    /// on `...`, and a 2-char bound re-introduces errors on mixed runs like `.?`
    /// (dead path of 2 with no length-2 token to fall back to). One is the safe
    /// maximum. An operator with two or more leading ignored chars (`..-`, `..|`, `.?+`) is read
    /// whole by the driver instead ([`interp::InterpDriver`]), which extends the
    /// shorter token Logos finds at its start to the operator FCS reads.
    #[regex(r"[.$?]?[!%&*+\-/<=>@^|~$][!$%&*+\-./<=>?@^|~:]*", priority = 1)]
    Op(&'a str),
}

/// Whether a block comment's text (from its `(*` to its `*)`) holds `(*)`
/// where FCS's `comment` rule matches it, outside the comment's strings and
/// character literals. That is where FCS adds an XML doc grab point at once,
/// so a `///` block before such a comment documents nothing after it.
pub(crate) fn block_comment_holds_star_operator(text: &str) -> bool {
    text.strip_prefix("(*")
        .is_some_and(|body| callbacks::scan_block_comment(body.as_bytes()).holds_star_operator)
}

/// Iterate `(Result<Token, LexError>, Span)` over `src`.
///
/// The stream is interp-aware: when the Logos lexer emits
/// `Token::InterpString(InterpKind::Begin)`, a small state-machine wrapper
/// tracks `{`/`}` nesting through the following fill, then takes over
/// byte-walking the next string fragment and emits `InterpString(Part)` or
/// `InterpString(End)` as appropriate. The wrapper is otherwise a transparent
/// pass-through over the raw Logos stream.
pub fn lex(src: &str) -> impl Iterator<Item = (Result<Token<'_>, LexError>, Span)> + '_ {
    interp::InterpDriver::new(src)
}
