//! The conditions in `#if` and `#elif` directives.
//!
//! A name is true when that symbol is defined. Even `true` and `false` are
//! symbol names. You can combine conditions with `!`, `&&` and `||`, in
//! decreasing order of precedence, or group them with parentheses.
//! For example, `A || B && C` means `A || (B && C)`.
//!
//! Separate tokens with spaces or tabs. A `//` comment ends the expression.
//! A `(* ... *)` comment is an error.

use std::fmt;

use crate::lexer::ident::leading_ident;

/// A parsed condition. Use [`Self::eval`] to test it against one or more
/// sets of defined symbols.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Condition {
    steps: Vec<Step>,
}

/// What a step does with the one truth value there is, which is that of the operand
/// read last. A skip goes to the step at its index, which is a later one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Step {
    Lookup(String),
    Not,
    /// Past the right operand of a `&&` whose left is false.
    SkipIfFalse(usize),
    /// Past the right operand of a `||` whose left is true.
    SkipIfTrue(usize),
}

impl Condition {
    /// Every symbol the condition mentions, whether or not [`Self::eval`]
    /// would look it up.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().filter_map(|step| match step {
            Step::Lookup(name) => Some(name.as_str()),
            Step::Not | Step::SkipIfFalse(_) | Step::SkipIfTrue(_) => None,
        })
    }

    /// Call `lookup` for each symbol needed to decide the condition.
    /// F# symbol names are case-sensitive. Evaluation stops as soon as
    /// the answer is known, so you can record exactly which names mattered.
    ///
    /// ```
    /// use borzoi_cst::directives::parse_if_expr;
    ///
    /// let condition = parse_if_expr("DEBUG || TRACE").unwrap();
    /// let mut queried = Vec::new();
    /// assert!(condition.eval(|name| {
    ///     queried.push(name.to_owned());
    ///     name == "DEBUG"
    /// }));
    /// assert_eq!(queried, ["DEBUG"]);
    /// ```
    pub fn eval(&self, mut lookup: impl FnMut(&str) -> bool) -> bool {
        let mut value = false;
        let mut next = 0;
        while let Some(step) = self.steps.get(next) {
            next += 1;
            match step {
                Step::Lookup(name) => value = lookup(name),
                Step::Not => value = !value,
                Step::SkipIfFalse(to) if !value => next = *to,
                Step::SkipIfTrue(to) if value => next = *to,
                Step::SkipIfFalse(_) | Step::SkipIfTrue(_) => {}
            }
        }
        value
    }
}

/// An error from [`parse_if_expr`]. `at` is a byte offset into the input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub at: usize,
    pub kind: ParseErrorKind,
}

/// Why a condition could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseErrorKind {
    /// Input ended where an identifier, `!`, or `(` was expected.
    UnexpectedEof,
    /// A token appeared where an operand was expected (e.g. `&&` at the
    /// start, or `)` without a matching `(`).
    UnexpectedToken,
    /// `(` was opened without a matching `)`.
    UnclosedParen,
    /// A valid expression was followed by more tokens (other than a `//`
    /// comment, which is silently consumed).
    UnexpectedTrailingTokens,
    /// A character that does not start any valid token.
    InvalidChar(char),
    /// A `(* ... *)` block comment appeared inside the expression. Matches
    /// FCS's `pplexExpectedSingleLineComment` error.
    BlockCommentNotAllowed,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ParseErrorKind::UnexpectedEof => {
                write!(f, "unexpected end of input at byte {}", self.at)
            }
            ParseErrorKind::UnexpectedToken => write!(f, "unexpected token at byte {}", self.at),
            ParseErrorKind::UnclosedParen => write!(f, "unclosed `(` at byte {}", self.at),
            ParseErrorKind::UnexpectedTrailingTokens => {
                write!(f, "unexpected trailing tokens at byte {}", self.at)
            }
            ParseErrorKind::InvalidChar(c) => {
                write!(f, "invalid character {c:?} at byte {}", self.at)
            }
            ParseErrorKind::BlockCommentNotAllowed => {
                write!(
                    f,
                    "`(* ... *)` block comment not allowed at byte {}",
                    self.at
                )
            }
        }
    }
}

impl std::error::Error for ParseError {}

// ============================================================================
// Tokenizer
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok<'a> {
    Ident(&'a str),
    Not,
    And,
    Or,
    LParen,
    RParen,
    /// Another `#if` or `#elif`. FCS has a token for these, which can only come first.
    Prelude,
    Eof,
}

struct Tokenizer<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> Tokenizer<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn peek_byte(&self, offset: usize) -> Option<u8> {
        self.input.as_bytes().get(self.pos + offset).copied()
    }

    fn next_token(&mut self) -> Result<(Tok<'a>, usize), ParseError> {
        // Skip ASCII space / tab. Newlines aren't expected (directives are
        // single-line; the caller strips them), but if one appears we treat
        // it as unrecognised input via the catch-all below.
        while matches!(self.peek_byte(0), Some(b' ' | b'\t')) {
            self.pos += 1;
        }

        let start = self.pos;
        let Some(b) = self.peek_byte(0) else {
            return Ok((Tok::Eof, start));
        };

        match b {
            b'!' => {
                self.pos += 1;
                Ok((Tok::Not, start))
            }
            b'&' => {
                if self.peek_byte(1) == Some(b'&') {
                    self.pos += 2;
                    Ok((Tok::And, start))
                } else {
                    Err(self.invalid_char_here())
                }
            }
            b'|' => {
                if self.peek_byte(1) == Some(b'|') {
                    self.pos += 2;
                    Ok((Tok::Or, start))
                } else {
                    Err(self.invalid_char_here())
                }
            }
            b'(' => {
                // FCS treats `(*` as a hard error
                // (pplexExpectedSingleLineComment). In its fslex rules
                // longest-match wins, so `(*` beats `(`.
                if self.peek_byte(1) == Some(b'*') {
                    return Err(ParseError {
                        at: start,
                        kind: ParseErrorKind::BlockCommentNotAllowed,
                    });
                }
                self.pos += 1;
                Ok((Tok::LParen, start))
            }
            b')' => {
                self.pos += 1;
                Ok((Tok::RParen, start))
            }
            b'/' => {
                if self.peek_byte(1) == Some(b'/') {
                    // Trailing line comment terminates the token stream.
                    self.pos = self.input.len();
                    Ok((Tok::Eof, start))
                } else {
                    Err(self.invalid_char_here())
                }
            }
            b'#' => {
                // Neither needs a space after it: `#iffy` is an `#if` and a name.
                let word = ["#if", "#elif"]
                    .into_iter()
                    .find(|word| self.rest().starts_with(word));
                match word {
                    Some(word) => {
                        self.pos += word.len();
                        Ok((Tok::Prelude, start))
                    }
                    None => Err(self.invalid_char_here()),
                }
            }
            _ => match leading_ident(self.rest()) {
                Some(ident) => {
                    self.pos += ident.len();
                    Ok((Tok::Ident(ident), start))
                }
                None => Err(self.invalid_char_here()),
            },
        }
    }

    /// Form an `InvalidChar` error at the current position, reading the
    /// character (as a full UTF-8 codepoint) without advancing. Advancing
    /// past it isn't required: the parser stops on the first lex error.
    fn invalid_char_here(&self) -> ParseError {
        // `rest()` is guaranteed non-empty because the caller checked.
        let ch = self.rest().chars().next().expect("non-empty rest");
        ParseError {
            at: self.pos,
            kind: ParseErrorKind::InvalidChar(ch),
        }
    }
}

// ============================================================================
// Parser
// ============================================================================

/// What waits for the operand after it to end.
enum Pending {
    Not,
    /// An operator, and the index of its skip, whose target is where its right operand
    /// ends.
    And(usize),
    Or(usize),
    /// A `(`, at this offset.
    Open(usize),
}

/// Parse the expression after `#if` or `#elif`, omitting the directive
/// itself. Error offsets count bytes from the start of `input`.
pub fn parse_if_expr(input: &str) -> Result<Condition, ParseError> {
    let mut tokens = Tokenizer::new(input);
    let mut steps = Vec::new();
    // Store pending operators here so deep nesting does not grow the call stack.
    let mut pending = Vec::new();
    loop {
        // An operand is due.
        let (tok, at) = tokens.next_token()?;
        let kind = match tok {
            Tok::Ident(name) => {
                steps.push(Step::Lookup(name.to_owned()));
                read_operators(&mut tokens, &mut steps, &mut pending)?;
                if pending.is_empty() {
                    return Ok(Condition { steps });
                }
                continue;
            }
            Tok::Not => {
                pending.push(Pending::Not);
                continue;
            }
            Tok::LParen => {
                pending.push(Pending::Open(at));
                continue;
            }
            Tok::Eof => ParseErrorKind::UnexpectedEof,
            Tok::And | Tok::Or | Tok::RParen | Tok::Prelude => ParseErrorKind::UnexpectedToken,
        };
        return Err(ParseError { at, kind });
    }
}

/// Reads on from the end of an operand, to the next `&&` or `||`, which it leaves
/// pending, or to the end of the expression, where nothing is.
fn read_operators(
    tokens: &mut Tokenizer<'_>,
    steps: &mut Vec<Step>,
    pending: &mut Vec<Pending>,
) -> Result<(), ParseError> {
    loop {
        let (tok, at) = tokens.next_token()?;
        // Whatever binds as tightly as `tok` has its last operand now.
        while let Some(ended) = pending.pop_if(|p| {
            !matches!(
                (p, &tok),
                (Pending::Open(_), _) | (Pending::Or(_), Tok::And)
            )
        }) {
            let end = steps.len();
            match ended {
                Pending::Not => steps.push(Step::Not),
                Pending::And(skip) => steps[skip] = Step::SkipIfFalse(end),
                Pending::Or(skip) => steps[skip] = Step::SkipIfTrue(end),
                Pending::Open(_) => unreachable!("not popped"),
            }
        }
        // The skip's target is set when its operator is popped.
        let skip = steps.len();
        match tok {
            Tok::And => {
                pending.push(Pending::And(skip));
                steps.push(Step::SkipIfFalse(skip));
                return Ok(());
            }
            Tok::Or => {
                pending.push(Pending::Or(skip));
                steps.push(Step::SkipIfTrue(skip));
                return Ok(());
            }
            _ => {}
        }
        let (at, kind) = match (pending.pop(), tok) {
            (Some(_), Tok::RParen) => continue,
            (None, Tok::Eof) => return Ok(()),
            (Some(Pending::Open(open)), Tok::Eof) => (open, ParseErrorKind::UnclosedParen),
            (Some(_), _) => (at, ParseErrorKind::UnexpectedToken),
            (None, _) => (at, ParseErrorKind::UnexpectedTrailingTokens),
        };
        return Err(ParseError { at, kind });
    }
}

/// The grammar as FCS writes it: a tree, read by a function for each precedence, and
/// evaluated by recursion. What [`parse_if_expr`] and [`Condition::eval`] are held to.
#[cfg(test)]
pub(crate) mod reference {
    use super::{Condition, ParseError, ParseErrorKind, Step, Tok, Tokenizer};

    /// A `#if` / `#elif` expression as a tree.
    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    pub(crate) enum Expr {
        Ident(String),
        Not(Box<Expr>),
        And(Box<Expr>, Box<Expr>),
        Or(Box<Expr>, Box<Expr>),
    }

    impl Expr {
        pub fn ident(s: impl Into<String>) -> Self {
            Self::Ident(s.into())
        }

        pub fn and(a: Self, b: Self) -> Self {
            Self::And(Box::new(a), Box::new(b))
        }

        pub fn or(a: Self, b: Self) -> Self {
            Self::Or(Box::new(a), Box::new(b))
        }

        /// Evaluate the expression under a symbol lookup. Mirrors FCS's
        /// `LexerIfdefEval`: an identifier is true iff `lookup(name)` returns
        /// true. Case-sensitive (`HashSet<String>` semantics; F# define
        /// constants are case-sensitive).
        ///
        /// `lookup` is a closure rather than a `HashSet` so callers can plug
        /// in any source of truth (a set, a Vec, an env-var probe) without
        /// allocating. Typical use: `expr.eval(|n| symbols.contains(n))`. It may
        /// record what it is asked (`FnMut`); it is asked about each name in
        /// evaluation order, the right operand of `&&` and `||` only when the
        /// left does not decide.
        pub fn eval(&self, mut lookup: impl FnMut(&str) -> bool) -> bool {
            // Indirection through a `&mut` shim lets the recursive helper take
            // `&mut impl FnMut` without needing the bound to be `Copy`. The
            // public signature stays clean (no `&mut` at the call site).
            self.eval_inner(&mut lookup)
        }

        fn eval_inner(&self, lookup: &mut impl FnMut(&str) -> bool) -> bool {
            match self {
                Self::Ident(name) => lookup(name),
                Self::Not(e) => !e.eval_inner(lookup),
                Self::And(a, b) => a.eval_inner(lookup) && b.eval_inner(lookup),
                Self::Or(a, b) => a.eval_inner(lookup) || b.eval_inner(lookup),
            }
        }

        /// The steps that evaluate this.
        pub(crate) fn condition(&self) -> Condition {
            let mut steps = Vec::new();
            self.push_steps(&mut steps);
            Condition { steps }
        }

        fn push_steps(&self, steps: &mut Vec<Step>) {
            match self {
                Self::Ident(name) => steps.push(Step::Lookup(name.clone())),
                Self::Not(e) => {
                    e.push_steps(steps);
                    steps.push(Step::Not);
                }
                Self::And(a, b) | Self::Or(a, b) => {
                    a.push_steps(steps);
                    let skip = steps.len();
                    steps.push(Step::Not);
                    b.push_steps(steps);
                    let to = steps.len();
                    steps[skip] = match self {
                        Self::And(..) => Step::SkipIfFalse(to),
                        _ => Step::SkipIfTrue(to),
                    };
                }
            }
        }

        /// Print the expression in a fully-parenthesised canonical form that
        /// always round-trips through [`parse_if_expr`]. Not intended for
        /// diagnostics — every binary op is wrapped in `(...)` and every `!`
        /// in `(!...)`, which is unambiguous but ugly. Pretty-printing for
        /// diagnostics is deferred until a consumer needs it.
        pub fn to_canonical_string(&self) -> String {
            let mut out = String::new();
            self.write_canonical(&mut out);
            out
        }

        fn write_canonical(&self, out: &mut String) {
            match self {
                Self::Ident(s) => out.push_str(s),
                Self::Not(e) => {
                    out.push_str("(!");
                    e.write_canonical(out);
                    out.push(')');
                }
                Self::And(a, b) => {
                    out.push('(');
                    a.write_canonical(out);
                    out.push_str(" && ");
                    b.write_canonical(out);
                    out.push(')');
                }
                Self::Or(a, b) => {
                    out.push('(');
                    a.write_canonical(out);
                    out.push_str(" || ");
                    b.write_canonical(out);
                    out.push(')');
                }
            }
        }
    }

    impl std::ops::Not for Expr {
        type Output = Self;

        fn not(self) -> Self {
            Self::Not(Box::new(self))
        }
    }

    pub(crate) fn parse(input: &str) -> Result<Expr, ParseError> {
        let mut p = Parser::new(input);
        let expr = p.parse_or()?;
        p.expect_eof()?;
        Ok(expr)
    }

    struct Parser<'a> {
        tok: Tokenizer<'a>,
        peeked: Option<(Tok<'a>, usize)>,
    }

    impl<'a> Parser<'a> {
        fn new(input: &'a str) -> Self {
            Self {
                tok: Tokenizer::new(input),
                peeked: None,
            }
        }

        fn peek(&mut self) -> Result<&(Tok<'a>, usize), ParseError> {
            if self.peeked.is_none() {
                self.peeked = Some(self.tok.next_token()?);
            }
            Ok(self.peeked.as_ref().expect("just populated"))
        }

        fn bump(&mut self) -> Result<(Tok<'a>, usize), ParseError> {
            match self.peeked.take() {
                Some(t) => Ok(t),
                None => self.tok.next_token(),
            }
        }

        fn parse_or(&mut self) -> Result<Expr, ParseError> {
            let mut left = self.parse_and()?;
            while matches!(self.peek()?.0, Tok::Or) {
                self.bump()?;
                let right = self.parse_and()?;
                left = Expr::or(left, right);
            }
            Ok(left)
        }

        fn parse_and(&mut self) -> Result<Expr, ParseError> {
            let mut left = self.parse_not()?;
            while matches!(self.peek()?.0, Tok::And) {
                self.bump()?;
                let right = self.parse_not()?;
                left = Expr::and(left, right);
            }
            Ok(left)
        }

        fn parse_not(&mut self) -> Result<Expr, ParseError> {
            if matches!(self.peek()?.0, Tok::Not) {
                self.bump()?;
                let inner = self.parse_not()?;
                Ok(!inner)
            } else {
                self.parse_primary()
            }
        }

        fn parse_primary(&mut self) -> Result<Expr, ParseError> {
            let (tok, pos) = self.bump()?;
            match tok {
                Tok::Ident(s) => Ok(Expr::Ident(s.to_string())),
                Tok::LParen => {
                    let inner = self.parse_or()?;
                    let (close, close_pos) = self.bump()?;
                    match close {
                        Tok::RParen => Ok(inner),
                        Tok::Eof => Err(ParseError {
                            at: pos,
                            kind: ParseErrorKind::UnclosedParen,
                        }),
                        _ => Err(ParseError {
                            at: close_pos,
                            kind: ParseErrorKind::UnexpectedToken,
                        }),
                    }
                }
                Tok::Eof => Err(ParseError {
                    at: pos,
                    kind: ParseErrorKind::UnexpectedEof,
                }),
                _ => Err(ParseError {
                    at: pos,
                    kind: ParseErrorKind::UnexpectedToken,
                }),
            }
        }

        fn expect_eof(&mut self) -> Result<(), ParseError> {
            let (tok, pos) = self.bump()?;
            match tok {
                Tok::Eof => Ok(()),
                _ => Err(ParseError {
                    at: pos,
                    kind: ParseErrorKind::UnexpectedTrailingTokens,
                }),
            }
        }
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::reference::{self, Expr};
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashSet;

    fn id(s: &str) -> Expr {
        Expr::ident(s)
    }

    fn ok(e: Expr) -> Result<Condition, ParseError> {
        Ok(e.condition())
    }

    /// Evaluate against a fixed symbol set. Convenience helper used by
    /// example tests so call sites read as `eval_with(&e, &["DEFINED"])`.
    fn eval_with(e: &Condition, symbols: &[&str]) -> bool {
        let set: HashSet<&str> = symbols.iter().copied().collect();
        e.eval(|n| set.contains(n))
    }

    // ---- example tests: happy path ----

    #[test]
    fn parses_bare_identifier() {
        assert_eq!(parse_if_expr("FOO"), ok(id("FOO")));
    }

    #[test]
    fn parses_underscore_and_apostrophe_identifiers() {
        assert_eq!(parse_if_expr("_FOO"), ok(id("_FOO")));
        assert_eq!(parse_if_expr("foo'bar"), ok(id("foo'bar")));
        assert_eq!(parse_if_expr("F123"), ok(id("F123")));
    }

    #[test]
    fn treats_true_and_false_as_idents() {
        // Per ExtendedIfGrammar.fs e18/e19: `#if true` is `Ident("true")`,
        // not a boolean literal.
        assert_eq!(parse_if_expr("true"), ok(id("true")));
        assert_eq!(parse_if_expr("false"), ok(id("false")));
    }

    #[test]
    fn ignores_leading_and_trailing_whitespace() {
        assert_eq!(parse_if_expr("  FOO  "), ok(id("FOO")));
        assert_eq!(parse_if_expr("\tFOO\t"), ok(id("FOO")));
    }

    #[test]
    fn parses_unary_not() {
        assert_eq!(parse_if_expr("!FOO"), ok(!id("FOO")));
        assert_eq!(parse_if_expr("! FOO"), ok(!id("FOO")));
        assert_eq!(parse_if_expr("!!FOO"), ok(!!id("FOO")));
        assert_eq!(parse_if_expr("!!!FOO"), ok(!!!id("FOO")));
    }

    #[test]
    fn parses_and_and_or() {
        assert_eq!(parse_if_expr("A && B"), ok(Expr::and(id("A"), id("B"))));
        assert_eq!(parse_if_expr("A || B"), ok(Expr::or(id("A"), id("B"))));
    }

    #[test]
    fn and_binds_tighter_than_or() {
        // A || B && C → Or(A, And(B, C))
        assert_eq!(
            parse_if_expr("A || B && C"),
            ok(Expr::or(id("A"), Expr::and(id("B"), id("C"))))
        );
        // A && B || C → Or(And(A, B), C)
        assert_eq!(
            parse_if_expr("A && B || C"),
            ok(Expr::or(Expr::and(id("A"), id("B")), id("C")))
        );
    }

    #[test]
    fn not_binds_tighter_than_and() {
        // !A && B → And(Not(A), B)
        assert_eq!(parse_if_expr("!A && B"), ok(Expr::and(!id("A"), id("B"))));
    }

    #[test]
    fn and_and_or_are_left_associative() {
        // A && B && C → And(And(A, B), C)
        assert_eq!(
            parse_if_expr("A && B && C"),
            ok(Expr::and(Expr::and(id("A"), id("B")), id("C")))
        );
        assert_eq!(
            parse_if_expr("A || B || C"),
            ok(Expr::or(Expr::or(id("A"), id("B")), id("C")))
        );
    }

    #[test]
    fn parens_override_precedence() {
        // (A || B) && C → And(Or(A, B), C)
        assert_eq!(
            parse_if_expr("(A || B) && C"),
            ok(Expr::and(Expr::or(id("A"), id("B")), id("C")))
        );
        // Redundant parens are transparent.
        assert_eq!(parse_if_expr("(FOO)"), ok(id("FOO")));
        assert_eq!(parse_if_expr("((FOO))"), ok(id("FOO")));
    }

    #[test]
    fn trailing_line_comment_terminates_expression() {
        assert_eq!(parse_if_expr("FOO // a comment"), ok(id("FOO")));
        assert_eq!(
            parse_if_expr("A && B // tail"),
            ok(Expr::and(id("A"), id("B")))
        );
    }

    // ---- example tests: error paths ----

    #[test]
    fn empty_input_errors() {
        let err = parse_if_expr("").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnexpectedEof);
        assert_eq!(err.at, 0);
    }

    #[test]
    fn whitespace_only_input_errors() {
        let err = parse_if_expr("   ").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnexpectedEof);
    }

    #[test]
    fn leading_operator_errors() {
        let err = parse_if_expr("&& FOO").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnexpectedToken);
        assert_eq!(err.at, 0);
    }

    /// FCS has a token for another `#if` or `#elif`, but every other `#` is a character that
    /// it doesn't know, which ends the condition.
    #[test]
    fn another_if_or_elif_is_a_token_and_another_hash_is_not() {
        for word in ["#if", "#elif", "#iffy"] {
            let at_start = parse_if_expr(word).unwrap_err();
            assert_eq!(
                (at_start.at, at_start.kind),
                (0, ParseErrorKind::UnexpectedToken)
            );
            let after_a_name = parse_if_expr(&format!("A{word} B")).unwrap_err();
            let kind = ParseErrorKind::UnexpectedTrailingTokens;
            assert_eq!((after_a_name.at, after_a_name.kind), (1, kind));
        }
        for word in ["#", "#else", "#endif", "#i"] {
            let error = parse_if_expr(&format!("A{word}")).unwrap_err();
            assert_eq!(
                (error.at, error.kind),
                (1, ParseErrorKind::InvalidChar('#'))
            );
        }
    }

    #[test]
    fn dangling_not_errors() {
        let err = parse_if_expr("!").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnexpectedEof);
    }

    #[test]
    fn dangling_and_errors() {
        let err = parse_if_expr("FOO &&").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnexpectedEof);
    }

    #[test]
    fn unclosed_paren_errors() {
        let err = parse_if_expr("(FOO").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnclosedParen);
        assert_eq!(err.at, 0);
    }

    #[test]
    fn unmatched_close_paren_errors() {
        let err = parse_if_expr(")").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnexpectedToken);
        assert_eq!(err.at, 0);
    }

    #[test]
    fn trailing_tokens_after_complete_expression_errors() {
        let err = parse_if_expr("FOO BAR").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::UnexpectedTrailingTokens);
    }

    #[test]
    fn block_comment_inside_expression_errors() {
        let err = parse_if_expr("(* nope *)").unwrap_err();
        assert_eq!(err.kind, ParseErrorKind::BlockCommentNotAllowed);
        assert_eq!(err.at, 0);
    }

    #[test]
    fn invalid_char_errors() {
        let err = parse_if_expr("@FOO").unwrap_err();
        assert!(matches!(err.kind, ParseErrorKind::InvalidChar('@')));
        assert_eq!(err.at, 0);
    }

    #[test]
    fn lone_ampersand_or_pipe_errors() {
        assert!(matches!(
            parse_if_expr("A & B").unwrap_err().kind,
            ParseErrorKind::InvalidChar('&')
        ));
        assert!(matches!(
            parse_if_expr("A | B").unwrap_err().kind,
            ParseErrorKind::InvalidChar('|')
        ));
    }

    // ---- canonical-form sanity ----

    #[test]
    fn canonical_form_is_fully_parenthesised() {
        let e = Expr::and(Expr::or(id("A"), id("B")), !id("C"));
        assert_eq!(e.to_canonical_string(), "((A || B) && (!C))");
    }

    // ---- eval: structural example tests ----

    #[test]
    fn eval_ident_is_lookup_membership() {
        assert!(eval_with(&id("X").condition(), &["X"]));
        assert!(!eval_with(&id("X").condition(), &[]));
        assert!(!eval_with(&id("X").condition(), &["Y", "Z"]));
    }

    #[test]
    fn eval_is_case_sensitive() {
        // F# define constants are case-sensitive; `DEBUG` and `Debug` are
        // distinct symbols.
        assert!(!eval_with(&id("DEBUG").condition(), &["debug"]));
        assert!(eval_with(&id("Debug").condition(), &["Debug"]));
    }

    /// Each entry is `(name, expression source, expected eval under
    /// {"DEFINED"})`. Drawn from FCS's `ExtendedIfGrammar.fs` (e0..e23),
    /// where the active branch in the fixture pins the expected boolean:
    /// `#if E … #else other` — if the active body is `0` (not `failwith`)
    /// then `E` evaluates true under `{DEFINED}`; otherwise false.
    ///
    /// e18 / e19 confirm `true` / `false` are ordinary identifiers (per
    /// the FCS comment "true/false are seen as identifiers not values"),
    /// so both evaluate to false when neither is in the symbol set.
    const EXTENDED_GRAMMAR_CASES: &[(&str, &str, bool)] = &[
        ("e0", "DEFINED", true),
        ("e1", "UNDEFINED", false),
        ("e2", "DEFINED && UNDEFINED", false),
        ("e3", "UNDEFINED && DEFINED", false),
        ("e4", "DEFINED || UNDEFINED", true),
        ("e5", "UNDEFINED || DEFINED", true),
        ("e6", "!UNDEFINED", true),
        ("e7", "!DEFINED", false),
        ("e8", "!UNDEFINED || DEFINED", true),
        ("e9", "!DEFINED && DEFINED", false),
        ("e10", "DEFINED && DEFINED && UNDEFINED", false),
        ("e11", "UNDEFINED || UNDEFINED || DEFINED", true),
        ("e12", "DEFINED || DEFINED && UNDEFINED", true),
        ("e13", "UNDEFINED && DEFINED || DEFINED", true),
        ("e14", "(DEFINED)", true),
        ("e15", "(DEFINED || DEFINED) && UNDEFINED", false),
        ("e16", "UNDEFINED && (DEFINED || DEFINED)", false),
        ("e17", "DEFINED // A test comment", true),
        ("e18", "true", false),
        ("e19", "false", false),
        ("e20", "!!DEFINED", true),
        ("e21", "!!!DEFINED", false),
        ("e22", "!!UNDEFINED", false),
        ("e23", "!!!UNDEFINED", true),
    ];

    #[test]
    fn eval_matches_fcs_extended_if_grammar() {
        for &(label, source, expected) in EXTENDED_GRAMMAR_CASES {
            let parsed = parse_if_expr(source)
                .unwrap_or_else(|err| panic!("{label}: parse {source:?}: {err}"));
            let got = eval_with(&parsed, &["DEFINED"]);
            assert_eq!(
                got, expected,
                "{label}: eval({source:?}, {{DEFINED}}) = {got}, expected {expected}"
            );
        }
    }

    // ---- held to the reference ----

    /// A token of each kind, and what is no token.
    const TOKENS: [&str; 7] = ["ident", "!", "&&", "||", "(", ")", "@"];

    /// `tokens` as text. Each identifier has a name of its own, so that the names a
    /// condition asks for say where it asks.
    fn text_of(tokens: &[&str]) -> String {
        let words = tokens.iter().enumerate().map(|(i, tok)| match *tok {
            "ident" => format!("x{i} "),
            other => format!("{other} "),
        });
        words.collect()
    }

    /// The value, and each name asked for, in order.
    type Evaluated = (bool, Vec<String>);

    /// Evaluates with `eval`, which is given a lookup. Of the names, the `n`th asked for
    /// is defined if the `n % 64`th bit of `defined` is set.
    fn evaluated(
        defined: u64,
        eval: impl FnOnce(&mut dyn FnMut(&str) -> bool) -> bool,
    ) -> Evaluated {
        let mut asked = Vec::new();
        let value = eval(&mut |name| {
            asked.push(name.to_owned());
            defined >> ((asked.len() - 1) % 64) & 1 == 1
        });
        (value, asked)
    }

    /// Asserts that `text` is the error that the reference says it is, or is evaluated
    /// as the reference is for each of `defined`. Says whether it is a condition.
    fn agrees(text: &str, defined: impl IntoIterator<Item = u64>) -> bool {
        match (parse_if_expr(text), reference::parse(text)) {
            (Err(ours), Err(theirs)) => {
                assert_eq!(ours, theirs, "{text:?}");
                false
            }
            (Ok(ours), Ok(theirs)) => {
                for defined in defined {
                    assert_eq!(
                        evaluated(defined, |lookup| ours.eval(lookup)),
                        evaluated(defined, |lookup| theirs.eval(lookup)),
                        "{text:?}, {defined:b}"
                    );
                }
                true
            }
            (ours, theirs) => panic!("{text:?}: {ours:?}, but the reference {theirs:?}"),
        }
    }

    /// Every string of up to six tokens, under every answer to what it asks.
    #[test]
    fn every_short_string_is_as_the_reference_says() {
        let mut conditions = Vec::new();
        for length in 0..=6 {
            let strings = TOKENS.len().pow(length);
            let is_condition = |mut nth: usize| {
                let mut tokens = Vec::new();
                for _ in 0..length {
                    tokens.push(TOKENS[nth % TOKENS.len()]);
                    nth /= TOKENS.len();
                }
                // Six tokens have at most three operands.
                agrees(&text_of(&tokens), 0..8)
            };
            conditions.push((0..strings).filter(|nth| is_condition(*nth)).count());
        }
        // By length, as the grammar's own rules count them.
        assert_eq!(conditions, [0, 1, 1, 4, 7, 21, 46]);
    }

    /// Strings of many tokens, about half of them conditions: operands under `!` and
    /// `(`, each `(` closed somewhere after, and then perhaps one token changed.
    fn arb_tokens() -> impl Strategy<Value = Vec<&'static str>> {
        let operator = prop_oneof![Just("&&"), Just("||")];
        let prefix = proptest::collection::vec(prop_oneof![Just("!"), Just("(")], 0..4);
        let operands = proptest::collection::vec((operator, prefix, 0..4_usize), 1..24);
        let change = proptest::option::of((any::<prop::sample::Index>(), 0..3, 0..TOKENS.len()));
        (operands, change).prop_map(|(operands, change)| {
            let mut tokens = Vec::new();
            let mut open = 0;
            for (i, (operator, prefix, closed)) in operands.into_iter().enumerate() {
                if i > 0 {
                    tokens.push(operator);
                }
                open += prefix.iter().filter(|tok| **tok == "(").count();
                tokens.extend(prefix);
                tokens.push("ident");
                let closed = closed.min(open);
                tokens.extend(std::iter::repeat_n(")", closed));
                open -= closed;
            }
            tokens.extend(std::iter::repeat_n(")", open));
            if let Some((at, how, tok)) = change {
                let at = at.index(tokens.len());
                match how {
                    0 => tokens.insert(at, TOKENS[tok]),
                    1 => tokens[at] = TOKENS[tok],
                    _ => drop(tokens.remove(at)),
                }
            }
            tokens
        })
    }

    /// Every way a condition nests or chains: what stands before its last operand for
    /// each repeat, and what stands after for each.
    const REPEATED: [(&str, &str); 7] = [
        ("!", ""),
        ("(", ")"),
        ("!(", ")"),
        ("(!", ")"),
        ("A && ", ""),
        ("A || ", ""),
        ("A && (B || ", ")"),
    ];

    /// A condition of any length is parsed, evaluated, cloned, compared, shown and freed
    /// on a small stack.
    #[test]
    fn a_condition_of_any_length_is_answered() {
        let repeats = 300_001;
        let answers = move || {
            for (before, after) in REPEATED {
                let text = format!("{}Z{}", before.repeat(repeats), after.repeat(repeats));
                let condition = parse_if_expr(&text).unwrap();
                // Nothing before `Z` decides, so it is asked for last and decides all.
                let mut asked = 0;
                for z in [false, true] {
                    let value = condition.eval(|name| {
                        asked += 1;
                        match name {
                            "Z" => z,
                            "A" => !before.starts_with("A ||"),
                            _ => false,
                        }
                    });
                    assert_eq!(value, z != before.contains('!'), "{before:?}");
                }
                let names = before.matches(['A', 'B']).count();
                assert_eq!(asked, 2 * (1 + repeats * names), "{before:?}");
                assert_eq!(condition.clone(), condition);
                assert!(format!("{condition:?}").contains("Z"));

                let unclosed = parse_if_expr(&text[..text.len() - after.len()]);
                assert_eq!(unclosed.is_err(), !after.is_empty(), "{before:?}");
            }
        };
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(answers)
            .unwrap()
            .join()
            .unwrap();
    }

    // ---- property tests ----

    /// Identifiers over a few characters of each class `lex.fsl` starts and
    /// continues one with, ASCII and not.
    fn arb_ident() -> impl Strategy<Value = String> {
        "[A-Za-z_É中Ⅷ][A-Za-z0-9_'É中Ⅷ\u{301}\u{663}\u{203f}\u{ad}]{0,15}"
    }

    fn arb_expr() -> impl Strategy<Value = Expr> {
        let leaf = arb_ident().prop_map(Expr::Ident);
        leaf.prop_recursive(
            5,  // depth
            32, // total nodes
            3,  // branching factor at each recursion
            |inner| {
                prop_oneof![
                    inner.clone().prop_map(|e| !e),
                    (inner.clone(), inner.clone()).prop_map(|(a, b)| Expr::and(a, b)),
                    (inner.clone(), inner).prop_map(|(a, b)| Expr::or(a, b)),
                ]
            },
        )
    }

    /// Eval-focused generator: identifiers are drawn from a 4-name universe
    /// (`A`, `B`, `C`, `D`) so that a random subset has a meaningful chance
    /// of containing each. The structural generator above uses random
    /// `[A-Za-z_][...]{0,15}` identifiers — fine for round-tripping, but
    /// almost every random ident would miss a random `HashSet<String>`,
    /// driving eval uniformly to false and starving the algebraic
    /// properties of useful evidence.
    fn arb_small_expr() -> impl Strategy<Value = Expr> {
        let leaf = prop_oneof![
            Just(Expr::ident("A")),
            Just(Expr::ident("B")),
            Just(Expr::ident("C")),
            Just(Expr::ident("D")),
        ];
        leaf.prop_recursive(5, 32, 3, |inner| {
            prop_oneof![
                inner.clone().prop_map(|e| !e),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| Expr::and(a, b)),
                (inner.clone(), inner).prop_map(|(a, b)| Expr::or(a, b)),
            ]
        })
    }

    /// Symbol set as a 4-bit mask over `{A, B, C, D}`. 16 possible sets,
    /// proptest will explore each.
    fn arb_symbols() -> impl Strategy<Value = HashSet<String>> {
        (0u8..16).prop_map(|mask| {
            let mut set = HashSet::new();
            for (bit, name) in ["A", "B", "C", "D"].iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    set.insert((*name).to_string());
                }
            }
            set
        })
    }

    /// Arbitrary short text, half of it drawn from ASCII, where every
    /// operator is.
    fn arb_condition_text() -> impl Strategy<Value = String> {
        prop_oneof!["[\\x09\\x20-\\x7e]{0,40}", "(?s).{0,40}"]
    }

    /// [`parser_is_total`]'s totality over hostile source text
    /// (`hostile::source`, the `if_expr_source` census): a few fixed
    /// conditions under every mutation, then [`arb_condition_text`]'s texts, a
    /// mutation mixed into one in `hostile::RATE`. A condition is the rest of
    /// one source line, and the tokenizer stops at a line feed, so each line
    /// of a text is a condition of its own, and what a mutation puts on
    /// another line is read from its start.
    #[test]
    fn parser_is_total_over_hostile_source() {
        use borzoi_oracle_harness::hostile::{coverage, source};
        let census = coverage::open(file!(), "if_expr_source", &[]);
        source::sweep_lines(
            census,
            "BORZOI_UPDATE_MANIFESTS=1 cargo test -p borzoi-cst --lib \
             directives::expr::tests::parser_is_total_over_hostile_source",
            &["", "A && B", "!(A || B) // c"],
            arb_condition_text(),
            |text| {
                let _ = parse_if_expr(text);
                Ok("total")
            },
        );
    }

    fn ev(e: &Expr, s: &HashSet<String>) -> bool {
        e.condition().eval(|n| s.contains(n))
    }

    proptest! {
        /// A long string is as the reference says it is.
        #[test]
        fn a_long_string_is_as_the_reference_says(
            tokens in arb_tokens(),
            defined in proptest::collection::vec(any::<u64>(), 8),
        ) {
            agrees(&text_of(&tokens), defined);
        }

        /// Round-trip: any `Expr` we can build re-parses from its canonical
        /// form back into itself. This is the central correctness property.
        #[test]
        fn canonical_string_round_trips(e in arb_expr()) {
            let s = e.to_canonical_string();
            let parsed = parse_if_expr(&s).expect("canonical form must parse");
            prop_assert_eq!(parsed, e.condition());
        }

        /// Totality: the parser never panics on arbitrary short input, half of
        /// it drawn from ASCII, where every operator is.
        #[test]
        fn parser_is_total(s in arb_condition_text()) {
            let _ = parse_if_expr(&s);
        }

        /// Whitespace insensitivity for the canonical form: padding any
        /// canonical string with spaces and tabs (in places where they're
        /// allowed — i.e. anywhere outside an identifier) doesn't change
        /// the parse. We exercise this by injecting whitespace at the start
        /// and end, which are always permitted.
        #[test]
        fn surrounding_whitespace_is_ignored(e in arb_expr()) {
            let s = e.to_canonical_string();
            let padded = format!(" \t  {s}  \t ");
            prop_assert_eq!(parse_if_expr(&padded).unwrap(), e.condition());
        }

        /// Trailing line comments are dropped before the parser sees them.
        #[test]
        fn trailing_line_comment_is_ignored(e in arb_expr()) {
            let s = e.to_canonical_string();
            let with_comment = format!("{s} // a trailing comment with && || ! ( )");
            prop_assert_eq!(parse_if_expr(&with_comment).unwrap(), e.condition());
        }

        // ---- eval: algebraic laws ----
        //
        // These check that `eval` faithfully realises Boolean algebra over
        // the AST. Each law rewrites the expression into an equivalent
        // shape; if eval agrees on both shapes for every symbol set, the
        // implementation is preserving the algebra.

        /// Double negation: `!!e ≡ e`.
        #[test]
        fn eval_double_negation(e in arb_small_expr(), s in arb_symbols()) {
            prop_assert_eq!(ev(&!!e.clone(), &s), ev(&e, &s));
        }

        /// De Morgan: `!(a && b) ≡ !a || !b`.
        #[test]
        fn eval_de_morgan_and(a in arb_small_expr(), b in arb_small_expr(), s in arb_symbols()) {
            let lhs = !Expr::and(a.clone(), b.clone());
            let rhs = Expr::or(!a, !b);
            prop_assert_eq!(ev(&lhs, &s), ev(&rhs, &s));
        }

        /// De Morgan dual: `!(a || b) ≡ !a && !b`.
        #[test]
        fn eval_de_morgan_or(a in arb_small_expr(), b in arb_small_expr(), s in arb_symbols()) {
            let lhs = !Expr::or(a.clone(), b.clone());
            let rhs = Expr::and(!a, !b);
            prop_assert_eq!(ev(&lhs, &s), ev(&rhs, &s));
        }

        /// Commutativity of `&&`.
        #[test]
        fn eval_and_is_commutative(
            a in arb_small_expr(),
            b in arb_small_expr(),
            s in arb_symbols(),
        ) {
            prop_assert_eq!(
                ev(&Expr::and(a.clone(), b.clone()), &s),
                ev(&Expr::and(b, a), &s),
            );
        }

        /// Commutativity of `||`.
        #[test]
        fn eval_or_is_commutative(
            a in arb_small_expr(),
            b in arb_small_expr(),
            s in arb_symbols(),
        ) {
            prop_assert_eq!(
                ev(&Expr::or(a.clone(), b.clone()), &s),
                ev(&Expr::or(b, a), &s),
            );
        }

        /// Distributivity of `&&` over `||`: `a && (b || c) ≡ (a && b) || (a && c)`.
        #[test]
        fn eval_and_distributes_over_or(
            a in arb_small_expr(),
            b in arb_small_expr(),
            c in arb_small_expr(),
            s in arb_symbols(),
        ) {
            let lhs = Expr::and(a.clone(), Expr::or(b.clone(), c.clone()));
            let rhs = Expr::or(Expr::and(a.clone(), b), Expr::and(a, c));
            prop_assert_eq!(ev(&lhs, &s), ev(&rhs, &s));
        }

        /// Idempotence of `&&`: `a && a ≡ a`.
        #[test]
        fn eval_and_is_idempotent(e in arb_small_expr(), s in arb_symbols()) {
            prop_assert_eq!(ev(&Expr::and(e.clone(), e.clone()), &s), ev(&e, &s));
        }

        /// Idempotence of `||`: `a || a ≡ a`.
        #[test]
        fn eval_or_is_idempotent(e in arb_small_expr(), s in arb_symbols()) {
            prop_assert_eq!(ev(&Expr::or(e.clone(), e.clone()), &s), ev(&e, &s));
        }

        /// Eval depends only on which identifiers are in the symbol set,
        /// not on the names themselves: a uniform renaming of identifiers
        /// together with the symbol set preserves the result. This pins
        /// down that `eval` looks at nothing except `lookup(name)`.
        #[test]
        fn eval_is_name_agnostic(e in arb_small_expr(), s in arb_symbols()) {
            // Rename A↔W, B↔X, C↔Y, D↔Z in both the expression and the
            // symbol set; eval should be unchanged.
            fn rename(e: &Expr) -> Expr {
                match e {
                    Expr::Ident(n) => Expr::ident(match n.as_str() {
                        "A" => "W",
                        "B" => "X",
                        "C" => "Y",
                        "D" => "Z",
                        other => other,
                    }),
                    Expr::Not(inner) => !rename(inner),
                    Expr::And(a, b) => Expr::and(rename(a), rename(b)),
                    Expr::Or(a, b) => Expr::or(rename(a), rename(b)),
                }
            }
            let renamed_set: HashSet<String> = s
                .iter()
                .map(|n| match n.as_str() {
                    "A" => "W".to_string(),
                    "B" => "X".to_string(),
                    "C" => "Y".to_string(),
                    "D" => "Z".to_string(),
                    other => other.to_string(),
                })
                .collect();
            prop_assert_eq!(ev(&rename(&e), &renamed_set), ev(&e, &s));
        }
    }
}
