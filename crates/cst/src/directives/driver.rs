//! Read a file under a set of conditional compilation symbols.
//!
//! [`lex_with_symbols`] and [`lex_with_symbols_full_trivia`] return
//! iterators. Each item pairs a token or error with a byte range in the
//! source. The tokens borrow only the source, so you can keep them after
//! dropping the set of symbols.
//!
//! Only active branches need to be valid F#. For example, an unterminated
//! comment in a skipped branch does not hide the matching `#endif`.
//! After a malformed directive you can keep iterating to find more errors.

use std::collections::VecDeque;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use crate::directives::expr::Condition;
use crate::directives::line::{
    Directive, DirectiveError, DirectiveErrorKind, DirectiveKind, Recognised, extra_text_after,
    recognise_directive_in_inactive_branch, recognise_light_directive,
    recognise_line_directive_mid_line, recognise_up_to_extra_text,
    recognise_warn_directive_mid_line,
};
use crate::directives::line_store::{LineDirective, LineDirectiveStore, line_index};
use crate::language_version::{LanguageFeature, LanguageVersion};
use crate::lexer::interp::{FileStart, Frame as InterpFrame, InterpDriver};
use crate::lexer::{LexError, Token};
use crate::syntax::SyntaxKind;

use queried::QueriedSymbols;

/// The preprocessor's view of a symbol set: a name at a time, each name it
/// asks about recorded. Its own module so that nothing else in the driver can
/// reach the set past [`QueriedSymbols::contains`], so a parse's
/// [`Preprocessed::queried_symbols`] is every name its preprocessing could
/// have turned on.
mod queried {
    use std::collections::{BTreeSet, HashSet};

    pub(super) struct QueriedSymbols<'b> {
        symbols: &'b HashSet<String>,
        queried: BTreeSet<String>,
    }

    impl<'b> QueriedSymbols<'b> {
        pub(super) fn new(symbols: &'b HashSet<String>) -> Self {
            QueriedSymbols {
                symbols,
                queried: BTreeSet::new(),
            }
        }

        /// Whether `name` is defined, recording that it was asked.
        pub(super) fn contains(&mut self, name: &str) -> bool {
            if !self.queried.contains(name) {
                self.queried.insert(name.to_owned());
            }
            self.symbols.contains(name)
        }

        /// Every name asked about so far.
        pub(super) fn queried(&self) -> &BTreeSet<String> {
            &self.queried
        }

        /// Every name asked about, once no more will be.
        pub(super) fn into_queried(self) -> BTreeSet<String> {
            self.queried
        }
    }
}

/// A lexer error in active code or a problem with a directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreprocError {
    /// An error in the text of an active branch.
    Lex(LexError),
    /// A malformed directive. For example, `#endif extra` still closes
    /// the conditional even though the extra word is an error.
    Directive(DirectiveError),
    /// `#endif` with no matching `#if`.
    UnmatchedEndIf { range: Range<usize> },
    /// `#else` with an empty stack.
    OrphanElse { range: Range<usize> },
    /// `#elif` with an empty stack.
    OrphanElif { range: Range<usize> },
    /// `#else` after a prior `#else` in the same chain.
    DoubleElse {
        range: Range<usize>,
        prev_else: Range<usize>,
    },
    /// `#elif` after `#else` in the same chain.
    ElifAfterElse {
        range: Range<usize>,
        prev_else: Range<usize>,
    },
    /// EOF reached with at least one `#if` frame unclosed.
    UnclosedIfAtEof { if_span: Range<usize>, eof: usize },
    /// A `#nowarn` / `#warnon` after other tokens on its line (FS3874). The
    /// directive still takes the rest of the line, as in FCS.
    WarnDirectiveNotFirst { range: Range<usize> },
    /// A `#light "off"` or `#indent "off"`. F# skips it, but has no syntax that
    /// isn't light.
    LightOff { range: Range<usize> },
    /// A `#line` whose number doesn't fit in an `i32`, or doesn't start with an ASCII
    /// digit (FS1162). F# reads it as 0.
    InvalidLineNumber { range: Range<usize> },
}

impl PreprocError {
    /// Which bytes to underline for this error. Pass the range that
    /// came with the error. For an unclosed `#if` the iterator reports
    /// the error at the end of the file, but this method points to
    /// the opening directive. All other ranges pass through unchanged.
    pub fn reporting_span(&self, paired_span: Range<usize>) -> Range<usize> {
        match self {
            PreprocError::UnclosedIfAtEof { if_span, .. } => if_span.clone(),
            _ => paired_span,
        }
    }

    /// A one-line explanation of the error for a diagnostic.
    pub fn diagnostic_message(&self) -> String {
        match self {
            PreprocError::Lex(e) => lex_error_message(e).to_string(),
            PreprocError::Directive(e) => directive_error_message(e),
            PreprocError::UnmatchedEndIf { .. } => "`#endif` with no matching `#if`".to_string(),
            PreprocError::OrphanElse { .. } => "`#else` with no matching `#if`".to_string(),
            PreprocError::OrphanElif { .. } => "`#elif` with no matching `#if`".to_string(),
            PreprocError::DoubleElse { .. } => {
                "`#else` after a previous `#else` in the same `#if` chain".to_string()
            }
            PreprocError::ElifAfterElse { .. } => {
                "`#elif` after `#else` in the same `#if` chain".to_string()
            }
            PreprocError::UnclosedIfAtEof { .. } => "`#if` without matching `#endif`".to_string(),
            PreprocError::WarnDirectiveNotFirst { .. } => {
                "#nowarn/#warnon directives must appear as the first non-whitespace characters on a line"
                    .to_string()
            }
            PreprocError::InvalidLineNumber { .. } => {
                "invalid line number".to_string()
            }
            PreprocError::LightOff { .. } => {
                "the use of `#light \"off\"` or `#indent \"off\"` is no longer supported"
                    .to_string()
            }
        }
    }
}

/// One-line message for a raw lexer error surfaced from an active branch.
fn lex_error_message(err: &LexError) -> &'static str {
    match err {
        LexError::UnterminatedString => "unterminated string literal",
        LexError::UnterminatedComment => "unterminated block comment",
        LexError::Unknown => "unrecognised token",
    }
}

/// One-line message for a malformed directive line.
fn directive_error_message(err: &DirectiveError) -> String {
    match &err.kind {
        DirectiveErrorKind::MissingSeparator => {
            "malformed directive: whitespace is required before the condition".to_string()
        }
        DirectiveErrorKind::MissingExpression => {
            "malformed directive: missing condition".to_string()
        }
        DirectiveErrorKind::ExpressionParse(e) => format!("malformed directive condition: {e}"),
        DirectiveErrorKind::UnexpectedTokensAfterDirective => {
            "malformed directive: unexpected tokens after the directive".to_string()
        }
    }
}

/// An item from [`FullTriviaDriver`]. For a directive or an inactive
/// branch, use the accompanying byte range to read the original text.
#[derive(Debug, Clone, PartialEq)]
pub enum TriviaToken<'a> {
    /// A real lexer token from an active branch.
    Lexed(Token<'a>),
    /// `#line N` / `# N "file"` — maps to
    /// [`crate::syntax::SyntaxKind::HASH_LINE`].
    HashLine,
    /// `#nowarn …` / `#warnon …` — maps to
    /// [`crate::syntax::SyntaxKind::WARN_DIRECTIVE`].
    WarnDirective,
    /// `#light`, or `#light` or `#indent` with `"on"` or `"off"` — maps to
    /// [`crate::syntax::SyntaxKind::HASH_LIGHT`].
    HashLight,
    /// `#if …` — maps to [`crate::syntax::SyntaxKind::HASH_IF`].
    HashIf,
    /// `#else` — maps to [`crate::syntax::SyntaxKind::HASH_ELSE`].
    HashElse,
    /// `#elif …` — maps to [`crate::syntax::SyntaxKind::HASH_ELIF`].
    HashElif,
    /// `#endif` — maps to [`crate::syntax::SyntaxKind::HASH_ENDIF`].
    HashEndif,
    /// Text skipped because a conditional branch was inactive.
    InactiveCode,
}

impl<'a> TriviaToken<'a> {
    /// The tree kind for a directive or an inactive branch. Returns
    /// `None` for [`TriviaToken::Lexed`].
    pub fn trivia_syntax_kind(&self) -> Option<SyntaxKind> {
        match self {
            TriviaToken::HashLine => Some(SyntaxKind::HASH_LINE),
            TriviaToken::WarnDirective => Some(SyntaxKind::WARN_DIRECTIVE),
            TriviaToken::HashLight => Some(SyntaxKind::HASH_LIGHT),
            TriviaToken::HashIf => Some(SyntaxKind::HASH_IF),
            TriviaToken::HashElse => Some(SyntaxKind::HASH_ELSE),
            TriviaToken::HashElif => Some(SyntaxKind::HASH_ELIF),
            TriviaToken::HashEndif => Some(SyntaxKind::HASH_ENDIF),
            TriviaToken::InactiveCode => Some(SyntaxKind::INACTIVECODE),
            TriviaToken::Lexed(_) => None,
        }
    }
}

/// The trivia-token marker for a recognised trivia directive. The
/// conditional-compilation directives never reach here — `is_trivia()`
/// gates the only caller — so they map to `None`.
fn directive_trivia_token<'a>(directive: &Directive) -> Option<TriviaToken<'a>> {
    match directive {
        Directive::Line { .. } => Some(TriviaToken::HashLine),
        Directive::NoWarn { .. } | Directive::WarnOn { .. } => Some(TriviaToken::WarnDirective),
        Directive::If(_) | Directive::Elif(_) | Directive::Else | Directive::EndIf => None,
    }
}

/// The conditional-compilation trivia marker for a CC directive keyword.
fn cc_directive_marker<'a>(kind: DirectiveKind) -> TriviaToken<'a> {
    match kind {
        DirectiveKind::If => TriviaToken::HashIf,
        DirectiveKind::Elif => TriviaToken::HashElif,
        DirectiveKind::Else => TriviaToken::HashElse,
        DirectiveKind::EndIf => TriviaToken::HashEndif,
    }
}

/// Where a file is among its `#if`s. This is the state that FCS's lexer keeps.
///
/// While FCS skips an inactive branch, it only counts the `#if`s that it meets there.
/// If it reports an error after a directive, it reads the next line as active code and
/// forgets that count. The `#if`s that it has entered stay open.
#[derive(Debug, Default)]
struct Conditionals {
    entered: Vec<EnteredIf>,
    /// The nested `#if`s that are open in the branch that we're skipping, or `None` if
    /// the code is active.
    skipping: Option<Vec<Range<usize>>>,
}

#[derive(Debug)]
struct EnteredIf {
    if_span: Range<usize>,
    /// Which directives of this `#if` have come so far.
    arm: Arm,
}

#[derive(Debug)]
enum Arm {
    /// Only the `#if`, and any `#elif`s after it that weren't true either.
    If,
    /// An `#elif` that FCS entered, or that came after an active branch. No later branch
    /// of this `#if` can be active.
    Elif,
    Else(Range<usize>),
}

/// What FCS makes of a directive ([`Conditionals::read`]).
enum Outcome {
    /// The directive doesn't belong here. The error covers the bytes given.
    Misplaced(PreprocError, Range<usize>),
    /// The directive belongs here. There's an error if something other than a newline
    /// comes after it.
    Read(Option<DirectiveError>),
}

/// Iterate over active tokens and errors with [`lex_with_symbols`].
/// Use [`FullTriviaDriver`] to keep directives and inactive text too.
pub struct Driver<'a, 'b>(Queued<'a, 'b>);

impl<'a, 'b> Iterator for Driver<'a, 'b> {
    type Item = DriverItem<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(res, span)| {
            let res = res.map(|tt| match tt {
                TriviaToken::Lexed(tok) => tok,
                // Swallow mode never emits a directive / inactive-code marker.
                _ => unreachable!("DriverCore in swallow mode never yields directive trivia"),
            });
            (res, span)
        })
    }
}

impl<'a, 'b> Driver<'a, 'b> {
    /// The active `#line` directives read so far, in source order.
    pub fn line_directives(&self) -> &LineDirectiveStore {
        self.0.core.line_directives()
    }

    /// The symbols the preprocessor has asked about so far
    /// ([`Preprocessed::queried_symbols`]).
    pub fn queried_symbols(&self) -> &BTreeSet<String> {
        self.0.core.symbols.queried()
    }
}

/// Where [`DriverCore::step`] writes the items it produces, in stream order:
/// a queue the iterators drain ([`Queued`]), or the token table
/// ([`crate::tokens::lex_full_trivia`]), which writes each item as it comes
/// rather than queueing it.
pub(crate) trait Sink<'a> {
    fn push(&mut self, item: CoreItem<'a>);
}

impl<'a> Sink<'a> for VecDeque<CoreItem<'a>> {
    fn push(&mut self, item: CoreItem<'a>) {
        self.push_back(item);
    }
}

/// [`DriverCore`] as an iterator: each [`DriverCore::step`] writes into a
/// queue, which `next` drains.
struct Queued<'a, 'b> {
    core: DriverCore<'a, 'b>,
    pending: VecDeque<CoreItem<'a>>,
}

impl<'a, 'b> Queued<'a, 'b> {
    fn new(core: DriverCore<'a, 'b>) -> Self {
        Queued {
            core,
            pending: VecDeque::new(),
        }
    }
}

impl<'a, 'b> Iterator for Queued<'a, 'b> {
    type Item = CoreItem<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.pending.pop_front() {
                return Some(item);
            }
            if !self.core.step(&mut self.pending) {
                return None;
            }
        }
    }
}

/// Shared preprocessor state machine. See module docs. Each
/// [`DriverCore::step`] writes [`CoreItem`]s, whose success payload is a
/// [`TriviaToken`], into a [`Sink`]: the iterators' queue ([`Queued`]; the
/// public [`Driver`] unwraps [`TriviaToken::Lexed`]), or the token table
/// ([`lex_full_trivia_into`]).
struct DriverCore<'a, 'b> {
    source: &'a str,
    symbols: QueriedSymbols<'b>,
    /// Next byte to consider. Either at a line start (we may try to
    /// recognise a directive) or mid-token (we drive Logos).
    pos: usize,
    conditionals: Conditionals,
    /// One-shot flag: have we emitted the EOF unclosed-if errors yet?
    eof_done: bool,
    /// A `#` immediately following an FCS `ident` (keywords included).
    /// FCS lexes `ident '#'` as one token, so this hash cannot start a
    /// warn directive.
    ident_end: Option<usize>,
    /// Logos lexer over `source[lexer_state.base..]`, lazily (re)created.
    /// We invalidate it whenever `pos` jumps non-contiguously (e.g. after
    /// processing a directive).
    lexer: Option<LexerState<'a>>,
    /// Interp-frame stack preserved across `invalidate_lexer()` calls.
    /// Taken from the inner [`InterpDriver`] when invalidation
    /// happens mid-fill (e.g. `#if`/`#endif` inside a `$"{ … }"`) and
    /// fed back to the next [`InterpDriver`] on recreation, so a fill
    /// that straddles directive boundaries still recognises its closing
    /// `}` rather than mis-tokenising it as a stray `RBrace`. Empty
    /// when no fill is active.
    pending_interp_frames: Vec<InterpFrame>,
    /// `#line` directives seen in active branches, in source order. Built
    /// up as a side effect of scanning; consumed by a later stage that
    /// remaps diagnostic spans (see `docs/completed/line-directive-remap-plan.md`).
    line_directives: LineDirectiveStore,
    /// Byte offset up to which `line_scan_line` has counted line breaks.
    /// Advances monotonically as `#line` directives are captured (they are
    /// recognised in source order), so the running line count is computed
    /// once over each stretch of source rather than rescanning from offset
    /// `0` per directive — keeping capture linear in the source length.
    line_scan_offset: usize,
    /// 0-based line index of `source[..line_scan_offset]`.
    line_scan_line: u32,
    /// Full-trivia mode (FCS `skip=false`). When set, active-branch trivia
    /// directives (`#line` / `#nowarn` / `#warnon`) are emitted as
    /// [`TriviaToken`] markers over their recognised range instead of being
    /// swallowed. `false` for the public [`Driver`]; `true` for
    /// [`FullTriviaDriver`].
    trivia_mode: bool,
    /// Full-trivia gap-fill cursor: the end of the last emitted token. Any
    /// bytes between this and the next emitted token are a dead
    /// (`#if`-eliminated) region, surfaced as one `INACTIVECODE` token so the
    /// emitted spans tile the source. Unused in swallow mode.
    covered_end: usize,
    /// Spans of the `#elif` directives FCS feature-checks for
    /// `LanguageFeature.PreprocessorElif` — every `#elif` with a separating
    /// whitespace body (`anywhite+ anystring`) at line start, in active *and*
    /// skipped branches and at any nesting depth (lex.fsl's three
    /// `CheckLanguageFeatureAndRecover` sites). A bare `#elif` (no separator) is
    /// excluded, matching FCS, which treats it as whitespace. Recorded
    /// independent of language version; the parser turns each into an FS3350
    /// diagnostic when the pinned version predates 11.0. In source order.
    elif_directives: Vec<Range<usize>>,
    /// Whether the lexer reads a `$$"""` opener as F# 8.0 does
    /// ([`InterpDriver`]'s `extended_interpolation`).
    extended_interpolation: bool,
}

type DriverItem<'a> = (Result<Token<'a>, PreprocError>, Range<usize>);
/// Like [`DriverItem`], but the success payload is a [`TriviaToken`] so the
/// shared [`DriverCore`] can carry the directive markers of full-trivia mode,
/// which the public [`Driver`] never surfaces. All error items
/// are payload-agnostic, so they flow through both aliases unchanged.
pub(crate) type CoreItem<'a> = (Result<TriviaToken<'a>, PreprocError>, Range<usize>);

struct LexerState<'a> {
    /// Absolute byte offset where the inner [`InterpDriver`] was constructed.
    /// Add to each relative span emitted by `iter` to get an absolute span.
    base: usize,
    /// Absolute byte position where the *next* token would begin,
    /// assuming we have only driven the lexer forward since `base`. If
    /// `pos` differs from this, the lexer is stale.
    next_pos: usize,
    /// Interp-aware wrapper around the raw Logos lexer. Active interp-string
    /// frames live inside this driver; they are moved into
    /// [`DriverCore::pending_interp_frames`] when the directive layer
    /// invalidates the lexer, then restored to the next `InterpDriver` on
    /// recreation so a fill straddling `#if`/`#endif` keeps its frame
    /// stack intact.
    iter: InterpDriver<'a>,
}

/// Tokenise active code using preview F# syntax. Each name in `symbols`
/// counts as defined. The iterator reports errors alongside tokens.
///
/// It skips inactive code, conditional compilation directives, line
/// directives, `#light`, `#nowarn` and `#warnon`. Other directives, such as
/// `#load "a.fs"` and `#r "a.dll"`, produce ordinary tokens.
pub fn lex_with_symbols<'a, 'b>(source: &'a str, symbols: &'b HashSet<String>) -> Driver<'a, 'b> {
    Driver(Queued::new(DriverCore::new(source, symbols, false, true)))
}

/// Like [`lex_with_symbols`], but keep the text that the parser skips.
/// For example, you can find a `#line` directive in an active branch as
/// [`TriviaToken::HashLine`]. The same text in an inactive branch is
/// part of [`TriviaToken::InactiveCode`].
pub fn lex_with_symbols_full_trivia<'a, 'b>(
    source: &'a str,
    symbols: &'b HashSet<String>,
) -> FullTriviaDriver<'a, 'b> {
    lex_with_symbols_full_trivia_at(source, symbols, LanguageVersion::Preview)
}

/// Use the rules for `lang` in [`lex_with_symbols_full_trivia`].
/// Before F# 8 added [`LanguageFeature::ExtendedStringInterpolation`],
/// a `$$"""` opener has the same effect as `$"""`.
pub fn lex_with_symbols_full_trivia_at<'a, 'b>(
    source: &'a str,
    symbols: &'b HashSet<String>,
    lang: LanguageVersion,
) -> FullTriviaDriver<'a, 'b> {
    FullTriviaDriver(Queued::new(DriverCore::new(
        source,
        symbols,
        true,
        lang.supports(LanguageFeature::ExtendedStringInterpolation),
    )))
}

/// Run the full-trivia state machine over `source` to the end, lexing as at
/// `lang`, writing every item into `sink` as it is produced, and return the
/// `#elif` spans ([`FullTriviaDriver::elif_directives`]), the active-branch
/// `#line` directives ([`FullTriviaDriver::line_directives`]) and the symbols
/// asked about ([`FullTriviaDriver::queried_symbols`]). The items are exactly
/// those [`lex_with_symbols_full_trivia_at`] yields, in the same order.
pub(crate) fn lex_full_trivia_into<'a>(
    source: &'a str,
    symbols: &HashSet<String>,
    lang: LanguageVersion,
    sink: &mut impl Sink<'a>,
) -> (Vec<Range<usize>>, LineDirectiveStore, BTreeSet<String>) {
    let mut core = DriverCore::new(
        source,
        symbols,
        true,
        lang.supports(LanguageFeature::ExtendedStringInterpolation),
    );
    while core.step(sink) {}
    (
        core.elif_directives,
        core.line_directives,
        core.symbols.into_queried(),
    )
}

/// The errors, line mappings and symbol queries for one file. If you
/// already parsed the file, read [`crate::parser::Parse::preprocessor`]
/// to avoid scanning it again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preprocessed {
    /// All errors in source order, including lexer errors in active code.
    /// Pass each byte range to [`PreprocError::reporting_span`] to find
    /// the text to underline.
    pub errors: Vec<(PreprocError, Range<usize>)>,
    /// Active `#line` directives in source order.
    pub line_directives: LineDirectiveStore,
    /// The names the preprocessor looked up, including undefined names.
    /// Changing whether any other symbol is defined leaves the tokens,
    /// errors and line mappings unchanged.
    pub queried_symbols: BTreeSet<String>,
}

/// Collect errors, line mappings and symbol queries for `source`
/// using preview F# syntax.
///
/// ```
/// use borzoi_cst::directives::preprocess;
///
/// let source = "#if DEBUG\nlet verbose = true\n";
/// let result = preprocess(source, &Default::default());
/// assert!(result.queried_symbols.contains("DEBUG"));
/// let (error, range) = &result.errors[0];
/// assert_eq!(&source[error.reporting_span(range.clone())], "#if DEBUG");
/// ```
pub fn preprocess(source: &str, symbols: &HashSet<String>) -> Preprocessed {
    preprocess_at(source, symbols, LanguageVersion::Preview)
}

/// Like [`preprocess`], with the rules for `lang`. For example, an
/// interpolated string may produce different lexer errors before F# 8.
/// See [`lex_with_symbols_full_trivia_at`].
pub fn preprocess_at(
    source: &str,
    symbols: &HashSet<String>,
    lang: LanguageVersion,
) -> Preprocessed {
    let mut driver = Driver(Queued::new(DriverCore::new(
        source,
        symbols,
        false,
        lang.supports(LanguageFeature::ExtendedStringInterpolation),
    )));
    let errors = driver
        .by_ref()
        .filter_map(|(res, span)| res.err().map(|err| (err, span)))
        .collect();
    let Driver(Queued { core, .. }) = driver;
    Preprocessed {
        errors,
        line_directives: core.line_directives,
        queried_symbols: core.symbols.into_queried(),
    }
}

/// Iterate over tokens, directives, inactive text and errors with
/// [`lex_with_symbols_full_trivia`].
pub struct FullTriviaDriver<'a, 'b>(Queued<'a, 'b>);

impl<'a, 'b> Iterator for FullTriviaDriver<'a, 'b> {
    type Item = (Result<TriviaToken<'a>, PreprocError>, Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}

impl<'a, 'b> FullTriviaDriver<'a, 'b> {
    /// The active `#line` directives read so far, in source order.
    pub fn line_directives(&self) -> &LineDirectiveStore {
        self.0.core.line_directives()
    }

    /// The symbols the preprocessor has asked about so far
    /// ([`Preprocessed::queried_symbols`]).
    pub fn queried_symbols(&self) -> &BTreeSet<String> {
        self.0.core.symbols.queried()
    }

    /// Byte ranges of `#elif` directives subject to the F# 11 version
    /// check. This includes nested and inactive branches. A bare `#elif`
    /// without a separator does not count. Finish iterating to get the
    /// complete list in source order.
    pub fn elif_directives(&self) -> &[Range<usize>] {
        &self.0.core.elif_directives
    }
}

impl<'a, 'b> DriverCore<'a, 'b> {
    /// Advance the state machine by one step, writing what it produces (none,
    /// one or several items) into `out`. Returns `false` once the source is
    /// exhausted and nothing more will be written.
    fn step(&mut self, out: &mut impl Sink<'a>) -> bool {
        {
            // At a line start, see if a directive begins here. This check
            // runs in *both* modes: in active mode we intercept the line
            // so Logos doesn't tokenise `#if`/`#endif` as `Hash`+`Ident`;
            // in skip mode this is how we discover the closer.
            if self.pos < self.source.len()
                && self.at_line_start()
                && let Some(result) = self.conditionals.directive_at(self.source, self.pos)
            {
                self.handle_directive_result(result, out);
                return true;
            }

            if self.pos >= self.source.len() {
                if !self.eof_done {
                    self.eof_done = true;
                    let eof = self.source.len();
                    // Full-trivia: cover a trailing dead region (a file ending
                    // mid-dead-branch) before the unclosed-`#if` errors.
                    self.fill_inactive_gap(eof, out);
                    for if_span in std::mem::take(&mut self.conditionals).into_open_ifs() {
                        out.push((
                            Err(PreprocError::UnclosedIfAtEof { if_span, eof }),
                            eof..eof,
                        ));
                    }
                    return true;
                }
                return false;
            }

            if self.currently_active() {
                let Some((tok, span)) = self.next_logos_token() else {
                    return false;
                };
                let (start, end) = (span.start, span.end);
                if matches!(tok, Ok(Token::Hash))
                    && self.ident_end != Some(start)
                    && self.take_directive_at_hash(start, out)
                {
                    self.ident_end = None;
                    return true;
                }
                self.ident_end = (self.source.as_bytes().get(end) == Some(&b'#')
                    && is_fcs_ident(&self.source[start..end]))
                .then_some(end);
                self.pos = end;
                let item = (tok.map(TriviaToken::Lexed).map_err(PreprocError::Lex), span);
                if self.trivia_mode {
                    // Close any preceding dead region first, so the token
                    // interleaves with the markers in source order.
                    self.fill_inactive_gap(start, out);
                    self.covered_end = self.covered_end.max(end);
                }
                out.push(item);
            } else {
                self.advance_to_next_line_start();
                self.invalidate_lexer();
            }
            true
        }
    }
}

impl<'a, 'b> DriverCore<'a, 'b> {
    fn new(
        source: &'a str,
        symbols: &'b HashSet<String>,
        trivia_mode: bool,
        extended_interpolation: bool,
    ) -> Self {
        DriverCore {
            source,
            symbols: QueriedSymbols::new(symbols),
            pos: 0,
            conditionals: Conditionals::default(),
            eof_done: false,
            ident_end: None,
            lexer: None,
            pending_interp_frames: Vec::new(),
            line_directives: LineDirectiveStore::new(),
            line_scan_offset: 0,
            line_scan_line: 0,
            trivia_mode,
            covered_end: 0,
            elif_directives: Vec::new(),
            extended_interpolation,
        }
    }

    /// Full-trivia mode: push a [`TriviaToken::InactiveCode`] token covering
    /// `self.covered_end .. up_to` if that range is non-empty, then advance
    /// the cursor. No-op in swallow mode. Called before emitting any token so
    /// that a dead `#if`-eliminated region (including non-visible nested
    /// directives inside it) coalesces into one `INACTIVECODE` token and the
    /// emitted spans stay a gapless partition of the source.
    fn fill_inactive_gap(&mut self, up_to: usize, out: &mut impl Sink<'a>) {
        if self.trivia_mode && up_to > self.covered_end {
            out.push((Ok(TriviaToken::InactiveCode), self.covered_end..up_to));
            self.covered_end = up_to;
        }
    }

    /// Full-trivia mode: emit `marker` over `range`, first filling any dead
    /// gap before it (see [`Self::fill_inactive_gap`]).
    fn emit_trivia_marker(
        &mut self,
        marker: TriviaToken<'a>,
        range: Range<usize>,
        out: &mut impl Sink<'a>,
    ) {
        self.fill_inactive_gap(range.start, out);
        self.covered_end = self.covered_end.max(range.end);
        out.push((Ok(marker), range));
    }

    fn at_line_start(&self) -> bool {
        if self.pos == 0 {
            return true;
        }
        if self.pos > self.source.len() {
            return false;
        }
        let prev = self.source.as_bytes()[self.pos - 1];
        prev == b'\n' || prev == b'\r'
    }

    fn currently_active(&self) -> bool {
        self.conditionals.is_active()
    }

    /// The `#line` directives seen so far in active branches, in source
    /// order. Complete only once the iterator has been fully consumed;
    /// reading it mid-stream reflects directives encountered up to the last
    /// yielded token. See `docs/completed/line-directive-remap-plan.md`.
    pub fn line_directives(&self) -> &LineDirectiveStore {
        &self.line_directives
    }

    /// The directives whose FCS rule is one for a token, so that they can be
    /// anywhere on a line. `hash` is the start of a `#` that starts a token of
    /// FCS's. Returns `false`, having done nothing, if there is none there.
    fn take_directive_at_hash(&mut self, hash: usize, out: &mut impl Sink<'a>) -> bool {
        if let Some(r) = recognise_warn_directive_mid_line(self.source, hash) {
            // FCS reads it, and reports FS3874.
            let range = r.range.clone();
            self.handle_directive_result(Ok(r), out);
            out.push((
                Err(PreprocError::WarnDirectiveNotFirst {
                    range: range.clone(),
                }),
                range,
            ));
            return true;
        }
        if let Some(r) = recognise_line_directive_mid_line(self.source, hash) {
            self.handle_directive_result(Ok(r), out);
            return true;
        }
        let Some(light) = recognise_light_directive(self.source, hash) else {
            return false;
        };
        if self.trivia_mode {
            self.emit_trivia_marker(TriviaToken::HashLight, light.range.clone(), out);
        }
        self.pos = light.range.end;
        self.invalidate_lexer();
        if light.is_off {
            let range = light.range;
            out.push((
                Err(PreprocError::LightOff {
                    range: range.clone(),
                }),
                range,
            ));
        }
        true
    }

    /// 0-based generated line of `offset`, advancing the cached scan
    /// position. `offset` must be `>= self.line_scan_offset` (callers
    /// capture directives in source order) and must not be inside a `\r\n`
    /// pair, so the counted stretch never splits one. Counting only the new
    /// stretch keeps total capture work linear in the source length.
    fn generated_line_at(&mut self, offset: usize) -> u32 {
        let offset = offset.min(self.source.len());
        debug_assert!(offset >= self.line_scan_offset);
        let chunk = &self.source[self.line_scan_offset..offset];
        self.line_scan_line += line_index(chunk, chunk.len());
        self.line_scan_offset = offset;
        self.line_scan_line
    }

    fn handle_directive_result(
        &mut self,
        result: Result<Recognised, DirectiveError>,
        out: &mut impl Sink<'a>,
    ) {
        // Trivia directives (`#nowarn` / `#warnon` / `#line`) never touch the
        // ifdef stack. In swallow mode (FCS `skip=true`) the driver advances
        // past the line without emitting a token; in full-trivia mode
        // (`skip=false`) an active-branch directive surfaces as a
        // `TriviaToken` over its line range. The recogniser doesn't produce
        // errors for trivia directives, so we only handle the `Ok` case here.
        if let Ok(r) = &result
            && r.directive.is_trivia()
        {
            // `currently_active()` reflects the branch the directive sits in
            // (the directive doesn't touch the ifdef stack). Dead-branch
            // directives are dropped in both modes: the F# compiler never
            // sees them, so they must not take effect or surface as trivia.
            if self.currently_active() {
                // Record active-branch `#line` directives for later span
                // remapping.
                if let Directive::Line { number, file } = &r.directive {
                    let generated_line = self.generated_line_at(r.range.start);
                    self.line_directives.push(LineDirective {
                        generated_line,
                        virtual_line: number.unwrap_or(0),
                        file: file.clone(),
                    });
                }
                // Full-trivia mode: surface the directive as a single trivia
                // token over its recognised range (gap-filling any dead
                // region before it). Swallow mode writes nothing.
                if self.trivia_mode
                    && let Some(tt) = directive_trivia_token(&r.directive)
                {
                    self.emit_trivia_marker(tt, r.range.clone(), out);
                }
                if matches!(r.directive, Directive::Line { number: None, .. }) {
                    // FCS's span is that of its token, from the `#` to the end of the
                    // line, which has a line break.
                    let text = &self.source[r.range.clone()];
                    let hash = r.range.start + text.find('#').expect("a directive has a `#`");
                    let is_crlf = self.source[r.range.end..].starts_with('\r');
                    let range = hash..r.range.end + if is_crlf { 2 } else { 1 };
                    out.push((
                        Err(PreprocError::InvalidLineNumber {
                            range: range.clone(),
                        }),
                        range,
                    ));
                }
            }
            self.pos = r.range.end;
            self.invalidate_lexer();
            return;
        }

        // A malformed condition counts as false.
        let (kind, condition, error) = match &result {
            Ok(r) => {
                let kind = r.directive.kind().expect("trivia handled above");
                let condition = match &r.directive {
                    Directive::If(e) | Directive::Elif(e) => self.eval_expr(e),
                    _ => false,
                };
                (kind, condition, None)
            }
            Err(e) => (e.keyword, false, Some(e)),
        };
        let has_separator =
            !error.is_some_and(|e| matches!(e.kind, DirectiveErrorKind::MissingSeparator));

        // Language-version gate input. FCS runs `CheckLanguageFeatureAndRecover
        // PreprocessorElif` for every `#elif` that has a separating-whitespace
        // body — exactly the `has_separator` Elif case here (the body may
        // still fail to parse, e.g. `#elif !`; FCS feature-checks before
        // evaluating it) — at line start, in active and skipped branches and at
        // any nesting depth. Record the span unconditionally; the parser
        // decides, from the pinned language version, whether it is an error. A
        // bare `#elif` is not feature-checked — FCS treats it as whitespace, so
        // it is excluded here too.
        if let (
            DirectiveKind::Elif,
            true,
            Ok(Recognised { range, .. }) | Err(DirectiveError { range, .. }),
        ) = (kind, has_separator, &result)
        {
            self.elif_directives.push(range.clone());
        }

        let is_nested = self.conditionals.only_counts(kind);
        let (range, outcome) = self.conditionals.read(self.source, &result, condition);

        // Full-trivia mode: emit the directive line as its CC-directive
        // trivia token when it is *visible* (its enclosing context is
        // active). A directive nested inside a dead branch is absorbed into the
        // surrounding INACTIVECODE instead, so it is not emitted here —
        // `fill_inactive_gap` covers its bytes.
        if self.trivia_mode && !is_nested {
            self.emit_trivia_marker(cc_directive_marker(kind), range.clone(), out);
        }

        match outcome {
            Outcome::Misplaced(e, at) => out.push((Err(e), at)),
            Outcome::Read(after) => {
                for e in error.cloned().into_iter().chain(after) {
                    let at = e.range.clone();
                    out.push((Err(PreprocError::Directive(e)), at));
                }
            }
        }
        self.pos = range.end;
        self.invalidate_lexer();
    }

    fn eval_expr(&mut self, e: &Condition) -> bool {
        e.eval(|name| self.symbols.contains(name))
    }

    fn advance_to_next_line_start(&mut self) {
        let bytes = self.source.as_bytes();
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            self.pos += 1;
            if b == b'\n' {
                return;
            }
            if b == b'\r' {
                if self.pos < bytes.len() && bytes[self.pos] == b'\n' {
                    self.pos += 1;
                }
                return;
            }
        }
    }

    fn next_logos_token(&mut self) -> Option<(Result<Token<'a>, LexError>, Range<usize>)> {
        let recreate = match &self.lexer {
            None => true,
            Some(state) => state.next_pos != self.pos,
        };
        if recreate {
            // Hand the preserved interp-frame stack (if any) to the new
            // driver so a fill that straddled the directive boundary
            // keeps its `}` recognition. Drained on use — once the next
            // `}` closes the frame, we don't want a later recreation to
            // resurrect it.
            let frames = std::mem::take(&mut self.pending_interp_frames);
            // Only at offset 0 is a byte-order mark the file's: a slice from
            // later in the file can start with one too.
            let file_start = if self.pos == 0 {
                FileStart::Here
            } else {
                FileStart::Earlier
            };
            let iter = InterpDriver::new_with_frames(
                &self.source[self.pos..],
                frames,
                self.extended_interpolation,
                file_start,
            );
            self.lexer = Some(LexerState {
                base: self.pos,
                next_pos: self.pos,
                iter,
            });
        }
        let state = self.lexer.as_mut()?;
        let (tok, rel_span) = state.iter.next()?;
        let abs_span = (rel_span.start + state.base)..(rel_span.end + state.base);
        state.next_pos = abs_span.end;
        Some((tok, abs_span))
    }

    fn invalidate_lexer(&mut self) {
        // Preserve any active interp-string frames across the
        // invalidation. The driver may be invalidated either because a
        // directive consumed the line (active or skipped) or because
        // we're scanning forward in skip mode to the next directive —
        // in both cases the fill it sits inside must keep its frame
        // stack so the eventual `}` lex-resolves correctly.
        if let Some(state) = self.lexer.take() {
            self.pending_interp_frames = state.iter.into_frames();
        }
    }
}

/// Whether a lexed token's text is an FCS `ident` lexeme (lex.fsl:323-334),
/// keywords and `_` included. The token's bounds are Logos's, so only its
/// shape is checked: an identifier start, then identifier characters. A
/// non-ASCII character inside a token that starts so is one of the
/// lexer's `\p{…}` identifier classes.
fn is_fcs_ident(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '\'' || !c.is_ascii())
}

/// The carriage return at `end`, if it has no line feed after it.
fn lone_carriage_return(source: &str, end: usize) -> Option<Range<usize>> {
    let after = &source.as_bytes()[end..];
    (after.starts_with(b"\r") && !after.starts_with(b"\r\n")).then_some(end..end + 1)
}

impl Conditionals {
    fn is_active(&self) -> bool {
        self.skipping.is_none()
    }

    /// Read the directive on the line that starts at `pos`, if it starts with one.
    fn directive_at(&self, source: &str, pos: usize) -> Option<Result<Recognised, DirectiveError>> {
        if self.is_active() {
            return recognise_up_to_extra_text(source, pos);
        }
        // A carriage return without a line feed doesn't end a line in F#, so FCS skips
        // what comes after one along with the rest of its line.
        if pos > 0 && source.as_bytes()[pos - 1] == b'\r' {
            return None;
        }
        recognise_directive_in_inactive_branch(source, pos)
    }

    /// Whether FCS would only count a directive of this `kind` here, because it belongs
    /// to a nested `#if` in the branch that we're skipping.
    fn only_counts(&self, kind: DirectiveKind) -> bool {
        match (&self.skipping, kind) {
            (None, _) => false,
            (Some(_), DirectiveKind::If) => true,
            (Some(nested), _) => !nested.is_empty(),
        }
    }

    /// Read a conditional directive, and return the bytes that it takes. `condition` is
    /// the value of the condition of an `#if` or `#elif`.
    fn read(
        &mut self,
        source: &str,
        directive: &Result<Recognised, DirectiveError>,
        condition: bool,
    ) -> (Range<usize>, Outcome) {
        let (kind, word) = match directive {
            Ok(r) => {
                let kind = r.directive.kind().expect("a conditional directive");
                (kind, r.range.clone())
            }
            Err(e) if e.kind == DirectiveErrorKind::MissingSeparator => {
                // FCS reports an `#if` or `#elif` without a space after it, and goes on
                // as if it weren't there.
                return (e.range.clone(), Outcome::Read(None));
            }
            Err(e) => (e.keyword, e.range.clone()),
        };
        let extra_text = extra_text_after(source, word.end);
        let end = extra_text.as_ref().map_or(word.end, |text| text.end);
        let taken = word.start..end;
        if let Some(error) = self.apply(kind, condition, word.clone()) {
            // FCS reads the extra text as active code. We skip it.
            return (taken, Outcome::Misplaced(error, word));
        }
        // FCS reports FS1171 if anything but a newline comes after the directive.
        let after = extra_text.or_else(|| lone_carriage_return(source, word.end));
        if after.is_some() {
            self.resume();
        }
        let after = after.map(|range| DirectiveError {
            keyword: kind,
            kind: DirectiveErrorKind::UnexpectedTokensAfterDirective,
            range,
        });
        (taken, Outcome::Read(after))
    }

    /// Update the state for a directive that covers `range`. Returns the error if the
    /// directive doesn't belong here.
    fn apply(
        &mut self,
        kind: DirectiveKind,
        condition: bool,
        range: Range<usize>,
    ) -> Option<PreprocError> {
        if self.only_counts(kind)
            && let Some(nested) = &mut self.skipping
        {
            match kind {
                DirectiveKind::If => nested.push(range),
                DirectiveKind::EndIf => {
                    nested.pop();
                }
                DirectiveKind::Elif | DirectiveKind::Else => {}
            }
            return None;
        }
        if kind == DirectiveKind::If {
            self.entered.push(EnteredIf {
                if_span: range,
                arm: Arm::If,
            });
            self.skipping = (!condition).then(Vec::new);
            return None;
        }
        let Some(open) = self.entered.last_mut() else {
            return Some(match kind {
                DirectiveKind::Elif => PreprocError::OrphanElif { range },
                DirectiveKind::Else => PreprocError::OrphanElse { range },
                _ => PreprocError::UnmatchedEndIf { range },
            });
        };
        // Whether this branch can still be active. An earlier one may have been.
        let can_be_active = self.skipping.is_some() && matches!(open.arm, Arm::If);
        let active = match (kind, &open.arm) {
            (DirectiveKind::Elif, Arm::Else(prev_else)) => {
                let prev_else = prev_else.clone();
                self.resume();
                return Some(PreprocError::ElifAfterElse { range, prev_else });
            }
            (DirectiveKind::Else, Arm::Else(prev_else)) => {
                let prev_else = prev_else.clone();
                self.resume();
                return Some(PreprocError::DoubleElse { range, prev_else });
            }
            (DirectiveKind::Elif, _) => {
                let active = can_be_active && condition;
                if active || !can_be_active {
                    open.arm = Arm::Elif;
                }
                active
            }
            (DirectiveKind::Else, _) => {
                open.arm = Arm::Else(range);
                can_be_active
            }
            _ => {
                self.entered.pop();
                true
            }
        };
        self.skipping = (!active).then(Vec::new);
        None
    }

    /// Read the next line as active code, as FCS does after an error in a directive.
    fn resume(&mut self) {
        self.skipping = None;
    }

    /// The `#if`s that are still open, from the outermost.
    fn into_open_ifs(self) -> impl Iterator<Item = Range<usize>> {
        self.entered
            .into_iter()
            .map(|entered| entered.if_span)
            .chain(self.skipping.into_iter().flatten())
    }
}

// =============================================================================
// Reference implementation (test-only)
// =============================================================================

#[cfg(test)]
mod reference {
    use super::*;

    /// The value of the condition of an `#if` or `#elif`. A malformed one is false.
    fn condition(
        directive: &Result<Recognised, DirectiveError>,
        symbols: &HashSet<String>,
    ) -> bool {
        match directive {
            Ok(Recognised {
                directive: Directive::If(e) | Directive::Elif(e),
                ..
            }) => e.eval(|n| symbols.contains(n)),
            _ => false,
        }
    }

    /// Compute the "active byte mask" for `source` under `symbols`:
    /// `active[i] == true` iff byte `i` is in an active branch and not
    /// inside a directive line. This reads directives with the driver's own
    /// [`Conditionals`], so it checks what the driver does with them, and not
    /// that they are read right. The comparisons with FCS check that
    /// (`tests/all/directive_run_grid.rs`).
    pub fn active_mask(source: &str, symbols: &HashSet<String>) -> Vec<bool> {
        let bytes = source.as_bytes();
        let mut active = vec![false; bytes.len()];
        let mut conditionals = Conditionals::default();
        let mut i = 0;
        while i < bytes.len() {
            let is_line_start = i == 0 || matches!(bytes[i - 1], b'\n' | b'\r');
            if is_line_start && let Some(d) = conditionals.directive_at(source, i) {
                // Trivia directives: mark bytes inactive (they aren't real
                // code) and advance, but don't touch the ifdef stack.
                if let Ok(r) = &d
                    && r.directive.is_trivia()
                {
                    for slot in &mut active[r.range.start..r.range.end] {
                        *slot = false;
                    }
                    i = r.range.end;
                    continue;
                }
                let (range, _) = conditionals.read(source, &d, condition(&d, symbols));
                // Directive bytes are inactive by construction.
                for slot in &mut active[range.start..range.end] {
                    *slot = false;
                }
                i = range.end;
                continue;
            }
            let lit = conditionals.is_active();
            if lit && let Some((_, range, _)) = directive_at_hash(source, i) {
                i = range.end;
                continue;
            }
            active[i] = lit;
            i += 1;
        }
        active
    }

    /// The directive that can be anywhere on a line whose `#` is at `at`, as its
    /// kind, its range and the mapping it is, if it is one. Every `#` in active
    /// code starts a token under the generators' alphabet (no strings, comments or
    /// operators hold one).
    fn directive_at_hash(
        source: &str,
        at: usize,
    ) -> Option<(SyntaxKind, Range<usize>, Option<Directive>)> {
        if let Some(r) = recognise_warn_directive_mid_line(source, at) {
            return Some((SyntaxKind::WARN_DIRECTIVE, r.range, None));
        }
        if let Some(r) = recognise_line_directive_mid_line(source, at) {
            return Some((SyntaxKind::HASH_LINE, r.range, Some(r.directive)));
        }
        let light = recognise_light_directive(source, at)?;
        Some((SyntaxKind::HASH_LIGHT, light.range, None))
    }

    /// Reference lex: drive the bare Logos lexer over `source`, then drop
    /// tokens whose byte range is not entirely active. By construction
    /// the offsets line up with the fast driver's emissions.
    pub fn reference_lex<'a>(
        source: &'a str,
        symbols: &HashSet<String>,
    ) -> Vec<(Result<Token<'a>, LexError>, Range<usize>)> {
        let active = active_mask(source, symbols);
        crate::lexer::lex(source)
            .filter(|(_, span)| span.clone().all(|j| active[j]))
            .collect()
    }

    /// Reference line-directive collector: walk the source line by line with
    /// the driver's own [`Conditionals`], and record every `#line` directive
    /// seen while the current branch is active. Valid only for sources without multi-line tokens
    /// (strings / block comments), since it has no tokeniser to skip over a
    /// `#line`-looking line buried inside a string — the same restriction
    /// the [`active_mask`] / [`reference_lex`] oracle carries.
    pub fn collect_line_directives_reference(
        source: &str,
        symbols: &HashSet<String>,
    ) -> LineDirectiveStore {
        let bytes = source.as_bytes();
        let mut conditionals = Conditionals::default();
        let mut store = LineDirectiveStore::new();
        let mut i = 0;
        while i < bytes.len() {
            let is_line_start = i == 0 || matches!(bytes[i - 1], b'\n' | b'\r');
            if is_line_start && let Some(d) = conditionals.directive_at(source, i) {
                if let Ok(r) = &d
                    && r.directive.is_trivia()
                {
                    if conditionals.is_active()
                        && let Directive::Line { number, file } = &r.directive
                    {
                        store.push(LineDirective {
                            generated_line: line_index_ref(source, r.range.start),
                            virtual_line: number.unwrap_or(0),
                            file: file.clone(),
                        });
                    }
                    i = r.range.end;
                    continue;
                }
                let (range, _) = conditionals.read(source, &d, condition(&d, symbols));
                i = range.end;
                continue;
            }
            if conditionals.is_active()
                && let Some((_, range, directive)) = directive_at_hash(source, i)
            {
                if let Some(Directive::Line { number, file }) = directive {
                    store.push(LineDirective {
                        generated_line: line_index_ref(source, i),
                        virtual_line: number.unwrap_or(0),
                        file,
                    });
                }
                i = range.end;
                continue;
            }
            i += 1;
        }
        store
    }

    /// Reference enumerator for the full-trivia directive tokens: walk the
    /// source line by line with the driver's own [`Conditionals`] and record
    /// `(SyntaxKind, range)` for every directive that
    /// `lex_with_symbols_full_trivia` should emit. Same multi-line-token
    /// caveat as [`collect_line_directives_reference`].
    pub fn collect_trivia_directives_reference(
        source: &str,
        symbols: &HashSet<String>,
    ) -> Vec<(SyntaxKind, Range<usize>)> {
        let bytes = source.as_bytes();
        let mut conditionals = Conditionals::default();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let is_line_start = i == 0 || matches!(bytes[i - 1], b'\n' | b'\r');
            if is_line_start && let Some(d) = conditionals.directive_at(source, i) {
                if let Ok(r) = &d
                    && r.directive.is_trivia()
                {
                    if conditionals.is_active() {
                        let kind = match &r.directive {
                            Directive::Line { .. } => SyntaxKind::HASH_LINE,
                            Directive::NoWarn { .. } | Directive::WarnOn { .. } => {
                                SyntaxKind::WARN_DIRECTIVE
                            }
                            _ => unreachable!("is_trivia() ⇒ Line / NoWarn / WarnOn"),
                        };
                        out.push((kind, r.range.clone()));
                    }
                    i = r.range.end;
                    continue;
                }
                let kind = match &d {
                    Ok(r) => r.directive.kind().expect("trivia handled above"),
                    Err(e) => e.keyword,
                };
                let pa = !conditionals.only_counts(kind);
                let (range, _) = conditionals.read(source, &d, condition(&d, symbols));
                // The driver emits a CC-directive trivia token over the
                // directive line whenever it is visible (parent active),
                // even if it isn't one to FCS (a no-separator `#if(FOO)`
                // still surfaces its keyword).
                if pa {
                    let cc_kind = match kind {
                        DirectiveKind::If => SyntaxKind::HASH_IF,
                        DirectiveKind::Elif => SyntaxKind::HASH_ELIF,
                        DirectiveKind::Else => SyntaxKind::HASH_ELSE,
                        DirectiveKind::EndIf => SyntaxKind::HASH_ENDIF,
                    };
                    out.push((cc_kind, range.clone()));
                }
                i = range.end;
                continue;
            }
            if conditionals.is_active()
                && let Some((kind, range, _)) = directive_at_hash(source, i)
            {
                out.push((kind, range.clone()));
                i = range.end;
                continue;
            }
            i += 1;
        }
        out
    }

    /// Independent 0-based line counter for cross-checking
    /// `line_store::line_index`. Byte-oriented (the production version is
    /// char-oriented), so a divergence in either implementation surfaces as
    /// a `generated_line` mismatch in the line-directive property test.
    fn line_index_ref(source: &str, offset: usize) -> u32 {
        let b = &source.as_bytes()[..offset.min(source.len())];
        let mut line: u32 = 0;
        let mut k = 0;
        while k < b.len() {
            match b[k] {
                b'\r' => {
                    line += 1;
                    if b.get(k + 1) == Some(&b'\n') {
                        k += 1;
                    }
                }
                b'\n' => line += 1,
                _ => {}
            }
            k += 1;
        }
        line
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directives::line_store::Remapped;
    use proptest::prelude::*;

    fn sym(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn ok_tokens<'a>(items: impl Iterator<Item = DriverItem<'a>>) -> Vec<(String, Range<usize>)> {
        items
            .filter_map(|(tok, span)| match tok {
                Ok(t) => Some((format!("{:?}", t), span)),
                Err(_) => None,
            })
            .collect()
    }

    fn ref_tokens<'a>(
        items: impl Iterator<Item = (Result<Token<'a>, LexError>, Range<usize>)>,
    ) -> Vec<(String, Range<usize>)> {
        items
            .filter_map(|(tok, span)| match tok {
                Ok(t) => Some((format!("{:?}", t), span)),
                Err(_) => None,
            })
            .collect()
    }

    // ---- example tests: active selection -----------------------------------

    #[test]
    fn empty_source_emits_no_tokens() {
        let s = sym(&[]);
        let v: Vec<_> = lex_with_symbols("", &s).collect();
        assert!(v.is_empty());
    }

    #[test]
    fn no_directives_passes_through() {
        let s = sym(&[]);
        let src = "let x = 1\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        assert!(!fast.is_empty());
    }

    #[test]
    fn if_true_arm_is_kept() {
        let s = sym(&["FOO"]);
        let src = "#if FOO\nlet x = 1\n#endif\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        // The active arm has a `let`, so we must see one in the output.
        assert!(fast.iter().any(|(t, _)| t.starts_with("Let")));
    }

    #[test]
    fn if_false_arm_is_dropped() {
        let s = sym(&[]);
        let src = "#if FOO\nlet x = 1\n#endif\nlet y = 2\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        // `let x` should not appear; only `let y`.
        let lets: Vec<_> = fast.iter().filter(|(t, _)| t.starts_with("Let")).collect();
        assert_eq!(lets.len(), 1);
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
    }

    #[test]
    fn else_arm_switches() {
        let s = sym(&[]);
        let src = "#if FOO\nlet x = 1\n#else\nlet y = 2\n#endif\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        // The else arm is selected: `y` should appear, `x` should not.
        let idents: Vec<_> = fast
            .iter()
            .filter(|(t, _)| t.starts_with("Ident"))
            .map(|(t, _)| t.clone())
            .collect();
        assert!(idents.iter().any(|t| t.contains("y")));
        assert!(!idents.iter().any(|t| t.contains("\"x\"")));
    }

    #[test]
    fn elif_first_matching_wins() {
        let s = sym(&["B"]);
        let src = "#if A\nlet x = 1\n#elif B\nlet y = 2\n#else\nlet z = 3\n#endif\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        let idents: Vec<_> = fast
            .iter()
            .filter(|(t, _)| t.starts_with("Ident"))
            .map(|(t, _)| t.clone())
            .collect();
        assert!(idents.iter().any(|t| t.contains("\"y\"")));
        assert!(!idents.iter().any(|t| t.contains("\"x\"")));
        assert!(!idents.iter().any(|t| t.contains("\"z\"")));
    }

    #[test]
    fn elif_all_false_falls_to_else() {
        let s = sym(&[]);
        let src = "#if A\nlet x = 1\n#elif B\nlet y = 2\n#else\nlet z = 3\n#endif\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        let idents: Vec<_> = fast
            .iter()
            .filter(|(t, _)| t.starts_with("Ident"))
            .map(|(t, _)| t.clone())
            .collect();
        assert!(idents.iter().any(|t| t.contains("\"z\"")));
        assert!(!idents.iter().any(|t| t.contains("\"x\"")));
        assert!(!idents.iter().any(|t| t.contains("\"y\"")));
    }

    #[test]
    fn nested_ifs_both_active() {
        let s = sym(&["A", "B"]);
        let src = "#if A\n#if B\nlet x = 1\n#endif\n#endif\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        assert!(fast.iter().any(|(t, _)| t.starts_with("Let")));
    }

    #[test]
    fn nested_inactive_inside_active_is_skipped() {
        let s = sym(&["A"]);
        let src = "#if A\n#if B\nlet x = 1\n#endif\nlet y = 2\n#endif\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        let idents: Vec<_> = fast
            .iter()
            .filter(|(t, _)| t.starts_with("Ident"))
            .map(|(t, _)| t.clone())
            .collect();
        assert!(idents.iter().any(|t| t.contains("\"y\"")));
        assert!(!idents.iter().any(|t| t.contains("\"x\"")));
    }

    #[test]
    fn nested_inside_inactive_is_skipped_entirely() {
        // The outer `#if A` is false → everything inside (including the
        // inner `#if B ... #endif`) must be skipped; only `z` survives.
        let s = sym(&["B"]);
        let src = "#if A\n#if B\nlet x = 1\n#endif\n#endif\nlet z = 3\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        let idents: Vec<_> = fast
            .iter()
            .filter(|(t, _)| t.starts_with("Ident"))
            .map(|(t, _)| t.clone())
            .collect();
        assert!(idents.iter().any(|t| t.contains("\"z\"")));
        assert!(!idents.iter().any(|t| t.contains("\"x\"")));
    }

    // ---- trivia directives -------------------------------------------------

    #[test]
    fn nowarn_line_is_swallowed_without_tokens() {
        // `#nowarn "40"` must not surface as `Hash` + `Ident("nowarn")` +
        // `String("40")` — the driver intercepts and discards the whole line.
        let s = sym(&[]);
        let src = "#nowarn \"40\"\nlet x = 1\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        // No `Hash` tokens should reach the output.
        let has_hash = fast.iter().any(|(t, _)| matches!(t, Ok(Token::Hash)));
        assert!(!has_hash, "Hash token leaked through: {:?}", fast);
        // No `String` token from the `"40"` body should reach the output.
        let has_string = fast.iter().any(|(t, _)| matches!(t, Ok(Token::String)));
        assert!(!has_string, "String token leaked through: {:?}", fast);
        // The `let x = 1` after the directive line still tokenises.
        let has_let = fast.iter().any(|(t, _)| matches!(t, Ok(Token::Let)));
        assert!(has_let, "Let after #nowarn missing: {:?}", fast);
        // No preprocessor errors.
        let errs: Vec<_> = fast.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(errs.is_empty(), "unexpected errors: {:?}", errs);
    }

    #[test]
    fn warnon_line_is_swallowed() {
        let s = sym(&[]);
        let src = "#warnon \"3218\"\nlet x = 1\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        assert!(!fast.iter().any(|(t, _)| matches!(t, Ok(Token::Hash))));
        let errs: Vec<_> = fast.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(errs.is_empty(), "unexpected errors: {:?}", errs);
    }

    #[test]
    fn line_directive_is_swallowed() {
        // `#line 5 "foo.fs"` — must not produce a `String` token from the
        // file-name payload, nor a Hash from the leading `#`.
        let s = sym(&[]);
        let src = "#line 5 \"foo.fs\"\nlet x = 1\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        assert!(!fast.iter().any(|(t, _)| matches!(t, Ok(Token::Hash))));
        assert!(!fast.iter().any(|(t, _)| matches!(t, Ok(Token::String))));
        assert!(fast.iter().any(|(t, _)| matches!(t, Ok(Token::Let))));
    }

    #[test]
    fn bare_numeric_line_directive_is_swallowed() {
        // Generated `fsyacclex.fs`-style `# 1 "fsyacclex.fsl"` — the bare-
        // numeric `#line` alternate FCS recognises via the `'#' anywhite*
        // digit+ ...` rule.
        let s = sym(&[]);
        let src = "# 1 \"fsyacclex.fsl\"\nlet x = 1\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        assert!(!fast.iter().any(|(t, _)| matches!(t, Ok(Token::Hash))));
        assert!(!fast.iter().any(|(t, _)| matches!(t, Ok(Token::String))));
        assert!(fast.iter().any(|(t, _)| matches!(t, Ok(Token::Let))));
    }

    #[test]
    fn trivia_directive_does_not_open_a_frame() {
        // A `#nowarn` line inside the source must not affect the ifdef
        // stack: a subsequent `let` still tokenises in active mode.
        let s = sym(&[]);
        let src = "#nowarn \"40\"\n#nowarn \"42\"\nlet x = 1\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = fast.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(
            !errs
                .iter()
                .any(|e| matches!(e, PreprocError::UnclosedIfAtEof { .. })),
            "trivia directive opened a frame: {:?}",
            errs
        );
        let lets = fast
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 1);
    }

    #[test]
    fn trivia_inside_inactive_arm_is_skipped_with_the_body() {
        // Inside `#if FOO` (false), a `#nowarn` line is byte-skipped along
        // with everything else in the arm. The driver doesn't need to
        // intercept it — but if it does, the outcome is the same.
        let s = sym(&[]);
        let src = "#if FOO\n#nowarn \"40\"\nlet x = 1\n#endif\nlet y = 2\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        let lets = fast
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 1, "expected only `let y`: {:?}", fast);
        let errs: Vec<_> = fast.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(errs.is_empty(), "unexpected errors: {:?}", errs);
    }

    // ---- full-trivia mode (FCS skip=false) ---------------------------------

    /// The full-trivia stream's directive-trivia tokens as `(kind, range)`.
    fn full_trivia_directives(
        src: &str,
        symbols: &HashSet<String>,
    ) -> Vec<(SyntaxKind, Range<usize>)> {
        lex_with_symbols_full_trivia(src, symbols)
            .filter_map(|(res, span)| match res {
                Ok(tt) => tt.trivia_syntax_kind().map(|k| (k, span)),
                Err(_) => None,
            })
            .collect()
    }

    #[test]
    fn trivia_token_syntax_kind_mapping() {
        assert_eq!(
            TriviaToken::HashLine.trivia_syntax_kind(),
            Some(SyntaxKind::HASH_LINE)
        );
        assert_eq!(
            TriviaToken::WarnDirective.trivia_syntax_kind(),
            Some(SyntaxKind::WARN_DIRECTIVE)
        );
        assert_eq!(
            TriviaToken::HashIf.trivia_syntax_kind(),
            Some(SyntaxKind::HASH_IF)
        );
        assert_eq!(
            TriviaToken::HashElse.trivia_syntax_kind(),
            Some(SyntaxKind::HASH_ELSE)
        );
        assert_eq!(
            TriviaToken::HashElif.trivia_syntax_kind(),
            Some(SyntaxKind::HASH_ELIF)
        );
        assert_eq!(
            TriviaToken::HashEndif.trivia_syntax_kind(),
            Some(SyntaxKind::HASH_ENDIF)
        );
        assert_eq!(
            TriviaToken::InactiveCode.trivia_syntax_kind(),
            Some(SyntaxKind::INACTIVECODE)
        );
        assert_eq!(TriviaToken::Lexed(Token::Let).trivia_syntax_kind(), None);
    }

    #[test]
    fn full_trivia_emits_warn_directive_for_nowarn() {
        let s = sym(&[]);
        let got = full_trivia_directives("#nowarn \"40\"\nlet x = 1\n", &s);
        assert_eq!(got, vec![(SyntaxKind::WARN_DIRECTIVE, 0..12)]);
    }

    #[test]
    fn full_trivia_emits_warn_directive_for_warnon() {
        let s = sym(&[]);
        let got = full_trivia_directives("#warnon \"3218\"\nlet x = 1\n", &s);
        assert_eq!(got, vec![(SyntaxKind::WARN_DIRECTIVE, 0..14)]);
    }

    /// A warn directive after other tokens on its line still takes the rest
    /// of the line (FCS's rule is a token rule), and reports FS3874.
    #[test]
    fn mid_line_warn_directive_takes_the_line_and_errs() {
        let s = sym(&[]);
        let src = "let x = 1 #nowarn \"40\" let\nlet y = 2\n";
        let got = full_trivia_directives(src, &s);
        assert_eq!(got, vec![(SyntaxKind::WARN_DIRECTIVE, 10..26)]);
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items
            .iter()
            .filter_map(|(t, sp)| t.as_ref().err().map(|e| (e.clone(), sp.clone())))
            .collect();
        assert_eq!(
            errs,
            vec![(
                PreprocError::WarnDirectiveNotFirst { range: 10..26 },
                10..26
            )]
        );
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 2, "the `let` after the directive is swallowed");
        // FCS lexes `ident '#'` as one token, so a `#` right after an
        // identifier or keyword starts no directive; after a number, a
        // bang keyword or a backticked name it does.
        for (src, directive) in [
            ("let x = (y#nowarn \"40\")\nlet after = 1\n", false),
            ("let x = (let#nowarn \"40\")\n", false),
            ("let x = (_#nowarn \"40\")\n", false),
            ("let x = (y'#nowarn \"40\")\n", false),
            ("let x = (λ2#warnon \"40\")\r\n", false),
            ("let x = (λ2 #warnon \"40\")\r\n", true),
            ("let x = (1#nowarn \"40\")\n", true),
            ("let x = (``y``#nowarn \"40\")\n", true),
            ("let!#nowarn \"40\"\n", true),
        ] {
            let found = full_trivia_directives(src, &s)
                .iter()
                .any(|(k, _)| *k == SyntaxKind::WARN_DIRECTIVE);
            assert_eq!(found, directive, "{src:?}");
        }
        // Not in an interpolated string's text, nor a dead branch.
        let quiet = "let s = $\"a #nowarn {1}\"\n#if FOO\nlet z = 1 #nowarn \"1\"\n#endif\n";
        assert!(
            full_trivia_directives(quiet, &s)
                .iter()
                .all(|(k, _)| *k != SyntaxKind::WARN_DIRECTIVE)
        );
        assert!(lex_with_symbols(quiet, &s).all(|(t, _)| t.is_ok()));
    }

    #[test]
    fn full_trivia_emits_hash_line_for_line() {
        let s = sym(&[]);
        let got = full_trivia_directives("#line 5 \"foo.fs\"\nlet x = 1\n", &s);
        assert_eq!(got, vec![(SyntaxKind::HASH_LINE, 0..16)]);
    }

    #[test]
    fn full_trivia_emits_hash_line_for_bare_numeric() {
        let s = sym(&[]);
        let got = full_trivia_directives("# 1 \"fsyacclex.fsl\"\nlet x = 1\n", &s);
        assert_eq!(got, vec![(SyntaxKind::HASH_LINE, 0..19)]);
    }

    /// A line mapping after other tokens takes the rest of its line, and maps the
    /// lines after it.
    #[test]
    fn mid_line_line_directive_takes_the_line() {
        let src = "let a = 1 #line 30 \"a.fs\" \nlet b = 2\n";
        let got = full_trivia_directives(src, &sym(&[]));
        assert_eq!(got, vec![(SyntaxKind::HASH_LINE, 10..26)]);
        let store = collect_store(src, &sym(&[]));
        assert_eq!(
            store.remap(1),
            Some(Remapped {
                file: Some("a.fs".to_owned()),
                line: 29
            })
        );
        assert_eq!(store.remap(0), None);
    }

    /// `#light "on"` can have more code after it on its line, and a bare `#light`
    /// can't.
    #[test]
    fn light_directives_are_trivia() {
        let light = |src| full_trivia_directives(src, &sym(&[]));
        assert_eq!(
            light("let a = 1\n  #light \"on\" let b = 2 #light  \n"),
            vec![
                (SyntaxKind::HASH_LIGHT, 12..23),
                (SyntaxKind::HASH_LIGHT, 34..42)
            ]
        );
        for src in ["#light let b = 2\n", "#indent\n", "#light", "a#light\n"] {
            assert_eq!(light(src), vec![], "{src:?}");
        }
    }

    /// F# has no syntax that isn't light, and says so.
    #[test]
    fn light_off_is_trivia_with_an_error() {
        let src = "#indent \"off\"\nlet b = 2\n";
        assert_eq!(
            full_trivia_directives(src, &sym(&[])),
            vec![(SyntaxKind::HASH_LIGHT, 0..13)]
        );
        assert_eq!(
            preprocess(src, &sym(&[])).errors,
            vec![(PreprocError::LightOff { range: 0..13 }, 0..13)]
        );
    }

    /// F# reports a number that is too large for an `i32`, and reads it as 0.
    #[test]
    fn a_line_number_that_is_too_large_is_zero_with_an_error() {
        for (src, hash) in [
            ("  # 2147483648\n", 2),
            ("a #line 2147483648 \"a.fs\"\r\n", 2),
            ("# ４\n", 0),
        ] {
            let range = hash..src.len();
            let read = preprocess(src, &sym(&[]));
            assert_eq!(
                read.errors,
                vec![(
                    PreprocError::InvalidLineNumber {
                        range: range.clone()
                    },
                    range
                )]
            );
            assert_eq!(read.line_directives.directives()[0].virtual_line, 0);
        }
        for src in ["# 2147483647\n", "# 0\n", "a # 00 \"9999999999\"\n"] {
            assert_eq!(preprocess(src, &sym(&[])).errors, vec![], "{src:?}");
        }
    }

    #[test]
    fn full_trivia_directive_in_active_if_is_emitted() {
        let s = sym(&["FOO"]);
        // Active `#if FOO` branch: the `#nowarn` line (byte 8, after
        // `#if FOO\n`) surfaces as a WARN_DIRECTIVE alongside the bounding
        // HASH_IF / HASH_ENDIF.
        let got = full_trivia_directives("#if FOO\n#nowarn \"40\"\nlet x = 1\n#endif\n", &s);
        assert_eq!(
            got,
            vec![
                (SyntaxKind::HASH_IF, 0..7),
                (SyntaxKind::WARN_DIRECTIVE, 8..20),
                (SyntaxKind::HASH_ENDIF, 31..37),
            ]
        );
    }

    #[test]
    fn full_trivia_directive_in_dead_if_is_suppressed() {
        let s = sym(&[]);
        // `#if BAR` (undefined) → dead then-branch: the `#nowarn` inside it
        // is *not* emitted as a WARN_DIRECTIVE (the compiler never sees it).
        // The bounding HASH_IF / HASH_ENDIF and the dead region's
        // INACTIVECODE are still present.
        let got = full_trivia_directives("#if BAR\n#nowarn \"40\"\n#endif\nlet y = 2\n", &s);
        assert!(
            !got.iter().any(|(k, _)| *k == SyntaxKind::WARN_DIRECTIVE),
            "dead-branch #nowarn surfaced: {:?}",
            got
        );
        assert_eq!(got[0], (SyntaxKind::HASH_IF, 0..7));
    }

    #[test]
    fn full_trivia_token_covers_leading_whitespace() {
        let s = sym(&[]);
        // The recognised range starts at the line start, including the
        // leading spaces before `#` (FCS's `anywhite*`).
        let got = full_trivia_directives("   #nowarn \"40\"\nlet x = 1\n", &s);
        assert_eq!(got, vec![(SyntaxKind::WARN_DIRECTIVE, 0..15)]);
    }

    #[test]
    fn full_trivia_passes_through_real_tokens() {
        let s = sym(&[]);
        // Non-directive code still lexes as `Lexed` tokens.
        let toks: Vec<_> = lex_with_symbols_full_trivia("#nowarn \"40\"\nlet x = 1\n", &s)
            .filter_map(|(res, _)| match res {
                Ok(TriviaToken::Lexed(t)) => Some(t),
                _ => None,
            })
            .collect();
        assert!(toks.iter().any(|t| matches!(t, Token::Let)));
    }

    #[test]
    fn full_trivia_partitions_if_else_endif() {
        // `#if FOO` undefined → the then-branch is dead (one INACTIVECODE
        // covering its `\nlet x = 1\n`), the `#else` branch active.
        let s = sym(&[]);
        let got = full_trivia_directives("#if FOO\nlet x = 1\n#else\nlet y = 2\n#endif\n", &s);
        assert_eq!(
            got,
            vec![
                (SyntaxKind::HASH_IF, 0..7),
                (SyntaxKind::INACTIVECODE, 7..18),
                (SyntaxKind::HASH_ELSE, 18..23),
                (SyntaxKind::HASH_ENDIF, 34..40),
            ]
        );
    }

    #[test]
    fn full_trivia_nested_dead_region_is_one_inactive_span() {
        // FOO undefined → the whole then-branch is dead. The nested
        // `#if BAR … #endif` inside it is *not* separately tokenised: it
        // collapses into the single enclosing INACTIVECODE (7..33), bounded
        // by the visible outer HASH_IF / HASH_ENDIF.
        let s = sym(&[]);
        let src = "#if FOO\n#if BAR\nlet x = 1\n#endif\n#endif\nlet y = 2\n";
        let got = full_trivia_directives(src, &s);
        assert_eq!(
            got,
            vec![
                (SyntaxKind::HASH_IF, 0..7),
                (SyntaxKind::INACTIVECODE, 7..33),
                (SyntaxKind::HASH_ENDIF, 33..39),
            ]
        );
    }

    #[test]
    fn full_trivia_dead_branch_malformed_bytes_are_inactive_not_lexed() {
        // The whole point of the directive layer: an unterminated `(*` in a
        // dead branch is covered by INACTIVECODE and never reaches the lexer.
        let s = sym(&[]);
        let src = "#if FOO\n(* unterminated\n#endif\nlet y = 2\n";
        let items: Vec<_> = lex_with_symbols_full_trivia(src, &s).collect();
        assert!(
            !items.iter().any(|(res, _)| res.is_err()),
            "dead branch was lexed: {:?}",
            items
        );
        assert_eq!(
            full_trivia_directives(src, &s),
            vec![
                (SyntaxKind::HASH_IF, 0..7),
                (SyntaxKind::INACTIVECODE, 7..24),
                (SyntaxKind::HASH_ENDIF, 24..30),
            ]
        );
        assert!(
            items
                .iter()
                .any(|(res, _)| matches!(res, Ok(TriviaToken::Lexed(Token::Let)))),
            "`let y = 2` after the dead branch did not lex: {:?}",
            items
        );
    }

    // ---- #line directive capture -------------------------------------------

    fn collect_store(src: &str, symbols: &HashSet<String>) -> LineDirectiveStore {
        let mut driver = lex_with_symbols(src, symbols);
        for _ in driver.by_ref() {}
        driver.line_directives().clone()
    }

    #[test]
    fn line_directive_with_file_is_captured() {
        let s = sym(&[]);
        let store = collect_store("#line 5 \"foo.fs\"\nlet x = 1\n", &s);
        assert_eq!(
            store.directives(),
            &[LineDirective {
                generated_line: 0,
                virtual_line: 5,
                file: Some("foo.fs".to_string()),
            }]
        );
    }

    #[test]
    fn bare_numeric_line_directive_is_captured() {
        // fslex/fsyacc emit the `# N "file"` alternate.
        let s = sym(&[]);
        let store = collect_store("# 1 \"fsyacclex.fsl\"\nlet x = 1\n", &s);
        assert_eq!(
            store.directives(),
            &[LineDirective {
                generated_line: 0,
                virtual_line: 1,
                file: Some("fsyacclex.fsl".to_string()),
            }]
        );
    }

    #[test]
    fn line_directive_without_file_is_captured() {
        let s = sym(&[]);
        let store = collect_store("#line 10\nlet x = 1\n", &s);
        assert_eq!(
            store.directives(),
            &[LineDirective {
                generated_line: 0,
                virtual_line: 10,
                file: None,
            }]
        );
    }

    #[test]
    fn line_directive_in_active_branch_is_captured() {
        let s = sym(&["FOO"]);
        let store = collect_store("#if FOO\n#line 5 \"a.fs\"\nlet x = 1\n#endif\n", &s);
        assert_eq!(
            store.directives(),
            &[LineDirective {
                generated_line: 1,
                virtual_line: 5,
                file: Some("a.fs".to_string()),
            }]
        );
    }

    #[test]
    fn line_directive_in_inactive_branch_is_not_captured() {
        // The F# compiler never sees a `#line` in a dead branch, so it must
        // not take effect.
        let s = sym(&[]);
        let store = collect_store("#if FOO\n#line 5 \"a.fs\"\n#endif\nlet y = 2\n", &s);
        assert!(store.is_empty(), "dead-branch #line captured: {:?}", store);
    }

    #[test]
    fn multiple_line_directives_recorded_in_source_order() {
        let s = sym(&[]);
        let store = collect_store(
            "#line 100 \"a.fs\"\nlet x = 1\n#line 200 \"b.fs\"\nlet y = 2\n",
            &s,
        );
        assert_eq!(
            store.directives(),
            &[
                LineDirective {
                    generated_line: 0,
                    virtual_line: 100,
                    file: Some("a.fs".to_string()),
                },
                LineDirective {
                    generated_line: 2,
                    virtual_line: 200,
                    file: Some("b.fs".to_string()),
                },
            ]
        );
    }

    #[test]
    fn line_directive_as_last_line_is_captured() {
        let s = sym(&[]);
        let store = collect_store("let x = 1\n#line 7 \"z.fs\"\n", &s);
        assert_eq!(
            store.directives(),
            &[LineDirective {
                generated_line: 1,
                virtual_line: 7,
                file: Some("z.fs".to_string()),
            }]
        );
    }

    #[test]
    fn eof_terminated_line_directive_is_not_captured() {
        // FCS's `#line` rule anchors on a trailing newline; a directive that
        // runs straight into EOF is not recognised, so nothing is captured.
        let s = sym(&[]);
        let store = collect_store("let x = 1\n#line 7 \"z.fs\"", &s);
        assert!(
            store.is_empty(),
            "EOF-terminated #line captured: {:?}",
            store
        );
    }

    #[test]
    fn nowarn_and_warnon_do_not_populate_the_store() {
        let s = sym(&[]);
        let store = collect_store("#nowarn \"40\"\n#warnon \"42\"\nlet x = 1\n", &s);
        assert!(store.is_empty(), "non-#line trivia captured: {:?}", store);
    }

    // ---- multi-line tokens straddling directives ---------------------------

    #[test]
    fn triple_string_containing_pseudo_directive_is_not_intercepted() {
        // Triple-quoted string contains text that *looks* like an `#endif`
        // at column 0 — but Logos emits the whole string as one token,
        // and the directive layer only inspects bytes *between* tokens.
        let s = sym(&["FOO"]);
        let src = "#if FOO\nlet x = \"\"\"hi\n#endif inside\"\"\"\n#endif\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        // Should be: Let, WS, Ident("x"), WS, Equals, WS, TripleString, Newline.
        let ok_count = fast.iter().filter(|(t, _)| t.is_ok()).count();
        assert!(ok_count > 0);
        let has_triple = fast
            .iter()
            .any(|(t, _)| matches!(t, Ok(Token::TripleString)));
        assert!(has_triple, "expected a TripleString token");
        // And the outer `#endif` line should close the frame: no
        // unclosed-if errors.
        let errs: Vec<_> = fast
            .iter()
            .filter_map(|(t, _)| match t {
                Err(e) => Some(e.clone()),
                Ok(_) => None,
            })
            .collect();
        assert!(errs.is_empty(), "unexpected errors: {:?}", errs);
    }

    #[test]
    fn block_comment_in_inactive_branch_is_not_lexed() {
        // The unterminated `(*` would crash the bare lexer, but it's in
        // a skipped branch so the driver never sees it.
        let s = sym(&[]);
        let src = "#if FOO\n(* unterminated\n#endif\nlet y = 2\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        // We should still get the `let y = 2` after the closing #endif.
        let has_let = fast.iter().any(|(t, _)| matches!(t, Ok(Token::Let)));
        assert!(has_let, "expected Let token; got {:?}", fast);
        // And no lexer error.
        let lex_errs: Vec<_> = fast
            .iter()
            .filter_map(|(t, _)| match t {
                Err(PreprocError::Lex(_)) => Some(()),
                _ => None,
            })
            .collect();
        assert!(lex_errs.is_empty(), "unexpected lex errors");
    }

    #[test]
    fn unterminated_string_in_inactive_branch_is_not_lexed() {
        let s = sym(&[]);
        let src = "#if FOO\nlet bad = \"oops\n#endif\nlet y = 2\n";
        let fast: Vec<_> = lex_with_symbols(src, &s).collect();
        let has_let = fast.iter().any(|(t, _)| matches!(t, Ok(Token::Let)));
        assert!(has_let);
        let lex_errs: Vec<_> = fast
            .iter()
            .filter_map(|(t, _)| match t {
                Err(PreprocError::Lex(_)) => Some(()),
                _ => None,
            })
            .collect();
        assert!(lex_errs.is_empty(), "unexpected lex errors");
    }

    // ---- error paths -------------------------------------------------------

    #[test]
    fn unmatched_endif_is_reported_and_skipped() {
        let s = sym(&[]);
        let src = "let x = 1\n#endif\nlet y = 2\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items
            .iter()
            .filter_map(|(t, _)| match t {
                Err(e) => Some(e.clone()),
                Ok(_) => None,
            })
            .collect();
        assert_eq!(errs.len(), 1);
        assert!(matches!(errs[0], PreprocError::UnmatchedEndIf { .. }));
        // `let y = 2` still tokenises.
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 2);
    }

    #[test]
    fn orphan_else_is_reported() {
        let s = sym(&[]);
        let src = "let x = 1\n#else\nlet y = 2\n";
        let errs: Vec<_> = lex_with_symbols(src, &s)
            .filter_map(|(t, _)| t.err())
            .collect();
        assert!(matches!(errs[0], PreprocError::OrphanElse { .. }));
    }

    #[test]
    fn orphan_elif_is_reported() {
        let s = sym(&[]);
        let src = "let x = 1\n#elif FOO\nlet y = 2\n";
        let errs: Vec<_> = lex_with_symbols(src, &s)
            .filter_map(|(t, _)| t.err())
            .collect();
        assert!(matches!(errs[0], PreprocError::OrphanElif { .. }));
    }

    #[test]
    fn double_else_is_reported() {
        let s = sym(&[]);
        let src = "#if FOO\n#else\nlet x = 1\n#else\nlet y = 2\n#endif\n";
        let errs: Vec<_> = lex_with_symbols(src, &s)
            .filter_map(|(t, _)| t.err())
            .collect();
        assert!(
            errs.iter()
                .any(|e| matches!(e, PreprocError::DoubleElse { .. })),
            "no DoubleElse in {:?}",
            errs
        );
    }

    #[test]
    fn elif_after_else_is_reported() {
        let s = sym(&[]);
        let src = "#if FOO\n#else\nlet x = 1\n#elif BAR\nlet y = 2\n#endif\n";
        let errs: Vec<_> = lex_with_symbols(src, &s)
            .filter_map(|(t, _)| t.err())
            .collect();
        assert!(
            errs.iter()
                .any(|e| matches!(e, PreprocError::ElifAfterElse { .. })),
            "no ElifAfterElse in {:?}",
            errs
        );
    }

    #[test]
    fn double_else_in_inactive_parent_is_suppressed() {
        // The inner chain sits inside a false outer `#if`. Its two
        // `#else` lines are depth-skipped, not diagnosed — FCS behaviour.
        let s = sym(&[]);
        let src = "#if FOO\n#if BAR\n#else\n#else\n#endif\n#endif\n";
        let errs: Vec<_> = lex_with_symbols(src, &s)
            .filter_map(|(t, _)| t.err())
            .collect();
        assert!(
            !errs
                .iter()
                .any(|e| matches!(e, PreprocError::DoubleElse { .. })),
            "should not emit DoubleElse for chain inside inactive parent, got: {:?}",
            errs
        );
    }

    #[test]
    fn elif_after_else_in_inactive_parent_is_suppressed() {
        let s = sym(&[]);
        let src = "#if FOO\n#if BAR\n#else\n#elif BAZ\n#endif\n#endif\n";
        let errs: Vec<_> = lex_with_symbols(src, &s)
            .filter_map(|(t, _)| t.err())
            .collect();
        assert!(
            !errs
                .iter()
                .any(|e| matches!(e, PreprocError::ElifAfterElse { .. })),
            "should not emit ElifAfterElse for chain inside inactive parent, got: {:?}",
            errs
        );
    }

    #[test]
    fn a_bad_condition_in_a_nested_branch_is_reported() {
        let source = "#if FOO\n#if !\n#elif (\n#endif\n#endif\nlet y = 2\n";
        let errors: Vec<_> = preprocess(source, &sym(&[]))
            .errors
            .into_iter()
            .map(|(error, range)| {
                assert!(matches!(error, PreprocError::Directive(_)), "{error:?}");
                &source[range]
            })
            .collect();
        assert_eq!(errors, ["#if !", "#elif ("]);
    }

    /// FCS checks once what comes after a directive. After extra text it reads the rest
    /// of the line as ordinary code, and so it doesn't report FS1171 for a carriage
    /// return there.
    #[test]
    fn extra_text_before_a_lone_carriage_return_is_one_error() {
        for source in ["#if A\n#endif X\r\n", "#if A\n#endif X\r"] {
            let errors = preprocess(source, &sym(&[])).errors;
            assert_eq!(errors.len(), 1, "{source:?}: {errors:?}");
        }
    }

    #[test]
    fn unclosed_if_at_eof_is_reported() {
        let s = sym(&[]);
        let src = "#if FOO\nlet x = 1\n";
        let errs: Vec<_> = lex_with_symbols(src, &s)
            .filter_map(|(t, _)| t.err())
            .collect();
        assert_eq!(errs.len(), 1);
        assert!(matches!(errs[0], PreprocError::UnclosedIfAtEof { .. }));
    }

    #[test]
    fn malformed_if_body_is_directive_error_and_skipped() {
        let s = sym(&[]);
        // `#if !` is a parse error in the body. The driver treats it as
        // `#if false` and emits a Directive error.
        let src = "#if !\nlet x = 1\n#endif\nlet y = 2\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let has_directive_err = items
            .iter()
            .any(|(t, _)| matches!(t, Err(PreprocError::Directive(_))));
        assert!(has_directive_err);
        // `let x` is skipped; `let y` survives.
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 1);
    }

    #[test]
    fn bare_if_at_eof_does_not_open_a_frame() {
        // Mirrors `E_UnmatchedIf01.fs`. FCS emits "must have ident" but
        // doesn't enter a conditional section, so no `UnclosedIfAtEof`.
        let s = sym(&[]);
        let src = "#if\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items.iter().filter_map(|(t, _)| t.clone().err()).collect();
        let has_directive_err = errs.iter().any(|e| matches!(e, PreprocError::Directive(_)));
        assert!(
            has_directive_err,
            "expected Directive error, got {:?}",
            errs
        );
        assert!(
            !errs
                .iter()
                .any(|e| matches!(e, PreprocError::UnclosedIfAtEof { .. })),
            "should not emit UnclosedIfAtEof for bare #if, got {:?}",
            errs
        );
    }

    #[test]
    fn if_with_no_separator_does_not_open_a_frame() {
        // `#if(FOO)` is invalid (FCS requires `anywhite+` between `#if`
        // and the body). We emit the directive error and resume lexing
        // in the surrounding mode — the `(`, `FOO`, `)` on the same
        // line tokenise normally, and subsequent lines stay active.
        let s = sym(&[]);
        let src = "#if(FOO)\nlet x = 1\nlet y = 2\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(
            errs.iter().any(|e| matches!(e, PreprocError::Directive(_))),
            "expected Directive error, got {:?}",
            errs
        );
        // Both `let x` and `let y` should tokenise — we did not skip
        // into a phantom conditional section.
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(
            lets, 2,
            "expected two Lets (both lines active); items: {:?}",
            items
        );
        // The trailing `(FOO)` must still appear as real tokens — the
        // missing-separator recovery only consumes the keyword.
        let toks: Vec<_> = items.iter().filter_map(|(t, _)| t.clone().ok()).collect();
        assert!(
            toks.iter().any(|t| matches!(t, Token::LParen)),
            "expected an LParen from `(FOO)`; got {:?}",
            toks
        );
        assert!(
            toks.iter().any(|t| matches!(t, Token::Ident("FOO"))),
            "expected `Ident(\"FOO\")` from `(FOO)`; got {:?}",
            toks
        );
        assert!(
            toks.iter().any(|t| matches!(t, Token::RParen)),
            "expected an RParen from `(FOO)`; got {:?}",
            toks
        );
    }

    #[test]
    fn bare_elif_does_not_change_arm_state() {
        // `#if FOO` is true; an inner bare `#elif` must not deactivate
        // the arm. FCS reports the missing-ident error but leaves the
        // ifdef stack alone.
        let s = sym(&["FOO"]);
        let src = "#if FOO\nlet x = 1\n#elif\nlet y = 2\n#endif\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(
            errs.iter().any(|e| matches!(e, PreprocError::Directive(_))),
            "expected Directive error, got {:?}",
            errs
        );
        // The original arm stays selected, so both `let x` and `let y`
        // appear.
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 2);
    }

    #[test]
    fn if_with_separator_but_empty_body_opens_false_frame() {
        // `#if   ` matches the FCS `#if anywhite+ anystring` rule, so it
        // *does* open a conditional frame (with `false`). The body inside
        // is skipped — including an unterminated `"` that would crash the
        // bare lexer — and the matching `#endif` closes the frame.
        let s = sym(&[]);
        let src = "#if   \nlet bad = \"oops\n#endif\nlet y = 2\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(
            errs.iter().any(|e| matches!(e, PreprocError::Directive(_))),
            "expected Directive error, got {:?}",
            errs
        );
        // No UnmatchedEndIf — the frame absorbed the closer.
        assert!(
            !errs
                .iter()
                .any(|e| matches!(e, PreprocError::UnmatchedEndIf { .. })),
            "should not report UnmatchedEndIf — frame was opened, got {:?}",
            errs
        );
        // No lexer error from the unterminated string — body was skipped.
        assert!(
            !errs.iter().any(|e| matches!(e, PreprocError::Lex(_))),
            "should not lex the inactive body, got {:?}",
            errs
        );
        // `let y` after the `#endif` survives.
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 1);
    }

    #[test]
    fn elif_with_separator_but_empty_body_deactivates_arm() {
        // After a true `#if A`, a malformed `#elif   ` (with separator,
        // empty body) reaches the body-evaluation path and is treated as
        // `#elif false`. Combined with the rule "no further arm may light
        // once one has", the chain stays inactive after this point.
        let s = sym(&["A"]);
        let src = "#if A\nlet x = 1\n#elif   \nlet y = 2\n#endif\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(
            errs.iter().any(|e| matches!(e, PreprocError::Directive(_))),
            "expected Directive error, got {:?}",
            errs
        );
        // `let x` is the selected arm; `let y` is in the `#elif` arm and
        // does not run (the chain already burned its single light on `A`).
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 1);
    }

    // ---- corpus fixtures ---------------------------------------------------

    fn read_fixture(name: &str) -> Option<String> {
        let base = std::env::var("BORZOI_CORPUS").ok()?;
        let path = std::path::PathBuf::from(base).join(
            format!(
                "tests/FSharp.Compiler.ComponentTests/resources/tests/Conformance/LexicalAnalysis/ConditionalCompilation/{}",
                name
            ),
        );
        std::fs::read_to_string(path).ok()
    }

    #[test]
    fn fixture_nested_01() {
        let Some(src) = read_fixture("Nested01.fs") else {
            return;
        };
        let s = sym(&["DEFINED1", "DEFINED2"]);
        // Driver should consume the file without preprocessor errors and
        // agree with the reference token stream.
        let fast: Vec<_> = lex_with_symbols(&src, &s).collect();
        let errs: Vec<_> = fast
            .iter()
            .filter_map(|(t, _)| match t {
                Err(e) => Some(e.clone()),
                Ok(_) => None,
            })
            .collect();
        assert!(errs.is_empty(), "unexpected errors: {:?}", errs);
        let fast_toks = ok_tokens(fast.into_iter());
        let reference = ref_tokens(reference::reference_lex(&src, &s).into_iter());
        assert_eq!(fast_toks, reference);
    }

    #[test]
    fn fixture_nested_02() {
        let Some(src) = read_fixture("Nested02.fs") else {
            return;
        };
        let s = sym(&["DEFINED1", "DEFINED2", "DEFINED3"]);
        let fast: Vec<_> = lex_with_symbols(&src, &s).collect();
        let errs: Vec<_> = fast
            .iter()
            .filter_map(|(t, _)| match t {
                Err(e) => Some(e.clone()),
                Ok(_) => None,
            })
            .collect();
        assert!(errs.is_empty(), "unexpected errors: {:?}", errs);
        let fast_toks = ok_tokens(fast.into_iter());
        let reference = ref_tokens(reference::reference_lex(&src, &s).into_iter());
        assert_eq!(fast_toks, reference);
    }

    #[test]
    fn fixture_in_comment_01_lexes_cleanly() {
        // The whole point of the directive layer: an unterminated `(*`
        // sits in an inactive branch and the lexer never sees it.
        let Some(src) = read_fixture("InComment01.fs") else {
            return;
        };
        let s = sym(&[]);
        let items: Vec<_> = lex_with_symbols(&src, &s).collect();
        let lex_errs: Vec<_> = items
            .iter()
            .filter_map(|(t, _)| match t {
                Err(PreprocError::Lex(e)) => Some(*e),
                _ => None,
            })
            .collect();
        assert!(lex_errs.is_empty(), "lex errors: {:?}", lex_errs);
    }

    /// `#if`/`#endif` lines crossing the inside of an interpolated-string
    /// fill. The directive driver invalidates the inner lexer at each
    /// directive boundary; without snapshotting the [`InterpDriver`]'s
    /// frame stack, the rebuilt lexer would lose track of the open fill
    /// and tokenise the closing `}` as a plain `RBrace`. The reference
    /// `crate::lexer::lex` keeps the fill alive (no recreation involved),
    /// so any divergence here is the fast driver dropping frame state.
    #[test]
    fn interp_fill_straddling_directive_preserves_frames() {
        let s = sym(&[]);
        let src = "$\"{\n#if FOO\n1\n#endif\n}\"\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
        // Sanity-check that the End token actually made it through both
        // pipelines — if the frame stack were dropped, fast would emit
        // an `RBrace` here instead.
        assert!(
            fast.iter().any(|(t, _)| t.contains("InterpString(End")),
            "fast driver missing interp End token: {:?}",
            fast
        );
    }

    /// Same as above but with the `#if` arm selected (`FOO` defined).
    /// The fill body's `1` survives, but the directive boundaries still
    /// invalidate the lexer at the `#if` and `#endif` lines, so the
    /// frame snapshot/restore must be exercised twice. Reference still
    /// sees a single continuous fill — divergence would indicate the
    /// fast driver lost frames on either invalidation.
    #[test]
    fn interp_fill_straddling_active_directive_preserves_frames() {
        let s = sym(&["FOO"]);
        let src = "$\"{\n#if FOO\n1\n#endif\n}\"\n";
        let fast = ok_tokens(lex_with_symbols(src, &s));
        let reference = ref_tokens(reference::reference_lex(src, &s).into_iter());
        assert_eq!(fast, reference);
    }

    #[test]
    fn fixture_in_string_literal_03_lexes_cleanly() {
        let Some(src) = read_fixture("InStringLiteral03.fs") else {
            return;
        };
        let s = sym(&[]);
        let items: Vec<_> = lex_with_symbols(&src, &s).collect();
        let lex_errs: Vec<_> = items
            .iter()
            .filter_map(|(t, _)| match t {
                Err(PreprocError::Lex(e)) => Some(*e),
                _ => None,
            })
            .collect();
        assert!(lex_errs.is_empty(), "lex errors: {:?}", lex_errs);
    }

    // ---- property tests ----------------------------------------------------

    /// A "balanced" source: a sequence of content lines, trivia directives
    /// (`#line` / `#light` / `#nowarn` / `#warnon`), and well-formed `#if … #endif`
    /// blocks (optionally with `#else`). Generated under an alphabet that
    /// excludes `"`, `(`, `` ` ``, `'`, `#`, `\r`, `\n` inside content so we
    /// never produce multi-line tokens or stray directive-like lines.
    #[derive(Clone, Debug)]
    enum Block {
        Content(String),
        /// A `#line` directive line. `bare` selects the `# N "f"`
        /// alternate over `#line N "f"`; both are newline-terminated by
        /// `render`, so both parse to `Directive::Line`. `lead` is as for
        /// `Warn`.
        Line {
            number: u32,
            file: Option<String>,
            bare: bool,
            lead: Option<String>,
        },
        /// A `#light` or `#indent "on"`, after `lead` as for `Warn`, and with
        /// `after` after it, which is empty for a bare `#light`.
        Light {
            text: &'static str,
            lead: Option<String>,
            after: String,
        },
        /// A `#nowarn` / `#warnon` directive (`on` selects `#warnon`), at
        /// the start of its line, or after `lead` and a space: content
        /// that, unless blank, puts the directive mid-line (FS3874).
        Warn {
            on: bool,
            lead: Option<String>,
        },
        If {
            ident: String,
            then_blocks: Vec<Block>,
            else_blocks: Option<Vec<Block>>,
        },
    }

    fn arb_content() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop_oneof![
                Just(' '),
                Just('\t'),
                Just('a'),
                Just('b'),
                Just('x'),
                Just('y'),
                Just('1'),
                Just('2'),
                Just('+'),
                Just('='),
                Just(';'),
                Just(','),
                Just('-'),
                Just('.'),
                Just('_'),
            ],
            0..12,
        )
        .prop_map(|cs| cs.into_iter().collect())
    }

    fn arb_ident() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("A".to_string()),
            Just("B".to_string()),
            Just("C".to_string()),
            Just("D".to_string()),
        ]
    }

    fn arb_line_block() -> impl Strategy<Value = Block> {
        (
            0u32..1000,
            prop::option::of(prop_oneof![
                Just("foo.fsl".to_string()),
                Just("bar.fsy".to_string()),
            ]),
            any::<bool>(),
            prop::option::of(arb_content()),
        )
            .prop_map(|(number, file, bare, lead)| Block::Line {
                number,
                file,
                bare,
                lead,
            })
    }

    fn arb_light_block() -> impl Strategy<Value = Block> {
        let text = prop::sample::select(vec!["#light", "#light \"on\"", "#indent \t\"on\""]);
        (text, prop::option::of(arb_content()), arb_content()).prop_map(|(text, lead, after)| {
            Block::Light {
                text,
                lead,
                after: if text == "#light" {
                    String::new()
                } else {
                    after
                },
            }
        })
    }

    fn arb_warn_block() -> impl Strategy<Value = Block> {
        (any::<bool>(), prop::option::of(arb_content()))
            .prop_map(|(on, lead)| Block::Warn { on, lead })
    }

    fn arb_block() -> impl Strategy<Value = Block> {
        let leaf = arb_content().prop_map(Block::Content);
        leaf.prop_recursive(3, 16, 3, |inner| {
            prop_oneof![
                arb_content().prop_map(Block::Content),
                arb_line_block(),
                arb_warn_block(),
                arb_light_block(),
                (
                    arb_ident(),
                    prop::collection::vec(inner.clone(), 0..3),
                    prop::option::of(prop::collection::vec(inner, 0..3)),
                )
                    .prop_map(|(ident, then_blocks, else_blocks)| Block::If {
                        ident,
                        then_blocks,
                        else_blocks,
                    }),
            ]
        })
    }

    fn render(blocks: &[Block], out: &mut String) {
        for b in blocks {
            match b {
                Block::Content(s) => {
                    out.push_str(s);
                    out.push('\n');
                }
                Block::Light { text, lead, after } => {
                    if let Some(lead) = lead {
                        out.push_str(lead);
                        out.push(' ');
                    }
                    out.push_str(text);
                    out.push_str(after);
                    out.push('\n');
                }
                Block::Line {
                    number,
                    file,
                    bare,
                    lead,
                } => {
                    if let Some(lead) = lead {
                        out.push_str(lead);
                        out.push(' ');
                    }
                    out.push_str(if *bare { "# " } else { "#line " });
                    out.push_str(&number.to_string());
                    if let Some(f) = file {
                        out.push_str(" \"");
                        out.push_str(f);
                        out.push('"');
                    }
                    out.push('\n');
                }
                Block::Warn { on, lead } => {
                    if let Some(lead) = lead {
                        out.push_str(lead);
                        out.push(' ');
                    }
                    out.push_str(if *on { "#warnon " } else { "#nowarn " });
                    out.push_str("\"40\"");
                    out.push('\n');
                }
                Block::If {
                    ident,
                    then_blocks,
                    else_blocks,
                } => {
                    out.push_str("#if ");
                    out.push_str(ident);
                    out.push('\n');
                    render(then_blocks, out);
                    if let Some(eb) = else_blocks {
                        out.push_str("#else\n");
                        render(eb, out);
                    }
                    out.push_str("#endif\n");
                }
            }
        }
    }

    fn arb_program() -> impl Strategy<Value = String> {
        prop::collection::vec(arb_block(), 0..4).prop_map(|blocks| {
            let mut s = String::new();
            render(&blocks, &mut s);
            s
        })
    }

    /// Directives in any order, many of them wrong: with extra text, without a matching
    /// `#if`, or with an odd line ending.
    fn arb_directive_lines() -> impl Strategy<Value = String> {
        let line = prop::sample::select(vec![
            "#if A",
            "#if !A",
            "#if (",
            "#if",
            "#elif B",
            "#elif (",
            "#elif",
            "#else",
            "#endif",
            "#else X",
            "#endif X",
            " #endifX",
            "#endif!",
            "#else #if A",
            "#endif #else",
            "#else \"\"\"",
            "\"\"\"",
            "#nowarn \"1\"",
            "a #nowarn \"1\"",
            "#line 3",
            "a #line 3",
            "#light",
            "a #light \"on\" a",
            "#light \"off\"",
            "a",
            "(*",
            "*)",
            "",
        ]);
        let end = prop::sample::select(vec!["\n", "\n", "\n", "\r\n", "\r", "\r\r\n"]);
        prop::collection::vec((line, end), 0..10).prop_map(|lines| {
            lines
                .into_iter()
                .map(|(line, end)| format!("{line}{end}"))
                .collect()
        })
    }

    fn arb_symbols() -> impl Strategy<Value = HashSet<String>> {
        prop::collection::hash_set(arb_ident(), 0..5)
    }

    fn check_driver_is_total(s: &str, symbols: &HashSet<String>) -> Result<(), TestCaseError> {
        // Just consume the iterator and make sure it terminates.
        let _: Vec<_> = lex_with_symbols(s, symbols).collect();
        Ok(())
    }

    /// Full-trivia mode never panics either.
    fn check_full_trivia_is_total(s: &str, symbols: &HashSet<String>) -> Result<(), TestCaseError> {
        let _: Vec<_> = lex_with_symbols_full_trivia(s, symbols).collect();
        Ok(())
    }

    /// Additive-equivalence: full-trivia mode only *inserts* directive
    /// trivia. Dropping the `HashLine` / `WarnDirective` markers and
    /// unwrapping `Lexed` recovers the swallow-mode stream exactly —
    /// token-for-token, span-for-span, error-for-error.
    fn check_full_trivia_minus_directives_equals_swallow(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let full: Vec<_> = lex_with_symbols_full_trivia(s, symbols)
            .filter_map(|(res, span)| match res {
                Ok(TriviaToken::Lexed(t)) => Some((Ok(t), span)),
                // Every non-`Lexed` marker is pure trivia — drop it.
                Ok(_) => None,
                Err(e) => Some((Err(e), span)),
            })
            .collect();
        let swallow: Vec<_> = lex_with_symbols(s, symbols).collect();
        prop_assert_eq!(full, swallow);
        Ok(())
    }

    /// The emitted *directive* trivia tokens (kind + span), in order,
    /// equal an independent reference walk over the visible directives
    /// (active-branch `#line` / `#nowarn` / `#warnon` and parent-active
    /// `#if` / `#else` / `#elif` / `#endif`). `INACTIVECODE` is excluded
    /// here — the dead-region partition is covered by
    /// `full_trivia_tokens_partition_source` /
    /// `inactive_code_covers_only_dead_bytes`.
    fn check_full_trivia_directive_spans_match_reference(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let fast: Vec<(SyntaxKind, Range<usize>)> = lex_with_symbols_full_trivia(s, symbols)
            .filter_map(|(res, span)| match res {
                Ok(tt) => match tt.trivia_syntax_kind() {
                    Some(SyntaxKind::INACTIVECODE) | None => None,
                    Some(k) => Some((k, span)),
                },
                Err(_) => None,
            })
            .collect();
        let reference = reference::collect_trivia_directives_reference(s, symbols);
        prop_assert_eq!(fast, reference);
        Ok(())
    }

    /// Byte-completeness: in full-trivia mode the emitted token spans
    /// tile `[0, source.len())` with no gaps or overlaps, and their texts
    /// concatenate back to the source. A token that the lexer can't read
    /// (an `Err(Lex)` item) is one of them. Any other error covers bytes
    /// that a token covers already.
    fn check_full_trivia_tokens_partition_source(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let spans: Vec<Range<usize>> = lex_with_symbols_full_trivia(s, symbols)
            .filter_map(|(res, span)| {
                matches!(res, Ok(_) | Err(PreprocError::Lex(_))).then_some(span)
            })
            .collect();
        let mut end = 0usize;
        for span in &spans {
            prop_assert_eq!(span.start, end, "gap/overlap before {:?}", span);
            end = span.end;
        }
        prop_assert_eq!(end, s.len(), "tokens do not reach EOF");
        let concat: String = spans.iter().map(|sp| &s[sp.clone()]).collect();
        prop_assert_eq!(concat, s);
        Ok(())
    }

    /// Every `INACTIVECODE` token covers only inactive (dead-branch)
    /// bytes — it never overlaps active code (which must lex) or a
    /// visible directive line.
    fn check_inactive_code_covers_only_dead_bytes(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let active = reference::active_mask(s, symbols);
        for (res, span) in lex_with_symbols_full_trivia(s, symbols) {
            if matches!(res, Ok(TriviaToken::InactiveCode)) {
                for i in span.clone() {
                    prop_assert!(
                        !active[i],
                        "INACTIVECODE over active byte {} in {:?}",
                        i,
                        span
                    );
                }
            }
        }
        Ok(())
    }

    fn check_fast_matches_reference_on_balanced_sources(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let fast = ok_tokens(lex_with_symbols(s, symbols));
        let reference = ref_tokens(reference::reference_lex(s, symbols).into_iter());
        prop_assert_eq!(fast, reference);
        Ok(())
    }

    /// The only errors on balanced sources are FS3874s, one over each
    /// visible warn directive with other text before it on its line.
    ///
    /// This doesn't check a source that has a carriage return without a line feed. F#
    /// reports an error if one comes after a directive, and reads on as active code. So
    /// the source may not be balanced for F#.
    fn check_no_errors_on_balanced_sources(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        if s.replace("\r\n", "\n").contains('\r') {
            return Ok(());
        }
        let errs: Vec<_> = lex_with_symbols(s, symbols)
            .filter_map(|(t, span)| t.err().map(|e| (e, span)))
            .collect();
        let expected: Vec<_> = reference::collect_trivia_directives_reference(s, symbols)
            .into_iter()
            .filter(|(kind, range)| {
                *kind == SyntaxKind::WARN_DIRECTIVE
                    && s[..range.start]
                        .rsplit(['\n', '\r'])
                        .next()
                        .is_some_and(|line| !line.trim().is_empty())
            })
            .map(|(_, range)| {
                (
                    PreprocError::WarnDirectiveNotFirst {
                        range: range.clone(),
                    },
                    range,
                )
            })
            .collect();
        prop_assert_eq!(errs, expected, "errors on balanced source {:?}", s);
        Ok(())
    }

    /// The driver's captured `#line` store matches the independent
    /// reference collector on balanced sources.
    fn check_line_directives_match_reference(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let fast = collect_store(s, symbols);
        let reference = reference::collect_line_directives_reference(s, symbols);
        prop_assert_eq!(fast, reference);
        Ok(())
    }

    /// The errors come in the order of their places in the source, as
    /// [`Preprocessed::errors`] promises.
    fn check_errors_are_in_source_order(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let starts: Vec<usize> = preprocess(s, symbols)
            .errors
            .iter()
            .map(|(_, span)| span.start)
            .collect();
        prop_assert!(
            starts.is_sorted(),
            "errors out of order in {:?}: {:?}",
            s,
            starts
        );
        Ok(())
    }

    /// Text after a misplaced `#else` or `#endif` that could mean something: other
    /// directives, and the start of a string or a comment.
    fn arb_text_after_directive() -> impl Strategy<Value = String> {
        let word = prop::sample::select(vec![
            "a",
            "#if A",
            "#if !A",
            "#elif A",
            "#else",
            "#endif",
            "#if (",
            "# 3",
            "#line 3 \"x\"",
            "#nowarn 1",
            "\"",
            "\"\"\"",
            "$\"{",
            "(*",
            "(* c *)",
            "//",
            "`",
            "é",
            "/",
        ]);
        prop::collection::vec(word, 1..4)
            .prop_map(|words| words.join(" "))
            .prop_filter("a comment belongs to the directive", |text| {
                !text.starts_with("//")
            })
    }

    /// We skip the line of a misplaced `#else` or `#endif`. So text there, after a space,
    /// changes no token, error, line mapping or `#elif`. It only moves what comes later.
    fn check_text_after_a_misplaced_directive_is_skipped(
        s: &str,
        text: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        // Where a misplaced word is the last thing on its line, and has no comment.
        let ends: Vec<usize> = preprocess(s, symbols)
            .errors
            .into_iter()
            .filter(|(e, _)| {
                matches!(
                    e,
                    PreprocError::OrphanElse { .. }
                        | PreprocError::DoubleElse { .. }
                        | PreprocError::UnmatchedEndIf { .. }
                )
            })
            .map(|(_, span)| span)
            .filter(|span| !s[span.clone()].contains("//"))
            .map(|span| span.end)
            .filter(|&end| end == s.len() || s[end..].starts_with(['\n', '\r']))
            .collect();
        // `s` with this after each of those words, and where it ends each time.
        let insert = |added: &str| {
            let (mut out, mut from, mut after) = (String::new(), 0, Vec::new());
            for &end in &ends {
                out.push_str(&s[from..end]);
                out.push_str(added);
                after.push(out.len());
                from = end;
            }
            out.push_str(&s[from..]);
            (out, after)
        };
        let (plain, spaces_end) = insert(" ");
        let (texted, _) = insert(&format!(" {text}"));
        // An error or a token that ends at a space still ends there. What starts there is
        // the end of the line.
        let shift = |at: usize, is_end: bool| {
            let before = spaces_end
                .iter()
                .filter(|&&end| end < at || (end == at && !is_end))
                .count();
            at + before * text.len()
        };
        let read = |s: &str, shift: &dyn Fn(usize, bool) -> usize| {
            let moved =
                |span: Range<usize>| shift(span.start, false)..shift(span.end, !span.is_empty());
            let mut driver = lex_with_symbols(s, symbols);
            let items: Vec<_> = driver
                .by_ref()
                .map(|(item, span)| match item {
                    Ok(token) => (format!("{token:?}"), moved(span)),
                    Err(e) => (e.diagnostic_message(), moved(e.reporting_span(span))),
                })
                .collect();
            let lines = driver.line_directives().clone();
            let mut driver = lex_with_symbols_full_trivia(s, symbols);
            driver.by_ref().for_each(drop);
            let elifs: Vec<_> = driver
                .elif_directives()
                .iter()
                .cloned()
                .map(moved)
                .collect();
            (items, lines, elifs)
        };
        prop_assert_eq!(
            read(&plain, &shift),
            read(&texted, &|at, _| at),
            "{:?} and {:?}",
            plain,
            texted
        );
        Ok(())
    }

    /// Captured directives are ascending by `generated_line` — the
    /// ordering invariant the future remap query depends on.
    fn check_captured_generated_lines_are_ascending(
        s: &str,
        symbols: &HashSet<String>,
    ) -> Result<(), TestCaseError> {
        let store = collect_store(s, symbols);
        let lines: Vec<u32> = store
            .directives()
            .iter()
            .map(|d| d.generated_line)
            .collect();
        let mut sorted = lines.clone();
        sorted.sort_unstable();
        prop_assert_eq!(lines, sorted);
        Ok(())
    }

    /// The symbol sets the hostile pass preprocesses each text under: none,
    /// the generator's, and the ones the hostile alphabet's directives test.
    fn hostile_symbol_sets() -> [HashSet<String>; 3] {
        let set = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
        [
            set(&[]),
            set(&["A", "B", "C", "D"]),
            set(&["EDITING", "COMPILED", "INTERACTIVE"]),
        ]
    }

    /// Whether the reference reads `text` as the generator writes its
    /// programs: the reference finds a directive at any line start, so a
    /// string or a block comment that spans lines (one the generator never
    /// writes) is out of its domain. So is a directive inside a string or a
    /// comment. Conservatively, a text is in the domain when no line holds a
    /// `"""`, each closes every `(*` it opens, each holds an even number of `"`
    /// that no backslash escapes, and none has a [`hidden_hash`].
    fn reference_reads(text: &str) -> bool {
        // A byte order mark is no text before the first line's directive.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        text.split(['\n', '\r']).all(|line| {
            let quotes = line
                .match_indices('"')
                .filter(|(i, _)| !line[..*i].ends_with('\\'));
            !line.contains("\"\"\"")
                && line.matches("(*").count() == line.matches("*)").count()
                && quotes.count() % 2 == 0
                && !hidden_hash(line)
        })
    }

    /// Whether `line` holds a `#` that the reference may take for the start of a
    /// directive, and F#'s lexer doesn't: one that could be in a string or a
    /// comment, or that is part of a name such as `a#`.
    fn hidden_hash(line: &str) -> bool {
        const BLANK: [char; 2] = [' ', '\t'];
        line.match_indices('#').any(|(i, _)| {
            let (before, after) = (&line[..i], &line[i + 1..]);
            let number = after.strip_prefix("line").unwrap_or(after);
            let is_directive = number
                .trim_start_matches(BLANK)
                .starts_with(|c: char| c.is_ascii_digit())
                || ["light", "indent", "nowarn", "warnon"]
                    .iter()
                    .any(|word| after.starts_with(word));
            let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '\'') || !c.is_ascii();
            is_directive
                && (["//", "\"", "(*"].iter().any(|open| before.contains(open))
                    || before.ends_with(is_name))
        })
    }

    #[test]
    fn the_reference_reads_no_hidden_directive() {
        for outside in [
            "// C# 12+ and #line 1 \"Other.fs\" in a comment\n",
            "a (* #light *)\n",
            "\" #line 1\"\n",
            "a#1\n",
        ] {
            assert!(!reference_reads(outside), "{outside:?}");
        }
        for inside in [
            "#line 1 \"Other.fs\"\n",
            "\u{feff}#line 1 \"Other.fs\"\n",
            "  # 1\n",
            "a # 1\n",
            "a #light \"on\" a\n",
            "a #nowarn \"40\"\n",
        ] {
            assert!(reference_reads(inside), "{inside:?}");
        }
    }

    /// Every property of the driver above, over hostile source text
    /// (`hostile::source`, the `driver_source` census): a few fixed programs
    /// under every mutation, then [`arb_program`]'s, a mutation mixed into
    /// one in `hostile::RATE`; each under every one of
    /// [`hostile_symbol_sets`]. The mutations keep a program's conditionals
    /// balanced, so the properties stated of balanced sources are owed, of
    /// the texts the reference reads ([`reference_reads`]); the driver's own
    /// properties are owed of every text.
    #[test]
    fn every_property_holds_over_hostile_source() {
        use borzoi_oracle_harness::hostile::{coverage, source};
        let census = coverage::open(file!(), "driver_source", &[]);
        let fixed = [
            "",
            "a = 1\n",
            "#if A\nx\n#else\ny\n#endif\n#line 3 \"foo.fsl\"\nb\n",
            "a #nowarn \"40\"\n#warnon \"40\"\n# 7\n",
            "a #line 7\nb #light \"on\" c\n#light\n",
        ];
        type Property = fn(&str, &HashSet<String>) -> Result<(), TestCaseError>;
        // Properties of the driver alone, owed of every text.
        let total: [Property; 6] = [
            check_errors_are_in_source_order,
            check_driver_is_total,
            check_full_trivia_is_total,
            check_full_trivia_minus_directives_equals_swallow,
            check_full_trivia_tokens_partition_source,
            check_captured_generated_lines_are_ascending,
        ];
        // Properties against the line-based reference, owed of the texts it
        // reads as the generator writes them (`reference_reads`).
        let against_reference: [Property; 5] = [
            check_full_trivia_directive_spans_match_reference,
            check_inactive_code_covers_only_dead_bytes,
            check_fast_matches_reference_on_balanced_sources,
            check_no_errors_on_balanced_sources,
            check_line_directives_match_reference,
        ];
        source::sweep(
            census,
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --lib \
             directives::driver::tests::every_property_holds_over_hostile_source",
            &fixed,
            arb_program(),
            |text| {
                let read = reference_reads(text);
                let owed = total
                    .iter()
                    .chain(read.then_some(&against_reference).into_iter().flatten());
                for symbols in hostile_symbol_sets() {
                    for property in owed.clone() {
                        property(text, &symbols).map_err(|e| format!("under {symbols:?}: {e}"))?;
                    }
                }
                Ok(if read {
                    "all hold"
                } else {
                    "the driver's own hold"
                })
            },
        );
    }

    proptest! {
        #[test]
        fn driver_is_total(s in arb_program(), symbols in arb_symbols()) {
            check_driver_is_total(&s, &symbols)?;
        }

        #[test]
        fn errors_are_in_source_order(s in arb_directive_lines(), symbols in arb_symbols()) {
            check_errors_are_in_source_order(&s, &symbols)?;
            check_full_trivia_tokens_partition_source(&s, &symbols)?;
            check_full_trivia_minus_directives_equals_swallow(&s, &symbols)?;
        }

        #[test]
        fn text_after_a_misplaced_directive_is_skipped(
            s in arb_directive_lines(),
            text in arb_text_after_directive(),
            symbols in arb_symbols(),
        ) {
            check_text_after_a_misplaced_directive_is_skipped(&s, &text, &symbols)?;
        }

        #[test]
        fn full_trivia_is_total(s in arb_program(), symbols in arb_symbols()) {
            check_full_trivia_is_total(&s, &symbols)?;
        }

        #[test]
        fn full_trivia_minus_directives_equals_swallow(s in arb_program(),
            symbols in arb_symbols(),) {
            check_full_trivia_minus_directives_equals_swallow(&s, &symbols)?;
        }

        #[test]
        fn full_trivia_directive_spans_match_reference(s in arb_program(),
            symbols in arb_symbols(),) {
            check_full_trivia_directive_spans_match_reference(&s, &symbols)?;
        }

        #[test]
        fn full_trivia_tokens_partition_source(s in arb_program(),
            symbols in arb_symbols(),) {
            check_full_trivia_tokens_partition_source(&s, &symbols)?;
        }

        #[test]
        fn inactive_code_covers_only_dead_bytes(s in arb_program(),
            symbols in arb_symbols(),) {
            check_inactive_code_covers_only_dead_bytes(&s, &symbols)?;
        }

        #[test]
        fn fast_matches_reference_on_balanced_sources(s in arb_program(),
            symbols in arb_symbols(),) {
            check_fast_matches_reference_on_balanced_sources(&s, &symbols)?;
        }

        #[test]
        fn no_errors_on_balanced_sources(s in arb_program(),
            symbols in arb_symbols(),) {
            check_no_errors_on_balanced_sources(&s, &symbols)?;
        }

        #[test]
        fn line_directives_match_reference(s in arb_program(),
            symbols in arb_symbols(),) {
            check_line_directives_match_reference(&s, &symbols)?;
        }

        #[test]
        fn captured_generated_lines_are_ascending(s in arb_program(),
            symbols in arb_symbols(),) {
            check_captured_generated_lines_are_ascending(&s, &symbols)?;
        }
    }

    // ---- the symbols a preprocessing queried --------------------------------
    //
    // The property itself, over generated sources and hostile source text, is
    // `tests/all/preprocessor_queried_symbols.rs`.

    /// Recording what the preprocessor asks leaves both drivers shareable
    /// across threads, as they were.
    #[test]
    fn the_drivers_stay_sync() {
        fn sync<T: Sync>() {}
        sync::<Driver<'static, 'static>>();
        sync::<FullTriviaDriver<'static, 'static>>();
    }

    /// The property's witnesses. A short-circuited operand and a
    /// directive-like line in a string are never asked about. A later arm
    /// after a taken one, and a condition nested in a dead branch, are, since
    /// the driver evaluates every directive it recognises before it applies
    /// the state around it.
    #[test]
    fn queried_symbols_are_the_names_the_preprocessor_asked_about() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("#if A || B\n#endif\n", &["A"], &["A"]),
            ("#if A || B\n#endif\n", &[], &["A", "B"]),
            ("#if A && B\n#endif\n", &[], &["A"]),
            ("#if A\n#if B\n#endif\n#endif\n", &[], &["A", "B"]),
            ("#if A\n#elif B\n#endif\n", &["A"], &["A", "B"]),
            ("#if A\n#elif B\n#endif\n", &[], &["A", "B"]),
            ("let s = \"\"\"\n#if A\n\"\"\"\n", &[], &[]),
            ("#if !(A || B) && C\n#endif\n", &[], &["A", "B", "C"]),
        ];
        let mut failures = Vec::new();
        for (source, defined, expected) in cases {
            let symbols: HashSet<String> = defined.iter().map(|s| s.to_string()).collect();
            let queried: Vec<String> = preprocess(source, &symbols)
                .queried_symbols
                .into_iter()
                .collect();
            if queried != *expected {
                failures.push(format!(
                    "{source:?} under {defined:?}: {queried:?}, not {expected:?}"
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
