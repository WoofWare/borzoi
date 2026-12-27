//! Whether FCS checks what is inside a form it relates to the type expected of
//! it first ([`Gen::inside`]).

use super::*;
use crate::FcsRange as _;
use crate::unify::Head as Shallow;

/// Whether FCS checks what is inside a form where the walk meets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Inside {
    /// It does, or the form's own arm decides that it does not.
    Checked,
    /// Inference cannot tell.
    Undecided,
}

/// The forms FCS relates to the type expected of them before it checks their
/// parts. Where the relation fails it reports the form, and checks nothing
/// inside it: it finds no type, no binder and no member there.
enum Form<'e> {
    /// A lambda (`UnifyFunctionType`): it needs a function type, and each
    /// parameter's pattern a type that fits its domain, all of them together.
    Lambda(&'e FunExpr),
    /// A tuple (`TcPossiblyPropagatingExprLeafThenConvert`): it needs a tuple
    /// type. Against another, whether the elements are checked depends on
    /// whether the tuple may convert to it, which inference does not model.
    Tuple,
    /// An `if` without an `else`, or a `while` (`UnifyTypes`): it needs `unit`.
    Unit,
    /// A union case applied to its fields and nothing more (`UnifyOverallType`):
    /// it needs its own union. The range names the case.
    Case(TextRange),
    /// An `exception` constructor so applied: it needs an exception's type,
    /// which inference does not model.
    Exception,
}

/// What the type expected of a form is known to be where the form is met, at
/// its outermost.
#[derive(Debug, Clone, Copy)]
enum Head {
    /// Nothing: any type will do.
    Fresh,
    /// This variable, which nothing has fixed. It can be made any type that
    /// meets the constraints on it, and does not fix it twice.
    Free(TyVid),
    /// This type, which is not a variable.
    Is(Ty),
    /// FCS may know it, and inference does not.
    Unknown,
}

impl<'a> Gen<'a> {
    /// Whether FCS checks what is inside `e`, met with the type `expected` of
    /// it: it does unless `e` is one of the [`Form`]s, and then where the type
    /// is known to be what the form needs.
    ///
    /// Only the outermost of the expected type is looked at, and only for one
    /// of the forms, so a wide type met by many expressions is not walked for
    /// each.
    pub(super) fn inside(&mut self, scope: &Scope, e: &Expr, expected: Expected) -> Inside {
        let Some(form) = self.form(e) else {
            return Inside::Checked;
        };
        let head = self.expected_head(scope, expected);
        if self.fits(scope, &form, head) {
            return Inside::Checked;
        }
        // Against a type that is not its union, a case's own relation says:
        // its fields are not walked where it fails, and are walked as undecided
        // where it is not taken ([`Self::apply`]).
        let decided_there = scope.complete
            && matches!(
                (&form, head, expected),
                (Form::Case(_), Head::Is(_), Expected::Known(..))
            );
        if decided_there {
            Inside::Checked
        } else {
            Inside::Undecided
        }
    }

    /// Whether FCS checks the fields of the union case named at `at`, whose
    /// result's relation to `expected` was `decision`, and did not fail.
    pub(super) fn inside_case(
        &mut self,
        at: TextRange,
        expected: Expected,
        decision: Option<Decision>,
    ) -> Inside {
        // Where the type may be the case's union, [`Self::inside`] has said.
        let (Some(Decision::Declined), Some(d)) = (decision, expected.target()) else {
            return Inside::Checked;
        };
        match self.solver.table.head(self.solver.tys.var(d)) {
            Shallow::Term(t) if !self.is_union_of(at, t) => Inside::Undecided,
            _ => Inside::Checked,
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
        let t = match self.solver.table.head(t) {
            // The pattern's own variable, which takes any type.
            Shallow::Root(_) => return true,
            Shallow::Term(t) => t,
        };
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
                let elements: Vec<Expr> = tuple.elements().collect();
                match self.solver.tys.kind(t) {
                    // The elements of a tuple of another length are checked,
                    // each against a fresh type.
                    TyKind::Tuple(types) if types.len() != elements.len() => true,
                    TyKind::Tuple(types) => elements
                        .iter()
                        .zip(types.to_vec())
                        .all(|(e, t)| self.value_fits(scope, e, t)),
                    _ => false,
                }
            }
            _ => match self.form(e) {
                Some(form) => self.fits(scope, &form, Head::Is(t)),
                None => true,
            },
        }
    }

    /// Which of the [`Form`]s `e` is, if any. Every kind of expression is named,
    /// so that a new one is decided here.
    fn form<'e>(&self, e: &'e Expr) -> Option<Form<'e>> {
        match e {
            Expr::Fun(fun) => Some(Form::Lambda(fun)),
            // A struct tuple is declined before its elements.
            Expr::Tuple(_) => Some(Form::Tuple),
            Expr::IfThenElse(i) => i.else_branch().is_none().then_some(Form::Unit),
            Expr::While(_) => Some(Form::Unit),
            Expr::App(app) => self.applied_case(app),
            // FCS checks their parts whatever is expected of them, or hands
            // the expected type on to one, which meets it here itself.
            Expr::Const(_)
            | Expr::Ident(_)
            | Expr::LongIdent(_)
            | Expr::DotGet(_)
            | Expr::Paren(_)
            | Expr::Match(_)
            | Expr::Sequential(_)
            | Expr::LetOrUse(_) => None,
            // Not walked ([`Self::infer_construct`]).
            Expr::MeasureLit(_)
            | Expr::Null(_)
            | Expr::Typar(_)
            | Expr::Dynamic(_)
            | Expr::DotLambda(_)
            | Expr::DotIndexedGet(_)
            | Expr::TypeApp(_)
            | Expr::IndexRange(_)
            | Expr::IndexFromEnd(_)
            | Expr::AddressOf(_)
            | Expr::New(_)
            | Expr::ObjExpr(_)
            | Expr::InferredUpcast(_)
            | Expr::InferredDowncast(_)
            | Expr::Lazy(_)
            | Expr::Assert(_)
            | Expr::Fixed(_)
            | Expr::Assign(_)
            | Expr::Typed(_)
            | Expr::TypeTest(_)
            | Expr::Upcast(_)
            | Expr::Downcast(_)
            | Expr::Cons(_)
            | Expr::JoinIn(_)
            | Expr::InterpString(_)
            | Expr::Quote(_)
            | Expr::InlineIl(_)
            | Expr::TraitCall(_)
            | Expr::StaticOptimization(_)
            | Expr::LibraryOnlyFieldGet(_)
            | Expr::DotMissing(_)
            | Expr::Computation(_)
            | Expr::Record(_)
            | Expr::AnonRecd(_)
            | Expr::ArrayOrList(_)
            | Expr::Yield(_)
            | Expr::DoBang(_)
            | Expr::Do(_)
            | Expr::MatchLambda(_)
            | Expr::MatchBang(_)
            | Expr::WhileBang(_)
            | Expr::ForEach(_)
            | Expr::For(_)
            | Expr::Try(_) => None,
        }
    }

    /// The form the application `app` is: a case or an `exception` constructor
    /// applied to one argument. FCS reads some such arguments as a function's,
    /// which it checks whatever is expected (a case of several fields applied
    /// to what is not written as a tuple): those are taken for the form too, so
    /// less is said of them. A case named in parentheses is always a function.
    fn applied_case(&self, app: &AppExpr) -> Option<Form<'static>> {
        if app.is_infix() || app.is_bracket_indexer() {
            return None;
        }
        let callee = app.func()?;
        if let Some(at) = self.case_name(&callee) {
            return Some(Form::Case(at));
        }
        let Expr::Ident(ident) = &callee else {
            return None;
        };
        self.facts
            .is_exception_at(ident.ident()?.fcs_range())
            .then_some(Form::Exception)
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
            Expected::Known(d, _) => self.head(scope, self.solver.tys.var(d)),
            // Made for this expression, or a `let` pattern's own variables,
            // which nothing in its right-hand side can mention: nothing has
            // fixed one still unbound.
            Expected::Fresh(d) | Expected::Equal(d) => {
                match self.solver.table.head(self.solver.tys.var(d)) {
                    Shallow::Root(_) => Head::Fresh,
                    Shallow::Term(t) => Head::Is(t),
                }
            }
        }
    }

    /// What is known of `t` here: a variable is free only where a decision
    /// may bind it ([`Self::decide`]), and it is not marked ([`VarMark`]).
    fn head(&mut self, scope: &Scope, t: Ty) -> Head {
        match self.solver.table.head(t) {
            Shallow::Root(v)
                if scope.complete
                    && !self.touches_opaque(scope, v, v)
                    && !self.solver.table.is_marked(v) =>
            {
                Head::Free(v)
            }
            Shallow::Root(_) => Head::Unknown,
            Shallow::Term(t) => Head::Is(t),
        }
    }

    /// Whether `form` is known to fit an expected type of `head`.
    ///
    /// A free variable is made what the form needs, unless a constraint refuses
    /// it. `equality` and `comparison` are the only ones it can carry here, but
    /// for those [`VarMark`] names: a use of anything declared with another is
    /// not typed. No function type meets either; any tuple type does, which
    /// asks it of the elements; and whether a union does is not modelled
    /// ([`satisfies`]).
    fn fits(&mut self, scope: &Scope, form: &Form, head: Head) -> bool {
        match (form, head) {
            (_, Head::Unknown) => false,
            (Form::Lambda(fun), head) => self.lambda_fits(scope, fun, head),
            (_, Head::Fresh) | (Form::Tuple, Head::Free(_)) => true,
            (Form::Unit | Form::Case(_) | Form::Exception, Head::Free(v)) => {
                !self.solver.table.is_constrained(v)
            }
            (Form::Tuple, Head::Is(t)) => matches!(self.solver.tys.kind(t), TyKind::Tuple(_)),
            (Form::Unit, Head::Is(t)) => self.is_unit(t),
            (Form::Case(at), Head::Is(t)) => self.is_union_of(*at, t),
            (Form::Exception, Head::Is(_)) => false,
        }
    }

    fn is_unit(&self, t: Ty) -> bool {
        self.solver
            .tys
            .is_named(self.facts.env.names(), t, &UNIT_PATH)
    }

    /// Whether `t` is the union of the case named at `at`, at any arguments: a
    /// case's type is its union at fresh ones.
    fn is_union_of(&self, at: TextRange, t: Ty) -> bool {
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

    /// Whether the lambda `fun` is known to fit an expected type of `head`, and
    /// FCS to get past its patterns.
    fn lambda_fits(&mut self, scope: &Scope, fun: &FunExpr, mut head: Head) -> bool {
        if !fun.args().all(|arg| is_checked_past(&arg)) {
            return false;
        }
        let mut fixed = HashSet::default();
        for arg in fun.args() {
            let (domain, rest) = match head {
                // The rest of the lambda is checked against fresh types too.
                Head::Free(v) => {
                    return !self.solver.table.is_constrained(v) && !fixed.contains(&v);
                }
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
        fixed: &mut HashSet<TyVid>,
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
                let first = fixed.insert(v);
                first && !self.solver.table.is_constrained(v)
            }
            Head::Is(t) => {
                if let Pat::Tuple(tuple) = pat {
                    let elements: Vec<Pat> = tuple.elements().collect();
                    let types = match self.solver.tys.kind(t) {
                        TyKind::Tuple(types)
                            if !tuple.is_struct() && types.len() == elements.len() =>
                        {
                            types.to_vec()
                        }
                        _ => return false,
                    };
                    return elements.iter().zip(types).all(|(pat, t)| {
                        let head = self.head(scope, t);
                        self.pattern_fits(scope, pat, head, fixed)
                    });
                }
                match self.pattern_shape_in(pat, PatSite::Binding, AnnotationCx::Plain) {
                    Ok(PatShape::Annotated(_, annotation)) => {
                        self.solver.table.is_exactly(t, annotation)
                    }
                    Ok(PatShape::Unit) => self.is_unit(t),
                    _ => false,
                }
            }
        }
    }
}
