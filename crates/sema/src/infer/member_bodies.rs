//! The walk over the bodies of a type's members.
//!
//! F# checks a type's members together, after everything else in the type and
//! before the declarations after it. We check each on its own, and publish only
//! what is inside its body. So a use of anything else in the type gets no type:
//! its constructor's parameters, its `let`s, its other members, and `this`.
//! [`Gen::value_use`] treats each of those as a name whose type F# may know and
//! we don't.

use super::*;
use crate::FcsRange as _;
use borzoi_cst::syntax::TyparDecls;

impl<'a> Gen<'a> {
    /// Type the bodies of the members of `defn`, a type definition, that
    /// [`Self::member_body`] reads, if `defn` [declares members that F#
    /// checks](FileFacts::declares_checked_members).
    ///
    /// We read none if the type has type parameters, if F# may reject it
    /// ([`FileFacts::project_type_paths`]), if it stands in a recursive module, or
    /// if the parser recovered before its end.
    pub(super) fn type_member_bodies(&mut self, defn: &TypeDefn) {
        let name = defn.long_id().and_then(|li| li.idents().last());
        let is_read = name
            .and_then(|name| self.facts.def_at(name.fcs_range()))
            .is_some_and(|def| self.facts.project_types.contains_key(&def));
        if !is_read
            || !self.facts.declares_checked_members(defn)
            || defn.typar_decls().is_some()
            || self.facts.in_recursive_container(defn.syntax())
            || !self.facts.resolved.recovery().clean_through(defn.syntax())
        {
            return;
        }
        let of_its_own = match defn.repr() {
            Some(TypeDefnRepr::ObjectModel(om)) => om.members().collect(),
            _ => Vec::new(),
        };
        for member in of_its_own.into_iter().chain(defn.members()) {
            if self.solver.table.over_budget().is_some() {
                return;
            }
            if let MemberDefn::Member(member) = member {
                self.member_body(&member);
            }
        }
    }

    /// Type the parameters of `member`, if it declares no type variables and every
    /// parameter has a written type ([`has_written_type`]). Type its body too, if
    /// the type of the result makes no difference to anything inside it
    /// ([`FileFacts::is_always_checked`]), because we don't know that type. An
    /// earlier member may have used this one, and so have fixed it:
    ///
    /// ```fsharp
    /// member this.M() : int = this.Other
    /// member this.Other = "other"        // F# expects an `int` here
    /// ```
    ///
    /// We read only a `member` and a `static member` with a [plain
    /// name](has_plain_name). So not a constructor, nor an `override` or a
    /// `default`, whose slot may decide the types of its parameters.
    fn member_body(&mut self, member: &MemberMethod) {
        let reads = [MemberLeading::Member, MemberLeading::StaticMember];
        let Some(binding) = member.binding() else {
            return;
        };
        let (Some(Pat::LongIdent(head)), Some(body)) = (binding.pat(), binding.expr()) else {
            return;
        };
        if !reads.contains(&member.leading_keyword())
            || !has_plain_name(&head, member.is_static())
            || head.typar_decls().is_some()
            || head.name_pat_pairs().is_some()
            || !head.args().all(|arg| has_written_type(&arg))
        {
            return;
        }
        let mut scope = self.enter_scope();
        self.param_vars(&mut scope, &head, AnnotationCx::Plain);
        if !self.facts.is_always_checked(&body) {
            scope.mark_incomplete(Incomplete::MemberBody);
            self.close_scope(scope, Census::Record);
            return;
        }
        // F# may know more than we do about the type of the result.
        let _ = self.infer_expr(&mut scope, &body, Expected::Unknown).var();
        self.solve(&mut scope);
        self.close_scope(scope, Census::Record);
    }
}

impl FileFacts<'_> {
    /// Whether `defn` is a class, a struct, a record or a union, so that F# checks
    /// the bodies of its members. It checks none in an interface.
    ///
    /// A type that doesn't say what it is isn't an interface if it has a member with
    /// a body (`InferTyconKind` in `CheckDeclarations.fs`), and those are all that we
    /// read. So only `interface … end` and [`InterfaceAttribute`] make one.
    ///
    /// [`InterfaceAttribute`]: AssemblyEnv::is_interface_attribute
    fn declares_checked_members(&self, defn: &TypeDefn) -> bool {
        let is_one_of_these = match defn.repr() {
            Some(TypeDefnRepr::Record(_) | TypeDefnRepr::Union(_)) => true,
            Some(TypeDefnRepr::ObjectModel(om)) => !om.is_augmentation() && !om.is_interface(),
            _ => false,
        };
        let env = self.env;
        is_one_of_these && !self.attribute_may_be(defn.syntax(), |h| env.is_interface_attribute(h))
    }

    /// Whether F# checks everything inside `body` in the same way, whatever type
    /// it expects of it. If not, we publish only the types of the member's
    /// parameters.
    ///
    /// F# may know the type of the result before it checks the body: from what is
    /// written, or from an earlier member that used this one. If a lambda, a
    /// tuple, a union case, an `if` without an `else` or a `while` can't have that
    /// type, F# skips what is inside (#2081). And if no overload of a method
    /// returns it, F# may name another one than we do (#2230).
    ///
    /// So this allows only the forms in which none of that can happen. It looks
    /// at every expression in `body`, because a call such as `id (fun x -> …)`
    /// hands the expected type on to its argument.
    fn is_always_checked(&self, body: &Expr) -> bool {
        let mut inside = body.syntax().descendants_of::<Expr>();
        inside.all(|e| match &e {
            Expr::Const(_) | Expr::Ident(_) | Expr::LongIdent(_) | Expr::DotGet(_) => true,
            Expr::Paren(_) | Expr::Sequential(_) | Expr::Match(_) => true,
            Expr::IfThenElse(e) => e.has_else(),
            // F# may reject any other pattern, and then skips what follows.
            Expr::LetOrUse(e) => {
                let is_plain = !e.is_rec() && !e.is_use() && !e.is_bang();
                let binds_a_name = |b: Binding| {
                    matches!(b.pat(), Some(Pat::Named(_)))
                        && !b.is_inline()
                        && b.return_type().is_none()
                };
                is_plain && e.bindings().all(binds_a_name)
            }
            Expr::App(app) => app.is_infix() || self.is_plain_function(app.func()),
            _ => false,
        })
    }

    /// Whether `callee`, applied to something, is the name of a value: of this
    /// file, of an earlier one that gave its type, or of a library's module. A
    /// union case, an exception, a type or a member isn't.
    fn is_plain_function(&self, callee: Option<Expr>) -> bool {
        let name = match callee.and_then(unparenthesize) {
            // Curried arguments, or the left side of an operator.
            Some(Expr::App(_)) => return true,
            Some(Expr::Ident(name)) => name.ident(),
            _ => None,
        };
        let at = name.map(|name| name.fcs_range());
        match at.and_then(|at| self.resolved.resolution_at(at)) {
            Some(Resolution::Member { .. }) => true,
            Some(Resolution::Item(id)) if !self.resolved.owns_item(id) => {
                self.preceding.get(id).is_ok()
            }
            Some(res) => self.resolved.resolved_def(res).is_some_and(|def| {
                matches!(
                    def.kind,
                    DefKind::Value { .. } | DefKind::Parameter | DefKind::PatternLocal
                )
            }),
            None => false,
        }
    }
}

/// Whether every name that the parameter `p` binds has a type written beside it:
/// `()`, `(x: T)`, or a tuple of those. A type that we can't read ends the
/// binding's faithful prefix, as it does in a function.
fn has_written_type(p: &Pat) -> bool {
    match p {
        Pat::Paren(paren) => paren.inner().is_some_and(|inner| has_written_type(&inner)),
        Pat::Tuple(t) => !t.is_struct() && t.elements().all(|el| has_written_type(&el)),
        Pat::Typed(t) => matches!(t.pat(), Some(Pat::Named(_) | Pat::Wildcard(_))),
        Pat::Const(c) => c.syntax().text().is_empty(),
        _ => false,
    }
}

/// Whether the member with the pattern `head` has the name of an instance's
/// member, `this.M`, or of a static one, `M` or `(+)`. F# checks no member with
/// more parts or fewer. This leaves out active patterns, whose names stand beside
/// the other parts of the name.
fn has_plain_name(head: &LongIdentPat, is_static: bool) -> bool {
    let is_known =
        |kind| LongIdent::can_cast(kind) || TyparDecls::can_cast(kind) || Pat::can_cast(kind);
    if !head.syntax().children().all(|part| is_known(part.kind())) {
        return false;
    }
    let Some(name) = head.head() else {
        return false;
    };
    let parts: Option<Vec<SyntaxToken>> = name
        .syntax()
        .children_with_tokens()
        .filter(|part| !part.kind().is_trivia() && part.kind() != SyntaxKind::DOT_TOK)
        .map(|part| part.into_token())
        .collect();
    let is_name = |part: &SyntaxToken| part.kind() == SyntaxKind::IDENT_TOK && part.text() != "_";
    match parts.as_deref() {
        Some([name]) => is_static && is_name(name),
        Some([this, name]) => !is_static && (this.text() == "_" || is_name(this)) && is_name(name),
        Some([open, name, close]) => {
            let in_parentheses =
                open.kind() == SyntaxKind::LPAREN_TOK && close.kind() == SyntaxKind::RPAREN_TOK;
            is_static && in_parentheses && is_name(name)
        }
        _ => false,
    }
}
