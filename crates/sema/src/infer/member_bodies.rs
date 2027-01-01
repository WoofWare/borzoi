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

impl<'a> Gen<'a> {
    /// Type the bodies of the members of `defn`, a type definition, that
    /// [`Self::member_body`] reads.
    ///
    /// We read none if the type has type parameters, if it is an augmentation or
    /// a type that F# may reject ([`FileFacts::project_type_paths`]), if it
    /// stands in a recursive module, or if the parser recovered before its end.
    pub(super) fn type_member_bodies(&mut self, defn: &TypeDefn) {
        let name = defn.long_id().and_then(|li| li.idents().last());
        let is_read = name
            .and_then(|name| self.facts.def_at(name.fcs_range()))
            .is_some_and(|def| self.facts.project_types.contains_key(&def));
        if !is_read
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

    /// Type the parameters and the body of `member`, if it declares no type
    /// variables and every parameter has a written type ([`has_written_type`]).
    ///
    /// F# may know the type of the result before it checks the body: from what is
    /// written, or from an earlier member that used this one:
    ///
    /// ```fsharp
    /// member this.M() : int = this.Other
    /// member this.Other = "other"        // F# expects an `int` here
    /// ```
    ///
    /// We don't know that type. So we infer the body against an unknown one, and a
    /// cautious inference publishes nothing from code that F# skips if it doesn't
    /// fit ([`Self::inside`]), and no overload that F# may not choose
    /// ([`Self::may_expect_another_type`]).
    ///
    /// We don't read constructors, nor an `override` or a `default`, whose slot
    /// may decide the types of its parameters.
    fn member_body(&mut self, member: &MemberMethod) {
        let reads = [MemberLeading::Member, MemberLeading::StaticMember];
        let Some(binding) = member.binding() else {
            return;
        };
        let (Some(Pat::LongIdent(head)), Some(body)) = (binding.pat(), binding.expr()) else {
            return;
        };
        if !reads.contains(&member.leading_keyword())
            || head.typar_decls().is_some()
            || head.name_pat_pairs().is_some()
            || !head.args().all(|arg| has_written_type(&arg))
        {
            return;
        }
        let mut scope = self.enter_scope();
        self.param_vars(&mut scope, &head, AnnotationCx::Plain);
        scope.may_have_a_known_result = true;
        let _ = self.infer_expr(&mut scope, &body, Expected::Unknown).var();
        self.solve(&mut scope);
        self.close_scope(scope, Census::Record);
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
