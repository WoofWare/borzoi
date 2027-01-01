//! Use [`lex_full_trivia`] to keep every byte of the source, including
//! comments, directives and code excluded by `#if`. Joining the text
//! of every entry in [`RawTokens`] recovers the original source.
//!
//! Use [`crate::lexfilter::filter_collect`] to see what the parser reads.
//! [`FilteredTokens`] omits comments and inactive code and includes tokens
//! that mark the start and end of indented blocks. Use [`LineStarts`] to
//! look up source positions in either stream.

use std::collections::HashSet;
use std::ops::{Bound, Range, RangeBounds};

use crate::directives::driver::{CoreItem, Sink};
#[cfg(feature = "token-reference")]
use crate::directives::lex_with_symbols_full_trivia_at;
use crate::directives::{LineDirectiveStore, PreprocError, Preprocessed, TriviaToken};
#[cfg(doc)]
use crate::language_version::LanguageFeature;
use crate::language_version::LanguageVersion;
use crate::lexer::{LexError, Token, TokenKind};
use crate::lexfilter::{FilteredItem, FilteredToken, Virtual};
use crate::syntax::SyntaxKind;

mod lines;

pub use lines::{LineCursor, LinePos, LineStarts};

/// A token or error paired with its byte range in the source.
pub type RawItem<'a> = (Result<TriviaToken<'a>, PreprocError>, Range<usize>);

/// How [`RawTokens`] classifies a piece of source text.
///
/// A lexer error has its own entry. A malformed directive already has a
/// token for its text, so look in [`LexedSource::preproc_errors`] for errors
/// in directives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RawKind {
    /// A token from active code ([`TriviaToken::Lexed`]).
    Lexed(TokenKind),
    /// [`TriviaToken::HashLine`].
    HashLine,
    /// [`TriviaToken::WarnDirective`].
    WarnDirective,
    /// [`TriviaToken::HashIf`].
    HashIf,
    /// [`TriviaToken::HashElse`].
    HashElse,
    /// [`TriviaToken::HashElif`].
    HashElif,
    /// [`TriviaToken::HashEndif`].
    HashEndif,
    /// [`TriviaToken::InactiveCode`].
    InactiveCode,
    /// [`LexError::UnterminatedString`] in active code.
    UnterminatedString,
    /// [`LexError::UnterminatedComment`] in active code.
    UnterminatedComment,
    /// [`LexError::Unknown`] in active code.
    UnknownToken,
}

// One dataful variant, so the trivia and error kinds live in `TokenKind`'s
// niche and a kind costs what a `u16` does.
const _: () = assert!(std::mem::size_of::<RawKind>() == 2);

impl RawKind {
    /// The kinds that are not [`RawKind::Lexed`].
    pub const NOT_LEXED: &'static [RawKind] = &[
        RawKind::HashLine,
        RawKind::WarnDirective,
        RawKind::HashIf,
        RawKind::HashElse,
        RawKind::HashElif,
        RawKind::HashEndif,
        RawKind::InactiveCode,
        RawKind::UnterminatedString,
        RawKind::UnterminatedComment,
        RawKind::UnknownToken,
    ];

    /// How the tree records whitespace, line breaks, comments,
    /// directives and inactive code. Returns `None` for a token the
    /// parser reads or for a lexer error.
    pub fn trivia_syntax_kind(self) -> Option<SyntaxKind> {
        match self {
            RawKind::Lexed(TokenKind::Whitespace) => Some(SyntaxKind::WHITESPACE),
            RawKind::Lexed(TokenKind::Newline) => Some(SyntaxKind::NEWLINE),
            RawKind::Lexed(TokenKind::LineComment) => Some(SyntaxKind::LINE_COMMENT),
            RawKind::Lexed(TokenKind::BlockComment) => Some(SyntaxKind::BLOCK_COMMENT),
            RawKind::Lexed(_) => None,
            RawKind::HashLine => Some(SyntaxKind::HASH_LINE),
            RawKind::WarnDirective => Some(SyntaxKind::WARN_DIRECTIVE),
            RawKind::HashIf => Some(SyntaxKind::HASH_IF),
            RawKind::HashElse => Some(SyntaxKind::HASH_ELSE),
            RawKind::HashElif => Some(SyntaxKind::HASH_ELIF),
            RawKind::HashEndif => Some(SyntaxKind::HASH_ENDIF),
            RawKind::InactiveCode => Some(SyntaxKind::INACTIVECODE),
            RawKind::UnterminatedString | RawKind::UnterminatedComment | RawKind::UnknownToken => {
                None
            }
        }
    }

    /// Whether an entry of this kind is trivia (see
    /// [`RawKind::trivia_syntax_kind`]).
    pub fn is_trivia(self) -> bool {
        self.trivia_syntax_kind().is_some()
    }

    /// Whether an entry of this kind is a lexer error.
    pub fn is_error(self) -> bool {
        matches!(
            self,
            RawKind::UnterminatedString | RawKind::UnterminatedComment | RawKind::UnknownToken
        )
    }

    /// The kind of a stream entry. `None` for the preprocessor errors that are
    /// not entries (see [`RawKind`]).
    fn of(res: &Result<TriviaToken<'_>, PreprocError>) -> Option<RawKind> {
        Some(match res {
            Ok(TriviaToken::Lexed(token)) => RawKind::Lexed(token.kind()),
            Ok(TriviaToken::HashLine) => RawKind::HashLine,
            Ok(TriviaToken::WarnDirective) => RawKind::WarnDirective,
            Ok(TriviaToken::HashIf) => RawKind::HashIf,
            Ok(TriviaToken::HashElse) => RawKind::HashElse,
            Ok(TriviaToken::HashElif) => RawKind::HashElif,
            Ok(TriviaToken::HashEndif) => RawKind::HashEndif,
            Ok(TriviaToken::InactiveCode) => RawKind::InactiveCode,
            Err(PreprocError::Lex(LexError::UnterminatedString)) => RawKind::UnterminatedString,
            Err(PreprocError::Lex(LexError::UnterminatedComment)) => RawKind::UnterminatedComment,
            Err(PreprocError::Lex(LexError::Unknown)) => RawKind::UnknownToken,
            Err(_) => return None,
        })
    }

    /// The stream entry of this kind whose text is `text`.
    pub(crate) fn rebuild(self, text: &str) -> Result<TriviaToken<'_>, PreprocError> {
        match self {
            RawKind::Lexed(kind) => Ok(TriviaToken::Lexed(Token::from_kind(kind, text))),
            RawKind::HashLine => Ok(TriviaToken::HashLine),
            RawKind::WarnDirective => Ok(TriviaToken::WarnDirective),
            RawKind::HashIf => Ok(TriviaToken::HashIf),
            RawKind::HashElse => Ok(TriviaToken::HashElse),
            RawKind::HashElif => Ok(TriviaToken::HashElif),
            RawKind::HashEndif => Ok(TriviaToken::HashEndif),
            RawKind::InactiveCode => Ok(TriviaToken::InactiveCode),
            RawKind::UnterminatedString => Err(PreprocError::Lex(LexError::UnterminatedString)),
            RawKind::UnterminatedComment => Err(PreprocError::Lex(LexError::UnterminatedComment)),
            RawKind::UnknownToken => Err(PreprocError::Lex(LexError::Unknown)),
        }
    }
}

/// The tokens of one source file, in order. Each byte belongs to exactly
/// one entry. [`Self::span`] gives the byte range of a token by index.
#[derive(Debug, Clone)]
pub struct RawTokens<'src> {
    source: &'src str,
    kinds: Vec<RawKind>,
    /// `starts[i]` is token `i`'s first byte; `starts[len]` is the source
    /// length, so token `i` spans `starts[i]..starts[i + 1]`.
    starts: Vec<u32>,
}

impl<'src> RawTokens<'src> {
    /// Build a table from tokens and errors in active code.
    ///
    /// Each gap becomes a single [`RawKind::InactiveCode`] entry. For
    /// example, if the preprocessor skipped a directive and the code
    /// that followed it, you cannot tell the two apart in this table.
    /// Use [`lex_full_trivia`] to keep the directives.
    ///
    /// # Panics
    ///
    /// Panics if `source` is 4 GiB or longer, or if the ranges are
    /// out of order, overlap or lie outside the source. In debug builds
    /// each token must also match the source text at its range.
    pub fn from_active(
        source: &'src str,
        items: impl IntoIterator<Item = (Result<Token<'src>, LexError>, Range<usize>)>,
    ) -> Self {
        let len = u32::try_from(source.len()).expect("a source is shorter than 4 GiB");
        let mut kinds = Vec::new();
        let mut starts = Vec::new();
        let mut covered = 0usize;
        for (res, span) in items {
            assert!(
                covered <= span.start && span.start <= span.end && span.end <= source.len(),
                "active token at {span:?} after byte {covered} of a {}-byte source",
                source.len()
            );
            if covered < span.start {
                kinds.push(RawKind::InactiveCode);
                starts.push(covered as u32);
            }
            let kind = match res {
                Ok(token) => {
                    debug_assert!(
                        Token::from_kind(token.kind(), &source[span.clone()]) == token,
                        "{token:?} at {span:?} is not rebuilt from its kind and text"
                    );
                    RawKind::Lexed(token.kind())
                }
                Err(LexError::UnterminatedString) => RawKind::UnterminatedString,
                Err(LexError::UnterminatedComment) => RawKind::UnterminatedComment,
                Err(LexError::Unknown) => RawKind::UnknownToken,
            };
            kinds.push(kind);
            starts.push(span.start as u32);
            covered = span.end;
        }
        if covered < source.len() {
            kinds.push(RawKind::InactiveCode);
            starts.push(covered as u32);
        }
        starts.push(len);
        RawTokens {
            source,
            kinds,
            starts,
        }
    }

    /// The entire source, including inactive code.
    pub fn source(&self) -> &'src str {
        self.source
    }

    /// The number of tokens.
    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    /// Whether the source has no tokens (it is empty).
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    /// Token `i`'s kind.
    pub fn kind(&self, i: usize) -> RawKind {
        self.kinds[i]
    }

    /// Token `i`'s byte span.
    pub fn span(&self, i: usize) -> Range<usize> {
        self.starts[i] as usize..self.starts[i + 1] as usize
    }

    /// Token `i`'s text.
    pub fn text(&self, i: usize) -> &'src str {
        &self.source[self.span(i)]
    }

    /// Token `i`'s lexed token, or `None` if it is directive or inactive-code
    /// trivia or a lexer error.
    pub fn token(&self, i: usize) -> Option<Token<'src>> {
        match self.kinds[i] {
            RawKind::Lexed(kind) => Some(Token::from_kind(kind, self.text(i))),
            _ => None,
        }
    }

    /// The token or error at index `i` and its byte range, or `None`
    /// past the end of the table.
    pub fn get(&self, i: usize) -> Option<RawItem<'src>> {
        (i < self.len()).then(|| self.item(i))
    }

    fn item(&self, i: usize) -> RawItem<'src> {
        let span = self.span(i);
        (self.kinds[i].rebuild(&self.source[span.clone()]), span)
    }

    /// Read a range of token indices. For example, `items(..2)`
    /// returns the first two entries.
    ///
    /// # Panics
    ///
    /// Panics if the range is reversed or extends past the end.
    pub fn items(
        &self,
        range: impl RangeBounds<usize>,
    ) -> impl DoubleEndedIterator<Item = RawItem<'src>> + ExactSizeIterator + '_ {
        let start = match range.start_bound() {
            Bound::Included(&i) => i,
            Bound::Excluded(&i) => i + 1,
            Bound::Unbounded => 0,
        };
        let end = match range.end_bound() {
            Bound::Included(&i) => i + 1,
            Bound::Excluded(&i) => i,
            Bound::Unbounded => self.len(),
        };
        assert!(
            start <= end && end <= self.len(),
            "token range {start}..{end} out of bounds for {} tokens",
            self.len()
        );
        (start..end).map(|i| self.item(i))
    }

    /// [`Self::items`] without the lexer errors: what the parser looks ahead
    /// in.
    pub(crate) fn items_past_errors(
        &self,
        range: impl RangeBounds<usize>,
    ) -> impl DoubleEndedIterator<Item = RawItem<'src>> + '_ {
        self.items(range).filter(|(entry, _)| entry.is_ok())
    }

    /// Where each token that comes right after a lexer error starts, in order.
    pub(crate) fn starts_after_errors(&self) -> Vec<usize> {
        let mut after_error = false;
        (0..self.len())
            .filter(|&i| {
                let kind = self.kind(i);
                if kind.is_trivia() {
                    return false;
                }
                std::mem::replace(&mut after_error, kind.is_error()) && !kind.is_error()
            })
            .map(|i| self.span(i).start)
            .collect()
    }

    /// How many tokens start before `byte`: the index of the first token
    /// starting at or after it (`len()` if none does).
    pub fn count_starting_before(&self, byte: usize) -> usize {
        self.starts[..self.len()].partition_point(|&start| (start as usize) < byte)
    }

    /// How many tokens end at or before `byte`: the index of the first token
    /// ending after it (`len()` if none does).
    pub fn count_ending_by(&self, byte: usize) -> usize {
        self.starts[1..].partition_point(|&end| (end as usize) <= byte)
    }

    /// Iterate over tokens and lexer errors in active code. This skips
    /// conditional compilation directives, line directives, `#nowarn` and
    /// `#warnon`. You still get the tokens for `#load` and `#r`.
    pub fn active(
        &self,
    ) -> impl Iterator<Item = (Result<Token<'src>, LexError>, Range<usize>)> + '_ {
        self.kinds
            .iter()
            .zip(self.starts.windows(2))
            .filter_map(|(&kind, bounds)| {
                let span = bounds[0] as usize..bounds[1] as usize;
                let res = match kind {
                    RawKind::Lexed(kind) => Ok(Token::from_kind(kind, &self.source[span.clone()])),
                    RawKind::UnterminatedString => Err(LexError::UnterminatedString),
                    RawKind::UnterminatedComment => Err(LexError::UnterminatedComment),
                    RawKind::UnknownToken => Err(LexError::Unknown),
                    RawKind::HashLine
                    | RawKind::WarnDirective
                    | RawKind::HashIf
                    | RawKind::HashElse
                    | RawKind::HashElif
                    | RawKind::HashEndif
                    | RawKind::InactiveCode => return None,
                };
                Some((res, span))
            })
    }
}

/// The tokens, directives and errors for one source file.
#[derive(Debug, Clone)]
pub struct LexedSource<'src> {
    /// Every byte of the source, including inactive code and comments.
    pub tokens: RawTokens<'src>,
    /// Directive errors in source order, each paired with its byte
    /// range. Use [`PreprocError::reporting_span`] to choose the range
    /// to underline.
    pub preproc_errors: Vec<(PreprocError, Range<usize>)>,
    /// Ranges where the compiler checks whether `#elif` is available.
    /// See [`crate::directives::FullTriviaDriver::elif_directives`].
    pub elif_directives: Vec<Range<usize>>,
    /// All errors in source order, including lexer errors, and the
    /// `#line` directives in active code.
    pub preprocessed: Preprocessed,
}

/// Tokenise `source` using preview F# syntax. The names in `symbols`
/// determine which branches of `#if` are active.
///
/// ```
/// use borzoi_cst::tokens::lex_full_trivia;
///
/// let source = "#if DEBUG\nlet debug = true\n#endif\n";
/// let lexed = lex_full_trivia(source, &Default::default());
/// let tokens = lexed.tokens;
/// let text: String = (0..tokens.len()).map(|i| tokens.text(i)).collect();
/// assert_eq!(text, source);
/// ```
///
/// # Panics
///
/// Panics if `source` is 4 GiB or longer or the tokens fail to cover
/// each byte exactly once. With `token-reference` enabled, also checks
/// that the table agrees with the preprocessor's iterator.
pub fn lex_full_trivia<'src>(source: &'src str, symbols: &HashSet<String>) -> LexedSource<'src> {
    lex_full_trivia_at(source, symbols, LanguageVersion::Preview)
}

/// Like [`lex_full_trivia`], using the rules for `lang`. For example,
/// before F# 8 added [`LanguageFeature::ExtendedStringInterpolation`],
/// the lexer treats `$$"""` as a `$"""` opener. This changes which
/// braces start and end an embedded expression.
///
/// # Panics
///
/// The same conditions as [`lex_full_trivia`] apply.
pub fn lex_full_trivia_at<'src>(
    source: &'src str,
    symbols: &HashSet<String>,
    lang: LanguageVersion,
) -> LexedSource<'src> {
    let mut writer = TableWriter::new(source);
    let (elif_directives, line_directives, queried_symbols) =
        crate::directives::driver::lex_full_trivia_into(source, symbols, lang, &mut writer);
    let lexed = writer.finish(elif_directives, line_directives, queried_symbols);
    #[cfg(feature = "token-reference")]
    {
        let mut driver = lex_with_symbols_full_trivia_at(source, symbols, lang);
        let mut stream: Vec<RawItem<'src>> = Vec::new();
        let mut preproc_errors = Vec::new();
        for (res, span) in driver.by_ref() {
            match res {
                Ok(_) | Err(PreprocError::Lex(_)) => stream.push((res, span)),
                Err(err) => preproc_errors.push((err, span)),
            }
        }
        let rebuilt: Vec<RawItem<'src>> = lexed.tokens.items(..).collect();
        assert!(
            rebuilt == stream
                && lexed.preproc_errors == preproc_errors
                && lexed.elif_directives == driver.elif_directives(),
            "the token table does not rebuild the driver's stream for {source:?}"
        );
        assert_eq!(
            lexed.preprocessed,
            crate::directives::preprocess_at(source, symbols, lang),
            "the full-trivia lex does not report what the swallow-mode driver does for {source:?}"
        );
    }
    lexed
}

/// The table [`lex_full_trivia`] writes, one driver item at a time.
struct TableWriter<'src> {
    source: &'src str,
    len: u32,
    kinds: Vec<RawKind>,
    starts: Vec<u32>,
    preproc_errors: Vec<(PreprocError, Range<usize>)>,
    /// Every error, entries and not, in stream order.
    errors: Vec<(PreprocError, Range<usize>)>,
    /// The end of the last entry: where the next must start.
    covered: usize,
}

impl<'src> TableWriter<'src> {
    fn new(source: &'src str) -> Self {
        TableWriter {
            source,
            len: u32::try_from(source.len()).expect("a source is shorter than 4 GiB"),
            kinds: Vec::new(),
            starts: Vec::new(),
            preproc_errors: Vec::new(),
            errors: Vec::new(),
            covered: 0,
        }
    }

    fn finish(
        mut self,
        elif_directives: Vec<Range<usize>>,
        line_directives: LineDirectiveStore,
        queried_symbols: std::collections::BTreeSet<String>,
    ) -> LexedSource<'src> {
        assert_eq!(
            self.covered,
            self.source.len(),
            "the full-trivia stream tiles the source"
        );
        self.starts.push(self.len);
        LexedSource {
            tokens: RawTokens {
                source: self.source,
                kinds: self.kinds,
                starts: self.starts,
            },
            preproc_errors: self.preproc_errors,
            elif_directives,
            preprocessed: Preprocessed {
                errors: self.errors,
                line_directives,
                queried_symbols,
            },
        }
    }
}

impl<'src> Sink<'src> for TableWriter<'src> {
    fn push(&mut self, (res, span): CoreItem<'src>) {
        if let Err(err) = &res {
            self.errors.push((err.clone(), span.clone()));
        }
        let Some(kind) = RawKind::of(&res) else {
            let Err(err) = res else {
                unreachable!("every token is an entry")
            };
            self.preproc_errors.push((err, span));
            return;
        };
        assert_eq!(
            span.start, self.covered,
            "the full-trivia stream tiles the source: {kind:?} at {span:?}"
        );
        self.kinds.push(kind);
        // In range: `span.start` is at most the source length, checked when
        // the previous entry ended there.
        self.starts.push(span.start as u32);
        self.covered = span.end;
    }
}

/// How the parser sees a token after the filter has interpreted indentation
/// and type arguments. For example, the `<` in `list<int>` can become
/// [`Self::TyparLess`] while the `<` in `x < y` stays a [`TokenKind::Less`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FilteredKind {
    /// A token from the lexer or one piece of a split token. Here
    /// [`TokenKind::Less`] and [`TokenKind::Greater`] carry `false`.
    Token(TokenKind),
    /// The `<` that opens a type argument list (`Token::Less(true)`).
    TyparLess,
    /// The `>` that closes a type argument list (`Token::Greater(true)`).
    TyparGreater,
    /// A token the filter synthesised.
    Virtual(Virtual),
    /// [`LexError::UnterminatedString`] from active code, passed through.
    UnterminatedString,
    /// [`LexError::UnterminatedComment`] from active code, passed through.
    UnterminatedComment,
    /// [`LexError::Unknown`] from active code, passed through.
    UnknownToken,
}

const _: () = assert!(std::mem::size_of::<FilteredKind>() == 4);

impl FilteredKind {
    /// The kind of a filtered-stream entry.
    ///
    /// # Panics
    ///
    /// On a trivia token, which the filter never emits.
    pub fn of(res: &Result<FilteredToken<'_>, LexError>) -> FilteredKind {
        match res {
            Ok(FilteredToken::Raw(Token::Less(true))) => FilteredKind::TyparLess,
            Ok(FilteredToken::Raw(Token::Greater(true))) => FilteredKind::TyparGreater,
            Ok(FilteredToken::Raw(token)) => {
                let kind = token.kind();
                assert!(
                    !RawKind::Lexed(kind).is_trivia(),
                    "the filtered stream holds no trivia, but has {token:?}"
                );
                FilteredKind::Token(kind)
            }
            Ok(FilteredToken::Virtual(v)) => FilteredKind::Virtual(*v),
            Err(err) => FilteredKind::of_error(*err),
        }
    }

    /// The kind of a lexer error passed through from active code.
    pub fn of_error(err: LexError) -> FilteredKind {
        match err {
            LexError::UnterminatedString => FilteredKind::UnterminatedString,
            LexError::UnterminatedComment => FilteredKind::UnterminatedComment,
            LexError::Unknown => FilteredKind::UnknownToken,
        }
    }

    /// Whether an entry of this kind is a lexer error.
    pub fn is_error(self) -> bool {
        matches!(
            self,
            FilteredKind::UnterminatedString
                | FilteredKind::UnterminatedComment
                | FilteredKind::UnknownToken
        )
    }

    /// Whether the token after one of this kind is the first of a block, or of
    /// a line of one: after an `OBLOCKBEGIN`, an `OBLOCKSEP`, or a token after
    /// which the filter opens a block with no `OBLOCKBEGIN` (a bracket or its
    /// like, and an interpolated string's hole).
    fn opens_a_line(self) -> bool {
        matches!(
            self,
            FilteredKind::Virtual(Virtual::BlockBegin | Virtual::BlockSep)
                | FilteredKind::TyparLess
                | FilteredKind::Token(
                    TokenKind::LParen
                        | TokenKind::LBrack
                        | TokenKind::LBrackBar
                        | TokenKind::LBrace
                        | TokenKind::LBraceBar
                        | TokenKind::Begin
                        | TokenKind::Sig
                        | TokenKind::LQuote
                        | TokenKind::LQuoteRaw
                        | TokenKind::InterpBegin
                        | TokenKind::InterpPart
                        | TokenKind::InterpTripleBegin
                        | TokenKind::InterpVerbatimBegin
                        | TokenKind::InterpExtendedBegin
                )
        )
    }

    /// The filtered-stream entry of this kind whose text is `text`.
    pub fn rebuild(self, text: &str) -> Result<FilteredToken<'_>, LexError> {
        self.rebuild_with(|| text)
    }

    /// Rebuild a token or error, asking for source text only when the
    /// token came from the lexer. Use this if you would otherwise slice
    /// the source at the range of a virtual token. That range can start
    /// inside a multibyte character.
    #[inline]
    pub fn rebuild_with<'a>(
        self,
        text: impl FnOnce() -> &'a str,
    ) -> Result<FilteredToken<'a>, LexError> {
        match self {
            FilteredKind::Token(kind) => Ok(FilteredToken::Raw(Token::from_kind(kind, text()))),
            FilteredKind::TyparLess => Ok(FilteredToken::Raw(Token::Less(true))),
            FilteredKind::TyparGreater => Ok(FilteredToken::Raw(Token::Greater(true))),
            FilteredKind::Virtual(v) => Ok(FilteredToken::Virtual(v)),
            FilteredKind::UnterminatedString => Err(LexError::UnterminatedString),
            FilteredKind::UnterminatedComment => Err(LexError::UnterminatedComment),
            FilteredKind::UnknownToken => Err(LexError::Unknown),
        }
    }
}

/// The tokens and lexer errors the parser reads.
///
/// After filtering, two tokens may overlap, as when the filter splits
/// `@>|}`. A virtual token can have an empty range, share its neighbour's
/// range or start inside a multibyte character. Use [`Self::get`] to
/// read an arbitrary entry safely.
#[derive(Debug, Clone)]
pub struct FilteredTokens<'src> {
    source: &'src str,
    kinds: Vec<FilteredKind>,
    starts: Vec<u32>,
    ends: Vec<u32>,
}

impl<'src> FilteredTokens<'src> {
    /// An empty table over `source`.
    ///
    /// # Panics
    ///
    /// If `source` is 4 GiB or longer (the table holds `u32` offsets).
    pub fn new(source: &'src str) -> Self {
        Self::with_capacity(source, 0)
    }

    pub(crate) fn with_capacity(source: &'src str, tokens: usize) -> Self {
        assert!(
            u32::try_from(source.len()).is_ok(),
            "a source is shorter than 4 GiB"
        );
        FilteredTokens {
            source,
            kinds: Vec::with_capacity(tokens),
            starts: Vec::with_capacity(tokens),
            ends: Vec::with_capacity(tokens),
        }
    }

    /// The table of `items`, over `source`. Panics as [`FilteredTokens::new`]
    /// and [`FilteredTokens::push`] do.
    pub fn from_items(
        source: &'src str,
        items: impl IntoIterator<Item = FilteredItem<'src>>,
    ) -> Self {
        let mut table = FilteredTokens::new(source);
        for item in items {
            table.push(item);
        }
        table
    }

    /// Append an entry of the filtered stream.
    ///
    /// # Panics
    ///
    /// On a trivia token (see [`FilteredKind::of`]), or on a span outside the
    /// source; in a debug build, also on a token whose payload is not
    /// `source[span]`, which the table could not rebuild.
    pub fn push(&mut self, (res, span): FilteredItem<'src>) {
        let kind = FilteredKind::of(&res);
        debug_assert!(
            kind.rebuild_with(|| &self.source[span.clone()]) == res,
            "{res:?} at {span:?} is not rebuilt from its kind and text"
        );
        self.push_kind(kind, span);
    }

    /// Append a token of kind `kind` spanning `span`.
    ///
    /// # Panics
    ///
    /// On a span outside the source; in a debug build, also on a lexed token
    /// ([`FilteredKind::Token`]) whose span does not lie on character
    /// boundaries, whose text the table could not read.
    pub(crate) fn push_kind(&mut self, kind: FilteredKind, span: Range<usize>) {
        assert!(
            span.start <= span.end && span.end <= self.source.len(),
            "{kind:?} at {span:?} lies outside a source of {} bytes",
            self.source.len()
        );
        debug_assert!(
            !matches!(kind, FilteredKind::Token(_)) || self.source.get(span.clone()).is_some(),
            "{kind:?} at {span:?} is not a slice of the source"
        );
        self.kinds.push(kind);
        // In range: `span.end` is at most the source length, which `new`
        // bounds below 4 GiB.
        self.starts.push(span.start as u32);
        self.ends.push(span.end as u32);
    }

    /// The number of tokens.
    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    /// Whether the stream is empty.
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    /// Token `i`'s kind.
    pub fn kind(&self, i: usize) -> FilteredKind {
        self.kinds[i]
    }

    /// Token `i`'s byte span.
    pub fn span(&self, i: usize) -> Range<usize> {
        self.starts[i] as usize..self.ends[i] as usize
    }

    /// The source text of a token of kind [`FilteredKind::Token`].
    /// Use [`Self::get`] when the kind is unknown.
    ///
    /// # Panics
    ///
    /// Panics for an invalid index or a range that cuts through a
    /// multibyte character.
    pub fn text(&self, i: usize) -> &'src str {
        &self.source[self.span(i)]
    }

    /// The kind of token `i`, or `None` past the end. Use this to look
    /// ahead without rebuilding the token.
    pub fn kind_at(&self, i: usize) -> Option<FilteredKind> {
        self.kinds.get(i).copied()
    }

    /// Token `i`'s span, or `None` past the end.
    pub fn span_at(&self, i: usize) -> Option<Range<usize>> {
        (i < self.len()).then(|| self.span(i))
    }

    /// Token `i` as the filter emitted it, or `None` past the end.
    #[inline]
    pub fn get(&self, i: usize) -> Option<FilteredItem<'src>> {
        (i < self.len()).then(|| self.item(i))
    }

    #[inline]
    fn item(&self, i: usize) -> FilteredItem<'src> {
        let span = self.span(i);
        (
            self.kinds[i].rebuild_with(|| &self.source[span.clone()]),
            span,
        )
    }

    /// The tokens from index `from` on, as the filter emitted them.
    pub fn items_from(
        &self,
        from: usize,
    ) -> impl DoubleEndedIterator<Item = FilteredItem<'src>> + ExactSizeIterator + '_ {
        (from.min(self.len())..self.len()).map(|i| self.item(i))
    }

    /// Every token, as the filter emitted it.
    pub fn items(
        &self,
    ) -> impl DoubleEndedIterator<Item = FilteredItem<'src>> + ExactSizeIterator + '_ {
        self.items_from(0)
    }

    /// Every token, as the filter emitted it, consuming the table.
    pub fn into_items(self) -> impl Iterator<Item = FilteredItem<'src>> {
        (0..self.len()).map(move |i| self.item(i))
    }

    /// The table without its lexer errors, for a parser that is to read on as
    /// if they weren't there.
    ///
    /// The filter lays an error out as it does any token, and the token after
    /// it as the one that follows: where the error starts a block or a line of
    /// one, that token gets an `OBLOCKSEP` of its own, straight after what
    /// opened the error's. No token would have one there, so it goes with the
    /// error. It stays if the filter swallowed a `)` or `}` since what opened
    /// the line, which only `raw`, the tokens that the filter read, still has:
    /// the line then has more on it than the error.
    pub(crate) fn without_errors(self, raw: &RawTokens<'src>) -> FilteredTokens<'src> {
        if !self.kinds.iter().any(|kind| kind.is_error()) {
            return self;
        }
        let mut after_error = false;
        // Whether the last token kept opens a block or a line of one, and where
        // it starts. The start of the file does.
        let mut opens = true;
        let mut last_start = 0;
        // Whether a `)` or `}` comes after the last token kept, among the raw
        // tokens before `raw_at`.
        let mut closed = false;
        let mut raw_at = 0;
        let kept = (0..self.len()).filter(|&i| {
            let kind = self.kinds[i];
            if kind.is_error() {
                after_error = true;
                return false;
            }
            if after_error && opens && kind == FilteredKind::Virtual(Virtual::BlockSep) {
                let next = self.span_at(i + 1).map_or(self.source.len(), |s| s.start);
                while raw_at < raw.len() && raw.span(raw_at).start < next {
                    closed |= raw.span(raw_at).start > last_start
                        && matches!(
                            raw.kind(raw_at),
                            RawKind::Lexed(TokenKind::RParen | TokenKind::RBrace)
                        );
                    raw_at += 1;
                }
                if !closed {
                    return false;
                }
            }
            after_error = false;
            opens = kind.opens_a_line();
            last_start = self.span(i).start;
            closed = false;
            true
        });
        FilteredTokens::from_items(self.source, kept.map(|i| self.item(i)))
    }

    /// Overwrite token `i` with a token of kind `kind` spanning `span`.
    pub(crate) fn set(&mut self, i: usize, kind: FilteredKind, span: Range<usize>) {
        assert!(
            span.start <= span.end && span.end <= self.source.len(),
            "{kind:?} at {span:?} lies outside a source of {} bytes",
            self.source.len()
        );
        self.kinds[i] = kind;
        self.starts[i] = span.start as u32;
        self.ends[i] = span.end as u32;
    }

    /// Copy token `from` over token `to`.
    pub(crate) fn copy_within(&mut self, from: usize, to: usize) {
        self.kinds[to] = self.kinds[from];
        self.starts[to] = self.starts[from];
        self.ends[to] = self.ends[from];
    }

    /// Keep the first `len` tokens.
    pub(crate) fn truncate(&mut self, len: usize) {
        self.kinds.truncate(len);
        self.starts.truncate(len);
        self.ends.truncate(len);
    }
}
