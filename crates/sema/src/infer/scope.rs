//! [`Scope`]: one module-level binding's state, from [`Gen::enter_scope`] to
//! [`Gen::close_scope`].

use super::*;

/// The state of one module-level binding's walk and solve: FCS's
/// generalisation scope. [`Gen::enter_scope`] builds one at the binding's
/// start, every walk and solve step of that binding is handed it, and
/// [`Gen::close_scope`] consumes it at the binding's end, recording its census
/// entry or not. Nothing outside a binding holds one, so no step can read
/// another binding's state.
///
/// Not `Clone`: a binding has exactly one.
pub(super) struct Scope {
    /// The vid mark taken at the binding's start — the boundary between this
    /// binding's own variables and *environment* variables inherited from
    /// earlier bindings. Generalisation refuses to quantify an inherited-open
    /// variable ([`Gen::generalise`]), and a decision applies the same
    /// discipline: it may bind only open variables created in this binding
    /// ([`Gen::touches_opaque`]), never retro-ground an earlier binder's
    /// still-open variable (whose type FCS fixed at *its* binding, e.g.
    /// `let g = id` staying `'a -> 'a` under a later `g 1`).
    pub(super) mark: u32,
    /// [`Emissions::mark`] at the binding's start.
    pub(super) emissions: EmissionMark,
    /// Whether the binding's prefix is **faithful**: everything walked so far
    /// is modelled, so the table holds what FCS's does at this point in its
    /// checking order, but for its tainted classes ([`Gen::taint`]). Cleared,
    /// never to be set again, by any unmodelled sub-expression or pattern, a
    /// declined access, and a unification that fails with an open variable
    /// ([`Self::mark_incomplete`]). A decision ([`Gen::decide`]) is taken only
    /// while it holds. At the binding's end it says the whole binding is
    /// complete, which generalisation needs — the proof that every constraint
    /// FCS has on its open variables is one we modelled.
    pub(super) complete: bool,
    /// Why the binding is incomplete, in the order the walk found out: its
    /// census entry ([`InferredFile::incompleteness`]).
    pub(super) reasons: Vec<Incomplete>,
    /// The poison set (Stage 3.2c-2c): the raw variables of every check-mode
    /// [`Gen::infer_expr`] call (the expected and the returned var), whose
    /// cross-relation this stage drops. At generalisation its one-step closure
    /// (resolve each, take every var in the resolved term) gives the variables
    /// that may *not* be quantified — FCS's dropped relation could have
    /// grounded them.
    pub(super) poison: Vec<TyVid>,
    /// The binding's named parameters, as registered, in head order: what
    /// [`Gen::function_type`] owns and [`Gen::withhold_if_not_rigid`]
    /// withholds with the function.
    pub(super) binding_params: Vec<DefId>,
    /// The names the binding's `match` patterns and lambda parameters bind.
    /// FCS never generalises either, so each is this binding's own
    /// monomorphic variable, used as a parameter is ([`Gen::value_use`]): not
    /// another binding's opaque one.
    pub(super) pattern_locals: HashSet<DefId>,
    /// [`Solver::constraint_mark`] at the binding's start: the binding's
    /// per-variable constraints are those recorded since
    /// ([`Gen::constrained_scheme_use`]), and its checks read those alone —
    /// a decision or equality ([`Solver::unify_checked`]) and the check once
    /// the binding is solved ([`Gen::check_constraints`]).
    pub(super) constraints: ConstraintMark,
    /// The binding's parameters whose annotation mentions one of the head's
    /// implicitly scoped type variables ([`Gen::open_head_typars`]).
    pub(super) typar_params: HashSet<DefId>,
    /// Of the head's type variables ([`Gen::open_head_typars`]), those it declares
    /// (`let f<'a> …`), in declaration order: rigid, so each must end the
    /// binding a distinct unbound variable ([`Gen::rigid_typars_hold`]).
    pub(super) rigid_typars: Vec<TyVid>,
    /// Whether the binding's head declares type variables (`let f<'a> …`),
    /// whether or not [`Gen::open_head_typars`] reads them.
    pub(super) declares_typars: bool,
    /// Whether the binding, with every relation it holds applied as the
    /// equality FCS tries first, breaks a declared variable's rigidity or
    /// fails outright ([`Gen::solve`]): FCS then rejects the declaration.
    pub(super) rigid_rejected: bool,
    /// How many equalities failed to unify. A failed one is a relation FCS
    /// rejects, in an order the solver does not keep.
    pub(super) eq_failures: usize,
    /// The variables a loosened value use stands in for a parameter type other
    /// than `obj` ([`Gen::loosened`]). In FCS each is a subtype of that type, a
    /// constraint inference does not model.
    pub(super) bounded_flex: Vec<TyVid>,
    /// Whether we are inside code that F# may skip ([`Gen::walk_inside`]).
    /// [`Self::mark`] is then where that code starts, so nothing in it can fix
    /// the type of a variable from outside it. A variable that it would have
    /// fixed is tainted instead.
    pub(super) in_uncertain_code: bool,
    /// Set while we infer the first argument of a call to a named function.
    pub(super) made_for_call: Option<MadeForCall>,
    /// Whether F# knows more than we do about the type of the expression that we
    /// are inferring ([`Gen::pattern_rhs`]).
    pub(super) is_expected_unseen: bool,
    /// Whether F# may know the type of the binding's result before it checks the
    /// body, when we don't ([`Gen::member_body`]).
    pub(super) may_have_a_known_result: bool,
}

/// The variables that were made for a call. Nothing has fixed one of those
/// before F# comes to the call's first argument, even if the prefix has ended.
#[derive(Debug, Clone, Copy)]
pub(super) struct MadeForCall {
    /// They are the variables made since this mark.
    pub(super) from: u32,
    /// Those made since this one come from splitting the function's own type
    /// into that of its parameter and that of its result. The argument can fix
    /// one of those, if it uses the function too: `p 1` does in `p (if p 1 then
    /// …)`. The ones before belong to this use of a generic function, and nothing
    /// else can refer to them.
    pub(super) split: u32,
}

/// Whether a closed [`Scope`]'s census entry is recorded
/// ([`Gen::close_scope`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Census {
    /// The binding was walked: its reasons are one entry of
    /// [`InferredFile::incompleteness`], empty if it was complete.
    Record,
    /// The binding turned out not to be walked here, and not for a reason the
    /// census counts, so it has no entry — each counted binding is counted
    /// once.
    Discard,
}

impl Scope {
    /// Mark the binding **walk-incomplete** — some sub-expression or pattern
    /// is not fully modelled, so the binding must not generalise (Stage
    /// 3.2c-2c). Ground emission is unaffected.
    pub(super) fn mark_incomplete(&mut self, why: Incomplete) {
        self.complete = false;
        self.reasons.push(why);
    }

    /// How many reasons the census entry holds — the mark a sub-walk's
    /// [`Self::mark_consequence`] compares against.
    pub(super) fn reasons_recorded(&self) -> usize {
        self.reasons.len()
    }

    /// Mark the binding incomplete for a reason that may be only the
    /// *consequence* of a sub-walk: a local or statement left open, a method
    /// callee that did not synthesize. If the sub-walk begun at `recorded`
    /// already recorded a reason, that is the cause, and `why` is not counted
    /// again — so "the only observed reason" counts what modelling one
    /// construct could unlock, not its downstream effects.
    pub(super) fn mark_consequence(&mut self, recorded: usize, why: Incomplete) {
        if self.reasons_recorded() > recorded {
            self.mark_incomplete_propagated();
        } else {
            self.mark_incomplete(why);
        }
    }

    /// Mark the binding incomplete where a sub-walk that returned `None` has
    /// already recorded why — so the census counts the cause once.
    pub(super) fn mark_incomplete_propagated(&mut self) {
        self.complete = false;
    }

    /// Whether `def` is a **parameter of the binding** — one collected by
    /// [`Gen::param_var`] into [`Self::binding_params`] for this function head. A use
    /// of such a parameter is generalisable (its variable is a genuine local of
    /// this binding); a use of any *other* in-file binder is an environment
    /// reference this stage must not quantify (Stage 3.2c-2c). The list is one
    /// entry per simple parameter, so the linear scan is cheap.
    pub(super) fn is_param(&self, def: DefId) -> bool {
        self.binding_params.contains(&def)
    }
}

impl<'a> Gen<'a> {
    /// A fresh [`Scope`] for a binding starting now: its vid mark and emission
    /// mark are taken here, so it must be entered before any of the binding's
    /// variables is allocated or any of its nodes emitted.
    pub(super) fn enter_scope(&mut self) -> Scope {
        self.solver.table.start_binding();
        Scope {
            mark: self.solver.table.mark(),
            emissions: self.out.mark(),
            constraints: self.solver.constraint_mark(),
            complete: true,
            reasons: Vec::new(),
            poison: Vec::new(),
            binding_params: Vec::new(),
            pattern_locals: HashSet::default(),
            typar_params: HashSet::default(),
            rigid_typars: Vec::new(),
            declares_typars: false,
            rigid_rejected: false,
            eq_failures: 0,
            bounded_flex: Vec::new(),
            in_uncertain_code: false,
            made_for_call: None,
            is_expected_unseen: false,
            may_have_a_known_result: false,
        }
    }

    /// End the binding `scope` was entered for, recording its census entry
    /// ([`InferredFile::incompleteness`]) as `census` says. Everything else the
    /// scope held ends with it.
    pub(super) fn close_scope(&mut self, scope: Scope, census: Census) {
        match census {
            Census::Record => self.out.census(scope.reasons),
            Census::Discard => {}
        }
    }
}
