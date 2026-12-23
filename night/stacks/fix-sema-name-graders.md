# Fix what the review found in `sema-name-graders`

Stack `fix-sema-name-graders`. Branch: `claude/night/fix-sema-name-graders`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-name-graders.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-name-graders` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-name-graders
    git switch -c claude/night/fix-sema-name-graders FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-name-graders`, so the coordinator knows you have finished.

## 1. name_env_grid pins 50 type-position denials as neutral silence, and the message blames a missing assembly for 20 that are FSharp.Core's own types

R3: a test checks less than it claims. In `8a83317ac`, at `crates/sema/tests/all/name_env_grid.rs:366`.

**What goes wrong.** Program `plain-module`, probe `let probeT (x : voidptr) = x`. `byref`, `nativeptr` and `ilsigptr` behave the same, in all five programs, which makes 20 rows. FCS binds `FSharp.Core:Microsoft.FSharp.Core.voidptr:type`. We record nothing. For a single-segment type name the resolver documents that as the claim "no shadow possible", so it is a denial FCS contradicts. The grid prints `ours=-`, the same text as the 839 rows where FCS binds nothing either, so it is not marked `wrong:` and is not among the message's "4 are wrong". tier_order_diff puts the same verdict (`Ours::Denied` with `Some(fcs)`) in its unsound bucket. The message explains all 50 such rows as types "another BCL assembly declares ... our env holds no such assembly". That is false for these 20, because FSharp.Core is the first DLL in the env. A later change that turns a decline such as `Map` into a denial would also print the harmless-looking `-`.

**Evidence.** name_env_grid.rs:366-379 maps `Some(Unresolved) | None` to "-" for every position. name_env_grid.rs:338 builds the env from `fsharp_core, sysrt, netstd`. Manifest: `plain-module/type/voidptr	fcs=FSharp.Core:Microsoft.FSharp.Core.voidptr:type ours=-`. Counting `ours=-` rows where FCS binds gives FSharp.Core 20, System.Collections 15, System.Console 8, others 7. crates/sema/src/resolve/types.rs (NoMatch arm): "Record nothing — the signal a consumer reads as 'no shadow possible'". tier_corpus.rs `Ours::Denied`: "recording nothing is not an absence of opinion but an opinion ... a claim FCS can contradict". tier_order_diff.rs, arm `(Ours::Denied, Some(f))`, inserts into `unsound`.

**Suggested fix.** In type position, print an unrecorded name as `denied` (tier_corpus::DENIED), or as `wrong:denied` where FCS binds, and regenerate. Correct the message: 30 rows are other BCL assemblies' types, and 20 are FSharp.Core's byref/nativeptr/ilsigptr/voidptr, which are wrong denials.

**Second reader.** Confirmed. name_env_grid.rs prints '-' for `Some(Unresolved) | None` with no site, in every position. The manifest has 50 `ours=-` rows where FCS binds, and 20 of them are FSharp.Core's byref/nativeptr/ilsigptr/voidptr (4 names in 5 programs). FSharp.Core is the first DLL in the env. These names have no entity because they are pickle-only intrinsic tycons (assembly_env.rs, `fsharp_core_intrinsic_tycons`: 'no entity in any env answers for it'), so the walk reaches `TypePathResolution::NoMatch`, which types.rs documents as recording 'no shadow possible'. tier_corpus's `Ours::Denied` calls the same outcome a claim FCS can contradict, and tier_order_diff puts it in `unsound`. The commit message's explanation (another BCL assembly declares the type, our env lacks it) is false for these 20, and its '4 are wrong' leaves them out. Mitigation: each line does show FCS's binding beside '-', and a later move from a decline to '-' would still move a line. It would only look harmless.

## 2. `ok` in name_env_grid means same assembly and full name, so a wrong arity or the companion module still reads as FCS's symbol

R3: a test checks less than it claims. In `8a83317ac`, at `crates/sema/tests/all/name_env_grid.rs:390`.

**What goes wrong.** `open-system/type/Action`: FCS binds the arity-0 `System.Action`. If sema committed ``System.Action`1`` instead, `entity_full_name` would still be `System.Action`, `agrees` would return true and the line would stay `ours=ok`. `plain-module/type/List` has three FSharp.Core entities spelled `Microsoft.FSharp.Collections.List`: the union `List<'T>`, the arity-0 class `List`, and the module `List`. Committing any of them prints `ok`. `Set`, `Async`, `Tuple`, `Nullable`, `EventHandler` and `IComparable` also have several entities under one full name and are pinned `ok`. Exact arity against fallback, and type against module, is what the #1778 reorder can disturb, and this grid would not move.

**Evidence.** The module doc and the message say `ok` is "FCS's symbol". `agrees` (unmodelled_contributor_grid.rs:1248), in its Entity/Member arm, compares only `u.assembly` and `full_name == env.entity_full_name(h)`, and `entity_full_name` carries no arity. `NormalisedProjectUse` (common/mod.rs:3980) has no generic-arity field, although fcs-dump emits `GenericArity`, and `agrees` does not read `kind` for entities. The doc on `NormalisedUse::kind` and `generic_arity` in the same file says a type and its companion module "render the same full_name, so this is the only field that witnesses which of them a use bound", and that arity is "the second half of that witness". companion_head_diff.rs carries both for this reason. FSharp.Core declares `type List<'T>` (prim-types.fsi:2710), `List` (prim-types.fsi:2785) and `module List` (list.fsi:16).

**Suggested fix.** Narrow the claim: say in the module doc and the message that `ok` compares assembly and full name only, and does not tell arity overloads or a companion module apart. Otherwise carry `GenericArity` into `NormalisedProjectUse` and require kind and arity to match when we commit an `Entity`.

**Second reader.** Confirmed by reading. For `Entity`, `agrees` compares only the assembly name and `entity_full_name`. `entity_full_name` joins source names, so it has no arity and gives `List` for `ListModule`. `NormalisedProjectUse` has no entity arity field, and `kind` is never read in that arm. `System.Action` against ``System.Action`1``, or FSharp.Core's `List<'T>`, class `List` and module `List`, would therefore all print `ok`. The module doc says `ok` is 'FCS's symbol', and the doc on `NormalisedUse::kind`/`generic_arity` says full name alone does not witness which one was bound. No current row is shown to be wrong: `decide_type_path` commits only a non-module at the exact arity. The gap is in what the grid can detect.

## 3. 1233 of the 1847 declines said to have "a named guard" are `deferred:no-claim`, which names none

R3: a test checks less than it claims. In `8a83317ac`, at `crates/sema/tests/all/name_env_grid.rs:365`.

**What goes wrong.** `plain-module/expr/Async`: sema records `Resolution::Deferred(reason)` and the census holds no decline site, so the grid prints `deferred:no-claim`. That is the result for 1233 rows, all in expression position. Only 614 declines name a guard and tier. The resolver's own `DeferredReason` is matched as `Deferred(_)` and dropped, so a change in why one of these names declines does not move its line. The module doc promises "a decline with its guard and tier". The shared helper's comment says `None` can never stand for a recorded deferral, and both new grids use it for exactly that.

**Evidence.** Message: "1847 decline with a named guard". In name_env_grid.txt, `ours=deferred` lines without `no-claim` number 614 and lines with it number 1233. name_env_grid.rs:365 is `Some(Resolution::Deferred(_)) => deferred_verdict(rf.decline_site(range))`. tier_corpus.rs:840-851, on the `None` arm: "the `J` family is the only family that reaches it ... a *recorded* deferral always names a guard, so this can never be a threading gap in disguise". That is asserted only in `our_target`, which neither new grid calls. dotted_head_order_grid.rs:339-341 has the same use.

**Suggested fix.** Correct the count to 614 with a named guard and 1233 without. In the two new grids print a recorded deferral with no site as something other than `no-claim`, for example `deferred:unattributed`, or print its `DeferredReason`.

**Second reader.** Confirmed by counting the manifest: 1847 `ours=deferred` lines, of which 1233 are `deferred:no-claim`, all in expression position. Only 614 name a guard and tier. The commit message says '1847 decline with a named guard', and the module doc promises 'a decline with its guard and tier'. The `DeferredReason` is discarded by the `Deferred(_)` pattern, so a change of reason moves no line. `deferred_verdict`'s comment says a recorded deferral always names a guard, but only tier_corpus's `our_target` asserts that, and these grids never call it. The missing site itself is by design: `decline_site`'s doc says an unbound bare name is unattributed and that a counter should carry an explicit unattributed bucket. That supports the finding.

## 4. `hand_built_entities_match_the_projection` claims every field resolution reads, but skips `base_type`, which differs between the two sides

R3: a test checks less than it claims. In `964d31a6c`, at `crates/sema/tests/all/common/tier_corpus.rs:1051`.

**What goes wrong.** The class provider `HPOc1Tu1` is a real F# class in the DLL, so its projected `base_type` is `System.Object`. The hand-built entity has `base_type: None`. Resolution reads that field when a pattern head names an assembly class: `namesake_declined_case_head_binds` calls `pattern_lookup_in_type_finds_nothing`, which calls `base_chain`. The real entity takes the `ObjectCapped` path and the hand-built one takes `Complete`. Today both give the same answer. A resolver change that treats them differently would make the replay disagree with the real run while the structural check still passes, although its doc says such drift "fails here". The message's list of what the check leaves out does not mention it.

**Evidence.** dotted_head_order_grid.rs:727-732: "in every field resolution reads and every member a probe can reach". `entity_shape` (tier_corpus.rs:1051) prints name, namespace, source name, kind, arity, access, auto_open and rqa only. `tier_corpus::entity` sets `base_type: None`. ecma335_assembly.rs:1001 projects `td.extends` into `base_type`. assembly_env.rs:7870-7880, `base_chain`: `None => return BaseChain::Complete(chain)`, while an absent `System.Object` gives `ObjectCapped`. The call from resolution is at resolve/types.rs:3539.

**Suggested fix.** Narrow the two doc comments and the message to the fields `entity_shape` prints, and name `base_type` among what is not compared.

**Second reader.** The claim is false, though the cell cited is the wrong one. HPOc1Tu1 is pinned `assembly_case_head_contends@explicit_open`. That comes from the `CrossFileCase::Hit` branch of `record_qualified_case_pattern`, which never calls `namesake_declined_case_head_binds`. Resolution does read `base_type` on other grid cells. For HEOc0* (class H without Leaf, expression position), `static_lookup` finds no own static and calls `qualified_path_occupied`, which calls `base_chain`, which matches on `entity.base_type`. The real F# class extends System.Object, which the env does not hold, so it takes `ObjectCapped` with an extra `is_object_method_name` check. The hand-built entity has `base_type: None` and takes `Complete`. Both answer the same for `Leaf` today. `entity_shape` never prints `base_type`, so the doc's 'in every field resolution reads' and 'the replay drifting from the projection fails here' are untrue, and the message's list of omissions does not mention it. This is a test that checks less than it claims, so R3 rather than R4. The impact is low, because a drift that changed an answer would still fail the replay loudly.

## 5. The head grid's message and one table comment misdescribe the manifest

R4: tidiness. In `964d31a6c`, at `crates/sema/tests/all/dotted_head_order_grid.rs:268`.

**What goes wrong.** (a) `HTAp1`, a type nested in a module of this file's [<AutoOpen>] module, is pinned `fcs=Ap ours=-`, so we record nothing. The comment on `TYPE_IN_PROJECT_MODULE`, the reason its row carries, says it is "declined by a project shadow guard, or by the nested-module descent". (b) The message says the 174 cells where we say nothing and FCS binds are "all in pattern position". 173 are, and the other is `HTAp1`, in type position. (c) The message says "801 decline with a named guard". 34 of those per order are `deferred:no-claim`, for example `HEAp1`, whose own table comment says "declined with no guard named". The named count is 767.

**Evidence.** Manifest: `HTAp1/contributor-first	fcs=Ap ours=-`. Per order there are 767 `ours=deferred:<cause>@<tier>` lines, 34 `deferred:no-claim` lines, 173 `HP…ours=-` lines and 1 `HT…ours=-` line. dotted_head_order_grid.rs:252 lists ("HTAp1", TYPE_IN_PROJECT_MODULE), and lines 268-270 hold the comment. Lines 261-264 hold the `MODULE_IN_PROJECT_AUTO_OPEN` comment.

**Suggested fix.** Correct the numbers in the message (767 named, 34 unnamed, 173 pattern plus HTAp1), and say in the TYPE_IN_PROJECT_MODULE comment that nothing is recorded for the module in this file's own [<AutoOpen>] module.

**Second reader.** All three parts check out against the manifest. (a) HTAp1 is `fcs=Ap ours=-` in both orders. `our_verdict` prints '-' only when there is neither a deferral nor a decline site, so the TYPE_IN_PROJECT_MODULE comment ('declined by a project shadow guard, or by the nested-module descent') is wrong for it. (b) Per order, 174 cells are silent where FCS binds: 173 HP cells plus HTAp1 in type position, so 'all in pattern position' is false. (c) Per order, 801 grid cells are deferred and 34 of those are `deferred:no-claim`, which leaves 767 with a named guard, not 801. The code's own MODULE_IN_PROJECT_AUTO_OPEN comment says 'no guard named'. These are wording and count errors only.

## 6. The head grid's module docs describe one probe file and two project files, but the code generates seven probe files with an enclosing namespace each

R4: tidiness. In `964d31a6c`, at `crates/sema/tests/all/dotted_head_order_grid.rs:5`.

**What goes wrong.** A reader following the docs looks for `module Head.Enclosing.Probe` as the place every cell is probed. `project_sources` writes one probe file per `Universe` (none, Ap, Aq, Ea, ApAq, ApEa, AqEa), as `HeadProbe<suffix>.fs` in `Head.Enclosing<suffix>`, plus the earlier file. A cell with `EnclosingAssembly` or a project [<AutoOpen>] provider is not in `Head.Enclosing.Probe` at all.

**Evidence.** dotted_head_order_grid.rs:5-8: "one project holds them all: the two fixture assemblies, an earlier file and the probe file (`module Head.Enclosing.Probe`, with one `open Head.Opened` ...)". head_corpus.rs:3-5: "the two fixture assemblies and the two project files". head_corpus.rs:35: "The probe file's own module, `Head.Enclosing.Probe`". Against these, head_corpus.rs:321-328 (`Universe::enclosing`, `Universe::probe_file`) and 622-664 write one probe file per universe.

**Suggested fix.** Change the three comments to say an earlier file and one probe file per `Universe`, each in its own enclosing namespace.

**Second reader.** Confirmed. The dotted_head_order_grid.rs module doc says the project holds 'an earlier file and the probe file (`module Head.Enclosing.Probe` ...)'. head_corpus.rs says 'the two project files' and describes PROBE_MODULE as `Head.Enclosing.Probe`. `project_sources` loops over `universes(cells)` and writes one `HeadProbe<suffix>.fs` per universe, as `module Head.Enclosing<suffix>.Probe`. Any cell with ThisAutoOpen, EarlierAutoOpen or EnclosingAssembly is probed in a different file and namespace. The `Universe` doc and the commit message describe this correctly, so only these three comments are out of date.

