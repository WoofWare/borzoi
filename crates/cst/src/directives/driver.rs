//! Stateful preprocessor driver: `#if` / `#elif` / `#else` / `#endif`.
//!
//! Wraps the Logos lexer with a small state machine, `IfdefState`, which is
//! the state FCS's `lex.fsl` keeps: the open `#if` chains, and whether it is
//! reading live code or skipping dead code. Only live code reaches the lexer. Inactive
//! bodies are byte-walked without being tokenised, which is what lets us
//! handle fixtures like `ConditionalCompilation/InComment01.fs` whose
//! inactive arm contains an unterminated `(*` — the raw lexer would
//! choke, but the directive layer never feeds those bytes to it.
//!
//! Public API:
//!
//! ```ignore
//! pub fn lex_with_symbols<'a, 'b>(
//!     source: &'a str,
//!     symbols: &'b HashSet<String>,
//! ) -> Driver<'a, 'b>
//! ```
//!
//! The two lifetimes are deliberately separate: emitted tokens borrow
//! only from `source` (their `Item` is `(Result<Token<'a>, _>, _)`), so a
//! caller may build a short-lived `HashSet` of symbols just for
//! preprocessing and still hold on to the collected tokens for as long
//! as `source` lives.
//!
//! The returned [`Driver`] is `Iterator<Item = (Result<Token<'a>,
//! PreprocError>, Range<usize>)>`. Directive errors and preprocessor
//! semantic errors (unmatched `#endif`, double `#else`, unclosed `#if`
//! at EOF, …) appear inline in the stream as `Err(_)` items, the same
//! way Logos surfaces lexer errors. The directive layer is recoverable:
//! what a malformed or misplaced directive does to the state is FCS's
//! (a bad `#if` body is treated as `false`), so a single error doesn't
//! desynchronise the rest of the file.
//!
//! Correctness oracles: FCS, over every short run of directive lines
//! (`tests/all/directive_run_grid.rs`); and, for the tokens and spans of
//! balanced sources, a generated program's own tree, which knows each byte it
//! renders as live, dead or a directive's without reading the text back.

use std::collections::VecDeque;
use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use crate::directives::expr::Expr;
use crate::directives::line::{
    Directive, DirectiveError, DirectiveErrorKind, DirectiveKind, Recognised,
    recognise_conditional_mid_line, recognise_dead_conditional, recognise_directive,
    recognise_warn_directive_mid_line,
};
use crate::directives::line_store::{LineDirective, LineDirectiveStore, line_index};
use crate::language_version::{LanguageFeature, LanguageVersion};
use crate::lexer::interp::{Frame as InterpFrame, InterpDriver};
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

/// Errors reported by the preprocessor layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreprocError {
    /// Underlying Logos lexer error from an active branch.
    Lex(LexError),
    /// The condition of an `#if` or `#elif` is malformed (`#if !`). The
    /// directive still acts, its condition taken as false, unless no white
    /// space separates its keyword from what follows.
    Directive(DirectiveError),
    /// A directive that acted has text after it on its line other than a
    /// `// ...` comment (FS1171), or a lone carriage return. Lexing goes on
    /// live after that text, whichever branch the directive chose.
    TextAfterDirective { range: Range<usize> },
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
    /// EOF reached with at least one `#if` unclosed. As in FCS, one error
    /// however many are open, at the latest directive that acted in the
    /// innermost: its `#if`, `#elif` or `#else`, or, in dead code, the last
    /// directive read there.
    UnclosedIfAtEof { directive: Range<usize>, eof: usize },
    /// A `#nowarn` / `#warnon` after other tokens on its line (FS3874). The
    /// directive still takes the rest of the line, as in FCS.
    WarnDirectiveNotFirst { range: Range<usize> },
    /// A conditional directive after other tokens on its line. It still acts,
    /// as in FCS.
    ConditionalNotFirst {
        keyword: DirectiveKind,
        range: Range<usize>,
    },
}

impl PreprocError {
    /// The byte span this error should be squiggled at, given the span the
    /// driver paired with it in its token stream. For every variant this is
    /// the paired span, except [`UnclosedIfAtEof`](PreprocError::UnclosedIfAtEof),
    /// whose paired span is a zero-width point at EOF — there we use the
    /// unclosed directive's span so the diagnostic lands on visible source.
    ///
    /// This is the single source of truth for "which bytes does a preproc error
    /// cover", shared by the parser (which surfaces these in its error list) and
    /// the LSP's lexer-diagnostics producer. Sharing it keeps the two in lockstep
    /// so the LSP's overlap-dedup reliably drops the parser's duplicate of an
    /// error the lexer producer already reports.
    pub fn reporting_span(&self, paired_span: Range<usize>) -> Range<usize> {
        match self {
            PreprocError::UnclosedIfAtEof { directive, .. } => directive.clone(),
            _ => paired_span,
        }
    }

    /// A human-readable, one-line diagnostic message for this error. Used by
    /// the parser when it surfaces a preprocessor error in its error list and
    /// by the LSP's lexer-diagnostics producer, so the two never drift.
    pub fn diagnostic_message(&self) -> String {
        match self {
            PreprocError::Lex(e) => lex_error_message(e).to_string(),
            PreprocError::Directive(e) => directive_error_message(e),
            PreprocError::TextAfterDirective { .. } => {
                "malformed directive: unexpected tokens after the directive".to_string()
            }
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
            PreprocError::ConditionalNotFirst { keyword, .. } => format!(
                "{} directive must appear as the first non-whitespace character on a line",
                match keyword {
                    DirectiveKind::If => "#if",
                    DirectiveKind::Elif => "#elif",
                    DirectiveKind::Else => "#else",
                    DirectiveKind::EndIf => "#endif",
                }
            ),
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
    }
}

/// A token in the shared preprocessor stream: either a real lexer [`Token`]
/// from an active branch, or a trivia marker for a directive line or a dead
/// (`#if`-eliminated) region that swallow-mode (FCS `skip=true`) drops.
/// Mirrors FCS's `skip=false` behaviour, where these surface as the
/// `HASH_LINE` / `WARN_DIRECTIVE` / `HASH_IF` / … / `INACTIVECODE` hidden
/// tokens.
///
/// The public [`Driver`] only ever yields [`TriviaToken::Lexed`] (it runs
/// the core in swallow mode); the marker variants are produced only by the
/// full-trivia mode. The `#line` / `#nowarn` / `#warnon` markers
/// ([`HashLine`](TriviaToken::HashLine) /
/// [`WarnDirective`](TriviaToken::WarnDirective)) are emitted by the trivia
/// driver; the conditional-compilation markers
/// ([`HashIf`](TriviaToken::HashIf) …
/// [`InactiveCode`](TriviaToken::InactiveCode)) by a later stage — see
/// `docs/completed/parser-ifdef-plan.md`.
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
    /// `#if …` — maps to [`crate::syntax::SyntaxKind::HASH_IF`].
    HashIf,
    /// `#else` — maps to [`crate::syntax::SyntaxKind::HASH_ELSE`].
    HashElse,
    /// `#elif …` — maps to [`crate::syntax::SyntaxKind::HASH_ELIF`].
    HashElif,
    /// `#endif` — maps to [`crate::syntax::SyntaxKind::HASH_ENDIF`].
    HashEndif,
    /// A dead (`#if`-eliminated) region — maps to
    /// [`crate::syntax::SyntaxKind::INACTIVECODE`].
    InactiveCode,
}

impl<'a> TriviaToken<'a> {
    /// The trivia [`SyntaxKind`] this marker maps to, or `None` for
    /// [`TriviaToken::Lexed`] (whose tree kind is the parser's concern).
    /// This is the single edge connecting the full-trivia stream to the
    /// directive / inactive-code tree vocabulary.
    pub fn trivia_syntax_kind(&self) -> Option<SyntaxKind> {
        match self {
            TriviaToken::HashLine => Some(SyntaxKind::HASH_LINE),
            TriviaToken::WarnDirective => Some(SyntaxKind::WARN_DIRECTIVE),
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

/// Which directive of an open chain was the latest to act on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arm {
    If,
    /// An `#elif`: one that was taken, or one that ended a live arm. Either
    /// way an arm of the chain has been read live, so none after it is.
    Elif,
    Else,
}

/// An open `#if` chain: `lex.fsl`'s `LexerIfdefStackEntry`.
#[derive(Debug, Clone)]
struct Chain {
    arm: Arm,
    /// The lexeme of the directive `arm` names.
    lexeme: Range<usize>,
}

/// Which of `lex.fsl`'s two rules reads on.
#[derive(Debug, Clone)]
enum Mode {
    /// Its `token` rule.
    Live,
    /// Its `ifdefSkip` rule.
    Skip {
        /// How many `#if`s opened in the dead code are open. They have no
        /// [`Chain`]: nothing in them can be live.
        nested: usize,
        /// The lexeme of the latest directive to act.
        since: Range<usize>,
    },
}

/// The conditional-compilation state, which is `lex.fsl`'s: `args.ifdefStack`,
/// and the rule that reads on with its arguments. The mode is a fact of its
/// own, not one the chains imply: an error in dead code leaves lexing live
/// there, with the chains around it as they were.
#[derive(Debug, Clone)]
struct IfdefState {
    chains: Vec<Chain>,
    mode: Mode,
}

impl IfdefState {
    fn new() -> Self {
        IfdefState {
            chains: Vec::new(),
            mode: Mode::Live,
        }
    }

    fn is_live(&self) -> bool {
        matches!(self.mode, Mode::Live)
    }

    /// Whether `lex.fsl` gives a directive read in this state a token of its
    /// own, rather than making it part of the inactive code around it.
    fn shows(&self, kind: DirectiveKind) -> bool {
        match self.mode {
            Mode::Live => true,
            Mode::Skip { nested, .. } => nested == 0 && kind != DirectiveKind::If,
        }
    }

    /// Apply the directive whose lexeme is `lexeme` and whose condition, for an
    /// `#if` or `#elif`, is `condition`.
    ///
    /// An error is `lex.fsl`'s `LEX_FAILURE`: the directive does not act, and
    /// lexing goes on live straight after its lexeme. A directive that acts
    /// leaves the mode it chose, which holds from the end of its line.
    fn apply(
        &mut self,
        kind: DirectiveKind,
        condition: bool,
        lexeme: Range<usize>,
    ) -> Result<(), PreprocError> {
        let was_live = match &mut self.mode {
            Mode::Live => true,
            Mode::Skip { nested, since } => {
                if *nested > 0 || kind == DirectiveKind::If {
                    match kind {
                        DirectiveKind::If => *nested += 1,
                        DirectiveKind::EndIf => *nested -= 1,
                        DirectiveKind::Elif | DirectiveKind::Else => {}
                    }
                    *since = lexeme;
                    return Ok(());
                }
                false
            }
        };
        let live_if = |live: bool, since: Range<usize>| {
            if live {
                Mode::Live
            } else {
                Mode::Skip { nested: 0, since }
            }
        };
        let arm = match kind {
            DirectiveKind::If => {
                self.chains.push(Chain {
                    arm: Arm::If,
                    lexeme: lexeme.clone(),
                });
                self.mode = live_if(condition, lexeme);
                return Ok(());
            }
            DirectiveKind::EndIf => {
                self.mode = Mode::Live;
                return match self.chains.pop() {
                    Some(_) => Ok(()),
                    None => Err(PreprocError::UnmatchedEndIf { range: lexeme }),
                };
            }
            DirectiveKind::Elif => Arm::Elif,
            DirectiveKind::Else => Arm::Else,
        };
        let failure = match self.chains.last_mut() {
            None if arm == Arm::Else => PreprocError::OrphanElse { range: lexeme },
            None => PreprocError::OrphanElif { range: lexeme },
            Some(chain) if chain.arm == Arm::Else => {
                let (range, prev_else) = (lexeme, chain.lexeme.clone());
                if arm == Arm::Else {
                    PreprocError::DoubleElse { range, prev_else }
                } else {
                    PreprocError::ElifAfterElse { range, prev_else }
                }
            }
            Some(chain) => {
                // An arm of the chain has been read live if this directive
                // ends one, or if an `#elif` of it was taken.
                let taken = was_live || chain.arm == Arm::Elif;
                let live = !taken && (arm == Arm::Else || condition);
                // An `#elif` in dead code that is not taken leaves no trace.
                if arm == Arm::Else || was_live || live {
                    *chain = Chain {
                        arm,
                        lexeme: lexeme.clone(),
                    };
                }
                self.mode = live_if(live, lexeme);
                return Ok(());
            }
        };
        self.mode = Mode::Live;
        Err(failure)
    }

    /// The end of the source: the lexeme FCS reports the unclosed `#if` at, if
    /// one is open. Leaves nothing open.
    fn finish(&mut self) -> Option<Range<usize>> {
        let latest = self.chains.drain(..).next_back().map(|c| c.lexeme);
        match std::mem::replace(&mut self.mode, Mode::Live) {
            Mode::Live => latest,
            Mode::Skip { since, .. } => Some(since),
        }
    }
}

/// Public swallow-mode preprocessor iterator (FCS `skip=true`): yields the
/// active-branch [`Token`] stream with `#line` / `#nowarn` / `#warnon`
/// directives swallowed, exactly as before this refactor. A thin wrapper
/// over the private `DriverCore`; in swallow mode the core never yields a
/// directive marker, so unwrapping [`TriviaToken::Lexed`] in `next` is
/// total.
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
    /// The active-branch `#line` directives seen so far, in source order.
    /// Delegates to the inner core's `line_directives`.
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
    state: IfdefState,
    /// Where lexing last went on after a directive. White space before it is
    /// the directive's.
    resumed_at: usize,
    /// One-shot flag: have we emitted the EOF unclosed-if errors yet?
    eof_done: bool,
    /// Where the last active token ended, when its text is an FCS `ident`
    /// (keywords included). FCS lexes `ident '#'` as one token, so a `#`
    /// starting here is that token's, and never begins a warn directive.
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
    /// whitespace body (`anywhite+ anystring`) its rules read as a directive,
    /// in active *and* skipped branches and at any nesting depth (lex.fsl's
    /// three `CheckLanguageFeatureAndRecover` sites). A bare `#elif` (no
    /// separator) is excluded, matching FCS, which treats it as whitespace. Recorded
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

/// Construct a swallow-mode driver iterator over `source` with the given
/// symbol set (FCS `skip=true`). `#line` / `#nowarn` / `#warnon` directives
/// are recognised and dropped without emitting a token.
pub fn lex_with_symbols<'a, 'b>(source: &'a str, symbols: &'b HashSet<String>) -> Driver<'a, 'b> {
    Driver(Queued::new(DriverCore::new(source, symbols, false, true)))
}

/// Construct a *full-trivia* driver iterator over `source` (FCS
/// `skip=false`): like [`lex_with_symbols`], but `#line` / `#nowarn` /
/// `#warnon` directives in **active** branches surface as
/// [`TriviaToken::HashLine`] / [`TriviaToken::WarnDirective`] tokens over
/// their recognised line range instead of being swallowed. Directives in
/// inactive (`#if`-eliminated) branches are still dropped — the compiler
/// never sees them. See `docs/completed/hashline-warndirective-trivia-plan.md`.
pub fn lex_with_symbols_full_trivia<'a, 'b>(
    source: &'a str,
    symbols: &'b HashSet<String>,
) -> FullTriviaDriver<'a, 'b> {
    lex_with_symbols_full_trivia_at(source, symbols, LanguageVersion::Preview)
}

/// [`lex_with_symbols_full_trivia`], lexing as FCS's lexer does at `lang`:
/// below F# 8.0 a `$$"""` opener is read as a `$"""` one
/// ([`LanguageFeature::ExtendedStringInterpolation`]).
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

/// What the preprocessor reports about a source under a symbol set, beside
/// its tokens: every error, and the `#line` directives that relocate
/// diagnostics.
///
/// A parse records it ([`crate::parser::Parse::preprocessor`]) from the one
/// lex it makes, so a consumer of both the tree and these needs no second
/// lex; [`preprocess`] computes it alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preprocessed {
    /// Every error the preprocessor reported, lexer errors in active code
    /// included, in stream order, each with the span the driver paired it
    /// with: the `Err` items [`lex_with_symbols`] yields.
    pub errors: Vec<(PreprocError, Range<usize>)>,
    /// The active-branch `#line` directives, in source order: what
    /// [`Driver::line_directives`] holds once the driver is drained.
    pub line_directives: LineDirectiveStore,
    /// Every symbol the preprocessor asked about: what
    /// [`Driver::queried_symbols`] holds once the driver is drained. The
    /// preprocessing reads its symbol set through these names alone, so any
    /// set that agrees with this one on them preprocesses the source the
    /// same way: the same tokens, errors and `#line` directives.
    pub queried_symbols: BTreeSet<String>,
}

/// [`Preprocessed`] for `source` under `symbols`, by draining the
/// swallow-mode driver ([`lex_with_symbols`]). The full-trivia lex a parse
/// makes reports the same (checked under the `token-reference` feature on
/// every lex, and by `preprocessed_reference` over generated sources).
pub fn preprocess(source: &str, symbols: &HashSet<String>) -> Preprocessed {
    preprocess_at(source, symbols, LanguageVersion::Preview)
}

/// [`preprocess`], lexing as FCS's lexer does at `lang`
/// ([`lex_with_symbols_full_trivia_at`]): the lexer errors in active code can
/// differ below F# 8.0, where a `$$"""` opener is read as a `$"""` one.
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

/// Full-trivia preprocessor iterator (FCS `skip=false`). Unlike [`Driver`],
/// its item is a [`TriviaToken`], so active-branch directive trivia is
/// preserved. Built by [`lex_with_symbols_full_trivia`].
pub struct FullTriviaDriver<'a, 'b>(Queued<'a, 'b>);

impl<'a, 'b> Iterator for FullTriviaDriver<'a, 'b> {
    type Item = (Result<TriviaToken<'a>, PreprocError>, Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }
}

impl<'a, 'b> FullTriviaDriver<'a, 'b> {
    /// The active-branch `#line` directives seen so far, in source order.
    /// Delegates to the inner core's `line_directives`.
    pub fn line_directives(&self) -> &LineDirectiveStore {
        self.0.core.line_directives()
    }

    /// The symbols the preprocessor has asked about so far
    /// ([`Preprocessed::queried_symbols`]).
    pub fn queried_symbols(&self) -> &BTreeSet<String> {
        self.0.core.symbols.queried()
    }

    /// Spans of the `#elif` directives FCS feature-checks for
    /// `LanguageFeature.PreprocessorElif`, in source order — every `#elif` with
    /// a separating whitespace body, in any branch and at any nesting depth;
    /// bare `#elif` excluded. The parser maps each to an FS3350 diagnostic under
    /// a pre-11.0 language version. Valid once the driver has been drained.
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
                && let Some(result) = if self.currently_active() {
                    recognise_directive(self.source, self.pos)
                } else {
                    recognise_dead_conditional(self.source, self.pos)
                }
            {
                match result {
                    Ok(r) if r.directive.is_trivia() => self.trivia_directive(r, out),
                    result => self.conditional(result, self.pos, false, out),
                }
                return true;
            }

            if self.pos >= self.source.len() {
                if !self.eof_done {
                    self.eof_done = true;
                    let eof = self.source.len();
                    // Full-trivia: cover a trailing dead region (a file ending
                    // mid-dead-branch) before the unclosed-`#if` errors.
                    self.fill_inactive_gap(eof, out);
                    if let Some(directive) = self.state.finish() {
                        out.push((
                            Err(PreprocError::UnclosedIfAtEof { directive, eof }),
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
                // A directive after other tokens on its line. FCS's directive
                // rules are token rules, so one acts here too, and FCS reports
                // it as misplaced.
                if matches!(tok, Ok(Token::Hash)) && self.ident_end != Some(start) {
                    if let Some(r) = recognise_warn_directive_mid_line(self.source, start) {
                        let range = r.range.clone();
                        self.ident_end = None;
                        self.trivia_directive(r, out);
                        out.push((
                            Err(PreprocError::WarnDirectiveNotFirst {
                                range: range.clone(),
                            }),
                            range,
                        ));
                        return true;
                    }
                    if let Some(result) = recognise_conditional_mid_line(self.source, start) {
                        self.ident_end = None;
                        self.conditional(result, start, true, out);
                        return true;
                    }
                }
                self.ident_end = is_fcs_ident(&self.source[start..end]).then_some(end);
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
            state: IfdefState::new(),
            resumed_at: 0,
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
        self.state.is_live()
    }

    /// The `#line` directives seen so far in active branches, in source
    /// order. Complete only once the iterator has been fully consumed;
    /// reading it mid-stream reflects directives encountered up to the last
    /// yielded token. See `docs/completed/line-directive-remap-plan.md`.
    pub fn line_directives(&self) -> &LineDirectiveStore {
        &self.line_directives
    }

    /// 0-based generated line of `offset`, advancing the cached scan
    /// position. `offset` must be `>= self.line_scan_offset` (callers
    /// capture directives in source order) and must sit on a line start, so
    /// the counted stretch never splits a `\r\n` pair. Counting only the new
    /// stretch keeps total capture work linear in the source length.
    fn generated_line_at(&mut self, offset: usize) -> u32 {
        let offset = offset.min(self.source.len());
        debug_assert!(offset >= self.line_scan_offset);
        let chunk = &self.source[self.line_scan_offset..offset];
        self.line_scan_line += line_index(chunk, chunk.len());
        self.line_scan_offset = offset;
        self.line_scan_line
    }

    /// A live `#nowarn` / `#warnon` / `#line`, which leaves the `#if` state
    /// alone. In swallow mode (FCS `skip=true`) the driver advances past the
    /// line without emitting a token; in full-trivia mode (`skip=false`) the
    /// directive surfaces as a `TriviaToken` over its range. In dead code
    /// these are text ([`recognise_dead_conditional`]).
    fn trivia_directive(&mut self, r: Recognised, out: &mut impl Sink<'a>) {
        if let Directive::Line { number, file } = &r.directive {
            let generated_line = self.generated_line_at(r.range.start);
            self.line_directives.push(LineDirective {
                generated_line,
                virtual_line: *number,
                file: file.clone(),
            });
        }
        if self.trivia_mode
            && let Some(tt) = directive_trivia_token(&r.directive)
        {
            self.emit_trivia_marker(tt, r.range.clone(), out);
        }
        self.resume_at(r.range.end);
    }

    /// A conditional directive whose text starts at `start`: its line's start,
    /// or its `#` when it is `mid_line`. Applies it, then reads what is left of
    /// its line as `lex.fsl`'s `endline` rule does.
    fn conditional(
        &mut self,
        result: Result<Recognised, DirectiveError>,
        start: usize,
        mid_line: bool,
        out: &mut impl Sink<'a>,
    ) {
        // The keyword, where its lexeme ends, its condition's value, and the
        // error in that condition, if any.
        let (kind, lexeme_end, condition, condition_error) = match result {
            Ok(r) => {
                let kind = r.directive.kind().expect("a conditional directive");
                let condition = match &r.directive {
                    Directive::If(e) | Directive::Elif(e) => self.eval_expr(e),
                    _ => false,
                };
                (kind, r.range.end, condition, None)
            }
            Err(e) => match e.kind {
                // FCS has a rule of its own for an `#if` / `#elif` without the
                // white space: an error, and lexing goes on after the keyword.
                DirectiveErrorKind::MissingSeparator => {
                    let range = e.range.clone();
                    if self.trivia_mode {
                        self.emit_trivia_marker(cc_directive_marker(e.keyword), range.clone(), out);
                    }
                    out.push((Err(PreprocError::Directive(e)), range.clone()));
                    self.resume_at(range.end);
                    return;
                }
                DirectiveErrorKind::MissingExpression | DirectiveErrorKind::ExpressionParse(_) => {
                    (e.keyword, e.range.end, false, Some(e))
                }
            },
        };
        let lexeme = self.lexeme_start(start)..lexeme_end;
        // FCS checks the language feature before it reads the stack or the
        // condition. The parser decides, from the pinned language version,
        // whether this is an error.
        if kind == DirectiveKind::Elif {
            self.elif_directives.push(lexeme.clone());
        }

        let shows = self.state.shows(kind);
        let applied = self.state.apply(kind, condition, lexeme.clone());
        let trailing = match applied {
            Ok(()) => self.trailing_text(lexeme_end),
            Err(_) => None,
        };
        let resume = trailing.as_ref().map_or(lexeme_end, |t| {
            // A lone carriage return is left for the lexer to read.
            if self.source.as_bytes()[t.start] == b'\r' {
                t.start
            } else {
                t.end
            }
        });
        // One that shows no token is part of the inactive code around it, which
        // the next token emitted covers.
        if self.trivia_mode && shows {
            self.emit_trivia_marker(cc_directive_marker(kind), start..resume, out);
        }
        match applied {
            Err(e) => out.push((Err(e), lexeme)),
            Ok(()) => {
                if mid_line {
                    let error = PreprocError::ConditionalNotFirst {
                        keyword: kind,
                        range: lexeme.clone(),
                    };
                    out.push((Err(error), lexeme));
                }
                if let Some(e) = condition_error {
                    let range = e.range.clone();
                    out.push((Err(PreprocError::Directive(e)), range));
                }
            }
        }
        if let Some(range) = trailing {
            self.state.mode = Mode::Live;
            let error = PreprocError::TextAfterDirective {
                range: range.clone(),
            };
            out.push((Err(error), range));
        }
        self.resume_at(resume);
    }

    /// Where FCS's lexeme starts for the directive whose text starts at
    /// `start`: with the white space before its `#`, unless an earlier
    /// directive took it, and without a byte-order mark.
    fn lexeme_start(&self, start: usize) -> usize {
        if start == 0 {
            return self.source.len() - self.source.trim_start_matches('\u{feff}').len();
        }
        let before = &self.source[..start];
        before
            .trim_end_matches([' ', '\t'])
            .len()
            .max(self.resumed_at)
    }

    /// What a directive that acted has after its lexeme, by `lex.fsl`'s
    /// `endline`: nothing, if a line break or the end of the source follows;
    /// or what FCS reports as FS1171, after which lexing goes on live: the rest
    /// of the line, or a lone carriage return.
    fn trailing_text(&self, lexeme_end: usize) -> Option<Range<usize>> {
        let rest = &self.source[lexeme_end..];
        if rest.is_empty() || rest.starts_with('\n') || rest.starts_with("\r\n") {
            return None;
        }
        let length = rest.find(['\n', '\r']).unwrap_or(rest.len());
        Some(lexeme_end..lexeme_end + length.max(1))
    }

    /// Go on lexing at `pos`, which a directive left.
    fn resume_at(&mut self, pos: usize) {
        self.pos = pos;
        self.resumed_at = pos;
        self.invalidate_lexer();
    }

    fn eval_expr(&mut self, e: &Expr) -> bool {
        e.eval(|name| self.symbols.contains(name))
    }

    /// In dead code a line starts after a line feed, and nowhere else.
    fn advance_to_next_line_start(&mut self) {
        let rest = &self.source.as_bytes()[self.pos..];
        self.pos += rest
            .iter()
            .position(|&b| b == b'\n')
            .map_or(rest.len(), |i| i + 1);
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
            let iter = InterpDriver::new_with_frames(
                &self.source[self.pos..],
                frames,
                self.extended_interpolation,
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

// =============================================================================
// Reference implementation (test-only)
// =============================================================================

#[cfg(test)]
mod reference {
    use super::*;

    /// The tokens of `source`'s live code, by a walk over its lines that shares
    /// neither the recognisers nor the state with the driver. For a source
    /// whose directives are well formed and balanced, and with no token that
    /// runs over a directive; it panics on an unbalanced one.
    pub fn reference_lex<'a>(
        source: &'a str,
        symbols: &HashSet<String>,
    ) -> Vec<(Result<Token<'a>, LexError>, Range<usize>)> {
        let mut live = Vec::with_capacity(source.len());
        // Of each open `#if`: whether its present arm is lit, and whether one
        // has been.
        let mut open: Vec<(bool, bool)> = Vec::new();
        for line in source.split_inclusive('\n') {
            let text = line.trim_end_matches(['\n', '\r']);
            let word = text.trim_start();
            let condition = |rest: &str| {
                crate::directives::expr::parse_if_expr(rest.trim_start())
                    .expect("a well-formed condition")
                    .eval(|name| symbols.contains(name))
            };
            let directive = if let Some(rest) = word.strip_prefix("#if ") {
                let lit = condition(rest);
                open.push((lit, lit));
                true
            } else if let Some(rest) = word.strip_prefix("#elif ") {
                let (lit, taken) = open.last_mut().expect("an open `#if`");
                *lit = !*taken && condition(rest);
                *taken |= *lit;
                true
            } else if word.starts_with("#else") {
                let (lit, taken) = open.last_mut().expect("an open `#if`");
                *lit = !*taken;
                *taken = true;
                true
            } else if word.starts_with("#endif") {
                open.pop().expect("an open `#if`");
                true
            } else {
                false
            };
            let lit = open.iter().all(|(lit, _)| *lit);
            live.resize(live.len() + text.len(), lit && !directive);
            live.resize(live.len() + line.len() - text.len(), lit);
        }
        assert!(open.is_empty(), "an unclosed `#if` in {source:?}");
        crate::lexer::lex(source)
            .filter(|(_, span)| live[span.clone()].iter().all(|live| *live))
            .collect()
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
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
    fn full_trivia_nested_dead_directive_with_trailing_text_is_inactive() {
        // The `#endif X` nested in the dead branch is inactive code, as its
        // `#if` was, though lexing goes on live after it.
        let src = "#if U\n#if A\n#endif X\ny\n#endif\n";
        assert_eq!(
            full_trivia_directives(src, &sym(&[])),
            vec![
                (SyntaxKind::HASH_IF, 0..5),
                (SyntaxKind::INACTIVECODE, 5..20),
                (SyntaxKind::HASH_ENDIF, 23..29),
            ]
        );
    }

    /// Every source of up to four lines drawn from the directives, well formed
    /// and not: the full-trivia tokens tile it, and without its trivia the
    /// stream is the swallowing one. The random programs below write only
    /// balanced sources. What the state does with these is graded against FCS
    /// by `tests/all/directive_run_grid.rs`.
    #[test]
    fn full_trivia_tiles_every_short_run_of_directives() {
        const LINES: &[&str] = &[
            "#if U\n",
            "#if !U\n",
            "#if(\n",
            "#elif !U\n",
            "#else\n",
            "#else X\n",
            "#endif\r",
            "#endif X\n",
            "  #endif!\n",
            "#else #if U\n",
            "x #endif\n",
            "x\n",
        ];
        let none = sym(&[]);
        let mut sources = vec![String::new()];
        let mut from = 0;
        for _ in 0..4 {
            let to = sources.len();
            for i in from..to {
                for line in LINES {
                    let longer = format!("{}{line}", sources[i]);
                    sources.push(longer);
                }
            }
            from = to;
        }
        for src in &sources {
            let full: Vec<_> = lex_with_symbols_full_trivia(src, &none).collect();
            let mut end = 0;
            for (_, span) in full.iter().filter(|(tok, _)| tok.is_ok()) {
                assert_eq!(span.start, end, "a gap or an overlap in {src:?}");
                end = span.end;
            }
            assert_eq!(end, src.len(), "{src:?} is not covered");
            let without_trivia: Vec<_> = full
                .into_iter()
                .filter_map(|(tok, span)| match tok {
                    Ok(TriviaToken::Lexed(t)) => Some((Ok(t), span)),
                    Ok(_) => None,
                    Err(e) => Some((Err(e), span)),
                })
                .collect();
            let swallowed: Vec<_> = lex_with_symbols(src, &none).collect();
            assert_eq!(without_trivia, swallowed, "the tokens of {src:?}");
        }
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
    fn malformed_directive_in_inactive_parent_is_reported() {
        // FCS parses the condition of an `#if` nested in dead code too, and
        // reports the errors in it, though its value decides nothing.
        let s = sym(&[]);
        let src = "#if FOO\n#if !\nlet x = 1\n#endif\n#endif\nlet y = 2\n";
        let items: Vec<_> = lex_with_symbols(src, &s).collect();
        let errs: Vec<_> = items.iter().filter_map(|(t, _)| t.clone().err()).collect();
        assert!(
            matches!(
                errs.as_slice(),
                [PreprocError::Directive(DirectiveError {
                    kind: DirectiveErrorKind::ExpressionParse(_),
                    ..
                })]
            ),
            "expected one error in the condition, got: {errs:?}"
        );
        let lets = items
            .iter()
            .filter(|(t, _)| matches!(t, Ok(Token::Let)))
            .count();
        assert_eq!(lets, 1, "only the last line is live");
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
    /// (`#line` / `#nowarn` / `#warnon`), and well-formed `#if … #endif`
    /// blocks (optionally with `#else`). Generated under an alphabet that
    /// excludes `"`, `(`, `` ` ``, `'`, `#`, `\r`, `\n` inside content so we
    /// never produce multi-line tokens or stray directive-like lines.
    #[derive(Clone, Debug)]
    enum Block {
        Content(String),
        /// A `#line` directive line. `bare` selects the `# N "f"`
        /// alternate over `#line N "f"`; both are newline-terminated by
        /// `render`, so both parse to `Directive::Line`.
        Line {
            number: u32,
            file: Option<String>,
            bare: bool,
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
        )
            .prop_map(|(number, file, bare)| Block::Line { number, file, bare })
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

    /// A program's source, and what its tree says of it under `symbols`.
    #[derive(Clone, Debug)]
    struct Program {
        source: String,
        symbols: HashSet<String>,
        /// Whether each byte is live code: in a taken arm, and no directive's.
        live: Vec<bool>,
        /// Each directive with a trivia token of its own, in source order.
        directives: Vec<(SyntaxKind, Range<usize>)>,
        /// The warn directives with other text before them on their line.
        misplaced: Vec<Range<usize>>,
        lines: LineDirectiveStore,
    }

    impl Program {
        fn new(blocks: &[Block], symbols: HashSet<String>) -> Self {
            let mut program = Program {
                source: String::new(),
                symbols,
                live: Vec::new(),
                directives: Vec::new(),
                misplaced: Vec::new(),
                lines: LineDirectiveStore::new(),
            };
            program.render(blocks, true);
            program
        }

        fn text(&mut self, text: &str, live: bool) -> Range<usize> {
            let start = self.source.len();
            self.source.push_str(text);
            self.live.resize(self.source.len(), live);
            start..self.source.len()
        }

        /// A directive's text, with a token of its own if it is `shown`.
        fn directive(&mut self, text: &str, kind: SyntaxKind, shown: bool) -> Range<usize> {
            let range = self.text(text, false);
            if shown {
                self.directives.push((kind, range.clone()));
            }
            range
        }

        fn render(&mut self, blocks: &[Block], live: bool) {
            for block in blocks {
                match block {
                    Block::Content(text) => {
                        self.text(text, live);
                    }
                    Block::Line { number, file, bare } => {
                        if live {
                            // Every line these programs hold ends in a line feed.
                            let before = self.source.matches('\n').count();
                            self.lines.push(LineDirective {
                                generated_line: before as u32,
                                virtual_line: *number,
                                file: file.clone(),
                            });
                        }
                        let file = file.as_ref().map_or(String::new(), |f| format!(" \"{f}\""));
                        let keyword = if *bare { "#" } else { "#line" };
                        let text = format!("{keyword} {number}{file}");
                        self.directive(&text, SyntaxKind::HASH_LINE, live);
                    }
                    Block::Warn { on, lead } => {
                        let keyword = if *on { "#warnon" } else { "#nowarn" };
                        let mut text = format!("{keyword} \"40\"");
                        // Only white space before it is the directive's own.
                        let misplaced = lead.as_ref().is_some_and(|l| !l.trim().is_empty());
                        if let Some(lead) = lead {
                            if misplaced {
                                self.text(&format!("{lead} "), live);
                            } else {
                                text = format!("{lead} {text}");
                            }
                        }
                        let range = self.directive(&text, SyntaxKind::WARN_DIRECTIVE, live);
                        if misplaced && live {
                            self.misplaced.push(range);
                        }
                    }
                    Block::If {
                        ident,
                        then_blocks,
                        else_blocks,
                    } => {
                        let taken = self.symbols.contains(ident);
                        self.directive(&format!("#if {ident}"), SyntaxKind::HASH_IF, live);
                        self.text("\n", live && taken);
                        self.render(then_blocks, live && taken);
                        if let Some(blocks) = else_blocks {
                            self.directive("#else", SyntaxKind::HASH_ELSE, live);
                            self.text("\n", live && !taken);
                            self.render(blocks, live && !taken);
                        }
                        self.directive("#endif", SyntaxKind::HASH_ENDIF, live);
                    }
                }
                self.text("\n", live);
            }
        }

        /// The live tokens: the raw lexer's over the whole source, less those
        /// with a byte that is not live.
        fn tokens(&self) -> Vec<(String, Range<usize>)> {
            let tokens = crate::lexer::lex(&self.source)
                .filter(|(_, span)| self.live[span.clone()].iter().all(|live| *live));
            ref_tokens(tokens)
        }
    }

    fn arb_program() -> impl Strategy<Value = Program> {
        (prop::collection::vec(arb_block(), 0..4), arb_symbols())
            .prop_map(|(blocks, symbols)| Program::new(&blocks, symbols))
    }

    fn arb_symbols() -> impl Strategy<Value = HashSet<String>> {
        prop::collection::hash_set(arb_ident(), 0..5)
    }

    proptest! {
        #[test]
        fn driver_is_total(p in arb_program()) {
            // Just consume the iterator and make sure it terminates.
            let _: Vec<_> = lex_with_symbols(&p.source, &p.symbols).collect();
        }

        /// Full-trivia mode never panics either.
        #[test]
        fn full_trivia_is_total(p in arb_program()) {
            let _: Vec<_> = lex_with_symbols_full_trivia(&p.source, &p.symbols).collect();
        }

        /// Additive-equivalence: full-trivia mode only *inserts* directive
        /// trivia. Dropping the `HashLine` / `WarnDirective` markers and
        /// unwrapping `Lexed` recovers the swallow-mode stream exactly —
        /// token-for-token, span-for-span, error-for-error.
        #[test]
        fn full_trivia_minus_directives_equals_swallow(p in arb_program()) {
            let full: Vec<_> = lex_with_symbols_full_trivia(&p.source, &p.symbols)
                .filter_map(|(res, span)| match res {
                    Ok(TriviaToken::Lexed(t)) => Some((Ok(t), span)),
                    // Every non-`Lexed` marker is pure trivia — drop it.
                    Ok(_) => None,
                    Err(e) => Some((Err(e), span)),
                })
                .collect();
            let swallow: Vec<_> = lex_with_symbols(&p.source, &p.symbols).collect();
            prop_assert_eq!(full, swallow);
        }

        /// The emitted *directive* trivia tokens (kind + span), in order,
        /// equal the program tree's visible directives
        /// (active-branch `#line` / `#nowarn` / `#warnon` and parent-active
        /// `#if` / `#else` / `#elif` / `#endif`). `INACTIVECODE` is excluded
        /// here — the dead-region partition is covered by
        /// `full_trivia_tokens_partition_source` /
        /// `inactive_code_covers_only_dead_bytes`.
        #[test]
        fn full_trivia_directive_spans_match_reference(p in arb_program()) {
            let fast: Vec<(SyntaxKind, Range<usize>)> =
                lex_with_symbols_full_trivia(&p.source, &p.symbols)
                    .filter_map(|(res, span)| match res {
                        Ok(tt) => match tt.trivia_syntax_kind() {
                            Some(SyntaxKind::INACTIVECODE) | None => None,
                            Some(k) => Some((k, span)),
                        },
                        Err(_) => None,
                    })
                    .collect();
            prop_assert_eq!(fast, p.directives);
        }

        /// Byte-completeness: in full-trivia mode the emitted token spans
        /// tile `[0, source.len())` with no gaps or overlaps, and their texts
        /// concatenate back to the source. Balanced sources produce no `Err`
        /// items (see `no_errors_on_balanced_sources`), so the `Ok` spans are
        /// the whole partition.
        #[test]
        fn full_trivia_tokens_partition_source(p in arb_program()) {
            let spans: Vec<Range<usize>> = lex_with_symbols_full_trivia(&p.source, &p.symbols)
                .filter_map(|(res, span)| res.is_ok().then_some(span))
                .collect();
            let mut end = 0usize;
            for span in &spans {
                prop_assert_eq!(span.start, end, "gap/overlap before {:?}", span);
                end = span.end;
            }
            prop_assert_eq!(end, p.source.len(), "tokens do not reach EOF");
            let concat: String = spans.iter().map(|sp| &p.source[sp.clone()]).collect();
            prop_assert_eq!(concat, p.source);
        }

        /// Every `INACTIVECODE` token covers only inactive (dead-branch)
        /// bytes — it never overlaps active code (which must lex) or a
        /// visible directive line.
        #[test]
        fn inactive_code_covers_only_dead_bytes(p in arb_program()) {
            for (res, span) in lex_with_symbols_full_trivia(&p.source, &p.symbols) {
                if matches!(res, Ok(TriviaToken::InactiveCode)) {
                    for i in span.clone() {
                        prop_assert!(!p.live[i], "INACTIVECODE over active byte {} in {:?}", i, span);
                    }
                }
            }
        }

        #[test]
        fn fast_matches_reference_on_balanced_sources(p in arb_program()) {
            let fast = ok_tokens(lex_with_symbols(&p.source, &p.symbols));
            prop_assert_eq!(fast, p.tokens());
        }

        /// The only errors on balanced sources are FS3874s, one over each
        /// visible warn directive with other text before it on its line.
        #[test]
        fn no_errors_on_balanced_sources(p in arb_program()) {
            let errs: Vec<_> = lex_with_symbols(&p.source, &p.symbols)
                .filter_map(|(t, span)| t.err().map(|e| (e, span)))
                .collect();
            let expected: Vec<_> = p
                .misplaced
                .iter()
                .map(|range| {
                    (PreprocError::WarnDirectiveNotFirst { range: range.clone() }, range.clone())
                })
                .collect();
            prop_assert_eq!(errs, expected, "errors on balanced source {:?}", p.source);
        }

        /// The driver's captured `#line` store is the program tree's.
        #[test]
        fn line_directives_match_reference(p in arb_program()) {
            let fast = collect_store(&p.source, &p.symbols);
            prop_assert_eq!(fast, p.lines);
        }

        /// Captured directives are ascending by `generated_line` — the
        /// ordering invariant the future remap query depends on.
        #[test]
        fn captured_generated_lines_are_ascending(p in arb_program()) {
            let store = collect_store(&p.source, &p.symbols);
            let lines: Vec<u32> = store.directives().iter().map(|d| d.generated_line).collect();
            let mut sorted = lines.clone();
            sorted.sort_unstable();
            prop_assert_eq!(lines, sorted);
        }
    }

    /// Directives are read in time linear in the source's length, whatever
    /// state they meet: one that leaves the rest of its line to be lexed does
    /// not look for the line's end, and none copies the open `#if`s or the open
    /// interpolated-string fills. Each cell that does takes minutes; linear,
    /// well under a second.
    #[test]
    fn many_directives_are_linear() {
        const TIMES: usize = 60_000;
        let opened = ["", "$\"{", "#if !U\n", "#if U\n"];
        let units = [
            "#if(",
            "#elif(",
            "#else ",
            "#endif ",
            "x#else!",
            "#endif\t(",
            "#if !U\n",
            "#if U\n",
            "#else X\n",
            "#endif\n",
            "x #endif X\n",
            "x #if !U\n",
        ];
        for open in opened {
            for unit in units {
                let source = open.repeat(TIMES) + &unit.repeat(TIMES);
                let started = std::time::Instant::now();
                let items = lex_with_symbols(&source, &sym(&[])).count();
                let elapsed = started.elapsed();
                assert!(items > 0, "{open:?} then {unit:?}");
                assert!(
                    elapsed < std::time::Duration::from_secs(30),
                    "{TIMES} times {open:?}, then {TIMES} times {unit:?}, took {elapsed:?}"
                );
            }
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
