//! Split F# source into tokens and byte ranges with [`lex`]. The stream
//! includes whitespace, line breaks and comments. Interpolated strings
//! alternate between [`Token::InterpString`] fragments and the tokens
//! of the expressions between braces.
//!
//! This lexer reads every branch of `#if`. To choose active branches
//! first, use [`crate::directives::lex_with_symbols`]. For the tokens
//! the parser sees after interpreting indentation, use
//! [`crate::lexfilter::filter`].

mod callbacks;
pub(crate) use callbacks::block_comment_holds_parenthesised_star;
pub(crate) mod ident;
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

/// Byte range in the original source, excluding the end offset.
pub type Span = Range<usize>;

/// Words reserved for possible future use in F#. The lexer returns
/// [`Token::Ident`] for each one. Using a bare reserved name, such as
/// `break`, produces warning FS0046 when parsed.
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

/// Whether the bare identifier `word` is one of the [`RESERVED_IDENTS`].
pub fn is_reserved_ident(word: &str) -> bool {
    RESERVED_IDENTS.contains(&word)
}

/// Why the lexer could not read a token. The accompanying byte range
/// identifies the affected text.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LexError {
    UnterminatedString,
    UnterminatedComment,
    #[default]
    Unknown,
}

impl LexError {
    /// Whether a token in this error runs to the end of the file: an
    /// unfinished string, in any of its forms, or block comment, after which
    /// FCS's lexer reads nothing but the end of the file.
    pub(crate) fn runs_to_end_of_file(self) -> bool {
        match self {
            Self::UnterminatedString | Self::UnterminatedComment => true,
            Self::Unknown => false,
        }
    }
}

/// Which part of an interpolated string a [`Token::InterpString`] covers.
///
/// For example, `$"x={x}, y={y}"` starts with a [`Self::Begin`] fragment,
/// then the identifier `x`, a [`Self::Part`] fragment, the identifier `y`
/// and a [`Self::End`] fragment. The braces belong to the fragments.
/// Only the first fragment tells you how the string is quoted.
///
/// Where present, `is_byte` records a trailing `B` in the token's range.
/// F# rejects interpolated byte strings with FS3377.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterpKind {
    /// A complete string such as `$"hello"`, with no embedded expressions.
    BeginEnd { is_byte: bool },
    /// The opening text through the first `{`, as in `$"hello {`.
    Begin,
    /// Text between two expressions, including both braces, as in `} and {`.
    Part,
    /// Text after the last expression, including its closing brace and
    /// the closing quotes, as in `} world"`.
    End { is_byte: bool },
    /// A complete triple-quoted string such as `$"""hello"""`.
    TripleBeginEnd { is_byte: bool },
    /// The opening text of a triple-quoted string, as in `$"""hello {`.
    TripleBegin,
    /// A complete verbatim string such as `$@"hello"` or `@$"hello"`.
    /// Double quotes escape a quote. Backslashes are literal.
    VerbatimBeginEnd { is_byte: bool },
    /// The opening text of a verbatim string, as in `$@"hello {`.
    VerbatimBegin,
    /// A complete string such as `$$"""hello"""`. The number of leading
    /// dollar signs, `n`, sets the number of braces required to start
    /// an expression. Shorter runs are literal text. In this form a
    /// trailing `B` is a separate identifier.
    ExtendedBeginEnd { n: usize },
    /// The opening text of a string such as `$$"""hello{{name}}"""`.
    /// The token includes the entire run of opening braces. The last
    /// `n` braces start the expression, where `n` counts the leading
    /// dollar signs. A run of at least `2 * n` braces causes FS1248.
    ExtendedBegin { n: usize },
}

/// A token from F# source. Where a variant carries a string, it borrows
/// the original spelling, including any quotes or suffixes.
#[derive(Logos, Debug, Clone, PartialEq)]
#[logos(error = LexError)]
pub enum Token<'a> {
    // ---- trivia -------------------------------------------------------------
    /// Spaces and tabs. The lexer also treats a byte-order mark at the
    /// start of a file and a `#:` line such as `#:package` as whitespace.
    /// A `#:` directive after other code still triggers FS3909.
    #[regex(r"[ \t]+")]
    #[regex(r"#:[^\n\r]*", allow_greedy = true)]
    Whitespace,

    /// One line ending (`\r\n`, `\n` or `\r`).
    #[regex(r"\r\n|\n|\r")]
    Newline,

    /// The rest of a line starting at `//`, `///` or `#!`. Check the text
    /// to tell XML documentation and script headers apart.
    #[regex(r"//[^\n\r]*", allow_greedy = true)]
    #[regex(r"#![^\n\r]*", allow_greedy = true)]
    LineComment,

    /// A `(* ... *)` comment, including any nested comments.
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
    /// One of `__SOURCE_DIRECTORY__`, `__SOURCE_FILE__` or `__LINE__`.
    /// The token holds the original name. To expand it you need the
    /// file path or the one-based line number.
    #[token("__SOURCE_DIRECTORY__")]
    #[token("__SOURCE_FILE__")]
    #[token("__LINE__")]
    KeywordString(&'a str),

    // ---- identifiers --------------------------------------------------------
    /// An unquoted F# identifier. A name starts with a letter or `_`
    /// and can include decimal digits and apostrophes. Characters
    /// outside the Basic Multilingual Plane cannot occur in a bare
    /// identifier. For example, `x²` yields the name `x` and an error.
    #[regex(
        r"[[\p{L}\p{Nl}_]&&\x{0}-\x{FFFF}][[\p{L}\p{Nl}\p{Nd}\p{Pc}\p{Mn}\p{Mc}\p{Cf}']&&\x{0}-\x{FFFF}]*",
        priority = 2
    )]
    Ident(&'a str),

    /// `` ``ident with spaces`` ``
    #[regex(r"``(?:[^`\n\r\t]|`[^`\n\r\t])+``")]
    QuotedIdent(&'a str),

    // ---- numeric literals ---------------------------------------------------
    // Logos finds where a numeric literal starts, as an `Int` over a run of
    // ASCII digits; the driver ([`interp::InterpDriver`]) then reads the whole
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

    /// A decimal integer and the range operator. For example, `1..10`
    /// starts with `IntDotDot("1..")`, followed by `Int("10")`.
    IntDotDot(&'a str),

    /// A decimal integer with no suffix.
    #[regex(r"[0-9]+")]
    Int(&'a str),

    /// A malformed number such as `1foo`, `0x1Lfoo` or `1_`. The parser
    /// reports FS1156 and reads the whole token as the integer zero.
    MalformedNumeric(&'a str),

    // ---- char & string literals --------------------------------------------
    /// A character or byte literal, including the quotes and any `B`
    /// suffix. An apostrophe can appear as `'\''` or `'''`. A character
    /// above U+FFFF is two UTF-16 units, so it can't appear in one, as in F#.
    #[regex(r#"'(\\[\\"'afvntbr]|[^\\\n\r\t\u{8}\u{10000}-\u{10FFFF}])'B?"#)]
    #[regex(r#"'\\[0-9][0-9][0-9]'B?"#)]
    #[regex(r#"'\\x[0-9A-Fa-f][0-9A-Fa-f]'B?"#)]
    #[regex(r#"'\\u[0-9A-Fa-f]{4}'B?"#)]
    #[regex(r#"'\\U[0-9A-Fa-f]{8}'B?"#)]
    Char(&'a str),

    /// A triple-quoted string. See [`Token::InterpString`] for
    /// the interpolated form.
    #[token(r#"""""#, lex_triple_string)]
    TripleString,

    /// `@"..."`. Only escape is `""`.
    #[token("@\"", lex_verbatim_string)]
    VerbatimString,

    /// `"..."`.
    #[token("\"", lex_single_string)]
    String,

    /// Part or all of an interpolated string. See [`InterpKind`] for
    /// the boundaries between text and embedded expressions.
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
    /// The opening `<@` of a typed code quotation.
    #[token("<@")]
    LQuote,
    /// `<@@` — untyped (raw) code-quotation opener.
    #[token("<@@")]
    LQuoteRaw,
    /// The closing `@>` of a typed code quotation.
    #[token("@>")]
    RQuote,
    /// `@@>` — untyped (raw) code-quotation closer.
    #[token("@@>")]
    RQuoteRaw,
    /// A typed quotation followed by a dot. The filter splits `@>.`
    /// into [`Token::RQuote`] and [`Token::Dot`].
    #[token("@>.")]
    RQuoteDot,
    /// `@@>.` — untyped variant of `RQuoteDot`.
    #[token("@@>.")]
    RQuoteRawDot,
    /// A typed quotation at the end of an anonymous record, as in
    /// `{| F = <@ 1 @>|}`. The filter splits `@>|}` into [`Token::RQuote`]
    /// and [`Token::BarRBrace`].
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

    /// A standalone apostrophe, as in the type parameter `'T`.
    #[token("'")]
    Quote,

    /// The lexer emits `Less(false)` for `<`. The filter sets the flag
    /// to `true` when `<` opens a type argument list, as in `f<int>`.
    #[token("<", |_| false, priority = 2)]
    Less(bool),

    /// The matching `>` for [`Token::Less`] follows the same convention.
    #[token(">", |_| false, priority = 2)]
    Greater(bool),

    // Limit the optional prefix to one character here. With two or
    // more, Logos can consume the start of `...` or `.?` and fail to
    // fall back to the shorter token. InterpDriver extends a match
    // when the operator actually has a longer prefix, as in `..-`.
    /// An operator without a more specific token kind. The parser
    /// determines its precedence. A run starting with `:` or made only
    /// of dots and question marks splits into punctuation tokens.
    #[regex(r"[.$?]?[!%&*+\-/<=>@^|~$][!$%&*+\-./<=>?@^|~:]*", priority = 1)]
    Op(&'a str),
}

/// Read one source file as preview F#, pairing each token or error with
/// its byte range. You can continue reading after an error.
///
/// ```
/// use borzoi_cst::lexer::{Token, lex};
///
/// let mut tokens = lex("let x = 1");
/// assert_eq!(tokens.next(), Some((Ok(Token::Let), 0..3)));
/// assert_eq!(tokens.next(), Some((Ok(Token::Whitespace), 3..4)));
/// assert_eq!(tokens.next(), Some((Ok(Token::Ident("x")), 4..5)));
/// ```
pub fn lex(src: &str) -> impl Iterator<Item = (Result<Token<'_>, LexError>, Span)> + '_ {
    interp::InterpDriver::new(src)
}
