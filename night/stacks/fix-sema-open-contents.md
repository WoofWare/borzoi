# Fix what the review found in `sema-open-contents`

Stack `fix-sema-open-contents`. Branch: `claude/night/fix-sema-open-contents`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-open-contents.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-open-contents` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-open-contents
    git switch -c claude/night/fix-sema-open-contents FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-open-contents`, so the coordinator knows you have finished.

## 1. A withheld implicit tag is hidden by the same-named opaque union case seeded after it, so its arguments still bind

R2: wrong on contrived input. In `5ee2caec4`, at `crates/sema/src/resolve/state.rs:1300`.

**What goes wrong.** Referenced assembly (legal F#): `namespace Demo.ApImplicit`, `type Shape = DivBy of int`, `[<AutoOpen>] module Recognizers = let (|DivBy|_|) (d: int) (n: int) = if n % d = 0 then Some () else None`, with `[<assembly: AutoOpen("Demo.ApImplicit")>]`. Consumer with no open: `let divisor = 3` / `let h n = match n with DivBy divisor -> divisor | _ -> 0`. FCS folds the namespace's union cases first and the [<AutoOpen>] module's vals after them, so the tag holds the name in ePatItems, and both later `divisor`s are the outer `let`. Borzoi seeds the tag as Withheld, then pushes the union case, which is opaque because it is unordered against the tag, on top of it. The pattern scan meets the union case first. It is an opened case with shape NotATag, so nothing is undecided: `divisor` is interned as a pattern local and the arm's `divisor` names that. The same happens when the union case and the tag are on two different implicit surfaces (OpenFoldCollision). The message says that in exactly this situation (another case of its name on its own surface, or another surface listing the name) the tag enters with its shape withheld and the names under an applied use decline. They don't. The only case-collision test, CaseShadow, uses an exception, which the seed never pushes, so it cannot see this.

**Evidence.** state.rs:1269-1299 pushes the tags. state.rs:1300 then does `entries.extend(implicit_union_case_entries(assemblies, false, generation))`. In assembly_env.rs, demote_unordered_union_cases makes a union case Opaque(AssemblyCaseUnordered) when any other same-named entry has `is_case`, which a tag does. lookup.rs implicit_union_case_entries sets `entry.opened_case = true` and leaves opened_ap_shape at NotATag, the ScopeEntry default. case_reference_scan walks `named_rev` (latest first) and returns the first `opened_case` entry. In types.rs:3975-3991 NotATag gives opened_tag=false, shadowed=false, and `shape = resolution_active_pattern_shape(Deferred)`, which is None, so split_unknown is false. The later `undecided |=` only matches CaseRepresentationInaccessible. FCS order: NameResolution.fs AddModuleOrNamespaceContentsToNameEnv adds tycons, then vals, then the nested AutoOpen modules, and AddValRefsToActivePatternsNameEnv overwrites the name.

**Suggested fix.** Push the opaque union cases before the tag loop, by moving the `implicit_union_case_entries(assemblies, false, generation)` extend above it. A Withheld tag is pattern_only, so expression lookups still meet the opaque case, and a Known tag has no same-named case to be ordered against. Add this union-case shape to the fixture.

**Second reader.** I traced it and no guard intervenes. The namespace surface lists the union case `DivBy` (tycon tier) and then the tag. `demote_unordered_union_cases` makes the case Opaque(AssemblyCaseUnordered), because the tag has `is_case`. `implicit_seed_entries` pushes the tag as Withheld, then extends with the opaque union cases, so the case is the later entry of that name. `case_reference_scan` walks latest first and returns the first `opened_case` entry, which is the union case with shape NotATag. In `resolve_pat_types` that gives `opened_tag` false, shape None (the resolution is Deferred) and `split_unknown` false. `behind_attributed_entity` and `case_attributes_of` are both negative for a Deferred resolution. `case_named_may_reject_use` is false when no union or case carries a rejecting attribute. So `undecided` stays false and `divisor` is interned as a pattern local. In FCS, `AddModuleOrNamespaceContentsToNameEnv` adds tycons first and nested AutoOpen modules last, so the tag holds the name in ePatItems and `divisor` is the outer value. The same input was wrong before the commit, but the message says a tag beside another case of its name on its own surface, or on another surface, declines the names under it. That is false here. The input is contrived, so R2 is right.

## 2. Tags of an auto-opened namespace that a sibling assembly also declares are never seeded, so their arguments still bind

R2: wrong on contrived input. In `5ee2caec4`, at `crates/sema/src/resolve/state.rs:1270`.

**What goes wrong.** Lib A: `namespace Demo.Shared`, `[<AutoOpen>] module R = let (|DivBy|_|) (d: int) (n: int) = ...`, `[<assembly: AutoOpen("Demo.Shared")>]`. Lib B, also referenced, declares any public type in `Demo.Shared` or in a namespace under it. Consumer with no open: `let divisor = 3` / `match n with DivBy divisor -> divisor | _ -> 0`. FCS opens A's own namespace entity, so the tag is in scope and `divisor` is the outer value. Borzoi classes the namespace as contested. The loop skips that surface, no entry for `DivBy` exists, the applied head finds no case, and `divisor` is bound as a fabricated pattern local that the arm names. The message claims the tag of `an [<AutoOpen>] module of a namespace an assembly-level AutoOpen opens` enters pattern scope in every file, and otherwise enters with its shape withheld. The plan's status paragraph says a recognizer reached through an assembly-level AutoOpen enters with its shape, and lists only the eta-reduced case as still open.

**Evidence.** state.rs:1270-1272 is `if !(s.origin == ImplicitOrigin::Namespace || opens_values(s.origin)) { continue; }`, and opens_values returns false for ContestedOrRoot. assembly_env.rs record_assembly_auto_opens sends a namespace that fails namespace_declared_only_by to contested_auto_opens, not to implicit_open_namespace_paths. implicit_surfaces gives it origin ContestedOrRoot. FCS: CheckDeclarations.fs:6022 ApplyAssemblyLevelAutoOpenAttributeToTcEnv dereferences the path in the contributing ccu and opens that modref. docs/parameterized-active-pattern-args-plan.md:3-8 has the unqualified claim.

**Suggested fix.** Narrow the claim in the message and in the plan's status paragraph to a namespace that only the attribute's own assembly declares, and list the contested namespace as still wrong. Alternatively, let the loop take ContestedOrRoot surfaces and always give their tags OpenedApShape::Withheld, which only declines.

**Second reader.** `record_assembly_auto_opens` sends a namespace that fails `namespace_declared_only_by` to `contested_auto_opens`. One public type in a sibling assembly, in that namespace or below it, is enough. `implicit_surfaces` gives it origin ContestedOrRoot, and the tag loop skips any surface that is neither Namespace nor an authoritative ManifestModule. No other step in the seed enters the tag, so the applied head finds no case. Nothing marks its arguments undecided (`unfolded_implicit_surface` only names a census cause), and `divisor` is fabricated as a pattern local. FCS dereferences the path in the contributing ccu and opens that entity, so the tag is in scope and `divisor` is the outer value. The commit's claim and the plan's status line cover any namespace an assembly-level AutoOpen opens. They say every other case enters with its shape withheld, and neither the message's "Left out" nor the plan mentions contested namespaces. The wrong answer predates the commit, but the claim is wider than the code. The input is contrived.

## 3. A capitalised pattern variable named like a manifest-module value now commits its uses to that value

R2: wrong on contrived input. In `ef3686ac1`, at `crates/sema/src/resolve/lookup.rs:3447`.

**What goes wrong.** A referenced library has `[<assembly: AutoOpen("Lib.Ops")>]` and `module Lib.Ops` with a plain, non-literal `let Scale = 3`. The consumer, with no `open`, writes `let f Scale = Scale`, `fun Scale -> Scale`, or `match n with Scale -> Scale | _ -> 0`. In FCS `Scale` is not in `ePatItems`, because only literals, cases and active-pattern tags go there. So the head is a new variable, and the body's `Scale` is that variable. After this commit the body's `Scale` resolves to `Member Lib.Ops.Scale`. Before it, the name had no scope entry and the use was Deferred. The consumer code is valid, and in the `let`/`fun` forms it is warning-free on current language versions. The namespaces' `[<AutoOpen>]` module values already had the same hole; this commit extends it to manifest-named modules.

**Evidence.** `resolve_provisional_case_head`: `let a_variable = match res { None => self.unfolded_implicit_surface(name).is_none(), ..}`, and the declining mask is pushed only for `a_variable.then(..)`. `unfolded_implicit_surface` returns Some for any name in `assembly_bare_value_surface_supplies`. `build_bare_value_index` fills that index from every effectively public `auto_open_module_handles` entry, plain values included. So no mask is pushed. The body then goes through `record_name_use` to `lookup(name)`, which now finds the `ScopeEntry::opened(.. Resolution::Member ..)` that `implicit_seed_entries` pushes (state.rs:1235-1257). The index is certain exactly when the seed's `hidden` flag is false, so the mask is missing exactly when the seed commits. FCS: NameResolution.fs `ResolvePatternLongIdentPrim` looks a single identifier up in `ePatItems` and otherwise returns `Item.NewDef`.

**Suggested fix.** In the `None` arm, also treat the head as a possible variable when the walk holds an entry for the name: `self.unfolded_implicit_surface(name).is_none() || self.lookup_entry(name).is_some()`. The declining mask is then pushed and the body declines. Add the `fun Scale -> Scale` case to `manifest_auto_open_module_values_commit_only_when_uncontested`.

**Second reader.** I found no guard that stops this. For `Scale`, case_reference_scan meets the seeded `Member` entry, case_classification returns Some(false), the scan continues and ends in Err, so `res` is None. `unfolded_implicit_surface` is Some, because build_bare_value_index collects Value and Both entries from every effectively public manifest module. So a_variable is false and all three binder loops (exprs.rs:992, bindings.rs:235 and 485) push no mask. The body then goes record_name_use -> lookup -> the seeded Member. bare_value_evicted looks only at types, so it does not decline. The seed commits only when no implicit surface hides names, which is also when the index is certain, so the mask is missing exactly when the seed commits. In FCS, AddValRefsToActivePatternsNameEnv adds only active-pattern tags and literals to ePatItems, so `Scale` is a new variable. Before the commit nothing was in scope and the use was Deferred. This is a new wrong answer on valid but contrived code.

## 4. A manifest-module value is committed over a referenced class of the same name in the file's own namespace

R2: wrong on contrived input. In `ef3686ac1`, at `crates/sema/src/resolve/lookup.rs:7183`.

**What goes wrong.** A referenced library has `namespace Lib` with `type Host() = class end`, `module Lib.Ops` with `let Host () = 1`, and `[<assembly: AutoOpen("Lib.Ops")>]`. The consumer file is `namespace Lib` / `module C =` / `let x = Host ()`, with no `open`. FCS applies the manifest auto-open first and then `ImplicitlyOpenOwnNamespace`. That adds class `Host` to the unqualified slot over the value, so `Host ()` is the class's constructor. We now commit `Member Lib.Ops.Host`. Before this commit the use declined, because `bare_constructor_unshadowed` asks `assembly_bare_value_surface_could_supply`.

**Evidence.** The seed's guard, `implicit.decline(i, name, true)`, counts constructible types only on the implicit surfaces (implicit namespaces, contested auto-opens, root, manifest modules). The block's own namespace is not among them. At the use, `bare_value_evicted` calls `value_slot`, which reads assembly types only from `self.scope.assembly_open_prefixes`. That list is pushed in one place, the explicit `open` arm (decls.rs:1631). `fold_own_enclosing_namespace` pushes only a shortening prefix. It raises a barrier for `contestant_names` only when a module half exists (`cross_kind_ns_type = !handles.is_empty() && ..`). The enclosing-namespace check in `value_slot` reads `self.preceding.exported_type_by_id`, which holds project types only. So nothing evicts the value and it is `Held`. FCS: `AddPartsOfTyconRefToNameEnv` replaces a previous `Item.Value` with `Item.UnqualifiedType [tcref]`.

**Suggested fix.** In `value_slot`, also push the enclosing namespace's `public_types_named_at` classes into `at_block_start` with order `None`. A value that entered at position 0 is then `Unordered` and declines.

**Second reader.** The seed's `implicit.decline(.., true)` compares only the implicit namespaces, the contested and root surfaces and the manifest modules. The file's own namespace `Lib` is none of these. The own-namespace fold records `Host` only as a contestant name. It pushes no entry, and raises no barrier because `handles` is empty (cross_kind_ns_type is false). At the use, value_slot reads the enclosing namespace only through `preceding.exported_type_by_id` (project types), and assembly types only through assembly_open_prefixes, which only an explicit `open` fills. So it returns Held and the Member commits. The enclosing-namespace check in assembly_case_slot_contested applies only to Resolution::UnionCase. In FCS, ImplicitlyOpenOwnNamespace runs after the assembly auto-opens, and AddPartsOfTyconRefToNameEnv replaces the previous Item.Value with Item.UnqualifiedType. Before the commit, bare_constructor_unshadowed declined this. It also breaks the commit's own claim, since the own namespace is a surface F# opens without a source `open`. Contrived input.

## 5. A named-field group under a point-free recogniser still commits its names as binders

R2: wrong on contrived input. In `1add0c79b`, at `crates/sema/src/resolve/types.rs:3995`.

**What goes wrong.** `let mk (d: int) (n: int) = if n % d = 0 then Some () else None`, `let (|DivBy|_|) = mk`, `let divisor = 3`, `let h n = match n with DivBy (d = divisor) -> divisor | _ -> 0`. FCS reports `tcNamedActivePattern` as a non-fatal error, then takes the pair's pattern as the argument list. With paramCount 1 and one argument, it reads `divisor` as the outer `let divisor`. We bind `divisor` as a pattern local and the arm's use names that local. The code is erroneous F#, and the behaviour predates the commit. But the head is in the claim's closed set (a partial single-case recogniser with no visible parameter count), and the claim says no name under such a head is committed as a binder.

**Evidence.** `split_unknown` starts as `Withheld || shadowed && ..`. It becomes true for a missing count only inside `if let Some(shape) = shape && !shadowed && !behind && p.name_pat_pairs().is_none()`. With a named-field group that block is skipped, so `undecided` stays false and `resolve_applied_arg_patterns` runs with the names unmarked. FCS CheckPatterns.fs, `Item.ActivePatternCase`: `| _ -> errorR (Error(FSComp.SR.tcNamedActivePattern ..))`, then `let args = GetSynArgPatterns args`, where `NamePatPairs` maps to each pair's `.Pattern`.

**Suggested fix.** Narrow the claim to curried arguments. Alternatively, compute the unknown case outside the curried-only block by also setting `split_unknown` when the shape is single-case, partial and has `arity == None`.

**Second reader.** The head resolves to the in-file recogniser with shape arity None. split_unknown starts false (NotATag), and the only place that sets it for a missing count is behind `p.name_pat_pairs().is_none()`. The later fallback needs a Deferred or Unresolved head, and this one is an Item. So `divisor` is interned as a PatternLocal and the arm's use names it. In FCS, CheckPatterns.fs reports tcNamedActivePattern with errorR, which is not fatal, then passes the pairs' patterns to TcPatLongIdentActivePatternCase. There paramCount = 1 = args.Length and the payload is unit, so `divisor` is a parameter expression naming the outer `let`. The commit's claim covers any applied single-segment head that is a partial single-case recogniser with no visible count, and does not exclude named-field groups. The input is erroneous F# and the behaviour predates the commit, but no ruling excludes F# that has errors, so it stays R2. I read this and did not run it.

## 6. A nested applied head under an unsplittable recogniser is still committed as a constructor

R2: wrong on contrived input. In `1add0c79b`, at `crates/sema/src/resolve/types.rs:3933`.

**What goes wrong.** `type U = Foo of int`, `let Foo (x: int) = U.Foo (x + 1)`, `let mk (u: U) (n: int) = if n > 0 then Some () else None`, `let (|DivBy|_|) = mk`, `let h n = match n with DivBy (Foo 3) -> 1 | _ -> 0`. FCS reads the one argument as a parameter, so `Foo 3` is an expression and `Foo` is the later function `Foo`. We commit `Foo` to the union case. The outcome is the same as before the commit. But the message says every name under such a head goes through the undecided path, and `Foo` does not.

**Evidence.** With `undecided` set, the arm still calls `resolve_applied_arg_patterns(p)`. That reaches the nested `Pat::LongIdent` and runs `self.record(single.fcs_range(), res)` unconditionally. `undecided_pattern_depth` is read only to avoid marking binders twice. `mark_undecided_pattern_args` inserts only what `pattern_names` returns, and that excludes applied heads. `case_reference_scan` skips the plain value `Foo` (`Some(false) => continue`) and returns the case. The known-split path avoids this on purpose: `resolve_pattern_arg_as_expr` resolves a head "through the *value* namespace .. not the constructor namespace .. (which would be wrong under value shadowing)".

**Suggested fix.** Narrow the message and the `mark_undecided_pattern_args` doc to binder names, and list nested heads under "still wrong". Alternatively, record a decline for a nested head when the enclosing head is an active pattern with an unknown split.

**Second reader.** With `undecided` set, the arm still calls resolve_applied_arg_patterns. That reaches the nested `Foo 3` and runs `self.record(single.fcs_range(), res)` unconditionally. The scan skips the plain function `Foo` (Some(false) => continue) and returns the union case. undecided_pattern_depth only avoids marking twice, and mark_undecided_pattern_args inserts only what pattern_names returns, which excludes applied heads. In FCS paramCount = 1 = args.Length with a unit payload, so `Foo 3` is converted to an expression and `Foo` is the later function. The source is valid F#, so this is a wrong commit. The narrow claim says 'committed as a binder', which `Foo` is not. But the commit title and the sentence 'Every name under such a head goes through the existing undecided-binder path' do cover it, and the 'still wrong' list omits it. It predates the commit and is contrived.

## 7. The CaseShadow test is named `..._declines` but passes when the argument is bound

R3: a test checks less than it claims. In `5ee2caec4`, at `crates/sema/tests/all/resolve_assembly_active_patterns.rs:470`.

**What goes wrong.** `a_recognizer_behind_an_assembly_auto_open_beside_a_later_case_declines` asserts only that the pattern argument `factor` does not resolve to the outer `let factor`. If the seed stopped entering the tag, or entered it so that `factor` was interned as a pattern local, the test would still pass, although its name, its doc comment (`factor` declines) and the commit message (`declines its argument`) say it pins a decline. It never looks at the arm's `factor`. That is how the union-case version of the same shape can bind without any test noticing.

**Evidence.** The only assertion is `def.is_none_or(|d| d.range != nth(src, "factor", 0))`, on occurrence 1. The sibling LitShadow test just above calls `assert_factor_declined`, which requires an opaque binder and no in-file def at both occurrences 1 and 2.

**Suggested fix.** Replace the hand-written assertion with `assert_factor_declined(src, &rf, "a tag beside a later case")`.

**Second reader.** The only assertion is `def.is_none_or(|d| d.range != nth(src, "factor", 0))` on occurrence 1. If `factor` were interned as a pattern local, its def range would be occurrence 1, so the test would pass. It checks neither `opaque_binders` nor the arm's `factor`. The test does catch the split naming the outer value, which is the mutation the message cites. But its name, its doc comment ("`factor` declines rather than naming the outer value") and the message ("declines its argument") all claim a decline, which it does not check. The neighbouring LitShadow test uses `assert_factor_declined`, which would check it.

## 8. The applied-hidden-case rule is redundant, so the claim that dropping it fails a test does not hold

R3: a test checks less than it claims. In `ee014ac0f`, at `crates/sema/src/resolve/types.rs:4005`.

**What goes wrong.** Delete the statement `undecided |= self.bare_case_decline(..) == Some(CaseRepresentationInaccessible)` and run `a_private_representation_case_declines_the_names_under_it` (`Hidden x -> x` after `open Tycon.M`). From reading the code, it still passes. The message says dropping the applied-head rule fails a test. It also says a hidden case demoted by residue or a collision leaves its arguments unmarked. The code marks them in that case too.

**Evidence.** The same commit adds `out.names.extend(hidden.iter().cloned())` to `rejecting_case_names` for every union that is public along its path. Later in the same arm (types.rs around 4028-4045) comes a fallback: `if applied && !undecided && let [single] = .. && resolution is Deferred|Unresolved|absent && self.case_named_may_reject_use(..) { undecided = true; }`. An applied hidden head always records a `Deferred` resolution, whichever cause its entry carries, and its name is always in that set. So the fallback marks it with or without the rule. I read this and did not run it.

**Suggested fix.** Delete the rule and its comment, since the `rejecting_case_names` entry already does the work. Correct the message's mutation claim and its "Left out" sentence.

**Second reader.** By reading, the rule is redundant. An applied hidden head records a Deferred resolution. Without the rule, the later fallback (applied, not undecided, Deferred head, case_named_may_reject_use) sets `undecided`, because rejecting_case_names adds every hidden case of a union that is public along its path. In the named test both `Tycon.M` and `Concealed` are public clones of Demo.Calc, so `Hidden` is in that set and `x` is still marked. `undecided` is read only after both statements, so the order makes no difference. So the message's claim that dropping the applied-head rule fails a test looks false. Its 'Left out' sentence is wrong too: a hidden case demoted by residue or a collision is still Deferred with its name in the set, so its arguments are marked. Deleting the statement and running resolve_assembly would settle it.

## 9. Comments and plans still state the any-same-named-value rule and the unfolded tags that this commit replaced

R4: tidiness. In `5ee2caec4`, at `crates/sema/src/assembly_env.rs:5211`.

**What goes wrong.** A reader of the fold is told that the split `declines when any same-named value is in scope`. After this commit a value written before the tag does not contest it (`opened_tag_contested`), and that applies to explicit opens as well as to the seed. The comment at the split site contradicts itself: it says to decline when the name has `*any*` same-named value in scope, then says a value written before the tag is shadowed, then calls the check `this coarser any-value guard`. Two plans and the ImplicitSeed doc also describe the earlier state.

**Evidence.** assembly_env.rs:5210-5212: `so the split declines when any same-named value is in scope`. types.rs:3957-3963 and 3971: `*any* same-named value binding in scope` and `any-value guard`. docs/export-decl-model-plan.md:527-531: declines `whenever lookup finds any same-named value in scope`. docs/assembly-module-open-plan.md:305-307: active-pattern tags (`KeyValue`) `stay unfolded`. state.rs:1174-1180: the ImplicitSeed doc lists the seed's contents without the manifest modules' values or the tags.

**Suggested fix.** In each place, say that a same-named value written after the tag contests it. Drop active-pattern tags from the outstanding list in assembly-module-open-plan.md, and name the tags in the ImplicitSeed doc.

**Second reader.** Each cited text is still at HEAD and is stale. The comment in assembly_env.rs's `fold_container_into` says the split "declines when any same-named value is in scope". The code now asks `opened_tag_contested`, which ignores values written before the tag. The types.rs comment says "*any* same-named value binding in scope" and "this coarser any-value guard", with the contradicting sentence added between them. docs/export-decl-model-plan.md still says the use-site split declines whenever `lookup` finds any same-named value, although a later paragraph of the same file describes the new rule. docs/assembly-module-open-plan.md still says active-pattern tags (`KeyValue`) stay unfolded, and this commit folds them. The `ImplicitSeed` doc lists the seed's contents without the manifest modules' values or the tags. This is documentation only.

## 10. The plan says the new plant was run against the whole sema suite; the message says one test group

R4: tidiness. In `747537181`, at `docs/sema-interning-plan.md:1413`.

**What goes wrong.** The commit changes `eleven were run against the whole sema suite` to `twelve were run against the whole sema suite`, to count the new `barriers_before` as 0 plant. The commit message says this commit's plants were run in crates/sema/tests/all/resolve_module_opens.rs and then restored. The whole-suite run it reports is of the restored code. So the plan records a whole-suite result for a plant that was only run against one group.

**Evidence.** docs/sema-interning-plan.md:1412-1414: `Two planted bugs are the compiler's to catch, and twelve were run against the whole sema suite`. Commit message: `the evidence is the plants, run in crates/sema/tests/all/resolve_module_opens.rs and then restored`.

**Suggested fix.** Keep `eleven` for the whole-suite count, and say on the `barriers_before` bullet that this plant was run against resolve_module_opens only.

**Second reader.** The commit changes "eleven were run against the whole sema suite" to "twelve", and the twelfth bullet is the new `barriers_before` as 0 plant. The commit message says the plants were "run in crates/sema/tests/all/resolve_module_opens.rs and then restored". The only whole-suite run it reports, `cargo test -p borzoi-sema`, is listed as all passed, so it was of the restored code. Nothing in the commit supports a whole-suite run of that plant. I could not rule one out by reading: a log from the author's session showing the full suite run with that plant in place would settle it.

## 11. Comments still say manifest-module values land in no value frame

R4: tidiness. In `ef3686ac1`, at `crates/sema/src/resolve/exprs.rs:1204`.

**What goes wrong.** A reader of `opened_constructor_target` is told that `lookup` misses a module-shaped auto-open's `let` bindings. After this commit `lookup` finds them through the implicit seed. The ticket asked for the comments that say these modules are never folded to be corrected.

**Evidence.** exprs.rs:1204-1207: "a module-shaped auto-open's `let` bindings are imported into bare expression scope and land in no value frame, so `lookup` misses them exactly as it misses an `extern`". assembly_env.rs:3612-3615 says the same of the containers F# opens without an `open`. The `ImplicitSeed` doc (state.rs:1174-1180) lists the seed as definite union cases, the namespaces' `[<AutoOpen>]` module statics and the opaque cases. It omits the manifest modules' values that `implicit_seed_entries` now pushes.

**Suggested fix.** Restate the two "no value frame" sentences for what the seed still leaves out (a manifest module's `[<AutoOpen>]` children, cases and types). Add the manifest modules' values to the `ImplicitSeed` doc.

**Second reader.** At the head, exprs.rs:1204-1207 still says a module-shaped auto-open's `let` bindings 'land in no value frame, so `lookup` misses them'. assembly_env.rs:3612-3615 says the same of the containers F# opens without an `open`. Since this commit, implicit_seed_entries pushes those values into the block frame and lookup finds them. The ImplicitSeed doc in state.rs lists only definite cases, the namespaces' [<AutoOpen>] module statics and the opaque cases, so it omits the manifest modules' values. The ticket asked for the comments that say these modules are never folded to be corrected. bare_constructor_unshadowed (exprs.rs, about line 1510) carries the same stale sentence. Comments only.

## 12. The `fold_tycon_tier` doc still says it folds only a union's accessible cases

R4: tidiness. In `ee014ac0f`, at `crates/sema/src/assembly_env.rs:4997`.

**What goes wrong.** The function's doc says an open contributes "a non-`[<RequireQualifiedAccess>]` union's accessible cases". The body now also pushes every hidden case as an opaque entry, which is the point of the commit.

**Evidence.** The doc at assembly_env.rs:4996-4998, against the `UnionCases::Known { cases, hidden }` arm with its `for name in hidden { out.entries.push(.. Opaque(CaseRepresentationInaccessible) ..) }` loop. The matching doc on `open_fold_surface` was updated and this one was not.

**Suggested fix.** Drop the word "accessible", or say "cases, the hidden ones opaque".

**Second reader.** The fold_tycon_tier doc still says 'a non-`[<RequireQualifiedAccess>]` union's accessible cases'. The Known { cases, hidden } arm in its body now also pushes each hidden name as an opaque CaseRepresentationInaccessible entry. The commit updated the matching sentence on open_fold_surface and the inline comment in this function, but not this doc. Comment only.

## 13. One new comment narrates the change, and one edited doc describes the old return type

R4: tidiness. In `1add0c79b`, at `crates/sema/src/resolve/types.rs:3989`.

**What goes wrong.** AGENTS.md says comments describe the current code, not a delta from an earlier version. "so they bind as before" only means something beside the previous version. The `applied_active_pattern_case` doc, whose first sentence this commit edited, still says the shape is "non-`None` only for an opened assembly active-pattern tag", but the function now returns `OpenedApShape`, not an `Option`.

**Evidence.** types.rs:3987-3989: "its arguments are the result whichever reading wins, so they bind as before." lookup.rs:3504-3506: "non-`None` only for an opened **assembly** active-pattern tag", above `-> Option<(Resolution, OpenedApShape)>`.

**Suggested fix.** Write "so they bind", and "`NotATag` for everything but an opened assembly active-pattern tag".

**Second reader.** Both texts are at the head. 'so they bind as before' in the comment above split_unknown was added by this commit and describes a change from an earlier version, which AGENTS.md's Comments section forbids. The applied_active_pattern_case doc still says the shape is 'non-`None` only for an opened assembly active-pattern tag', but the function now returns OpenedApShape, whose empty value is NotATag. The commit edited the line just above that phrase and left it stale. Comments only.

