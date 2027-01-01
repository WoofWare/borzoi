//! The raw table's kind-level trivia classification against the parser's
//! classification of the rebuilt entry, which it stands in for on the
//! productions' hot paths (`Parser::drain_raw_up_to`,
//! `Parser::significant_raw_from`).

use super::*;

/// Every raw kind: each lexed kind and each kind that is not lexed. That the
/// two lists it chains are whole is [`token_kind_all_lists_every_kind_once`]'s
/// and [`not_lexed_lists_every_variant_once`]'s.
fn every_raw_kind() -> impl Iterator<Item = RawKind> {
    TokenKind::ALL
        .iter()
        .map(|&k| RawKind::Lexed(k))
        .chain(RawKind::NOT_LEXED.iter().copied())
}

/// Declares [`NOT_LEXED_VARIANTS`] and [`every_variant_is_listed`] from one
/// list of variant names, so the slice holds exactly the variants the match
/// names.
macro_rules! not_lexed_variants {
    ($($variant:ident),* $(,)?) => {
        /// Every [`RawKind`] variant but [`RawKind::Lexed`].
        const NOT_LEXED_VARIANTS: &[RawKind] = &[$(RawKind::$variant),*];

        /// Compiles only while the list names every variant but
        /// [`RawKind::Lexed`]: the match has no wildcard.
        fn every_variant_is_listed(kind: RawKind) {
            match kind {
                RawKind::Lexed(_) => {}
                $(RawKind::$variant => {})*
            }
        }
    };
}

not_lexed_variants!(
    HashLine,
    WarnDirective,
    HashIf,
    HashElse,
    HashElif,
    HashEndif,
    InactiveCode,
    UnterminatedString,
    UnterminatedComment,
    UnknownToken,
);

#[test]
fn not_lexed_lists_every_variant_once() {
    let _ = every_variant_is_listed;
    let listed: std::collections::BTreeSet<_> = RawKind::NOT_LEXED.iter().collect();
    assert_eq!(
        listed.len(),
        RawKind::NOT_LEXED.len(),
        "a variant listed twice"
    );
    let expected: std::collections::BTreeSet<_> = NOT_LEXED_VARIANTS.iter().collect();
    assert_eq!(listed, expected);
}

/// The text every kind is rebuilt from. The classification never reads a
/// token's text; `$$` is the fewest `$` the lexer's extended interpolated
/// opener takes, so the extended kinds rebuild with a delimiter count the
/// lexer can produce.
const REBUILD_TEXT: &str = "$$";

#[test]
fn rebuild_text_gives_the_extended_kinds_two_dollars() {
    use crate::lexer::InterpKind;
    for (kind, expected) in [
        (
            TokenKind::InterpExtendedBeginEnd,
            InterpKind::ExtendedBeginEnd { n: 2 },
        ),
        (
            TokenKind::InterpExtendedBegin,
            InterpKind::ExtendedBegin { n: 2 },
        ),
    ] {
        match RawKind::Lexed(kind).rebuild(REBUILD_TEXT) {
            Ok(TriviaToken::Lexed(Token::InterpString(got))) => {
                assert_eq!(got, expected, "{kind:?}")
            }
            other => panic!("{kind:?} rebuilt as {other:?}"),
        }
    }
}

#[test]
fn kind_level_trivia_agrees_with_the_rebuilt_entry() {
    for kind in every_raw_kind() {
        match kind.rebuild(REBUILD_TEXT) {
            Ok(tt) => {
                assert_eq!(kind.is_trivia(), raw_is_trivia(&tt), "{kind:?}");
                assert_eq!(kind.is_trivia(), raw_significant(tt).is_none(), "{kind:?}");
                assert!(!kind.is_error(), "{kind:?}");
            }
            Err(_) => {
                assert_eq!(kind.trivia_syntax_kind(), None, "{kind:?}");
                assert!(!kind.is_trivia(), "{kind:?}");
                assert!(kind.is_error(), "{kind:?}");
            }
        }
    }
}

#[test]
fn token_kind_all_lists_every_kind_once() {
    let distinct: std::collections::BTreeSet<_> = TokenKind::ALL.iter().collect();
    assert_eq!(distinct.len(), TokenKind::ALL.len());
    // `TokenKind` is a fieldless `repr(u16)` enum declared in the order `ALL`
    // lists it, so the discriminants are exactly `0..ALL.len()`.
    for (i, &k) in TokenKind::ALL.iter().enumerate() {
        assert_eq!(k as usize, i, "{k:?}");
    }
    // `token_kinds!` declares `InterpExtendedBegin` last, so `ALL` reaches it:
    // a kind dropped from the end of the list shifts no discriminant.
    assert_eq!(
        TokenKind::ALL.len(),
        TokenKind::InterpExtendedBegin as usize + 1
    );
}
