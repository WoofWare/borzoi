# Fix what the review found in `lsp-served-build`

Stack `fix-lsp-served-build`. Branch: `claude/night/fix-lsp-served-build`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-served-build.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-served-build` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-served-build
    git switch -c claude/night/fix-lsp-served-build FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-served-build`, so the coordinator knows you have finished.

## 1. Under an empty caller `TargetFramework` global, the intersection never evaluates the first declared TFM, so a cycle that TFM does not take is still reported

R2: wrong on contrived input. In `51ba4e2e9`, at `crates/lsp/src/workspace.rs:3452`.

**What goes wrong.** Build a workspace with `Workspace::with_env_and_extra_build_properties(env, {"TargetFramework": ""})`. The server never sets this global. It is reachable through the public harness constructor, and existing tests already run graph walks with it.

A has `<TargetFrameworks>net8.0</TargetFrameworks>` and an unconditional reference to B. B has `<TargetFrameworks>net8.0;net9.0</TargetFrameworks>` and references A with `Condition="'$(TargetFramework)' != 'net8.0'"`.

Call `project_graph(A)`, then `graph_diagnostics`. B's `outer` evaluation is the outer dispatch pass, where TargetFramework is '', and it has the edge to A. The loop skips the first declared TFM and evaluates only net9.0, which also has the edge. The edge survives and the cycle A → B → A is reported.

B's net8.0 build has no such edge. A (net8.0) selects that build, so no build takes the cycle (inferred from the nearest-framework protocol, not run). By the commit's claim ("only edges each node takes under every TFM it declares"), nothing should be reported.

**Evidence.** - The comment at workspace.rs:3406 says "`outer` is the first-declared inner pass; re-evaluate under each remaining declared TFM", and line 3452 is `for tfm in declared.iter().skip(1)`.
- With an empty global, `tfm_choice` returns `CallerOwned(None)`. `pass1_is_the_build()` is then true and `reseed()` is None, so `outer` is pass 1 with TargetFramework empty, served as `Inner { chosen_tfm: None }`, and its edges are kept.
- `caller_owns_target_framework` requires a non-empty value, so the caller-owned return is not taken and control reaches the intersection.
- `served_region_follows_the_served_tfm` in fsproj_diagnostics.rs shows that a `!= 'net8.0'` gate fires in the outer build and not in the net8.0 one.
- `empty_target_framework_global_does_not_own_the_tfm_choice` misses this, because its gated edge is `== 'net10.0'`, which the outer pass lacks too.
- The compile closure had the same gap before this commit. The commit now relies on it for the diagnostics walk and states the claim without the exception.

**Suggested fix.** Skip the first declared TFM only when `outer` ran under it, e.g. `declared.iter().skip(usize::from(outer.chosen_tfm.is_some()))`. Alternatively, state in the comment and the claim that an empty `TargetFramework` global is excluded.

**Second reader.** I traced it and found no guard that stops it.

How B is evaluated with `TargetFramework` = "":
- `tfm_choice` returns `CallerOwned(None)`. `reseed()` is None and `pass1_is_the_build()` is true, so `served_build` gives `Inner { chosen_tfm: None }`. `outer` is therefore the pass with an empty TargetFramework, not net8.0.
- In `resolve_node_uncached`, `not_an_inner_build` is false. `caller_owns_target_framework` requires a non-empty value. `tfm_untrusted`, the body TFM and `plural_untrusted` are all false or none, and two TFMs are declared.
- Control reaches the intersection. `declared.iter().skip(1)` evaluates only net9.0, so net8.0 is never evaluated.

`'$(TargetFramework)' != 'net8.0'` is true in both evaluated passes, so the edge to A survives. A declares one TFM and keeps its unconditional edge to B. `graph_diagnostics` uses plain reachability, so it reports the cycle.

The commit claims only "edges each node takes under every TFM it declares, or under its one TFM where that is pinned". B's net8.0 edge set was never consulted. An empty global does not count as pinned: the doc on `caller_owns_target_framework` says it "does not count as ownership". The comment "`outer` is the first-declared inner pass" is also false here.

Limits on severity:
- Only the harness constructor `with_env_and_extra_build_properties` reaches this. `Workspace::new` passes no globals.
- The declared-structure walk served the same outer edges before, so this is an overstated claim and not a regression.

The repo does treat this global as in domain: `under_an_empty_target_framework_global_no_cell_is_wrong` and two graph-walk tests use it. No ruling excludes it. That MSBuild takes no such cycle is inferred from the nearest-framework protocol. A run of MSBuild would confirm it.

## 2. The "unreadable plural" witness never defines `Tfms`, so MSBuild's only build of it does have the reference the test says no build has

R3: a test checks less than it claims. In `ffd083246`, at `crates/lsp/tests/all/served_reference_grid.rs:217`.

**What goes wrong.** Row 1 of `a_discarded_inner_build_reports_no_missing_project` is a project whose only property is `<TargetFrameworks>$(Tfms.Substring(0))</TargetFrameworks>`. Its reference to `../Missing/Missing.fsproj` is gated on `'$(TargetFramework)' == ''`.

`Tfms` is never defined, so MSBuild evaluates the function on an empty string and `TargetFrameworks` is empty. The project is then not multi-targeted. It has one build, with TargetFramework empty, and that build has the reference. The old "referenced project does not exist" warning was therefore right for this input, and the new silence is a decline.

The test doc says the empty TargetFramework is one "which only the outer dispatch build reads, so no build has it". The commit message says "so a wrong answer before". Neither holds for this witness, so the row does not show the wrong answer it is presented as showing.

**Evidence.** - The row's text is `<Project>\n  <PropertyGroup>\n    <TargetFrameworks>$(Tfms.Substring(0))</TargetFrameworks>\n  </PropertyGroup>\n  {gated}\n</Project>`, with no `<Tfms>`.
- The unit test it mirrors, `an_unknown_plural_serves_no_outer_build_facts` (workspace.rs:4770), does define `<Tfms>net8.0;net10.0</Tfms>`.
- The repo's own model is that a function on an undefined property operates on the empty string (`undefined_receiver_reports_and_operates_on_empty` in crates/msbuild/src/properties/expr.rs). The doc on `an_untrusted_singular_serves_no_outer_build_facts` says MSBuild evaluates `$(Blank.Substring(0))` to empty.
- I read this from the code and did not run MSBuild.

**Suggested fix.** Add `<Tfms>net8.0;net10.0</Tfms>` before the plural in that row. MSBuild then has two inner builds, neither with the reference, and both the comment and the message become true.

**Second reader.** The row's project text has only `<TargetFrameworks>$(Tfms.Substring(0))</TargetFrameworks>` and the gated reference. `Tfms` is not defined in the text, in the row's globals (`&[]`), or in any other file `World::new` writes.

MSBuild runs a property function on an undefined property against the empty string. The repo's own tests model this in `undefined_receiver_reports_and_operates_on_empty`, and the doc on `an_untrusted_singular_serves_no_outer_build_facts` says `$(Blank.Substring(0))` evaluates to empty. So `TargetFrameworks` is empty and there are no inner builds. The only build has an empty TargetFramework, and it has the reference.

That contradicts the test doc ("which only the outer dispatch build reads, so no build has it") and the commit message ("so a wrong answer before"). For this witness the old warning was right and the new silence is a decline.

The product behaviour is sound, and the row still checks that `InnerBuildDiscarded` suppresses the report. It does not show the wrong answer it claims to. The unit test it mirrors does define `<Tfms>net8.0;net10.0</Tfms>`. I read this from the code; evaluating the witness in MSBuild would confirm that the plural is empty.

## 3. The no-false-alarm property now runs on one constant project with no recorded causes

R3: a test checks less than it claims. In `3d5181d8c`, at `crates/lsp/src/project_deferral/tests.rs:477`.

**What goes wrong.** `recorded_causes_without_a_raised_flag_stay_quiet` takes `arb in arb_project()` but reads only `arb.0`, which the generator now always sets to `certain_project()`. The generated causes live in `arb.4`, which the test ignores. Every case is therefore the same project with empty cause lists. Mutation it misses: make `deferrals` push a ProjectFold deferral whenever `parsed.compile_condition_uncertainties` is non-empty, even with every verdict `Certain`. The parent's version failed on that, because it kept random causes on `parsed` with the flag cleared. This version passes. The raw fields are still `pub` in this branch, so such a read compiles.

**Evidence.** tests.rs:477-481: `let parsed = arb.0; prop_assert!(deferrals(evaluated(&parsed), FoldOutcome::Unknown).is_empty()); prop_assert!(message_for(&parsed).is_none());`. tests.rs:343 in `arb_project`: `let parsed = certain_project();`, returned unmodified, with the causes in the fifth tuple element. tests.rs:580 `a_fully_certain_project_says_nothing` already asserts the same thing on the same value. The commit message admits it "guards nothing a raw read could break", but the test's name and its doc comment ("SDK-tolerated causes are recorded without declining anything") still claim it does.

**Suggested fix.** Delete the property, since `a_fully_certain_project_says_nothing` covers what is left. Alternatively, write the generated causes onto `parsed`'s two public cause lists with `items_uncertain` false, as the parent did, until the fields become private.

**Second reader.** Confirmed. `arb_project()` now returns an unmodified `certain_project()` as `arb.0` and puts the generated causes in `arb.4`. `recorded_causes_without_a_raised_flag_stay_quiet` reads only `arb.0`, through `evaluated(&parsed)` with `Served::default()`, so every case is the same project with no recorded causes. The parent kept random `compile_item_uncertainties` and `compile_condition_uncertainties` on `parsed` and only cleared `items_uncertain`. `ProjectEvaluation::Evaluated` still carries `parsed`, `compile_condition_uncertainties` is still `pub`, and clippy.toml bans only methods, not fields, so the described mutation compiles and this test would pass it. The commit message admits the test guards nothing a raw read could break. The test's name and doc comment still claim the property, and `a_fully_certain_project_says_nothing` already covers what is left.

## 4. `resolve_node_uncached`'s doc still says `purpose` decides what an unpinned multi-targeted node serves

R4: tidiness. In `51ba4e2e9`, at `crates/lsp/src/workspace.rs:3183`.

**What goes wrong.** Case 4 of the function's precedence list reads: "else the TFM is genuinely unknown for a multi-targeted node, and `purpose` decides (see [`GraphWalkPurpose`])". The commit removed the `match purpose` that this described. Both purposes now run the same intersection over every declared TFM. A reader of the doc would conclude that the two walks still differ here.

**Evidence.** - Lines 3183-3184 are unchanged by the diff.
- The body from line 3406 begins "Either walk: ..." and has no branch on `purpose` for which TFMs are evaluated or which edges survive. `purpose` only reaches `edges_of` and the `references_incomplete` gate.
- The commit did update the docs on `GraphWalkPurpose::DeclaredStructure` and `project_graph_with_producer_tfms`.

**Suggested fix.** Reword case 4 to say that the TFM is unknown for a multi-targeted node, so only the edges present under every declared TFM are kept, in either walk.

**Second reader.** Case 4 of the precedence list on `resolve_node_uncached` still says the TFM is unknown "and `purpose` decides (see [`GraphWalkPurpose`])". The list says which TFM a node's edges are read under. The commit deleted the `match purpose` that made that choice, and both purposes now run the same loop over the declared TFMs.

In that path `purpose` now affects only the edge kinds in `edges_of` and whether `references_incomplete` is recorded. Neither is what case 4 describes. The `GraphWalkPurpose` doc it links to was updated and says both walks keep only edges present under every declared TFM, so the two docs disagree. This is a stale comment only, with no effect on behaviour.

## 5. A buffer test's doc still says the buffer has no TFM-derived output to withhold and never consults `reseed_outcome`

R4: tidiness. In `ffd083246`, at `crates/lsp/src/fsproj_diagnostics.rs:1576`.

**What goes wrong.** The doc on `a_caller_seeded_unreadable_opt_out_keeps_both_surfaces_together` says "the buffer's early return never consults `reseed_outcome` while the workspace does". It also says "What the workspace does additionally is withhold *TFM-derived* outputs, which the buffer has none of".

After these commits both statements are false for exactly the input the test pins, a caller `TargetFramework` global beside an unreadable `TreatAsLocalProperty`. `serve_chosen_tfm` always computes `reseed_outcome(&pass1)`, and `served_build` returns `Discarded`. The buffer then withholds its reference list, which is a TFM-derived output.

**Evidence.** - fsproj_diagnostics.rs:356-359 computes `pass1_outcome = tfm_policy::reseed_outcome(&pass1)` unconditionally and passes it to `served_build`.
- `served_build` returns `Discarded { not_an_inner_build: true, .. }` when a global was supplied and pass 1 is `Overridable`.
- fsproj_diagnostics.rs:178 reads the references through `buffer_evaluation(&parsed, &build).kept_references()`, which is None for `InnerBuildDiscarded`.
- Neither commit touches lines 1573-1585.

**Suggested fix.** Delete the "The concern was..." sentence and the "which the buffer has none of" clause. Say only that both surfaces serve pass 1 as discarded, so they describe one evaluation.

**Second reader.** The test's input is a caller `TargetFramework=net8.0` with `TreatAsLocalProperty="$(LocalNames)"`.

- `serve_chosen_tfm` now computes `reseed_outcome(&pass1)` unconditionally, which gives `Overridable` because the entry contains `$(`.
- `served_build` returns `Discarded { not_an_inner_build: true, .. }`, since a global was supplied.
- `buffer_evaluation(...).kept_references()` then holds nothing, so the buffer withholds its reference list.

The doc still says that withholding TFM-derived outputs is what the workspace does "additionally" and "which the buffer has none of". That is now false for this exact input.

The other sentence, that the buffer's early return never consults `reseed_outcome`, described the old `let Some(seed) = choice.reseed() else { return pass1 }`. That early return is gone. The sentence is framed as a past concern, so it is the weaker half, but the mechanism it describes no longer exists.

The test's assertions remain correct. Only the comment is stale.

## 6. The commit message says of the borzoi test run "see below", and nothing follows

R4: tidiness. In `51ba4e2e9`, at `crates/lsp/src/workspace.rs:3406 (commit message of 51ba4e2e9)`.

**What goes wrong.** The message's "Ran:" paragraph ends "cargo test -p borzoi: see below.", and the next lines are the Co-Authored-By and Claude-Session trailers. No result is given and nothing says the suite wasn't run. The brief requires the commit to say "which test groups you ran and their results" and to "say plainly if something wasn't run". A reader cannot tell whether the `borzoi` suite passed on the commit that changes the graph walk. The two earlier commits do give their results.

**Evidence.** `git log -1 --format=%B 51ba4e2e9` ends with "borzoi (clean); cargo test -p borzoi: see below.", then a blank line, then the two trailers. 51ba4e2e9 is the head of the branch, so no later commit supplies the result.

**Suggested fix.** Run `cargo test -p borzoi` on this head and put the counts in the message, or replace "see below" with a statement that the suite was not run.

**Second reader.** I checked the raw message of 51ba4e2e9. It ends "cargo test -p borzoi: see below.", then a blank line, then only the Co-Authored-By and Claude-Session trailers. Nothing earlier in the message gives a result for the suite either.

The commit is the head of the branch, no other local commit mentions #1234, and there are no git notes that would supply the result.

The brief requires "which test groups you ran and their results" and "Say plainly if something wasn't run". The earlier commits on the branch do give counts. This is a defect in the commit message, not in the code.

## 7. The message says no manifest pins message text, but project_load.txt pins the first cause of every deferral

R4: tidiness. In `3d5181d8c`, at `crates/lsp/tests/all/project_load.rs:62`.

**What goes wrong.** The commit accepts that the fold-decline message may lose its Compile-condition lines, on the ground that "No manifest pins message text (corpus-diff's records only the label `load items-uncertain`)". `project_load.txt` records `causes[0]` of each deferral as rendered text, and Compile-condition causes come first in that list. A pinned project whose Compile verdict is `Certain`, whose defines are doubted, and which has a recorded Compile condition would change its row and fail the `project-load` step of the corpus gate. From reading the current rows, none looks like that shape: each one that names a Compile condition also names an unresolvable SDK, which doubts the Compile list. So this is a false claim in the message, not a known red manifest.

**Evidence.** project_load.rs:8-9: "or each capability the server declined with the first cause it gives". Its `verdict` function does `Causes::Recorded(causes) => causes[0].as_str()`. crates/lsp/tests/manifests/project_load.txt:5: "ProjectFold: a Compile item gated on a condition I can't evaluate: ` '$(EnableDefaultItems)' == 'true' `, in an imported file | ProjectReferenceEdges: the SDK ...". tools/ci/project-corpus-gate.sh:42 lists `project-load` as a step. The manifest is already in the branch's base (1ce6430bc). The parent commit's message names this manifest.

**Suggested fix.** Correct the sentence in the commit message: project_load.txt pins the first rendered cause, and it was not rerun. Run `bash tools/ci/project-load.sh` before merging. The same message ends "cargo test ...: running at commit time", so record that result too.

**Second reader.** Confirmed. `verdict` in project_load.rs writes `causes[0]` of each deferral into project_load.txt, and rows there quote rendered Compile-condition text ("a Compile item gated on a condition I can't evaluate: ..."). `deferrals` puts condition causes ahead of the item and define causes, so the message change the commit accepts could move a row's first cause. The manifest came in with 1ce6430bc, an ancestor of this commit. So "No manifest pins message text" is false. The commit does say the corpus gate and its manifests were not run, which softens it but does not correct the stated ground. No row is shown to move, so this is a wrong sentence in the message, not a known failure.

## 8. A comment in the evaluator still says the plural's trust need not be read, citing the skill entry this commit reversed

R4: tidiness. In `ad94dd61f`, at `crates/msbuild/src/evaluator.rs:2629`.

**What goes wrong.** This commit makes the plural's trust decide whether an inner build is seeded, and rewrites entry 11 of the `msbuild-trust-audit` skill to say a doubted plural must not seed one. The comment where the evaluator publishes `target_frameworks` still gives the old rationale and cites entry 11 for it. Someone adding a consumer of `ParsedProject::target_frameworks` would read there that the list is safe without a trust check. That is the mistake this commit fixes.

**Evidence.** evaluator.rs:2629-2631: "The plural is consumed as a declared list whose TFM-invariant intersection trusts no single branch (the `msbuild-trust-audit` skill, entry 11), so its trust is not read here." SKILL.md entry 11 now reads: "a **plural** the walk doubts must not seed an inner build: a write it skipped may replace the list". The commit removed "the TFM-invariant intersection never believes a single branch anyway" from the skill, and its message lists the docs it corrected without this one.

**Suggested fix.** Replace the comment with the current rule: the list is published without its trust, and a consumer asks `property("TargetFrameworks")` before taking an entry (`tfm_policy::plural_untrusted`).

**Second reader.** Confirmed at the branch head. evaluator.rs:2629-2631 still says the plural's "TFM-invariant intersection trusts no single branch (the `msbuild-trust-audit` skill, entry 11), so its trust is not read here". Entry 11, as this commit rewrote it, says a plural the walk doubts must not seed an inner build, and `tfm_choice` now checks `plural_untrusted`. The comment predates the commit (blame: b6734a667), but the commit reversed the entry it cites and did not touch evaluator.rs. The code there is still right, because trust is available through `property("TargetFrameworks")`. Only the rationale and the citation are wrong.

## 9. compile_items() documents walk order, but the list is in compile order

R4: tidiness. In `3d5181d8c`, at `crates/msbuild/src/lib.rs:1525`.

**What goes wrong.** For `<ItemGroup><Compile Include="A.fs" /><CompileBefore Include="B.fs" /></ItemGroup>`, the walk evaluates A.fs and then B.fs. `compile_items()` returns `[B.fs, A.fs]`, because the list is grouped by effective compile category. The doc says it is "in the order the walk evaluated them". The order is what the fold depends on, and this accessor is meant to become the only way to read the list.

**Evidence.** lib.rs:1525-1526: "The Compile items (`Compile`, `CompileBefore` and `CompileAfter`) in the order the walk evaluated them". evaluator.rs:2585-2591 builds `items` as compile_first, explicit_compile_before, compile_before, compile_main, compile_after, explicit_compile_after, compile_last. The field's own doc at lib.rs:448 says "Compile items in compile order".

**Suggested fix.** Say "in compile order ([`Self::items`])" instead of "in the order the walk evaluated them".

**Second reader.** Confirmed. `compile_items()` returns `&self.items`. The evaluator builds that list by category: compile_first, explicit_compile_before, compile_before, compile_main, compile_after, explicit_compile_after, compile_last. The field's own doc says "Compile items in compile order", with document order kept only within a category. A `Compile` followed by a `CompileBefore` is therefore returned in the opposite order to the one the walk met them in, which contradicts the new doc's "in the order the walk evaluated them". The returned order is right; only the doc is wrong.

## 10. The verdict grid's comments describe the deleted implementation

R4: tidiness. In `3d5181d8c`, at `crates/lsp/src/project_deferral/tests.rs:1567`.

**What goes wrong.** The commit deletes `discarded_inner_build` and then explains in two test comments how it used to work. AGENTS.md ("Comments") asks for the present rationale, not the history. The same doc comment lists the closed input as the defines verdict, the reference verdict and the served-build state, and omits the Compile verdict that this commit adds as a dimension.

**Evidence.** tests.rs:1567-1571: "each decision read from the verdicts is the one the raw flags gave before the verdicts existed, where a discarded pass raised both `*_uncertain` flags and the Compile items' (by setting `items_uncertain` on a copy of the evaluation)". Lines 1630-1631: "The flags as they stood: a discarded pass raised all three (the Compile items' on a copy of the evaluation)." The loop now iterates over `(compile_doubted, defines_doubted)`.

**Suggested fix.** State the rule the test holds: each axis is `Unknown` exactly where the evaluator doubts it or the pass is discarded, and edges are also dropped when the pass is no inner build. Add the Compile verdict to the listed inputs, and drop the two parentheticals about the copy.

**Second reader.** Confirmed. The commit adds "(by setting `items_uncertain` on a copy of the evaluation)" and "a discarded pass raised all three (the Compile items' on a copy of the evaluation)". Both describe `discarded_inner_build`, which the same commit deletes, and AGENTS.md "Comments" asks for the current state, not history. The "raw flags gave before the verdicts existed" framing was already there, but the commit extended it. The doc's list of the closed input names the defines verdict, the reference verdict and the served-build state. It omits the Compile verdict, although the loop now crosses `compile_doubted` and the point count became 2*2*3*3.

