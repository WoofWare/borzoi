//! Track why MSBuild might see a different property value.
//!
//! For example, suppose a project sets `Mode` to `Debug`, imports a file,
//! then assigns `$(Mode)` to `BuildMode`. If Borzoi can't read the import,
//! it doesn't know whether the file changed `Mode`. Both properties can
//! now have stale values.
//!
//! [`Trust`] keeps five facts separate, since they affect different decisions.
//!
//! * An unpinned value depends on an unresolved property or condition.
//!   Reading it can produce a diagnostic where the value is used.
//! * An SDK package input can affect dependencies without making the
//!   project's compile order uncertain.
//! * A refused assignment can leave a property unset in Borzoi even though
//!   MSBuild would have assigned it a value.
//! * A stale value may have changed in part of the project we couldn't read.
//!   Check for this when selecting `Directory.Build.*` imports, evaluating
//!   compile items and publishing final values.
//! * A path-only value names the file or folder that MSBuild's does, but may
//!   spell it otherwise. Only a Compile item may use one, as a path.
//!
//! Each property entry records its own [`Trust`]. An expansion combines the
//! records for every name it reads, including names with no value. Only
//! the property module can create [`Trust::CERTAIN`] directly.

use std::ops::Range;
use std::sync::Arc;

use crate::diagnostic::{DiagnosticKind, DiagnosticOrigin};

/// Why a stored property value cannot be trusted as final: the divergence a
/// real build could introduce, re-surfaced as a diagnostic at every read of
/// the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UnpinnedRoot {
    /// The value chain substituted `$(Name)` while `Name` was undefined —
    /// a real build may supply it (environment variables are MSBuild
    /// initial properties) and produce a different value.
    ///
    /// `because` says why `Name`'s absence was uncertain at the read, when
    /// the walk knew: `Name`'s own root, or an earlier construct it could not
    /// see into. It explains only. The root is still *about* `Name` — its
    /// diagnostic reads `name` alone. A value keeps one root however many
    /// reasons it has to be unpinned, so no exemption may be keyed on a
    /// root's `name`: the `DefineConstants` self-append is decided at the read
    /// itself, never on a root re-surfaced from a property that copied it.
    ///
    /// The name is shared, as [`Self::UnsupportedCondition`]'s text is.
    Undefined {
        name: Arc<str>,
        because: Option<Box<UndefinedBecause>>,
    },
    /// A write in the value chain was gated on a condition outside the
    /// supported grammar, so we cannot know whether it ran. The text is
    /// shared: one condition is the root of every name it leaves in doubt,
    /// and a copy for each would cost the condition's length per name.
    UnsupportedCondition(Arc<str>),
    /// The text, which it holds, takes a path-only value ([`Trust::path_only`])
    /// for something other than a path.
    PathOnly(Arc<str>),
}

/// Why a name read while undefined might not be undefined to the real build.
/// Built flat ([`UnpinnedRoot::undefined_because`]): an `OwnRoot` never has a
/// `because` of its own, so a chain of reads does not nest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UndefinedBecause {
    /// The name's own root at the read (its write was skipped under a gate we
    /// could not decide, say).
    OwnRoot(UnpinnedRoot),
    /// The walk had passed content it could not see, which may define it.
    Opacity(OpacityCause),
}

/// Why the walk stopped seeing every property write: the first construct
/// whose content it could not enter, or could not decide whether to enter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OpacityCause {
    /// A gate on an import (or a group of them) that could not be decided,
    /// by the root that made it so.
    Gate(UnpinnedRoot),
    /// Content the walk could not enter, described.
    Unentered(Arc<str>),
}

impl UnpinnedRoot {
    /// A root for a read of `name` while undefined.
    pub(crate) fn undefined(name: &str, because: Option<UndefinedBecause>) -> Self {
        UnpinnedRoot::Undefined {
            name: name.into(),
            because: because.map(Box::new),
        }
    }

    /// This root as the explanation of a read of the name it belongs to,
    /// flattened: a root that already carries a `because` hands that on, so
    /// explanations stay a bounded depth however long the chain of reads.
    pub(crate) fn undefined_because(&self) -> UndefinedBecause {
        match self {
            UnpinnedRoot::Undefined {
                because: Some(because),
                ..
            } => (**because).clone(),
            UnpinnedRoot::Undefined { because: None, .. }
            | UnpinnedRoot::UnsupportedCondition(_)
            | UnpinnedRoot::PathOnly(_) => UndefinedBecause::OwnRoot(self.clone()),
        }
    }

    /// The undefined name this root is about, if it is one.
    pub(crate) fn undefined_name(&self) -> Option<&str> {
        match self {
            UnpinnedRoot::Undefined { name, .. } => Some(name),
            UnpinnedRoot::UnsupportedCondition(_) | UnpinnedRoot::PathOnly(_) => None,
        }
    }

    pub(crate) fn to_diagnostic(&self) -> DiagnosticKind {
        match self {
            UnpinnedRoot::Undefined { name, .. } => DiagnosticKind::UndefinedProperty {
                name: name.to_string(),
            },
            UnpinnedRoot::UnsupportedCondition(condition) => DiagnosticKind::UnsupportedCondition {
                condition: condition.to_string(),
            },
            UnpinnedRoot::PathOnly(text) => DiagnosticKind::PathAdjustmentUndecided {
                value: text.to_string(),
            },
        }
    }
}

/// Why a property value may differ from the build's value. The cause can
/// come from another property. For example, if `OutDir` uses `$(BaseDir)`,
/// the missing name reported for `OutDir` may be `BaseDir`.
///
/// See [`crate::PropertyRead`] for how to distinguish an uncertain value
/// from a property that is known to be unset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UntrustedCause {
    /// Borzoi read a property it thought was unset, but the build may have
    /// a value. When earlier content prevented Borzoi from checking this,
    /// `hidden_by` explains why.
    UndefinedProperty {
        name: Arc<str>,
        hidden_by: Option<Box<UntrustedCause>>,
    },
    /// The value depends on an expression or condition Borzoi couldn't
    /// interpret. The text is the expression or condition as written.
    Unmodelled(Arc<str>),
    /// The SDK computed a property using package inputs Borzoi doesn't model.
    SdkPackageInput,
    /// Borzoi couldn't evaluate part of the project, such as an import.
    /// The description identifies what it missed.
    Unentered(Arc<str>),
    /// Borzoi knows which file or folder the value names, but not how the build
    /// spells it. On Unix MSBuild may write a `\` as `/`, and that depends on
    /// the directory that the build is started from.
    PathOnly,
    /// Borzoi couldn't evaluate the assignment to `name`, so it has no
    /// value for that property.
    Refused { name: Arc<str> },
    /// MSBuild rejects the project, so it has no final property values.
    /// See [`crate::ParsedProject::rejection`].
    Rejected(Box<crate::Rejection>),
}

impl UntrustedCause {
    fn of_root(root: &UnpinnedRoot) -> Self {
        match root {
            // The name's own root is the deeper cause: report it.
            UnpinnedRoot::Undefined { because, name } => match because.as_deref() {
                Some(UndefinedBecause::OwnRoot(root)) => Self::of_root(root),
                Some(UndefinedBecause::Opacity(cause)) => UntrustedCause::UndefinedProperty {
                    name: name.clone(),
                    hidden_by: Some(Box::new(Self::of_opacity(cause))),
                },
                None => UntrustedCause::UndefinedProperty {
                    name: name.clone(),
                    hidden_by: None,
                },
            },
            UnpinnedRoot::UnsupportedCondition(text) => UntrustedCause::Unmodelled(text.clone()),
            UnpinnedRoot::PathOnly(_) => UntrustedCause::PathOnly,
        }
    }

    pub(crate) fn of_opacity(cause: &OpacityCause) -> Self {
        match cause {
            OpacityCause::Gate(root) => Self::of_root(root),
            OpacityCause::Unentered(what) => UntrustedCause::Unentered(what.clone()),
        }
    }
}

/// Where a write we cannot trust for a later package read happened. Carried so
/// the package-side decline can point at the write rather than at the read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SdkPackagePropertyTaint {
    pub(crate) span: Range<usize>,
    pub(crate) origin: DiagnosticOrigin,
}

/// The channel-wise certainty of a [`Trust`], with the witnesses dropped.
///
/// The witnesses are *evidence*, not part of the verdict: two joins that keep
/// different first causes still say the same thing about trustworthiness. The
/// algebra's commutativity holds at this granularity and not finer, so this is
/// the currency the laws are stated in — which is the whole of its use, hence
/// test-only.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TrustShape {
    unpinned: bool,
    sdk_package: bool,
    refused: bool,
    stale: bool,
    path_only: bool,
}

/// The opacity a stale value rests on, shared: one latch marks every value
/// bound at the time, so each holds the same cause rather than a copy of its
/// text (a cause may carry a whole condition).
pub(crate) type StaleCause = Arc<OpacityCause>;

/// The five forward-uncertainty channels for one property name.
///
/// [`Trust::CERTAIN`] is the identity of the join ([`Trust::join_all`],
/// [`Trust::join_in`]) and means every channel is clean — the walk's value
/// for the name is the real build's.
/// Deliberately **not** `Default`: a derived `Trust::default()` would be
/// `pub(crate)`, handing every module an all-clean value without going through
/// [`Trust::CERTAIN`], which is the one entry point the seal rests on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Trust {
    unpinned: Option<UnpinnedRoot>,
    sdk_package: Option<SdkPackagePropertyTaint>,
    refused: bool,
    stale: Option<StaleCause>,
    path_only: bool,
}

impl Trust {
    /// Every channel clean. The identity of the join, and the only
    /// certainty this module hands out — to the property module alone.
    pub(in crate::properties) const CERTAIN: Self = Trust {
        unpinned: None,
        sdk_package: None,
        refused: false,
        stale: None,
        path_only: false,
    };

    /// [`Trust::CERTAIN`], borrowed — what a lookup that finds no entry should
    /// hand back, so a reader can ask its question of a `&Trust` either way
    /// instead of open-coding "absent means clean".
    pub(in crate::properties) fn certain_ref() -> &'static Trust {
        static CERTAIN: Trust = Trust::CERTAIN;
        &CERTAIN
    }

    /// The join of `parts`, in order: certain exactly when every part is, with
    /// each channel's witness the first part's that has one.
    pub(crate) fn join_all<'a>(parts: impl IntoIterator<Item = &'a Trust>) -> Trust {
        let mut joined = Trust::CERTAIN;
        for part in parts {
            joined.join_in(part);
        }
        joined
    }

    /// The trust of a decision the values the walk holds exactly settle on
    /// their own: no value of an unknown operand can move it, so nothing the
    /// operands' trust says reaches the decision. The one certainty a caller
    /// outside the property module can name, and it says why.
    pub(crate) fn of_exact_decision() -> Trust {
        Trust::CERTAIN
    }

    /// Whether `stored` — the trust a write recorded for a value — holds every
    /// value-describing doubt this trust, the one the value's expansion
    /// carried, names: the two channels [`Trust::reference_is_untrusted`]
    /// reads, and staleness. A carried refusal is not required to be held. A read of an
    /// *unbound* refused name is an undefined read, which the write already
    /// records as an unpinned root; a read of a *bound* one (a refusal a clean
    /// overwrite kept, [`RefusedOutcome::Keep`]) reads a value computed exactly,
    /// and the mark it carries is kept for the import points alone (a copy
    /// that may rest on hidden content carries staleness instead).
    pub(crate) fn is_held_by(&self, stored: &Trust) -> bool {
        let Trust {
            unpinned,
            sdk_package,
            refused: _,
            stale,
            path_only,
        } = self;
        (unpinned.is_none() || stored.unpinned.is_some())
            && (sdk_package.is_none() || stored.sdk_package.is_some())
            && (stale.is_none() || stored.stale.is_some())
            && (!path_only || stored.path_only || stored.unpinned.is_some())
    }

    /// The join in place (`Trust::join` is the test-only reference form),
    /// cloning only a witness this trust lacks — so the clean case, nearly
    /// every read, allocates nothing.
    pub(crate) fn join_in(&mut self, other: &Trust) {
        let Trust {
            unpinned,
            sdk_package,
            refused,
            stale,
            path_only,
        } = other;
        if self.unpinned.is_none() {
            self.unpinned.clone_from(unpinned);
        }
        if self.sdk_package.is_none() {
            self.sdk_package.clone_from(sdk_package);
        }
        self.refused |= *refused;
        if self.stale.is_none() {
            self.stale.clone_from(stale);
        }
        self.path_only |= *path_only;
    }

    /// Nothing to declare on any channel.
    ///
    /// Destructured rather than field-accessed, here and in every other
    /// projection, so that a fourth channel is a compile error at each place
    /// that would otherwise ignore it. The channel this type exists to keep in
    /// step is precisely one that was added outside the discipline and drifted
    /// for as long as it stayed there.
    pub(crate) fn is_certain(&self) -> bool {
        let Trust {
            unpinned,
            sdk_package,
            refused,
            stale,
            path_only,
        } = self;
        unpinned.is_none() && sdk_package.is_none() && !refused && stale.is_none() && !path_only
    }

    /// Whether the value names the file or folder that the real build's does:
    /// every channel is clean but [`Self::path_only`].
    pub(crate) fn is_certain_as_a_path(&self) -> bool {
        let as_a_path = Trust {
            path_only: false,
            ..self.clone()
        };
        as_a_path.is_certain()
    }

    /// Whether the value is known only as a path. It names the file or folder
    /// that the real build's does, whose text may have a `/` where the value has
    /// a `\`, or a separator more, by the directory the build is started from
    /// ([`super::path_fixup`]).
    ///
    /// The SDK composes its output folders this way, and what is composed from
    /// one is path-only too. (The channel starts at `ToLowerInvariant`, with which
    /// the SDK adds the framework's name to them. Its `obj\` itself is trusted as
    /// text, the known gap of `docs/msbuild-unix-path-fixup-plan.md`.)
    pub(crate) fn path_only(&self) -> bool {
        self.path_only
    }

    /// Mark a value as known only as a path.
    pub(in crate::properties) fn set_path_only(&mut self) {
        self.path_only = true;
    }

    /// Record that `expression` computes with a path-only value, unless
    /// something else is wrong with it already.
    pub(in crate::properties) fn misuse_of_a_path(&mut self, expression: &str) {
        self.unpinned
            .get_or_insert_with(|| UnpinnedRoot::PathOnly(expression.into()));
    }

    #[cfg(test)]
    pub(crate) fn shape(&self) -> TrustShape {
        let Trust {
            unpinned,
            sdk_package,
            refused,
            stale,
            path_only,
        } = self;
        TrustShape {
            unpinned: unpinned.is_some(),
            sdk_package: sdk_package.is_some(),
            refused: *refused,
            stale: stale.is_some(),
            path_only: *path_only,
        }
    }

    /// The first cause behind a reference being untrusted
    /// ([`Self::reference_is_untrusted`]), `None` exactly when it is not. The
    /// unpinned root comes first: it names the property or condition to look
    /// at, where the package taint names only the SDK.
    pub(crate) fn untrusted_cause(&self) -> Option<UntrustedCause> {
        // Staleness is published by the end-of-walk readers, not here: see
        // [`Trust::stale`].
        let Trust {
            unpinned,
            sdk_package,
            refused: _,
            stale: _,
            path_only,
        } = self;
        match (unpinned, sdk_package) {
            (Some(root), _) => Some(UntrustedCause::of_root(root)),
            (None, Some(_)) => Some(UntrustedCause::SdkPackageInput),
            (None, None) => path_only.then_some(UntrustedCause::PathOnly),
        }
    }

    /// Combine two names' trust, channel by channel — what a value referencing
    /// both of them carries.
    ///
    /// **Left-biased**, deliberately: where both sides have a witness the
    /// left one survives, so folding over a value's references in source order
    /// reports the *first* offending reference. That is the diagnostic a reader
    /// of the value wants, and it is why the join is not commutative on the
    /// nose — only on its channel-wise shape.
    ///
    /// The reference form the laws below are stated over; the walk folds with
    /// [`Trust::join_in`] and [`Trust::join_all`], each property-tested equal
    /// to it.
    #[cfg(test)]
    pub(crate) fn join(self, other: Trust) -> Trust {
        Trust {
            unpinned: self.unpinned.or(other.unpinned),
            sdk_package: self.sdk_package.or(other.sdk_package),
            refused: self.refused || other.refused,
            stale: self.stale.or(other.stale),
            path_only: self.path_only || other.path_only,
        }
    }

    /// The root cause behind a stored value the property pass could not pin
    /// down: the value chain substituted an undefined reference, read another
    /// unpinned property, or a write in the chain sat behind a gate we couldn't
    /// evaluate.
    ///
    /// The stored value is our best evaluation, but a real build can diverge,
    /// so every read — a `$(…)` expansion or a condition — re-surfaces this
    /// root as a diagnostic under the active contexts, degrading compile and
    /// package certainty exactly like a direct undefined reference. A later
    /// clean overwrite re-pins the property.
    pub(crate) fn unpinned(&self) -> Option<&UnpinnedRoot> {
        self.unpinned.as_ref()
    }

    /// Where the write came from, when the name's current value came from the
    /// SDK property pass or from an SDK property write evaluated with an
    /// untrusted condition or value.
    ///
    /// The taint is package-specific: Compile uncertainty deliberately
    /// tolerates SDK property machinery, but a later
    /// `<PackageReference Version="$(Name)">` consuming such a value must not
    /// be reported as trustworthy, because MSBuild evaluates project properties
    /// before project items.
    pub(crate) fn sdk_package(&self) -> Option<&SdkPackagePropertyTaint> {
        self.sdk_package.as_ref()
    }

    /// Whether the name's write was *refused* — the value carried an
    /// expression, item reference, or metadata reference we can't evaluate, so
    /// the binding was removed rather than stored.
    ///
    /// The real build stores that value, so a later undefined read of the name
    /// is not exact, and neither is an import point's decision resting on it. The mark
    /// then stands for the rest of the walk: a later clean write does *not*
    /// discharge it (see [`RefusedOutcome::Keep`] at the clean-write site).
    /// The one clear is the reserved-toolset seed,
    /// which re-establishes a name the real build refuses to let the document
    /// write at all.
    pub(crate) fn refused(&self) -> bool {
        self.refused
    }

    /// Why the value may be stale, if it may: it was bound when the walk
    /// passed content it could not see, which may have rewritten it, or it was
    /// computed from such a value (the cause is the opacity's).
    ///
    /// Consumed where a value decides whether a `Directory.Build.*` file joins
    /// the walk (an import point's predicate, `evaluator::directory_build`,
    /// through [`Trust::is_certain`]), where a Compile item reads one, and
    /// where the end of the walk publishes one (the property reads, the output
    /// name, the `DefineConstants` list). The projections that serve the
    /// mid-walk condition decisions, [`Trust::reference_is_untrusted`] and
    /// [`Trust::untrusted_cause`], leave this channel out: once the walk is
    /// opaque no decision is exact that rests on an unknown operand, and a
    /// stale operand alone is trusted there, which the plan measures.
    pub(crate) fn stale(&self) -> Option<&StaleCause> {
        self.stale.as_ref()
    }

    /// Whether a *reference* to this name is untrustworthy — the three channels
    /// that describe a value we hold but may have wrong.
    ///
    /// The refused channel is deliberately absent. Where it is set, the write
    /// dropped the binding, so the name surfaces to a reader as undefined and
    /// is judged there ([`Trust::refused`], consulted by the undefined-read
    /// guard). It also outlives a later clean overwrite ([`RefusedOutcome::Keep`]
    /// at that site), so a *bound* name can carry it; then the value is one we
    /// computed exactly from ordinary text, and the mark is kept for the import
    /// points alone.
    /// The stale channel is absent too ([`Trust::stale`] says why).
    pub(crate) fn reference_is_untrusted(&self) -> bool {
        let Trust {
            unpinned,
            sdk_package,
            refused: _,
            stale: _,
            path_only,
        } = self;
        unpinned.is_some() || sdk_package.is_some() || *path_only
    }

    /// Apply one write's verdict, returning the name's resulting trust.
    ///
    /// Not a join: [`TaintOutcome::Clear`] and its siblings are deliberately
    /// *non-monotone*, because a clean write genuinely re-pins a name. The join
    /// combines what several names contribute to one value; this combines what
    /// several writes do to one name, and only the former is a lattice.
    pub(crate) fn after(mut self, provenance: ResolvedProvenance) -> Trust {
        // Destructured for the same reason the projections above are: a
        // channel added to the verdict must be handled here, not defaulted.
        let PropertyProvenance {
            taint,
            unpinned,
            refused,
            stale,
            path_only,
        } = provenance;
        match taint {
            TaintOutcome::Set(taint) => self.sdk_package = Some(taint),
            TaintOutcome::Clear => self.sdk_package = None,
            TaintOutcome::Keep => {}
        }
        match unpinned {
            UnpinnedOutcome::Set(root) => self.unpinned = Some(root),
            UnpinnedOutcome::Clear => self.unpinned = None,
            UnpinnedOutcome::Keep => {}
        }
        match refused {
            RefusedOutcome::Set => self.refused = true,
            RefusedOutcome::Clear => self.refused = false,
            RefusedOutcome::Keep => {}
        }
        match stale {
            StaleOutcome::Set(cause) => self.stale = Some(cause),
            StaleOutcome::Clear => self.stale = None,
            StaleOutcome::Keep => {}
        }
        match path_only {
            PathOnlyOutcome::Set => self.path_only = true,
            PathOnlyOutcome::Clear => self.path_only = false,
            PathOnlyOutcome::Keep => {}
        }
        self
    }

    /// Mark this trust stale under `cause` unless it already is: what passing
    /// content the walk cannot see does to a value already bound.
    pub(in crate::properties) fn go_stale(&mut self, cause: &StaleCause) {
        if self.stale.is_none() {
            self.stale = Some(Arc::clone(cause));
        }
    }
}

/// What a single property write does to the SDK-package taint channel.
pub(crate) enum TaintOutcome<T> {
    /// Mark the property tainted (a write we can't trust for a later package
    /// read). Carries the write's span at the call site, and the span/origin
    /// pair resolved against the current file once the walk resolves it.
    Set(T),
    /// Clear any existing taint — a clean write re-pins the name.
    Clear,
    /// Leave the existing taint mark as-is.
    Keep,
}

/// What a single property write does to the unpinned channel.
pub(crate) enum UnpinnedOutcome {
    /// Record `root` — every later read re-surfaces it as a diagnostic.
    Set(UnpinnedRoot),
    /// Clear any existing root — a clean write under a clean gate re-pins.
    Clear,
    /// Leave the existing root as-is.
    Keep,
}

/// What a single property write does to the refused-write channel.
pub(crate) enum RefusedOutcome {
    /// Record the refusal — we stored no value, so the one the real build
    /// stored is unknown to us.
    Set,
    /// Discharge any earlier refusal — this write re-pins the name.
    Clear,
    /// Leave the existing mark as-is.
    Keep,
}

/// What a single property write does to the stale channel.
pub(crate) enum StaleOutcome {
    /// The new value rests on a stale one: record the opacity behind it.
    Set(StaleCause),
    /// The new value rests on nothing stale, under a gate that decided — it is
    /// the real build's value as of this write.
    Clear,
    /// Leave the existing mark: the write may not have happened.
    Keep,
}

impl StaleOutcome {
    /// The stale outcome of a write the property pass performed, from what the
    /// new value and its own condition read (`stale_by`): a value computed from
    /// a stale one is stale; a fresh value under a decided gate is fresh; a
    /// fresh value under a gate that may be wrong leaves the old mark, since
    /// the old value may stand.
    pub(crate) fn after_write(
        stale_by: Option<StaleCause>,
        write_condition_maybe_wrong: bool,
    ) -> Self {
        match stale_by {
            Some(cause) => StaleOutcome::Set(cause),
            None if !write_condition_maybe_wrong => StaleOutcome::Clear,
            None => StaleOutcome::Keep,
        }
    }
}

/// What a single property write does to the path-only channel.
pub(crate) enum PathOnlyOutcome {
    /// The new value is known only as a path.
    Set,
    /// The new value's text is known, under a gate that decided.
    Clear,
    /// Leave the existing mark: the write may not have happened.
    Keep,
}

impl PathOnlyOutcome {
    /// The outcome of a write the property pass performed, of a value that is
    /// `path_only` or not.
    pub(crate) fn after_write(path_only: bool, write_condition_maybe_wrong: bool) -> Self {
        match (path_only, write_condition_maybe_wrong) {
            (true, _) => PathOnlyOutcome::Set,
            (false, false) => PathOnlyOutcome::Clear,
            (false, true) => PathOnlyOutcome::Keep,
        }
    }
}

/// The provenance verdict for a single property write: what happens to **all
/// five** channels. Because a write must name an outcome for each, a new
/// write path cannot update one channel and silently forget the others.
///
/// A write site spells the taint outcome with the raw span it has to hand; the
/// walk resolves that to a [`SdkPackagePropertyTaint`] — remapped span plus
/// origin — with [`PropertyProvenance::map_taint`], and only the resolved form
/// reaches [`Trust::after`].
pub(crate) struct PropertyProvenance<T = Range<usize>> {
    pub(crate) taint: TaintOutcome<T>,
    pub(crate) unpinned: UnpinnedOutcome,
    pub(crate) refused: RefusedOutcome,
    pub(crate) stale: StaleOutcome,
    pub(crate) path_only: PathOnlyOutcome,
}

/// A [`PropertyProvenance`] whose taint payload has been resolved against the
/// file the walk is currently in.
pub(crate) type ResolvedProvenance = PropertyProvenance<SdkPackagePropertyTaint>;

impl<T> PropertyProvenance<T> {
    /// Whether the write may have stored something other than what the walk
    /// holds: any channel records a doubt.
    pub(crate) fn is_doubtful(&self) -> bool {
        matches!(self.taint, TaintOutcome::Set(_))
            || matches!(self.unpinned, UnpinnedOutcome::Set(_))
            || matches!(self.refused, RefusedOutcome::Set)
            || matches!(self.stale, StaleOutcome::Set(_))
            || matches!(self.path_only, PathOnlyOutcome::Set)
    }

    /// Resolve the taint payload, leaving the other two channels' verdicts
    /// untouched.
    pub(crate) fn map_taint<U>(self, f: impl FnOnce(T) -> U) -> PropertyProvenance<U> {
        PropertyProvenance {
            taint: self.taint.map(f),
            unpinned: self.unpinned,
            refused: self.refused,
            stale: self.stale,
            path_only: self.path_only,
        }
    }
}

impl<T> TaintOutcome<T> {
    /// The taint outcome of a write the property pass performed: taint it
    /// when the value/condition is untrusted, else clear unless a prior
    /// taint must be preserved (an earlier untrusted write to the same
    /// name whose divergence still stands).
    pub(crate) fn after_write(taints_property: bool, payload: T, preserve_existing: bool) -> Self {
        if taints_property {
            TaintOutcome::Set(payload)
        } else if preserve_existing {
            TaintOutcome::Keep
        } else {
            TaintOutcome::Clear
        }
    }

    /// Replace the payload, keeping the verdict — how a raw span becomes a
    /// span/origin pair once the walk knows which file it is in.
    pub(crate) fn map<U>(self, f: impl FnOnce(T) -> U) -> TaintOutcome<U> {
        match self {
            TaintOutcome::Set(payload) => TaintOutcome::Set(f(payload)),
            TaintOutcome::Clear => TaintOutcome::Clear,
            TaintOutcome::Keep => TaintOutcome::Keep,
        }
    }
}

impl UnpinnedOutcome {
    /// The unpinned outcome of a write the property pass performed:
    /// `unpinned_by` is the root cause when the new value (or the gate it
    /// sat behind) leans on one; a clean value under a clean gate re-pins,
    /// while a clean value under a still-uncertain gate leaves the prior
    /// state untouched.
    pub(crate) fn after_write(
        unpinned_by: Option<UnpinnedRoot>,
        write_condition_maybe_wrong: bool,
    ) -> Self {
        match unpinned_by {
            Some(root) => UnpinnedOutcome::Set(root),
            None if !write_condition_maybe_wrong => UnpinnedOutcome::Clear,
            None => UnpinnedOutcome::Keep,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn unpinned_root_strategy() -> impl Strategy<Value = UnpinnedRoot> {
        prop_oneof![
            "[ab]".prop_map(|name| UnpinnedRoot::undefined(&name, None)),
            "[ab]".prop_map(|text| UnpinnedRoot::UnsupportedCondition(text.into())),
        ]
    }

    fn taint_strategy() -> impl Strategy<Value = SdkPackagePropertyTaint> {
        (
            0usize..3,
            prop_oneof![
                Just(DiagnosticOrigin::Buffer),
                Just(DiagnosticOrigin::Imported)
            ],
        )
            .prop_map(|(start, origin)| SdkPackagePropertyTaint {
                span: start..start + 1,
                origin,
            })
    }

    fn opacity_strategy() -> impl Strategy<Value = StaleCause> {
        "[ab]".prop_map(|cause| Arc::new(OpacityCause::Unentered(cause.into())))
    }

    /// A deliberately tiny alphabet: the interesting cases are the ones where
    /// two operands both carry a witness and the join has to pick, so the
    /// witnesses must collide often.
    fn trust_strategy() -> impl Strategy<Value = Trust> {
        (
            proptest::option::of(unpinned_root_strategy()),
            proptest::option::of(taint_strategy()),
            any::<bool>(),
            proptest::option::of(opacity_strategy()),
            any::<bool>(),
        )
            .prop_map(|(unpinned, sdk_package, refused, stale, path_only)| Trust {
                unpinned,
                sdk_package,
                refused,
                stale,
                path_only,
            })
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

        /// The soundness law, and the only one that would let a defect through:
        /// a join may not manufacture certainty. Everything else here is about
        /// the join being a sane thing to fold with; this is about it being
        /// *safe* to fold with.
        #[test]
        fn join_is_certain_only_when_both_sides_are(
            a in trust_strategy(),
            b in trust_strategy(),
        ) {
            let both_certain = a.is_certain() && b.is_certain();
            prop_assert_eq!(a.join(b).is_certain(), both_certain);
        }

        /// The fold `Trust::CERTAIN` starts from must not be a source of
        /// certainty either: a value referencing any untrusted name is
        /// untrusted, however many trusted names surround it. This is the law
        /// as the raw-text scan actually uses it.
        #[test]
        fn folding_over_references_is_certain_only_when_every_one_is(
            parts in proptest::collection::vec(trust_strategy(), 0..6),
        ) {
            let every_part_certain = parts.iter().all(Trust::is_certain);
            let folded = parts.into_iter().fold(Trust::CERTAIN, Trust::join);
            prop_assert_eq!(folded.is_certain(), every_part_certain);
        }

        /// The in-place join the expansion folds with is [`Trust::join`].
        #[test]
        fn join_in_is_join(a in trust_strategy(), b in trust_strategy()) {
            let mut in_place = a.clone();
            in_place.join_in(&b);
            prop_assert_eq!(in_place, a.join(b));
        }

        #[test]
        fn join_all_is_the_fold(parts in proptest::collection::vec(trust_strategy(), 0..6)) {
            let folded = parts.iter().cloned().fold(Trust::CERTAIN, Trust::join);
            prop_assert_eq!(Trust::join_all(&parts), folded);
        }

        #[test]
        fn certain_is_a_two_sided_identity(a in trust_strategy()) {
            prop_assert_eq!(a.clone().join(Trust::CERTAIN), a.clone());
            prop_assert_eq!(Trust::CERTAIN.join(a.clone()), a);
        }

        #[test]
        fn join_is_idempotent(a in trust_strategy()) {
            prop_assert_eq!(a.clone().join(a.clone()), a);
        }

        #[test]
        fn join_is_associative(
            a in trust_strategy(),
            b in trust_strategy(),
            c in trust_strategy(),
        ) {
            prop_assert_eq!(
                a.clone().join(b.clone()).join(c.clone()),
                a.join(b.join(c)),
            );
        }

        /// Commutative on the verdict, and *only* on the verdict — the
        /// witnesses are first-cause-wins, so the operand order decides which
        /// one is reported. Pinned at this granularity on purpose: a stronger
        /// claim would be false, and a weaker one would not rule out an
        /// order-dependent verdict.
        #[test]
        fn join_is_commutative_on_the_verdict(
            a in trust_strategy(),
            b in trust_strategy(),
        ) {
            prop_assert_eq!(
                a.clone().join(b.clone()).shape(),
                b.join(a).shape(),
            );
        }

        /// The left bias is load-bearing for diagnostics, so it is pinned
        /// rather than left as an accident of the implementation.
        #[test]
        fn join_keeps_the_left_witness(
            a in trust_strategy(),
            b in trust_strategy(),
        ) {
            let joined = a.clone().join(b.clone());
            if a.unpinned().is_some() {
                prop_assert_eq!(joined.unpinned(), a.unpinned());
            } else {
                prop_assert_eq!(joined.unpinned(), b.unpinned());
            }
            if a.sdk_package().is_some() {
                prop_assert_eq!(joined.sdk_package(), a.sdk_package());
            } else {
                prop_assert_eq!(joined.sdk_package(), b.sdk_package());
            }
            if a.stale().is_some() {
                prop_assert_eq!(joined.stale(), a.stale());
            } else {
                prop_assert_eq!(joined.stale(), b.stale());
            }
        }

        /// `reference_is_untrusted` is a *subset* projection, and the subset is
        /// the decision. Pinned in both directions so that widening it — the
        /// obvious "tidy-up", and a behaviour change — cannot pass silently.
        #[test]
        fn a_reference_is_untrusted_by_the_three_value_channels_only(a in trust_strategy()) {
            prop_assert_eq!(
                a.reference_is_untrusted(),
                a.unpinned().is_some() || a.sdk_package().is_some() || a.path_only(),
            );
            let refusal_alone = Trust {
                unpinned: None,
                sdk_package: None,
                refused: true,
                stale: None,
                path_only: false,
            };
            prop_assert!(!refusal_alone.reference_is_untrusted());
            prop_assert!(!refusal_alone.is_certain());
            let staleness_alone = Trust {
                unpinned: None,
                sdk_package: None,
                refused: false,
                stale: Some(Arc::new(OpacityCause::Unentered("x".into()))),
                path_only: false,
            };
            prop_assert!(!staleness_alone.reference_is_untrusted());
            prop_assert!(staleness_alone.untrusted_cause().is_none());
            prop_assert!(!staleness_alone.is_certain());
        }
    }

    /// Every channel must be reachable from a certain start, or a test suite
    /// that only ever exercises four of five would look complete.
    #[test]
    fn each_channel_alone_defeats_certainty() {
        for provenance in [
            ResolvedProvenance {
                taint: TaintOutcome::Set(SdkPackagePropertyTaint {
                    span: 0..1,
                    origin: DiagnosticOrigin::Buffer,
                }),
                unpinned: UnpinnedOutcome::Keep,
                refused: RefusedOutcome::Keep,
                stale: StaleOutcome::Keep,
                path_only: PathOnlyOutcome::Keep,
            },
            ResolvedProvenance {
                taint: TaintOutcome::Keep,
                unpinned: UnpinnedOutcome::Set(UnpinnedRoot::undefined("X", None)),
                refused: RefusedOutcome::Keep,
                stale: StaleOutcome::Keep,
                path_only: PathOnlyOutcome::Keep,
            },
            ResolvedProvenance {
                taint: TaintOutcome::Keep,
                unpinned: UnpinnedOutcome::Keep,
                refused: RefusedOutcome::Set,
                stale: StaleOutcome::Keep,
                path_only: PathOnlyOutcome::Keep,
            },
            ResolvedProvenance {
                taint: TaintOutcome::Keep,
                unpinned: UnpinnedOutcome::Keep,
                refused: RefusedOutcome::Keep,
                stale: StaleOutcome::Set(Arc::new(OpacityCause::Unentered("x".into()))),
                path_only: PathOnlyOutcome::Keep,
            },
            ResolvedProvenance {
                taint: TaintOutcome::Keep,
                unpinned: UnpinnedOutcome::Keep,
                refused: RefusedOutcome::Keep,
                stale: StaleOutcome::Keep,
                path_only: PathOnlyOutcome::Set,
            },
        ] {
            assert!(
                !Trust::CERTAIN.after(provenance).is_certain(),
                "a write that sets one channel must leave the name uncertain"
            );
        }
    }

    /// `after` is where the non-monotone half lives: a clean write re-pins.
    /// Asserted per channel so a clear that services two channels and misses
    /// the third fails here rather than in a differential.
    #[test]
    fn a_clearing_write_restores_certainty_on_every_channel() {
        let dirty = Trust::CERTAIN.after(ResolvedProvenance {
            taint: TaintOutcome::Set(SdkPackagePropertyTaint {
                span: 0..1,
                origin: DiagnosticOrigin::Buffer,
            }),
            unpinned: UnpinnedOutcome::Set(UnpinnedRoot::undefined("X", None)),
            refused: RefusedOutcome::Set,
            stale: StaleOutcome::Set(Arc::new(OpacityCause::Unentered("x".into()))),
            path_only: PathOnlyOutcome::Set,
        });
        assert_eq!(
            dirty.shape(),
            TrustShape {
                unpinned: true,
                sdk_package: true,
                refused: true,
                stale: true,
                path_only: true,
            }
        );
        let cleared = dirty.after(ResolvedProvenance {
            taint: TaintOutcome::Clear,
            unpinned: UnpinnedOutcome::Clear,
            refused: RefusedOutcome::Clear,
            stale: StaleOutcome::Clear,
            path_only: PathOnlyOutcome::Clear,
        });
        assert_eq!(cleared, Trust::CERTAIN);
    }
}
