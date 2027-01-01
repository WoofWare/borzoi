//! Find the `///` comment that F# attaches to a declaration.
//!
//! F#'s lexer keeps the `///` lines that it has read since the last token. When it
//! reads the next token, it files them under that token's position. Each rule of the
//! grammar for a declaration then looks up one position, usually that of the
//! declaration's first token. So a comment belongs to a declaration if no other
//! token is between them. Blank lines, ordinary comments and the directives that the
//! lexer skips may be.
//!
//! F#'s lexer skips a few directives that ours doesn't, such as a `#light` after other
//! code on its line, so the answer can be wrong in a file with one.
//! `borzoi_generator::skipped_directive` finds them.
//!
//! The position that F# files a comment under has 22 bits for the column. So if a line
//! is longer than 4,194,303 columns, F# can attach one comment to two declarations on
//! it, and the answer here can be wrong for the second. The host of a generator refuses
//! a file with such a line.
//!
//! Finding a comment takes time in proportion to what is between the declaration and
//! the token before it. A token starts few declarations, so finding every comment of a
//! file takes time in proportion to the file.
//!
//! ```
//! use borzoi_cst::doc_comment::{of_declaration, text};
//! use borzoi_cst::parser::parse;
//! use borzoi_cst::syntax::SyntaxKind;
//!
//! let parse = parse("/// The answer.\n/// It is 42.\n\nlet answer = 42\n");
//! let binding = parse.root.descendants().find(|n| n.kind() == SyntaxKind::BINDING);
//! let lines = of_declaration(&binding.unwrap());
//! assert_eq!(text(&lines).as_deref(), Some("The answer.\nIt is 42."));
//! ```

use crate::lexer::block_comment_holds_parenthesised_star;
use crate::syntax::{NodeOrToken, SyntaxKind, SyntaxNode, SyntaxToken};

/// What is after the `///` of a doc comment's line, or `None` if `comment` is an
/// ordinary comment. `////` starts an ordinary one.
fn line_text(comment: &str) -> Option<&str> {
    let rest = comment.strip_prefix("///")?;
    (!rest.starts_with('/')).then_some(rest)
}

/// The text of the comment whose lines are `lines`, or `None` if there are none.
///
/// The lines are separated by `\n`. Each is without its `///`, and without one
/// space after that if it has one.
pub fn text(lines: &[SyntaxToken]) -> Option<String> {
    let line = |token: &SyntaxToken| {
        let line = line_text(token.text()).expect("a line of a doc comment");
        line.strip_prefix(' ').unwrap_or(line).to_owned()
    };
    (!lines.is_empty()).then(|| lines.iter().map(line).collect::<Vec<_>>().join("\n"))
}

/// The lines of the doc comment that F# attaches to the declaration `node`, in
/// order: each is a [`SyntaxKind::LINE_COMMENT`]. They are empty if there is no
/// comment, or if F# gives a node of this kind none.
///
/// A file whose parse has an error may be read differently by F#, so the answer
/// is only F#'s if there is none.
///
/// These nodes are the ones that can have a comment, and F#'s names for them:
///
/// - a module, whether it is the whole file or nested (`SynModuleOrNamespace`,
///   `SynComponentInfo`), but not a namespace;
/// - a type and an exception (`SynComponentInfo`, `SynExceptionDefnRepr`);
/// - a `BINDING`, which is a `let` or `use`, or what a `MEMBER_DEFN` contains, and
///   an `extern` (`SynBinding`), but not a `let!`, `use!` or `and!`;
/// - a property with accessors, and a `member val` (`SynBinding`,
///   `SynMemberDefn.AutoProperty`);
/// - a `VAL_SIG`, which is what an abstract slot, a `val` in a signature file and a
///   member in one contain (`SynValSig`);
/// - a type's primary constructor (`SynMemberDefn.ImplicitCtor`);
/// - a field of a record, class or union case (`SynField`);
/// - a case of a union or an enum (`SynUnionCase`, `SynEnumCase`).
pub fn of_declaration(node: &SyntaxNode) -> Vec<SyntaxToken> {
    places(node)
        .iter()
        .map(before)
        .find(|lines| !lines.is_empty())
        .unwrap_or_default()
}

/// The tokens that F# looks for the comment of the declaration `node` before, in the
/// order that it looks: none if F# gives a node of this kind no comment, two for a
/// declaration that `and` introduces, and otherwise one.
///
/// Those two are `and` and the token after it. F# uses the comment before the second
/// if there is none before the first.
fn places(node: &SyntaxNode) -> Vec<SyntaxToken> {
    use SyntaxKind as K;
    let at = |token: Option<SyntaxToken>| Vec::from_iter(token);
    match node.kind() {
        // F# gives a namespace none, and a module that the file doesn't name has
        // nowhere to put one.
        K::MODULE_OR_NAMESPACE => at(first_token(node).filter(|_| has_token(node, K::MODULE_TOK))),
        K::NESTED_MODULE_DECL
        | K::EXCEPTION_DEFN
        | K::EXTERN_DECL
        | K::AUTO_PROPERTY
        | K::GET_SET_MEMBER
        | K::IMPLICIT_CTOR
        | K::RECORD_FIELD_DECL
        | K::VAL_FIELD
        | K::UNION_CASE_FIELD => at(first_token(node)),
        K::TYPE_DEFN => match first_token(node) {
            Some(and) if and.kind() == K::AND_TOK => [Some(and.clone()), next_token(&and)]
                .into_iter()
                .flatten()
                .collect(),
            first => at(first),
        },
        K::BINDING => match (previous_element(node), node.parent()) {
            (Some(NodeOrToken::Token(t)), _) if t.kind() == K::AND_TOK => {
                [Some(t), first_token(node)].into_iter().flatten().collect()
            }
            // `let!`, `use!` and `and!`.
            (Some(NodeOrToken::Token(t)), _)
                if matches!(t.kind(), K::BINDER_TOK | K::AND_BANG_TOK) =>
            {
                Vec::new()
            }
            (_, Some(parent))
                if matches!(
                    parent.kind(),
                    K::LET_DECL | K::LET_OR_USE_EXPR | K::MEMBER_LET_BINDINGS | K::MEMBER_DEFN
                ) =>
            {
                at(first_token(&parent))
            }
            // The first field of `{ new R with x = 1 and y = 2 }`.
            _ => Vec::new(),
        },
        K::VAL_SIG => at(node.parent().as_ref().and_then(first_token)),
        K::UNION_CASE | K::ENUM_CASE => match node.parent() {
            // F# gives the comment to the exception, and not to its case.
            Some(parent) if parent.kind() == K::EXCEPTION_DEFN => Vec::new(),
            _ => match previous_element(node) {
                Some(NodeOrToken::Token(bar)) if bar.kind() == K::BAR_TOK => vec![bar],
                _ => at(first_token(node)),
            },
        },
        _ => Vec::new(),
    }
}

/// The lines of the doc comment that F#'s lexer files under `token`'s position, in
/// order.
///
/// These are the `///` lines since the last token, but if there is an ordinary
/// comment in the middle of them, then only the lines after it.
fn before(token: &SyntaxToken) -> Vec<SyntaxToken> {
    let mut lines = Vec::new();
    // What is after `previous` in the file.
    let mut next = token.clone();
    while let Some(previous) = next.prev_token() {
        match previous.kind() {
            SyntaxKind::LINE_COMMENT if line_text(previous.text()).is_some() => {
                // F# ends a line of a doc comment at `\n` or `\r\n`. At a carriage
                // return alone, it forgets the line.
                if next.text() != "\r" {
                    lines.push(previous.clone());
                }
            }
            SyntaxKind::LINE_COMMENT if !lines.is_empty() => break,
            SyntaxKind::BLOCK_COMMENT => {
                // F# takes `(*)` in a comment for a token, which takes the lines
                // before it.
                if !lines.is_empty() || block_comment_holds_parenthesised_star(previous.text()) {
                    break;
                }
            }
            _ if is_real(&previous) => break,
            _ => {}
        }
        next = previous;
    }
    lines.reverse();
    lines
}

/// Whether F#'s parser is given this token. It isn't given trivia, nor the tokens
/// with no text that our tree has for the layout.
fn is_real(token: &SyntaxToken) -> bool {
    !token.kind().is_trivia() && !token.text().is_empty()
}

fn has_token(node: &SyntaxNode, kind: SyntaxKind) -> bool {
    node.children_with_tokens()
        .any(|child| child.kind() == kind)
}

fn first_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(is_real)
}

fn next_token(token: &SyntaxToken) -> Option<SyntaxToken> {
    std::iter::successors(token.next_token(), SyntaxToken::next_token).find(is_real)
}

/// What is before `node` in its parent, other than trivia and the tokens with no
/// text.
fn previous_element(node: &SyntaxNode) -> Option<NodeOrToken<SyntaxNode, SyntaxToken>> {
    std::iter::successors(node.prev_sibling_or_token(), |e| e.prev_sibling_or_token()).find(|e| {
        match e {
            NodeOrToken::Token(t) => is_real(t),
            NodeOrToken::Node(n) => first_token(n).is_some(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::line_text;

    /// A line of a doc comment starts with exactly three slashes.
    #[test]
    fn a_line_starts_with_three_slashes() {
        let mut comments = vec![String::new()];
        for start in 0..1365 {
            for c in ['/', ' ', 'a', '<'] {
                comments.push(format!("{}{c}", comments[start]));
            }
        }
        assert_eq!(comments.last().map(|longest| longest.len()), Some(6));
        for comment in comments {
            let slashes = comment.bytes().take_while(|&b| b == b'/').count();
            let expected = (slashes == 3).then(|| &comment[3..]);
            assert_eq!(line_text(&comment), expected, "{comment:?}");
        }
        assert_eq!(line_text("#!/usr/bin/env"), None);
    }
}
