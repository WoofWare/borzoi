//! Match the F# compiler's range for the multiplication operator.

use super::{NodeOrToken, SyntaxElement, SyntaxKind, SyntaxToken, TextRange};

/// Return the identifier's byte range for reporting a definition or use.
///
/// The F# compiler includes both parentheses in the range for `(*)`.
/// For `( * )` it selects just the star. In either case the token text
/// is `*`. All other tokens keep their own range.
pub fn fcs_ident_range(token: &SyntaxToken) -> TextRange {
    // The lexer recognises `(*)` as a single token, but the tree splits
    // it into three. No other `(*` reaches the tree this way because it
    // starts a comment. The walk-reference check verifies that assumption.
    let own = token.text_range();
    match adjacent_parens_around_star(token) {
        Some((open, close)) => TextRange::new(open.text_range().start(), close.text_range().end()),
        None => own,
    }
}

/// Return both parentheses if `token` is the star in `(*)` with no gaps.
fn adjacent_parens_around_star(token: &SyntaxToken) -> Option<(SyntaxToken, SyntaxToken)> {
    if token.kind() != SyntaxKind::IDENT_TOK || token.text() != "*" {
        return None;
    }
    let open = sibling_token(token.prev_sibling_or_token()?)?;
    let close = sibling_token(token.next_sibling_or_token()?)?;
    let own = token.text_range();
    (open.kind() == SyntaxKind::LPAREN_TOK
        && open.text_range().end() == own.start()
        && open.text_range().len() == 1.into()
        && close.kind() == SyntaxKind::RPAREN_TOK
        && close.text_range().start() == own.end()
        && close.text_range().len() == 1.into())
    .then_some((open, close))
}

fn sibling_token(element: SyntaxElement) -> Option<SyntaxToken> {
    match element {
        NodeOrToken::Token(t) => Some(t),
        NodeOrToken::Node(_) => None,
    }
}
