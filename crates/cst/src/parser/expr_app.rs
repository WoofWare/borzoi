//! Application expression productions: function application / juxtaposition,
//! argument parsing, and the adjacency rules that decide where one
//! application continues versus a new declaration begins.

use super::expr_op::Finished;
use super::*;

impl<'src> Parser<'src> {
    /// *Whitespace* function application `f x` — the level above the atomic
    /// (`atomicExpr`) layer and below tuples. The head and every argument is a
    /// full [`Parser::parse_atomic_expr`] (atom + its postfix tail: adjacent
    /// applications and dot/index access), so the *adjacent* application binds
    /// tighter than the whitespace one: `f g(x)` is `App(f, App(g, (x)))`, and
    /// `f x.Bar` is `App(f, x.Bar)` (FCS's `atomicExpr` is left-recursive and
    /// tighter than `appExpr argExpr` — `pars.fsy:5192`/`5247`). The
    /// high-precedence (adjacent) application `f(x)` is therefore handled
    /// entirely in the atomic tail ([`Parser::parse_postfix_tail`]); this loop
    /// only steps across *whitespace*-separated arguments. Reusing one
    /// `Checkpoint` keeps it left-associative: `f x y` is `App(App(f, x), y)`.
    ///
    /// Returns whether F# finishes reading the application: only if it
    /// finishes the head and every argument ([`Finished`]). It doesn't finish
    /// `f !`.
    pub(super) fn parse_app_expr(&mut self) -> Finished {
        let cp = self.builder.checkpoint();
        let mut finished = self.parse_atomic_expr_finished().1;
        while self.at_app_continuation() {
            self.builder.start_node_at(cp, SyntaxKind::APP_EXPR);
            finished = finished.and(self.parse_arg_expr());
            self.builder.finish_node();
        }
        // In `(f !)`, F# reads the `!` as the start of an argument
        // (`argExpr: PREFIX_OP atomicExpr`), finds no operand before the `)`,
        // and so never finishes the application. We leave the `!` out of the
        // application for the parenthesis's recovery
        // ([`Self::at_app_continuation`]), so we treat the application as
        // unfinished here. Our parenthesis in `(f !)` also stops before the
        // `!`, so an application whose head is that parenthesis (`++(f !)`)
        // reaches this too, and its prefix operator reports no FS1208 where
        // F# reports one over `(f !)`.
        if self.at_prefix_op_before_swallowed_closer() {
            finished = Finished::No;
        }
        finished
    }

    /// Whether the next token is a `PREFIX_OP` spelling (`!`, `~~`) that has
    /// only a `)` or `}` after it, one the lex filter took out of the stream.
    fn at_prefix_op_before_swallowed_closer(&self) -> bool {
        match self.peek() {
            Some((Ok(FilteredToken::Raw(Token::Op(text))), span)) if is_prefix_op_text(text) => {
                self.op_rhs_is_swallowed_closer(span.end)
            }
            _ => false,
        }
    }

    /// `true` when the next two filtered tokens are a
    /// `Virtual::HighPrecedenceParenApp` virtual followed by a *well-formed*
    /// `(` — the atomic high-precedence application `f(x)`
    /// (`pars.fsy:5247 atomicExpr: atomicExpr HIGH_PRECEDENCE_PAREN_APP
    /// atomicExpr`), as distinct from a whitespace application `f (x)`. The
    /// paren body must itself start an expression or be a unit `()`; otherwise
    /// (`f(`, `f(+)`) the marker is not a continuation and falls through to the
    /// caller's recovery so `parse_atomic_expr`'s LParen dispatch never sees an
    /// input it would `unreachable!` on. Shared by [`Self::at_app_continuation`]
    /// (the app-expression loop) and [`Self::parse_enum_case_value`] (the enum
    /// value's `atomicExpr`).
    pub(super) fn peek_high_precedence_paren_app(&self) -> bool {
        if !self.peek_is_paren_app_marker() {
            return false;
        }
        let Some((Ok(FilteredToken::Raw(Token::LParen)), lparen_span)) =
            self.filtered.tokens().get(self.filtered.pos() + 1)
        else {
            return false;
        };
        self.next_non_trivia_raw_after(lparen_span.end)
            .as_ref()
            .is_some_and(raw_after_lparen_starts_expr)
    }

    /// `true` when the next filtered token is a
    /// `Virtual::HighPrecedenceParenApp` — the atomic-application marker
    /// LexFilter inserts between an IDENT and an adjacent `(`.
    pub(super) fn peek_is_paren_app_marker(&self) -> bool {
        matches!(
            self.peek(),
            Some((
                Ok(FilteredToken::Virtual(Virtual::HighPrecedenceParenApp)),
                _
            )),
        )
    }

    /// `true` when the next two filtered tokens are a
    /// `Virtual::HighPrecedenceBrackApp` virtual followed by `[` — the atomic
    /// high-precedence bracket indexer `arr[i]`
    /// (`pars.fsy:5242 atomicExpr HIGH_PRECEDENCE_BRACK_APP atomicExpr`), as
    /// distinct from a whitespace application of a list literal `arr [i]`. The
    /// LexFilter only emits the virtual immediately ahead of an adjacent `[`
    /// (never `[|`), so the `[` check is a defensive lock-step assertion rather
    /// than a real disambiguation. Handled in [`Parser::parse_postfix_tail`],
    /// which parses the `[…]` as an [`SyntaxKind::ARRAY_OR_LIST_EXPR`] argument.
    pub(super) fn peek_high_precedence_brack_app(&self) -> bool {
        matches!(
            self.peek(),
            Some((
                Ok(FilteredToken::Virtual(Virtual::HighPrecedenceBrackApp)),
                _
            )),
        ) && (self.filtered.tokens().kind_at(self.filtered.pos() + 1)
            == Some(FilteredKind::Token(TokenKind::LBrack)))
    }

    /// `pars.fsy:5197 argExpr` — an application argument. Two forms:
    /// the plain `atomicExpr` (delegates to [`Parser::parse_atomic_expr`]),
    /// and `ADJACENT_PREFIX_OP atomicExpr` — a unary prefix operator
    /// that, per FCS's LexFilter rewrite (`LexFilter.fs:2694`), is
    /// glued to its operand with no whitespace AND has whitespace
    /// before it (`f -x`, `f &x`, `f &&y`). The latter form lowers to:
    /// * For `&` / `&&` ops → [`SyntaxKind::ADDRESS_OF_EXPR`]
    ///   (FCS's `mkSynPrefix` special-cases `~&`/`~&&` to `AddressOf`,
    ///   `SyntaxTreeOps.fs:485`).
    /// * For other ops (`-`, `+`, `+.`, `-.`, `%`, `%%`) →
    ///   `APP_EXPR > [op-as-long-ident, atomic operand]`, matching
    ///   `mkSynPrefix`'s `App` fallback.
    ///
    /// Crucially the operand is parsed at *atomic* level (not
    /// `minusExpr` like the minus-level form): `pars.fsy:5197` says
    /// `ADJACENT_PREFIX_OP atomicExpr`, so `f - -x` does not nest the
    /// inner `-x` under the outer `-` here — it stops at the outer
    /// adjacent rewrite, leaves the inner `-` for the next iteration's
    /// failure / outer-loop handling. The adjacency / left-gap gates
    /// live in [`Parser::op_is_adjacent_prefix`].
    ///
    /// An argument whose atomic expression ends in an adjacent application
    /// (`g f(x)`, `g f(x).P`, `g !f(x)`; see [`EndsInAdjacentApp`]) is FS0597,
    /// which FCS's `argExpr` reports without changing the tree: at the
    /// argument's range, or at the operator of the `ADJACENT_PREFIX_OP` form
    /// (`g -f(x)`).
    ///
    /// Returns whether F# finishes reading the argument ([`Finished`]).
    pub(super) fn parse_arg_expr(&mut self) -> Finished {
        let start = self.peek().map(|(_, span)| span.clone());
        if !self.op_is_adjacent_prefix() {
            let (ends, finished) = self.parse_atomic_expr_finished();
            if ends == EndsInAdjacentApp::Yes {
                let start = start.expect("an argument starts at a peeked token").start;
                let end = self.prev_significant_raw_end().unwrap_or(start);
                self.push_successive_args_error(start..end);
            }
            return finished;
        }
        let op_span = start.expect("op_is_adjacent_prefix true implies a peeked filtered token");
        let (res, _) = self
            .peek()
            .expect("op_is_adjacent_prefix true implies a peeked filtered token");
        let tok = match res {
            Ok(FilteredToken::Raw(t)) => t,
            _ => unreachable!("op_is_adjacent_prefix only succeeds on a Raw token"),
        };
        let (ends, finished) = match tok {
            Token::Amp => self.parse_address_of_atomic(SyntaxKind::AMP_TOK),
            Token::AmpAmp => self.parse_address_of_atomic(SyntaxKind::AMP_AMP_TOK),
            Token::Op(_) => {
                let cp = self.builder.checkpoint();
                self.emit_prefix_op_as_long_ident();
                let parsed = if self.peek_starts_atomic_expr() {
                    self.parse_atomic_expr_finished()
                } else {
                    self.push_missing_operand_error();
                    (EndsInAdjacentApp::No, Finished::No)
                };
                self.builder.start_node_at(cp, SyntaxKind::APP_EXPR);
                self.builder.finish_node();
                parsed
            }
            _ => {
                unreachable!("op_is_adjacent_prefix limits its caller to Amp/AmpAmp/Op tokens")
            }
        };
        if ends == EndsInAdjacentApp::Yes {
            self.push_successive_args_error(op_span);
        }
        finished
    }

    /// FS0597 at `span` (see [`Self::parse_arg_expr`]).
    fn push_successive_args_error(&mut self, span: Range<usize>) {
        self.errors.push(ParseError {
            message: SUCCESSIVE_ARGS_MESSAGE.to_string(),
            span,
        });
    }

    /// The end of the last significant raw token the parser has consumed.
    pub(super) fn prev_significant_raw_end(&self) -> Option<usize> {
        self.raw_tokens
            .items(..self.raw_pos)
            .rev()
            .find_map(|(res, span)| match res {
                Ok(tt) => raw_significant(tt).map(|_| span.end),
                Err(_) => None,
            })
    }

    /// The arg-position counterpart of [`Parser::parse_address_of`]:
    /// emits an [`SyntaxKind::ADDRESS_OF_EXPR`] whose operand is parsed
    /// at *atomic* level (`pars.fsy:5197 argExpr: ADJACENT_PREFIX_OP
    /// atomicExpr` + `mkSynPrefix` AddressOf carve-out). The two
    /// callers differ only in the operand level — minus-level callers
    /// can chain `& - 1` as `AddressOf(true, App(~-, 1))`, while
    /// arg-level callers stop at the atom (the next minus-level prefix
    /// belongs to a sibling app step, not this AddressOf).
    ///
    /// Returns the operand's [`EndsInAdjacentApp`] flag, and whether F#
    /// finishes reading the expression ([`Finished`]).
    pub(super) fn parse_address_of_atomic(
        &mut self,
        op_kind: SyntaxKind,
    ) -> (EndsInAdjacentApp, Finished) {
        self.builder.start_node(SyntaxKind::ADDRESS_OF_EXPR);
        self.bump_into(op_kind);
        let parsed = if self.peek_starts_atomic_expr() {
            self.parse_atomic_expr_finished()
        } else {
            self.push_missing_operand_error();
            (EndsInAdjacentApp::No, Finished::No)
        };
        self.builder.finish_node();
        parsed
    }

    /// `true` if the next token continues the *current* application.
    /// Uses the *arg-level* starter check ([`Parser::peek_starts_app_arg`]),
    /// not the wider [`Parser::peek_is_expr_start`]: `f - x` is infix
    /// application (`App(-, f, x)`), not `f (-x)`, so bare minus-level
    /// prefixes mustn't trip an extra app step. Then a raw-stream gate:
    /// if a swallowed `RParen` sits ahead of the next non-trivia raw, the
    /// apparent expression-starter actually belongs to an enclosing
    /// construct and committing to it would consume the surrounding
    /// context's arg. Same pattern as [`Parser::at_tuple_continuation`] for
    /// the outer-comma case.
    pub(super) fn at_app_continuation(&self) -> bool {
        // High-precedence (adjacent) applications `f(x)` are consumed at the
        // tighter atomic level by [`Parser::parse_postfix_tail`] — both the
        // head and each argument here go through [`Parser::parse_atomic_expr`]
        // — so by the time this *whitespace*-application gate runs, any leading
        // `Virtual::HighPrecedenceParenApp` marker has already been absorbed.
        // A *malformed* one (`f(`, `f(+)`) is left unconsumed by
        // `peek_high_precedence_paren_app`'s well-formedness gate; it is a
        // `Virtual`, not an atom-starter, so `peek_starts_app_arg` returns
        // `false` below and we stop — the marker falls through to the outer
        // decl-loop's ERROR placeholder, exactly as before.
        if !self.peek_starts_app_arg() {
            return false;
        }
        let next_non_trivia =
            self.raw_tokens
                .items(self.raw_pos..)
                .find_map(|(res, span)| match res {
                    Ok(tt) => raw_significant(tt).map(|t| (Ok(t), span)),
                    Err(e) => Some((Err(e), span)),
                });
        match next_non_trivia {
            // Swallowed closer: a `)` (paren expr) or `}` (computation expr)
            // stripped from the filtered stream marks the end of the body, so
            // a following atom is the enclosing expression's, not an argument
            // of this one (`( f ) x`, `{ id } 2`, `f { 1 } x`). Recovered
            // downstream by the body's `bump_swallowed_closer`.
            Some((Ok(Token::RParen | Token::RBrace), _)) => return false,
            // A body-trailing *operator* immediately before a swallowed closer
            // (`(1 +) x`, `(f &) x`): `peek_starts_app_arg` admits the bare
            // operator (via `op_is_adjacent_prefix`), and parsing it as an
            // operator-value would drain the swallowed `)` / `}` to reach the
            // post-closer token. The operator has no operand, so it is not an
            // argument — decline, leaving it (and the closer) for the body's
            // recovery. The token set is exactly `op_is_adjacent_prefix`'s
            // eligible operators (`Op(_)` plus the address-of `&` / `&&`, which
            // are dedicated tokens, not `Op`); a *complete* operand before the
            // closer (the `x` of `(f x)`) is none of these, so this never fires
            // for well-formed bodies. Cons / infix / cast operators take their
            // own gates in `peek_*_continuation`.
            Some((Ok(Token::Op(_) | Token::Amp | Token::AmpAmp), op_span))
                if self.op_rhs_is_swallowed_closer(op_span.end) =>
            {
                return false;
            }
            _ => {}
        }
        true
    }
}
