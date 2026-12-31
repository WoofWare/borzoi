//! Predicates over syntax that more than one part of the walk reads.

use super::*;

/// Whether FCS binds function parameter `p` directly, without elaborating it
/// through a `match` — `SimplePatsOfPat` in `SyntaxTreeOps.fs`: `()`, a
/// (parenthesised) reference tuple of simple elements, or one simple element.
pub(super) fn is_simple_param(p: &Pat) -> bool {
    match p {
        Pat::Tuple(t) if !t.is_struct() => t.elements().all(|el| is_simple_param_element(&el)),
        Pat::Paren(paren) => match paren.inner() {
            Some(Pat::Tuple(t)) if !t.is_struct() => {
                t.elements().all(|el| is_simple_param_element(&el))
            }
            Some(Pat::Const(c)) if c.syntax().text().is_empty() => true,
            _ => is_simple_param_element(p),
        },
        Pat::Const(c) if c.syntax().text().is_empty() => true,
        _ => is_simple_param_element(p),
    }
}

/// One element of a simple parameter — `SimplePatOfPat` without a match: a
/// name, `?name`, `_`, or one of those under parentheses, an annotation or
/// attributes.
fn is_simple_param_element(p: &Pat) -> bool {
    match p {
        Pat::Named(_) | Pat::OptionalVal(_) | Pat::Wildcard(_) => true,
        Pat::Typed(t) => t.pat().is_some_and(|inner| is_simple_param_element(&inner)),
        Pat::Attrib(a) => a.pat().is_some_and(|inner| is_simple_param_element(&inner)),
        Pat::Paren(paren) => paren
            .inner()
            .is_some_and(|inner| is_simple_param_element(&inner)),
        _ => false,
    }
}

/// Whether we know that F# goes on after it has checked the pattern `p`, to the
/// body of the lambda, function or `let` that `p` belongs to. This assumes that
/// nothing has fixed the type that `p` is checked against.
///
/// F# drops the whole lambda, function or `let` if it finds certain mistakes in
/// the pattern: a type test, or parts that must have the same type and don't,
/// as in `[ (x: int); (y: string) ]` or `(x: int) as (y: string)`. After other
/// mistakes it goes on. So we accept only patterns whose parts can't disagree.
/// Those are names, and patterns made of names. In a tuple or a union case each
/// part has a type of its own, so there each part only has to be acceptable by
/// itself.
pub(super) fn is_checked_past(p: &Pat) -> bool {
    match p {
        // F# goes on after `(())`, but keeps no type for the body that follows.
        Pat::Paren(p) if is_unit_in_parens(p) => false,
        Pat::Paren(p) => p.inner().is_some_and(|p| is_checked_past(&p)),
        Pat::Attrib(a) => a.pat().is_some_and(|p| is_checked_past(&p)),
        Pat::Tuple(t) => t.elements().all(|p| is_checked_past(&p)),
        Pat::LongIdent(case) => case.args().all(|p| is_checked_past(&p)),
        Pat::Typed(t) => t.pat().is_some_and(|p| match unparenthesized(p) {
            Some(Pat::Tuple(t)) => t.elements().all(|p| is_bare(&p)),
            p => p.is_some_and(|p| is_bare(&p)),
        }),
        Pat::As(a) => {
            a.lhs().is_some_and(|p| is_checked_past(&p)) && a.rhs().is_some_and(|p| is_bare(&p))
        }
        Pat::ListCons(c) => [c.lhs(), c.rhs()]
            .into_iter()
            .all(|p| p.is_some_and(|p| is_bare(&p))),
        Pat::ArrayOrList(l) => l.elements().all(|p| is_bare(&p)),
        Pat::Record(r) => r
            .fields()
            .all(|field| field.pat().is_some_and(|p| is_bare(&p))),
        Pat::Null(_) => true,
        // F# rejects every byte string in a pattern.
        Pat::Const(c) => !c.literal().is_some_and(|t| t.text().ends_with("\"B")),
        _ => is_bare(p),
    }
}

/// [`is_checked_past`] for a pattern of a `match`. Here the matched expression
/// may already have fixed the type that `p` is checked against. So F# also drops
/// the `match` if `p` is annotated with another type, or is a list, an array or
/// a record and the matched value isn't. We don't compare those types.
pub(super) fn is_checked_past_in_match(p: &Pat) -> bool {
    match p {
        Pat::Paren(p) => p.inner().is_some_and(|p| is_checked_past_in_match(&p)),
        Pat::Tuple(t) => t.elements().all(|p| is_checked_past_in_match(&p)),
        Pat::LongIdent(case) => case.args().all(|p| is_checked_past_in_match(&p)),
        Pat::Or(or) => [or.lhs(), or.rhs()]
            .into_iter()
            .all(|p| p.is_some_and(|p| is_checked_past_in_match(&p))),
        Pat::Typed(_) | Pat::Attrib(_) | Pat::ArrayOrList(_) | Pat::Record(_) => false,
        p => is_checked_past(p),
    }
}

/// Whether we know that F# goes on after the pattern of `binding`
/// ([`is_checked_past`]). If `binding` is a function, this asks about each of
/// its parameters.
pub(super) fn head_is_checked_past(binding: &Binding) -> bool {
    match binding.pat() {
        // F# rejects a function or a value with a qualified name.
        Some(Pat::LongIdent(head)) => {
            !has_qualified_name(&head) && head.args().all(|arg| is_checked_past(&arg))
        }
        Some(pat) => is_checked_past(&pat),
        None => true,
    }
}

/// Whether the name that `head` binds is qualified, as in `let M.x = 1`.
pub(super) fn has_qualified_name(head: &LongIdentPat) -> bool {
    let name = head.head();
    name.is_some_and(|name| name.idents().nth(1).is_some())
}

/// Whether `p` is a function's head, or a name or `_` that may be annotated.
pub(super) fn binds_one_name(p: &Pat) -> bool {
    match unparenthesized(p.clone()) {
        Some(Pat::Typed(t)) => t.pat().is_some_and(|p| is_bare(&p)),
        Some(Pat::LongIdent(_)) => true,
        Some(p) => is_bare(&p),
        None => true,
    }
}

/// Whether `p` is `()` with at least one more pair of parentheses around it.
fn is_unit_in_parens(p: &ParenPat) -> bool {
    matches!(p.inner(), Some(Pat::Paren(_)))
        && matches!(
            unparenthesized(Pat::Paren(p.clone())),
            Some(Pat::Const(c)) if c.syntax().text().is_empty()
        )
}

/// Whether `p` is a name or `_`, which fits any type.
fn is_bare(p: &Pat) -> bool {
    matches!(
        unparenthesized(p.clone()),
        Some(Pat::Named(_) | Pat::OptionalVal(_) | Pat::Wildcard(_))
    )
}

/// `p` without the parentheses around it.
fn unparenthesized(mut p: Pat) -> Option<Pat> {
    while let Pat::Paren(paren) = p {
        p = paren.inner()?;
    }
    Some(p)
}

/// Whether the named patterns anywhere in `pats` bind some name twice.
pub(super) fn binds_a_name_twice(pats: &[Pat]) -> bool {
    let mut seen = HashSet::default();
    pats.iter()
        .flat_map(|p| p.syntax().descendants_of::<NamedPat>())
        .filter_map(|n| n.ident())
        .any(|tok| !seen.insert(ident_text(&tok)))
}

pub(super) fn ident_text(tok: &SyntaxToken) -> String {
    let text = tok.text();
    text.strip_prefix("``")
        .and_then(|t| t.strip_suffix("``"))
        .unwrap_or(text)
        .to_string()
}

/// Whether an expression is a **unit** literal `()` — a `CONST_EXPR` whose first
/// token is [`SyntaxKind::LPAREN_TOK`], the multi-token `SynConst.Unit` shape
/// (its [`ConstExpr::literal`](borzoi_cst::syntax::ConstExpr::literal) returns
/// the `(` token, not `None`). Its node spans both parentheses, as FCS's does. A
/// unit method-call argument `s.M()` has no parameters to poison, so
/// [`Gen::infer_method_call`] takes it as zero arguments without walking it.
pub(super) fn is_unit_literal(e: &Expr) -> bool {
    matches!(e, Expr::Const(c) if c.literal().map(|t| t.kind()) == Some(SyntaxKind::LPAREN_TOK))
}

/// Peel transparent parentheses, returning the innermost non-[`Expr::Paren`]
/// expression — or `None` if a `Paren` wraps a recovery hole (no inner
/// expression).
pub(super) fn unparenthesize(e: Expr) -> Option<Expr> {
    let mut cur = e;
    while let Expr::Paren(p) = cur {
        cur = p.inner()?;
    }
    Some(cur)
}

/// Whether `file` has no `module` or `namespace` header: its one fragment is
/// the implicit module FCS names after the file.
pub(super) fn is_headerless(file: &ImplFile) -> bool {
    matches!(
        &file.modules().collect::<Vec<_>>()[..],
        [only] if only.kind() == ModuleOrNamespaceKind::Anon
    )
}
