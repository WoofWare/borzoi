# Fix what the review found in `sema-comparator-modules`

Stack `fix-sema-comparator-modules`. Branch: `claude/night/fix-sema-comparator-modules`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-comparator-modules.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-comparator-modules` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-comparator-modules
    git switch -c claude/night/fix-sema-comparator-modules FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-comparator-modules`, so the coordinator knows you have finished.

## 1. In resolve_real_project_diff a count mismatch becomes a tolerated gap, so the new count check can't fail the test

R3: a test checks less than it claims. In `4a99afdca`, at `crates/lsp/tests/all/resolve_real_project_diff.rs:593`.

**What goes wrong.** Assembly Lib, namespace Demo. Module `M` nests a module `Nested` with value `f`, and beside `M` is a module whose single name is `M.Nested`, also with value `f`. This is the pair in the commit's own test `a_dotted_module_name_agrees_only_with_its_own_records`. FCS records `Demo.M.Nested.f` with declaring path [M, Nested], and we wrongly answer `f` of the dotted module. Sort and leaf agree. `enclosing_identifiers_agree` is false (3 against 2), so both match arms are skipped, and `certified()` is None. Then `nested_rendering_gap` compares our namespace-less `M.Nested.f` with `Demo.M.Nested.f`, finds a proper tail, and adds one to `tally.gaps`. The test asserts only on divergences and alt-binders, so it passes on the wrong answer. It should be a divergence, as it is in corpus-diff. The input is contrived: F# itself rejects a dotted module name (CheckNamespaceModuleOrTypeName), so it needs a non-F# or hand-built assembly.

**Evidence.** Lines 573-595: `let rendered = enclosing_identifiers_agree(..)` is only ANDed into the two match arms. The next arm is `else if &ours.assembly == asm && nested_rendering_gap(&ours, full) { tally.gaps += 1; }`. nested_rendering_gap (line 259) returns true for any proper whole-segment tail. Whenever the count check refuses a rendering that would otherwise have matched, and our answer has a namespace or an enclosing entity, our unqualified name is such a tail. The final assert (line 652) reads only `divergences` and `alt_binders`. The commit message says `resolve_real_project_diff` applies both checks, and the comment at lines 560-563 says a rendered name must also sit under as many identifiers as ours.

**Suggested fix.** Require `rendered` in the gap arm (`&& rendered && nested_rendering_gap(..)`), so a count mismatch falls through to the divergence arm. Otherwise drop the count check here and narrow the comment and message to say this test applies only the leaf check.

**Second reader.** I traced it and found no guard that stops it. Our answer is `f` of the dotted module; FCS's record has path [M, Nested].
- `kind_admits` passes (both are module values) and `identifiers_agree` passes (`f` = `f`).
- `enclosing_identifiers_agree` compares 3 with 2, so `rendered` is false.
- `certified_expected` is None, because `chain_position` has position 1 against a chain of length 1.
- Both match arms are skipped. `nested_rendering_gap` then finds `M.Nested.f` a proper tail of `Demo.M.Nested.f` and adds a gap.
- The final asserts never read `gaps`, so the test passes.
The reverse pair (we answer the nested `f`, FCS names the dotted one) also becomes a gap, through the tail `Nested.f`. This contradicts the comment at 558-563 and the message's claim that this test 'applies both checks'. The message says a leaf mismatch is now a divergence, but not that a count mismatch is still tolerated.
Two limits. The title is slightly too broad: with a global-namespace, top-level answer the tail isn't proper, so it does diverge. F# also rejects dotted module names (CheckNamespaceModuleOrTypeName), so only a non-F# or hand-built assembly reaches this. Before the commit the case counted as a match, so it isn't a regression. It is a weak check, not a product fault.

## 2. The claim covers nested sibling modules, but no test reaches a positive result in the nested arm of rendering_is_shared

R3: a test checks less than it claims. In `6d81da1b9`, at `crates/sema/src/test_support.rs:706`.

**What goes wrong.** Replace `Some(parent) => env.children(chain[parent]).to_vec()` with `Some(_) => Vec::new()`. Every unit test in the commit still passes. But with `module Outer` holding a suffixed `Dup` (exception `E`) and a suffixed `DupModule` (class `E`), the answer `Outer.DupModule.E` would again agree with FCS's record of the exception `Outer.Dup.E`. That is the wrong acceptance the commit says it removes at top level or nested.

**Evidence.** The claim reads: `The domain is a suffixed Dup beside a suffixed DupModule, at top level or nested.` The only fixture with such siblings is `dup_module_env` (crates/corpus-diff/src/lib.rs:7160-7194), which passes both modules to `AssemblyEnv::from_entities` as roots, so only the `None =>` arm over `top_level_handles` can answer true. The other new env, `plain_env`, has one top-level module. A search for `ModuleModule` across crates finds no other fixture of this shape for the comparator.

**Suggested fix.** Run the two one-sort pairs a second time with `dup` and `dup_module` as `nested_types` of a plain module, adding that module to the records' names and paths. Otherwise narrow the claim to top level and delete the nested arm.

**Second reader.** `dup_module_env` passes `Dup` and `DupModule` to `from_entities` as roots. Every enclosing module in the new tests is therefore at chain position 0 and takes the `None` arm. At position 1 the chain holds only classes (`E`, `R`, `Inner`, `U` under `DupModule`), which return early at `!env.is_module(module)`. `plain_env` also has a single top-level module. A search for `ModuleModule` outside corpus-diff finds only the doc comment and an unrelated cst name list, and this branch has no module_suffix_name_grid. Making the `Some(parent)` arm return an empty list would therefore fail none of the commit's tests, although the claim says 'at top level or nested'. The production code for the nested arm reads correctly, so this is only a missing test. Running the mutation would confirm it.

## 3. rendering_is_shared's comment says only a module's two names differ, which is false for types with a CompiledName

R4: tidiness. In `6d81da1b9`, at `crates/sema/src/test_support.rs:673`.

**What goes wrong.** `[<CompiledName("Shapes")>] type Impl` beside a suffixed `module Shapes` (compiled `ShapesModule`) that holds a class `C`. `Impl` has metadata_name `Shapes` and source name `Impl`, so the predicate returns true and `C` is refused against its own record. FCS spells types by their source names, so nothing here shares a rendering. The effect is only an extra refusal, but the comment tells a reader the case can't occur.

**Evidence.** The doc says `Only a module's two names differ, so the sibling is a module.` The code at lines 714-717 tests only `metadata_name == logical && entity_leaf != logical`, with no `is_module(sibling)`. `entity_source_name` (crates/assembly/src/fsharp_pickle_merge.rs:571-581) gives a type with `[<CompiledName("Foo")>] type Bar` the source name `Bar`, and its test `entity_source_name_cases` pins that. corpus-diff's own test `a_compiled_name_still_names_the_entity_we_resolved` also uses a renamed type.

**Suggested fix.** Delete that sentence, or make it true by adding `env.is_module(sibling)` to the closure.

**Second reader.** The doc says 'Only a module's two names differ, so the sibling is a module.' The closure tests only `metadata_name == logical && entity_leaf != logical`, with no `is_module(sibling)`. `entity_leaf` reads `source_name`, and `entity_source_name` sets that for a non-module too: `[<CompiledName("Foo")>] type Bar` has CLR name `Foo` and source name `Bar`. So a renamed type can satisfy the predicate, and the sentence is false. The commit message mentions a CompiledName on a module, not on a type. The only effect is an extra refusal in the comparator, so R4 is right.

## 4. logical_full_name's doc says a constructor's name is returned unchanged, but the function this commit rewrote gives `Demo..ctor`

R4: tidiness. In `4a99afdca`, at `crates/sema/src/test_support.rs:215`.

**What goes wrong.** `logical_full_name("Demo.Holder", "Holder", Some(".ctor"))`: the logical name differs from the display name, and `Demo.Holder` ends in `Holder` after a dot, so the result is `Demo..ctor`. The doc says it stays `Demo.Holder`. A reader who trusts the doc would expect constructor records to agree by their rendered name, when an ordinary constructor can only agree through the structural route.

**Evidence.** Lines 215-217: `a constructor's full name is its type's, which does not end in its display name, so it is returned unchanged`. `logical_head` (lines 238-246) strips the display suffix and keeps the head when it ends in `.`. The commit message states the opposite of the doc: `.ctor`, which `logical_leaf` (like `logical_full_name`, giving `Demo..ctor`) swaps in. The constructor exemption in `identifiers_agree` exists because of that behaviour.

**Suggested fix.** Correct the sentence: a constructor whose full name ends in its display name gets `.ctor` swapped in, so its rendered name matches nothing and only the structural route accepts it.

**Second reader.** `logical_head("Demo.Holder", "Holder", Some(".ctor"))` strips `Holder`, leaves `Demo.`, and returns a swap, so `logical_full_name` gives `Demo..ctor`. The doc says a constructor's name 'does not end in its display name, so it is returned unchanged'. That is true only for a use through an abbreviation, such as the unit test's `ResizeArray`. The repo's FCS-backed manifest alias_resolve_through_diff.txt records names such as `SemaAliasTarget:AtTarget..ctor`, and `handler_diff.rs` strips a `..ctor` suffix for this reason. The commit's own message also says the function gives `Demo..ctor`. The sentence is older than this commit (blame: b291d6b40). The commit rewrote the function body beneath it, relied on the opposite behaviour, and left the doc wrong. It is a comment error only.

