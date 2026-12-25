//! Whether FCS checks what is inside a form ([`Gen::inside`]).

use super::*;

/// Whether FCS checks what is inside a form where the walk meets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Inside {
    /// It does, or the form's own arm decides that it does not.
    Checked,
    /// Inference cannot tell.
    Undecided,
}

/// What a form's expected type is known to be where the form is met.
#[derive(Debug, Clone, Copy)]
enum Head {
    /// Nothing has fixed it, so it can be made any type.
    Free,
    /// This type, which is not a variable.
    Is(Ty),
    /// FCS may know it, and inference does not.
    Unknown,
}

impl<'a> Gen<'a> {
    /// Whether FCS checks what is inside `e`, met with the type `expected` of
    /// it.
    ///
    /// Most forms have their parts checked whatever is expected of them. A
    /// few are first related to their expected type, and where that fails FCS
    /// reports the form and checks nothing inside it: it finds no type, no
    /// binder and no member there. Those are the ones named here, each with
    /// what an expected type must be for FCS to go on:
    ///
    /// - a lambda (`UnifyFunctionType`), a function type, and each parameter's
    ///   pattern a type that fits its domain;
    /// - an applied union case (`UnifyOverallType`), a type its union is;
    /// - a tuple (`TcPossiblyPropagatingExprLeafThenConvert`), a tuple type, or
    ///   any known type the tuple may convert to: it is then related once its
    ///   elements are checked. A type variable is made a tuple first whatever
    ///   the [`Relation`], which a constraint on it may refuse;
    /// - an `if` without an `else`, and a `while` (`UnifyTypes`), `unit`.
    pub(super) fn inside(&mut self, scope: &Scope, e: &Expr, expected: Expected) -> Inside {
        let head = self.expected_head(scope, expected);
        if self.form_fits(scope, e, head, expected.relation()) {
            return Inside::Checked;
        }
        // Against a type that is not its union, an applied case's own relation
        // fails where it is decided, and its fields are not walked
        // ([`Self::apply`]).
        let decided = scope.complete
            && matches!(head, Head::Is(_))
            && matches!(e, Expr::App(_))
            && expected
                .target()
                .is_some_and(|d| !self.touches_opaque(scope, d, d));
        if decided {
            Inside::Checked
        } else {
            Inside::Undecided
        }
    }

    /// [`Self::inside`] for the right-hand side `rhs` of a `let` whose pattern
    /// has structure, of type `t`, walked once the prefix has ended. It is
    /// walked with nothing expected of it, and related to the pattern
    /// afterwards ([`Self::pattern_rhs`]), where FCS checks it against the
    /// pattern: so each form its value may come from must fit there.
    pub(super) fn inside_pattern(&mut self, scope: &Scope, rhs: &Expr, t: Ty) -> Inside {
        if self.value_fits(scope, rhs, t) {
            Inside::Checked
        } else {
            Inside::Undecided
        }
    }

    /// Whether each form the value of `e` may come from is known to fit the
    /// pattern type `t`. The walk itself sees to a form met with a type one
    /// before it has fixed.
    fn value_fits(&mut self, scope: &Scope, e: &Expr, t: Ty) -> bool {
        let t = self.solver.table.resolve(t);
        if let TyKind::Var(_) = self.solver.tys.kind(t) {
            // The pattern's own variable, which takes any type.
            return true;
        }
        let mut value = |e: Option<Expr>| e.is_none_or(|e| self.value_fits(scope, &e, t));
        match e {
            Expr::Paren(p) => value(p.inner()),
            Expr::LetOrUse(l) => value(l.body()),
            Expr::Sequential(s) => value(s.statements().last()),
            Expr::IfThenElse(i) if i.else_branch().is_some() => {
                value(i.then_branch()) && value(i.else_branch())
            }
            Expr::Match(m) => m.clauses().all(|c| value(c.result())),
            Expr::Tuple(tuple) => {
                // A tuple may convert to `unit`, the only other type a
                // pattern can have, so its elements are checked against it too.
                let TyKind::Tuple(types) = self.solver.tys.kind(t) else {
                    return true;
                };
                let types = types.to_vec();
                // The elements of a tuple of another length are checked, each
                // against a fresh type.
                types.len() != tuple.elements().count()
                    || tuple
                        .elements()
                        .zip(types)
                        .all(|(e, t)| self.value_fits(scope, &e, t))
            }
            // A tuple is seen to above, and nothing else here turns on it.
            _ => self.form_fits(scope, e, Head::Is(t), Relation::MayConvert),
        }
    }

    /// Whether `e` is a form whose parts FCS checks whatever is expected of it,
    /// or is known to fit an expected type of `head`, to which it is related
    /// by `relation`.
    fn form_fits(&mut self, scope: &Scope, e: &Expr, head: Head, relation: Relation) -> bool {
        match e {
            Expr::Fun(fun) => self.lambda_fits(scope, fun, head),
            Expr::Tuple(_) => match head {
                Head::Free => true,
                Head::Is(t) => match self.solver.tys.kind(t) {
                    TyKind::Tuple(_) => true,
                    TyKind::Param(_) => false,
                    _ => relation == Relation::MayConvert,
                },
                Head::Unknown => false,
            },
            Expr::IfThenElse(i) if i.else_branch().is_none() => self.unit_fits(head),
            Expr::While(_) => self.unit_fits(head),
            Expr::App(app) => match self.applied_case(app) {
                Some(at) => self.case_fits(at, head),
                None => true,
            },
            _ => true,
        }
    }

    /// Walk a form by `walk` as [`Self::inside`] says: where whether FCS checks
    /// what is inside is not decided, the prefix ends before it, and nothing
    /// the walk records is kept.
    pub(super) fn walk_inside<R>(
        &mut self,
        scope: &mut Scope,
        inside: Inside,
        walk: impl FnOnce(&mut Self, &mut Scope) -> R,
    ) -> R {
        match inside {
            Inside::Checked => walk(self, scope),
            Inside::Undecided => {
                if scope.complete {
                    scope.mark_incomplete(Incomplete::UndecidedInside);
                }
                self.out.mute();
                let result = walk(self, scope);
                self.out.unmute();
                result
            }
        }
    }

    /// What is known of `expected` where a form is met.
    fn expected_head(&mut self, scope: &Scope, expected: Expected) -> Head {
        match expected {
            Expected::Synth(_) => Head::Free,
            Expected::Unknown(_) => Head::Unknown,
            Expected::Known(d, _) => self.head(scope, self.solver.tys.var(d)),
            // A `let` pattern's own variables, which nothing in its right-hand
            // side can mention, so nothing has fixed one still unbound.
            Expected::Equal(d) => {
                let t = self.solver.table.resolve(self.solver.tys.var(d));
                match self.solver.tys.kind(t) {
                    TyKind::Var(_) => Head::Free,
                    _ => Head::Is(t),
                }
            }
        }
    }

    /// What is known of `t` here: a variable is free only where a decision
    /// may bind it ([`Self::decide`]).
    fn head(&mut self, scope: &Scope, t: Ty) -> Head {
        let t = self.solver.table.resolve(t);
        match *self.solver.tys.kind(t) {
            TyKind::Var(v)
                if scope.complete
                    && !self.touches_opaque(scope, v, v)
                    && !self.bounded(scope, v) =>
            {
                Head::Free
            }
            TyKind::Var(_) => Head::Unknown,
            _ => Head::Is(t),
        }
    }

    /// Whether `v` stands for a subtype of a type other than `obj`
    /// ([`Scope::bounded_flex`]), which a form's type may not be.
    fn bounded(&mut self, scope: &Scope, v: TyVid) -> bool {
        scope
            .bounded_flex
            .iter()
            .any(|&b| self.solver.table.unioned(b, v))
    }

    /// Whether a form of type `unit` is known to fit an expected type of `head`.
    fn unit_fits(&self, head: Head) -> bool {
        match head {
            Head::Free => true,
            Head::Is(t) => self
                .solver
                .tys
                .is_named(self.facts.env.names(), t, &UNIT_PATH),
            Head::Unknown => false,
        }
    }

    /// Whether the lambda `fun` is known to fit an expected type of `head`.
    fn lambda_fits(&mut self, scope: &Scope, fun: &FunExpr, mut head: Head) -> bool {
        for arg in fun.args() {
            let (domain, rest) = match head {
                // The rest of the lambda is checked against fresh types too.
                Head::Free => return true,
                Head::Unknown => return false,
                Head::Is(t) => match *self.solver.tys.kind(t) {
                    TyKind::Fun { arg, ret } => (arg, ret),
                    _ => return false,
                },
            };
            if !self.pattern_fits(scope, &arg, domain) {
                return false;
            }
            head = self.head(scope, rest);
        }
        true
    }

    /// Whether the lambda parameter `pat` is known to fit its domain `t`.
    fn pattern_fits(&mut self, scope: &Scope, pat: &Pat, t: Ty) -> bool {
        match pat {
            Pat::Named(_) | Pat::Wildcard(_) => return true,
            Pat::Paren(p) => {
                return p
                    .inner()
                    .is_some_and(|inner| self.pattern_fits(scope, &inner, t));
            }
            _ => {}
        }
        let t = match self.head(scope, t) {
            Head::Free => return true,
            Head::Unknown => return false,
            Head::Is(t) => t,
        };
        if let Pat::Tuple(tuple) = pat {
            let elements: Vec<Pat> = tuple.elements().collect();
            let TyKind::Tuple(types) = self.solver.tys.kind(t) else {
                return false;
            };
            let types = types.to_vec();
            return !tuple.is_struct()
                && types.len() == elements.len()
                && elements
                    .iter()
                    .zip(types)
                    .all(|(pat, t)| self.pattern_fits(scope, pat, t));
        }
        match self.pattern_shape_in(pat, PatSite::Binding, AnnotationCx::Plain) {
            Ok(PatShape::Annotated(_, annotation)) => {
                self.solver.table.resolve(annotation) == t && self.solver.tys.is_ground(t)
            }
            Ok(PatShape::Unit) => self
                .solver
                .tys
                .is_named(self.facts.env.names(), t, &UNIT_PATH),
            _ => false,
        }
    }

    /// The name of the union case `app` applies to one argument, as
    /// [`Self::infer_app`] reads it.
    fn applied_case(&self, app: &AppExpr) -> Option<TextRange> {
        if app.is_infix() || app.is_bracket_indexer() {
            return None;
        }
        self.case_name(&app.func()?)
    }

    /// Whether the union case named at `at` is known to fit an expected type of
    /// `head`: its type is its union at fresh arguments, which any type of that
    /// union takes.
    fn case_fits(&self, at: TextRange, head: Head) -> bool {
        let t = match head {
            Head::Free => return true,
            Head::Unknown => return false,
            Head::Is(t) => t,
        };
        let Ok((_, scheme)) = self.facts.case_at(at) else {
            return false;
        };
        match (
            self.facts.env.types().kind(scheme.union),
            self.solver.tys.kind(t),
        ) {
            (TyKind::Named { path: p, args: a }, TyKind::Named { path: q, args: b })
            | (TyKind::Project { path: p, args: a }, TyKind::Project { path: q, args: b }) => {
                p == q && a.len() == b.len()
            }
            _ => false,
        }
    }
}
