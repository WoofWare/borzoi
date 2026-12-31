//! Adjacent sign-folding — a parser-input pass that merges an adjacent
//! `+`/`-` into the following numeric-literal token, mirroring FCS's
//! `LexFilter.fs:2694` (`hwTokenFetch`).
//!
//! FCS folds the sign at the token layer, *before* the grammar runs, so a
//! folded literal is a single token by the time the parser sees it. We
//! reproduce that here as a pass over the parser's filtered token table
//! (run in [`super::parse_with_symbols`] after `lexfilter::filter`, before
//! [`super::Parser`] consumes it). Doing it at the token layer means **both**
//! expression and pattern positions — and arg position (`f -1`), paren bodies
//! (`(-1)`), etc. — get a single signed literal token with **zero** grammar
//! changes: the const-payload dispatch ([`super::Parser::parse_const_payload`])
//! and the pattern atom path both already accept the literal kinds.
//!
//! # What folds
//!
//! FCS folds an adjacent `+`/`-` into `INT8`/`INT16`/`INT32`/`INT64`/
//! `NATIVEINT`/`IEEE32`/`IEEE64`/`DECIMAL`/`BIGNUM`
//! (`LexFilter.fs:2737-2748`). We mirror that for the corresponding lexer
//! tokens, including hex-bit-pattern floats (`XIEEE32`/`XIEEE64`): the
//! normaliser decodes the bit pattern then flips the IEEE sign bit for `-`.
//! Unsigned suffixed ints (`-1uy`) are intentionally excluded because they are
//! not in FCS's fold set.
//!
//! # When it folds
//!
//! When FCS reads the sign as a prefix operator (`ADJACENT_PREFIX_OP`): it
//! touches the token after it, and it doesn't follow the end of an atomic
//! expression that it touches too. The lex filter decides that, as FCS's
//! does, and records it ([`crate::lexfilter::FilterRun::adjacent_prefix_ops`]),
//! so this pass reads its answer. So `f-1`/`x-1` stay infix, but `f -1`,
//! `1 +2`, `(-1)`, `return -1` and `f<int>-1` fold.

use super::*;

/// Whether a sign folds into filtered token `i`: FCS's fold set. Unsigned
/// suffixed ints (suffix contains `u`/`U`) and every non-numeric kind do not
/// fold. Only a numeric literal's text is read, since a virtual token's span
/// need not lie on character boundaries.
fn folds_into(filtered: &FilteredTokens<'_>, i: usize) -> bool {
    match filtered.kind(i) {
        FilteredKind::Token(
            TokenKind::Int
            | TokenKind::MalformedNumeric
            | TokenKind::XInt
            | TokenKind::Float64
            | TokenKind::Float32
            | TokenKind::XIEEE64
            | TokenKind::XIEEE32
            | TokenKind::Decimal
            | TokenKind::BigNum,
        ) => true,
        // Suffixed ints fold only when the suffix is *signed*. The suffix
        // set is `{y,u,s,l,n,L,U}`; an unsigned form is exactly one
        // containing `u`/`U` (`uy`/`us`/`u`/`ul`/`un`/`uL`/`UL`). Hex/oct/bin
        // prefixes (`0x`/`0o`/`0b`) and digits never contain `u`/`U`, so a
        // whole-text check is unambiguous.
        FilteredKind::Token(TokenKind::IntSuffixed | TokenKind::XIntSuffixed) => {
            !filtered.text(i).contains(['u', 'U'])
        }
        _ => false,
    }
}

/// Whether the op at filtered index `i` folds with the literal at `i + 1`.
/// The merged token is the literal's kind spanning both, whose text is the
/// sign and the digits. `adjacent_prefix_ops` is
/// [`crate::lexfilter::FilterRun::adjacent_prefix_ops`].
fn folds_at(adjacent_prefix_ops: &[u32], filtered: &FilteredTokens<'_>, i: usize) -> bool {
    if i + 1 >= filtered.len() {
        return false;
    }
    if filtered.kind(i) != FilteredKind::Token(TokenKind::Op) {
        return false;
    }
    let op_text = filtered.text(i);
    if op_text != "-" && op_text != "+" {
        return false;
    }
    let op_span = filtered.span(i);
    let lit_span = filtered.span(i + 1);
    // Adjacent-right: the literal must begin exactly where the op ends.
    if lit_span.start != op_span.end {
        return false;
    }
    if !folds_into(filtered, i + 1) {
        return false;
    }
    u32::try_from(op_span.start)
        .is_ok_and(|start| adjacent_prefix_ops.binary_search(&start).is_ok())
}

/// Fold every adjacent `±literal` pair in `filtered` into a single signed
/// literal token, mirroring FCS's token-layer sign fold. The merged token's
/// span covers the sign and the digits (contiguous, since adjacency forbids
/// intervening trivia), so the dual-stream bump
/// ([`super::Parser::bump_into`]) reclaims both underlying raw tokens and the
/// tree stays lossless. Non-foldable `+`/`-` (spaced, glued-left, or a
/// non-literal/unsigned operand) are left untouched for the parser's existing
/// prefix/infix/`ADJACENT_PREFIX_OP` handling. Returns the merged tokens' spans, in
/// source order.
pub(super) fn fold_adjacent_signs(
    adjacent_prefix_ops: &[u32],
    filtered: &mut FilteredTokens<'_>,
) -> Vec<Range<usize>> {
    // In-place left-compaction: a fold merges two tokens into one, so the
    // output is never longer than the input. A `write` cursor trails a `read`
    // cursor, so `[write, read)` only ever holds already-consumed entries and
    // overwriting them loses nothing.
    let mut read = 0;
    let mut write = 0;
    let mut merged_spans = Vec::new();
    while read < filtered.len() {
        if folds_at(adjacent_prefix_ops, filtered, read) {
            let merged = filtered.span(read).start..filtered.span(read + 1).end;
            filtered.set(write, filtered.kind(read + 1), merged.clone());
            merged_spans.push(merged);
            read += 2;
        } else {
            if write != read {
                filtered.copy_within(read, write);
            }
            read += 1;
        }
        write += 1;
    }
    filtered.truncate(write);
    merged_spans
}

#[cfg(test)]
mod tests {
    use crate::parser::parse;

    /// Render the tree so a test can assert the presence/absence of a
    /// folded literal token (`INT32_LIT "-1"`) without standing up the FCS
    /// oracle — these pin the adjacency logic directly and run everywhere.
    fn tree(src: &str) -> String {
        format!("{:#?}", parse(src).root)
    }

    #[test]
    fn adjacent_minus_before_literal_folds() {
        let t = tree("-1\n");
        assert!(
            t.contains("INT32_LIT@0..2 \"-1\""),
            "expected folded `-1`:\n{t}"
        );
        // No prefix-op application node survives.
        assert!(!t.contains("APP_EXPR"), "`-1` must not be an App:\n{t}");
    }

    #[test]
    fn adjacent_plus_before_literal_folds() {
        let t = tree("+1\n");
        assert!(
            t.contains("INT32_LIT@0..2 \"+1\""),
            "expected folded `+1`:\n{t}"
        );
    }

    #[test]
    fn spaced_minus_does_not_fold() {
        // `- 1` keeps the prefix op — folding is adjacent-only.
        let t = tree("- 1\n");
        assert!(t.contains("APP_EXPR"), "`- 1` must stay `App(~-, 1)`:\n{t}");
        assert!(
            !t.contains("\"- 1\"") && !t.contains("INT32_LIT@0..3"),
            "`- 1` must not merge across the space:\n{t}"
        );
    }

    #[test]
    fn minus_glued_to_atomic_end_does_not_fold() {
        // `f-1` — `-` is glued to the atomic-end ident `f`, so it stays infix
        // subtraction, not a folded literal.
        let t = tree("f-1\n");
        assert!(
            t.contains("INFIX_APP_EXPR"),
            "`f-1` must stay infix subtraction:\n{t}"
        );
    }

    #[test]
    fn minus_first_in_parens_folds() {
        // `(-1)` — no atomic-end token to the left of `-`, so it folds.
        let t = tree("(-1)\n");
        assert!(
            t.contains("INT32_LIT@1..3 \"-1\""),
            "`(-1)` should fold inside the parens:\n{t}"
        );
    }

    #[test]
    fn unsigned_suffix_does_not_fold() {
        // `-1uy` — unsigned byte isn't in FCS's fold set, so `-` stays a prefix.
        let t = tree("-1uy\n");
        assert!(
            t.contains("APP_EXPR"),
            "`-1uy` must stay `App(~-, 1uy)` (unsigned excluded):\n{t}"
        );
        assert!(
            !t.contains("\"-1uy\""),
            "`-1uy` must not merge the sign into the literal:\n{t}"
        );
    }

    #[test]
    fn fold_applies_in_pattern_position() {
        // The fold is a token-layer pass, so negative-literal *patterns* parse
        // (pre-fold this cascaded into errors).
        let parse = parse("match x with\n| -1 -> a\n| _ -> b\n");
        let t = format!("{:#?}", parse.root);
        assert!(
            t.contains("CONST_PAT") && t.contains("INT32_LIT@15..17 \"-1\""),
            "`-1` should be a folded const pattern:\n{t}"
        );
        assert!(
            parse.errors.is_empty(),
            "negative-literal pattern must parse cleanly, got: {:?}",
            parse.errors
        );
    }

    #[test]
    fn int32_min_folds_without_error() {
        // `-2147483648` is valid; pre-fold we emitted a spurious range error.
        let parse = parse("-2147483648\n");
        let t = format!("{:#?}", parse.root);
        assert!(
            t.contains("INT32_LIT@0..11 \"-2147483648\""),
            "`-2147483648` should fold to one literal token:\n{t}"
        );
        assert!(
            parse.errors.is_empty(),
            "`-2147483648` (i32::MIN) must not error, got: {:?}",
            parse.errors
        );
    }

    #[test]
    fn bare_int32_overflow_still_errors() {
        // The fold must not mask a genuine overflow: bare `2147483648` still
        // errors (only a folded `-` rescues `MaxValue + 1`).
        let parse = parse("2147483648\n");
        assert!(
            !parse.errors.is_empty(),
            "bare `2147483648` (i32::MAX + 1) must still error"
        );
    }

    #[test]
    fn plus_overflow_still_errors() {
        // A folded `+` does NOT clear the overflow (`plus && bad` keeps `bad`).
        let parse = parse("+2147483648\n");
        assert!(
            !parse.errors.is_empty(),
            "`+2147483648` must still error (only `-` rescues MaxValue+1)"
        );
    }

    #[test]
    fn leading_zero_int32_min_still_errors() {
        // FCS's `isInt32BadMax` rescues only the exact cleaned string
        // `"2147483648"`; a leading-zero spelling overflows even under `-`.
        for src in ["-02147483648\n", "-02147483648l\n"] {
            let parse = parse(src);
            assert!(
                !parse.errors.is_empty(),
                "{src:?} is a leading-zero int32 MaxValue+1 — FCS still errors"
            );
        }
    }

    #[test]
    fn leading_zero_int64_min_still_errors() {
        // Same `isInt64BadMax` exact-string rescue for int64 / nativeint.
        for src in ["-09223372036854775808L\n", "-09223372036854775808n\n"] {
            let parse = parse(src);
            assert!(
                !parse.errors.is_empty(),
                "{src:?} is a leading-zero int64 MaxValue+1 — FCS still errors"
            );
        }
    }

    #[test]
    fn fold_in_pattern_continuation_positions() {
        // The pattern-start gates consult the raw stream (for the swallowed-`)`
        // guard), which still shows the pre-fold `Op("-")`. These continuation/
        // nested positions must still recognise the folded constant. (codex
        // round-2 P2.)
        for src in [
            "match x with\n| Some -1 -> a\n| _ -> b\n", // constructor arg
            "match x with\n| 1, -1 -> a\n| _ -> b\n",   // tuple element after `,`
            "match x with\n| 1 :: -1 :: [] -> a\n| _ -> b\n", // `::` rhs
            "match x with\n| [ -1; -2 ] -> a\n| _ -> b\n", // list elements
            "let f -1 = 0\n",                           // function-form literal arg
        ] {
            let parse = parse(src);
            assert!(
                parse.errors.is_empty(),
                "{src:?} (folded constant in a continuation position) must parse \
                 cleanly, got: {:?}",
                parse.errors
            );
        }
    }

    #[test]
    fn fold_arg_after_paren_does_not_overpromote_inner() {
        // `let f (x) -1 = …`: the inner `x`'s *filtered*-after lookahead sees
        // `-1` past the swallowed `)`, but its *raw*-after is `)` (not a fold
        // sign), so `x` must stay a `Named` value — only the outer `f` is
        // function-form. (codex round-3 P2: the folded-arg promotion must keep
        // the swallowed-`)` guard.)
        let t = format!("{:#?}", parse("let f (x) -1 = 0\n").root);
        assert!(
            t.contains("NAMED_PAT@7..8"),
            "inner `x` must stay a NAMED_PAT, not be promoted to LONG_IDENT_PAT:\n{t}"
        );
    }

    #[test]
    fn leading_zero_int8_min_is_rescued() {
        // int8/int16 use FCS's *value*-based `isInt8BadMax`/`isInt16BadMax`, so
        // leading-zero spellings of `|MinValue|` ARE rescued under `-`.
        for src in ["-0128y\n", "-032768s\n"] {
            let parse = parse(src);
            assert!(
                parse.errors.is_empty(),
                "{src:?} (value-based MinValue rescue) must parse cleanly, got: {:?}",
                parse.errors
            );
        }
    }
}
