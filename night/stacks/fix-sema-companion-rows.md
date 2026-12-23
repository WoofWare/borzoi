# Fix what the review found in `sema-companion-rows`

Stack `fix-sema-companion-rows`. Branch: `claude/night/fix-sema-companion-rows`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/sema-companion-rows.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/sema-companion-rows-1xmc98` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/sema-companion-rows-1xmc98
    git switch -c claude/night/fix-sema-companion-rows FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of sema-companion-rows`, so the coordinator knows you have finished.

## 1. A generic class alone below a module, lacking the tail, now hands the path to a lower-priority open; it used to own the path and decline

R2: wrong on contrived input. In `bc4c63c95`, at `crates/sema/src/resolve/assembly.rs:1059`.

**What goes wrong.** The referenced F# assembly has `namespace Low` with `module M = type G() = static member S = 1`. It also has `namespace High` with `module M = type G<'T>() = class end`, followed by `[<AutoOpen>] module Ext = type M.G<'T> with static member S = 2`. The source is `open Low`, `open High`, `let x = M.G.S`.

FCS reads High.M first. It finds the type G<'T>, finds no intrinsic S, then takes the in-scope static extension S, so M is High.M.

Now: the High reading comes back with `owns_path: false`. The tier walk moves on to Low and commits M = Low.M, G = Low.M.G and S = Low.M.G.S, which is a wrong target.

Before this commit: `nested(High.M, "G", 0)` missed and `static_lookup(High.M, "G")` was Uncertain, because `child_type_keeps_module_qualifier` is true for a class, struct, interface or delegate. The High reading owned the path, and G and S were deferred.

The non-generic twin (High.M holding `type G()`) already falls through the same way before and after. The new part is that the generic class case answers where it used to decline.

**Evidence.** assembly.rs:1059 `PairSupply::Absent if module_beside.is_none() => { ... AssemblyPath::Resolved { payload: recs, owns_path: false } }`.

The same function's doc (about line 973) says FCS's search of the type falls back to static extensions in scope, `which the walk does not read, so a type the walk finds lacking the tail is not proof that FCS goes on`. It declines for a non-generic pair on that ground.

resolve_assembly_path_over returns on `owns_path: true` and only holds a partial reading as a fallback, so a later prefix that owns the path wins.

assembly_env.rs: module_qualified_occupied returns true for a public child of the name when `child_type_keeps_module_qualifier` (every kind but Record and Union), so static_lookup gave Uncertain, and the old walk's Uncertain arm kept `owns_path = true`.

FCS: NameResolution.fs ResolveLongIdentInTypePrim tries ExtensionPropInfosOfTypeInScope and ExtensionMethInfosOfTypeInScope before giving up.

The value path passes `|_| ShadowVeto::None`, and the only augmentation check (`path_is_augmentation_head_shadowed`) is in project_shadow_cause, so a referenced assembly's extension is not seen. I read this through; I did not run it.

**Suggested fix.** In the `module_beside.is_none()` arm, return `Self::owned_deferral(segments)`. If the old fall-through for a record or union should stay, do this for every kind except Record and Union. Then drop the doc sentence that calls a generic type alone a partial reading.

**Second reader.** I looked for a guard and found none.

Before the commit, `nested(High.M,"G",0)` missed the generic class. `static_lookup(High.M,"G")` went through `module_qualified_occupied` and `child_type_keeps_module_qualifier` and gave Uncertain for a class. That arm kept `owns_path = true`, so the High reading won and G and S were deferred.

Now `companion_pair` returns `[G<'T>]` because `generic_only` is true. The walk of the type finds no S: there is no static, `qualified_path_occupied` is false, and the base is Object. The `module_beside.is_none()` arm then returns `owns_path: false`. `resolve_assembly_path_over` holds that as a fallback and goes on to Low. There M.G is a plain non-generic type with one static S, so it owns the path and is committed.

The value path passes `|_| ShadowVeto::None`. Opening a namespace whose AutoOpen module holds only an extension leaves no fold residue, so no opacity is raised. `path_is_augmentation_head_shadowed` covers project source only.

In FCS, `ResolveLongIdentInTypePrim` tries `ExtensionPropInfosOfTypeInScope` before failing, so High.M.G with the extension S wins. The function's own doc says a type lacking the tail is not proof that FCS goes on.

This turns a correct decline into a wrong target, and the commit's 'Left out' list does not mention it. The non-generic twin was already wrong, which does not excuse the new case. I read this and did not run it; an FCS-graded fixture of the shape would confirm it.

## 2. Through a written namespace, the type pick ignores a second type of the name whose reading was only partial

R2: wrong on contrived input. In `bc4c63c95`, at `crates/sema/src/resolve/assembly.rs:294`.

**What goes wrong.** The referenced F# assembly has, in `namespace N`: `type H = C | D`, `type H<'T>() = static member C = "s"` and `module H = let C = "m"`. The source is `let x = N.H.C.ToString()`.

FCS sorts the types of the name by arity and searches the non-generic H first. It finds union case C and binds N.H.C to that case.

Now: the non-generic H reads as partial, because a nullary case that isn't the last segment is not read. The owners are therefore [module H, H<'T>]. `rest` is the single H<'T>, it supplies the path, and we commit H = H<'T> and its static member C.

Before this commit the same two owners at a position past the written head gave None, so the path was ContestedRooting and declined.

**Evidence.** unopposed_owner matches `rest` against `[only] if !is_authoritative_module(only.handle) && self.payload_supplies(...)`. `rest` holds owners only: rooting_at puts an `owns_path: false` candidate in `reading.partial` and drops its handle, so the other type is invisible here.

descend_value_path calls union_case_tail only when `i + 1 == n`. The nullary case's static property is removed from a union's members (fsharp_pickle_merge.rs retain_published_union_properties), so static_lookup(H, "C") is Absent and the reading is partial.

FCS: CheckForTypeLegitimacyAndMultipleGenericTypeAmbiguities does `List.sortBy ... tcref.Typars.Length`. ResolveLongIdentInTyconRefs then takes the first success, and ResolveLongIdentInTypePrim tries TryFindUnionCaseOfType first.

Below a module the same commit refuses this shape (pair_is_choosable requires `types <= 1`). The commit message says `Anything unprovable declines: two types or two modules of the name`. I read this through; I did not run it.

**Suggested fix.** Take the type only when the rooting candidates at that position are exactly one module and one type, for example by applying pair_is_choosable to the position's candidates rather than to its owners. Otherwise return None as before.

**Second reader.** Traced for `N.H.C.ToString()`. The candidates at position 1 are module H, H and H<'T>, all in one DLL.

- Module H owns the path through its value C.
- The non-generic union H does not. `union_case_tail` is asked only when `i + 1 == n`, and C is not the last segment. The nullary case has no nested carrier, and its static property is dropped by `retain_published_union_properties`. `static_lookup` is therefore Absent, and `rooting_at` keeps the reading only as `partial`, with no handle.
- H<'T> owns the path through its static member C.

So `owners` is [module H, H<'T>] at position 1, which is not `base`. `rest` is `[only]`, `payload_supplies` is true at C, and H<'T> with its C is committed. `namespace_reads_ahead_of_type` does not step in, because no union in N has a case named H.

FCS sorts the types by arity, searches H first, and `TryFindUnionCaseOfType` succeeds, so it binds the case.

Before the commit `unopposed_owner` needed `first.position == base`, so this returned None and declined as ContestedRooting. The commit introduces the wrong target, against its own statement that two types of the name decline. I read this and did not run it; an FCS-graded row of this shape would confirm it.

## 3. Two comments still say a module over its companion types is the only contested shape that commits

R4: tidiness. In `bc4c63c95`, at `crates/sema/src/resolve/assembly.rs:178`.

**What goes wrong.** For `N.H.t`, with `t` on both the type H and the module H, the code now commits the type's member (test a_qualified_pair_both_supplying_takes_the_type). A reader of assembly_path_records is told that the one contested shape that commits is the one where F# binds the module, and that everything else defers.

**Evidence.** Line 178: `The one contested shape that still commits is the fsi-measured tie-break it was measured for: a module and its **own companion types** ... where F# binds the module`.

Line 251, in unopposed_owner's doc: `Several commit only in the measured tie-break: an **authoritative module** ahead of owners ... Anything else ... is a choice we cannot make the way FCS makes it, so it defers.`

The new `[only]` arm at line 294 commits the type instead when `first.position != base`.

**Suggested fix.** In both comments, say that two contested shapes commit: the module at the written head, and its single companion type through a written namespace qualifier.

**Second reader.** The comment in `assembly_path_records` (line 178) says 'The one contested shape that still commits' is a module and its own companion types, 'where F# binds the module'. That is now false: the `[only]` arm of `unopposed_owner` commits the companion type through a written namespace qualifier, and the test `a_qualified_pair_both_supplying_takes_the_type` pins it.

The second place is weaker. The doc of `unopposed_owner` still says 'Several commit only in the measured tie-break: an authoritative module...', and that 'Anything else' defers. Its next paragraph does describe the qualified-head exception, so the doc contradicts itself rather than hiding the behaviour. The first comment alone is enough for the finding to stand. It is a comment fix only.

## 4. `is_terminal_only` says its shapes exist only for the terminal position, but the corpus now plants `Ctor` below the head

R4: tidiness. In `6c2ce9e1b`, at `crates/sema/tests/all/common/companion_corpus.rs:255`.

**What goes wrong.** `TypeShape::Ctor.is_terminal_only()` returns true, yet `valid()` now accepts Ctor cells in ModuleExpr, QualifiedType and ModuleType, such as CB0iMCMX, the issue's own shape. The name and doc are false for that shape, and `valid()` needs a `below_head_class` exception to get past them.

**Evidence.** The doc at line 255 reads `Whether this shape exists only for [`Position::Terminal`]`, over a match that includes `TypeShape::Ctor`.

The same commit adds to Ctor's own doc: `Also planted below the head, beside a module that holds the leaf.`

It also adds `if !below_head_class && self.shape.is_terminal_only() != (self.position == Position::Terminal)` in `valid()`.

**Suggested fix.** Reword the doc to say these shapes hold no leaf and are planted at the terminal position, with Ctor also planted below the head. Rename the function to match, for example `holds_no_leaf`.

**Second reader.** The doc on `is_terminal_only` still reads 'Whether this shape exists only for `Position::Terminal`', and the match still includes `TypeShape::Ctor`. The same commit plants Ctor below the head and says so in Ctor's own doc. It also has to add the `below_head_class` exception in `valid()` to get past `is_terminal_only`. The name and doc are therefore false for Ctor. No generated cell is wrong because of it, so this is only a naming and comment fix.

## 5. The message sends the reader to the branch head for test results, but this commit is the branch head and gives none

R4: tidiness. In `bc4c63c95`, at `commit message of bc4c63c95, the `Ran:` paragraph`.

**What goes wrong.** Someone checking whether the final code passed looks for the borzoi-sema suite and borzoi-corpus-diff results. The message says the full borzoi-sema run came before the union-case check was added, and that the later full run and the corpus-diff run are on or at `the branch head`. That head is this commit, so no result for the final code is recorded. The ticket lists both suites as required.

**Evidence.** The message says `after it only the two groups above were rerun, and the whole suite on the branch head. cargo test -p borzoi-corpus-diff: see the branch head.`

`git log` shows bc4c63c95 as HEAD, and refs/night/sema-companion-rows and refs/night/sema-companion-rows-1xmc98 both point to it. The messages of 06e7a7503 and 6c2ce9e1b also defer their full run to the branch head.

**Suggested fix.** Run both suites on the final commit and state the results in the message, or say plainly that they were not run on it.

**Second reader.** `git log` and the refs show bc4c63c95 is the branch head: `refs/night/sema-companion-rows` and its suffixed twin both point to it, and I found no later commit or git note.

Its message says the full borzoi-sema run came before the union-case check was added. It then sends the reader to 'the branch head' for the later full run and for borzoi-corpus-diff, which is this same message, and no result is given there. The two earlier commits also defer to the branch head.

The brief asks for the groups run and their results, and for a plain statement if something wasn't run. The ticket lists both suites. The results may exist in the author's session, but the commit does not record them. This is a defect in the message, not evidence that the code fails.

