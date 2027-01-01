//! Which type extensions (`type T with member …`) the walk looks into, if `T`
//! isn't a type of the extension's own module.
//!
//! FCS goes through the heads of all of an extension's members before it looks at
//! any body (`TcMutRecDefns_Phase2A`). One error there and it has nothing for the
//! whole extension. The errors can't all be listed, so the forms that are right
//! are: [`is_plain`] reads every child of the extension's header and of its
//! members' heads, and one that it doesn't name is enough to leave the
//! extension alone.

use borzoi_cst::syntax::{
    AstNode, MemberDefn, NodeOrToken, SyntaxElement, SyntaxKind, SyntaxNode, TyparDecls, Type,
    TypeDefn,
};

use crate::def::id_text;
use crate::hash::HashSet;

/// Whether every child of `defn`'s header and of its members' heads is of a form
/// that FCS has no complaint about.
///
/// - The header is a dotted name, with distinct plain type parameters (`'a`) or
///   none.
/// - A member is `member x.Name`, `member _.Name` or `static member Name`, which
///   can be `inline` or have one access modifier.
/// - Its arguments are `()`, or names and `_`, each with at most one type. Only the
///   last of a member with one list of arguments can be optional.
/// - Its type, and an argument's, can be any.
pub(super) fn is_plain(defn: &TypeDefn) -> bool {
    children(defn.syntax()).all(|child| match child.kind() {
        SyntaxKind::TYPE_TOK => true,
        SyntaxKind::LONG_IDENT => has_only(&child, &[SyntaxKind::IDENT_TOK, SyntaxKind::DOT_TOK]),
        SyntaxKind::TYPAR_DECLS => node(&child)
            .and_then(TyparDecls::cast)
            .is_some_and(|typars| are_plain_typars(&typars)),
        SyntaxKind::OBJECT_MODEL_REPR => has_only(&child, &[SyntaxKind::WITH_TOK]),
        _ => node(&child)
            .filter(|member| {
                matches!(
                    MemberDefn::cast(member.clone()),
                    Some(MemberDefn::Member(_))
                )
            })
            .is_some_and(|member| is_plain_member(&member)),
    })
}

/// The children of `node` that say something: no trivia, and nothing that the
/// parser put in with no text.
fn children(node: &SyntaxNode) -> impl Iterator<Item = SyntaxElement> {
    node.children_with_tokens().filter(|child| {
        !child.kind().is_trivia()
            && (child.kind() != SyntaxKind::ERROR || !child.text_range().is_empty())
    })
}

fn node(element: &SyntaxElement) -> Option<SyntaxNode> {
    match element {
        NodeOrToken::Node(node) => Some(node.clone()),
        NodeOrToken::Token(_) => None,
    }
}

fn has_only(element: &SyntaxElement, kinds: &[SyntaxKind]) -> bool {
    node(element).is_some_and(|node| children(&node).all(|child| kinds.contains(&child.kind())))
}

/// Type parameters that are only names, no two the same.
fn are_plain_typars(typars: &TyparDecls) -> bool {
    let plain = children(typars.syntax()).all(|child| match child.kind() {
        SyntaxKind::LESS_TOK
        | SyntaxKind::GREATER_TOK
        | SyntaxKind::LPAREN_TOK
        | SyntaxKind::RPAREN_TOK
        | SyntaxKind::COMMA_TOK => true,
        SyntaxKind::TYPAR_DECL => has_only(&child, &[SyntaxKind::QUOTE_TOK, SyntaxKind::IDENT_TOK]),
        _ => false,
    });
    let mut names = HashSet::default();
    plain
        && typars.typars().all(|typar| {
            typar
                .ident()
                .is_some_and(|name| names.insert(id_text(&name).to_string()))
        })
}

fn is_plain_member(member: &SyntaxNode) -> bool {
    let mut is_static = false;
    children(member).all(|child| match child.kind() {
        SyntaxKind::STATIC_TOK => {
            is_static = true;
            true
        }
        SyntaxKind::MEMBER_TOK => true,
        SyntaxKind::BINDING => {
            node(&child).is_some_and(|binding| is_plain_binding(&binding, is_static))
        }
        _ => false,
    })
}

/// Whether what is before the `=` of a member is plain.
fn is_plain_binding(binding: &SyntaxNode, is_static: bool) -> bool {
    children(binding)
        .take_while(|child| child.kind() != SyntaxKind::EQUALS_TOK)
        .all(|child| match child.kind() {
            SyntaxKind::INLINE_TOK | SyntaxKind::ACCESS_TOK => true,
            SyntaxKind::LONG_IDENT_PAT => {
                node(&child).is_some_and(|head| is_plain_head(&head, is_static))
            }
            // `static member Name = …`
            SyntaxKind::NAMED_PAT => is_static && has_only(&child, &[SyntaxKind::IDENT_TOK]),
            SyntaxKind::BINDING_RETURN_INFO => is_one_type(&child),
            _ => false,
        })
}

/// Whether `annotation` is `: T`.
fn is_one_type(annotation: &SyntaxElement) -> bool {
    let Some(annotation) = node(annotation) else {
        return false;
    };
    let mut types = 0;
    children(&annotation).all(|child| match node(&child) {
        Some(ty) if Type::can_cast(ty.kind()) => {
            types += 1;
            types == 1
        }
        _ => child.kind() == SyntaxKind::COLON_TOK,
    })
}

/// A member's name and its arguments.
fn is_plain_head(head: &SyntaxNode, is_static: bool) -> bool {
    let (names, arguments): (Vec<SyntaxElement>, Vec<SyntaxElement>) =
        children(head).partition(|child| child.kind() == SyntaxKind::LONG_IDENT);
    let [name] = names.as_slice() else {
        return false;
    };
    let Some(name) = node(name) else {
        return false;
    };
    let parts: Vec<SyntaxElement> = children(&name).collect();
    let kinds: Vec<SyntaxKind> = parts.iter().map(|part| part.kind()).collect();
    let named = match kinds.as_slice() {
        [SyntaxKind::IDENT_TOK] => is_static,
        [
            SyntaxKind::IDENT_TOK | SyntaxKind::UNDERSCORE_TOK,
            SyntaxKind::DOT_TOK,
            SyntaxKind::IDENT_TOK,
        ] => !is_static,
        _ => false,
    };
    // A name in double backticks can be an active pattern's or an operator's.
    let quoted = parts
        .last()
        .and_then(|part| part.as_token())
        .is_some_and(|name| name.text().starts_with('`'));
    named
        && !quoted
        && arguments
            .iter()
            .all(|argument| is_plain_argument(argument, arguments.len() == 1))
}

/// One of a member's lists of arguments, or a name without parentheses.
fn is_plain_argument(argument: &SyntaxElement, only: bool) -> bool {
    if is_name(argument) {
        return true;
    }
    let Some(list) = node(argument).filter(|n| n.kind() == SyntaxKind::PAREN_PAT) else {
        return false;
    };
    children(&list).all(|child| match child.kind() {
        SyntaxKind::LPAREN_TOK | SyntaxKind::RPAREN_TOK => true,
        // `()`
        SyntaxKind::CONST_PAT => child.text_range().is_empty(),
        SyntaxKind::TUPLE_PAT => node(&child).is_some_and(|tuple| are_plain_parts(&tuple, only)),
        _ => is_plain_part(&child, only).is_some(),
    })
}

/// The parts of `(a, b: int, ?c)`.
fn are_plain_parts(tuple: &SyntaxNode, optional_allowed: bool) -> bool {
    let mut seen_optional = false;
    children(tuple).all(|child| {
        if child.kind() == SyntaxKind::COMMA_TOK {
            return true;
        }
        match is_plain_part(&child, optional_allowed) {
            Some(optional) => {
                let in_order = optional || !seen_optional;
                seen_optional |= optional;
                in_order
            }
            None => false,
        }
    })
}

/// Whether one argument is plain, and then whether it is optional.
fn is_plain_part(part: &SyntaxElement, optional_allowed: bool) -> Option<bool> {
    let name = |element: &SyntaxElement| {
        let optional = element.kind() == SyntaxKind::OPTIONAL_VAL_PAT
            && has_only(element, &[SyntaxKind::QMARK_TOK, SyntaxKind::IDENT_TOK]);
        (is_name(element) || optional && optional_allowed).then_some(optional)
    };
    if part.kind() != SyntaxKind::TYPED_PAT {
        return name(part);
    }
    let parts: Vec<SyntaxElement> = children(&node(part)?).collect();
    match parts.as_slice() {
        [argument, colon, ty]
            if colon.kind() == SyntaxKind::COLON_TOK && Type::can_cast(ty.kind()) =>
        {
            name(argument)
        }
        _ => None,
    }
}

/// `x` or `_`.
fn is_name(pattern: &SyntaxElement) -> bool {
    match pattern.kind() {
        SyntaxKind::NAMED_PAT => has_only(pattern, &[SyntaxKind::IDENT_TOK]),
        SyntaxKind::WILDCARD_PAT => has_only(pattern, &[SyntaxKind::UNDERSCORE_TOK]),
        _ => false,
    }
}
