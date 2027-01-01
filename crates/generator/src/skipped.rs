//! Find the directives that F#'s lexer skips and ours doesn't.

use std::ops::Range;

use borzoi_cst::syntax::{NodeOrToken, SyntaxKind, SyntaxNode, SyntaxToken};

/// The first `#light`, `#indent` or `#line` that our lexer gives to the parser, or `# 5`,
/// which is another way to write `#line 5`. This is the range of its `#` and the word
/// after it. `root` is the syntax tree of the whole file.
///
/// F#'s lexer skips some of these, so F#'s parser never sees them, and our tree of the
/// file can be wrong. They are `#light`, `#light "on"` and `#indent "on"` if they share
/// their line, `#light "off"` and `#indent "off"`, and a `#line` whose number has a digit
/// that isn't an ASCII one. Our lexer skips any other line number, and a `#light` that has
/// its line to itself, as F#'s does, so those aren't among these.
///
/// The rule is broad on purpose. It looks only at what follows the `#`, so it finds more
/// than it has to. F# gives its own parser some of these directives, such as
/// `#light // comment`. And the name of a flexible type can look like a directive, as in
/// `#line` or `#ⅠStore`. We accept that the host refuses those files too. But the rule must
/// not miss a directive that F#'s lexer skips and ours doesn't.
pub fn skipped_directive(root: &SyntaxNode) -> Option<Range<usize>> {
    root.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|token| !token.kind().is_trivia() && token.text().starts_with('#'))
        .find_map(|hash| {
            let word = std::iter::successors(hash.next_token(), SyntaxToken::next_token)
                // The parser adds tokens with no text for the layout.
                .find(|token| token.kind() != SyntaxKind::WHITESPACE && !token.text().is_empty())?;
            let is_skipped = matches!(word.text(), "light" | "indent" | "line")
                || word.text().starts_with(char::is_numeric);
            is_skipped.then(|| hash.text_range().start().into()..word.text_range().end().into())
        })
}
