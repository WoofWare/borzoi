//! Code that F# may skip.
//!
//! F# checks a few kinds of expression, such as a lambda or a tuple, against
//! the type that the surrounding code expects before it looks inside them. If
//! that check fails, F# reports the expression and skips everything inside it.
//! We often don't know the expected type, so we can't always tell whether F#
//! skipped the inside.
//!
//! [`Gen::inside`] says whether F# checks the inside of an expression.
//! [`Gen::enter`] asks that before any expression is inferred, and nothing can
//! be inferred without it. [`Gen::walk_inside`] infers code that F# may skip, and
//! [`Assumption`] explains what we do about it.

use super::*;
use crate::FcsRange as _;
use crate::resolve::may_name_a_field;
use crate::unify::Head as Shallow;

/// Whether F# checks some code. [`Gen::walk_inside`] uses the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Inside {
    /// It does. Or it doesn't, and the code that infers the expression sees to
    /// that itself.
    Checked,
    /// It doesn't.
    Skipped,
    /// We can't tell.
    Uncertain,
}

impl Inside {
    /// [`Self::Checked`] if we know that F# checks the code.
    pub(super) fn if_known(known: bool) -> Inside {
        if known {
            Inside::Checked
        } else {
            Inside::Uncertain
        }
    }
}

/// Proof that we asked whether F# checks the inside of an expression
/// ([`Gen::enter`]). Every function that infers some kind of expression takes
/// one. So there is no way to infer an expression without asking.
pub(super) struct Entered {
    /// What [`Scope::made_for_call`] was for the expression.
    made_for_call: Option<MadeForCall>,
}

/// The kinds of expression that F# checks against the expected type before it
/// looks inside them. If the check fails, F# has no type, binder or member for
/// anything inside.
///
/// For most of them that check is the first thing that F# does, so we ask
/// before we infer any part ([`Gen::enter`]). An `if` is different: see
/// [`Gen::inside_branch`]. Each says where the check is in F#'s
/// `CheckExpressions.fs`.
enum Form<'e> {
    /// A lambda. The expected type must be a function type, and each parameter's
    /// pattern must fit the type of that parameter. F# asks about the first
    /// parameter, checks its pattern, and goes on to the next
    /// (`TcIteratedLambdas`: `UnifyFunctionType`, then `TcSimplePats`).
    Lambda(&'e FunExpr),
    /// A tuple. The expected type must be a tuple type. F# asks before it checks
    /// any element if the expected type is a tuple or a variable (`TcExprTuple`:
    /// `UnifyTupleTypeAndInferCharacteristics`). For another type it may check
    /// the elements first, and then ask whether the tuple converts
    /// (`TcPossiblyPropagatingExprLeafThenConvert`). We don't tell these apart,
    /// so we give up some answers there.
    Tuple,
    /// An `if` without an `else`, or a `while`. The expected type must be `unit`.
    /// F# asks before it checks the condition of a `while` (`TcExprWhileLoop`:
    /// `UnifyTypes`), but after that of an `if` (`TcLinearExprs`).
    Unit,
    /// A union case applied to its fields. The expected type must be the case's
    /// union. F# asks before it looks at the fields
    /// (`TcUnionCaseOrExnCaseOrActivePatternResultItemThen`:
    /// `UnifyOverallType`). The range is that of the case's name.
    Case(TextRange),
    /// An `exception` constructor applied to its fields, which F# checks as it
    /// does a union case. We never trust one: we don't know how many fields it
    /// has, nor their names, and we don't model the type of exceptions.
    Exception,
}

/// What we know about an expected type, looking only at its outermost part.
#[derive(Debug, Clone, Copy)]
enum Head {
    /// F# expects nothing in particular, so any type fits.
    Fresh,
    /// It is this type variable, which nothing has fixed. It can become any one
    /// type that satisfies the constraints on it.
    Free(TyVid),
    /// It is this type, which is not a variable.
    Is(Ty),
    /// F# may know the type, but we don't.
    Unknown,
}

impl<'a> Gen<'a> {
    /// Whether F# checks the inside of `e`, where the type `expected` is
    /// expected. It always does unless `e` is a [`Form`].
    ///
    /// This looks only at the outermost part of the expected type, and only for
    /// a form. So if many expressions are checked against one large type, we
    /// don't read the whole type for each of them.
    fn inside(&mut self, scope: &Scope, e: &Expr, expected: Expected) -> Inside {
        let Some(form) = self.form(e) else {
            return Inside::Checked;
        };
        let head = self.expected_head(scope, expected);
        if self.fits(scope, &form, head) {
            return Inside::Checked;
        }
        // If we know that the expected type is not the case's union, then
        // [`Self::apply`] deals with the case.
        match (&form, head, expected) {
            (Form::Case(_), Head::Is(_), Expected::Known(_) | Expected::Equal(_)) => {
                Inside::Checked
            }
            _ => Inside::Uncertain,
        }
    }

    /// Whether F# checks `args`, which the union case named at `at` is applied
    /// to. The first of them holds the case's fields. The relation of the
    /// result to `expected` was `decision`.
    pub(super) fn inside_case(
        &mut self,
        at: TextRange,
        args: &[Expr],
        expected: Expected,
        decision: Option<Decision>,
    ) -> Inside {
        // F# may look at nothing else once it has rejected the fields. We trust
        // only a case that gets all of its fields, and nothing more.
        let [arg] = args else {
            return Inside::Uncertain;
        };
        if !self.gives_every_field(at, arg) {
            return Inside::Uncertain;
        }
        if decision == Some(Decision::Failed) {
            // F# still checks the fields if it can convert the union to the
            // expected type. That type may be a supertype of the union, or
            // either type may have an `op_Implicit`. We don't look for those.
            return match expected {
                Expected::Equal(_) => Inside::Skipped,
                _ => Inside::Uncertain,
            };
        }
        // Unless we declined that relation, [`Self::inside`] has already
        // answered.
        let (Some(Decision::Declined), Some(d), [_]) = (decision, expected.target(), args) else {
            return Inside::Checked;
        };
        let another = match self.solver.table.head(self.solver.tys.var(d)) {
            Shallow::Term(t) => !self.is_union_of(at, t),
            Shallow::Root(_) => false,
        };
        Inside::if_known(!another)
    }

    /// Whether F# checks the branch of an `if` that has no `else`, where the type
    /// `expected` is expected of the `if`.
    ///
    /// F# asks whether `unit` fits that type only after it has checked the
    /// condition, which may have fixed it. So ask this after inferring the
    /// condition, and before relating `unit` to the type. The condition can't have
    /// fixed a variable that it has no way to refer to ([`MadeForCall::split`]).
    pub(super) fn inside_branch(
        &mut self,
        scope: &mut Scope,
        expected: Expected,
        entered: &Entered,
    ) -> Inside {
        scope.made_for_call = entered.made_for_call.filter(|made| {
            let expected = expected.target().map(|d| self.solver.tys.var(d));
            match expected.map(|t| self.solver.table.head(t)) {
                Some(Shallow::Root(v)) => self.solver.table.any_older_unioned(v, made.split),
                _ => true,
            }
        });
        let head = self.expected_head(scope, expected);
        scope.made_for_call = None;
        Inside::if_known(self.fits(scope, &Form::Unit, head))
    }

    /// Whether F# checks the inside of `rhs`, the right-hand side of a `let`
    /// whose pattern is not just a name. The pattern has type `t`.
    ///
    /// This is for a `let` after the prefix has ended. There we infer `rhs`
    /// with no expected type, and relate it to the pattern afterwards
    /// ([`Self::pattern_rhs`]). But F# checks `rhs` against the pattern's type,
    /// so every form that could give `rhs` its value must fit that type.
    pub(super) fn inside_pattern(&mut self, scope: &Scope, rhs: &Expr, t: Ty) -> Inside {
        Inside::if_known(self.value_fits(scope, rhs, t))
    }

    /// Whether every form that could give `e` its value fits the pattern's type
    /// `t`. If an earlier one of them fixes the type that a later one is
    /// checked against, inferring `rhs` takes care of that.
    fn value_fits(&mut self, scope: &Scope, e: &Expr, t: Ty) -> bool {
        let t = match self.solver.table.head(t) {
            // A variable of the pattern itself, which can be any type.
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
            Expr::IfThenElse(_) => self.fits(scope, &Form::Unit, Head::Is(t)),
            Expr::Match(m) => m.clauses().all(|c| value(c.result())),
            Expr::Tuple(tuple) => {
                let elements: Vec<Expr> = tuple.elements().collect();
                match self.solver.tys.kind(t) {
                    // If the tuple has another length, F# still checks its
                    // elements, and expects nothing of them.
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

    /// Which [`Form`] `e` is, if any. This names every kind of expression, so
    /// that whoever adds a new kind has to decide.
    fn form<'e>(&self, e: &'e Expr) -> Option<Form<'e>> {
        match e {
            Expr::Fun(fun) => Some(Form::Lambda(fun)),
            // We don't infer the elements of a struct tuple anyway.
            Expr::Tuple(_) => Some(Form::Tuple),
            Expr::While(_) => Some(Form::Unit),
            Expr::App(app) => self.applied_case(app),
            // Without an `else`, this asks for itself once its condition is
            // checked ([`Self::inside_branch`]).
            Expr::IfThenElse(_) => None,
            // F# checks the parts of these whatever is expected, or passes the
            // expected type on to one part, which we then ask about on its own.
            Expr::Const(_)
            | Expr::Ident(_)
            | Expr::LongIdent(_)
            | Expr::DotGet(_)
            | Expr::Paren(_)
            | Expr::Match(_)
            | Expr::Sequential(_)
            | Expr::LetOrUse(_) => None,
            // We don't infer the inside of these ([`Self::infer_construct`]).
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

    /// The form that the application `app` is, if it applies a union case or an
    /// `exception` constructor to one argument.
    ///
    /// F# treats some of these as a function applied to an argument, and then
    /// it always checks the argument: `P x` is one, if the case `P` has several
    /// fields. We count those as forms too, so we give up some answers that we
    /// could keep. A case whose name is in parentheses is always a function, so
    /// it is not a form.
    fn applied_case(&self, app: &AppExpr) -> Option<Form<'static>> {
        if app.is_infix() || app.is_bracket_indexer() {
            return None;
        }
        let callee = app.func()?;
        if let Some(at) = self.case_name(&callee) {
            return Some(Form::Case(at));
        }
        // More arguments may follow the exception's fields.
        let mut callee = callee;
        while let Expr::App(inner) = &callee {
            if inner.is_infix() || inner.is_bracket_indexer() {
                return None;
            }
            callee = inner.func()?;
        }
        let Expr::Ident(ident) = &callee else {
            return None;
        };
        self.facts
            .is_exception_at(ident.ident()?.fcs_range())
            .then_some(Form::Exception)
    }

    /// Whether F# may give up on the whole of `e`, and not only skip what is
    /// inside it. It then gives `e` no type that we can work out. It does this
    /// for a `let` or a lambda with a pattern that it rejects
    /// ([`is_checked_past`]). For a lambda it knows only that the type is a
    /// function's (`TcIteratedLambdas`).
    fn may_be_abandoned(e: &Expr) -> bool {
        match e {
            Expr::LetOrUse(e) if !e.is_bang() && !e.is_use() && !e.is_rec() => {
                !e.bindings().all(|b| local_is_checked_past(&b))
            }
            Expr::Fun(fun) => !fun.args().all(|arg| is_checked_past(&arg)),
            _ => false,
        }
    }

    /// Whether F# may have given up on the expression that gives `e` its value
    /// ([`Self::may_be_abandoned`]), once `e` is inferred. Then F# may not know
    /// the type of `e`, and skip the arguments of a method that is called on it.
    /// So a cautious inference doesn't type a method call on `e`, nor a use of a
    /// name that is bound to it ([`BinderEnv::is_dropped`]).
    pub(super) fn may_lack_a_type(&mut self, e: &Expr) -> bool {
        let may = self.assumption == Assumption::Cautious && self.has_abandoned_value(e);
        self.differs |= may;
        may
    }

    fn has_abandoned_value(&self, e: &Expr) -> bool {
        let value = |e: Option<Expr>| e.is_some_and(|e| self.has_abandoned_value(&e));
        if Self::may_be_abandoned(e) {
            return true;
        }
        match e {
            Expr::Paren(p) => value(p.inner()),
            Expr::LetOrUse(l) => value(l.body()),
            Expr::Sequential(s) => value(s.statements().last()),
            Expr::IfThenElse(i) => value(i.then_branch()) || value(i.else_branch()),
            Expr::Match(m) => m.clauses().any(|c| value(c.result())),
            Expr::Tuple(t) => t.elements().any(|e| value(Some(e))),
            Expr::Fun(fun) => value(fun.body()),
            // `x |> f` applies the application of the operator to `x`, to `f`.
            // Its value may be that of either.
            Expr::App(app) => {
                let of_operator = matches!(app.func(), Some(Expr::App(f)) if f.is_infix());
                value(app.func()) || (app.is_infix() || of_operator) && value(app.arg())
            }
            Expr::Ident(name) => name
                .ident()
                .and_then(|name| self.facts.def_at(name.fcs_range()))
                .is_some_and(|def| self.binders.is_dropped(def)),
            _ => false,
        }
    }

    /// Note that F# may not know the types of the names that `binding` binds, if
    /// it may have given up on the value ([`Self::may_lack_a_type`]). It does know
    /// them where they are annotated.
    pub(super) fn drop_if_abandoned(&mut self, binding: &Binding) {
        if binding.return_type().is_some_and(|ty| is_whole_type(&ty)) {
            return;
        }
        let Some(value) = binding.expr() else {
            return;
        };
        match binding.pat() {
            None | Some(Pat::LongIdent(_)) => {
                if self.may_lack_a_type(&value) {
                    let defs = self.binding_defs(binding);
                    self.binders.drop_functions(defs);
                }
            }
            Some(pat) => self.drop_abandoned_parts(&pat, &value),
        }
    }

    /// [`Self::drop_if_abandoned`] for the pattern `pat` and its value. F# checks
    /// each element of a tuple by itself. So if it gives up on one, it still knows
    /// the types of the names that the others are bound to.
    fn drop_abandoned_parts(&mut self, pat: &Pat, value: &Expr) {
        let parts = (unparenthesized(pat.clone()), unparenthesize(value.clone()));
        if let (Some(Pat::Tuple(pats)), Some(Expr::Tuple(values))) = parts
            && !pats.is_struct()
            && !values.is_struct()
            && pats.elements().count() == values.elements().count()
        {
            for (pat, value) in pats.elements().zip(values.elements()) {
                self.drop_abandoned_parts(&pat, &value);
            }
        } else if self.may_lack_a_type(value) {
            let defs = self.defs_typed_by_the_value(pat);
            self.binders.drop_functions(defs);
        }
    }

    /// Whether `arg` gives the union case named at `at` exactly the fields that it
    /// has, none of them by name. We don't read the names of a case's fields, so
    /// we can't tell whether a name is right. A case with one field can hold a
    /// tuple.
    fn gives_every_field(&self, at: TextRange, arg: &Expr) -> bool {
        let Ok((_, scheme)) = self.facts.case_at(at) else {
            return false;
        };
        let given = match without_parens(arg) {
            Some(Expr::Tuple(t)) if !t.is_struct() && scheme.fields.len() > 1 => {
                t.elements().count()
            }
            Some(_) => 1,
            None => 0,
        };
        given == scheme.fields.len() && !names_a_field(arg)
    }

    /// Infer `e` by `walk`, allowing for what F# may skip.
    ///
    /// This is where the two inferences ([`Assumption`]) differ. A trusting one
    /// just runs `walk`.
    pub(super) fn walk_expression(
        &mut self,
        scope: &mut Scope,
        e: &Expr,
        expected: Expected,
        walk: impl FnOnce(&mut Self, &mut Scope, Entered) -> Inferred,
    ) -> Inferred {
        let result = self.enter(scope, e, expected, walk);
        if !Self::may_be_abandoned(e) || self.assumption == Assumption::Trusting {
            return result;
        }
        // Nothing is known of its type, nor of the type expected of it.
        self.differs = true;
        let unknown = self.solver.table.fresh();
        self.taint(scope, self.solver.tys.var(unknown));
        let (_, discharged) = self.relate(scope, unknown, expected);
        Inferred::typed(unknown, discharged)
    }

    /// Run `walk` to infer `e`, after asking whether F# checks what is inside `e`.
    ///
    /// Every expression has to be inferred by way of this, because nothing else
    /// can make the [`Entered`] that inferring one takes.
    pub(super) fn enter<R>(
        &mut self,
        scope: &mut Scope,
        e: &Expr,
        expected: Expected,
        walk: impl FnOnce(&mut Self, &mut Scope, Entered) -> R,
    ) -> R {
        let inside = if Self::may_be_abandoned(e) {
            Inside::Uncertain
        } else {
            self.inside(scope, e, expected)
        };
        let made_for_call = scope.made_for_call;
        if !matches!(e, Expr::Paren(_)) {
            scope.made_for_call = None;
        }
        self.walk_inside(scope, inside, |cx, scope| {
            walk(cx, scope, Entered { made_for_call })
        })
    }

    /// Run `walk` on code that F# checks only if `inside` says so.
    ///
    /// If F# may skip it, a cautious inference publishes nothing from inside it,
    /// and lets nothing in it fix a type outside it. An outside type that it
    /// would have fixed is tainted: F# may have fixed it or may not.
    pub(super) fn walk_inside<R>(
        &mut self,
        scope: &mut Scope,
        inside: Inside,
        walk: impl FnOnce(&mut Self, &mut Scope) -> R,
    ) -> R {
        if inside == Inside::Checked || self.assumption == Assumption::Trusting {
            return walk(self, scope);
        }
        self.out.enter_unchecked();
        let was_faithful = scope.complete && inside == Inside::Uncertain;
        let outside = (scope.mark, scope.in_uncertain_code);
        if was_faithful {
            self.differs = true;
            scope.mark = self.solver.table.mark();
            scope.in_uncertain_code = true;
        }
        let result = walk(self, scope);
        // If the prefix ended in there, it stays ended: something that we don't
        // model may have fixed a type without our seeing it.
        (scope.mark, scope.in_uncertain_code) = outside;
        self.out.leave_unchecked();
        result
    }

    /// Whether a cautious inference has to allow for a type that F# expects of a
    /// method call, and that we don't know. F# prefers an overload that returns the
    /// expected type, and names another one than we do if none does.
    ///
    /// This asks only inside a member. Anywhere else we assume that there is no such
    /// type (#2230).
    pub(super) fn may_expect_another_type(&mut self, scope: &Scope, expected: Expected) -> bool {
        scope.may_have_a_known_result
            && self.assumption == Assumption::Cautious
            && matches!(self.expected_head(scope, expected), Head::Unknown)
    }

    /// What we know about the expected type `expected`.
    fn expected_head(&mut self, scope: &Scope, expected: Expected) -> Head {
        match expected {
            Expected::Synth | Expected::FreshUnknown => Head::Fresh,
            Expected::Unknown => Head::Unknown,
            Expected::Known(d) => self.head(scope, self.solver.tys.var(d)),
            // This type was made for this expression, or belongs to the pattern
            // of the `let` that the expression is in. Nothing in the expression
            // can refer to it, so if it is still a variable, nothing has fixed
            // it.
            Expected::Fresh(d) | Expected::Equal(d) => {
                match self.solver.table.head(self.solver.tys.var(d)) {
                    Shallow::Root(_) => Head::Fresh,
                    Shallow::Term(t) => Head::Is(t),
                }
            }
        }
    }

    /// What we know about the type `t`.
    ///
    /// A variable is free only if we could fix it here ([`Self::decide`]) and
    /// it has no [`VarMark`]. A type variable that the function declares (`let
    /// f<'a> …`) is not free, because F# rejects anything that would fix it.
    /// And if our inference has already fixed one of those, F#'s types differ
    /// from ours, so we know nothing.
    fn head(&mut self, scope: &Scope, t: Ty) -> Head {
        if self.solver.table.has_fixed_declared() {
            return Head::Unknown;
        }
        match self.solver.table.head(t) {
            Shallow::Root(v)
                if (scope.complete && !self.touches_opaque(scope, v, v)
                    || self.is_made_for_call(scope, v))
                    && !self.solver.table.is_marked(v) =>
            {
                Head::Free(v)
            }
            Shallow::Root(_) => Head::Unknown,
            Shallow::Term(t) => Head::Is(t),
        }
    }

    /// Whether `v` was made for the call that we are inferring the first
    /// argument of, and nothing has touched it ([`Scope::made_for_call`]).
    fn is_made_for_call(&mut self, scope: &Scope, v: TyVid) -> bool {
        scope.made_for_call.is_some_and(|made| {
            !self.solver.table.any_older_unioned(v, made.from)
                && !self.solver.table.touches_taint(self.solver.tys.var(v))
        })
    }

    /// Whether `form` is known to fit an expected type of `head`.
    ///
    /// A free variable can become what the form needs, unless a constraint on it
    /// rules that out. The only constraints that it can have here are `equality`
    /// and `comparison` (for others see [`VarMark`]). `unit` satisfies both, and
    /// a tuple passes them on to its elements. A function type satisfies
    /// neither. We can't tell for a union ([`satisfies`]).
    fn fits(&mut self, scope: &Scope, form: &Form, head: Head) -> bool {
        match (form, head) {
            (_, Head::Unknown) | (Form::Exception, _) => false,
            (Form::Lambda(fun), head) => self.lambda_fits(scope, fun, head),
            (_, Head::Fresh) | (Form::Tuple | Form::Unit, Head::Free(_)) => true,
            (Form::Case(_), Head::Free(v)) => !self.solver.table.is_constrained(v),
            (Form::Tuple, Head::Is(t)) => matches!(self.solver.tys.kind(t), TyKind::Tuple(_)),
            (Form::Unit, Head::Is(t)) => self.is_unit(t),
            (Form::Case(at), Head::Is(t)) => self.is_union_of(*at, t),
        }
    }

    fn is_unit(&self, t: Ty) -> bool {
        self.solver
            .tys
            .is_named(self.facts.env.names(), t, &UNIT_PATH)
    }

    /// Whether `t` is the union that the case named at `at` belongs to,
    /// whatever its type arguments are.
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

    /// Whether we know that the lambda `fun` fits an expected type of `head`,
    /// and that F# accepts its patterns.
    fn lambda_fits(&mut self, scope: &Scope, fun: &FunExpr, mut head: Head) -> bool {
        if !fun.args().all(|arg| is_checked_past(&arg)) {
            return false;
        }
        let mut fixed = HashSet::default();
        for arg in fun.args() {
            let (domain, rest) = match head {
                // The other parameters are then checked against new types too.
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

    /// Whether we know that the lambda parameter `pat` fits a parameter type of
    /// `head`.
    ///
    /// `fixed` holds the variables that earlier patterns of the lambda have
    /// fixed. We don't record what they fixed them to, so if another pattern
    /// would fix one of them, we can't tell whether it fits.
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

/// The argument `arg` without the parentheses around it, if it has any.
fn without_parens(arg: &Expr) -> Option<Expr> {
    match arg {
        Expr::Paren(p) => p.inner(),
        arg => Some(arg.clone()),
    }
}

/// Whether `arg`, which a union case or an exception is applied to, may give a
/// field by name.
fn names_a_field(arg: &Expr) -> bool {
    match without_parens(arg) {
        Some(Expr::Tuple(t)) if !t.is_struct() => t.elements().any(|e| may_name_a_field(&e)),
        Some(e) => may_name_a_field(&e),
        None => false,
    }
}
