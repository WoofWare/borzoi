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
        Pat::Paren(_) => match peel(p.clone()) {
            // This is `()` with more parentheses around it. F# goes on after
            // `(())`, but keeps no type for the body that follows.
            (Some(Pat::Const(c)), 2..) if c.syntax().text().is_empty() => false,
            (inner, _) => inner.is_some_and(|p| is_checked_past(&p)),
        },
        Pat::Attrib(a) => a.pat().is_some_and(|p| is_checked_past(&p)),
        Pat::Tuple(t) => t.elements().all(|p| is_checked_past(&p)),
        Pat::LongIdent(case) => {
            let named = case.name_pat_pairs();
            let mut named = named.iter().flat_map(|fields| fields.pairs());
            case.args().all(|p| is_checked_past(&p))
                && named.all(|field| field.pat().is_some_and(|p| is_checked_past(&p)))
        }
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
        Pat::Null(_) | Pat::Const(_) => true,
        _ => is_bare(p),
    }
}

/// Whether we know that F# goes on after the pattern of `binding`
/// ([`is_checked_past`]). If `binding` is a function, this asks about each of
/// its parameters.
pub(super) fn head_is_checked_past(binding: &Binding) -> bool {
    match binding.pat() {
        // F# rejects a function or a value with a qualified name.
        Some(Pat::LongIdent(head)) if is_function(&head) => {
            !has_qualified_name(&head) && head.args().all(|arg| is_checked_past(&arg))
        }
        Some(pat) => is_checked_past(&pat),
        None => true,
    }
}

/// [`head_is_checked_past`] for a `let` in an expression.
///
/// F# rejects more of these than of a module's, and then skips what follows. It
/// allows no type variables (`let f<'a> x = …`), and no `inline` before a pattern
/// that isn't a name. So we trust a pattern only if it has no modifier but
/// `mutable`. F# goes on after a name or a function whatever modifiers it has:
/// `inline`, `mutable`, `private` and `internal`, and attributes. A [`Binding`]
/// can have no others. We don't trust a `let` that gives the name of an active
/// pattern to a value, or to a part of one, or that defines one as a function. F#
/// skips what follows if that has the wrong type.
pub(super) fn local_is_checked_past(binding: &Binding) -> bool {
    let is_plain =
        !binding.is_inline() && binding.access().is_none() && binding.attributes().next().is_none();
    let is_trusted = match binding.pat() {
        Some(Pat::LongIdent(head)) if is_function(&head) => {
            head.typar_decls().is_none() && head.active_pat_name().is_none()
        }
        Some(p) => match unparenthesized(p) {
            Some(Pat::Named(name)) => name.active_pat_name().is_none(),
            Some(p) => is_plain && !names_an_active_pattern(&p),
            None => is_plain,
        },
        None => true,
    };
    is_trusted && head_is_checked_past(binding)
}

/// Whether `p`, or any pattern in it, is the name of an active pattern.
fn names_an_active_pattern(p: &Pat) -> bool {
    let mut names = p.syntax().descendants_of::<NamedPat>();
    names.any(|name| name.active_pat_name().is_some())
}

/// Whether `head`, which isn't in parentheses, is the name of a function or a
/// value with its parameters. If fields follow it by name, as in `let A (x = y) =
/// …`, it is a union case.
fn is_function(head: &LongIdentPat) -> bool {
    head.name_pat_pairs().is_none()
}

/// Whether the name that `head` binds is qualified, as in `let M.x = 1`.
fn has_qualified_name(head: &LongIdentPat) -> bool {
    let name = head.head();
    name.is_some_and(|name| name.idents().nth(1).is_some())
}

/// Whether `p` is a name or `_`, which fits any type. A name with a `?` is not
/// one: F# allows it only in a member's parameters, and checks that those come
/// last.
fn is_bare(p: &Pat) -> bool {
    matches!(
        unparenthesized(p.clone()),
        Some(Pat::Named(_) | Pat::Wildcard(_))
    )
}

/// `p` without the parentheses around it.
pub(super) fn unparenthesized(p: Pat) -> Option<Pat> {
    peel(p).0
}

/// `p` without the parentheses around it, and how many pairs there were. The
/// pattern `()` is a pair around an empty constant.
fn peel(mut p: Pat) -> (Option<Pat>, usize) {
    let mut pairs = 0;
    while let Pat::Paren(paren) = p {
        pairs += 1;
        match paren.inner() {
            Some(inner) => p = inner,
            None => return (None, pairs),
        }
    }
    (Some(p), pairs)
}

/// The names in `p` that no annotation stands around, so that their types depend
/// on the value that `p` is bound to. F# gives a name the type of its annotation
/// whatever the value is. An annotation with a `_` or a type variable in it may
/// leave some of the type open.
pub(super) fn names_typed_by_the_value(p: &Pat) -> Vec<NamedPat> {
    let mut annotated_to = TextSize::new(0);
    let mut names = Vec::new();
    for node in p.syntax().descendants() {
        if node.text_range().start() < annotated_to {
            continue;
        }
        if let Some(typed) = TypedPat::cast(node.clone()) {
            if typed.ty().is_some_and(|ty| is_whole_type(&ty)) {
                annotated_to = node.text_range().end();
            }
        } else if let Some(name) = NamedPat::cast(node) {
            names.push(name);
        }
    }
    names
}

/// Whether the annotation `ty` says all of the type: it has no `_` and no type
/// variable.
pub(super) fn is_whole_type(ty: &Type) -> bool {
    let open = |kind| matches!(kind, SyntaxKind::ANON_TYPE | SyntaxKind::VAR_TYPE);
    ty.syntax().descendants_where(open).next().is_none()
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
