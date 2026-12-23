# Wrong answers when a reference couldn't be read

Stack `sema-unread-references`. Branch: `claude/night/sema-unread-references`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today an `AssemblyEnv` starts out claiming that nothing is missing. The LSP corrects that afterwards with four `mark_*` calls, each of which resets by hand the memos it thinks it affects. `AssemblyEnv::default()` makes the same claim: the handlers use it six times (five single-file resolutions and the file outline), and tests use it about 380 times.

The plan is now two stacks that share stage 1, so the wrong answers don't wait for the refactor.

**Stages 2 to 7 fix the wrong answers.** Marking an env incomplete, as #1600 suggests, is not enough by itself: nothing that reads the flag is asked about a name the file itself declares, so the orphan would still answer `sqrt : int`. The missing rule is that an `open` under an unread reference withdraws what the file declared before it.
- Stage 2 pins today's wrong answers and stage 3 adds the rule.
- Stage 4 holds the result to FCS.
- Stage 5 measures the cost, and stage 6 moves the single-file handlers onto an env that says it read nothing.
- Stage 7 stops find-references falling back to the single-file analysis.

**Stages 8 to 13 do the constructor work.**
- The three facts known per DLL (its auto-open list, its dropped types' namespaces, its unreadable attributes' namespaces) become required fields of `AssemblyProjectionInput`.
- Whether any reference went unread becomes a required constructor argument. One value covers both the identity mark and the extension mark.
- The marks, their resets and `Default` go.

The old stage 14 (names from earlier files) is cut. Its rows stay pinned as wrong answers and become an issue.

I read the code and ran nothing. Where an FCS answer comes from an issue or a source comment, the stage says so. Paths are relative to the repository root.

**Watch out for:**

- Stages 8 to 13 of the plan (the constructor) are left for a later session, which will start from your branch.
- In flight: Stages 1 to 7 wait for nothing. Stages 3 and 4 will conflict with issues 1778 and 1783 if those are implemented tonight, since all of them edit crates/sema/src/resolve.
- In flight: Stage 9 only: the LSP stamps and caches stream (issues 1770, 1771, 1768, 1730, 1667, 1277, then PR 1243) works in crates/lsp/src/semantic.rs, where stage 9 rewrites `build_env` and `build_env_from_dll_paths`. Rebase stage 9 onto it, not the reverse.
- In flight: Issue 1784, if it is implemented tonight: it changes `EnvEntry` in the same file. Stage 9 needs nothing from it.
- In flight: Stages 11 and 12 rename constructors in about 80 files that 1778 and 1783 also touch.
- In flight: The parked branch `stage-i-friend-assemblies`: it adds a fifth mark and will conflict with stages 9 and 10. It should be redone as a constructor field.
- Risk: Nothing here was compiled or run. I checked all nine of the reviewer's points against the code and each one holds. The next three items say where I took a narrower fix than the one suggested.
- Risk: Names brought in by an `open` of the file's own module (`module M = ... / open M / limit`): the reviewer would exempt them; the plan states the loss instead. A sound exemption has to check that no other `open` lies between the module's declaration and `open M`, and that the name is declared inside `M`, because an unread assembly may have an `M` of its own. That is extra machinery, and a decline is always correct. Stage 5 counts these uses separately. If the count is large, file an issue with that rule in it.
- Risk: Removing an assembly must never add a commit: the property is as the reviewer asked, but rows where our env with X only declines get their own label. Stage 3 has to clear them only where the declaration comes before the `open`. Clearing the others too would force declines that FCS may show to be unnecessary; stage 4 decides.
- Risk: One wrong answer near the reviewer's first point is left alone. With an unread reference, `| Foo x -> x` where the file declares no `Foo` interns `x` today, whatever `open` is in scope, though an unread assembly's parameterised active pattern could make it an expression. It is not #1000, whose names are the file's own. The obvious fix would decline the `x` of every `Some x` after an `open` in an unrestored project. Stage 2 pins the rows; file them as an issue.
- Risk: The old stage 14 is cut. With an unread reference, a name from an earlier file still commits after an `open` that could rebind it. The rows stay pinned in stage 2's table, with FCS's answer from stage 4. File an issue with those rows and the narrower rule the reviewer gave: decline only where an `open` follows the point at which the earlier file's name entered scope.
- Risk: Other rows of stage 2 may fail for reasons stage 3 doesn't cover, such as names an unread assembly auto-opens with no `open` written. Leave those pinned and file them; don't widen stage 3.
- Risk: Many LSP handler tests use a plain `<Project>` with no assets file, so they already run against an incomplete env. Stage 3 can turn one red if its file declares a name, opens something and then uses the name. Give that test a complete env with stage 6's helper; don't loosen its assertion.
- Risk: Stage 6's helper assumes that an assets file with one target, no packages and no framework reference gives an empty env with no shortfall when `dotnet_root` names an empty folder. I read that from `resolve_reference_dlls` and `write_app_assets`. The helper's own assertion catches it if I am wrong.
- Risk: Stage 1 may move a few rows of the contributor grids, because those tests set only one of the two facts today. Moves must be from commit to decline. Anything else means the helper is wrong.
- Risk: The two stacks meet in one function, `single_file_env()`. Whichever of stages 6 and 10 comes second writes it through `from_projections`. If they are built on separate branches, the merge won't compile until that is done, which is the wanted failure.
- Risk: Stage 9 changes the encoding of cached projections. The cache tag includes the running binary's identity, so old entries miss, but a test that writes an entry by hand would need updating.
- Risk: Stages 3, 4, 6 and 7 need .NET to confirm their manifests, and 6 and 7 need the whole-project gate. On a machine without it, commit the code with the manifest rows marked unconfirmed in the commit message, and run the gate before any of it goes to main.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Tests say what an env lacks through one function, and an unread reference always costs both facts

Stage 1-tests-state-gaps-in-one-place of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size M; tests only, pinning what we answer today.

**Claim.** Every integration test that wants an env lacking something gets it from `test_support::missing::lacking(&env, &[Gap]) -> AssemblyEnv`. `Gap` is a closed enum: `UnreadReference`, `UnreadAutoOpens`, `DroppedType(Vec<String>)`, `UnreadableAttribute(Vec<String>)`. `UnreadReference` applies both the identity mark and the extension mark, which is the only state the LSP builds for a lost reference (`build_env` in crates/lsp/src/semantic.rs). `lacking` returns a clone sharing the name and type tables, because some tests compare `Ty` ids between the two envs.

Two tests change what they assert:
- `an_attribute_naming_an_assembly_type_defers` (resolve_incomplete_projection.rs) now expects `Deferred(ShadowableType)`, not `Deferred(IncompleteAssemblies)`. With the extension mark set, `attribute_candidate_unrulable` declines before the leaf is reached, and the final seal leaves a deferral alone. The LSP's env already gives this answer.
- `an_unprojected_assembly_withholds_namesake_declined_binders` (unresolved_pattern_heads.rs) keeps its `skipped` half, built with `UnreadAutoOpens`. Delete its `unnamed` half: an unread reference now sets the same extension fact, so that half tests nothing more.

Not covered: five unit tests in assembly_env.rs that call the marks. Four mark an env after querying it, and one interns decoy paths first. Stage 10 rewrites them.

**First test.** Unit test in crates/sema/src/test_support/missing.rs, pure Rust. Input: a one-module synthetic env with `Gap::UnreadReference`. Assert `identities_incomplete()` and `retained_auto_open_is_uncertain()` are both true. Today the tests' version of an unread reference (`mark_referenced_assemblies_incomplete` alone, as in `complete_and_incomplete()` in resolve_incomplete_projection.rs) gives true and false, a state no host builds. The reference is the LSP's own `build_env`, which applies both marks. No external tool is involved.

**Done when.** `rg 'mark_(referenced|extension|namespace)' crates/*/tests crates/sema/src/resolve` finds nothing, and the sema and lsp tests pass. The commit message says that the old attribute expectation described a state no host builds. The manifests `unmodelled_contributor_grid.txt` and `unmodelled_contributor_grid_ce.txt` are either unchanged, or the commit message lists each moved row and every move is from commit to decline. Only the eight `...Unread` rows that commit today can move: `rg Unread crates/sema/tests/manifests/unmodelled_contributor_grid*.txt | rg -v 'ours decline'` lists them.

**Files.** `crates/sema/src/test_support.rs`, `crates/sema/src/test_support/missing.rs (new)`, `crates/sema/src/resolve/lookup/nesting_reference.rs`, `crates/sema/tests/all/resolve_incomplete_projection.rs`, `crates/sema/tests/all/unmodelled_contributor_grid.rs`, `crates/sema/tests/all/unresolved_pattern_heads.rs`, `crates/sema/tests/all/infer_dropped_namespace_perturbation.rs`, `crates/sema/tests/all/infer_member_access_diff.rs`, `crates/sema/tests/all/assembly_union_case_table.rs`, `crates/sema/tests/all/assembly_env.rs`, `crates/sema/tests/all/attr_resolution_diff.rs`, `crates/sema/tests/all/resolve_assembly.rs`, `crates/sema/tests/all/resolve_autoopen.rs`, `crates/sema/tests/all/resolve_fsharp_abbrev.rs`, `crates/lsp/tests/all/definition_availability_incomplete.rs`, `crates/lsp/tests/all/xml_doc_inheritdoc_diff.rs`, `crates/lsp/tests/all/common/mod.rs (`doc_key_env` silently leaves out a DLL that doesn't read, then claims a complete env: make it panic on anything but `ImportError::NotAManagedAssembly`)`

**Deletes.**

- every direct `mark_*` call, and every comment naming one, under crates/sema/tests, crates/lsp/tests and crates/sema/src/resolve
- the `unnamed` half of `an_unprojected_assembly_withholds_namesake_declined_binders`

**Suites.** borzoi-sema, borzoi

## 2. Pin what an unread reference makes us get wrong

Stage 2-unread-reference-table of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size M; tests only, pinning what we answer today.

**Claim.** A closed table of programs, each resolved twice: against an env holding assembly X, and against the same env without X, made with stage 1's `Gap::UnreadReference`. The property: removing an assembly never adds a commit. A row fails it if the env without X commits to a target that the env with X does not commit to.

Each row gets one label:
- `wrong`: without X we commit to one target, with X to another;
- `unsupported`: without X we commit, with X we decline;
- `lost`: with X we commit, without X we decline;
- `agrees`: both commit to the same target, or both decline.
`wrong` and `unsupported` fail the property. They are kept apart because an `unsupported` row may only show that our env with X is cautious; stage 4 says what FCS does there.

Dimensions:
- kind of name: value, function, class with a static member, module, exception, union case (bare and `Type.Case`), active pattern, type nested in a module;
- where the declaration sits: before the `open`, after it, no `open`, `open` inside a nested module with the use inside, the same with the use after that module closes, before an `open type`, in an earlier `namespace global` block that has an `open`, in an earlier file with an `open`, in an earlier file with none;
- use: bare, applied, head of a dotted path, type annotation, nullary pattern head, applied pattern head, each only where it is legal F#;
- what else the env holds: nothing, or one unrelated assembly.

Extra rows:
- an applied case and an applied active pattern declared before the `open` (`| Foo x -> x`), comparing the head, whether `x` is interned as a binder, and the use of `x` in the body;
- the same with a `Foo` the file doesn't declare;
- `module M = let limit = 2`, then `open M`, then `limit`, with and without an `open Ns` between the module and `open M`.

Compare a project name by file and declaration range, and an assembly name by assembly and full name.

**First test.** The table itself, as a library unit test, so it needs no .NET. Smallest failing input: `module P / type Widget() = static member Make() = 3 / open Ns / let p = Widget.Make()`, where X declares `Ns.Widget`. Without X we commit to the local `Widget`. With X we decline (`InFileTypeOpenedOver`, from `reached_type_contested`), so the row is `unsupported`. FCS binds `Ns.Widget` (measured in #1000). Pin each failing row in the manifest, and assert only that the set of `wrong` and `unsupported` rows is exactly the pinned one.

**Done when.** The manifest is checked in with every row's two answers and its label. The `Widget.Make()` row is `unsupported`. For each kind of name in #1000 there is at least one failing row, or the commit message says that kind already declines (a type annotation should: `in_file_type_at` declines after a later `open`). The rows with the declaration after the `open`, and with no `open`, commit without X.

**Files.** `crates/sema/src/resolve/unread_reference.rs (new, `#[cfg(test)]`, beside the precedent `lookup/nesting_reference.rs`)`, `crates/sema/src/resolve.rs (the `mod` line)`, `crates/sema/src/assembly_env.rs (make the test builder `static_int_prop` visible to it; `module_entity` already is)`, `crates/sema/tests/manifests/unread_reference_table.txt (new)`, `crates/oracle-harness/src/hostile/boundaries.tsv (a `not-applicable` row: the domain is a closed table of F# programs)`

**Suites.** borzoi-sema

## 3. Under an unread reference, an `open` withdraws the file's own names declared before it

Stage 3-open-withdraws-same-file-names of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size M; changes behaviour.

**Claim.** When some reference is unread, a use never commits to a declaration of its own file that comes before an `open` in scope at the use; it declines with `IncompleteAssemblies`. What the walk infers from such a commit goes too: the arguments under an applied pattern head it withdraws are undecided, not binders.

Put the rule in one predicate on `Resolver` that answers why a use of a resolution must decline: `EntityAttributed` where `behind_attributed_entity` says so, and `IncompleteAssemblies` where `identities_incomplete()` holds and the declaration is this file's and `opened_after` it. Ask it at five places:
- `record`;
- the applied single-segment head arm of `resolve_pat_types`, which must set `undecided` and skip the active-pattern split;
- `resolve_provisional_case_head`;
- `certain_case_reference`;
- `namesake_declined_case_head_binds`.
Qualified pattern heads need no change, because they read back what `record` wrote. Nor does `resolve_attribute_type`, which already declines after a later `open`.

If the `namespace global` rows of stage 2 still fail, treat `Unknowable::GlobalBlockOpen` as an `open` at the start of the current block. Don't raise the opacity flags instead: that would turn today's `IncompleteAssemblies` declines into `ShadowableType`, and the hover would stop telling the user to build the reference.

A name declared after the last `open`, or with no `open` in scope, still commits.

Stated loss: a name that an `open` of the file's own module brought in also declines, as `limit` does in `module M = let limit = 2 / open M / limit`. We answer that correctly today.

**First test.** Stage 2's table, row class / before the `open` / head of a dotted path: `Widget.Make()` after `open Ns`. Today we commit to the file's `Widget`; FCS binds `Ns.Widget` (#1000). The row must become a decline. Second row: a union case `Foo` declared before `open Ns`, then `match v with | Foo x -> x`. Today the body's `x` resolves to the pattern's `x`; if the unread `Ns` declares a parameterised active pattern `Foo`, FCS reads that `x` as an expression (from the comment on that arm, not measured). `x` must not be interned. No .NET needed.

**Done when.** No row whose declaration is in the same file and before an `open` in scope is `wrong` or `unsupported`, the applied-head rows included. The after-the-`open` and no-`open` rows still commit. The `open M` rows read `lost`, and the commit message names that loss. `unbuilt_reference_answers.txt` is unchanged, or each moved row is a name declared before an `open` and used after it. `project_file_answers` passes: in its incomplete run `limit` in `limit + 1` now declines, as that file's comment already says it should. If stage 4 hasn't run, the commit message says the rows aren't confirmed against FCS.

**Files.** `crates/sema/src/resolve.rs`, `crates/sema/src/resolve/types.rs`, `crates/sema/src/resolve/lookup.rs`, `crates/sema/src/resolve/model.rs (the docs of `sealed_under_incomplete_projection` and `DeferredReason::IncompleteAssemblies` say or imply that an in-file binder can't be shadowed by an assembly, which is false)`, `crates/sema/tests/all/resolve_incomplete_projection.rs (same claim in the comment on `in_file_bindings_are_untouched`; its program has no `open`, so the assertion stands)`, `crates/sema/tests/manifests/unread_reference_table.txt`, `crates/sema/tests/manifests/unmodelled_contributor_grid_ce.txt, if a row moves`, `crates/lsp/src/handlers/definition_availability.rs (the `IncompleteAssemblies` and `ReferencesNotBuilt` sentences speak only of names that resolve into an assembly; add names an `open` could rebind)`

**Deletes.**

- the direct calls to `behind_attributed_entity` at the five places above

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 4. Hold the table to FCS with the DLL present

Stage 4-unread-reference-fcs-grid of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size M; tests only, pinning what we answer today.

**Claim.** For stage 2's rows, FCS is given the DLL, and we resolve once with it and once without. Whatever our env without the DLL commits to is FCS's answer, or the row is pinned as wrong. What our env with the DLL commits to is FCS's answer. This is the grid #1000 asks for, and it settles the rows stage 2 labels `unsupported`.

**First test.** New group `unread_reference_grid`, reusing `env_of`, `fcs_at`, `render_fcs` and `agrees` from unmodelled_contributor_grid.rs, whose `Cell::unread` already gives FCS a DLL our env doesn't get. First cell: the `Widget.Make()` program. FCS answers `Ns.Widget` (from #1000); we decline once stage 3 is in. To see the grid fail, run it once with stage 3's predicate made to answer nothing: the cell must then be reported as a wrong commit to the file's own `Widget`. Lift the cell shapes from `friend_assembly_grid.rs` on the local branch `stage-i-friend-assemblies`. It is not on main, and its friendship variants are not wanted here.

**Done when.** Every row carries FCS's answer and our two. The same-file rows have no wrong commit. Any row where FCS disagrees with what stage 2's env holding X commits to is fixed in the table, or explained in the commit message. The earlier-file rows and the rows with an undeclared `Foo` are pinned with FCS's answer, whatever it is.

**Files.** `crates/sema/tests/all/unread_reference_grid.rs (new)`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/all/common/mod.rs (build the fixture, as `ensure_contributor_fixture_built` does)`, `crates/sema/tests/fixtures/unread_open_env/ (new F# project: one namespace declaring each kind of name)`, `crates/sema/tests/manifests/unread_reference_grid.txt (new)`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Settles.** [1000](https://github.com/WoofWare/borzoi/issues/1000)

**Suites.** borzoi-sema

## 5. Measure what orphan files lose when their env says it read nothing

Stage 5-orphan-cost of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size S; tests only, pinning what we answer today.

**Claim.** For any file resolved and inferred alone, the answers against an unread, empty env are a subset of the answers against an empty env that claims to be complete: the unread env only withdraws. An ignored test counts what is withdrawn over a directory of real F#, by kind:
- uses of the file's own names after a later `open`;
- of those, separately, uses of a name in a module of the same file where the only later `open` is the one naming that module;
- uses inside a computation expression, where every outer name declines because the builder's operations are unknown;
- names, binder types and expression types lost because an attribute's spelling is no longer trusted;
- every other binder type and expression type.

**First test.** Pure Rust. The subset property over the programs of stage 2's table and the snippets in `resolve_incomplete_projection.rs`, which need no .NET with an empty env. It should pass. A failure means the unread env commits to something the empty one doesn't, which is a bug to fix before stage 6. The ignored test reads `BORZOI_CORPUS`, or any checkout of dotnet/fsharp, and prints the counts.

**Done when.** The property passes, and the commit message holds the counts by kind, with the corpus commit they came from. Don't add the ignored test to tools/ci/corpus-sweeps.sh: it is a one-off measurement.

**Files.** `crates/sema/tests/all/orphan_answers.rs (new)`, `crates/sema/tests/all/main.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv, if the coverage check asks for a row`

**Suites.** borzoi-sema

## 6. The single-file handlers resolve against an env that says it read nothing

Stage 6-single-file-env-is-unread of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size M; changes behaviour.

**Claim.** Hover, its explanation, go-to-definition, find-references and semantic tokens, when they analyse a buffer alone, use one helper, `handlers::single_file_env()`: an empty env with an unread reference. So none of them answers with a declaration that a later `open` could rebind.

Write the helper as `AssemblyEnv::default()` plus today's two marks. If stage 10 is already in, write it as `from_projections(Vec::new(), ReferenceCoverage::SomeUnread)`.

Covers a file in no project, a project that didn't evaluate, a file its project doesn't list, and a signature item. Not covered: `file_export_symbols`, the outline, which lists declarations and resolves no use; it keeps an env that claims to be complete.

**First test.** handlers_definition.rs, using its `orphan_state`, no .NET: `let sqrt = 1 / open Microsoft.FSharp.Core.Operators / let root = sqrt 4.0`, cursor on the last `sqrt`. Today go-to-definition goes to the file's own `sqrt`, and hover says `sqrt : int`. FCS binds FSharp.Core's `sqrt` (from #1600). Expect no location, and a hover that explains why. Add one near miss per handler: the same file with the `open` first still answers.

**Done when.** No handler but `file_export_symbols` builds an env that claims to be complete. The orphan declines `sqrt` in all four handlers. The two `query` tests keep their assertions word for word, and the project helper asserts that its env has no reference shortfall, so a fixture that stops being complete fails loudly. No other orphan test is loosened. The commit message quotes stage 5's counts. If `tools/ci/project-corpus-gate.sh` can't be run tonight, say so in the commit message.

**Files.** `crates/lsp/src/handlers/mod.rs`, `crates/lsp/src/handlers/definition.rs (`single_file_definition`)`, `crates/lsp/src/handlers/hover.rs (`single_file_hover`, `single_file_unavailable`, and the comment that an empty env is short of nothing)`, `crates/lsp/src/handlers/references.rs (`single_file_references`)`, `crates/lsp/src/handlers/semantic_tokens.rs (`single_file_tokens`)`, `crates/lsp/src/handlers/definition_availability.rs (`in_env`: under `Analysis::SingleFile` or `Analysis::Signature`, `IncompleteAssemblies` becomes a new reason saying that an `open` after the declaration may bring in another of the same name from an assembly or file this analysis hasn't read; the existing sentence blames a DLL of a project the file doesn't have)`, `crates/lsp/tests/all/handlers_definition.rs`, `crates/lsp/tests/all/handlers_hover.rs`, `crates/lsp/tests/all/handlers_references.rs (move `query_join_equality_is_not_an_argument_label` and `query_join_direct_rhs_call_still_defers_argument_labels` to the project helper below)`, `crates/lsp/tests/all/handlers_semantic_tokens.rs`, `crates/lsp/tests/all/common/mod.rs (a helper that writes a one-file project with a complete, empty env: a plain `<Project>`, an `obj/project.assets.json` with one target and no packages, as `write_app_assets` in semantic.rs writes, and a `dotnet_root` naming an empty temporary folder, so it needs no .NET)`, `crates/lsp/tests/all/project_file_answers.rs (its last assertion pins the wrong answer: flip it)`, `crates/corpus-diff/manifests/project_corpus.txt, if a signature-file row moves`

**Settles.** [1600](https://github.com/WoofWare/borzoi/issues/1600)

**Suites.** borzoi, borzoi-corpus-diff

## 7. Find-references answers a project's implementation file from its folds alone

Stage 7-references-from-the-folds-alone of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size S; changes behaviour.

**Claim.** For an implementation file that a project's folds serve, find-references gives the folds' answer, or no locations where they recorded nothing. It falls back to the single-file analysis only where hover and go-to-definition do: no project, no fold, not a Compile item, or a signature item. In `project_references`, return an empty answer instead of `None` when nothing is served at the cursor, or when inference is needed and unavailable, if the item is an implementation file. #1601 offers two fixes; the rulings pick this one, since a decline is always correct.

**First test.** handlers_references.rs, two files in a plain `<Project>` with no SDK, so no .NET. `A.fs`: `namespace N / type Body = | PInvoke | Other`. `B.fs`: `namespace N / type Body<'a> = | PInvoke | Il of 'a / module Use = let g () = Body.PInvoke`. Cursor on `PInvoke` in the last line. The folds decline there and record nothing at the tail (cause `qualifier_arity_namesake`, the cause on the six corpus rows). I expect today's answer to be `B.fs`'s own case, from the single-file analysis. FCS should bind the case in `A.fs`: in an expression it tries same-named types with fewest type parameters first. I inferred that from the doc of `lower_arity_namesake_possible` in crates/sema/src/resolve/types.rs; `type_arity_route_grid` can confirm it. If so, this is a wrong answer, which #1601 says it did not find. Expect no locations.

**Done when.** The new test passes. `project_file_answers` holds find-references to the folds at every cursor in both its workspaces. No `referenced expected declined-project` row is left for a `.fs` file; the `.fsi` rows stay. If the corpus gate can't run tonight, delete the six rows by hand and say they are unconfirmed.

**Files.** `crates/lsp/src/handlers/references.rs`, `crates/lsp/tests/all/handlers_references.rs`, `crates/lsp/tests/all/project_file_answers.rs (ask find-references at every cursor too)`, `crates/corpus-diff/src/handler_diff.rs (its module docs describe the fallback)`, `crates/corpus-diff/manifests/project_corpus.txt (six rows in WoofWare.PawPrint.Domain's MethodInfo.fs go: `PInvoke`, `InternalCall`, `RuntimeProvided`)`

**Deletes.**

- the fallback from a served implementation file to `single_file_references`

**Settles.** [1601](https://github.com/WoofWare/borzoi/issues/1601)

**Suites.** borzoi, borzoi-corpus-diff
