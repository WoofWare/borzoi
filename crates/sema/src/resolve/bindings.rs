//! `let`-binding processing: interning, scheduling, and RHS resolution.

use crate::FcsRange as _;
use borzoi_assembly::{AbbreviationTarget, EntityKind, FSharpConstraints, MemberMeasures};
use borzoi_cst::syntax::{
    AppType, AstNode, Binding, Expr, LetDecl, LetOrUseExpr, Pat, SyntaxKind, TextRange,
    TupleSegment, Type,
};

use crate::assembly_env::EntityHandle;
use crate::binders::{BinderRole, PatternName, pattern_names};
use crate::def::{Def, DefId, DefKind, id_text};
use crate::diagnostics::{SemaDiagnostic, SemaDiagnosticKind};
use crate::hash::HashSet;

use super::model::{CaseAttributes, ExportedItem, ItemId, Resolution};
use super::state::{AliasTargets, Frame, Resolver, ScopeEntry};
use super::types::{head_typar_decls, lambda_annotates_typar, typar_occurrence};
use super::{active_pat_name_of, active_pattern_param_arity};

/// The interned binders of one top-level binding, before they are made visible.
pub(super) struct PreparedBinding {
    /// Head value binders (exported items), already interned and self-resolved.
    item_entries: Vec<ScopeEntry>,
    /// Curried-argument binders (parameter locals), already interned and
    /// self-resolved; visible only in this binding's RHS.
    param_entries: Vec<ScopeEntry>,
    /// Active-pattern *case* entries (each pointing at the recognizer), if the
    /// head is an active pattern. Empty otherwise. Added to the module frame on
    /// the same `rec` schedule as `item_entries` — before the RHSs for a `rec`
    /// group (so a `rec` recognizer's body sees its own cases as patterns), after
    /// them otherwise — and they persist for later decls.
    eager_entries: Vec<ScopeEntry>,
    /// This binding's generic parameters (`let f<'T> …`), interned once and keyed
    /// by bare `idText` name. Empty for a non-generic binding. Activated as a
    /// typar frame around the head annotations (in `prepare_binding`) and again
    /// around the RHS (in `resolve_rhss`), so a `'T` in either position resolves.
    typar_frame: Vec<(String, DefId)>,
    rhs: Option<Expr>,
}

/// One prepared block-/class-`let` binding, ready for RHS resolution: its
/// curried-parameter entries, its active-pattern case entries, its
/// generic-parameter (typar) frame (interned once, re-activated around the RHS —
/// mirrors [`PreparedBinding::typar_frame`]), and its RHS expression.
type PreparedLocalBinding = (
    Vec<ScopeEntry>,
    Vec<ScopeEntry>,
    Vec<(String, DefId)>,
    Option<Expr>,
);

impl<'a> Resolver<'a> {
    /// Process a top-level `let` / `let rec [… and …]` group. The head value
    /// binders become exported [`ItemId`]s; the curried-argument binders become
    /// [`Resolution::Local`] parameters visible only in that binding's RHS.
    ///
    /// `let rec`: every binding's items are in scope for *every* RHS in the
    /// group, so they are added to the module frame before any RHS is resolved.
    /// `let` (non-rec): no binding's items are in scope for any RHS in the
    /// group, so the RHSs are resolved first and the items added afterwards.
    /// Either way the items persist in the module frame for later decls.
    pub(super) fn module_let(&mut self, let_decl: &LetDecl) {
        let bindings: Vec<Binding> = let_decl.bindings().collect();
        // Implicit type parameters are declared only for a lone, non-`rec`
        // binding ([`Self::implicit_head_typars`]).
        let implicit = !let_decl.is_rec() && bindings.len() == 1;
        let prepared: Vec<PreparedBinding> = bindings
            .iter()
            .map(|b| self.prepare_binding(b, implicit))
            .collect();

        // A *module-level* active pattern (a binding with case entries) is a
        // value-namespace member an `open` of this module brings into pattern
        // scope but `open_module_values` does not enumerate, so opening this module
        // may shadow earlier opens (see [`Self::modules_with_hidden_values`]).
        if prepared.iter().any(|p| !p.eager_entries.is_empty()) {
            self.note_hidden_value_module(self.lexical.container_path.to_vec());
        }

        // Active-pattern cases follow the same `rec` discipline as ordinary value
        // binders (added alongside [`Self::add_items`]): a `rec` recognizer's
        // cases are in scope for every RHS in the group, a non-`rec` one's are
        // not — FCS resolves a case used as a *pattern* in the recognizer's own
        // non-`rec` body as a fresh variable, not the case. Either way they
        // persist in the module frame for later decls.
        let is_rec = let_decl.is_rec();
        if is_rec {
            self.add_eager_entries(&prepared);
            self.add_items(&prepared);
            self.resolve_rhss(&prepared);
        } else {
            // A non-`rec` group's binders are not in scope in any of its RHSs, yet
            // `prepare_binding` has already eagerly interned them into `self.items`.
            // Mark them *pending* so the value-shadow check ignores them while the
            // RHSs resolve — a binding's own qualified self-reference must reach the
            // earlier definition, not the not-yet-in-scope binder (Gap B).
            let pending: HashSet<ItemId> = prepared
                .iter()
                .flat_map(|p| p.item_entries.iter())
                .filter_map(|e| match e.resolution {
                    Resolution::Item(id) => Some(id),
                    _ => None,
                })
                .collect();
            self.with_pending_items(pending, |r| r.resolve_rhss(&prepared));
            self.add_eager_entries(&prepared);
            self.add_items(&prepared);
        }
    }

    /// Create the binders of one top-level binding's head pattern: head values
    /// become interned items (with their self-resolution recorded), curried
    /// arguments become interned parameter locals (likewise). Nothing is pushed
    /// into a scope yet — the caller controls visibility timing.
    pub(super) fn prepare_binding(&mut self, binding: &Binding, implicit: bool) -> PreparedBinding {
        // Attribute *presence* on the binding — `let [<Literal>] x` (leading
        // `ATTRIBUTE_LIST` children of the `BINDING`) or the pre-`let` form
        // `[<Literal>] let x` (leading children of the enclosing `LET_DECL`).
        // A multi-`and` decl's pre-`let` run over-approximates onto every
        // binding of the group — FCS attaches it to the first only, but the
        // flag only ever widens a pattern-position *defer*, never a commit.
        let attributed = binding.attributes().next().is_some()
            || binding.syntax().parent().is_some_and(|p| {
                p.kind() == SyntaxKind::LET_DECL
                    && p.children().any(|c| c.kind() == SyntaxKind::ATTRIBUTE_LIST)
            });
        let mut item_entries = Vec::new();
        let mut param_entries = Vec::new();
        let mut eager_entries = Vec::new();
        // A generic binding head (`let f<'T> (x: 'T) : 'T = …`) declares typars
        // scoped to this binding's annotations *and* its RHS. Intern them once
        // and activate the frame around the head-pattern / return-type resolution
        // below; `resolve_rhss` re-activates the stored frame around the RHS.
        let typar_decls = binding.pat().as_ref().and_then(head_typar_decls);
        let typar_frame = typar_decls
            .as_ref()
            .map(|d| self.intern_typars(d))
            .unwrap_or_default();
        let pushed_typars = !typar_frame.is_empty();
        if pushed_typars {
            self.lexical.typar_scopes.push(typar_frame.clone());
        }
        // A lambda in the body may move the list's parameters
        // ([`lambda_annotates_typar`]), the `when` clause's subjects with them.
        if let Some(d) = &typar_decls
            && !lambda_annotates_typar(binding.syntax())
        {
            self.resolve_typar_constraints(d);
        }
        if let Some(head) = binding.pat() {
            // Type annotations in the head (`let f (x : T) = …`) name types, not
            // value binders, so they are resolved separately from the binders.
            // The *let-head* variant: an applied single-segment `LongIdent` here is
            // the function being defined (`let DivBy x = x`), never an
            // active-pattern use, so its args are not split (which would drop a
            // genuine parameter).
            self.resolve_let_head_pat_types(&head);
            // An active-pattern head (`let (|Even|Odd|) … = …`) is not an ordinary
            // binder: intern the recognizer + case tokens and collect the case
            // *entries* (each pointing at the recognizer). These are "eager" — in
            // scope for every RHS in the group (a total active pattern constructs
            // its own cases in its body) and for later decls — so the caller adds
            // them before resolving any RHS. The curried args, if any, still bind
            // as parameters through the ordinary binders walk below (the
            // active-pattern head itself contributes no binder there).
            if let Some(apn) = active_pat_name_of(&head) {
                let arity = active_pattern_param_arity(&head);
                // A `let private (|Even|Odd|)` scopes its cross-file case handle to
                // its container, exactly as a `let private` value / `private` case
                // does (`export_access_root_len`).
                let is_private = super::decls::header_is_private(binding.syntax());
                eager_entries = self.define_active_pattern(&apn, true, arity, is_private);
            }
            // `resolve_let_head_pat_types` has run the active-pattern split, so
            // `excluded_param_ranges` names this head's argument *expressions*
            // (see `pattern_locals`). Bound before the loop so the borrow ends.
            let names = pattern_names(
                &head,
                BinderRole::Let,
                &self.index.excluded_param_ranges,
                self.assemblies,
            );
            let mut aliases = AliasTargets::default();
            for pat_name in names {
                // An or-pattern's later alternative re-spelling a name the first
                // already bound (`let (A v | B v) = …`): one binding, so this
                // occurrence is a *use* of it — no interning, no export, no second
                // scope entry.
                // An active-pattern *parameter* argument (`let (Scale divisor) =
                // …`): the shape-keyed split (run by `resolve_pat_types` above) has
                // resolved it as an expression and excluded its range. Skip it
                // whichever kind it is — before the alias and `provisional`
                // branches — leaving that expression resolution intact and no
                // scope entry.
                if self.index.excluded_param_ranges.contains(&pat_name.range()) {
                    continue;
                }
                // Under a qualified pattern head the walk could not resolve
                // (`let f (Q.R x) = …`), or a head it withdrew
                // (`Self::withheld`): declined, as in `pattern_locals`. Not a
                // module value the deconstruction exports (`let (Q.R x) = …`),
                // nor an alias of one: a declined export would have to decline
                // through every `open` of its module too, which the export
                // model cannot say, so the walk would commit an open's earlier
                // binding of the name in its place. It is committed, and that
                // is right wherever the head is a constructor. Under a
                // qualified head that does not resolve FCS binds nothing, in
                // code that does not compile; under a withdrawn head that is
                // really a parameterised active pattern the name is an
                // argument, so the commit is wrong in code that compiles (the
                // `module_deconstruction_before_open` row of
                // `test_support::unread_reference_rows` pins it).
                let kind = match &pat_name {
                    PatternName::Binder(def) => Some(def.kind),
                    PatternName::Alias { .. } => None,
                };
                let exported = match &pat_name {
                    PatternName::Binder(def) => {
                        matches!(def.kind, DefKind::Value { .. }) && !def.provisional
                    }
                    PatternName::Alias { binder, .. } => {
                        matches!(aliases.resolution_of(*binder), Some(Resolution::Item(_)))
                    }
                };
                if let Some(mask) = (!exported)
                    .then(|| self.undecided_pattern_name(&pat_name))
                    .flatten()
                {
                    if let Some(mask) = mask {
                        if matches!(kind, Some(DefKind::Value { .. })) {
                            item_entries.push(mask);
                        } else {
                            param_entries.push(mask);
                        }
                    }
                    continue;
                }
                let def = match pat_name {
                    PatternName::Alias { range, binder } => {
                        if let Some(res) = aliases.resolution_of(binder) {
                            self.record_or_pattern_alias(range, res);
                        }
                        continue;
                    }
                    PatternName::Binder(def) => def,
                };
                // Provisional maybe-var head (`None` in `let (x, None) = …`,
                // `let f None = …`): a constructor-shaped head naming a known
                // union case in scope is a case *reference*, so resolve it;
                // otherwise decline (drop) — a genuine maybe-var head stays
                // unrecorded. It still hides any enclosing value of its name,
                // since FCS binds it as a variable. See the module-level
                // "Provisional pattern heads" note.
                if def.provisional {
                    let name = self.assemblies.names().text(def.name());
                    if let Some(mask) = self.resolve_provisional_case_head(name, def.range) {
                        if matches!(def.kind, DefKind::Value { .. }) {
                            item_entries.push(mask);
                        } else {
                            param_entries.push(mask);
                        }
                    }
                    continue;
                }
                let table = self.assemblies.names();
                let (name_id, name) = (def.name(), table.text(def.name()));
                let range = def.range;
                let is_value = matches!(def.kind, DefKind::Value { .. });
                let id = self.intern(def);
                if is_value {
                    // Project-global handle: this file's items occupy the
                    // contiguous range starting at `item_base`.
                    let item_idx = self.out.items.len();
                    let item_id = ItemId::new(self.item_base as usize + item_idx);
                    let decl_path = self.decl_path(&[name]);
                    let qualified = self.value_export_path(&decl_path);
                    self.out.items.push(ExportedItem {
                        name: self.export_name(id),
                        qualified,
                        id: item_id,
                        def: super::model::ExportDef::Own(id),
                        case: None,
                        // Own `let private` modifier narrows to the value's own
                        // container; otherwise it inherits any `private` enclosing
                        // module (see `export_access_root_len` / `access_floor`).
                        // This keeps the collapse recovery from committing an
                        // inaccessible value to an outside `open`.
                        access_root_len: self.export_access_root_len(
                            super::decls::header_is_private(binding.syntax()),
                        ),
                        repr_access_root: None,
                        attributed,
                        case_attributes: CaseAttributes::default(),
                        under_attributed_module: self.scope.attributed_module.is_some(),
                    });
                    // The export-decl-list twin of the `ExportedItem` push: an
                    // ordinary `let` value (no case, no type-qualified path). Its
                    // `value_exports` row derives from the referenced item.
                    self.push_export_decl(
                        decl_path,
                        range.start(),
                        super::model::ExportDeclKind::Item {
                            item: Some(item_idx),
                            type_qualified: None,
                        },
                    );
                    let res = Resolution::Item(item_id);
                    self.record(range, res);
                    aliases.interned(range, res);
                    let mut entry =
                        ScopeEntry::binding_named(name_id, res, self.scope.open_generation);
                    // A maybe-literal module-level value contests the pattern
                    // namespace as a constant pattern (see
                    // [`ScopeEntry::maybe_constant_pattern`]).
                    entry.maybe_constant_pattern = attributed;
                    item_entries.push(entry);
                } else {
                    // A curried argument of a function binding — a parameter.
                    let res = Resolution::Local(id);
                    self.record(range, res);
                    aliases.interned(range, res);
                    param_entries.push(ScopeEntry::binding_named(
                        name_id,
                        res,
                        self.scope.open_generation,
                    ));
                }
            }
        }
        // The return-type annotation (`let x : T = …`) is a type use too.
        if let Some(ret) = binding.return_type() {
            self.resolve_type(&ret);
        }
        if pushed_typars {
            self.lexical.typar_scopes.pop();
        }
        // With no explicit list, the head's own type variables, declared once
        // its annotations have resolved.
        let typar_frame = if implicit
            && typar_decls.is_none()
            && !self.scope.recursive_module_active
            && self.lexical.typar_scopes.is_empty()
        {
            self.implicit_head_typars(binding)
        } else {
            typar_frame
        };
        PreparedBinding {
            item_entries,
            param_entries,
            eager_entries,
            typar_frame,
            rhs: binding.expr(),
        }
    }

    /// Resolve an expression-level (block) `let`/`use` group — the plain
    /// (`IsBang = false`) form of `SynExpr.LetOrUse`. The same scoping as
    /// [`Self::module_let`], but the head-value binders are *locals*
    /// ([`Resolution::Local`]), interior to the enclosing expression rather than
    /// exported items: each binding's head value scopes the `LetOrUse` body, and
    /// its curried parameters scope only that binding's RHS. `let rec` puts the
    /// value binders in scope for every RHS (and the body); a plain `let`
    /// resolves the RHSs first (no binder of the group visible to any RHS).
    ///
    /// Uses `BinderRole::Let` (not the bang form's `BinderRole::Pattern`): the
    /// head is a function-binding head, so `let f a = …` binds `f` as a value
    /// and `a` as a parameter — `Pattern` would mis-read `f` as a constructor
    /// reference and never bind it.
    pub(super) fn resolve_local_let(&mut self, e: &LetOrUseExpr) {
        // `use rec` is FCS's `FS0821` (`tcBindingCannotBeUseAndRec`). It is a
        // *semantic* error FCS raises during type-checking, but a syntactically
        // decidable one — both keywords are present on the group — so it is
        // always sound to report here without any inference (see
        // [`SemaDiagnostic`]). `is_rec()` is only ever true for the plain
        // form, so the bang binder (`use!`) never trips this. Reported once per
        // group, anchored at the `use` keyword (FCS spans the whole expression).
        if e.is_use()
            && e.is_rec()
            && let Some(kw) = e.keyword()
        {
            self.out.diagnostics.push(SemaDiagnostic {
                range: kw.fcs_range(),
                kind: SemaDiagnosticKind::UseAndRec,
            });
        }

        // Per binding: the head-value binders (scope the body) and the curried
        // parameter binders (scope that binding's RHS). Each binder is interned
        // and records its own self-resolution here, regardless of visibility
        // timing — exactly as `prepare_binding` does for the module-level form.
        let (value_entries, per_binding) = self.prepare_local_bindings(e.bindings());

        // `let rec`: value binders (and active-pattern cases) visible to every RHS
        // *and* the body, so push the frame before resolving RHSs. Plain `let`:
        // RHSs resolve first (the group's binders not yet in scope — so a case
        // used as a *pattern* in a non-`rec` recognizer's own body is a fresh
        // variable, not the case, matching FCS), then the frame for the body.
        // Either way exactly one value-binder frame is left on the stack for the
        // body, popped below. The `if`/`else` (not two sequential `if`s) moves
        // `value_entries` down exactly one path.
        if e.is_rec() {
            self.lexical.scopes.push(Frame::new(value_entries));
            self.resolve_local_let_rhss(&per_binding);
        } else {
            self.resolve_local_let_rhss(&per_binding);
            self.lexical.scopes.push(Frame::new(value_entries));
        }
        if let Some(body) = e.body() {
            self.resolve_expr(&body);
        }
        self.lexical.scopes.pop();
    }

    /// Intern the binders of a `let`/`let rec` group (block-`let` or a type's
    /// class-level `let` fields) — the shared core of [`Self::resolve_local_let`]
    /// and [`Self::resolve_class_let`](super::Resolver::resolve_class_let).
    ///
    /// Returns `(value_entries, per_binding)`: the head-value binders (which the
    /// caller makes visible to the body / rest of the class) and, per binding,
    /// its curried-parameter entries, active-pattern case entries, and RHS. Each
    /// binder is interned and self-resolved here; the caller controls the `rec`
    /// visibility timing (push the value frame before or after
    /// [`Self::resolve_local_let_rhss`]).
    pub(super) fn prepare_local_bindings(
        &mut self,
        bindings: impl Iterator<Item = Binding>,
    ) -> (Vec<ScopeEntry>, Vec<PreparedLocalBinding>) {
        let mut value_entries: Vec<ScopeEntry> = Vec::new();
        let mut per_binding: Vec<PreparedLocalBinding> = Vec::new();
        for b in bindings {
            let mut params = Vec::new();
            let mut ap_cases = Vec::new();
            // This binding's generic parameters (`let f<'T> (x: 'T) = …`),
            // interned once and activated around the head annotations here, then
            // re-activated around the RHS in `resolve_local_let_rhss` — exactly as
            // the module-level `prepare_binding`. Pushing it also *shadows* an
            // enclosing same-named typar to a collision (see `lookup_typar`), so a
            // nested generic `let` never silently binds the outer parameter.
            let typar_decls = b.pat().as_ref().and_then(head_typar_decls);
            let typar_frame = typar_decls
                .as_ref()
                .map(|d| self.intern_typars(d))
                .unwrap_or_default();
            let pushed_typars = !typar_frame.is_empty();
            if pushed_typars {
                self.lexical.typar_scopes.push(typar_frame.clone());
            }
            if let Some(d) = &typar_decls
                && !lambda_annotates_typar(b.syntax())
            {
                self.resolve_typar_constraints(d);
            }
            if let Some(head) = b.pat() {
                // Annotations in the head (`let (x : T) = …`) are type uses. The
                // let-head variant suppresses the AP split for a direct
                // function-binding head (`let DivBy x = x`) — see
                // [`Self::resolve_let_head_pat_types`].
                self.resolve_let_head_pat_types(&head);
                // A local active-pattern head: intern its recognizer + cases and
                // collect the case entries among the *value* binders, so they
                // follow the same `rec` timing (in scope for the RHS only when
                // `rec`; for the body either way). The curried args still bind as
                // parameters through the ordinary binders walk below. The cases are
                // also kept per-binding (`ap_cases`) so the recognizer's own body
                // sees them as expression constructors (see [`resolve_local_let_rhss`]).
                if let Some(apn) = active_pat_name_of(&head) {
                    let arity = active_pattern_param_arity(&head);
                    // A *local* active pattern is not a module member — it exports
                    // no cross-file handle, so its `private`-ness is irrelevant.
                    ap_cases = self.define_active_pattern(&apn, false, arity, false);
                    value_entries.extend(ap_cases.iter().cloned());
                }
                let names = pattern_names(
                    &head,
                    BinderRole::Let,
                    &self.index.excluded_param_ranges,
                    self.assemblies,
                );
                let mut aliases = AliasTargets::default();
                for pat_name in names {
                    // An or-pattern alias (`let (A v | B v) = …`) is a use of the
                    // first alternative's binder, as in `prepare_binding`.
                    // An active-pattern *parameter* argument: excluded whichever
                    // kind it is, as in `prepare_binding`.
                    if self.index.excluded_param_ranges.contains(&pat_name.range()) {
                        continue;
                    }
                    // Under a qualified pattern head the walk could not
                    // resolve: declined, as in `prepare_binding`.
                    let kind = match &pat_name {
                        PatternName::Binder(def) => Some(def.kind),
                        PatternName::Alias { .. } => None,
                    };
                    if let Some(mask) = self.undecided_pattern_name(&pat_name) {
                        if let Some(mask) = mask {
                            if matches!(kind, Some(DefKind::Value { .. })) {
                                value_entries.push(mask);
                            } else {
                                params.push(mask);
                            }
                        }
                        continue;
                    }
                    let def = match pat_name {
                        PatternName::Alias { range, binder } => {
                            if let Some(res) = aliases.resolution_of(binder) {
                                self.record_or_pattern_alias(range, res);
                            }
                            continue;
                        }
                        PatternName::Binder(def) => def,
                    };
                    // Provisional maybe-var head (`None` in `let f None = …`):
                    // resolve a known union-case reference, else decline (drop),
                    // as in `prepare_binding`. A head naming no case is a
                    // variable binder in FCS, so it still hides any enclosing
                    // value of its name, as in `pattern_locals`.
                    if def.provisional {
                        let name = self.assemblies.names().text(def.name());
                        if let Some(mask) = self.resolve_provisional_case_head(name, def.range) {
                            if matches!(def.kind, DefKind::Value { .. }) {
                                value_entries.push(mask);
                            } else {
                                params.push(mask);
                            }
                        }
                        continue;
                    }
                    let name = def.name();
                    let range = def.range;
                    let is_value = matches!(def.kind, DefKind::Value { .. });
                    let id = self.intern(def);
                    let res = Resolution::Local(id);
                    self.record(range, res);
                    aliases.interned(range, res);
                    let entry = ScopeEntry::binding_named(name, res, self.scope.open_generation);
                    if is_value {
                        value_entries.push(entry);
                    } else {
                        params.push(entry);
                    }
                }
            }
            if let Some(ret) = b.return_type() {
                self.resolve_type(&ret);
            }
            if pushed_typars {
                self.lexical.typar_scopes.pop();
            }
            per_binding.push((params, ap_cases, typar_frame, b.expr()));
        }
        (value_entries, per_binding)
    }

    /// Resolve each local-let binding's RHS with that binding's curried
    /// parameters in scope (and nothing else of the group, unless a `let rec`
    /// frame is already pushed by the caller). Mirrors [`Self::resolve_rhss`].
    pub(super) fn resolve_local_let_rhss(&mut self, per_binding: &[PreparedLocalBinding]) {
        for (params, ap_cases, typar_frame, rhs) in per_binding {
            // Re-activate this binding's generic parameters so a `'T` annotation
            // inside the RHS resolves (and shadows an enclosing same-named typar).
            let pushed_typars = !typar_frame.is_empty();
            if pushed_typars {
                self.lexical.typar_scopes.push(typar_frame.clone());
            }
            self.lexical.scopes.push(Frame::new(params.clone()));
            // Mark the binding's own case names for its RHS (mirrors the
            // module-level [`resolve_rhss`]): a bare body use of the recognizer's
            // own case name declines rather than commit an outer value or the case.
            self.with_ap_body_cases(ap_cases, |r| {
                if let Some(rhs) = rhs {
                    r.resolve_expr(rhs);
                }
            });
            self.lexical.scopes.pop();
            if pushed_typars {
                self.lexical.typar_scopes.pop();
            }
        }
    }

    pub(super) fn add_items(&mut self, prepared: &[PreparedBinding]) {
        for p in prepared {
            for e in &p.item_entries {
                // Record the value in the container's declared-name view at
                // *scope-entry* time — for a non-`rec` group this is after the RHSs
                // resolve, so a binding's own RHS does not see the not-yet-in-scope
                // binder (`let Pal = Pal.Color.Red` must resolve `Pal` cross-file, not
                // stop on the same-file binder); for a `rec` group it is before, as the
                // binder is in scope in its own RHS. Mirrors the scope-frame timing.
                self.mark_decl(self.assemblies.names().text(e.name)).value = true;
                self.lexical.module_frame().push(e.clone());
            }
        }
    }

    /// Add the active-pattern *case* entries of the group to the current module
    /// frame, alongside [`Self::add_items`] and on the same `rec` schedule (see
    /// [`Self::module_let`]): before the RHSs for a `rec` group, after them
    /// otherwise. Either way the cases persist in the module frame for later
    /// decls in the container — like union cases, at the definition's source
    /// position.
    pub(super) fn add_eager_entries(&mut self, prepared: &[PreparedBinding]) {
        for p in prepared {
            for e in &p.eager_entries {
                self.lexical.module_frame().push(e.clone());
            }
        }
    }

    /// The type parameters a module-level `let`'s head declares implicitly,
    /// interned and recorded at every occurrence in the head; the caller
    /// pushes the frame around the body. The caller has established that the
    /// binding is the only one of a non-`rec` group, has no explicit list, and
    /// is in no `module rec` or `namespace rec`.
    ///
    /// FCS declares an undeclared type variable at its first occurrence,
    /// checking the arguments left to right and then the return type. That
    /// order is known only where every occurrence of the name in the head is
    /// in the return type or in a simple argument
    /// ([`simple_argument_annotations`]): FCS turns any other argument into a
    /// later match (`SimplePatsOfPat`). A type name FCS cannot resolve makes
    /// it drop its annotation, so an annotation counts only if every name in
    /// it committed ([`Self::annotation_committed`]). A name declines if it
    /// occurs anywhere else in the head, in an attribute or a `when` clause
    /// anywhere in the binding (FCS checks an attribute's type variables
    /// apart from the head's), in an object expression (FCS names the
    /// parameter at an occurrence in its members) or an inline IL expression
    /// (FCS declares one afresh there), or with both sigils. Every occurrence
    /// must be certainly of kind type, not unit of measure ([`type_kinded`]),
    /// since FCS rejects a name used as both. A name only the return type
    /// mentions is answered in the head alone. A binding holding a lambda
    /// that may move a parameter's declaration ([`lambda_annotates_typar`])
    /// declares none.
    ///
    /// Outside the claim: a parameter FCS solves while checking the body
    /// (`ignore (x : int)` beside `x: 'a`, FS0064), which it then does not
    /// generalise, so a later declaration's lambda checked against this
    /// binding's type can move its declaration the same way.
    fn implicit_head_typars(&mut self, binding: &Binding) -> Vec<(String, DefId)> {
        let Some(head) = binding.pat() else {
            return Vec::new();
        };
        if lambda_annotates_typar(binding.syntax()) {
            return Vec::new();
        }
        let args: Vec<Pat> = match &head {
            Pat::LongIdent(p)
                if p.active_pat_name().is_none()
                    && p.typar_decls().is_none()
                    && p.name_pat_pairs().is_none()
                    && p.head().is_some_and(|h| h.idents().count() == 1) =>
            {
                p.args().collect()
            }
            Pat::Named(n) if n.ident().is_some() => Vec::new(),
            _ => return Vec::new(),
        };
        let mut annotations: Vec<Type> = Vec::new();
        for arg in &args {
            annotations.extend(simple_argument_annotations(arg).unwrap_or_default());
        }
        annotations.extend(binding.return_type());
        let allowed: Vec<TextRange> = annotations
            .iter()
            .filter(|ty| self.annotation_committed(ty))
            .map(|ty| ty.syntax().text_range())
            .collect();
        let return_range = binding.return_type().map(|t| t.syntax().text_range());
        let head_ranges: Vec<TextRange> = std::iter::once(head.syntax().text_range())
            .chain(return_range)
            .collect();
        // The application heads, by spelling and arity, that committed in the
        // counted annotations to a type none of whose parameters is a unit of
        // measure. The same spelling means the same type in the body, which
        // declares no type and opens nothing.
        let measure_free: Vec<(String, usize)> = annotations
            .iter()
            .filter(|ty| allowed.contains(&ty.syntax().text_range()))
            .flat_map(|ty| ty.syntax().descendants().filter_map(AppType::cast))
            .filter_map(|app| {
                let head = app.type_name()?;
                let arity = app.type_args().len();
                if !self.measure_free_head(&head, arity) {
                    return None;
                }
                Some((head_spelling(&head)?, arity))
            })
            .collect();
        let root = binding.syntax();
        let mut by_name: Vec<(String, Vec<TyparOccurrence>)> = Vec::new();
        for node in root.descendants().filter(|n| {
            matches!(
                n.kind(),
                SyntaxKind::VAR_TYPE | SyntaxKind::TYPAR_EXPR | SyntaxKind::TYPAR_DECL
            )
        }) {
            let Some(name_tok) = node
                .children_with_tokens()
                .filter_map(|c| c.into_token())
                .find(|t| t.kind() == SyntaxKind::IDENT_TOK)
            else {
                continue;
            };
            let Some((range, text)) = typar_occurrence(&node) else {
                continue;
            };
            let in_head = head_ranges.iter().any(|r| r.contains_range(range));
            let barred = node.ancestors().take_while(|a| a != root).any(|a| {
                matches!(
                    a.kind(),
                    SyntaxKind::ATTRIBUTE_LIST
                        | SyntaxKind::TYPAR_CONSTRAINTS
                        | SyntaxKind::OBJ_EXPR
                        | SyntaxKind::INLINE_IL_EXPR
                )
            });
            let ok = !barred
                && type_kinded(&node, &measure_free)
                && if in_head {
                    node.kind() == SyntaxKind::VAR_TYPE
                        && allowed.iter().any(|r| r.contains_range(range))
                } else {
                    true
                };
            let name = id_text(&name_tok).to_string();
            let entry = TyparOccurrence {
                range,
                text,
                in_head,
                ok,
            };
            match by_name.iter_mut().find(|(n, _)| *n == name) {
                Some((_, occurrences)) => occurrences.push(entry),
                None => by_name.push((name, vec![entry])),
            }
        }
        let mut frame = Vec::new();
        for (name, occurrences) in by_name {
            let sigil = |o: &TyparOccurrence| o.text.as_bytes()[0];
            let sigils_agree = occurrences
                .iter()
                .all(|o| sigil(o) == sigil(&occurrences[0]));
            if !sigils_agree || occurrences.iter().any(|o| !o.ok) {
                continue;
            }
            let mut in_head = occurrences.iter().filter(|o| o.in_head);
            let Some(first) = in_head.next() else {
                continue;
            };
            let id = self.intern(Def::from_range(
                self.assemblies.names(),
                &first.text,
                first.range,
                DefKind::TypeParam,
            ));
            let mut in_an_argument = false;
            for o in std::iter::once(first).chain(in_head) {
                in_an_argument |= !return_range.is_some_and(|r| r.contains_range(o.range));
                self.out.opaque_binders.remove(&o.range);
                self.record(o.range, Resolution::Local(id));
            }
            // A parameter only the return type names is not in FCS's
            // environment while the body is checked, so a function the body
            // binds may generalise it away (`HideUnscopedTypars`), and a
            // later occurrence declares afresh: such a name stays in the head.
            if in_an_argument {
                frame.push((name, id));
            }
        }
        frame
    }

    /// Whether every type name in an annotation committed, so FCS checks the
    /// annotation rather than dropping it. FCS drops the whole annotation when
    /// a type application in it raises (`TcTypeAndRecover`), so an application
    /// counts only if its head is [`Self::measure_free_head`], and every type
    /// name in its arguments is [`Self::certainly_not_a_measure`]: no argument
    /// can then fail a constraint or a kind (a unit of measure where a type is
    /// expected raises FS0704). Only the forms listed answer yes; any other
    /// form (a flexible or constrained type, an anonymous record, a measure)
    /// declines.
    fn annotation_committed(&self, ty: &Type) -> bool {
        self.annotation_committed_in(ty, false)
    }

    /// [`Self::annotation_committed`], where `in_argument` says `ty` is inside
    /// a type application's arguments.
    fn annotation_committed_in(&self, ty: &Type, in_argument: bool) -> bool {
        match ty {
            Type::Var(_) => true,
            Type::LongIdent(t) => t
                .long_ident()
                .and_then(|li| li.idents().last())
                .is_some_and(|tok| {
                    let range = tok.fcs_range();
                    self.committed_at(range)
                        && (!in_argument || self.certainly_not_a_measure(range))
                }),
            Type::App(t) => {
                let args = t.type_args();
                t.type_name().is_some_and(|h| {
                    self.annotation_committed_in(&h, in_argument)
                        && self.measure_free_head(&h, args.len())
                }) && args.iter().all(|a| self.annotation_committed_in(a, true))
            }
            Type::Tuple(t) => t.segments().into_iter().all(|seg| match seg {
                TupleSegment::Type(inner) => self.annotation_committed_in(&inner, in_argument),
                TupleSegment::Star(_) => true,
                TupleSegment::Slash(_) => false,
            }),
            Type::Fun(t) => {
                t.arg()
                    .is_some_and(|a| self.annotation_committed_in(&a, in_argument))
                    && t.ret()
                        .is_some_and(|r| self.annotation_committed_in(&r, in_argument))
            }
            Type::Array(t) => t
                .element_type()
                .is_some_and(|e| self.annotation_committed_in(&e, in_argument)),
            Type::Paren(t) => t
                .inner()
                .is_some_and(|i| self.annotation_committed_in(&i, in_argument)),
            _ => false,
        }
    }

    /// Whether the type name recorded at `range` is certainly not a unit of
    /// measure: a referenced entity ([`Self::entity_not_a_measure`]). A type
    /// of this or an earlier file is not known to be measure-free.
    fn certainly_not_a_measure(&self, range: TextRange) -> bool {
        match self.out.resolutions.get(&range) {
            Some(Resolution::Entity(h)) if !self.assemblies.identities_incomplete() => {
                self.entity_not_a_measure(*h, 8)
            }
            _ => false,
        }
    }

    /// Whether a referenced entity is certainly not a unit of measure, and
    /// carries no attribute FCS checks at a use that could raise
    /// ([`unflagged`]): one of a non-F# assembly, or one the signature pickle
    /// described, of a kind other than a measure, or an abbreviation whose
    /// target tycon is such an entity, chased at most `fuel` times.
    fn entity_not_a_measure(&self, h: EntityHandle, fuel: u8) -> bool {
        let e = self.assemblies.entity(h);
        if !unflagged(e) {
            return false;
        }
        match e.kind {
            EntityKind::Measure => false,
            EntityKind::Abbreviation => {
                fuel > 0
                    && self
                        .assemblies
                        .resolve_abbreviation_tycon(h)
                        .is_some_and(|t| t != h && self.entity_not_a_measure(t, fuel - 1))
            }
            _ => !matches!(e.member_measures, MemberMeasures::Unknowable),
        }
    }

    /// Whether an application head committed to a referenced type of `arity`
    /// parameters, none of which is a unit of measure or carries a
    /// constraint: one of a non-F# assembly, or one whose signature pickle
    /// shows no measure among its own parameters, with no IL or F#-only
    /// constraint on any. An abbreviation resolved to its target fails the
    /// arity check (`float<'u>` is `System.Double`).
    fn measure_free_head(&self, head: &Type, arity: usize) -> bool {
        let Type::LongIdent(t) = head else {
            return false;
        };
        let Some(tok) = t.long_ident().and_then(|li| li.idents().last()) else {
            return false;
        };
        match self.out.resolutions.get(&tok.fcs_range()) {
            Some(Resolution::Entity(h)) if !self.assemblies.identities_incomplete() => {
                self.measure_free_entity(*h, arity, 8)
            }
            _ => false,
        }
    }

    /// [`Self::measure_free_head`] for an entity: one of `arity` unconstrained
    /// parameters whose pickle shows no measure among them, with no attribute
    /// FCS checks at a use that could raise ([`unflagged`]), or an abbreviation that only
    /// renames its parameters onto such an entity's (`'T list = List<'T>`),
    /// chased at most `fuel` times.
    fn measure_free_entity(&self, h: EntityHandle, arity: usize, fuel: u8) -> bool {
        let e = self.assemblies.entity(h);
        if !unflagged(e) {
            return false;
        }
        let unconstrained = e.generic_parameters.iter().all(|p| {
            !p.reference_type_constraint
                && !p.value_type_constraint
                && !p.default_constructor_constraint
                && !p.is_unmanaged
                && p.type_constraints.is_empty()
                && p.fsharp_constraints == FSharpConstraints::Free
        });
        if e.generic_parameters.len() != arity || !unconstrained {
            return false;
        }
        if self.assemblies.is_abbreviation(h) {
            let Some(AbbreviationTarget::Named { args, .. }) = &e.abbreviation_target else {
                return false;
            };
            let renames = args.len() == arity
                && args
                    .iter()
                    .enumerate()
                    .all(|(i, a)| matches!(a, AbbreviationTarget::Var(j) if usize::from(*j) == i));
            return renames
                && fuel > 0
                && self
                    .assemblies
                    .resolve_abbreviation_tycon(h)
                    .is_some_and(|t| t != h && self.measure_free_entity(t, arity, fuel - 1));
        }
        matches!(
            e.member_measures,
            MemberMeasures::NotFSharp | MemberMeasures::NoDirectMeasure { .. }
        )
    }

    /// Whether the walk committed an answer at `range`. An answer into a
    /// referenced assembly counts only while the assemblies' identities are
    /// complete, since the walk withdraws it otherwise.
    fn committed_at(&self, range: TextRange) -> bool {
        match self.out.resolutions.get(&range) {
            Some(
                Resolution::Local(_) | Resolution::Item(_) | Resolution::EarlierFileDecl { .. },
            ) => true,
            Some(
                Resolution::Entity(_) | Resolution::Member { .. } | Resolution::UnionCase { .. },
            ) => !self.assemblies.identities_incomplete(),
            Some(Resolution::Deferred(_) | Resolution::Unresolved) | None => false,
        }
    }

    pub(super) fn resolve_rhss(&mut self, prepared: &[PreparedBinding]) {
        for p in prepared {
            // Re-activate this binding's generic parameters (interned in
            // `prepare_binding`) so a `'T` annotation *inside* the RHS resolves.
            let pushed_typars = !p.typar_frame.is_empty();
            if pushed_typars {
                self.lexical.typar_scopes.push(p.typar_frame.clone());
            }
            self.lexical
                .scopes
                .push(Frame::new(p.param_entries.clone()));
            // A recognizer's own case name used *bare* in its own body is ambiguous
            // — a result-case construction (`let (|A|B|) x = … then A …`, FCS
            // `ActivePatternCase`) or a fresh uppercase pattern rebinding (`match n
            // with A -> A`, FCS a fresh local) — and a resolution-only pass cannot
            // tell them apart. Mark those names for the RHS so
            // [`resolve_name_use`](Self::resolve_name_use) declines a bare use
            // rather than commit an outer same-named value (the AP-body-shadow bug)
            // or the case. Only bare uses are affected; a qualified head is untouched.
            self.with_ap_body_cases(&p.eager_entries, |r| {
                if let Some(rhs) = &p.rhs {
                    r.resolve_expr(rhs);
                }
            });
            self.lexical.scopes.pop();
            if pushed_typars {
                self.lexical.typar_scopes.pop();
            }
        }
    }
}

/// The annotations of an argument FCS checks in order, or `None` if it is
/// not simple: one simple pattern ([`simple_pattern_annotation`]), or a
/// tuple of them written directly as the argument, bare or in one pair of
/// parentheses.
fn simple_argument_annotations(arg: &Pat) -> Option<Vec<Type>> {
    let inner = match arg {
        Pat::Paren(p) => p.inner()?,
        other => other.clone(),
    };
    match &inner {
        Pat::Tuple(t) if !t.is_struct() => t
            .elements()
            .map(|e| simple_pattern_annotation(&e))
            .collect::<Option<Vec<_>>>()
            .map(|v| v.into_iter().flatten().collect()),
        other => simple_pattern_annotation(other).map(|a| a.into_iter().collect()),
    }
}

/// A simple pattern's annotation: `Some(None)` for a name or wildcard,
/// `Some(Some(ty))` for one annotated once, and `None` for anything else.
fn simple_pattern_annotation(pat: &Pat) -> Option<Option<Type>> {
    match pat {
        Pat::Named(n) if n.ident().is_some() => Some(None),
        Pat::Wildcard(_) => Some(None),
        Pat::Typed(t) => match t.pat()? {
            Pat::Named(n) if n.ident().is_some() => Some(Some(t.ty()?)),
            Pat::Wildcard(_) => Some(Some(t.ty()?)),
            _ => None,
        },
        _ => None,
    }
}

/// One occurrence of a type variable in a binding, for
/// [`Resolver::implicit_head_typars`].
struct TyparOccurrence {
    range: TextRange,
    /// The occurrence with its sigil (`'a`).
    text: String,
    /// In the head pattern or the return type, not the body.
    in_head: bool,
    /// The name may declare or resolve here.
    ok: bool,
}

/// A type application head's dotted spelling, if it is a plain path.
fn head_spelling(head: &Type) -> Option<String> {
    let Type::LongIdent(t) = head else {
        return None;
    };
    let idents: Vec<String> = t
        .long_ident()?
        .idents()
        .map(|i| id_text(&i).to_string())
        .collect();
    Some(idents.join("."))
}

/// Whether a type variable's occurrence is certainly of kind type: written
/// directly as an annotation, a function component, an array element, or as
/// an argument of an application head that `measure_free` lists, which is
/// itself in such a position, perhaps inside parentheses and `*` tuples,
/// which FCS checks at the kind expected of them (a tuple under a measure is
/// a product, and one holding `/` is declined wherever it is). Anything else
/// (an expression's type argument, a measure, a constraint) may be a unit of
/// measure.
fn type_kinded(node: &borzoi_cst::syntax::SyntaxNode, measure_free: &[(String, usize)]) -> bool {
    node.kind() == SyntaxKind::VAR_TYPE && in_a_type_position(node, measure_free)
}

/// Whether the type node `node` is checked at kind type: the positions
/// [`type_kinded`] lists, climbing out through each application.
fn in_a_type_position(
    node: &borzoi_cst::syntax::SyntaxNode,
    measure_free: &[(String, usize)],
) -> bool {
    let mut child = node.clone();
    loop {
        let Some(mut parent) = child.parent() else {
            return false;
        };
        while matches!(
            parent.kind(),
            SyntaxKind::PAREN_TYPE | SyntaxKind::TUPLE_TYPE
        ) {
            if parent.kind() == SyntaxKind::TUPLE_TYPE
                && parent
                    .children_with_tokens()
                    .any(|c| c.kind() == SyntaxKind::SLASH_TOK)
            {
                return false;
            }
            child = parent.clone();
            let Some(next) = parent.parent() else {
                return false;
            };
            parent = next;
        }
        match parent.kind() {
            SyntaxKind::FUN_TYPE
            | SyntaxKind::ARRAY_TYPE
            | SyntaxKind::TYPED_PAT
            | SyntaxKind::TYPED_EXPR
            | SyntaxKind::BINDING_RETURN_INFO => return true,
            SyntaxKind::APP_TYPE => {
                let argument_of_a_measure_free_head =
                    AppType::cast(parent.clone()).is_some_and(|app| {
                        let args = app.type_args();
                        args.iter().any(|a| a.syntax() == &child)
                            && app
                                .type_name()
                                .and_then(|h| head_spelling(&h))
                                .is_some_and(|h| measure_free.contains(&(h, args.len())))
                    });
                if !argument_of_a_measure_free_head {
                    return false;
                }
                // The application itself must be in a type position.
                child = parent;
            }
            _ => return false,
        }
    }
}

/// Whether a referenced entity carries neither `[<Obsolete>]` nor
/// `[<CompilerMessage>]`, which FCS checks at each use of it
/// (`CheckEntityAttributes`) and which can raise, dropping the whole
/// annotation the use is in.
fn unflagged(e: &borzoi_assembly::Entity) -> bool {
    e.obsolete.is_none() && e.compiler_message.is_none()
}
