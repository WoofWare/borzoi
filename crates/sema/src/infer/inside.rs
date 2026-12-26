//! Whether FCS checks what is inside a form ([`Gen::inside`]).

use super::*;
use crate::FcsRange as _;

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
    /// Nothing: any type will do.
    Fresh,
    /// This variable, which nothing has fixed. It can be made any type that
    /// meets the constraints on it ([`Gen::unconstrained`]) and does not fix
    /// it twice.
    Free(TyVid),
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
    ///   pattern a type that fits its domain, all of them together, and a
    ///   pattern FCS gets past ([`is_checked_past`]);
    /// - an applied union case (`UnifyOverallType`), a type its union is, and
    ///   then its fields the right number (`UnionCaseOrExnCheck`) and any
    ///   named among them its own ([`Self::case_application`]); so too an
    ///   `exception` constructor or an active pattern's case;
    /// - a tuple (`TcPossiblyPropagatingExprLeafThenConvert`), a tuple type:
    ///   against any other, whether the elements are checked depends on
    ///   whether the tuple may convert to it, which inference does not model;
    /// - an `if` without an `else`, and a `while` (`UnifyTypes`), `unit`.
    ///
    /// An expected type nothing has fixed is made what the form needs, unless
    /// a constraint on it refuses that.
    pub(super) fn inside(&mut self, scope: &Scope, e: &Expr, expected: Expected) -> Inside {
        let head = self.expected_head(scope, expected);
        if self.form_fits(scope, e, head) {
            return Inside::Checked;
        }
        // Against a type that is not its union, an applied case's own relation
        // fails where it is decided, and its fields are not walked
        // ([`Self::apply`]).
        let decided = scope.complete
            && matches!(head, Head::Is(_))
            && matches!(e, Expr::App(app)
                if app.func().is_some_and(|callee| self.case_name(&callee).is_some()))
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
                let TyKind::Tuple(types) = self.solver.tys.kind(t) else {
                    return false;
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
            _ => self.form_fits(scope, e, Head::Is(t)),
        }
    }

    /// Whether `e` is a form whose parts FCS checks whatever is expected of it,
    /// or is known to fit an expected type of `head`.
    fn form_fits(&mut self, scope: &Scope, e: &Expr, head: Head) -> bool {
        match e {
            Expr::Fun(fun) => self.lambda_fits(scope, fun, head),
            Expr::Tuple(_) => match head {
                // Any tuple type meets `equality` and `comparison`: they then
                // fall on its elements.
                Head::Fresh | Head::Free(_) => true,
                Head::Is(t) => matches!(self.solver.tys.kind(t), TyKind::Tuple(_)),
                Head::Unknown => false,
            },
            Expr::IfThenElse(i) if i.else_branch().is_none() => self.unit_fits(head),
            Expr::While(_) => self.unit_fits(head),
            Expr::App(app) => self.application_fits(app, head),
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
            Expected::Synth => Head::Fresh,
            Expected::Unknown => Head::Unknown,
            Expected::Known(d) => self.head(scope, self.solver.tys.var(d)),
            // A `let` pattern's own variables, which nothing in its right-hand
            // side can mention, so nothing has fixed one still unbound.
            Expected::Equal(d) => {
                let t = self.solver.table.resolve(self.solver.tys.var(d));
                match self.solver.tys.kind(t) {
                    TyKind::Var(_) => Head::Fresh,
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
                Head::Free(self.solver.table.root(v))
            }
            TyKind::Var(_) => Head::Unknown,
            _ => Head::Is(t),
        }
    }

    /// Whether `v` carries a constraint nothing here checks: it stands for a
    /// subtype of a type other than `obj` ([`Scope::bounded_flex`]), or for a
    /// conversion's operand ([`Scope::conversion_operands`]), or it is one the
    /// binding declares ([`Scope::rigid_typars`]), which nothing may fix.
    fn bounded(&mut self, scope: &Scope, v: TyVid) -> bool {
        scope
            .bounded_flex
            .iter()
            .chain(&scope.conversion_operands)
            .chain(&scope.rigid_typars)
            .any(|&b| self.solver.table.unioned(b, v))
    }

    /// Whether neither `equality` nor `comparison` is asked of `v`, or of a
    /// type that holds it. They and those [`Self::bounded`] names are all the
    /// constraints a variable can carry here: a use of anything declared with
    /// another is not typed.
    fn unconstrained(&mut self, v: TyVid) -> bool {
        let mut constraints = Vec::new();
        let v = self.solver.tys.var(v);
        self.solver.table.constraints_touching(v, &mut constraints);
        constraints.is_empty()
    }

    /// Whether a form of type `unit` is known to fit an expected type of `head`.
    fn unit_fits(&mut self, head: Head) -> bool {
        match head {
            Head::Fresh => true,
            Head::Free(v) => self.unconstrained(v),
            Head::Is(t) => self.is_unit(t),
            Head::Unknown => false,
        }
    }

    fn is_unit(&self, t: Ty) -> bool {
        self.solver
            .tys
            .is_named(self.facts.env.names(), t, &UNIT_PATH)
    }

    /// Whether the lambda `fun` is known to fit an expected type of `head`.
    fn lambda_fits(&mut self, scope: &Scope, fun: &FunExpr, mut head: Head) -> bool {
        if !fun.args().all(|arg| is_checked_past(&arg)) {
            return false;
        }
        let mut fixed = Vec::new();
        for arg in fun.args() {
            let (domain, rest) = match head {
                // No function type satisfies `equality` or `comparison`. The
                // rest of the lambda is checked against fresh types too.
                Head::Free(v) => return self.unconstrained(v) && !fixed.contains(&v),
                Head::Fresh => return true,
                Head::Unknown => return false,
                Head::Is(t) => match *self.solver.tys.kind(t) {
                    TyKind::Fun { arg, ret } => (arg, ret),
                    _ => return false,
                },
            };
            let domain = self.head(scope, domain);
            if !self.pattern_fits(scope, &arg, domain, &mut fixed) {
                return false;
            }
            head = self.head(scope, rest);
        }
        true
    }

    /// Whether the lambda parameter `pat` is known to fit a domain of `head`.
    /// `fixed` holds the variables the patterns before it have fixed: what
    /// each is now is not in the table, so a second pattern that would fix one
    /// is not known to fit.
    fn pattern_fits(
        &mut self,
        scope: &Scope,
        pat: &Pat,
        head: Head,
        fixed: &mut Vec<TyVid>,
    ) -> bool {
        match pat {
            Pat::Named(_) | Pat::Wildcard(_) => return true,
            Pat::Paren(p) => {
                return p
                    .inner()
                    .is_some_and(|inner| self.pattern_fits(scope, &inner, head, fixed));
            }
            _ => {}
        }
        match head {
            Head::Fresh => true,
            Head::Unknown => false,
            Head::Free(v) => {
                let fits = self.unconstrained(v) && !fixed.contains(&v);
                fixed.push(v);
                fits
            }
            Head::Is(t) => {
                if let Pat::Tuple(tuple) = pat {
                    let elements: Vec<Pat> = tuple.elements().collect();
                    let TyKind::Tuple(types) = self.solver.tys.kind(t) else {
                        return false;
                    };
                    let types = types.to_vec();
                    return !tuple.is_struct()
                        && types.len() == elements.len()
                        && elements.iter().zip(types).all(|(pat, t)| {
                            let head = self.head(scope, t);
                            self.pattern_fits(scope, pat, head, fixed)
                        });
                }
                match self.pattern_shape_in(pat, PatSite::Binding, AnnotationCx::Plain) {
                    Ok(PatShape::Annotated(_, annotation)) => {
                        self.solver.table.resolve(annotation) == t && self.solver.tys.is_ground(t)
                    }
                    Ok(PatShape::Unit) => self.is_unit(t),
                    _ => false,
                }
            }
        }
    }

    /// Whether FCS checks the argument of the application `app` whatever is
    /// expected of it, or `app` is a union case on its own fields known to fit
    /// an expected type of `head`.
    fn application_fits(&mut self, app: &AppExpr, head: Head) -> bool {
        // The callee and the first argument of the whole spine: a case's are
        // checked before anything it is applied to further.
        let (mut app, mut alone) = (app.clone(), true);
        let (callee, arg) = loop {
            if app.is_infix() || app.is_bracket_indexer() {
                return true;
            }
            let (Some(func), Some(arg)) = (app.func(), app.arg()) else {
                return true;
            };
            match func {
                Expr::App(inner) => (app, alone) = (inner, false),
                _ => break (func, arg),
            }
        };
        if self.names_exception(&callee) {
            return false;
        }
        match (
            self.case_name(&callee),
            self.case_application(&callee, &arg),
        ) {
            (None, _) | (_, Some(CaseApplication::Function { .. })) => true,
            (_, Some(CaseApplication::Unchecked)) => false,
            (Some(at), _) => !alone || self.case_fits(at, head),
        }
    }

    /// Whether `e` names, by itself, an `exception` constructor that this file
    /// declares. FCS relates one to its expected type and counts its fields as
    /// it does a union case's
    /// (`TcUnionCaseOrExnCaseOrActivePatternResultItemThen`), and inference
    /// reads neither. It treats an active pattern's case so too, but that is
    /// an expression only in the pattern's own body, where the resolver names
    /// none (`Windows::is_ap_body_case`), and the arguments of a callee nothing
    /// names are not walked.
    fn names_exception(&self, e: &Expr) -> bool {
        let Expr::Ident(ident) = e else { return false };
        ident
            .ident()
            .and_then(|name| self.facts.def_at(name.fcs_range()))
            .is_some_and(|def| self.facts.resolved.def(def).kind == DefKind::ExceptionCase)
    }

    /// Whether the union case named at `at` is known to fit an expected type of
    /// `head`: its type is its union at fresh arguments, which any type of that
    /// union takes. Whether a union satisfies `equality` or `comparison` is not
    /// modelled ([`satisfies`]).
    fn case_fits(&mut self, at: TextRange, head: Head) -> bool {
        let t = match head {
            Head::Fresh => return true,
            Head::Free(v) => return self.unconstrained(v),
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
