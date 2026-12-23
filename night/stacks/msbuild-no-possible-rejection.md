# Stop withdrawing a project because MSBuild might reject it

Stack `msbuild-no-possible-rejection`. Branch: `claude/night/msbuild-no-possible-rejection`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today every construct that might make MSBuild reject a project goes through one function, `State::note_rejection_at` in `crates/msbuild/src/evaluator/rejection.rs`. Any site it records, certain or possible, makes `into_project` and `read_property` withdraw the whole evaluation. About 3,000 lines of `rejection.rs`, 850 of `condition.rs`, a second walk and much of the evaluator's state exist only to find possible sites. If MSBuild rejects the project, nothing we publish is wrong. If it accepts it, the withdrawal lost answers for nothing.

Most sites stand beside a mark of their own (hidden content, an unpinned root, a refused write, a stale value). Five do not, and each needs a mark before the withdrawal goes:
1. An item group in an untaken `<Choose>` arm: its judge-only deferral is also what makes a reference list uncertain when a reference reads a doubted name.
2. A file the loader port is not sure MSBuild accepts: the walk reads elements by local name that MSBuild may skip or refuse.
3. An item or item definition that declares `xmlns`, a metadatum the item tables never record.
4. A toolset seed that fills a slot a refused write emptied, which we publish as exact (issue 1049).
5. An SDK's `Directory.Build.*` import point whose path the environment holds in two spellings that disagree. The reviewer found this one, and the code confirms it.

The plan first stops grading what we publish about rejected projects. It gives the five sites their marks, runs the graders with judged rejections switched off, flips the one function, then deletes the dead code. The stack can stop after any stage. After S07 the user-visible part of 1779 is done; everything later removes code or recovers a little more.

Changes since the review: one stage is cut (S12, folded into S09 and S11), and so are the wrong-answer manifest, the shared grading type and the debug assertion. S01 and S03 are each split in two, and S05c is new.

**Watch out for:**

- Stages S01b and S02 are being written by another session, on the branch `claude/night/msbuild-rejection-sweep`. Before you start S03b, run `git ls-remote origin 'refs/heads/claude/night/msbuild-rejection-sweep*'`, fetch that branch and cherry-pick its finished commits onto yours. If they aren't finished when you get there, write the missing one yourself from the plan for issue 1779: S01b applies S01's rule to the item and import graders, and S02 rebuilds the rejection sweep as a sweep of the projects MSBuild evaluates.
- In flight: Branches claude/definition-name-metadata and claude/path-call-metadata (issue 1253) widen `metadata_cannot_throw` in rejection.rs, which S07 silences and S09 deletes. Park them now: any work on them is wasted, and they conflict with S07.
- In flight: PR 1787 (`Version.CompareTo`) edits properties/expr.rs, property_expr_diff.rs and boundaries.tsv. Take it before S07 if it is ready, and before S10 in any case. It moves the same six project_load.txt lines as S07.
- In flight: PR 1243 (`MSBuildVersion` seed, issue 1201) edits evaluator.rs beside S04 and test_support.rs beside S03a. It no longer has a soundness reason, so rebase it after the stack.
- In flight: PR 1795 (workload locators) edits crates/msbuild/AGENTS.md, test_support.rs and boundaries.tsv: small conflicts with S01, S03a and S07.
- In flight: Issue 1781 (package items through the generic tables) rewrites item_pass.rs. Start it after S09. PRs 1013 and 1051 implement parts of the judgement this deletes: close them. PR 1157 also edits rejection.rs and must be reworked if revived.
- Risk: S07 publishes answers that have been withdrawn since November. The list of five hidden doubts comes from reading the code, not from running it. The first version of this plan missed one, so S03b may find a sixth. S07 must not start until S03b shows no wrong answer.
- Risk: On machines without .NET, S03a can be finished, and S04, S05, S05b, S05c and S06 can be written against their pure Rust first tests but not signed off. S01, S01b and S02 need MSBuild for their first tests. S03b's run and S07's manifests need the oracle, and S07's also need the F# corpus and both dotnet roots.
- Risk: Where I left the reviewer's S05c test: it expects a property written after the import point (`After`) to be uncertain. A literal written after the point overrides whatever the unseen file wrote, so it stays exact. The first test uses a property written before the point instead.
- Risk: Where I left the reviewer's S01 fix: no third arm and no pinned counts. The conflict they found is real, but it goes away if claimed rejections keep being graded against design-time evaluation until S07, when the wrong claims stop.
- Risk: Where I left the reviewer's S04 fix: the debug assertion is cut, not given a fourth case. They are right that a gate doubted only by the SDK-package taint would break it. Neither of us found a wrong value on that route; S03b is the check.
- Risk: Where I went wider than the reviewer in S06: they asked for relaxable violations with no sure one left, plus a check when a target is read under a root `xml:space`. A file whose first violation is an unsure one can also hide a relaxable one later, which `first_violation` never reports. Entering no unsure file covers all three with one rule, and loses nothing, since such a project is withdrawn entirely today.
- Risk: Where I left the reviewer's S08 fix: I took their second option. A refused file imported under two spellings is reported on both imports, rather than keeping a check that removes the repeat.
- Risk: Loosening the graders could hide a wrong claim. S01 and S01b must keep 'MSBuild evaluates, so we claim no rejection' in every harness, and floor the graded cases rather than the total.
- Risk: S01 and S01b list the harnesses that fail today on a commit about a rejected project, found by searching for those assertions. One I missed would turn red in S03b or S07, not pass silently.
- Risk: S07 deletes many unit tests in with_imports_tests/rejection.rs (2,996 lines). The import and loader tests there also pin the walk's own marks. Restate those rather than delete them.
- Risk: S07 will move more manifest lines than the issue's three. The six `sdk10` test-project lines in project_load.txt name as their cause a condition MSBuild 'may be unable to evaluate'. They may load, or decline for the condition's own doubt.
- Risk: `note_rejection_at` pushes a diagnostic, and the walk counts diagnostics to tell whether a gate raised doubt. Suppress a site before the push, not after, or S03b will not match S07.
- Risk: After S07 the old judgement still runs and records nothing until S08 to S10 land. Stopping there is correct but wasteful.
- Risk: Workspace builds turn `test-support` on and hide dead code. S03a and every deletion stage must run the featureless clippy and doc commands from crates/msbuild/AGENTS.md.
- Risk: S09 edits .github/workflows/ci.yml, because corpus-sweeps.test.sh fails when the step list and the workflow disagree. Pushing it needs a token with workflow scope. Every other stage leaves the step names alone.
- Risk: The issue keeps an error only for a refused file or a missing import. A condition MSBuild certainly cannot parse (`tr ue`) therefore drops from an error to the ordinary 'unsupported condition' warning in S07.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Graders of properties: nothing published about a project MSBuild's build evaluation rejects is graded

Stage S01 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size L; tests only, pinning what we answer today.

**Claim.** In the nine harnesses listed, where MSBuild's build evaluation (`ProjectInstance`) rejects the project, the case is counted as out of domain and no value or read we publish about it is compared. Where the build evaluates it, certain-implies-exact is unchanged. A certain rejection we claim stays graded against the evaluation each harness uses today (design-time in the property table and condition_diff), so issue 986's wrong claims need no pin; S07 moves that to the build. No new type is needed: the oracle wrappers already return `None` for a rejected project, and `BothEvaluations` already holds both answers. Each harness floors its graded cases. Write the domain into `crates/msbuild/AGENTS.md`: a project MSBuild rejects, and a workload file .NET never finishes reading (the comment on 1779).

**First test.** Harness: fsproj_property_table_diff. Input: `<Project><PropertyGroup><X>$([System.String]::Nope())</X><R>r</R></PropertyGroup></Project>` (1010). Today `check_names_at_project` panics, because we commit `R=r` and MSBuild rejects the project (issue 1010 records this from the oracle). Afterwards the case counts as out of domain. Add its accepted twin, with a function MSBuild evaluates, to show that values are still compared.

**Done when.** Every listed harness floors its graded cases. No product file and no manifest has changed. The suite passes.

**Files.** `crates/msbuild/tests/all/fsproj_property_table_diff.rs`, `crates/msbuild/tests/all/condition_diff.rs`, `crates/msbuild/tests/all/path_spelling_generative_diff.rs`, `crates/msbuild/tests/all/path_fixup_expansion_diff.rs`, `crates/msbuild/tests/all/value_or_default_diff.rs`, `crates/msbuild/tests/all/sdk_import_project_path_diff.rs`, `crates/msbuild/tests/all/startup_directory_diff.rs`, `crates/msbuild/tests/all/fsproj_file_above_diff.rs`, `crates/msbuild/tests/all/fsproj_derived_tfm_diff.rs`, `crates/msbuild/AGENTS.md`

**Deletes.**

- Assertions of the form 'MSBuild rejects, so we committed nothing': `check_names_at_project` and its imports twin in fsproj_property_table_diff.rs, `assert_certain_implies_exact` in sdk_import_project_path_diff.rs, and the like in the other files
- Assertions of the form 'MSBuild rejects, so the walk records a rejection': condition_diff.rs near lines 1291, 1512, 1754 and 1973; path_spelling_generative_diff.rs near 546; sdk_import_project_path_diff.rs near 562, 1203 and 1258; value_or_default_diff.rs near 336. Keep one where the case is a file the loader refuses or a certain import of a missing file
- The pins of a judged verdict per row, `not_yet_judged` and the `Option<RejectionCertainty>` column in fsproj_property_table_diff.rs, and the floors that count judged claims or possible rejections

**Settles.** [1010](https://github.com/WoofWare/borzoi/issues/1010), [1094](https://github.com/WoofWare/borzoi/issues/1094), [1097](https://github.com/WoofWare/borzoi/issues/1097)

**Suites.** borzoi-msbuild

## 2. A test-only switch that answers as if judged rejections were gone

Stage S03a of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size S; tests only, pinning what we answer today.

**Claim.** `test_support::without_judged_rejections(|| ...)`, and the variable `BORZOI_WITHOUT_JUDGED_REJECTIONS` for a whole test run, make `note_rejection_at` return early, before it pushes anything, for every site but the kept ones: a certain `LoadTime` and a certain `Import`. A certain `Import` is only ever an empty path or a missing file. All sites pass through that function, and a site's diagnostic itself moves contexts and doubt counts, so this is exactly the walk S07 will ship. The 'kept' test is one function, compiled only under `any(test, feature = "test-support")` until S07 uses it, or the featureless clippy calls it dead code.

**First test.** Harness: a pure unit test beside `test_support`. Input: `<Project><ItemGroup><Compile Include="A.fs" /><None Include="notes.txt"><Link>docs\%(Filename)%(Extension)</Link></None></ItemGroup></Project>`. Today `rejection` is a possible `UnjudgedMetadata` and `items_uncertain` is true. Under the switch there is no rejection and the Compile list is certain. MSBuild evaluates the project and gives `Link` = `docs\notes.txt` (from issue 1779).

**Done when.** The unit test passes. Production output is unchanged. The featureless clippy and doc pair passes.

**Files.** `crates/msbuild/src/test_support.rs`, `crates/msbuild/src/evaluator/rejection.rs`

**Suites.** borzoi-msbuild

## 3. A toolset seed never fills a slot the project may have written

Stage S04 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size S; changes behaviour.

**Claim.** `seed_toolset_properties` seeds `MSBuildExtensionsPath32`, `MSBuildSDKsPath` and `MSBuildExtensionsPath` only into a slot whose trust is certain, as it already does for `VisualStudioVersion`. Closed set: those three names. A slot left by a refused or undecided write stays unbound, and its reads decline. After this, a bound name carrying the refused mark was always rewritten cleanly, so its value is exact. State that as a comment at the two import-skip arms (`follow_explicit_import` and the `ImportGroup` arm), where it is why a skipped import needs no further mark. Name the other quiet case there too: a gate whose only doubt is the SDK-package taint, which raises no diagnostic. Add no assertion; S03b checks the argument.

**First test.** Harness: with_imports_tests::toolset_seed (pure Rust, `canonical_sdk` fixture). Input: `<MSBuildExtensionsPath32>$([System.String]::Copy('1.0'))</MSBuildExtensionsPath32>`, then `<Import Project="Sdk.props" Sdk="MySdk" />`, then `<A>$(MSBuildExtensionsPath32)</A>`. Today both names read as `Value(<the SDK directory>)`. MSBuild holds the project's own value (issue 1049 measured this on SDK 10.0.401 with `$(G.ToUpperInvariant())`; `1.0` here is inferred). Expected: the first reads `UnsetInexact(Refused)` and `A` is untrusted.

**Done when.** The test passes for all three names with a refused body and with an undecided gate. fsproj_global_perturbation_diff's SDK-chain cases include the refused-then-seeded route, as 1049 asks. `an_overridable_toolset_seed_keeps_a_refused_writes_uncertainty` still passes.

**Files.** `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/with_imports_tests/toolset_seed.rs`, `crates/msbuild/tests/all/toolset_seed_provenance.rs`, `crates/msbuild/tests/all/fsproj_global_perturbation_diff.rs`

**Deletes.**

- The #1153 tests in with_imports_tests/toolset_seed.rs whose premise is a seed standing in a refused slot (`a_seed_in_a_refused_slot_is_no_rewrite`, `another_names_rewrite_leaves_a_seed_doubted`, `a_seed_copied_over_a_rewrite_undoes_it`), if they fail once the slot is empty

**Settles.** [1049](https://github.com/WoofWare/borzoi/issues/1049)

**Suites.** borzoi-msbuild, borzoi

## 4. References in an untaken `<Choose>` arm are checked by a walk of their own

Stage S05 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** Which `<ProjectReference Include>`s stand in an arm MSBuild may take, and read a name the walk doubts, is found without the rejection judgement. A new function in item_pass.rs walks each arm `handle_choose` leaves untaken. It collects the names the arm's property groups write, decides each nested `<When>` with `reference_gate_decision` treating those names as unknown, stops after an arm that certainly holds, and defers each group holding such a reference for a reference check only. `replay_deferred_item_groups` runs `taint_group_references_on_doubted_reads` for those groups instead of for judge-only ones. Closed set: arms of a `<Choose>` that passes `choose_shape_is_valid`.

**First test.** Nothing fails today: this keeps an answer S07 would lose. Write it in with_imports_tests::references_uncertain under `without_judged_rejections`: `<P>$([System.String]::Copy('B'))</P>`, a literal reference to A.fsproj, then `<Choose><When Condition="'É' == 'é'"><ItemGroup><ProjectReference Include="$(P).fsproj" /></ItemGroup></When></Choose>`. The list must be uncertain, before and after. MSBuild takes the arm and holds B.fsproj. Show that the test works by removing the new deferral and watching it fail.

**Done when.** All rows of `a_dead_reference_reading_a_refused_name_costs_no_certainty` keep their verdicts, the nested one included. `a_wide_undecided_choose_decides_each_when_once` still counts n decisions for n arms. Every manifest is byte-identical.

**Files.** `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/item_pass.rs`, `crates/msbuild/src/evaluator/rejection.rs`, `crates/msbuild/src/cost.rs`, `crates/msbuild/src/with_imports_tests/references_uncertain.rs`, `crates/msbuild/tests/all/deep_nesting.rs`

**Deletes.**

- `arm_is_dead`, `ArmFates`, `choose_key`, `State::arm_decisions`, `Speculation::dead_arms`, `DeferredItemGroup::in_dead_arm`

**Suites.** borzoi-msbuild

## 5. An `xmlns` an item or item definition declares is a metadatum whose value the tables call unknown

Stage S05b of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size S; changes behaviour.

**Claim.** `read_generic_item_metadata` records the name `xmlns` with no known value for an element whose start tag declares the default namespace. That one function reads the metadata of every row the test-support probe shows (generic items, `Update`s, `ProjectReference`, package and framework references) and of every item definition, so all of them list `xmlns` as uncertain. Closed set: an `xmlns` attribute on an item or an item definition. A prefixed `xmlns:x` there is an attribute the loader refuses, so it is S06's or out of domain. No published field changes. Today only the possible rejection from `note_namespace_declaration` hides this.

**First test.** Harness: the unit tests in evaluator/reads.rs (pure Rust), under `without_judged_rejections`. Inputs: `<ItemGroup><I Include="a" xmlns="urn:x" /></ItemGroup>`; the same declaration on `<ItemDefinitionGroup><I xmlns="urn:x" /></ItemDefinitionGroup>` with a plain `<I Include="a" />`; and on a `<ProjectReference>`. Today each row is exact, says its metadata is complete, and does not mention `xmlns`. MSBuild treats the declaration as a metadatum and expands it (inferred from the comments and probes quoted in rejection.rs, 1263). Expected: `xmlns` is in `uncertain_metadata` for all three.

**Done when.** The unit tests pass, the generic-item differential draws a namespace declaration on an item and on a definition, and the restore-cone read manifests are byte-identical.

**Files.** `crates/msbuild/src/evaluator/item_pass.rs`, `crates/msbuild/src/evaluator/reads.rs`, `crates/msbuild/tests/all/fsproj_generic_items_generative_diff.rs`

**Suites.** borzoi-msbuild

## 6. A `Directory.Build.*` path the environment names in two spellings is a path some write touched

Stage S05c of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size S; changes behaviour.

**Claim.** `directory_build::fallback` counts the point's path as touched whenever reading it is not exact but for opacity: `is_bound || !undefined_read_is_exact_but_for_opacity(path_name)`. The new case is a name the environment holds in spellings whose values disagree, which `State::new` drops from the table with clean trust. MSBuild holds one of the values and may import that file, so the whole evaluation is uncertain from the point. Closed set: the two path names, at a point the walk reached but did not decide, and at one it never reached.

**First test.** Harness: with_imports_tests::directory_build_import_point (pure Rust), under `without_judged_rejections`. A custom SDK whose `Sdk.props` writes `<Before>1</Before>` and then holds only `<Import Project="$(DirectoryBuildPropsPath)" Condition="exists('$(DirectoryBuildPropsPath)')" />`; environment `{DirectoryBuildPropsPath: a.props, DIRECTORYBUILDPROPSPATH: b.props}`; no `Directory.Build.props` on disk; one Compile item. Today the switch serves `Before=1` and a certain Compile list, because `fallback` returns early. MSBuild imports `a.props` or `b.props`, whichever spelling it picks (inferred from the probe recorded in `State::new`). Expected: `Before` is untrusted and the Compile list is uncertain.

**Done when.** The test passes for the props and the targets point. `an_import_the_walk_cannot_decide_charges_nothing_without_a_directory_build_file` still passes. Every manifest is byte-identical.

**Files.** `crates/msbuild/src/evaluator/directory_build.rs`, `crates/msbuild/src/with_imports_tests/directory_build_import_point.rs`

**Suites.** borzoi-msbuild

## 7. A file the loader port is not sure MSBuild accepts is content the walk does not enter

Stage S06 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size M; changes behaviour.

**Claim.** Where `judge_load_time` finds a violation it is not sure of, after its own check for a parse configuration, the walk does not walk that file. It pushes an `UnsupportedConstruct` naming the element, so `is_partial` is set. It also records a structural skip of a new kind, `StructuralCompileItemUncertainty::FileNotEntered { file }`, so the walk goes opaque and every item facet and the define set are withdrawn. It claims no rejection. For the entry project that means the SDK, body and targets are not walked. Closed set: exactly the files whose final `found.sure` is false. These are a relaxable violation where a parse configuration may apply and no sure one remains under `relax`, a root that keeps whitespace, an unsure `#cdata-section`, and an unsure item list in a definition. No kind of doubt needs an argument of its own. A sure violation is claimed as before, and a file with none is walked as before.

**First test.** Harness: with_imports_tests::rejection (pure Rust), under `without_judged_rejections`, with a `Directory.Parse.config` beside the project. (1) `<Project xmlns:ext="urn:x"><ext:PropertyGroup><P>wrong</P></ext:PropertyGroup><PropertyGroup><After>1</After></PropertyGroup></Project>`. (2) `<Project xmlns:ext="urn:x" xml:space="preserve"><ext:ItemGroup><Compile Include="wrong.fs"/></ext:ItemGroup><ItemGroup><Compile Include="a.fs"/></ItemGroup></Project>`. Today the switch serves `P=wrong` and captures `wrong.fs`; without the switch each project is withdrawn as possibly rejected. An MSBuild that ignores the configuration refuses the file (MSB4067 or MSB4068), and one that reads it skips the prefixed element. The repository's notes disagree on whether SDK 11 reads it, so claim neither. Expected: nothing is served, `rejection` is `None`, and `hidden_content` names the file.

**Done when.** Both inputs pass for the entry project and for an imported file, through both walkers. `import_group_with_unknown_child_flags_unsupported_construct` in tests.rs states the new shape and `choose_malformed_shape_degrades_conservatively` still passes. The corpus snapshots of the pure walker are unchanged.

**Files.** `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/rejection.rs`, `crates/msbuild/src/evaluator/loader.rs`, `crates/msbuild/src/diagnostic.rs`, `crates/msbuild/src/with_imports_tests/rejection.rs`, `crates/msbuild/src/tests.rs`, `crates/lsp/src/project_deferral.rs`, `crates/lsp/src/project_deferral/tests.rs`, `crates/corpus-diff/src/lib.rs`

**Deletes.**

- The possible `LoadTime` site for an unsure violation. It hides a second doubt: the walk reads elements by local name, so it evaluates an `<ext:PropertyGroup>` or follows an `<ext:Import>` that MSBuild may skip

**Settles.** [1128](https://github.com/WoofWare/borzoi/issues/1128)

**Suites.** borzoi-msbuild, borzoi, borzoi-corpus-diff

## 8. Run the graders with judged rejections switched off, and require no wrong answer

Stage S03b of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size M; tests only, pinning what we answer today.

**Claim.** With `BORZOI_WITHOUT_JUDGED_REJECTIONS` set, no certain answer differs from MSBuild's on a project MSBuild accepts, in these harnesses: the S02 sweep, the import graph, path_spelling, the compile order and its metadata grid, ProjectReference reads, generic items, both package-reference differentials, target definitions, target execution, default targets, stale gates, the `Directory.Build.*` imports, and `taint_closure_metamorphic`. The last gains two axes: an undecidable `<Import>` whose path is computable, uncomputable or missing; and a name the environment holds in two disagreeing spellings, whose worlds are the two values. A world the walk certainly rejects is no world. There is no manifest of wrong answers: one is a sixth hidden doubt, and gets its own mark in a new stage before S07.

**First test.** Harness: taint_closure_metamorphic (pure Rust), the environment axis under the switch, on S05c's SDK. To show the axis has teeth, undo S05c's one line locally: the document then commits `Before=1` while the world that imports `a.props` holds what that file writes. Restore it and the axis passes. Do the same for S04, S05 and S06, each against the harness that should see it, and record the four failures in the pull request.

**Done when.** Both axes pass in production and under the switch, with floors on the declines the worlds owe. Under the switch, every failing test in the listed harnesses is one that asserts a rejection or pins an over-decline; list those in the pull request, as S07 restates them. No manifest has changed.

**Files.** `crates/msbuild/tests/all/taint_closure_metamorphic.rs`

**Suites.** borzoi-msbuild

## 9. Stop withdrawing a project over a judged rejection

Stage S07 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size XL; changes behaviour.

**Claim.** `note_rejection_at` records a site only if S03a's 'kept' function holds: a file MSBuild's loader certainly refuses, or an import the walk certainly takes whose path is certain and is empty or names no file. Every other site, possible or certain, records nothing, pushes nothing and withdraws nothing. The walk's own doubts then decide each facet. A certain rejection is now graded against the build's evaluation everywhere, which settles 986. Closed set: every caller of `note_rejection`, `note_rejection_at`, `note_possible_rejection` and `note_unloadable_import`, listed in `deletes` with what each stood beside. Do not start while S03b shows a wrong answer. Make the first commit the restatement of the unit tests in with_imports_tests/rejection.rs, then flip.

**First test.** Harness: tests.rs through both walkers (pure Rust), then an LSP end-to-end test. Input: the S03a project with `<Link>docs\%(Filename)%(Extension)</Link>`. Today `rejection` is a possible `UnjudgedMetadata` and the Compile list is uncertain. MSBuild evaluates it (`Link` = `docs\notes.txt`). Expected: the same Compile list, references and property reads as without the `<Link>`. Then in sdk_project_fold_e2e: A.fs (`module A`, `let shared = 1`) and B.fs (`module B`, `let y = A.shared`) on SDK 10, where hover on `A.shared` gives `shared : int` with and without the `<Link>`; today it says 'Analyzed without project context'.

**Done when.** Both tests pass. The three corpus lines (`FSharp.Compiler.ComponentTests`, `FSharp.Compiler.Service.Tests`, `FSharp.ProjectSystem.FSharp`) read `compile=match | project_references=match`, as they did before #1273. No harness grades a claimed rejection against design-time evaluation. The three snapshots lose their 13 `MayBeRejected` lines; refresh them with `UPDATE_FSPROJ_SNAPSHOTS=1`, not `BORZOI_UPDATE_MANIFESTS=1`. Every other manifest line that moved is explained in the commit message: the six `sdk10` test-project lines of project_load.txt are expected to move, and `MultithreadedTasks/Fixture.fsproj` may.

**Files.** `crates/msbuild/src/evaluator/rejection.rs`, `crates/msbuild/src/test_support.rs`, `crates/msbuild/src/lib.rs`, `crates/msbuild/src/tests.rs`, `crates/msbuild/src/with_imports_tests/rejection.rs`, `crates/msbuild/src/with_imports_tests/cycles_and_failures.rs`, `crates/msbuild/src/with_imports_tests/locators.rs`, `crates/msbuild/src/with_imports_tests/directory_build_import_point.rs`, `crates/msbuild/src/with_imports_tests/hidden_content_readers.rs`, `crates/msbuild/src/with_imports_tests/toolset_seed.rs`, `crates/msbuild/tests/all/condition_diff.rs`, `crates/msbuild/tests/all/common/compile_order.rs`, `crates/msbuild/tests/all/fsproj_compile_order_generative_diff.rs`, `crates/msbuild/tests/all/metadata_property_value_diff.rs`, `crates/msbuild/tests/all/fsproj_project_reference_read_diff.rs`, `crates/msbuild/tests/all/fsproj_property_table_diff.rs`, `crates/msbuild/tests/all/rejection_generative_diff.rs`, `crates/msbuild/tests/all/startup_directory_diff.rs`, `crates/msbuild/tests/all/using_task_registration_diff.rs`, `crates/msbuild/tests/all/main.rs`, `crates/msbuild/tests/fixtures/fsproj-corpus/fslex.snap`, `crates/msbuild/tests/fixtures/fsproj-corpus/AssemblyCheck.snap`, `crates/msbuild/tests/fixtures/fsproj-corpus/FSharp.Compiler.Service.Release.snap`, `crates/msbuild/tests/manifests/fsproj_msbuild_corpus_diff.txt`, `crates/msbuild/tests/manifests/path_fixup_pins.txt`, `crates/msbuild/tests/manifests/hostile/compile_order_property_values.txt`, `crates/msbuild/tests/manifests/hostile/using_task_registration.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `crates/lsp/src/fsproj_diagnostics.rs`, `crates/lsp/src/project_deferral/tests.rs`, `crates/lsp/tests/all/sdk_project_fold_e2e.rs`, `crates/lsp/tests/manifests/project_load.txt`

**Deletes.**

- Condition judged at its gate (`evaluate_condition_with_exemptions` -> `judge_condition_rejection`). Hides none: an unevaluable gate raises `UnsupportedCondition`, an undefined or unpinned read its own diagnostic, a stale one its stale mark. Its own diagnostic also counted as 'the gate raised doubt'; that extra doubt goes
- `judge_unwalked_gate` on a group whose every write is protected. Hides none: the writes are discarded
- `judge_properties` on a skipped or unevaluable group. Hides none: `mark_property_group_children_provenance` and the stale marks doubt the names
- `judge_unwalked_body` (three calls) and `judge_throwing_expression` on a property body. Hides none: the write is unpinned or refused where it is made
- `judge_branch` and `judge_whens`. Hid one, the reference check, now S05's; the arms' property writes are marked by `scan_undecided_choose_branch` and the stale alternatives
- `judge_imports`: the conditions of imports in a skipped group. Hides none: the group's gate already latched the walk opaque, is stale, or is exact by S04's argument
- `judge_unwalked` of an import in the pure walker. Hides none: `UnresolvedImport` hides content on its own
- `undecided_import` and `undecided_import_group`. Hide none after S04: a gate that raised a doubt already latches the walk opaque, a stale one latches it as stale, and the two quiet cases (a refused name rewritten cleanly, the SDK-package taint alone) read a value that is the build's
- `taken_import_with_undecided_path` (two calls). Hides none: `mark_structural_skip` runs just before each
- `note_unloadable_import(PathUndecided)` in `decline_import_path`, for an SDK `Project` outside the alphabet and for a re-parsed SDK root. Hides none: a structural skip runs beside each
- The possible `NoPath` for a locator with no roots, and `NoPath` on an uncertain path. Hides none: a structural skip follows each. An import with no `Project` at all is refused by the loader
- `note_undecided_wildcard` (two calls). Hides none: a structural skip follows
- The possible import of a path holding `\` in `walk_import_file`. Hides none: a structural skip follows
- The possible half of a failed import (`import_failure_certainty`: malformed XML, an I/O error, an uncertain path). Hides none: `ImportFailed` hides content on its own
- The `Directory.Build.*` point in `visit_point`. Hid one, now S05c's: a path the environment names in two disagreeing spellings. Otherwise `fallback` makes the whole evaluation uncertain, or returns only where the gate is false without a file nobody named
- The possible load-time refusal. Hid one, now S06's. What is left is a sure violation in a file MSBuild may not load, where the import's own doubt stands
- Item conditions, operations and metadata (`judge_item_group`, `judge_item_definition_group`). Hides none in a published field: each capture drops or marks what it cannot expand. The namespace declaration hid one in the test-only tables, now S05b's
- `note_unevaluated_update` and the design-time judgement of items under a false gate. Hides none: a build evaluates neither (986)
- `remove_matching_more_than_items`. Hides none: a `Remove` that does not stand alone already invalidates its list
- `judge_using_task` and `judge_registered`. Hides none: no published field reads a task registration. Delete using_task_registration_diff.rs here, with its registry row and hostile manifest, because it pins these claims row by row
- `adopt_second_walk`. Hides none: it only adds possible sites
- The unit tests that assert any of these. Keep the import and loader tests in with_imports_tests/rejection.rs (about the first 35, and those near lines 1121 to 1374), and restate each as the walk's own mark plus `rejection == None`
- The switch from S03a, and `LOADER_METADATA_OVER_DECLINES` in fsproj_property_table_diff.rs

**Settles.** [871](https://github.com/WoofWare/borzoi/issues/871), [986](https://github.com/WoofWare/borzoi/issues/986), [1009](https://github.com/WoofWare/borzoi/issues/1009), [1011](https://github.com/WoofWare/borzoi/issues/1011), [1033](https://github.com/WoofWare/borzoi/issues/1033), [1110](https://github.com/WoofWare/borzoi/issues/1110), [1144](https://github.com/WoofWare/borzoi/issues/1144), [1200](https://github.com/WoofWare/borzoi/issues/1200), [1208](https://github.com/WoofWare/borzoi/issues/1208), [1253](https://github.com/WoofWare/borzoi/issues/1253), [1387](https://github.com/WoofWare/borzoi/issues/1387), [1388](https://github.com/WoofWare/borzoi/issues/1388), [1393](https://github.com/WoofWare/borzoi/issues/1393), [1399](https://github.com/WoofWare/borzoi/issues/1399), [1410](https://github.com/WoofWare/borzoi/issues/1410)

**Suites.** borzoi-msbuild, borzoi, borzoi-corpus-diff, borzoi-oracle-harness

## 10. Delete the second walk

Stage S08 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size L; deletes code.

**Claim.** An evaluation walks its document once. No published value or manifest moves, because since S07 the second walk can only find sites that are not recorded. One diagnostic changes: `publish_each_site_once` goes, so a file the loader refuses that is imported under two spellings (directly and through a symlink) is reported on each of the two `<Import>`s. Both reports are true.

**First test.** Harness: with_imports_tests::rejection (pure Rust). Input: `bad.props` holding `<ItemGroup><I Include=""/></ItemGroup>`, imported as `bad.props` and again as `link.props`, a symlink to it. Today one `Rejected` diagnostic, on the first import. Afterwards one on each import. MSBuild refuses the project at the first (MSB4035, inferred from the loader port). Before deleting, also make `walk_with_imports` skip the second walk and run the suite: nothing but the second-walk tests may move, which is the check issue 1202 asks for.

**Done when.** `rg second_walk crates/msbuild` finds nothing, the remaining manifests are byte-identical, and the featureless clippy and doc pair passes.

**Files.** `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/rejection.rs`, `crates/msbuild/src/evaluator/item_pass.rs`, `crates/msbuild/src/evaluator/directory_build.rs`, `crates/msbuild/src/properties/trust.rs`, `crates/msbuild/src/cost.rs`, `crates/msbuild/src/test_support.rs`, `crates/msbuild/src/with_imports_tests/rejection.rs`, `crates/msbuild/tests/all/common/mod.rs`, `crates/msbuild/tests/all/rejection_generative_diff.rs`, `crates/msbuild/tests/all/fsproj_msbuild_corpus_diff.rs`

**Deletes.**

- `State::{second_walk, second_walk_needed, rewritten_after_refusal, noted_sites, site_file}`, `adopt_second_walk`, `publish_each_site_once`, `record_published_sites`, `NotedSite`, `SiteConstruct`, `text_at`, `text_place`, `DeferredItemGroup::site_file`
- The `first`/`second` closures in `walk` and `walk_with_imports`, and the `second_walk` parameter of `pure_walk` and `walk_imported`
- `is_certain_setting_aside_refusal`, `is_certain_reading`, `Trust::is_certain_but_for_refusal`
- `WalkCosts::{second_walks, site_merge_probes, second_walk_property_writes, refusal_paths}`, the refusal census, `PathWrites::refusal_only`, and the site collectors in test_support.rs
- `second_walk_site_sweep` and its soak, the second-walk unit tests, and manifest fsproj_msbuild_corpus_second_walk.txt

**Settles.** [1182](https://github.com/WoofWare/borzoi/issues/1182), [1183](https://github.com/WoofWare/borzoi/issues/1183), [1202](https://github.com/WoofWare/borzoi/issues/1202)

**Suites.** borzoi-msbuild

## 11. Delete the judgement of content the walk does not take, and of text, metadata and task registration

Stage S09 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size XL; deletes code.

**Claim.** `rejection.rs` holds only what the kept claims need: `note_rejection`, `reach_is_certain`, `import_path_is_certain`, `import_failure_certainty`, `judge_load_time`, `parse_configuration_may_apply`, `operands_are_certain` and `condition_site`. The inner-XML reader goes too, because only the judgement and its own differential use it. The read set of an evaluation may lose probes that only the judgement made, and nothing else moves. This is the only stage that edits `.github/workflows/ci.yml`.

**First test.** None fails today. The guards are the byte-identical manifests, `tools/ci/corpus-sweeps.test.sh` for the removed step, and `observed::soundness::sweep`, which every with_imports helper runs and which proves that a smaller read set still says when the evaluation changes.

**Done when.** rejection.rs holds nothing beyond the claim's list. MSBuild's own facts that condition_diff.rs pins (`where_msbuild_evaluates_a_condition`) stay. The remaining manifests are byte-identical, `corpus-sweeps.sh --list msbuild` lists only steps that match tests, and the featureless clippy finds no dead code.

**Files.** `crates/msbuild/src/evaluator/rejection.rs`, `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/item_pass.rs`, `crates/msbuild/src/evaluator/directory_build.rs`, `crates/msbuild/src/evaluator/loader.rs`, `crates/msbuild/src/evaluator/reads.rs`, `crates/msbuild/src/condition.rs`, `crates/msbuild/src/cost.rs`, `crates/msbuild/src/test_support.rs`, `crates/msbuild/src/with_imports_tests/rejection.rs`, `crates/msbuild/tests/all/deep_nesting.rs`, `crates/msbuild/tests/all/condition_diff.rs`, `crates/msbuild/tests/all/fsproj_compile_order_generative_diff.rs`, `crates/msbuild/tests/all/element_contents_diff.rs`, `crates/msbuild/tests/all/main.rs`, `crates/msbuild/tests/manifests/hostile/element_contents.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `tools/ci/corpus-sweeps.sh`, `.github/workflows/ci.yml`

**Deletes.**

- Every `judge_*` function but `judge_load_time`; `Judged`, `Thrown`, `throws_in`, `Expansion::throws`, `holds_a_value_msbuild_may`
- `Speculation`, `PathOf`, `PathWrites`, `Arm`, `State::speculation`, `judge_from_path`, `defer_judgement`, `DeferredItemGroup::{judge_only, written}`, `DeferredGroupKind::UsingTask`
- The metadata no-throw grammar (`metadata_cannot_throw`, `list_separator`, `note_metadata_outside_grammar`, `namespace_declarations`)
- The import guesses: `undecided_import*`, `taken_import_with_undecided_path`, `may_load_nothing*`, `sdk_import_may_load_nothing`, `load_failure`, `own_file_guard`, `certain_but_for_opacity`, `ruled_out_but_for_opacity`, `point_path_settles`, `note_undecided_wildcard`
- `loader::remove_matching_more_than_items`
- condition.rs entry points left without a caller: `throws_whatever`, `may_throw`, `may_throw_on_held`, `expression_throws_whatever_they_return`, `modelled_past_the_throw`, `strike`, `RETURNED`, `past_a_throw`
- `element_inner_contents`, `inner_xml`, `serialize_inner_xml` and their helpers, element_contents_diff.rs, its hostile manifest, its registry row and the `element-contents-soak` step in corpus-sweeps.sh and ci.yml
- The judgement rows of condition_diff.rs, the grammar grids of the compile-order differential (their texts stay as cases of its ordinary grading), and cost tests over `path_writes_examined`, `strikes` and `registration_expansions`

**Suites.** borzoi-msbuild, borzoi-oracle-harness

## 12. A comparison that emptiness decides is decided, whatever its other side holds

Stage S09b of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size S; changes behaviour.

**Claim.** For `==` and `!=` in a property-pass condition, where the walk knows whether each side is empty and one of them is, the leaf has its boolean even if expanding the other side in full would fail. MSBuild gives that boolean or rejects the project. Closed set: the `(Ok, Ok)` arm of `eval_bool`'s emptiness probe, with one side empty. This makes the property pass agree with the item pass, and removes the last reader that needs to know whether an expression throws.

**First test.** Harness: condition.rs unit tests at `Site::PropertyPass`, then a condition_diff corner. Input: `'a$(B.Normalize())' == ''` with `B=x`. Today the outcome is `Unsupported`. MSBuild answers false (inferred from `MultipleComparisonExpressionNode.EvaluatesToEmpty`, as the code's comment describes it).

**Done when.** The corner is pinned against the oracle, and condition_diff and the property-table differential pass. Any manifest line that moves goes from decline to match.

**Files.** `crates/msbuild/src/condition.rs`, `crates/msbuild/tests/all/condition_diff.rs`

**Deletes.**

- The `Site::PropertyPass` arm that expands both sides again and keeps the worst failure

**Suites.** borzoi-msbuild

## 13. Delete the may-throw half of condition.rs and the classes of failure only it read

Stage S10 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size L; deletes code.

**Claim.** A condition is true, false or unsupported, and an expansion issue says only that the walk has no value. `decide_without` is a three-valued evaluator with one 'cannot evaluate' answer. No outcome moves between true, false and the rest.

**First test.** None fails today. First write a property in condition.rs that holds the new three-valued `decide_without` to the old one over generated conditions and property tables, watch it pass, then delete the old one and the property. The old code uses 'cannot evaluate' at its first unevaluated operand under `Walk::Decide`, so the two agree by construction.

**Done when.** `rg 'Throws|Illegal' crates/msbuild/src` finds only prose about MSBuild. Manifests other than judge_operands.txt are byte-identical. `check_expand_certain_implies_exact` has no ungraded claim left. The boundaries lint passes.

**Files.** `crates/msbuild/src/condition.rs`, `crates/msbuild/src/condition/syntax.rs`, `crates/msbuild/src/properties/mod.rs`, `crates/msbuild/src/properties/expr.rs`, `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/item_pass.rs`, `crates/msbuild/src/evaluator/executor.rs`, `crates/msbuild/src/test_support.rs`, `crates/msbuild/src/tests.rs`, `crates/msbuild/tests/all/common/mod.rs`, `crates/msbuild/tests/all/condition_diff.rs`, `crates/msbuild/tests/all/property_expr_diff.rs`, `crates/msbuild/tests/all/sdk_chain_expression_census.rs`, `crates/msbuild/tests/all/deep_nesting.rs`, `crates/msbuild/tests/all/rejection_generative_diff.rs`, `crates/msbuild/tests/manifests/hostile/judge_operands.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Deletes.**

- `Judgement`, `Throws`, `Walk`, `judge`, and `judge_expr`/`judge_chain` as judges (they become the evaluator behind `decide_without` and `decided_conjunctwise`)
- `Reject::{Throws, Illegal, Undecided}` and their mappings, `Outcome::Illegal`, condition/syntax.rs
- `Issue::{Throws, ReturnsValue, ReturnsBoolean}` and the matching `expr::Failure` variants, folded into `Unsupported`; `lone_boolean`
- `Verdict::Illegal`, `ExpandVerdict::Throws` and the corners that claim an illegal condition
- `classified_judgement_sweep`, its soak, the judge_operands census, its manifest and its entry in boundaries.tsv

**Settles.** [1229](https://github.com/WoofWare/borzoi/issues/1229), [1396](https://github.com/WoofWare/borzoi/issues/1396)

**Suites.** borzoi-msbuild, borzoi-oracle-harness

## 14. One kind of rejection in the public API, the LSP's messages and the docs

Stage S11 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size L; deletes code.

**Claim.** `ParsedProject::rejection` is a claim that MSBuild rejects the project, for one of two causes: a file its loader refuses, or an import that is certainly made and names no file. No type, diagnostic or message says 'may reject'. The crate's AGENTS.md, the trust-audit skill and the two plan documents describe the code as it stands.

**First test.** None fails today; the compiler finds every reader. Rewrite the LSP test `a_certain_rejection_is_an_error_and_a_possible_one_a_warning` to its two kept rows: a missing import and a reserved property name are each one ERROR at their construct.

**Done when.** `rg -i 'may reject|MayBeRejected|RejectionCertainty' crates` finds nothing about MSBuild (sema's F# comments are unrelated). The docs of `rejection` state the domain. Every 'done when' line of issue 1779 holds. The whole-project gate passes.

**Files.** `crates/msbuild/src/diagnostic.rs`, `crates/msbuild/src/lib.rs`, `crates/msbuild/src/tests.rs`, `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/rejection.rs`, `crates/msbuild/src/evaluator/property_reads.rs`, `crates/msbuild/src/evaluator/reads.rs`, `crates/msbuild/src/properties/trust.rs`, `crates/msbuild/src/with_imports_tests/rejection.rs`, `crates/msbuild/src/with_imports_tests/locators.rs`, `crates/msbuild/src/with_imports_tests/toolset_seed.rs`, `crates/msbuild/src/with_imports_tests/cycles_and_failures.rs`, `crates/msbuild/src/with_imports_tests/directory_build_import_point.rs`, `crates/msbuild/tests/all/common/compile_order.rs`, `crates/msbuild/tests/all/condition_diff.rs`, `crates/msbuild/tests/all/fsproj_compile_order_generative_diff.rs`, `crates/msbuild/tests/all/fsproj_project_reference_read_diff.rs`, `crates/msbuild/tests/all/fsproj_property_table_diff.rs`, `crates/msbuild/tests/all/fsproj_sdk_import_graph_generative_diff.rs`, `crates/msbuild/tests/all/metadata_property_value_diff.rs`, `crates/msbuild/tests/all/path_spelling_generative_diff.rs`, `crates/msbuild/tests/all/rejection_generative_diff.rs`, `crates/msbuild/tests/all/restore_cone_census.rs`, `crates/msbuild/tests/all/sdk_import_project_path_diff.rs`, `crates/msbuild/tests/all/startup_directory_diff.rs`, `crates/msbuild/tests/all/toolset_seed_provenance.rs`, `crates/msbuild/tests/all/value_or_default_diff.rs`, `crates/lsp/src/fsproj_diagnostics.rs`, `crates/lsp/src/project_deferral.rs`, `crates/lsp/src/project_deferral/tests.rs`, `crates/lsp/src/workspace.rs`, `crates/corpus-diff/src/lib.rs`, `crates/msbuild/AGENTS.md`, `.claude/skills/msbuild-trust-audit/SKILL.md`, `docs/msbuild-value-carried-provenance-plan.md`, `docs/msbuild-unix-path-fixup-plan.md`

**Deletes.**

- `RejectionCertainty`, `DiagnosticKind::MayBeRejected`
- `RejectionCause::{IllegalCondition, IllegalItemOperation, ThrowingExpression, UnjudgedMetadata, UsingTaskRegistration, UsingTaskParameterCollision}` and `Import::gate_undecided`
- `UnloadableImport::PathUndecided`, leaving no path or a missing file
- The `certain` parameter of `rejection_message` and `render_rejection_cause`, and their tests of possible messages
- AGENTS.md's account of the rejection model, and entry 12 of the skill as a list of possible causes. The new entry 12 says that a project MSBuild rejects is out of domain, and that a consumer still gates trust-blind fields on `rejection` for the two kept causes

**Suites.** borzoi-msbuild, borzoi, borzoi-corpus-diff

## 15. An undecided import of a file that is certainly not there is no doubt

Stage S13 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size M; changes behaviour.

**Claim.** Where an import's gate is not decided from certain inputs, and its path is a list of literal files, computed from certain values, none of which exists, the walk treats the import as not made: it latches nothing and withdraws nothing. MSBuild skips the import or rejects the project. Outside that set nothing changes: a wildcard, a path ending in a separator, an SDK import, a directory, a FIFO or an unreadable file, an unsettled `\`, or any uncertain name in the path. A gate that is decided true still gives the certain rejection.

**First test.** Harness: with_imports_tests (pure Rust). Input: `<Before>1</Before>`, then `<Import Project="gone.props" Condition="'É' == 'Ê'" />`, then a Compile item. Today `Before` is untrusted as stale and the Compile list is uncertain. MSBuild decides the gate false and evaluates: `Before` is 1 and the list is exact. The twin with `'É' == 'é'` is rejected (MSB4019), so it is out of domain and may answer the same.

**Done when.** Both twins serve `Before` and the Compile list. The read set holds the file's absence, so creating the file invalidates the answer. The import-graph differential draws the shape in both senses of the gate, and passes.

**Files.** `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/directory_build.rs`, `crates/msbuild/src/with_imports_tests/rejection.rs`, `crates/msbuild/tests/all/fsproj_sdk_import_graph_generative_diff.rs`, `crates/msbuild/tests/all/taint_closure_metamorphic.rs`

**Suites.** borzoi-msbuild, borzoi
