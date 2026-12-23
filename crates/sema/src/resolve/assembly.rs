//! Resolution of dotted paths into referenced assemblies.

use crate::FcsRange as _;
use borzoi_assembly::{EntityKind, UnionCases};
use borzoi_cst::syntax::SyntaxToken;
use borzoi_cst::syntax::TextRange;

use crate::assembly_env::{AheadOfType, EntityHandle, StaticLookup};

use super::model::{ContributorKind, DeclineCause, DeclineSite, DeferredReason, Resolution};
use super::open_scope::PrefixRef;
use super::path_set::PathPrefixes;
use super::state::{AssemblyPath, Resolver, ShadowVeto, TieredResolution, TypePathReading};
use crate::names::{NameKey, PathKey, Segments};

/// Where a value path's walk below its rooting stands
/// ([`Resolver::descend_value_path`]): the next segment to read, the entity
/// it is read in, and what the walk has recorded and learned on the way.
struct ValueDescent {
    /// The index into the full path of the next segment to read.
    next: usize,
    /// The entity that segment is looked up in.
    parent: EntityHandle,
    /// Whether the walk passed through a resolved abbreviation.
    via_alias: bool,
    /// Whether a `[<RequireQualifiedAccess>]` case of a name the walk read
    /// past is FCS's reading if this one supplies nothing.
    rqa_case_fallback: bool,
    /// The records so far, one per segment before `next`.
    recs: Vec<(TextRange, Resolution)>,
}

/// Where a type path's walk below its rooting stands
/// ([`Resolver::descend_type_path`]).
struct TypeDescent {
    /// The index into the full path of the next segment to read.
    next: usize,
    /// The entity that segment is looked up in: the last named entity, or
    /// its target when that is an abbreviation.
    parent: EntityHandle,
    /// The entity the last segment read names.
    named: EntityHandle,
    /// Whether the walk passed through a resolved abbreviation.
    via_alias: bool,
    /// The records so far, by source segment index.
    idx_recs: Vec<(usize, Resolution)>,
}

/// Whether one candidate of a type-and-module pair supplies the rest of the
/// path ([`Resolver::companion_pair_reading`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairSupply {
    /// Every segment after the pair is read, to a member, a case or an
    /// entity that is a value where the path ends.
    Supplies,
    /// A segment after the pair names nothing on what precedes it.
    Absent,
    /// Anything else: an occupied segment the walk cannot name, a declined
    /// reading, a path ending on a non-value.
    Unknown,
}

/// One candidate that **owns** a path at one rooting position — the unit
/// [`Resolver::unopposed_owner`] decides between.
struct PositionOwner {
    /// The rooting position (the index of the segment the reading rooted at);
    /// longer is higher priority.
    position: usize,
    handle: EntityHandle,
    payload: Vec<(TextRange, Resolution)>,
    /// Whether the position's candidates are exactly one module and one type
    /// the walk may choose between ([`Resolver::pair_is_choosable`]); a
    /// candidate whose reading is only partial still counts.
    lone_pair: bool,
}

/// What one rooting position yielded: the candidates that owned the path, in
/// candidate order, and the highest-priority partial for when none did.
struct PositionReading {
    owners: Vec<PositionOwner>,
    partial: Option<Vec<(TextRange, Resolution)>>,
}

impl<'a> Resolver<'a> {
    /// Compute — *without recording* — how a dotted path resolves into the
    /// referenced assemblies, under an opened-namespace `prefix` (empty for a
    /// directly fully-qualified path). Pure, so the caller can compare
    /// candidates across several opens, and — crucially — distinguish a path
    /// something already holds ([`AssemblyPath::Occupied`], whose payload names
    /// the occupant, and which must defer rather than fall through to another
    /// open) from a genuine non-match ([`AssemblyPath::NoMatch`], which may try
    /// the next open).
    ///
    /// On a hit it records [`Resolution::Entity`] at the rooting type's segment
    /// (and each nested-type segment) and [`Resolution::Member`] at the
    /// whole-path range — mirroring how FCS reports the rightmost long-id item
    /// spanning the whole path and intermediate items at their own segment.
    /// `prefix` segments are implicit (no source token); a full-path index `i`
    /// maps to source token `segments[i - prefix.len()]` for `i >= prefix.len()`.
    /// The rooting type's name must be a source segment, so an opened path that
    /// is *itself* a type (`open type`) yields `NoMatch`.
    ///
    /// A value-path head writes **no** generic arity — a type application cannot
    /// appear in expression position — but that does not restrict the rooting to
    /// arity 0: FCS infers the arguments (`FS1125`) and binds the generic type,
    /// so the rooting is chosen from the whole candidate set at the name and by
    /// which member of it owns the path
    /// ([`Self::rooting_candidates`], [`Self::rooting_reading`]).
    pub(super) fn assembly_path_records(
        &self,
        prefix: PathKey<'_>,
        segments: &[SyntaxToken],
        source: &Segments,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        debug_assert_eq!(segments.len(), source.texts.len());
        let base = prefix.text.len();
        let mut names: Vec<String> = prefix.text.to_vec();
        names.extend(source.texts.iter().cloned());
        // The ids of `names[..k]`, for the project shadow below: a namespace
        // the env's table never interned holds no type.
        let prefixes = PathPrefixes::under(self.assemblies.names(), prefix, &source.names, &names);

        // Decline a path F# resolves within the project (see
        // [`Self::project_shadow_cause`]), searched before referenced
        // assemblies. A path shadowed *only* by the current module's own name is
        // a self-qualifier FCS does not bind into the current module (`M.x` inside
        // `M` is FS0039), so an `open` / implicit `[<AutoOpen>]` may still supply
        // it (`List.fold` inside `module List` → `Microsoft.FSharp.Collections`):
        // it defers at the *root* but must not preempt the opens tier.
        if let Some(cause) = self.project_shadow_cause(&prefixes) {
            // Two questions, and they are not the same one:
            //
            // - is the **written** path a self-qualifier? A fact about what the
            //   user wrote, so it is asked of the source slice. The
            //   prefix-expanded `N.List.rev` for a written `List.rev` has head
            //   `N`, a namespace segment in no module chain, so asking it there
            //   classifies the reading `Occupied` and preempts the very
            //   opens the `module List` augmentation idiom falls through to.
            // - is *this reading's* shadow that same self module? Only then may
            //   the reading be held rather than deferred at. A prefixed reading
            //   can be shadowed by something else entirely — with a preceding
            //   file's `Q.List.rev` and `namespace X; open Q; module List`, the
            //   `Q` reading is shadowed by a real project member FCS binds, and
            //   holding it would let the walk fall through to FSharp.Core.
            //   The self module's own reading is exactly the reconstructed self
            //   path, so that equality is the test; a self-qualifier the
            //   reconstruction cannot place (`rooted_at_current_module` alone)
            //   is conservatively a plain project shadow.
            //
            // For the as-written reading the two slices are equal and the
            // expanded path is the source path, so only prefixed readings change.
            let written = &names[base..];
            let shadow_is_the_self_module = base == 0
                || self
                    .self_qualified_member_path(written)
                    .is_some_and(|reconstructed| reconstructed == names);
            //
            // A self-qualifier read under a prefix is the head the walk
            // supplied, not a name in scope, so the reading goes on to the
            // assembly half at that prefix; only the as-written one keeps
            // its place at the root. The same holds for a head that names a
            // project module which provably lacks the next segment
            // ([`Self::project_module_head_lacks_the_next_segment`]).
            let self_module = shadow_is_the_self_module && self.self_module_shadow_only(written);
            if self_module && base == 0 {
                return AssemblyPath::SelfModuleShadowed;
            }
            if !self_module
                && !(cause == DeclineCause::ProjectPathShadow
                    && self.project_module_head_lacks_the_next_segment(&names[..base], written))
            {
                return AssemblyPath::Occupied(cause);
            }
            return match self.assembly_path_records_unshadowed(prefix, segments, source) {
                // An assembly module (or namespace) at the same path merges with
                // the project module, and FCS reads modules before types.
                AssemblyPath::Resolved { payload, owns_path }
                    if !self.records_root_at_a_type(&payload, segments) =>
                {
                    AssemblyPath::Resolved { payload, owns_path }
                }
                // A type at the same path: a module further down may still
                // supply the path ahead of it.
                AssemblyPath::Resolved { .. } => AssemblyPath::Occupied(cause),
                AssemblyPath::NoMatch => AssemblyPath::ReadPastProjectHead(cause),
                other => other,
            };
        }
        self.assembly_path_records_unshadowed(prefix, segments, source)
    }

    /// [`Self::assembly_path_records`] once no project declaration shadows
    /// the reading, or the shadow has been read past.
    fn assembly_path_records_unshadowed(
        &self,
        prefix: PathKey<'_>,
        segments: &[SyntaxToken],
        source: &Segments,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        let base = prefix.text.len();
        let mut names: Vec<String> = prefix.text.to_vec();
        names.extend(source.texts.iter().cloned());
        let n = names.len();
        let prefixes = PathPrefixes::under(self.assemblies.names(), prefix, &source.names, &names);

        // Walk **every** rooting position — each prefix whose
        // `(namespace, name)` names a public top-level entity and whose name is
        // a source segment (`k >= base`) — collect every reading that owns the
        // whole path, and commit only if the owner is **unique**.
        //
        // Uniqueness is the invariant, not an optimisation. The head names a
        // candidate *set* at each of several positions, so "the first owner I
        // found" is decided by walk order, and every review round found a shape
        // where that order was not FCS's: a companion module beside its type, a
        // generic type family (`C<'T>` and `C<'T,'U>` both carrying the tail,
        // where the source's written type arguments — which do not reach this
        // walk — pick between them), and one DLL's type at a longer position
        // against another's module at a shorter one, which FCS decides by
        // reference order. Committing only an unopposed owner makes all of them
        // deferrals instead of guesses (codex review rounds 1-4).
        //
        // Two contested shapes still commit, both a module and its **own
        // companion types** — same position, same DLL: at the written head,
        // the module, the fsi-measured tie-break (`Holder.Tail` with the name
        // on both); through a written namespace qualifier, the module's one
        // companion type, where it is the only other candidate and supplies
        // the rest (see [`Self::unopposed_owner`]).
        let mut partial: Option<Vec<(TextRange, Resolution)>> = None;
        let mut owners: Vec<PositionOwner> = Vec::new();
        let mut any_rooting = false;
        for k in (base..n).rev() {
            let candidates = self.rooting_candidates(
                PathKey::new(prefixes.id(k), &names[..k]),
                NameKey::new(source.names[k - base], &names[k]),
            );
            if candidates.is_empty() {
                continue;
            }
            any_rooting = true;
            match self.rooting_at(&names, segments, base, k, &candidates) {
                // A position that cannot be *named* — a merged rooting, an
                // opaque abbreviation, a project shadow — decides the reading
                // where it sits, because rooting *shorter* over it would commit
                // exactly where FCS's own lookup is undecidable for us. Unless
                // a **longer** position already owned the path: that one is
                // higher priority, and an undecidable candidate below it never
                // gets a say.
                Err(verdict) => {
                    if owners.is_empty() {
                        return verdict;
                    }
                }
                Ok(reading) => {
                    owners.extend(reading.owners);
                    if let Some(p) = reading.partial {
                        partial.get_or_insert(p);
                    }
                }
            }
        }
        if !any_rooting {
            return AssemblyPath::NoMatch;
        }
        if let Some(owner) = self.unopposed_owner(segments, &owners, base) {
            return AssemblyPath::Resolved {
                payload: owner,
                owns_path: true,
            };
        }
        if !owners.is_empty() {
            return AssemblyPath::ContestedRooting;
        }
        // A rooting exists and nothing owned the path, so the reading matches
        // only partially — the fall-through the tier walk holds and a
        // lower-priority *prefix* may supersede.
        AssemblyPath::Resolved {
            payload: partial.unwrap_or_else(|| {
                segments
                    .iter()
                    .map(|seg| {
                        (
                            seg.fcs_range(),
                            Resolution::Deferred(DeferredReason::QualifiedAccess),
                        )
                    })
                    .collect()
            }),
            owns_path: false,
        }
    }

    /// The one owner a reading may commit, or `None` when the owners are
    /// contested.
    ///
    /// `owners` is in walk order — longest position first, and within a position
    /// [`Self::rooting_candidates`]'s order — so its head is the
    /// highest-priority one. A single owner commits. Several commit only where
    /// an **authoritative module** is ahead of owners that are all its own
    /// same-position, same-DLL companions: at the written head, the module,
    /// the measured tie-break (`Holder.Tail` binding the module's `let` over
    /// the type's `static member`, fsi); through a written namespace
    /// qualifier, the module's one companion type, as below. Anything else —
    /// two arities of one type family, two DLLs, two positions — is a choice
    /// we cannot make the way FCS makes it, so it defers.
    ///
    /// The module wins only where it roots at the path's **written head**
    /// (`base`, the first source segment): FCS resolves that head in the
    /// environment (`ResolveExprLongIdentPrim`, `moduleSearch` first). A head
    /// the source reaches through a namespace qualifier it writes
    /// (`N.Holder.Tail`) FCS resolves in the namespace
    /// (`ResolveExprLongIdentInModuleOrNamespace`), which searches **types
    /// first** — FSharp.Core's
    /// `Microsoft.FSharp.Core.CompilerServices.ResumableCode.Combine` binds the
    /// delegate type's inherited `Delegate.Combine`, not the module's `Combine`
    /// — so there the module's single companion type that owns the path wins.
    fn unopposed_owner(
        &self,
        segments: &[SyntaxToken],
        owners: &[PositionOwner],
        base: usize,
    ) -> Option<Vec<(TextRange, Resolution)>> {
        let (first, rest) = owners.split_first()?;
        if rest.is_empty() {
            return Some(first.payload.clone());
        }
        let companions = self.assemblies.is_authoritative_module(first.handle)
            && rest.iter().all(|o| {
                o.position == first.position
                    && self.assemblies.distinct_dlls(&[first.handle, o.handle]) == 1
            });
        if !companions {
            return None;
        }
        if first.position == base {
            return Some(first.payload.clone());
        }
        // Through a written namespace qualifier the types go first, so the
        // module's one companion type that owns the path is the reading. A
        // second type of the name, even one whose reading is only partial, is
        // a choice the walk does not make: FCS searches the types by
        // ascending arity, and may find in the first what the walk does not
        // read (a union case before the path's end).
        // A type that owns the path only through a member the walk cannot
        // name may hold nothing FCS reads, which then goes on to the module.
        match rest {
            [only]
                if first.lone_pair
                    && !self.assemblies.is_authoritative_module(only.handle)
                    && self.payload_supplies(segments, only.position + 1 - base, &only.payload) =>
            {
                Some(only.payload.clone())
            }
            _ => None,
        }
    }

    /// The reading at one rooting **position**: every candidate that owns the
    /// path, plus the highest-priority partial for when none does.
    ///
    /// Every candidate is walked — there is no early return on the first owner —
    /// because the caller's commit rule is *uniqueness*, and it cannot see a
    /// second owner this function never looked for. `Err` carries a verdict that
    /// decides the whole reading where it sits (a merged rooting, an opaque
    /// abbreviation, a project shadow).
    fn rooting_at(
        &self,
        names: &[String],
        segments: &[SyntaxToken],
        base: usize,
        k: usize,
        candidates: &[EntityHandle],
    ) -> Result<PositionReading, AssemblyPath<Vec<(TextRange, Resolution)>>> {
        let mut reading = PositionReading {
            owners: Vec::new(),
            partial: None,
        };
        let lone_pair = candidates.len() == 2 && self.pair_is_choosable(candidates);
        for &candidate in candidates {
            match self.rooting_reading(names, segments, base, k, candidate) {
                // A reading that stops on a non-value owns nothing: FCS's
                // expression-position lookup wants a value, and a module — or a
                // record, union, interface, enum — is not one. Demoting it to a
                // partial here, rather than letting the candidate order decide,
                // is what keeps such an entity from capturing a path that a
                // shorter rooting or another candidate really supplies.
                AssemblyPath::Resolved { payload, .. }
                    if self.reading_stops_on_a_non_value(segments, &payload) =>
                {
                    if reading.partial.is_none() {
                        reading.partial = Some(payload);
                    }
                }
                AssemblyPath::Resolved {
                    payload,
                    owns_path: true,
                } => reading.owners.push(PositionOwner {
                    position: k,
                    handle: candidate,
                    payload,
                    lone_pair,
                }),
                AssemblyPath::Resolved {
                    payload,
                    owns_path: false,
                } => {
                    if reading.partial.is_none() {
                        reading.partial = Some(payload);
                    }
                }
                AssemblyPath::NoMatch => {}
                // An undecidable candidate — an opaque abbreviation, a merged
                // rooting — stays a **contender**: it might be what FCS binds,
                // so a candidate the walk reached earlier must not commit over
                // it. The single exception is the proven companion tie, an
                // authoritative module ahead of same-DLL siblings, which is
                // `WidgetC.Make`: a `ModuleSuffix` module beside an abbreviation
                // of the same name, where FCS binds the module's `Make`
                // (fcs-dump) and the alias must not veto it (codex review). Only
                // at the written head, for the reason [`Self::unopposed_owner`]
                // gives: through a written namespace qualifier FCS searches the
                // types first.
                verdict => {
                    let companion_tie = reading.owners.first().is_some_and(|owner| {
                        k == base
                            && self.assemblies.is_authoritative_module(owner.handle)
                            && self.assemblies.distinct_dlls(&[owner.handle, candidate]) == 1
                    });
                    if !companion_tie {
                        return Err(verdict);
                    }
                }
            }
        }
        Ok(reading)
    }

    /// The public top-level entities one reading may root at, in the order F#
    /// prefers them when more than one **owns** the path.
    ///
    /// One `(namespace, name)` holds a whole set: a type and its companion
    /// module (`type TypeInfo<'a,'b>` beside `module TypeInfo`, which fsc emits
    /// as `TypeInfoModule` while F# source spells it bare), and types at
    /// several generic arities. The order is **module first, then types by
    /// ascending arity**:
    ///
    /// - module over type is fsi-measured — with `let Tail` in the module and a
    ///   `static member Tail` on the type, `Holder.Tail` returns the module's.
    ///   **Authoritative** module-ness only: a non-authoritative assembly's
    ///   `Module` kind is an IL heuristic FCS does not share (it imports the
    ///   type through IL, where a module reads as a plain type), so preferring
    ///   it there would move the candidate FCS actually binds out of first place
    ///   (codex review). Such an entity keeps its place among the types;
    /// - the *written* arity of a value-path head is always 0 (a type
    ///   application cannot appear there), and FCS infers the type arguments
    ///   rather than requiring them (`FS1125`), so a generic type is reachable
    ///   here at all — which is why the arity-keyed first-wins slot this
    ///   replaced could not see `MethodBody<'a>` under a bare `MethodBody`.
    fn rooting_candidates(&self, namespace: PathKey<'_>, name: NameKey<'_>) -> Vec<EntityHandle> {
        let mut candidates = self.assemblies.public_entities_named_at(namespace, name);
        candidates.sort_by_key(|&h| {
            (
                !self.assemblies.is_authoritative_module(h),
                self.assemblies.entity(h).generic_parameters.len(),
            )
        });
        candidates
    }

    /// Whether a reading's **terminal segment** landed on an entity that is not
    /// an expression value — the shape that captures no path.
    ///
    /// FCS's expression-position lookup wants a value: `Lib.C` binds the class
    /// `C`'s constructor, and where `C` is a module, a record, a union, an
    /// interface, an enum or a static class it binds *nothing at all* and the
    /// lookup goes on elsewhere (fcs-dump-measured per shape). So such a reading
    /// is a **non-owner** rather than merely a lower preference — the candidate
    /// order must not decide it, since with no tail to walk every candidate
    /// would otherwise own the path and the order alone would pick, and a
    /// *shorter* rooting whose module supplies a `let` of the name must still
    /// win (codex review rounds 2 and 3). The type walk has the same rule for a
    /// module leaf.
    ///
    /// A resolved static member or union case records across the *whole* path
    /// rather than the terminal segment, so this recognises only a bare entity.
    /// A **non-authoritative** module is deliberately not treated as one: there
    /// its `Module` kind is an IL heuristic FCS does not share, and it imports
    /// the type as a plain class, so [`AssemblyEnv::terminal_expression_value`](crate::AssemblyEnv::terminal_expression_value)
    /// answers for the shape FCS actually sees.
    fn reading_stops_on_a_non_value(
        &self,
        segments: &[SyntaxToken],
        payload: &[(TextRange, Resolution)],
    ) -> bool {
        segments.last().is_some_and(|last| {
            let terminal = last.fcs_range();
            payload.iter().any(|&(range, res)| {
                range == terminal
                    && matches!(res, Resolution::Entity(h) if !self.assemblies.terminal_expression_value(h))
            })
        })
    }

    /// One rooting candidate's reading: the cross-DLL merge check at *its* key,
    /// then the descent below it.
    ///
    /// FCS merges same-FQN roots across references and binds the latest
    /// accessible one, which sema does not model, so at a merged rooting we can
    /// never name a target. The merge is nonetheless *tail-sensitive*: when no
    /// contestant supplies the tail FCS skips the rooting entirely, so the
    /// collision is decided by counting **suppliers**
    /// ([`Self::contest_has_a_supplier`]), not by the collision itself.
    ///
    /// The count is per `(namespace, name, arity)` — the key a merge actually
    /// happens at — so a same-DLL companion module, and a `type Alias = Widget`
    /// beside a generic `type Alias<'T>`, are not collisions (codex review).
    fn rooting_reading(
        &self,
        names: &[String],
        segments: &[SyntaxToken],
        base: usize,
        k: usize,
        candidate: EntityHandle,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        let arity = self.assemblies.entity(candidate).generic_parameters.len();
        let contestants =
            self.assemblies
                .public_types_named_at_arity(&names[..k], &names[k], arity);
        if self.assemblies.distinct_dlls(&contestants) > 1 {
            let supplied = self.contest_has_a_supplier(
                contestants,
                |handle| self.assembly_path_records_from_root(names, segments, base, k, handle),
                // A reading that stops on a non-value supplies nothing — see
                // [`Self::reading_stops_on_a_non_value`]. This is not commit safety
                // (nothing is committed at a contest); it decides whether the
                // contest has *any* supplier, and so whether a lower-priority
                // reading that does resolve may still win (codex review round
                // 8).
                |reading| {
                    reading.may_own_path()
                        && !matches!(
                            reading,
                            AssemblyPath::Resolved { payload, .. }
                                if self.reading_stops_on_a_non_value(segments, payload)
                        )
                },
            );
            return if supplied {
                AssemblyPath::ContestedRooting
            } else {
                // No candidate supplies the tail: an ordinary **partial**
                // reading a lower priority may supersede. Its records defer at
                // every segment — the rooting exists, but naming *which* DLL's
                // type it is remains the thing we cannot do.
                AssemblyPath::Resolved {
                    payload: segments
                        .iter()
                        .map(|seg| {
                            (
                                seg.fcs_range(),
                                Resolution::Deferred(DeferredReason::QualifiedAccess),
                            )
                        })
                        .collect(),
                    owns_path: false,
                }
            };
        }

        self.assembly_path_records_from_root(names, segments, base, k, candidate)
    }

    /// Whether **any** candidate at a contested rooting FQN could satisfy the
    /// path — the one place both walks decide a cross-DLL collision.
    ///
    /// FCS merges same-FQN roots across differently-named references and binds
    /// the latest *accessible* one, which sema does not model (`lookup_type` is
    /// first-wins), so at a merged rooting we can never name a target: any
    /// supplier at all means **defer**. The merged lookup is nonetheless
    /// *tail-sensitive* — when no candidate supplies the tail FCS skips the
    /// rooting entirely (fsi-verified 2026-07-25 with three probe libraries) —
    /// so "any supplier" is the question worth asking, and a `false` here lets
    /// a lower-priority reading that completes the path win.
    ///
    /// Committing when exactly *one* candidate supplies the path would match
    /// FCS more often (fsi: with only `DupA`'s `High.Color` carrying `OnlyOnA`,
    /// `Color.OnlyOnA` binds it despite being the earlier reference), and an
    /// earlier revision did. It is deliberately not done: "supplies the path"
    /// has to agree with FCS's notion exactly for such a commit to be safe, and
    /// review found three shapes where it did not — a terminal module, a
    /// non-authoritative module kind, and a union-case tail (union constructors
    /// live in `union_cases`, not `members`, so an owning union reads as
    /// absent). Each was a *wrong target*, the one outcome D5 forbids, whereas
    /// deferring costs only coverage in an already-rare shape.
    ///
    /// The caller supplies `walk`, its own post-rooting descent, and
    /// `is_supplier`. `may_own_path` is the base test: everything except a
    /// genuinely-absent tail, so a candidate that *defers* still counts (it may
    /// satisfy the path on a surface we do not model).
    /// `is_supplier` is the position's own test, since "can satisfy the path"
    /// is not the same question in both walks: the type walk additionally
    /// rejects a **module leaf**, which is outside the terminal type namespace
    /// at every depth (codex review round 5).
    fn contest_has_a_supplier<T>(
        &self,
        candidates: Vec<EntityHandle>,
        walk: impl Fn(EntityHandle) -> AssemblyPath<T>,
        is_supplier: impl Fn(&AssemblyPath<T>) -> bool,
    ) -> bool {
        candidates
            .into_iter()
            .any(|handle| is_supplier(&walk(handle)))
    }

    /// One reading's walk *below* an already-chosen rooting type — the body of
    /// [`Self::assembly_path_records`] past its longest-public-type-prefix
    /// search, parameterised by the rooting `type_handle` so a **contested**
    /// rooting can ask the same question of each contestant rather than of the
    /// first-wins slot alone.
    ///
    /// `names` is the full prefix-plus-segments path, `base` the prefix length
    /// and `k` the index of the rooting segment (`names[k]`, source token
    /// `segments[k - base]`). The rooting is given, so the reading at minimum
    /// matches partially — unless FCS's in-namespace search reads a sibling
    /// exception of the name instead ([`AheadOfType::SiblingException`]), when
    /// this candidate is no reading at all: [`AssemblyPath::NoMatch`].
    fn assembly_path_records_from_root(
        &self,
        names: &[String],
        segments: &[SyntaxToken],
        base: usize,
        k: usize,
        type_handle: EntityHandle,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        let n = names.len();

        // A rooting reached through a namespace qualifier the source writes is
        // a name FCS looks up *in* that namespace
        // (`ResolveExprLongIdentInModuleOrNamespace`), which reads an exception
        // or a union case of the name ahead of a type or module — see
        // [`AheadOfType`]. (A rooting at the written head is looked up in the
        // environment instead, where a type or module goes first.)
        //
        // An exception it reads is the whole reading: FCS takes the exception
        // constructor and goes no further, whatever tail follows.
        let mut rqa_case_fallback = false;
        if k > base {
            match self
                .assemblies
                .namespace_reads_ahead_of_type(&names[..k], &names[k], type_handle)
            {
                AheadOfType::Nothing => {}
                AheadOfType::RqaCaseFallback => rqa_case_fallback = true,
                // The exception is a candidate at this rooting too, and its
                // own reading is the one FCS takes.
                AheadOfType::SiblingException => return AssemblyPath::NoMatch,
                AheadOfType::Possible => return Self::owned_deferral(segments),
            }
            if self.assemblies.is_authoritative_exception(type_handle) {
                return Self::exception_reading(segments, k - base, type_handle);
            }
        }
        // An entity whose F# kind is a heuristic is read by FCS through rules
        // for that kind over contents we cannot vouch for: the path is its
        // reading, and we cannot say which.
        if self.assemblies.has_heuristic_fsharp_kind(type_handle) {
            return Self::owned_deferral(segments);
        }

        // A type-abbreviation marker: the name binds, and FCS chases the
        // abbreviation to its target (`S.Format` where `type S = System.String`
        // resolves `Format` on `System.String`). Resolve *through* a resolvable
        // target — the tail then walks on the target below — but keep the marker
        // itself as the binding for the alias segment. An unresolvable target
        // (structural, generic, or not loaded) shadow-defers as before (D5: defer,
        // never a wrong target).
        let walk_root = if self.assemblies.is_abbreviation(type_handle) {
            // Resolve-through is unsafe when the alias has a ModuleSuffix
            // companion module, whose member FCS routes `Alias.Member` to, not
            // the target's (fcs-verified) — a module-over-target precedence we
            // do not model (codex review). Defer, as the marker did before
            // Stage 4.
            if self
                .assemblies
                .alias_has_companion_module(type_handle, None)
            {
                return AssemblyPath::Occupied(DeclineCause::AliasCompanionModule);
            }
            match self.assemblies.resolve_abbreviation_target(type_handle) {
                Some(target) => target,
                None => return AssemblyPath::Occupied(DeclineCause::AliasTargetUnchaseable),
            }
        } else {
            type_handle
        };
        if self.assemblies.has_heuristic_fsharp_kind(walk_root) {
            return Self::owned_deferral(segments);
        }
        // True once the path roots (or descends) through a *resolved* abbreviation
        // alias. FCS then owns the alias reading, so an `Absent` member tail must
        // NOT cede the path to a lower reading: the tail may live on a non-member
        // target surface — a union case (`union_cases`) or a type
        // augmentation — that we do not walk, so absence from `members` does not
        // prove absence (codex review 4 on Stage 4).
        let via_alias = walk_root != type_handle;

        let mut recs: Vec<(TextRange, Resolution)> = Vec::new();
        let deferred = Resolution::Deferred(DeferredReason::QualifiedAccess);
        // Namespace qualifier segments that are in the *source* (indices
        // `base..k`) are modeled uses we cannot resolve — defer, never drop.
        for seg in &segments[..(k - base)] {
            recs.push((seg.fcs_range(), deferred));
        }
        recs.push((
            segments[k - base].fcs_range(),
            // Resolve-through chases the target to walk a member *tail*. When the
            // alias is a *qualifier* (a tail follows: `WidgetAlias.Make`), FCS points
            // the alias segment at the marker and the tail below walks on `walk_root`
            // (its target) — bind the marker. But a *bare* alias use with no tail
            // (`Lib.WidgetAlias`) FCS resolves by the target's value/constructor
            // surface, which we do not model: a constructible class points at the
            // terminal type, a `type UAlias = U` union without a constructor errors
            // FS1133 with no symbol at all (codex review). We cannot tell those apart
            // here, so *defer* the bare alias — own the path (it is the alias's own
            // reading) but name no target, never a wrong one. (A *type*-position bare
            // use is a separate resolver, [`Self::assembly_type_path_core`].)
            if via_alias && k + 1 == n {
                deferred
            } else {
                Resolution::Entity(type_handle)
            },
        ));

        // Walk the segments past the rooting type: nested types extend the
        // chain; a public *static* member ends it (a type-qualified path
        // resolves only static members; FCS reports the member spanning the
        // whole path). `owns_path` records whether the reading captures the whole
        // path — see [`AssemblyPath::Resolved`]; it stays `true` unless a segment
        // names nothing on its parent (a genuinely-absent tail).
        self.descend_value_path(
            names,
            segments,
            base,
            ValueDescent {
                next: k + 1,
                parent: walk_root,
                via_alias,
                rqa_case_fallback,
                recs,
            },
        )
    }

    /// The value walk below an entity the path has reached, from segment
    /// `at.next` on: the body of [`Self::assembly_path_records_from_root`]
    /// past its rooting, and of each candidate [`Self::companion_pair_reading`]
    /// tries.
    fn descend_value_path(
        &self,
        names: &[String],
        segments: &[SyntaxToken],
        base: usize,
        at: ValueDescent,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        let n = names.len();
        let deferred = Resolution::Deferred(DeferredReason::QualifiedAccess);
        let ValueDescent {
            next: mut i,
            mut parent,
            mut via_alias,
            mut rqa_case_fallback,
            mut recs,
        } = at;
        let mut owns_path = true;
        while i < n {
            let src = &segments[i - base];
            // A union **case** ending the path is a case reference, not a
            // nested-type descent: FCS reports it over the whole long
            // identifier, and a field-carrying case's nested carrier — which the
            // descent below would otherwise take, recording at the segment — is
            // that same case's compiled form. Terminal-only, so a deeper path
            // through the carrier (`U.Case.Item`) still descends.
            if i + 1 == n
                && let Some(case) = self.union_case_tail(parent, &names[i])
            {
                let whole = TextRange::new(segments[0].fcs_range().start(), src.fcs_range().end());
                recs.push((whole, case));
                i += 1;
                break;
            }
            // A module searches its own contents in FCS's in-container order
            // ([`AheadOfType`]): a value first, so a uniquely-selectable `let`
            // of the name is the reading even beside a type of it; then an
            // exception or union case of the name, ahead of the child type or
            // module the descent below would take.
            if self.assemblies.is_authoritative_module(parent) {
                if let StaticLookup::Resolved(idx) =
                    self.assemblies.static_lookup(parent, &names[i])
                {
                    let whole =
                        TextRange::new(segments[0].fcs_range().start(), src.fcs_range().end());
                    recs.push((whole, Resolution::Member { parent, idx }));
                    i += 1;
                    break;
                }
                // Below the rooting and before the last segment, a type and a
                // module of the name are both read.
                if i + 1 < n
                    && let Some(pair) = self.companion_pair(parent, &names[i])
                {
                    return self.companion_pair_reading(
                        names,
                        segments,
                        base,
                        &pair,
                        ValueDescent {
                            next: i,
                            parent,
                            via_alias,
                            rqa_case_fallback,
                            recs,
                        },
                    );
                }
                if let Some(child) = self
                    .assemblies
                    .nested(parent, &names[i], 0)
                    .filter(|&h| self.assemblies.is_public(h))
                {
                    match self
                        .assemblies
                        .module_reads_ahead_of_type(parent, &names[i], child)
                    {
                        AheadOfType::Nothing => {}
                        AheadOfType::RqaCaseFallback => rqa_case_fallback = true,
                        AheadOfType::SiblingException | AheadOfType::Possible => {
                            return Self::owned_deferral(segments);
                        }
                    }
                    if self.assemblies.is_authoritative_exception(child) {
                        return Self::exception_reading(segments, i - base, child);
                    }
                }
            }
            // Anything else is a type to FCS, whose lookup in it
            // (`ResolveLongIdentInTypePrim`) searches its contents — members,
            // inherited ones included — before its nested types: a member of
            // the name hides a nested type of it.
            let member_hides_nested = !self.assemblies.is_authoritative_module(parent)
                && !matches!(
                    self.assemblies.static_lookup(parent, &names[i]),
                    StaticLookup::Absent
                );
            if let Some(child) = self
                .assemblies
                .nested(parent, &names[i], 0)
                .filter(|&h| !member_hides_nested && self.assemblies.is_public(h))
            {
                // A nested abbreviation marker: resolve through its target (or
                // shadow-defer if unresolvable), same as the rooting case above.
                let child_walk = if self.assemblies.is_abbreviation(child) {
                    // Defer for the same reason as the rooting branch: a
                    // companion module beside this nested alias (codex review).
                    // (A merged parent — the rooting FQN colliding across DLLs
                    // — already deferred the whole path at the rooting above.)
                    if self
                        .assemblies
                        .alias_has_companion_module(child, Some(parent))
                    {
                        return AssemblyPath::Occupied(DeclineCause::AliasCompanionModule);
                    }
                    match self.assemblies.resolve_abbreviation_target(child) {
                        Some(target) => {
                            // A *terminal* nested alias (no tail follows) is a bare
                            // use — defer it exactly as the rooting branch does, for
                            // the same reason (we do not model the target's
                            // value/constructor surface; codex review). Only a
                            // *qualifier* nested alias resolves through to a tail.
                            if i + 1 == n {
                                recs.push((src.fcs_range(), deferred));
                                i += 1;
                                break;
                            }
                            via_alias = true;
                            target
                        }
                        None => {
                            return AssemblyPath::Occupied(DeclineCause::AliasTargetUnchaseable);
                        }
                    }
                } else {
                    child
                };
                // As at the rooting: a heuristic F# kind's reading is unknown.
                if self.assemblies.has_heuristic_fsharp_kind(child)
                    || self.assemblies.has_heuristic_fsharp_kind(child_walk)
                {
                    return Self::owned_deferral(segments);
                }
                recs.push((src.fcs_range(), Resolution::Entity(child)));
                parent = child_walk;
                i += 1;
            } else {
                match self.assemblies.static_lookup(parent, &names[i]) {
                    StaticLookup::Resolved(idx) => {
                        let whole =
                            TextRange::new(segments[0].fcs_range().start(), src.fcs_range().end());
                        recs.push((whole, Resolution::Member { parent, idx }));
                        i += 1;
                        break;
                    }
                    // The name is *occupied*, but we cannot name a target: an
                    // overloaded public static (we do not model overload resolution),
                    // a metadata ambiguity, an undecidable augmentation on a
                    // pickle-less image, or a member FCS's lookup reaches but a
                    // qualified path cannot select (an instance-only member, an
                    // inherited static, an unknowable base chain — see
                    // [`AssemblyEnv::static_lookup`]). Defer the member yet keep
                    // `owns_path` — the rooting type captures the whole reference, so
                    // a lower-priority tier must not re-root the path elsewhere and
                    // resolve it to some *other* module's same-named member (review
                    // round 3). Mirrors the unqualified path
                    // ([`Self::open_type_statics`]), where such a name shadows by
                    // position and defers.
                    StaticLookup::Uncertain => {
                        // …unless the occupying entity is a *generic
                        // type-abbreviation* child the arity-0 `nested` step above
                        // missed (a val would have resolved above; only a
                        // non-value occupant reaches here). Its target is
                        // unmodelled and FCS's ownership is target-sensitive — a
                        // record/union target falls through, a class target keeps
                        // the module — so we can commit neither: defer the whole
                        // path (codex review 3). `AbbreviationOpaque` defers
                        // *tier-locally* (unlike `Occupied` it does not
                        // preempt a higher-priority open that resolves the path —
                        // codex review 4).
                        if self
                            .assemblies
                            .has_public_abbreviation_child(parent, &names[i])
                        {
                            return AssemblyPath::AbbreviationOpaque;
                        }
                        recs.push((src.fcs_range(), deferred));
                        i += 1;
                        break;
                    }
                    // The segment names nothing FCS's qualified lookup can reach on its
                    // parent — not on the entity, not through its base chain — so the
                    // tail is genuinely absent, this reading only *partially* matches,
                    // and a lower tier that resolves the whole path may supersede it.
                    // `Absent` is exactly that condition and nothing else, which is why
                    // the fall-through can read it off the lookup directly rather than
                    // re-deriving it from a second ownership predicate that could
                    // disagree (review rounds 3 and 4 were that disagreement, twice).
                    StaticLookup::Absent => {
                        // Through a resolved alias FCS owns this reading, and the
                        // tail may live on a non-member target surface we do not
                        // walk (see `via_alias`). Own-and-defer as the
                        // pre-resolve-through marker did, rather than cede the path
                        // to a lower reading and diverge from FCS.
                        if via_alias {
                            return AssemblyPath::Occupied(DeclineCause::AliasOwnedTail);
                        }
                        owns_path = false;
                        break;
                    }
                }
            }
        }
        // Anything left — an unresolvable tail, or member access on the static
        // member's result — is modeled-but-unresolved: deferred, not dropped.
        for seg in &segments[(i - base)..] {
            recs.push((seg.fcs_range(), deferred));
        }
        // A `[<RequireQualifiedAccess>]` case of a name the walk read past is
        // FCS's reading whenever the type (or module) reading supplies
        // nothing: a tail it lacks, or a bare name that is not a value. FCS
        // reads the case there rather than going on elsewhere, so the path is
        // owned, but not by anything this reading names.
        // A class whose constructors are all out of reach is FCS's reading,
        // with an error, and names nothing we can commit to.
        if let Some(last) = segments.last()
            && recs.iter().any(|&(range, res)| {
                range == last.fcs_range()
                    && matches!(res, Resolution::Entity(h)
                        if self.assemblies.terminal_constructor_inaccessible(h))
            })
        {
            return Self::owned_deferral(segments);
        }
        if rqa_case_fallback && (!owns_path || self.reading_stops_on_a_non_value(segments, &recs)) {
            return Self::owned_deferral(segments);
        }
        AssemblyPath::Resolved {
            payload: recs,
            owns_path,
        }
    }

    /// The candidates a segment below the module `parent` names, when a
    /// type of the name is not the only thing there or is not found at arity
    /// 0: a type beside a module of the name, or a generic type. `None`
    /// leaves the segment to the arity-0 descent. Types come first, then
    /// modules: FCS's search in a module (`ResolveLongIdentInModuleOrNamespace`)
    /// reads its types before its nested modules.
    fn companion_pair(&self, parent: EntityHandle, name: &str) -> Option<Vec<EntityHandle>> {
        let mut named = self.assemblies.public_nested_named(parent, name);
        let module = |h: EntityHandle| self.assemblies.is_authoritative_module(h);
        let has_module = named.iter().any(|&h| module(h));
        let types = named.iter().filter(|&&h| !module(h));
        let has_type = types.clone().next().is_some();
        let generic_only = has_type
            && types
                .clone()
                .all(|&h| !self.assemblies.entity(h).generic_parameters.is_empty());
        if !(has_type && (has_module || generic_only)) {
            return None;
        }
        named.sort_by_key(|&h| module(h));
        Some(named)
    }

    /// The reading of a path whose segment `at.next`, below a module and
    /// before the last, names each of `pair` ([`Self::companion_pair`]): the
    /// type's reading when it supplies the rest of the path, as FCS's search
    /// in a module reads its types before its modules.
    ///
    /// The module is not read in the type's place. FCS's search of the type
    /// falls back to the static extensions of the name in scope
    /// (`ResolveLongIdentInTypePrim`), which the walk does not read, so a type
    /// the walk finds lacking the tail is not proof that FCS goes on to the
    /// module: beside a non-generic type the segment declines, owning the
    /// path and naming nothing. Beside a generic type it keeps the reading
    /// the arity-0 lookup gives, which never sees the type: the module's,
    /// with that lookup's blindness to an extension on the type, unless the
    /// type is a union that may hold a case of the next segment's name
    /// ([`Self::type_may_hold_case`]), where it declines. A generic type
    /// alone whose reading lacks the tail declines on the same ground, owning
    /// the path, so a lower-priority prefix holding the rest is not committed
    /// where FCS may take an extension on the type.
    ///
    /// The segment also declines when the choice is not provable: two types
    /// or two modules of the name (which arity or which one FCS takes is not
    /// modelled), a candidate whose kind is a heuristic, an abbreviation or an
    /// exception, a sibling FCS reads ahead of them, or a type whose reading
    /// is [`PairSupply::Unknown`].
    fn companion_pair_reading(
        &self,
        names: &[String],
        segments: &[SyntaxToken],
        base: usize,
        pair: &[EntityHandle],
        at: ValueDescent,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        let i = at.next;
        if !self.pair_is_choosable(pair) {
            return Self::owned_deferral(segments);
        }
        let mut rqa_case_fallback = at.rqa_case_fallback;
        for &candidate in pair {
            match self
                .assemblies
                .module_reads_ahead_of_type(at.parent, &names[i], candidate)
            {
                AheadOfType::Nothing => {}
                AheadOfType::RqaCaseFallback => rqa_case_fallback = true,
                AheadOfType::SiblingException | AheadOfType::Possible => {
                    return Self::owned_deferral(segments);
                }
            }
        }
        let module = |h: EntityHandle| self.assemblies.is_authoritative_module(h);
        let Some(&ty) = pair.iter().find(|&&h| !module(h)) else {
            return Self::owned_deferral(segments);
        };
        let mut recs = at.recs.clone();
        recs.push((segments[i - base].fcs_range(), Resolution::Entity(ty)));
        let reading = self.descend_value_path(
            names,
            segments,
            base,
            ValueDescent {
                next: i + 1,
                parent: ty,
                via_alias: at.via_alias,
                rqa_case_fallback,
                recs,
            },
        );
        let module_beside = pair.iter().copied().find(|&h| module(h));
        match self.pair_supply(segments, i + 1 - base, &reading) {
            PairSupply::Supplies => reading,
            // A generic type is invisible to the arity-0 lookup, whose
            // reading of the segment is the module's: that answer stands.
            PairSupply::Absent
                if !self.assemblies.entity(ty).generic_parameters.is_empty()
                    && !self.type_may_hold_case(ty, &names[i + 1])
                    && let Some(m) = module_beside =>
            {
                let mut recs = at.recs;
                recs.push((segments[i - base].fcs_range(), Resolution::Entity(m)));
                self.descend_value_path(
                    names,
                    segments,
                    base,
                    ValueDescent {
                        next: i + 1,
                        parent: m,
                        via_alias: at.via_alias,
                        rqa_case_fallback,
                        recs,
                    },
                )
            }
            PairSupply::Absent | PairSupply::Unknown => Self::owned_deferral(segments),
        }
    }

    /// Whether FCS's search of `ty` may read a union case `name` of it, which
    /// it reads ahead of anything else in a type (`ResolveLongIdentInTypePrim`)
    /// at any depth of a path, where the walk reads a case only at its end:
    /// `ty` is a union whose cases are not known to lack `name`.
    fn type_may_hold_case(&self, ty: EntityHandle, name: &str) -> bool {
        let e = self.assemblies.entity(ty);
        e.kind == EntityKind::Union
            && !matches!(&e.union_cases, UnionCases::Known { cases, hidden }
                if !self.assemblies.fsharp_signature_unreliable(ty)
                    && cases.iter().all(|c| c.name != name)
                    && hidden.iter().all(|h| h != name))
    }

    /// [`Self::companion_pair_reading`] for a type path: the segment
    /// `at.next`, below a module and before the last, names each of `pair`,
    /// and the module's reading is taken when the type provably lacks the
    /// rest and the module supplies it.
    ///
    /// FCS's search in a module for a type name
    /// (`ResolveTypeLongIdentInModuleOrNamespace`) adds its types' results
    /// ahead of its nested module's, but an F# type declares no nested type in
    /// FCS's view of it: what the walk finds nested in one is a class the
    /// compiler emitted (a union case's), which FCS does not see. So the type
    /// is never the reading here: where the walk finds it supplying the rest,
    /// or cannot tell, the segment declines. Where the type and the module
    /// both lack the rest, the reading is partial, with the module at the
    /// segment: FCS reports the module there as soon as it finds it, before
    /// it searches the rest. The segment declines for
    /// [`Self::companion_pair_reading`]'s other reasons too.
    fn companion_pair_type_reading(
        &self,
        names: &[String],
        segment_count: usize,
        base: usize,
        arity: usize,
        pair: &[EntityHandle],
        at: TypeDescent,
    ) -> AssemblyPath<TypePathReading> {
        let i = at.next;
        if !self.pair_is_choosable(pair) {
            return Self::owned_type_deferral(segment_count);
        }
        let read = |candidate: EntityHandle| {
            let mut idx_recs = at.idx_recs.clone();
            idx_recs.push((i - base, Resolution::Entity(candidate)));
            self.descend_type_path(
                names,
                segment_count,
                base,
                arity,
                TypeDescent {
                    next: i + 1,
                    parent: candidate,
                    named: candidate,
                    via_alias: at.via_alias,
                    idx_recs,
                },
            )
        };
        self.module_over_its_type(pair, i + 1 - base, segment_count, read)
            .unwrap_or_else(|| {
                let mut idx_recs = at.idx_recs.clone();
                let module = pair
                    .iter()
                    .copied()
                    .find(|&h| self.assemblies.is_authoritative_module(h));
                idx_recs.extend(module.map(|m| (i - base, Resolution::Entity(m))));
                let next = if module.is_some() { i + 1 } else { i };
                Self::type_partial_from(idx_recs, next - base, segment_count)
            })
    }

    /// The type-path choice within a type-and-module `pair` read at one
    /// segment, each candidate's reading from `read`, the segments after it
    /// starting at source index `from`: the module's reading where every type
    /// of the pair provably lacks the rest and the module supplies it, a
    /// declining reading that owns the path where that is not provable, and
    /// `None` where every candidate lacks the rest (a partial reading, the
    /// caller's to build).
    fn module_over_its_type(
        &self,
        pair: &[EntityHandle],
        from: usize,
        segment_count: usize,
        read: impl Fn(EntityHandle) -> AssemblyPath<TypePathReading>,
    ) -> Option<AssemblyPath<TypePathReading>> {
        let module = |h: EntityHandle| self.assemblies.is_authoritative_module(h);
        if pair
            .iter()
            .filter(|&&h| !module(h))
            .any(|&ty| self.type_pair_supply(from, &read(ty)) != PairSupply::Absent)
        {
            return Some(Self::owned_type_deferral(segment_count));
        }
        let &m = pair.iter().find(|&&h| module(h))?;
        let reading = read(m);
        match self.type_pair_supply(from, &reading) {
            PairSupply::Supplies => Some(reading),
            PairSupply::Absent => None,
            PairSupply::Unknown => Some(Self::owned_type_deferral(segment_count)),
        }
    }

    /// Whether the walk may choose among `pair` by which supplies the rest:
    /// one type and one module at most, none of a kind the walk reads by
    /// heuristic, and no abbreviation or exception among them.
    fn pair_is_choosable(&self, pair: &[EntityHandle]) -> bool {
        let module = |h: EntityHandle| self.assemblies.is_authoritative_module(h);
        let types = pair.iter().filter(|&&h| !module(h)).count();
        types <= 1
            && pair.len() - types <= 1
            && !pair.iter().any(|&h| {
                self.assemblies.has_heuristic_fsharp_kind(h)
                    || self.assemblies.is_abbreviation(h)
                    || self.assemblies.is_authoritative_exception(h)
            })
    }

    /// A type reading that owns the path and names nothing in it.
    fn owned_type_deferral(segment_count: usize) -> AssemblyPath<TypePathReading> {
        AssemblyPath::Resolved {
            payload: TypePathReading {
                idx_recs: (0..segment_count)
                    .map(|idx| (idx, Resolution::Deferred(DeferredReason::QualifiedAccess)))
                    .collect(),
                leaf: None,
            },
            owns_path: true,
        }
    }

    /// A partial type reading: `idx_recs` for the segments before `from`,
    /// and every segment from `from` on deferred.
    fn type_partial_from(
        mut idx_recs: Vec<(usize, Resolution)>,
        from: usize,
        segment_count: usize,
    ) -> AssemblyPath<TypePathReading> {
        idx_recs.extend(
            (from..segment_count)
                .map(|idx| (idx, Resolution::Deferred(DeferredReason::QualifiedAccess))),
        );
        AssemblyPath::Resolved {
            payload: TypePathReading {
                idx_recs,
                leaf: None,
            },
            owns_path: false,
        }
    }

    /// [`Self::pair_supply`] for a type reading: every segment from `from`
    /// names an entity and the path ends on a type that is not a module.
    fn type_pair_supply(&self, from: usize, reading: &AssemblyPath<TypePathReading>) -> PairSupply {
        match reading {
            AssemblyPath::Resolved {
                owns_path: false, ..
            } => PairSupply::Absent,
            AssemblyPath::Resolved {
                payload,
                owns_path: true,
            } if payload
                .leaf
                .is_some_and(|leaf| !self.assemblies.is_authoritative_module(leaf))
                && payload
                    .idx_recs
                    .iter()
                    .filter(|&&(idx, _)| idx >= from)
                    .all(|&(_, res)| matches!(res, Resolution::Entity(_))) =>
            {
                PairSupply::Supplies
            }
            _ => PairSupply::Unknown,
        }
    }

    /// Whether `reading`, one candidate's walk from source segment `from` on
    /// ([`Self::companion_pair_reading`]), supplies the rest of the path:
    /// every segment from `from` names an entity until one names a member or
    /// a case over the path so far, or the path ends on an entity that is a
    /// value. A deferred segment in between is [`PairSupply::Unknown`], as
    /// is any reading other than a partial one ([`PairSupply::Absent`]).
    fn pair_supply(
        &self,
        segments: &[SyntaxToken],
        from: usize,
        reading: &AssemblyPath<Vec<(TextRange, Resolution)>>,
    ) -> PairSupply {
        match reading {
            AssemblyPath::Resolved {
                owns_path: false, ..
            } => PairSupply::Absent,
            AssemblyPath::Resolved {
                payload,
                owns_path: true,
            } if self.payload_supplies(segments, from, payload) => PairSupply::Supplies,
            _ => PairSupply::Unknown,
        }
    }

    /// Whether a reading's records `payload` supply the path from source
    /// segment `from` on: each segment names an entity until one names a
    /// member or a case over the path so far, or the path ends on an entity
    /// that is a value.
    fn payload_supplies(
        &self,
        segments: &[SyntaxToken],
        from: usize,
        payload: &[(TextRange, Resolution)],
    ) -> bool {
        let at = |range: TextRange| {
            payload
                .iter()
                .find(|&&(r, _)| r == range)
                .map(|&(_, res)| res)
        };
        let start = segments[0].fcs_range().start();
        for seg in &segments[from..] {
            let whole = TextRange::new(start, seg.fcs_range().end());
            if matches!(
                at(whole),
                Some(Resolution::Member { .. } | Resolution::UnionCase { .. })
            ) {
                return true;
            }
            if !matches!(at(seg.fcs_range()), Some(Resolution::Entity(_))) {
                return false;
            }
        }
        !self.reading_stops_on_a_non_value(segments, payload)
    }

    /// The reading of an exception FCS's in-container search takes at
    /// `segments[at]`: the exception there, every other segment deferred, and
    /// the path owned. FCS reads the exception constructor and goes no
    /// further; a tail after it is an error, never a member of the exception
    /// type.
    fn exception_reading(
        segments: &[SyntaxToken],
        at: usize,
        exception: EntityHandle,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        AssemblyPath::Resolved {
            payload: segments
                .iter()
                .enumerate()
                .map(|(j, seg)| {
                    let res = if j == at {
                        Resolution::Entity(exception)
                    } else {
                        Resolution::Deferred(DeferredReason::QualifiedAccess)
                    };
                    (seg.fcs_range(), res)
                })
                .collect(),
            owns_path: true,
        }
    }

    /// A reading that **owns** the path but names no target in it: every
    /// segment deferred, so no lower-priority reading commits the path either.
    ///
    /// The qualifiers are deferred too, not only the name: the owner is
    /// uncertain, and where it is in fact nothing at all — an inaccessible
    /// first union declaring the case, then a type that is no value — FCS
    /// goes on to another reading of the qualifier, so naming this one would
    /// be a wrong target.
    fn owned_deferral(segments: &[SyntaxToken]) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        AssemblyPath::Resolved {
            payload: segments
                .iter()
                .map(|seg| {
                    (
                        seg.fcs_range(),
                        Resolution::Deferred(DeferredReason::QualifiedAccess),
                    )
                })
                .collect(),
            owns_path: true,
        }
    }

    /// How a path segment that names a **union case** of `parent` resolves, or
    /// `None` when `parent` is not a union that declares it.
    ///
    /// The case must be *provable* — [`AssemblyEnv::union_case_index`](crate::AssemblyEnv::union_case_index),
    /// so neither an unknowable case list nor a non-authoritative assembly's
    /// IL-heuristic union can make a reading own a path FCS would re-root.
    ///
    /// It names the case itself, which FCS reports the use as — not the nested
    /// carrier class fsc compiles a field-carrying case to (a nullary case, and
    /// every case of a union fsc compiles to a single class, has none).
    ///
    /// [`AssemblyEnv::union_case_index`](crate::AssemblyEnv::union_case_index): crate::AssemblyEnv::union_case_index
    fn union_case_tail(&self, parent: EntityHandle, name: &str) -> Option<Resolution> {
        self.assemblies
            .union_case_index(parent, name)
            .map(|case| Resolution::UnionCase {
                union: parent,
                case,
            })
    }

    /// The **union-case pattern** sibling of [`Self::assembly_type_path_core`]:
    /// decide — without recording — how a bare `Type.Case` *pattern* reads under
    /// one namespace `prefix`. A pattern head is a lookup in F#'s *constructor*
    /// namespace, not the value one, which is what makes this a third leaf rather
    /// than a reuse of either sibling:
    ///
    /// - a **module** named `type_name` is transparent (a module is not a type),
    ///   so a prefix holding only modules is [`AssemblyPath::NoMatch`] and the
    ///   walk continues outward — this is what roots `Fantomas.FCS.Syntax.SynType`
    ///   past a later-`open`ed `WoofWare.Whippet.Fantomas.SynType` *module*;
    /// - the reading **owns its prefix** ([`AssemblyPath::Resolved`]'s `owns_path`)
    ///   as soon as a union here declares the case, keyed on
    ///   [`union_cases`](borzoi_assembly::Entity::union_cases) rather
    ///   than on a nested type existing. A **nullary** case compiles to a
    ///   singleton with no nested IL type, so keying ownership on the nested walk
    ///   (as [`Self::assembly_type_path_core`] must) would demote it to a
    ///   fallback a lower prefix could beat — a wrong target, not a missed one.
    ///
    /// Anything else named `type_name` here — a non-union type, an abbreviation,
    /// a union with an unknowable case list or one lacking this case, or a second
    /// union owning it (distinct arities; the pattern writes none) — makes the
    /// reading [`AssemblyPath::Occupied`]
    /// ([`CasePatternHeadOccupied`](DeclineCause::CasePatternHeadOccupied)): the
    /// walk decides at this prefix and never falls through past it. A
    /// **cross-DLL** collision defers the same way but is a different occupant
    /// ([`ContestedRooting`](DeclineCause::ContestedRooting) — FCS merges
    /// same-FQN roots by reference order, which sema does not model); a
    /// same-DLL companion — a `type Shape` beside its `module Shape` — is not a
    /// collision.
    ///
    /// That is a **conservative** decline, not F#'s rule. F# keeps searching
    /// outward for something that declares the case, so a class or a caseless
    /// union of the name is in fact transparent too (FCS-pinned by
    /// `resolve_case_pattern_gen_diff.rs`, which resolves the union past both).
    /// Telling "provably cannot supply this name" from "occupies it" needs the
    /// entity's whole member/nested/literal surface, which not every projected
    /// entity has; until it does, declining costs availability at those prefixes
    /// and never a wrong target.
    pub(super) fn assembly_case_pattern_records(
        &self,
        prefix: PathKey<'_>,
        type_name: NameKey<'_>,
        case_name: &str,
        type_seg: &SyntaxToken,
        case_seg: &SyntaxToken,
    ) -> AssemblyPath<Vec<(TextRange, Resolution)>> {
        let here = self.assemblies.public_entities_named_at(prefix, type_name);
        if here.is_empty() {
            return AssemblyPath::NoMatch;
        }
        // Distinct loaded-DLL *provenance* — see the doc comment. Not the
        // manifest identity: two loaded DLLs can share one, and merging them
        // here would hide a module-vs-union collision FCS resolves by reference
        // order. [`AssemblyEnv::distinct_dlls`] is the one rule for that, shared
        // with the rooting-collision counts, so the two cannot drift apart into
        // disagreeing about what a collision is.
        if self.assemblies.distinct_dlls(&here) > 1 {
            return AssemblyPath::Occupied(DeclineCause::ContestedRooting);
        }
        let mut owning: Option<EntityHandle> = None;
        let mut binds = false;
        for &h in &here {
            let entity = self.assemblies.entity(h);
            if self.assemblies.authoritative_union_case(h, case_name) {
                binds |= owning.replace(h).is_some();
            } else if entity.kind != EntityKind::Module {
                binds = true;
            }
        }
        if binds {
            return AssemblyPath::Occupied(DeclineCause::CasePatternHeadOccupied);
        }
        // Only plain modules here: a transparent prefix the walk reads past.
        let Some(union) = owning else {
            return AssemblyPath::NoMatch;
        };
        // The case itself, as FCS reports the use — `owning` is set only where
        // `authoritative_union_case` holds, which is exactly when the index
        // exists.
        let whole = TextRange::new(type_seg.fcs_range().start(), case_seg.fcs_range().end());
        let recs = vec![
            (type_seg.fcs_range(), Resolution::Entity(union)),
            (
                whole,
                match self.assemblies.union_case_index(union, case_name) {
                    Some(case) => Resolution::UnionCase { union, case },
                    None => Resolution::Deferred(DeferredReason::QualifiedAccess),
                },
            ),
        ];
        AssemblyPath::Resolved {
            payload: recs,
            owns_path: true,
        }
    }

    /// Every reading that out-ranks a **module-shaped manifest auto-open's**
    /// imported surface, in priority order — what
    /// [`Resolver::decide_type_path`]'s manifest veto walks before deferring.
    ///
    /// The surface sits at open priority but below both tiers above it:
    ///
    /// ```text
    /// explicit opens  >  enclosing namespace  >  manifest surface  >  root
    /// ```
    ///
    /// so this is [`Self::contributors_in_order`] minus the implicit
    /// opens (the manifest surface is one of them, and the rest are seeded
    /// beside it at file start) and minus the ROOT tier, which the surface
    /// out-ranks. All three boundaries are fsi-verified against the
    /// `autoopen_env` fixture's decoys — a `namespace global` type for the
    /// root boundary, `open SemaAutoOpen.ExplicitBeats` for the explicit-open
    /// one, and `namespace SemaAutoOpen.ExplicitBeats` for the
    /// enclosing-namespace one.
    pub(super) fn prefixes_outranking_the_manifest_surface(
        &self,
    ) -> impl Iterator<Item = (ContributorKind, PrefixRef<'_>)> {
        self.contributors_in_order()
            .filter(|c| {
                matches!(
                    c.kind(),
                    ContributorKind::ExplicitOpen | ContributorKind::EnclosingNamespace
                )
            })
            .map(|c| (c.kind(), c.prefix))
    }

    /// Walk F#'s referenced-assembly name-lookup precedence — every reading in
    /// [`Self::contributors_in_order`] order — and decide the path's fate
    /// by one uniform rule:
    ///
    /// - the first reading that resolves the **whole** path wins
    ///   ([`TieredResolution::Resolved`], for the caller to [`Self::apply`]);
    /// - the first **project-shadowed** reading defers
    ///   ([`TieredResolution::ShadowDeferred`]): a project entity owns the name at
    ///   that priority and may satisfy the whole path invisibly (sema does not
    ///   model project types / nested-module members), so no lower-priority
    ///   reading — and no held *partial* — may be applied over it. FCS-pinned both
    ///   ways: `open Ns; open Demo.Sub; (x: Calc.Inner)` with a project
    ///   `Ns.Calc.Inner` binds the project type over the later open's partial
    ///   `Demo.Sub.Calc` (R7-A), and the same holds when the completing project
    ///   entity sits at the *enclosing-namespace* or *root* priority instead of an
    ///   open (`namespace Demo; open Demo.Sub; (x: Calc.Inner)` with a preceding
    ///   `module Calc = type Inner` binds `Demo.Calc.Inner`);
    /// - a **partial** reading (rooting type found, tail genuinely absent — its
    ///   [`owns_path`](AssemblyPath::Resolved) is `false`) is *held*: a lower
    ///   priority may still
    ///   resolve the whole path and F# prefers the reading that does
    ///   (`open Demo; open Sub; Calc.Answer` is `Demo.Calc.Answer`: the latest
    ///   open's `Sub.Calc` lacks `Answer`, so the earlier `Demo.Calc` wins). If
    ///   the walk ends with no complete reading and no shadow, the
    ///   highest-priority partial is the result (`Demo.Calc.Nope` — the type
    ///   resolves, the bad member defers), so a path that already worked never
    ///   under-resolves;
    /// - nothing at all → [`TieredResolution::NoMatch`].
    ///
    /// This is the one place the precedence walk lives; both the *type* path
    /// ([`Self::resolve_type_path`]) and the *value/member* path
    /// ([`Self::resolve_long_ident`]) call it, passing their own leaf
    /// record-generator (`assembly_type_path_core` — arity-aware, no member
    /// tail, token-free; or `assembly_path_records` — a trailing static member
    /// becomes a `Member`).
    ///
    /// `as_written_vetoes_opens` — whether a **project-shadowed as-written**
    /// reading defers *before* the opens are even tried:
    /// - **Value/member path → true.** A project-bound head — a lexically-in-scope
    ///   nested module / local, or a value prefix — captures the whole reference;
    ///   an `open` cannot redirect an already-project-rooted head, so we defer
    ///   (the `assembly_path_records` soundness tripwire; the `nested_module_*`
    ///   shadow tests).
    /// - **Type path → false.** The only single-name project binder that reaches
    ///   the type as-written reading is a **module** (a same-file `type` is
    ///   resolved earlier by [`Self::resolve_in_file_type_path`]), and a module is
    ///   not a type, so it does not capture a *type* reference: `module Calc;
    ///   open Demo; (x : Calc)` is the assembly type `Demo.Calc` via the open
    ///   (FCS). The as-written reading then keeps its ordinary lowest-priority
    ///   place in the walk.
    ///
    /// `shadow_at` — the per-prefix shadow verdict ([`ShadowVeto`]), checked
    /// *inside* the per-tier loop — not before or after the whole walk —
    /// which is what lets a higher-priority shadow risk win over a
    /// lower-priority real match, and a real match at equal-or-higher
    /// priority than any shadow risk win over it in turn. A
    /// [`ShadowVeto::Vetoed`] verdict (exact metadata) vetoes even a
    /// same-tier real match — FCS-probed: `namespace Ns; type Foo = …;
    /// [<AutoOpen>] module Auto = type Foo = …` then `open Ns; (x : Foo)`
    /// binds `Ns.Auto.Foo`, not the direct `Ns.Foo` (found by review, round
    /// 6, on `docs/completed/r2-annotation-typing-plan.md`). The value path passes
    /// `|_| ShadowVeto::None`: sema already enumerates an auto-open module's
    /// *values* (only its nested *types* are unmodelled), and it has no
    /// coarse unmodelled-shadow source once past the
    /// `unmodelled_open_active` guard its caller applies first. Once a
    /// fallback reading is held it already outranks anything at or below the
    /// current tier — shadow risk included — so the verdict is not consulted
    /// again.
    pub(super) fn resolve_assembly_path_tiered<R>(
        &self,
        records: impl Fn(PathKey<'_>) -> AssemblyPath<R>,
        as_written_vetoes_opens: bool,
        shadow_at: impl Fn(PrefixRef<'_>) -> ShadowVeto,
    ) -> TieredResolution<R> {
        self.resolve_assembly_path_over(
            self.contributors_in_order().map(|c| (c.kind(), c.prefix)),
            records,
            as_written_vetoes_opens,
            shadow_at,
        )
    }

    /// [`Self::resolve_assembly_path_tiered`]'s walk over an **explicit
    /// prefix sequence** instead of the full
    /// [`Self::contributors_in_order`] — for a caller that must stop
    /// the walk at a priority boundary an unmodelled surface sits below
    /// ([`Resolver::decide_type_path`]'s manifest veto walks only
    /// [`Self::prefixes_outranking_the_manifest_surface`]: a complete reading there
    /// outranks the manifest module surface; anything lower may not).
    /// `prefixes` must keep the full priority sequence's order (it may skip
    /// contributors, as the manifest veto's skips the implicit opens), or the
    /// tier ordering the verdicts assume does not hold.
    pub(super) fn resolve_assembly_path_over<'p, R>(
        &self,
        prefixes: impl Iterator<Item = (ContributorKind, PrefixRef<'p>)>,
        records: impl Fn(PathKey<'_>) -> AssemblyPath<R>,
        as_written_vetoes_opens: bool,
        shadow_at: impl Fn(PrefixRef<'_>) -> ShadowVeto,
    ) -> TieredResolution<R> {
        self.resolve_assembly_path_over_rooted(
            prefixes,
            records,
            as_written_vetoes_opens,
            shadow_at,
            |_| false,
        )
    }

    /// [`Self::resolve_assembly_path_over`], told by `roots_at_a_type`
    /// whether a reading roots the path at a type named by its head: once
    /// the walk has read past a project declaration at the head
    /// ([`AssemblyPath::ReadPastProjectHead`]), such a reading declines.
    /// Only the expression walk's readings can be read past.
    pub(super) fn resolve_assembly_path_over_rooted<'p, R>(
        &self,
        prefixes: impl Iterator<Item = (ContributorKind, PrefixRef<'p>)>,
        records: impl Fn(PathKey<'_>) -> AssemblyPath<R>,
        as_written_vetoes_opens: bool,
        shadow_at: impl Fn(PrefixRef<'_>) -> ShadowVeto,
        roots_at_a_type: impl Fn(&R) -> bool,
    ) -> TieredResolution<R> {
        // The veto's root reading is held and consumed when the walk reaches the
        // ROOT tier (the final, empty prefix), instead of recomputing it —
        // `records` is pure, and the root reading is the common case's most
        // expensive one to duplicate.
        let root_key = PathKey::new(Some(self.assemblies.names().root()), &[]);
        let mut root = as_written_vetoes_opens.then(|| records(root_key));
        if let Some(AssemblyPath::Occupied(cause)) = root {
            return TieredResolution::ShadowDeferred(DeclineSite {
                cause,
                tier: ContributorKind::Root,
            });
        }

        // The highest-priority partial reading seen so far; the result only if
        // the whole walk ends with no owning reading and no project shadow. A
        // reading is *owning* (`owns_path`) iff it captures the whole path — a
        // nested-type chain, a unique static member, or an overload set the type
        // owns but cannot uniquely select (see [`AssemblyPath::Resolved`]). Once
        // set, a held fallback already outranks anything at or below the
        // current tier — shadow risk included — so the verdict is not
        // consulted once a fallback has been seen.
        let mut fallback: Option<(R, ContributorKind)> = None;
        // Where the walk read past a project declaration at the head
        // ([`AssemblyPath::ReadPastProjectHead`]): FCS reads every module of
        // the head's name before any type of it, so from there on a reading
        // rooted at a type may not commit. The as-written reading, held above,
        // is read past before any open.
        let mut types_barred: Option<DeclineSite> = match &root {
            Some(AssemblyPath::ReadPastProjectHead(cause)) => Some(DeclineSite {
                cause: *cause,
                tier: ContributorKind::Root,
            }),
            _ => None,
        };

        for (tier, prefix) in prefixes {
            let veto = if fallback.is_none() {
                shadow_at(prefix)
            } else {
                ShadowVeto::None
            };
            if let ShadowVeto::Vetoed(cause) = veto {
                return TieredResolution::ShadowDeferred(DeclineSite { cause, tier });
            }
            let reading = match root.take() {
                // Only the ROOT tier has an empty prefix (a reading/namespace
                // prefix is never empty), so the held value is consumed exactly
                // there.
                Some(r) if prefix.path.is_empty() => r,
                other => {
                    root = other;
                    records(prefix.key())
                }
            };
            // Read before the match consumes the reading; `None` for the two
            // variants that are not declines.
            let declining = reading.decline_cause();
            match reading {
                AssemblyPath::Resolved { payload, owns_path } => {
                    if let Some(site) = types_barred
                        && roots_at_a_type(&payload)
                    {
                        return TieredResolution::ShadowDeferred(site);
                    }
                    if owns_path {
                        return TieredResolution::Resolved { payload, tier };
                    }
                    fallback.get_or_insert((payload, tier));
                }
                // A partial reading held above does not stop a lower owning
                // reading from committing, so the bar is set whatever is held.
                AssemblyPath::ReadPastProjectHead(cause) => {
                    types_barred.get_or_insert(DeclineSite { cause, tier });
                }
                // A generic-abbreviation reading defers, like a project shadow —
                // but only once *reached in priority order*. The preemptive
                // as-written-root check above skips it (it is not
                // `Occupied`), so a higher-priority `open` resolving the
                // path is tried first and wins; the abbreviation defers only if
                // it is the highest reading left (codex review 4). A
                // self-module-shadowed root reading is likewise skipped by the
                // preemptive check and defers here — after every open has
                // declined — so the current module's own name still shadows the
                // same-named *root* namespace's assembly reading.
                AssemblyPath::Occupied(_)
                | AssemblyPath::SelfModuleShadowed
                | AssemblyPath::AbbreviationOpaque
                | AssemblyPath::ContestedRooting => {
                    let cause = declining.expect("a declining reading names its cause");
                    return TieredResolution::ShadowDeferred(DeclineSite { cause, tier });
                }
                AssemblyPath::NoMatch => {}
            }
        }
        match fallback {
            Some((payload, tier)) => TieredResolution::Resolved { payload, tier },
            None => TieredResolution::NoMatch,
        }
    }

    /// Whether a module nested directly in one of **this file's** project
    /// `[<AutoOpen>]` modules in scope is named like the head of the dotted
    /// path `written` and may hold its next segment.
    ///
    /// FCS adds such a module where its auto-open parent ends, after the
    /// file's opens before it and every contributor of the walk. Sema has no
    /// target for what the module holds, so the path declines ahead of the
    /// walk unless the module provably lacks the next segment
    /// ([`Self::nested_auto_open_module_may_supply`]). The auto-open modules
    /// asked about are those recorded so far directly in a container
    /// enclosing the use or in a contributor's prefix. An earlier file's are
    /// asked at the prefix they enter with
    /// ([`Self::earlier_auto_open_module_may_supply_at`]).
    pub(super) fn this_file_auto_open_module_may_supply(&self, written: &[String]) -> bool {
        if written.len() < 2 {
            return false;
        }
        // Each of this file's auto-open modules is asked whether it is in
        // scope, comparing paths in place rather than listing every
        // container.
        self.index
            .auto_open_module_paths
            .iter()
            .any(|(auto_open, _)| {
                self.this_file_auto_open_in_scope(auto_open)
                    && self.nested_auto_open_module_may_supply(auto_open, written)
            })
    }

    /// Whether this file's `[<AutoOpen>]` module `auto_open` is open at the
    /// use: its parent encloses the use or is a contributor's prefix, or is
    /// itself one of this file's auto-open modules open at the use (FCS
    /// opens auto-open modules recursively). A `private` one only where its
    /// parent encloses the use.
    fn this_file_auto_open_in_scope(&self, auto_open: &[String]) -> bool {
        let Some((_, parent)) = auto_open.split_last() else {
            return false;
        };
        let private = self
            .index
            .auto_open_module_paths
            .iter()
            .any(|(p, private)| *private && p == auto_open);
        let encloses = self.lexical.container_path.starts_with(parent);
        if private {
            return encloses;
        }
        encloses
            || self.every_contributor().any(|p| p.path == parent)
            || (self
                .index
                .auto_open_module_paths
                .iter()
                .any(|(p, _)| p == parent)
                && self.this_file_auto_open_in_scope(parent))
    }

    /// Whether a module nested directly in an **earlier file's** project
    /// `[<AutoOpen>]` module directly in `prefix` (or in one of its own
    /// auto-open modules, recursively) is named like the head of the dotted
    /// path `written` and may hold its next segment: the contributor FCS
    /// adds where `prefix` enters, the enclosing namespace or an `open` of
    /// it.
    pub(super) fn earlier_auto_open_module_may_supply_at(
        &self,
        prefix: &[String],
        written: &[String],
    ) -> bool {
        // FCS opens an auto-open module's own auto-open modules too.
        written.len() >= 2
            && self
                .preceding
                .auto_open_modules_directly_in(prefix)
                .iter()
                .any(|auto_open| {
                    self.nested_auto_open_module_may_supply(auto_open, written)
                        || self.earlier_auto_open_module_may_supply_at(auto_open, written)
                })
    }

    /// The per-reading shadow of an **earlier file's** project
    /// `[<AutoOpen>]` module's nested module of the head's name
    /// ([`Self::earlier_auto_open_module_may_supply_at`]), at the rank it
    /// enters with: one directly in the reading's own prefix, and one
    /// directly in the enclosing namespace or at the root at every reading
    /// that is not an explicit `open`'s, since FCS enters the earlier files'
    /// root contents and then the enclosing namespace after every imported
    /// assembly and its implicit opens, while the walk may read those first.
    pub(super) fn earlier_auto_open_shadow_at(
        &self,
        prefix: PrefixRef<'_>,
        written: &[String],
    ) -> bool {
        if written.len() < 2 {
            return false;
        }
        let enclosing = self.enclosing_namespace_prefix().path;
        self.earlier_auto_open_module_may_supply_at(prefix.path, written)
            || (!self
                .every_contributor()
                .explicit_opens()
                .any(|p| p.id == prefix.id)
                && (self.earlier_auto_open_module_may_supply_at(enclosing, written)
                    || (!enclosing.is_empty()
                        && self.earlier_auto_open_module_may_supply_at(&[], written))))
    }

    /// Whether `auto_open.head` (the head of `written`) is a real project
    /// module that may hold `written`'s next segment: everything but a
    /// module that provably lacks it, an earlier file's by the earlier
    /// files' indices (as [`Self::project_module_head_lacks_the_next_segment`]
    /// asks) or a finished module of this file by
    /// [`Self::module_like_transparent_beside`]. A type or abbreviation of
    /// the head's name cannot hold a dotted tail and is not asked.
    fn nested_auto_open_module_may_supply(&self, auto_open: &[String], written: &[String]) -> bool {
        let [head, next, ..] = written else {
            return false;
        };
        let names = self.assemblies.names();
        let module: Vec<String> = auto_open.iter().chain([head]).cloned().collect();
        if !self.is_real_project_module(&module) {
            return false;
        }
        let below: Vec<String> = module.iter().chain([next]).cloned().collect();
        let earlier_lacks_it = self.project_module_names_enumerable(&module)
            && self
                .preceding
                .auto_open_modules_directly_in(&module)
                .is_empty()
            && !self.preceding.binds_along_path(names, &below)
            && !self.preceding.exports_anything_at(names, &below);
        let this_file_lacks_it =
            self.module_like_transparent_beside(auto_open, self.declared_in(auto_open), head, next);
        !(earlier_lacks_it || this_file_lacks_it)
    }

    /// Whether an expression reading's records root the path at a **type**
    /// named by the written head, rather than at a module or below a
    /// namespace segment: the entity recorded at the head segment, if any,
    /// is not an authoritative module.
    pub(super) fn records_root_at_a_type(
        &self,
        records: &[(TextRange, Resolution)],
        segments: &[SyntaxToken],
    ) -> bool {
        let Some(head) = segments.first() else {
            return false;
        };
        records.iter().any(|(range, res)| {
            *range == head.fcs_range()
                && matches!(res, Resolution::Entity(h) if !self.assemblies.is_authoritative_module(*h))
        })
    }

    /// Whether the head of the expression path `written`, read under
    /// `prefix`, names a project module that provably lacks the next
    /// segment, so the project shadow at `prefix.head` does not stop the
    /// walk and the assembly half at that prefix is read next.
    ///
    /// FCS merges a project module with whatever else holds its path and
    /// looks the next segment up member by member: WoofWare.PawPrint's
    /// `module List` declares one function, and `List.rev` past it binds
    /// FSharp.Core's. So the module stops the walk only where it may hold
    /// the name. Every condition is an absence proof, and any doubt keeps
    /// the shadow:
    ///
    /// - the path has a next segment, and no `rec` block is active (inside
    ///   one, a declaration the walk has not reached is already in scope);
    /// - the reading prefix is under no project declaration, so the head is
    ///   the module itself and not something below one;
    /// - no augmentation head roots the path through the module;
    /// - the module is **an earlier file's** whose contents the earlier
    ///   files' indices list in full
    ///   ([`Self::project_module_names_enumerable`]), with no `[<AutoOpen>]`
    ///   module directly in it, nothing an earlier file binds at or along
    ///   `module.next` ([`ProjectItems::binds_along_path`]) or exports at it
    ///   (an active-pattern case included:
    ///   [`ProjectItems::exports_anything_at`]), and nothing of the head's
    ///   name this file declares in `prefix`.
    ///
    /// A module this file declares, and an earlier file's *type* named like
    /// the head, keep the shadow.
    ///
    /// [`ProjectItems::binds_along_path`]: super::model::ProjectItems::binds_along_path
    /// [`ProjectItems::exports_anything_at`]: super::model::ProjectItems::exports_anything_at
    fn project_module_head_lacks_the_next_segment(
        &self,
        prefix: &[String],
        written: &[String],
    ) -> bool {
        let [head, next, ..] = written else {
            return false;
        };
        if self.scope.recursive_module_active
            || self.project_shadow_cause(&self.prefixes(prefix)).is_some()
        {
            return false;
        }
        let module: Vec<String> = prefix.iter().chain([head]).cloned().collect();
        let below: Vec<String> = module.iter().chain([next]).cloned().collect();
        if self.path_is_augmentation_head_shadowed(&self.prefixes(&below)) {
            return false;
        }
        self.project_module_names_enumerable(&module)
            && self
                .preceding
                .auto_open_modules_directly_in(&module)
                .is_empty()
            && !self
                .preceding
                .binds_along_path(self.assemblies.names(), &below)
            && !self
                .preceding
                .exports_anything_at(self.assemblies.names(), &below)
            && !self
                .declared_in(prefix)
                .is_some_and(|d| d.contains_key(head))
    }

    /// Whether a bare type name `written`, read under `prefix`, may read on
    /// past the project shadow at `prefix.written`, because that path is
    /// exactly a project module and nothing a project file declares could be
    /// a type there.
    ///
    /// A module is not a type: FCS looks a type name up among types, so a
    /// project `module Map` in the opened namespace `N` does not stop
    /// `x : Map<int, int>` binding FSharp.Core's `Map`. Three conditions make
    /// the shadow provably only a module:
    ///
    /// - **no project file declares a type, exception or abbreviation of the
    ///   simple name** ([`Self::project_type_named`], this file anywhere and
    ///   every earlier file), so no project type can sit at the path;
    /// - **the path is a real project module**: a top-level module header or
    ///   a real nested `module X = …` of this file or an earlier one, or the
    ///   module the walk is in. The shadow sets also hold module
    ///   abbreviations, `extern` names and the cases an abbreviation may
    ///   really be, which keep the shadow; and
    /// - **the reading prefix is under no project declaration** (the
    ///   expression-side [`Self::project_shadow_cause`], which also counts a
    ///   top-level module), so the path is not below a project module.
    ///
    /// A path written with more than one segment keeps the plain shadow.
    fn bare_type_reads_past_a_project_module(
        &self,
        prefix: PathKey<'_>,
        written: &[String],
    ) -> bool {
        let [name] = written else {
            return false;
        };
        let module: Vec<String> = prefix.text.iter().chain([name]).cloned().collect();
        !self.project_type_named(name)
            && self.is_real_project_module(&module)
            && self
                .project_shadow_cause(&self.prefixes(prefix.text))
                .is_none()
    }

    /// Whether `path` is exactly a real project module: a top-level module
    /// header or a real nested `module X = …`, of this file or an earlier
    /// one, or the module the walk is in. Module abbreviations and the other
    /// names the shadow sets record are not.
    fn is_real_project_module(&self, path: &[String]) -> bool {
        let names = self.assemblies.names();
        let key = self.path_key(path);
        self.module_path() == Some(path)
            || self.index.module_paths.contains(names, key)
            || self.index.real_nested_module_exports.contains(names, key)
            || self.preceding.is_exact_project_module(names, key)
            || self.preceding.is_real_nested_module(names, key)
    }

    /// The type-position sibling of [`Self::assembly_path_records`],
    /// **token-free**: resolve a dotted path — the source segment *names*
    /// `segments`, `idText`-normalised, under an opened-namespace `prefix` — to
    /// a referenced-assembly **type**, carrying the generic `arity` written at
    /// the use. Like its expression sibling it marks [`Resolution::Entity`] at
    /// the rooting type's segment and each nested-type segment, and
    /// [`Resolution::Deferred`] at namespace-qualifier and unresolvable-tail
    /// segments — but **keyed by segment index** rather than a source range, so
    /// a path with no source tokens can be resolved through the same walk (the
    /// synthesised `…Attribute` attribute candidate,
    /// `docs/extension-scope-enumeration-plan.md` §2(d)). It has **no
    /// static-member tail** (a type reference ends in a type, never a member),
    /// and the lookup is arity-aware.
    ///
    /// The arity applies to the path's **final** segment (the type actually
    /// named); an *enclosing* type along the path is keyed at arity 0. A generic
    /// *encloser* (`Outer<'a>.Inner`) therefore under-resolves — a known gap that
    /// stays sound (it never records a wrong entity, only declines).
    pub(super) fn assembly_type_path_core(
        &self,
        prefix: PathKey<'_>,
        source: &Segments,
        arity: usize,
    ) -> AssemblyPath<TypePathReading> {
        let segments = &source.texts;
        let base = prefix.text.len();
        let mut names: Vec<String> = prefix.text.to_vec();
        names.extend(segments.iter().cloned());
        let n = names.len();
        // As in [`Self::assembly_path_records`]: the ids of `names[..k]`.
        let prefixes = PathPrefixes::under(self.assemblies.names(), prefix, &source.names, &names);
        let namespace_at = |k: usize| PathKey::new(prefixes.id(k), &names[..k]);
        let name_at = |k: usize| NameKey::new(source.names[k - base], &names[k]);

        // Decline a path F# resolves to a project **type/module** ahead of the
        // referenced assemblies. This is the *type-namespace* check — a project
        // *value* of the same name does NOT shadow a type in type position
        // (`module Demo; let Thing = 1` elsewhere does not stop `x : Demo.Thing`
        // resolving to the assembly type), so it must not pull in the value-space
        // shadowing that the expression sibling's `project_shadow_cause` adds.
        if let Some(cause) = self.project_type_shadow_cause(&prefixes)
            && !(cause == DeclineCause::ProjectTypePathShadow
                && self.bare_type_reads_past_a_project_module(prefix, segments))
        {
            return AssemblyPath::Occupied(cause);
        }

        // Longest prefix `[..k]` (with `k >= base`, a source segment) whose
        // `(namespace, name)` is a public top-level type. The arity is applied to
        // the final segment only — an encloser in the path is keyed at arity 0.
        let arity_at = |k: usize| if k == n - 1 { arity } else { 0 };
        // An F# **module** never occupies a *terminal* type position: FCS
        // imports it as a `ModuleOrNamespace`, outside the type namespace
        // entirely, so `let y : Ns.Color` with only a `module Ns.Color` loaded
        // is FS0039 (fsi-verified 2026-07-25) — committing the module there
        // would be a wrong target. As a *container* for a nested-type tail it
        // is perfectly good (`Ns.Color.Inner` resolves), so the filter is
        // position-scoped, not kind-blanket.
        let type_position_candidates = |k: usize| {
            let mut candidates = self.assemblies.public_types_named_at_arity_at(
                namespace_at(k),
                name_at(k),
                arity_at(k),
            );
            if k + 1 == n {
                candidates.retain(|&h| !self.assemblies.is_authoritative_module(h));
            }
            candidates
        };
        // The first-wins slot stays the selector wherever it is eligible — its
        // tie-breaking (a source-named type outranking a suffixed companion
        // module) is load-order-independent and already FCS-pinned. When the
        // slot holds an ineligible candidate the walk prefers the first
        // eligible one in the bucket, so a same-FQN class in another DLL is
        // still found behind a module that happened to index first.
        //
        // With *no* eligible candidate the slot is kept as-is: a lone module in
        // terminal type position still roots the reading, and the leaf-kind
        // check downstream in `Resolver::decide_type_path` declines it off
        // [`TypePathReading::leaf`]. The two layers divide the work — this
        // filter settles which candidates *contest*, the leaf-kind check
        // settles whether the winner may be *committed* — so a module that is
        // the only thing at an FQN needs no special case here.
        let Some((k, candidates, type_handle)) = (base..n).rev().find_map(|k| {
            let candidates = type_position_candidates(k);
            let slot = self
                .assemblies
                .lookup_type_at(namespace_at(k), name_at(k), arity_at(k))
                .filter(|&handle| self.assemblies.is_public(handle));
            let selected = match slot {
                Some(handle) if candidates.contains(&handle) => handle,
                other => candidates.first().copied().or(other)?,
            };
            Some((k, candidates, selected))
        }) else {
            return AssemblyPath::NoMatch;
        };

        // The type-path mirror of the value/member walk's contest (see
        // [`Self::contest_has_a_supplier`]). It counts distinct DLLs over the
        // **type-position candidates** — the module-filtered set the rooting
        // was selected from — so a class/module pair at one FQN across two DLLs
        // is not a contest at all (fsi-verified: the class binds in both
        // reference orders; codex review round 4), while a same-DLL companion
        // module and a `type Alias = Widget` beside a generic `type Alias<'T>`
        // keep resolving as before.
        if self.assemblies.distinct_dlls(&candidates) > 1 {
            let supplied = self.contest_has_a_supplier(
                candidates,
                |handle| {
                    self.assembly_type_path_from_root(
                        &names,
                        segments.len(),
                        base,
                        k,
                        arity,
                        handle,
                    )
                },
                // A candidate whose walk lands on a **module** leaf supplies no
                // *type*: a module is outside the terminal type namespace at
                // every depth, so it must not contest another DLL's real nested
                // type (codex review round 5).
                |reading| {
                    reading.may_own_path()
                        && !matches!(
                            reading,
                            AssemblyPath::Resolved { payload, .. }
                                if payload.leaf.is_some_and(|leaf| {
                                    self.assemblies.is_authoritative_module(leaf)
                                })
                        )
                },
            );
            return if supplied {
                AssemblyPath::ContestedRooting
            } else {
                AssemblyPath::Resolved {
                    payload: TypePathReading {
                        idx_recs: (0..segments.len())
                            .map(|idx| (idx, Resolution::Deferred(DeferredReason::QualifiedAccess)))
                            .collect(),
                        // A partial reading names no whole-path type; here the
                        // rooting is unnameable too.
                        leaf: None,
                    },
                    owns_path: false,
                }
            };
        }

        // A top-level type and module of one name, reached through a
        // namespace qualifier the source writes and not ending the path: the
        // module's reading where the type provably lacks the rest, as below
        // the rooting ([`Self::companion_pair_type_reading`]).
        if k > base && k + 1 < n {
            let module = |h: EntityHandle| self.assemblies.is_authoritative_module(h);
            if candidates.iter().any(|&h| module(h)) && candidates.iter().any(|&h| !module(h)) {
                if !self.pair_is_choosable(&candidates) {
                    return Self::owned_type_deferral(segments.len());
                }
                return self
                    .module_over_its_type(&candidates, k + 1 - base, segments.len(), |candidate| {
                        self.assembly_type_path_from_root(
                            &names,
                            segments.len(),
                            base,
                            k,
                            arity,
                            candidate,
                        )
                    })
                    .unwrap_or_else(|| {
                        let mut idx_recs: Vec<(usize, Resolution)> = (0..(k - base))
                            .map(|idx| (idx, Resolution::Deferred(DeferredReason::QualifiedAccess)))
                            .collect();
                        let m = candidates.iter().copied().find(|&h| module(h));
                        idx_recs.extend(m.map(|m| (k - base, Resolution::Entity(m))));
                        Self::type_partial_from(idx_recs, k + 1 - base, segments.len())
                    });
            }
        }

        self.assembly_type_path_from_root(&names, segments.len(), base, k, arity, type_handle)
    }

    /// One reading's walk *below* an already-chosen rooting type — the body of
    /// [`Self::assembly_type_path_core`] past its longest-public-type-prefix
    /// search, parameterised by the rooting `type_handle` so a **contested**
    /// rooting can ask the same question of each contestant rather than of the
    /// first-wins slot alone (the type-path mirror of
    /// [`Self::assembly_path_records_from_root`]).
    ///
    /// `names` is the full prefix-plus-segments path, `segment_count` the
    /// source-segment count `idx_recs` is keyed against, `base` the prefix
    /// length, `k` the index of the rooting segment, and `arity` the generic
    /// arity that applies to the path's final segment. Never returns
    /// [`AssemblyPath::NoMatch`]: the rooting is given.
    fn assembly_type_path_from_root(
        &self,
        names: &[String],
        segment_count: usize,
        base: usize,
        k: usize,
        arity: usize,
        type_handle: EntityHandle,
    ) -> AssemblyPath<TypePathReading> {
        let n = names.len();

        // A type-abbreviation *marker* (a metadata-invisible F# abbreviation
        // surfaced name-only from the signature pickle): the name is really
        // taken — FCS binds the abbreviation here — and a decoded, resolvable
        // target lets the path resolve exactly as FCS does. The marker is the
        // recorded entity for its own segment (and the leaf, when the path
        // ends on it — FCS names the abbreviation, not its target); the
        // chased terminal only carries the walk PAST it. An unchaseable target
        // ([`AssemblyEnv::resolve_abbreviation_tycon`] declines structural /
        // unloaded / ambiguous shapes) keeps the pre-chase shadow-defer
        // instead — unless the path ends on the marker and its decoded target
        // is structural ([`AssemblyEnv::abbreviation_target_is_structural`]):
        // nothing walks past a terminal name, so FCS binds the abbreviation
        // and where its target leads is not asked (`int array`).
        let walk_root = if self.assemblies.is_abbreviation(type_handle) {
            match self.assemblies.resolve_abbreviation_tycon(type_handle) {
                Some(terminal) => terminal,
                None if k + 1 == n
                    && self
                        .assemblies
                        .abbreviation_target_is_structural(type_handle) =>
                {
                    type_handle
                }
                None => return AssemblyPath::Occupied(DeclineCause::AliasTargetUnchaseable),
            }
        } else {
            type_handle
        };

        let mut idx_recs: Vec<(usize, Resolution)> = Vec::new();
        let deferred = Resolution::Deferred(DeferredReason::QualifiedAccess);
        // Source namespace-qualifier segments (indices `base..k`) are modeled uses
        // we cannot resolve — defer, never drop.
        for idx in 0..(k - base) {
            idx_recs.push((idx, deferred));
        }
        idx_recs.push((k - base, Resolution::Entity(type_handle)));

        // Walk the segments past the rooting type as public nested types; the
        // final segment carries `arity`, each intermediate encloser arity 0.
        // `owns_path` (see [`AssemblyPath::Resolved`]) holds unless a segment
        // names no public nested type — a type path has no member tail, so that
        // absent-segment case is the only way it fails to capture the whole path.
        // `named` tracks the entity the latest segment NAMES (the marker at an
        // abbreviation segment), `parent` the entity the walk continues on (its
        // chased terminal) — they differ only across an abbreviation.
        // `via_alias`: once the path roots (or descends) through a *resolved*
        // alias, FCS owns the reading — an absent child past it must DEFER,
        // never cede ownership to a lower-priority open's same-named type:
        // the child may exist on a surface the projection dropped, so absence
        // from the tree does not prove absence (codex round 5; the type-path
        // mirror of the value walk's `via_alias` rule).
        self.descend_type_path(
            names,
            segment_count,
            base,
            arity,
            TypeDescent {
                next: k + 1,
                parent: walk_root,
                named: type_handle,
                via_alias: walk_root != type_handle,
                idx_recs,
            },
        )
    }

    /// The type walk below an entity the path has reached, from segment
    /// `at.next` on: the body of [`Self::assembly_type_path_from_root`] past
    /// its rooting, and of each candidate
    /// [`Self::companion_pair_type_reading`] tries.
    fn descend_type_path(
        &self,
        names: &[String],
        segment_count: usize,
        base: usize,
        arity: usize,
        at: TypeDescent,
    ) -> AssemblyPath<TypePathReading> {
        let n = names.len();
        let arity_at = |k: usize| if k == n - 1 { arity } else { 0 };
        let deferred = Resolution::Deferred(DeferredReason::QualifiedAccess);
        let TypeDescent {
            next: mut i,
            mut parent,
            mut named,
            mut via_alias,
            mut idx_recs,
        } = at;
        let mut owns_path = true;
        while i < n {
            // Below the rooting and before the last segment, a type and a
            // module of the name are both read.
            if i + 1 < n
                && self.assemblies.is_authoritative_module(parent)
                && let Some(pair) = self.companion_pair(parent, &names[i])
            {
                return self.companion_pair_type_reading(
                    names,
                    segment_count,
                    base,
                    arity,
                    &pair,
                    TypeDescent {
                        next: i,
                        parent,
                        named,
                        via_alias,
                        idx_recs,
                    },
                );
            }
            if let Some(child) = self
                .assemblies
                .nested(parent, &names[i], arity_at(i))
                .filter(|&h| self.assemblies.is_public(h))
            {
                // A nested abbreviation marker (`Lib.Auto.Foo` where `Foo` is
                // a module-scoped abbreviation): same chase-or-defer as the
                // rooting case above. (A nested alias below a *merged*
                // non-alias container cannot be reached here — a rooting two
                // DLLs export already deferred the whole path above.)
                let next = if self.assemblies.is_abbreviation(child) {
                    match self.assemblies.resolve_abbreviation_tycon(child) {
                        Some(terminal) => {
                            via_alias = true;
                            terminal
                        }
                        // A terminal structural alias, as at the root above.
                        None if i + 1 == n
                            && self.assemblies.abbreviation_target_is_structural(child) =>
                        {
                            child
                        }
                        None => {
                            return AssemblyPath::Occupied(DeclineCause::AliasTargetUnchaseable);
                        }
                    }
                } else {
                    child
                };
                idx_recs.push((i - base, Resolution::Entity(child)));
                named = child;
                parent = next;
                i += 1;
            } else if via_alias {
                return AssemblyPath::Occupied(DeclineCause::AliasOwnedTail);
            } else {
                owns_path = false;
                break;
            }
        }
        // An unresolvable tail (a nested type we don't model, or a non-type
        // segment) is modeled-but-unresolved: defer, never drop.
        for idx in (i - base)..segment_count {
            idx_recs.push((idx, deferred));
        }
        AssemblyPath::Resolved {
            payload: TypePathReading {
                idx_recs,
                // The whole-path type, exactly when the reading owns the path
                // (the walk reached the final segment); a partial reading has
                // no whole-path type to name. This is the entity FCS *names*
                // for the path — an abbreviation itself, never its target.
                leaf: owns_path.then_some(named),
            },
            owns_path,
        }
    }

    pub(super) fn apply(&mut self, recs: Vec<(TextRange, Resolution)>) {
        for (range, res) in recs {
            self.record(range, res);
        }
    }

    /// The accessible *type* `path` opens, if it names one (an F# module compiles
    /// to a type, as does a class) rather than a namespace — i.e. the whole path
    /// resolves to a **public** type in the assembly env, top-level **or
    /// nested**. A *plain* `open` of such a type does not import its statics
    /// unqualified (only `open type` does — see [`Self::open_type_statics`]); the
    /// caller uses this only to classify the open — a *module* makes bare-name
    /// resolution opaque ([`OpenOpacityState::value`](crate::resolve::open_scope::OpenOpacityState::value)), a *class* brings nothing
    /// unqualified — and either way to suppress the (namespace) opens we model for
    /// *qualified* paths, since the opened type's nested types are unmodelled.
    /// `None` for a namespace path.
    ///
    /// The `is_public` filter mirrors [`Self::assembly_path_records`]: an
    /// `internal` type F# cannot open cross-assembly is *not* a type open, so it
    /// must not suppress other valid opens in the file. (An inaccessible path
    /// then falls through to being recorded as a namespace prefix, which simply
    /// never matches — a no-op — since a type is not a namespace.)
    ///
    /// Walks like a fully-qualified path: the longest top-level `(namespace,
    /// name)` prefix that is a public type, then the remaining segments as
    /// public nested types — a type iff that consumes the whole path. An
    /// abbreviation marker at a **non-final** segment descends on its chased
    /// terminal (`open type Lib.Env.SpecialFolder` where `type Env =
    /// System.Environment` — FCS chases `Env` before finding the nested
    /// enum; a marker has no nested types of its own, and an unchaseable one
    /// keeps the descent failing). A *final*-segment marker is returned
    /// as-is: each caller decides what a marker leaf means (the `open type`
    /// consumer chases it, the plain-open classifier keeps it opaque).
    pub(super) fn opened_assembly_type(&self, path: &[String]) -> Option<EntityHandle> {
        let n = path.len();
        let (k, mut handle) = (0..n).rev().find_map(|k| {
            self.assemblies
                .lookup_type(&path[..k], &path[k], 0)
                .filter(|&h| self.assemblies.is_public(h))
                .map(|h| (k, h))
        })?;
        for seg in &path[k + 1..] {
            let parent = if self.assemblies.is_abbreviation(handle) {
                // The reference-order collision guard: a chase at or below a
                // rooting two DLLs export must not descend out of the
                // first-indexed subtree (codex round 3).
                if self.assemblies.alias_rooting_collides_across_dlls(handle) {
                    return None;
                }
                self.assemblies.resolve_abbreviation_target(handle)?
            } else {
                handle
            };
            handle = self
                .assemblies
                .nested(parent, seg, 0)
                .filter(|&h| self.assemblies.is_public(h))?; // not an accessible nested type
        }
        Some(handle)
    }

    /// The **assembly module** `path` names, or `None` — the entity an
    /// `open <assembly module>` enumerates ([`Resolver::open_interpretations`]).
    ///
    /// A `[<RequireQualifiedAccess>]` module **is** one. Opening it is an *error*
    /// (FS0892), but FCS still enters its contents into the name environment — the
    /// original Q5 probe misread a lone FS0892 as "imports nothing", when in fact the
    /// bare use that followed resolved fine and produced no FS0039 (re-probed after the
    /// review; `docs/assembly-module-open-plan.md` Q5 is corrected). Dropping it from
    /// the walk would be a *wrong target*, not a deferral: with `open Prefix` in scope,
    /// `open M` where `Prefix.M` is RQA and a root `M` exists would bind the root `M`'s
    /// values where FCS binds `Prefix.M`'s. Reporting FS0892 is a Phase-4 concern
    /// ([`AssemblyEnv::is_require_qualified_access`](crate::AssemblyEnv::is_require_qualified_access) is the signal).
    pub(super) fn opened_assembly_module(&self, path: &[String]) -> Option<EntityHandle> {
        self.opened_assembly_modules(path).into_iter().next()
    }

    /// **Every** assembly module `path` names — one per referenced assembly that
    /// exposes the FQN. FCS merges them (`open Dup.M` with two assemblies exposing
    /// `Dup.M` imports the unique values of both; a collision binds the
    /// later-referenced one — fsi-verified), so opening only the first would lose the
    /// other's values and could bind a collision to the wrong assembly.
    ///
    /// Same walk as [`Self::opened_assembly_type`] — longest top-level
    /// `(namespace, name)` prefix, then nested types — but branching over *all* roots
    /// at that prefix ([`AssemblyEnv::public_entities_named`](crate::AssemblyEnv::public_entities_named)) rather than the
    /// first-wins index.
    pub(super) fn opened_assembly_modules(&self, path: &[String]) -> Vec<EntityHandle> {
        let n = path.len();
        let mut out: Vec<EntityHandle> = Vec::new();
        // **Every** split, not just the longest. One assembly may expose `A.B.C` as a
        // top-level type in namespace `A.B` (the `module A.B.C` shape) while another
        // nests it — root module `A` with nested `B`, nested `C` — and FCS merges both.
        // Stopping at the first split that yields roots would silently drop the other
        // encoding's module: its unique values would vanish, and a colliding value would
        // look unique and bind the wrong assembly (review round 7).
        let names = self.assemblies.names();
        let interned = names.lookup_extension(Some(names.root()), path);
        for k in (0..n).rev() {
            let roots = self.assemblies.public_entities_named_at(
                PathKey::new(interned.ids[k], &path[..k]),
                NameKey::new(interned.names[k], &path[k]),
            );
            if roots.is_empty() {
                continue;
            }
            for root in roots {
                let mut handle = Some(root);
                for seg in &path[k + 1..] {
                    // A module path descends through *modules*: `nested` would hand back
                    // the companion **type** where a type and a suffixed module share a
                    // name (`type Tagged` + `module Tagged` ⇒ `TaggedModule`), and
                    // `open Demo.Outer.Tagged` imports the module (review round 6).
                    handle = handle.and_then(|h| self.assemblies.nested_module(h, seg));
                }
                if let Some(h) = handle.filter(|&h| self.assemblies.is_module(h))
                    && !out.contains(&h)
                {
                    out.push(h);
                }
            }
        }
        out
    }

    /// Resolve the *type* an `open type T` brings into scope, following F#'s
    /// **type-name** resolution precedence (FCS-verified). `T` may be shortened
    /// by an earlier `open`, written relative to the enclosing namespace, or
    /// written fully-qualified, resolved in that precedence order:
    ///
    /// 1. **explicit opens** — `open Demo; open type Calc` ≡ `open type Demo.Calc`;
    /// 2. **the enclosing namespace and modules**, innermost first — `open type
    ///    Calc` in `namespace Demo` binds `Demo.Calc`, but in `namespace
    ///    Demo.Probe` it does not, since an ancestor namespace is not open;
    /// 3. **root / fully-qualified** — `open type Demo.Calc`, or a bare root type.
    ///
    /// An explicit `open` outranks the enclosing namespace, which outranks the
    /// root: in `namespace Demo` with `open Demo.Sub`, `open type Calc` binds
    /// `Demo.Sub.Calc` (the open), not `Demo.Calc`; and `open Demo; open type
    /// Calc` binds `Demo.Calc`, not a root `Calc`.
    ///
    /// Shadowing uses [`Self::open_type_target_shadowed`] — the type-namespace
    /// check (a project value of the same name does not shadow a type), widened
    /// by the augmentation head that gates the *statics* this open enumerates.
    /// `None` (an *opaque* open: bare-name resolution
    /// stays conservative) when the target is project-shadowed, names no
    /// accessible assembly type, or is ambiguous across distinct opens (F# breaks
    /// that by latest-open precedence, which we do not model, so we decline rather
    /// than guess). The explicit-open and enclosing-namespace tiers are suppressed
    /// while an [`unmodelled_open_active`](crate::resolve::open_scope::OpenOpacityState::unmodelled) prior open
    /// could shorten the name through a path we cannot see; a fully-qualified
    /// path (tier 3) needs no open, so it is still honoured.
    pub(super) fn opened_type_target(&self, path: &[String]) -> Option<EntityHandle> {
        // The shortening tiers (explicit opens, enclosing namespace) only when no
        // unmodelled open could invisibly provide the name.
        if !self.scope.opacity.qualified_paths_unmodelled() {
            // Tier 1 — opens, in the shared [`Self::contributors_in_order`] order
            // (latest-open-first; within an open relative-before-root), mirroring
            // [`Self::resolve_assembly_path_tiered`]. So in `namespace Demo; open
            // Sub`, an `open type` target only in the root `Sub` (`RootOnly`)
            // resolves through the open's root reading — without it the open would
            // wrongly go opaque and suppress later opened statics — while a
            // colliding name takes the relative `Demo.Sub`. The latest open with a
            // match wins.
            for prefix in self
                .contributors_in_order()
                .take_while(|c| c.is_open())
                .map(|c| c.prefix)
            {
                let mut full = prefix.path.to_vec();
                full.extend_from_slice(path);
                if self.open_type_target_shadowed(&full) {
                    return None; // an open routes it into project territory
                }
                if let Some(handle) = self.opened_assembly_type(&full) {
                    return Some(handle);
                }
            }
            // Tier 2 — the enclosing namespace and modules, innermost first
            // ([`Self::implicitly_open_container_lens`]: an ancestor namespace
            // is not open). The assembly lookup runs *before* the shadow check
            // because every prefix is trivially "rooted at the current module"
            // (the innermost prefix *is* it), which the type-shadow check
            // reports — that only means *decline* when an assembly type
            // actually sits at this path and a project entity shadows it;
            // otherwise we keep walking outward.
            for k in self.implicitly_open_container_lens().rev() {
                let mut full = self.lexical.container_path[..k].to_vec();
                full.extend_from_slice(path);
                if let Some(handle) = self.opened_assembly_type(&full) {
                    return (!self.open_type_target_shadowed(&full)).then_some(handle);
                }
            }
        }
        // Tier 3 — the path as written, from the root (a fully-qualified path, or
        // a bare root-namespace type). Lowest precedence, so a shortenable name
        // resolves through tiers 1–2 first.
        //
        // Suppressed for a *bare* single-segment name inside an enclosing
        // namespace: a project type of that name declared in the namespace would
        // shadow a root type, but we do not index project *types* across files, so
        // a cross-file `namespace Demo; type Calc` is invisible here. Resolving the
        // root type could therefore be wrong — decline (defer) rather than guess.
        let bare_in_namespace = path.len() == 1 && !self.lexical.container_path.is_empty();
        if !bare_in_namespace && let Some(handle) = self.opened_assembly_type(path) {
            return (!self.open_type_target_shadowed(path)).then_some(handle);
        }
        None
    }

    /// The `open type` flavour of [`Self::path_is_project_type_shadowed`]: also
    /// declines when project source **augments** the target
    /// ([`Self::path_is_augmentation_head_shadowed`]).
    ///
    /// The type *name* an augmentation head writes is unshadowed — the head
    /// declares no type — but this predicate does not gate the name. It gates
    /// enumerating the type's **statics** into unqualified scope, and an
    /// augmentation contributes statics to exactly that surface. fsi, with
    /// `type Demo.Calc with static member Zero (x: int) = x + 1000 / static
    /// member Fresh = 7` ahead of `open type Demo.Calc`: bare `Zero 5` is 1005
    /// (the extension wins the group) and bare `Fresh` binds only through it.
    /// Committing the assembly's statics there is a wrong target, so the open
    /// goes opaque.
    fn open_type_target_shadowed(&self, names: &[String]) -> bool {
        let path = self.prefixes(names);
        self.path_is_project_type_shadowed(&path) || self.path_is_augmentation_head_shadowed(&path)
    }

    /// Whether `path` names (or sits under) an in-project **module** — an F#
    /// module's `let` bindings enter unqualified scope when it is opened; a
    /// namespace's do not. The project-module predicate for
    /// [`resolved_project_module`](Self::resolved_project_module): a plain `open M`
    /// whose (tier-resolved) path satisfies this enumerates M's direct values into
    /// the frame ([`Self::open_module_values`]) rather than treating the open as a
    /// namespace prefix or assembly type. Covers project modules from this file
    /// (top-level [`Indexes::module_paths`](crate::resolve::indexes::Indexes::module_paths) and nested) and earlier Compile-order
    /// files (via [`Preceding`]).
    ///
    /// The *nested*-module checks match a **prefix** (`open Calc.Inner` where
    /// `Calc` — or `Calc.Inner` — is a nested module): opening anything under a
    /// project module still brings unmodelled values. A namespace path matches
    /// none of these, so an `open <namespace>` stays non-opaque. (Top-level
    /// `module_paths` stays an *exact* match because it also holds the file's
    /// `namespace` headers, which must not make an `open <namespace>` opaque.)
    ///
    /// [`Preceding`]: super::model::ProjectItems
    pub(super) fn open_imports_project_values(&self, path: &[String]) -> bool {
        self.index
            .module_paths
            .contains_path(self.assemblies.names(), path)
            || self
                .lexical
                .nested_module_locals
                .has_nonempty_prefix_of_path(self.assemblies.names(), path)
            || self
                .index
                .nested_module_exports
                .has_nonempty_prefix_of_path(self.assemblies.names(), path)
            || self
                .preceding
                .is_exact_project_module(self.assemblies.names(), self.path_key(path))
            || self
                .preceding
                .is_rooted_at_nested_module_path(self.assemblies.names(), path)
    }
}
