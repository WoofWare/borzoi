//! [`Emissions`], in a module of its own so that its fields are reached only
//! through its methods.

use super::Incomplete;
use crate::def::DefId;
use crate::hash::{HashMap, HashSet};
use crate::resolve::Resolution;
use crate::ty::{Ty, TyVid};
use borzoi_cst::syntax::TextRange;

/// A member access's receiver whose type was known at the access
/// ([`Emissions::receiver`]).
#[derive(Debug, Clone, Copy)]
pub(super) struct Receiver {
    /// The dot after the receiver.
    pub(super) dot: TextRange,
    /// The receiver's variable.
    pub(super) var: TyVid,
    /// Its type at the access: ground, so no later unification moves it.
    pub(super) ty: Ty,
}

/// Something that the walk emitted, and whether to keep it. We don't keep
/// anything from inside code that F# may skip ([`Emissions::enter_unchecked`]).
///
/// We drop these only when the walk is over. Until then they stay in the list,
/// so that [`EmissionMark`]s and [`Emissions::ungrade_last_since`] work the
/// same as without them.
#[derive(Debug, Clone, Copy)]
pub(super) struct Kept<T> {
    pub(super) what: T,
    pub(super) kept: bool,
}

/// An expression whose type we may publish.
#[derive(Debug, Clone, Copy)]
pub(super) struct Node {
    /// The expression's range, which is also the resolver's key for it.
    pub(super) range: TextRange,
    pub(super) var: TyVid,
    /// The same as [`Kept::kept`].
    pub(super) kept: bool,
}

/// The length of both emission lists, the nodes and the local binders, for
/// a barrier to [discard back to](Emissions::discard_since).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct EmissionMark {
    exprs: usize,
    locals: usize,
}

/// What the walk emits, for [`super::Gen::finish`] to read: FCS's
/// `tcSink`. The walk only writes it — it appends and discards back to a
/// mark — and nothing it decides reads it:
/// no method here answers a question about what was emitted.
/// [`Self::into_emitted`] gives `finish` what stands.
pub(super) struct Emissions {
    /// The expressions whose types we may publish.
    exprs: Vec<Node>,
    /// Every expression-level `let` binder [`super::Gen::local_binding`] bound (CE-1),
    /// and every lambda parameter ([`Self::unpublished_local`]).
    /// Unlike a declaration's binder, a local sits *inside* an expression, so
    /// its publication is an emission like a node's: [`super::Gen::finish`] publishes
    /// one only if it is still in [`Self::local_emits`], where a lambda
    /// parameter never is.
    local_defs: HashSet<DefId>,
    /// The local binders to publish, in walk order — the binder-side twin of
    /// [`Self::exprs`], and discarded with it by an emission barrier
    /// ([`Self::discard_since`]).
    local_emits: Vec<Kept<DefId>>,
    /// Each member access's receiver whose type was known at the access —
    /// never discarded, for
    /// [`InferredFile::receiver_type_at`](super::InferredFile::receiver_type_at).
    receivers: Vec<Kept<Receiver>>,
    /// Each begun binding's incompleteness reasons, for
    /// [`InferredFile::incompleteness`](super::InferredFile::incompleteness).
    incompleteness: Vec<Vec<Incomplete>>,
    /// Ranges whose emission [`super::Gen::finish`] drops: a `match` scrutinee's own
    /// node, which FCS may cover with a temporary's `let` typed as the whole
    /// match, and a lambda FCS folds into a declaration's parameters
    /// ([`super::Gen::fold_binding_lambdas`]). Filtered at read-off rather
    /// than cut from [`Self::exprs`], whose positions emission marks record.
    ungraded_ranges: HashSet<TextRange>,
    /// Each successfully-woken member access → its resolved identity, keyed by the
    /// member-name use range (Stage 3.3b). Filled by [`super::Gen::wake_member`] on a
    /// single-candidate discharge; read out in [`super::Gen::finish`] into
    /// [`InferredFile::member_resolutions`](super::InferredFile::member_resolutions).
    member_resolutions: HashMap<TextRange, Kept<Resolution>>,
    /// How deep we are in code that F# may skip ([`super::Gen::walk_inside`]).
    unchecked: usize,
    /// How many expression levels the walk has open on its recursion now
    /// ([`super::Gen::infer_expr_inner`], [`super::Gen::infer_callee`]), and the most there
    /// have been ([`InferredFile::deepest_expression_walk`](super::InferredFile::deepest_expression_walk)).
    expr_depth: usize,
    deepest_expr_depth: usize,
}

/// What stands of a file's [`Emissions`] once its walk is over
/// ([`Emissions::into_emitted`]).
pub(super) struct Emitted {
    /// The nodes to read back, in walk order: every node no barrier
    /// discarded, but for the ungraded ones.
    pub(super) exprs: Vec<Node>,
    /// Every local binder the walk bound.
    pub(super) local_defs: HashSet<DefId>,
    /// The local binders that we keep and that no barrier discarded.
    pub(super) published_locals: HashSet<DefId>,
    pub(super) receivers: Vec<Kept<Receiver>>,
    pub(super) incompleteness: Vec<Vec<Incomplete>>,
    pub(super) member_resolutions: HashMap<TextRange, Resolution>,
    pub(super) deepest_expr_depth: usize,
}

impl Emissions {
    pub(super) fn new() -> Self {
        Emissions {
            exprs: Vec::new(),
            local_defs: HashSet::default(),
            local_emits: Vec::new(),
            receivers: Vec::new(),
            incompleteness: Vec::new(),
            ungraded_ranges: HashSet::default(),
            member_resolutions: HashMap::default(),
            unchecked: 0,
            expr_depth: 0,
            deepest_expr_depth: 0,
        }
    }

    /// Keep nothing that is emitted from here until the matching
    /// [`Self::leave_unchecked`].
    pub(super) fn enter_unchecked(&mut self) {
        self.unchecked += 1;
    }

    /// End what [`Self::enter_unchecked`] began.
    pub(super) fn leave_unchecked(&mut self) {
        self.unchecked -= 1;
    }

    /// Don't keep the types of any expressions or local binders emitted since
    /// `mark`.
    pub(super) fn drop_types_since(&mut self, mark: EmissionMark) {
        for node in &mut self.exprs[mark.exprs..] {
            node.kept = false;
        }
        for local in &mut self.local_emits[mark.locals..] {
            local.kept = false;
        }
    }

    fn labelled<T>(&self, what: T) -> Kept<T> {
        Kept {
            what,
            kept: self.is_kept(),
        }
    }

    /// Whether we keep what is emitted now.
    fn is_kept(&self) -> bool {
        self.unchecked == 0
    }

    /// Record the node at `range`, whose type is `v`'s, for read-off.
    pub(super) fn node(&mut self, range: TextRange, var: TyVid) {
        let kept = self.is_kept();
        self.exprs.push(Node { range, var, kept });
    }

    /// Record the local binder `def` for publication.
    pub(super) fn local(&mut self, def: DefId) {
        self.local_defs.insert(def);
        self.local_emits.push(self.labelled(def));
    }

    /// Record the receiver before the dot at `dot`: its variable `var` stood
    /// for `ty`, a ground type, at the access.
    pub(super) fn receiver(&mut self, dot: TextRange, var: TyVid, ty: Ty) {
        self.receivers
            .push(self.labelled(Receiver { dot, var, ty }));
    }

    /// Record a walked binding's census entry: why it is incomplete, empty
    /// if it is complete.
    pub(super) fn census(&mut self, reasons: Vec<Incomplete>) {
        self.incompleteness.push(reasons);
    }

    /// Record the binder `def` as one never published: a lambda's parameter
    /// ([`super::Gen::infer_lambda`]).
    pub(super) fn unpublished_local(&mut self, def: DefId) {
        self.local_defs.insert(def);
    }

    /// Leave ungraded any node recorded at `range`.
    pub(super) fn ungrade(&mut self, range: TextRange) {
        self.ungraded_ranges.insert(range);
    }

    /// Leave ungraded the last node recorded since `mark`, if any.
    pub(super) fn ungrade_last_since(&mut self, mark: EmissionMark) {
        if let Some(node) = self.exprs[mark.exprs..].last() {
            self.ungraded_ranges.insert(node.range);
        }
    }

    /// The current length of both emission lists — the expression nodes and the
    /// local binders — for a barrier to [discard back to](Self::discard_since).
    pub(super) fn mark(&self) -> EmissionMark {
        EmissionMark {
            exprs: self.exprs.len(),
            locals: self.local_emits.len(),
        }
    }

    /// Discard every emission recorded since `mark`: the nodes *and* the local
    /// binders a walk inside a barrier produced. A method call is such a barrier
    /// (FCS keeps nothing inside a call it rejects, so we keep nothing inside any
    /// call); the two lists are cut together so a `let` in a call's argument
    /// cannot publish its binder while the argument's nodes are dropped.
    pub(super) fn discard_since(&mut self, mark: EmissionMark) {
        self.exprs.truncate(mark.exprs);
        self.local_emits.truncate(mark.locals);
    }

    /// Record that the member-name token at `use_range` resolves to `res`.
    pub(super) fn member_resolution(&mut self, use_range: TextRange, res: Resolution) {
        self.member_resolutions
            .insert(use_range, self.labelled(res));
    }

    /// Count one more expression level open on the walk's recursion
    /// ([`InferredFile::deepest_expression_walk`](super::InferredFile::deepest_expression_walk));
    /// the caller closes it with [`Self::leave_expression`].
    pub(super) fn enter_expression(&mut self) {
        self.expr_depth += 1;
        self.deepest_expr_depth = self.deepest_expr_depth.max(self.expr_depth);
    }

    /// Close the expression level [`Self::enter_expression`] opened.
    pub(super) fn leave_expression(&mut self) {
        self.expr_depth -= 1;
    }

    /// What stands of the walk's emissions: what a barrier or an ungraded
    /// range dropped is gone.
    pub(super) fn into_emitted(self) -> Emitted {
        let kept = |local: &&Kept<DefId>| local.kept;
        let locals = self.local_emits.iter().filter(kept);
        let published_locals = locals.map(|local| local.what).collect();
        let members = self.member_resolutions.into_iter();
        let member_resolutions = members
            .filter(|(_, member)| member.kept)
            .map(|(at, member)| (at, member.what))
            .collect();
        let exprs = self
            .exprs
            .iter()
            .filter(|node| !self.ungraded_ranges.contains(&node.range))
            .copied()
            .collect();
        Emitted {
            exprs,
            local_defs: self.local_defs,
            published_locals,
            receivers: self.receivers,
            incompleteness: self.incompleteness,
            member_resolutions,
            deepest_expr_depth: self.deepest_expr_depth,
        }
    }
}
