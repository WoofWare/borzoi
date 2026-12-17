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

/// Where `kind` sits in [`RawKind::NOT_LEXED`], or `None` for a lexed kind.
/// The match has no wildcard, so a new [`RawKind`] variant does not compile
/// here until it is given the next place, [`NOT_LEXED_COUNT`], and the count
/// is raised past it.
fn not_lexed_position(kind: RawKind) -> Option<usize> {
    match kind {
        RawKind::Lexed(_) => None,
        RawKind::HashLine => Some(0),
        RawKind::WarnDirective => Some(1),
        RawKind::HashIf => Some(2),
        RawKind::HashElse => Some(3),
        RawKind::HashElif => Some(4),
        RawKind::HashEndif => Some(5),
        RawKind::InactiveCode => Some(6),
        RawKind::UnterminatedString => Some(7),
        RawKind::UnterminatedComment => Some(8),
        RawKind::UnknownToken => Some(9),
    }
}

/// How many [`RawKind`] variants are not [`RawKind::Lexed`]: one past the last
/// place [`not_lexed_position`] gives.
const NOT_LEXED_COUNT: usize = 10;

#[test]
fn not_lexed_lists_every_variant_once() {
    assert_eq!(
        not_lexed_position(RawKind::UnknownToken),
        Some(NOT_LEXED_COUNT - 1)
    );
    assert_eq!(RawKind::NOT_LEXED.len(), NOT_LEXED_COUNT);
    for (i, &kind) in RawKind::NOT_LEXED.iter().enumerate() {
        assert_eq!(not_lexed_position(kind), Some(i), "{kind:?}");
    }
}

/// The text every kind is rebuilt from. The classification never reads a
/// token's text; `$$` is the fewest `$` the lexer's extended interpolated
/// opener takes, so the extended kinds rebuild with a delimiter count the
/// lexer can produce.
const REBUILD_TEXT: &str = "$$";

#[test]
fn rebuild_text_gives_the_extended_kinds_the_least_lexed_count() {
    use crate::lexer::InterpKind;
    for kind in [
        TokenKind::InterpExtendedBeginEnd,
        TokenKind::InterpExtendedBegin,
    ] {
        let n = match RawKind::Lexed(kind).rebuild(REBUILD_TEXT) {
            Ok(TriviaToken::Lexed(Token::InterpString(
                InterpKind::ExtendedBeginEnd { n } | InterpKind::ExtendedBegin { n },
            ))) => n,
            other => panic!("{kind:?} rebuilt as {other:?}"),
        };
        assert_eq!(n, 2, "{kind:?}");
    }
}

#[test]
fn kind_level_trivia_agrees_with_the_rebuilt_entry() {
    for kind in every_raw_kind() {
        match kind.rebuild(REBUILD_TEXT) {
            Ok(tt) => {
                assert_eq!(kind.trivia_syntax_kind(), raw_trivia_kind(&tt), "{kind:?}");
                assert_eq!(kind.is_trivia(), raw_is_trivia(&tt), "{kind:?}");
                assert_eq!(kind.is_trivia(), raw_significant(tt).is_none(), "{kind:?}");
            }
            Err(_) => {
                assert_eq!(kind.trivia_syntax_kind(), None, "{kind:?}");
                assert!(!kind.is_trivia(), "{kind:?}");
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
