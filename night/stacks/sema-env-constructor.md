# An assembly env is told what it is missing when it is built

Stack `sema-env-constructor`. Branch: `claude/night/sema-env-constructor`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**This stack starts somewhere else.** This continues a finished stack. Start from the tip of its branch: `git fetch origin claude/night/sema-unread-references && git switch -c claude/night/sema-env-constructor FETCH_HEAD`.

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

- Leave out the plan's stages 11 and 12, which rename constructors in about 80 files. They are best done last, on main.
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

## 1. An env's memos are one value, dropped together

Stage 8-memos-are-one-value of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** The fifteen memo fields of `AssemblyEnv` live in one private `Memos` struct with a `Default`, and the only way to drop any of them is to drop all of them. The fields are the abbreviation chase cache, the two measure caches, `core_library`, the three alias memos, `rejecting_case_name`, `extension_custom_operation`, `bare_value_index`, `implicit_union_cases`, `implicit_seed`, `augmentation_members` and the two contested memos. The fold-surface memo stays in `TypeIndex` and is dropped in the same function. No answer changes, because a memo only saves recomputation.

**First test.** Unit test in assembly_env.rs, pure Rust: build a synthetic env, ask one question behind each memo, apply each mark in turn, and assert every memo is empty. Destructure `Memos` without `..`, so a new memo must be added to the test. Written against today's fields it fails: `mark_referenced_assemblies_incomplete` leaves `bare_value_index` filled. That is not a wrong answer today, since that index doesn't read the identity flag. Also assert that a newly built env has every memo empty. There is no external reference.

**Done when.** The new test and `namespace_fold_surface_memo_agrees_with_the_scan` pass, no `invalidate_` function is left, and every sema manifest is byte-identical.

**Files.** `crates/sema/src/assembly_env.rs`, `crates/sema/src/assembly_env/type_index.rs`

**Deletes.**

- `invalidate_attribute_aliases`, `invalidate_fold_surfaces`, `invalidate_bare_value_index`
- the per-field resets in `mark_referenced_assemblies_incomplete` and `mark_namespace_dropped_type`
- the separate `implicit_seed` reset in `with_fresh_names_and_types` (use `Memos::default()`)

**Suites.** borzoi-sema

## 2. The runtime constructor takes the four facts, and the LSP passes them

Stage 9-constructor-takes-the-facts of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size L; no change in behaviour: manifests stay byte-identical.

**Claim.** Leaving out any of the four facts where the LSP builds a project's env doesn't compile.
- `AssemblyProjectionInput` gains `dropped_type_namespaces` and `unreadable_attribute_namespaces`, and its `auto_opens` becomes `Verdict<Vec<String>, AutoOpensUnread>`.
- `from_assemblies_with_projection_knowability` becomes `from_projections(Vec<AssemblyProjectionInput>, ReferenceCoverage)`. `ReferenceCoverage` is `Every` or `SomeUnread`, with no `Default`; `SomeUnread` sets both the identity and the extension fact.
- In the LSP, split `build_env_from_dll_paths` into a step that projects the DLLs (inputs, kept list, whether any DLL's identity is unknown) and one constructor call. `build_env` works out the `ReferenceShortfall` first and derives the coverage from it, so the two agree by construction.
- The public `build_env_from_dll_paths` takes a `ReferenceCoverage` too, and still answers `SomeUnread` if a DLL it was given can't be read.

Apply the facts last in the constructor, in today's order, so interning order doesn't move. Not covered: an input with no types and no manifest identity still sets the identity fact alone, as now. Only tests build one, since the LSP always has the identity.

**First test.** Property test in assembly_env.rs, pure Rust, while the marks still exist as the reference: for generated inputs and gaps, `from_projections` given the facts equals the same inputs without them followed by today's marks. Compare the identity flag, the extension flag, the dropped set and its prefixes, the unreadable-attribute set, and whether the existence set is unknowable. It doesn't compile today, because the constructor has nowhere to put the facts. Keep `each_decline_site_names_its_cause_and_its_env_is_incomplete` and its neighbours in semantic.rs passing with only call-signature edits.

**Done when.** No `mark_` call is left in crates/lsp/src/semantic.rs. The property passes. `a_declined_resolution_is_incomplete_for_its_cause` and `a_native_pe_in_reference_position_leaves_the_identity_set_complete` pass. No manifest moves.

**Files.** `crates/sema/src/assembly_env.rs`, `crates/sema/src/lib.rs`, `crates/sema/src/infer/extension_scope.rs`, `crates/sema/tests/all/resolve_assembly.rs`, `crates/lsp/src/semantic.rs (`ReferencedAssemblyProjection`: one `Option<Vec<String>>` for auto-opens instead of a list and a flag; `manifest_identity` no longer optional; `build_env`; `build_env_from_dll_paths`; `enumerate_view_catching`; the unit tests that call them)`, `crates/lsp/src/semantic/commit_marker_tests.rs`, `crates/lsp/tests/all/common/mod.rs (`doc_key_env_of`)`, `crates/lsp/tests/all/common/inheritdoc_diff.rs`, `crates/lsp/tests/all/alias_resolve_through_diff.rs`, `crates/lsp/tests/all/assembly_cache_project_e2e.rs`, `crates/lsp/tests/all/env_read_set_soundness.rs`

**Deletes.**

- all six `mark_*` calls in crates/lsp/src/semantic.rs
- the `mark` flag and the comment in `build_env` explaining why two marks go together
- `auto_opens_unreadable`

**Suites.** borzoi-sema, borzoi, borzoi-corpus-diff

## 3. Delete the four marks

Stage 10-delete-the-marks of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size M; deletes code.

**Claim.** `AssemblyEnv` has no public method taking `&mut self`, so an env can't change once built. The constructors record gaps through one private function, before any question is asked. `test_support::missing::lacking` calls the same function on a clone whose memos have been dropped whole. If stage 6 is in, its `single_file_env()` moves from the two marks to `from_projections(Vec::new(), ReferenceCoverage::SomeUnread)`.

**First test.** Unit test in assembly_env.rs, pure Rust: parse the file with `syn` (already a dev-dependency) and assert that no `pub fn` in an `impl AssemblyEnv` block takes `&mut self`. Today it fails, naming the four marks. There is no external reference.

**Done when.** `rg 'mark_(referenced|extension|namespace)' crates docs` finds nothing, the test passes, and no manifest moves. #1782's first condition holds.

**Files.** `crates/sema/src/assembly_env.rs`, `crates/sema/src/assembly_env/type_index.rs`, `crates/sema/src/test_support/missing.rs`, `crates/lsp/src/handlers/mod.rs (`single_file_env`, if stage 6 is in)`, `crates/lsp/src/semantic.rs (three field docs name the marks)`, `docs/sema-interning-plan.md (Stage 2 and the seed paragraph name the marks)`, `crates/sema/AGENTS.md (one sentence: an env is told what it lacks when it is built)`

**Deletes.**

- `mark_referenced_assemblies_incomplete`, `mark_extension_surface_unknowable`, `mark_namespace_dropped_type`, `mark_namespace_unreadable_attribute`
- `TypeIndex::reset_fold_memos`, if `lacking` can use `rekey` onto the same table instead
- the `FoldMark` half of `namespace_fold_surface_memo_agrees_with_the_scan` (keep memo equals scan; draw the gaps as constructor inputs)
- the mark-after-a-first-query halves of `attribute_aliases_are_untrusted_once_an_abbreviation_may_be_unread`, `primitive_binds_only_into_the_one_unreferencing_object_definer` and `resolve_abbreviation_target_declines_when_a_dll_was_skipped` (build two envs instead)
- the marks in `the_splits_by_id_are_the_splits_of_the_spelled_path`: intern the decoys first, then call `lacking`, whose clone shares the name table, so the decoys keep the earlier ids
- stage 9's equivalence property, whose reference is gone

**Suites.** borzoi-sema, borzoi

## 4. A cached projection has no defaults that claim completeness

Stage 13-cache-entry-has-no-defaults of the plan for issue [1782](https://github.com/WoofWare/borzoi/issues/1782). Size S; deletes code.

**Claim.** No field of `ReferencedAssemblyProjection` has `#[serde(default)]`. The attributes should do nothing today: entries are postcard, which has no field names, so a short entry is an error and not a default, and the entry tag already changes with the binary. Their comments say an old entry reads as `false` or empty, which is the claim #1782 removes.

**First test.** Unit test in semantic.rs, pure Rust: encode a projection with postcard, cut it at every length, and assert that no cut decodes. I expect it to pass before the deletion too, which is the evidence that the attributes are dead. If a cut does decode today, that is a live bug: stop, and record it in the commit message.

**Done when.** `rg 'serde\(default' crates/lsp/src/semantic.rs` finds nothing, and the test and the assembly cache tests pass.

**Files.** `crates/lsp/src/semantic.rs`

**Deletes.**

- the remaining `#[serde(default)]` attributes on `ReferencedAssemblyProjection`, and the comments that justify them

**Suites.** borzoi
