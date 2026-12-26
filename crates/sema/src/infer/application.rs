//! Applications: a callee, its arguments, and infix operators.

use super::*;
use crate::FcsRange as _;
use crate::resolve::may_name_a_field;

/// How FCS reads the argument of a union case, or of an `exception` constructor
/// ([`Gen::case_application`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaseApplication {
    /// As its fields, each checked against its own type, or a subtype of it.
    Fields,
    /// As nothing it checks: it is written as a tuple of the wrong number of
    /// fields, or gives one by name, which may not be the case's, may be given
    /// twice, or may come before one that is not named. FCS reports each. The
    /// names of a case's fields are not read.
    Unchecked,
    /// As the argument of a function from exactly the fields' types, which is
    /// applied as any other is.
    Function,
}

/// What an application spine applies: an expression in function position, or
/// the operator of an infix application.
enum SpineHead {
    Callee(Expr),
    Operator(Expr),
}

impl<'a> Gen<'a> {
    /// Type a **modelled** (non-infix) function application `f x`, returning its
    /// **result** variable `r`. It generates the application's constraints but
    /// records **no** node — the caller decides emission, since whether the node
    /// is emitted depends on position: a top-level application in a synth
    /// position emits `r`, but an application in the **function position** of
    /// an outer application does not (FCS collapses a curried spine into one
    /// typed node at the whole application — confirmed by probing the `types`
    /// oracle).
    ///
    /// The application is checked in FCS's order (`TcExprThen`, `Propagate`):
    /// the curried spine `f a1 … an` is collected — through applications and
    /// an infix operator, not through parentheses, which FCS checks as an
    /// expression of their own — and its head synthesized ([`Self::infer_callee`],
    /// no node). Then, before any argument is checked, its type is split into
    /// `d1 -> … -> dn -> r` by genuine equalities (applying a value forces a
    /// function shape), and `r` is related to what the application's context
    /// expects ([`Self::relate`]); only then is each argument checked against
    /// its domain, left to right ([`Self::infer_arg`]). So an argument that is
    /// itself an application, `g (singleton y)`, has its result related to
    /// `g`'s domain before `y` is checked.
    ///
    /// Application does **not** mark the binding incomplete: the construct is
    /// modelled. An argument that fails to walk does, in its own arm.
    pub(super) fn infer_app(
        &mut self,
        scope: &mut Scope,
        app: &AppExpr,
        expected: Expected,
    ) -> Inferred {
        let Some(func) = app.func() else {
            return Inferred::untyped(self.decline_expected(scope, Incomplete::Recovery));
        };
        let Some(arg) = app.arg() else {
            return Inferred::untyped(self.decline_expected(scope, Incomplete::Recovery));
        };
        // Asked first: a prefix operator (`-a`) is a bare `LONG_IDENT_EXPR`
        // callee, which is otherwise read as a member access. The built-in
        // application relates its own result.
        if let Some(r) = self.builtin_application(scope, &func, &arg, expected) {
            return r;
        }
        // A **method call** `recv.Method(args)` is an application whose callee
        // is a member access. A module-qualified function (`List.map f`,
        // `(List.map) f`) is a value, applied with value semantics, not a
        // method call.
        if self.is_method_call(&func) {
            return self.infer_method_call(scope, &func, &arg, expected);
        }
        let mut args = vec![arg];
        let mut head = func;
        let head = loop {
            match head {
                Expr::App(ref inner) if inner.is_infix() => {
                    let (Some(op), Some(lhs)) = (inner.func(), inner.arg()) else {
                        return Inferred::untyped(
                            self.decline_expected(scope, Incomplete::Recovery),
                        );
                    };
                    args.push(lhs);
                    break SpineHead::Operator(op);
                }
                Expr::App(ref inner) if self.continues_spine(inner) => {
                    let (Some(f), Some(a)) = (inner.func(), inner.arg()) else {
                        return Inferred::untyped(
                            self.decline_expected(scope, Incomplete::Recovery),
                        );
                    };
                    args.push(a);
                    head = f;
                }
                _ => break SpineHead::Callee(head),
            }
        };
        args.reverse();
        // A union case applied to its one argument relates its result by a
        // relation FCS does not recover from (`UnifyOverallType` in
        // `TcUnionCaseOrExnCaseOrActivePatternResultItemThen`): when it fails,
        // the fields are never checked ([`Self::apply`]).
        let case = match &head {
            SpineHead::Callee(callee) => self.case_application(callee, &args[0]),
            SpineHead::Operator(_) => None,
        };
        if case == Some(CaseApplication::Unchecked) {
            // FCS abandons the application at the error, so what it knows of
            // the types around it afterwards is not known here.
            scope.mark_incomplete(Incomplete::CaseArgument);
        }
        // What the head records — a lambda's node and its body's — FCS keeps
        // only where the head is applicable to every argument: it rejects an
        // application of a non-function whole, keeping nothing inside it. So
        // it is kept only where the head is typed and shown to split over
        // every argument.
        let head_mark = self.out.mark();
        let tf = match head {
            SpineHead::Operator(op) => self.operator_value(scope, &op),
            SpineHead::Callee(callee) => match self.applied_as_a_function(&callee, case) {
                Some(at) => self.nonlocal_value_or_incomplete(scope, at, Use::Value),
                None => self.infer_callee(scope, &callee),
            },
        };
        let applied = tf.map(|tf| self.apply(scope, tf, &args, expected, case));
        if !matches!(applied, Some((_, _, true))) {
            self.out.discard_since(head_mark);
        }
        match applied {
            Some((r, d, _)) => Inferred::typed(r, d),
            // The head's walk recorded why it is not typed.
            None => Inferred::untyped(self.decline_expected_propagated(scope)),
        }
    }

    /// The range that names a union case in `e`, a bare case by name or by
    /// qualified path.
    fn case_name(&self, e: &Expr) -> Option<TextRange> {
        let at = match e {
            Expr::Ident(ident) => ident.ident().map(|t| t.fcs_range()),
            Expr::LongIdent(li) => self.module_value_path(li),
            _ => None,
        };
        at.filter(|&at| self.is_case_at(at))
    }

    /// The range that names the union case `callee` where `case` reads it as a
    /// function: a value of its own, whose parameter is exactly the fields'
    /// types ([`Self::case_use`]).
    fn applied_as_a_function(
        &self,
        callee: &Expr,
        case: Option<CaseApplication>,
    ) -> Option<TextRange> {
        (case == Some(CaseApplication::Function))
            .then(|| self.case_name(&unparenthesize(callee.clone())?))
            .flatten()
    }

    /// How FCS reads `arg`, the first argument of the spine that `callee` heads
    /// (`FittedArgs` in `TcUnionCaseOrExnCaseOrActivePatternResultItemThen`),
    /// or `None` if `callee` names no case and no `exception` constructor with
    /// fields inference can count.
    ///
    /// A case of one field is applied to it whatever `arg` is, unless it is
    /// named. One of several is applied to them only where `arg` is written as
    /// a tuple, in one pair of parentheses at most. A case named in parentheses
    /// is always a function.
    fn case_application(&self, callee: &Expr, arg: &Expr) -> Option<CaseApplication> {
        let named = unparenthesize(callee.clone())?;
        let fields = match self.case_name(&named) {
            Some(at) => Some(self.facts.case_at(at).ok()?.1.fields.len()),
            None => {
                let Expr::Ident(ident) = &named else {
                    return None;
                };
                self.facts.exception_fields_at(ident.ident()?.fcs_range())?
            }
        };
        if fields == Some(0) {
            return None;
        }
        // Whatever its fields are, known or not.
        if matches!(callee, Expr::Paren(_)) {
            return Some(CaseApplication::Function);
        }
        let Some(fields) = fields else {
            return Some(CaseApplication::Unchecked);
        };
        let written = match arg {
            Expr::Paren(p) => p.inner(),
            _ => Some(arg.clone()),
        };
        let (count, named) = match &written {
            Some(Expr::Tuple(t)) if !t.is_struct() => {
                (tuple_width(t), t.elements().any(|e| may_name_a_field(&e)))
            }
            Some(e) => (1, may_name_a_field(e)),
            None => (1, false),
        };
        Some(match (fields, count) {
            (1, _) if named => CaseApplication::Unchecked,
            (1, _) => CaseApplication::Fields,
            (_, 1) => CaseApplication::Function,
            (fields, count) if fields == count && !named => CaseApplication::Fields,
            _ => CaseApplication::Unchecked,
        })
    }

    /// Whether the application `inner`, in the function position of another,
    /// is a link of the same curried spine — a plain value application, as
    /// opposed to a bracket indexer, a method call or a built-in operator's
    /// application, which are checked as expressions of their own.
    fn continues_spine(&self, inner: &AppExpr) -> bool {
        if inner.is_infix() || inner.is_bracket_indexer() {
            return false;
        }
        let (Some(func), Some(arg)) = (inner.func(), inner.arg()) else {
            return false;
        };
        !self.is_method_call(&func) && !self.is_builtin_application(&func, &arg)
    }

    /// Whether an application whose function position is `func` is a method
    /// call: a member access that is not a module-qualified value.
    fn is_method_call(&self, func: &Expr) -> bool {
        let module_value = matches!(
            unparenthesize(func.clone()),
            Some(Expr::LongIdent(li)) if self.module_value_path(&li).is_some()
        );
        !module_value && is_member_access_callee(func)
    }

    /// Apply a synthesized function `tf` to `args` in FCS's order: split its
    /// type over every argument, relate the result to `expected`, then check
    /// each argument against its domain — unless `tf` is a `case` whose fields
    /// FCS does not check, or whose result, alone, is not known to be what is
    /// expected of it.
    ///
    /// The second is so where their equality fails. FCS then tries to convert
    /// the result, to `obj`, to an interface, or by an `op_Implicit` of either
    /// type, and checks the fields if it can. That is not modelled, so nothing
    /// is said of the fields and the prefix ends.
    ///
    /// Returns the result variable, the proof that `expected` was related to
    /// it, and whether `tf` is shown to split over every argument: each split
    /// unified, where FCS's `UnifyFunctionType` succeeds too.
    fn apply(
        &mut self,
        scope: &mut Scope,
        tf: TyVid,
        args: &[Expr],
        expected: Expected,
        case: Option<CaseApplication>,
    ) -> (TyVid, Discharged, bool) {
        let tys = self.solver.tys;
        let mut f = tf;
        let mut shaped = true;
        let mut domains = Vec::with_capacity(args.len());
        for _ in args {
            let from = self.solver.table.mark();
            let d = self.solver.table.fresh();
            let r = self.solver.table.fresh();
            // Genuinely true: applying `f` forces it to a function shape. But
            // a tainted unbound `f` (an earlier binding's open value, say) has
            // a type FCS may know: it is not given this shape, and what the
            // shape would relate is tainted with it. A tainted `f` that has
            // a function shape already splits by unions, which bind nothing
            // tainted.
            let fr = self.solver.table.resolve(tys.var(f));
            if scope.complete
                && matches!(tys.kind(fr), TyKind::Var(_))
                && self.solver.table.touches_taint(fr)
            {
                self.taint(scope, tys.var(d));
                self.taint(scope, tys.var(r));
                shaped = false;
            } else {
                let own = self.own_since(from);
                let split = self.eq(scope, tys.var(f), tys.fun(tys.var(d), tys.var(r)), own);
                shaped &= split == Equated::Unified;
            }
            domains.push(d);
            f = r;
        }
        let (decision, discharged) = self.relate(scope, f, expected);
        let abandoned = match case {
            Some(CaseApplication::Unchecked) => true,
            Some(CaseApplication::Fields) => {
                let failed = args.len() == 1 && decision == Some(Decision::Failed);
                if failed && scope.complete {
                    scope.mark_incomplete(Incomplete::CaseConversion);
                }
                failed
            }
            Some(CaseApplication::Function) | None => false,
        };
        if abandoned {
            return (f, discharged, shaped);
        }
        for (arg, d) in args.iter().zip(domains) {
            let _ = self.infer_arg(scope, arg, d);
        }
        (f, discharged, shaped)
    }

    /// Check an application's argument against its domain `d`
    /// ([`Expected::Known`]): the relation is taken where FCS takes it inside
    /// the argument ([`Self::infer_expr`]).
    pub(super) fn infer_arg(&mut self, scope: &mut Scope, arg: &Expr, d: TyVid) -> Option<TyVid> {
        self.infer_expr(scope, arg, Expected::Known(d)).var()
    }

    /// The type variable of an infix operator's value, as [`Self::infer_callee`]
    /// gives an applied name's: the resolver decides which definition the
    /// token names, so a shadowing one — in this file, in an opened module,
    /// spelled as the compiled name (`op_PipeRight`) — is the operator, and
    /// FSharp.Core's is reached only when nothing shadows it.
    ///
    /// - **An in-file binder** is an applied value like any other
    ///   ([`Self::value_use`]).
    /// - **An assembly's operator** — a member of one of its F# modules — is a
    ///   use of an assembly value ([`Self::nonlocal_value_use`]). Only a
    ///   signature with no constraint on any type parameter qualifies:
    ///   instantiating a constrained one as a plain variable would claim a
    ///   constraint is modelled that is not, which is what walk-completeness
    ///   rests on.
    /// - **A preceding file's operator** is a use of the type that file
    ///   published for it ([`Self::nonlocal_value_use`]).
    ///
    /// Anything else — a deferred lookup, a signature that does not carry
    /// over, a preceding file's operator it published no type for — declines,
    /// marking the binding incomplete with the reason.
    fn operator_value(&mut self, scope: &mut Scope, op: &Expr) -> Option<TyVid> {
        let tok = match op {
            Expr::LongIdent(li) => li.long_ident().and_then(|li| {
                let mut idents = li.idents();
                match (idents.next(), idents.next(), li.active_pat_names().next()) {
                    (Some(tok), None, None) => Some(tok),
                    _ => None,
                }
            }),
            _ => None,
        };
        let Some(tok) = tok else {
            scope.mark_incomplete(Incomplete::CalleeShape(op.syntax().kind()));
            return None;
        };
        if let Some(def) = self.facts.def_at(tok.fcs_range()) {
            if self.declines_use(scope, def) {
                return None;
            }
            return Some(self.value_use(scope, def));
        }
        match self.nonlocal_value_use(scope, tok.fcs_range(), Use::Applied) {
            Ok(v) => Some(v),
            Err(why) => {
                let why = match why {
                    Incomplete::AssemblyValue(FunctionTyGap::Constrained) => {
                        Incomplete::Operator(OperatorGap::Constrained)
                    }
                    Incomplete::AssemblyValue(_) => Incomplete::Operator(OperatorGap::Signature),
                    // A preceding file's operator, untyped there: its own reason.
                    preceding @ Incomplete::PrecedingValue(_) => preceding,
                    _ => Incomplete::Operator(OperatorGap::Unresolved),
                };
                scope.mark_incomplete(why);
                None
            }
        }
    }

    /// Synthesize the **function position** of an application, returning its type
    /// variable **without recording an expression node** (Stage 3.2c-3). FCS emits
    /// no typed node at a bare function-position use (`f` in `f x`, `add` in
    /// `add true false`) — only at the whole application — so emitting one would key
    /// a type at a range where FCS has no node and fail the differential. The callee
    /// spine is:
    ///
    /// - **A value/function reference** ([`Expr::Ident`]): resolve it; a
    ///   generalised binder instantiates its scheme afresh, a plain in-file binder
    ///   contributes its variable (poisoned if it is an *environment* reference, as
    ///   in [`Self::infer_construct`]'s ident arm). No node is emitted.
    /// - **Parentheses** ([`Expr::Paren`]): transparent — peel and recurse.
    /// - **A nested application** (curried `f x y` = `App(App(f, x), y)`): the inner
    ///   `App(f, x)` is itself a callee, so recurse through [`Self::infer_app`]-style
    ///   logic with its own node emission suppressed (an inner curried application
    ///   carries no FCS node either).
    ///
    /// - **A lambda** ([`Expr::Fun`]): checked as an expression of its own,
    ///   synthesized, its node recorded ([`Self::infer_lambda`]).
    ///
    /// Any other callee shape (an applied `DotGet`, a literal) is unmodelled ⇒
    /// incomplete, and the whole application defers.
    fn infer_callee(&mut self, scope: &mut Scope, e: &Expr) -> Option<TyVid> {
        self.out.enter_expression();
        let result = self.infer_callee_spine(scope, e);
        self.out.leave_expression();
        result
    }

    /// [`Self::infer_callee`] without the level count.
    fn infer_callee_spine(&mut self, scope: &mut Scope, e: &Expr) -> Option<TyVid> {
        match e {
            Expr::Paren(p) => {
                let Some(inner) = p.inner() else {
                    scope.mark_incomplete(Incomplete::Recovery);
                    return None;
                };
                self.infer_callee(scope, &inner)
            }
            // A nested (curried) application in function position: type it as an
            // application whose residual `r` is the callee type, recording **no**
            // node ([`Self::infer_app`] never emits — an inner curried application
            // carries no FCS node either). It still pushes its own
            // `Eq(tf, Fun(d, r))` and checks its argument. A bracket-indexer
            // `App` in the callee spine is unmodelled (⇒ the catch-all below
            // marks incomplete and the whole application defers).
            Expr::App(inner) if !inner.is_infix() && !inner.is_bracket_indexer() => {
                self.infer_app(scope, inner, Expected::Synth).var()
            }
            // A value/function reference: mirror the ident arm's resolution, but
            // *do not* emit a node.
            Expr::Ident(ident) => {
                let Some(tok) = ident.ident() else {
                    scope.mark_incomplete(Incomplete::Recovery);
                    return None;
                };
                let def = self
                    .facts
                    .def_at(tok.fcs_range())
                    .filter(|_| !self.facts.own_union_case_at(tok.fcs_range()));
                let Some(def) = def else {
                    return self.nonlocal_value_or_incomplete(scope, tok.fcs_range(), Use::Applied);
                };
                if self.declines_use(scope, def) {
                    return None;
                }
                Some(self.value_use(scope, def))
            }
            // A lambda applied where it is written (`(fun x -> …) a`): FCS
            // checks it against a fresh type before the arguments, keeping
            // its node and its body's, as for any expression in function
            // position that is not a name.
            Expr::Fun(_) => self.infer_expr(scope, e, Expected::Synth).var(),
            // A module-qualified value (`List.map f`).
            Expr::LongIdent(li) => match self.module_value_path(li) {
                Some(whole) => self.nonlocal_value_or_incomplete(scope, whole, Use::Applied),
                None => {
                    scope.mark_incomplete(Incomplete::CalleeShape(e.syntax().kind()));
                    None
                }
            },
            _ => {
                scope.mark_incomplete(Incomplete::CalleeShape(e.syntax().kind()));
                None
            }
        }
    }
}

/// Whether an application's callee is a **member access** — the shape a method
/// call `recv.Method(args)` has in function position (Stage 3.3d). A dotted
/// `LONG_IDENT_EXPR` (`s.M`) or a `DOT_GET_EXPR` (`"hi".M`) callee routes to
/// method typing; parentheses are transparent. Any other callee (a bare value
/// `f`, `(+)` or `(|P|_|)`, a nested application) is an ordinary value
/// application. Pure classification (no
/// side effects), so [`Gen::infer_app`] can commit to the method path only when it
/// applies; [`Gen::method_callee`] then does the resolution and may still defer.
fn is_member_access_callee(e: &Expr) -> bool {
    match e {
        // A single segment — an operator or active-pattern name in
        // parentheses, `(+)` or `(|P|_|)` — names a value, and so does a path
        // through an active-pattern segment: neither is a member access. A
        // single segment with a dot after it (`y.(0, p)`, recovered with its
        // member unwritten) is one.
        Expr::LongIdent(li) => li.long_ident().is_some_and(|l| {
            l.active_pat_names().next().is_none()
                && (l.idents().nth(1).is_some() || has_trailing_dot(&l))
        }),
        Expr::DotGet(_) => true,
        Expr::Paren(p) => p
            .inner()
            .is_some_and(|inner| is_member_access_callee(&inner)),
        _ => false,
    }
}
