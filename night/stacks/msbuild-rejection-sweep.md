# Graders that hold borzoi only to projects MSBuild evaluates

Stack `msbuild-rejection-sweep`. Branch: `claude/night/msbuild-rejection-sweep`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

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

- Another session is doing the rest of this plan on `claude/night/msbuild-no-possible-rejection` and will cherry-pick your commits as soon as they're pushed, so push each one the moment it is finished. Stage S01, the same rule for properties, is theirs.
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

## 1. Graders of items and imports: the same rule

Stage S01b of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size M; tests only, pinning what we answer today.

**Claim.** S01's rule, in the harnesses that grade Compile order, item metadata, the import graph, the `Directory.Build.*` imports and the global-property sweep. Closed set: the six files listed. `using_task_registration_diff.rs` is left alone, because S07 deletes it, and `rejection_generative_diff.rs` is S02's.

**First test.** Harness: fsproj_compile_order_generative_diff, a corner. Input: `<Compile Include="A.fs;B.fs" />` then `<Other Include="@(Compile->Substring(0,5))" />` (1251). Today `grade` reports a wrong commit: we claim a certain order, and every SDK's MSBuild rejects the project with MSB4184 (measured in 1251). Afterwards it is out of domain. The accepted twin, `Substring(0,1)`, is still compared.

**Done when.** Every listed harness floors its graded cases. No product file and no manifest has changed. The suite passes.

**Files.** `crates/msbuild/tests/all/common/compile_order.rs`, `crates/msbuild/tests/all/fsproj_compile_order_generative_diff.rs`, `crates/msbuild/tests/all/metadata_property_value_diff.rs`, `crates/msbuild/tests/all/fsproj_sdk_import_graph_generative_diff.rs`, `crates/msbuild/tests/all/fsproj_directory_build_import_diff.rs`, `crates/msbuild/tests/all/fsproj_global_perturbation_diff.rs`

**Deletes.**

- The 'rejects, so commit nothing' arms: common/compile_order.rs near 793, fsproj_directory_build_import_diff.rs near 453 and 633, fsproj_global_perturbation_diff.rs near 580 and 1640
- The 'rejects, so the walk withdraws' check in metadata_property_value_diff.rs
- `Family::HiddenPointRejectsTheProject`, its witness and `KNOWN_DIVERGENCES` in the import-graph differential, which cover findings against rejected projects only
- `LOADER_DEFINITION_LIST_GAP` in the compile-order differential (1256)

**Settles.** [1216](https://github.com/WoofWare/borzoi/issues/1216), [1251](https://github.com/WoofWare/borzoi/issues/1251), [1256](https://github.com/WoofWare/borzoi/issues/1256), [1268](https://github.com/WoofWare/borzoi/issues/1268)

**Suites.** borzoi-msbuild

## 2. Graders: rebuild the rejection sweep as a sweep of the projects MSBuild evaluates

Stage S02 of the plan for issue [1779](https://github.com/WoofWare/borzoi/issues/1779). Size XL; tests only, pinning what we answer today.

**Claim.** `rejection_generative_diff.rs` keeps its generator (hostile values, throwing operands in every position, the uncertain and refused names, the refused-then-rewritten axis `RefusedBefore`, the arm-history shapes) as one sweep. For each project a build evaluates, every property, Compile item, ProjectReference and target name we publish as certain equals MSBuild's. A certain rejection we claim is wrong if design-time evaluation evaluates the project, as today, until S07. The hostile census credits an entry only at a site MSBuild is known to read: an ungated text in a project it evaluates (1168).

**First test.** Harness: the rebuilt fixed-seed sweep. Smallest case the old sweep pinned as wrong: `<A>v1.0</A><X>$([System.String]::Copy('bad'))</X><R>$([MSBuild]::VersionLessThan('$(A)','$(X)'))</R><After>ok</After>`. We commit `After=ok` and MSBuild rejects (MSB4184, from issue 1201), so it now counts as out of domain. The accepted twin, with `Copy('1.0')`, must be graded.

**Done when.** The fixed-seed sweep passes with floors on graded projects and on commits beside a doubted name. The `rejection-soak` step keeps its name, so ci.yml is untouched. The boundaries lint passes.

**Files.** `crates/msbuild/tests/all/rejection_generative_diff.rs`, `crates/msbuild/tests/all/rejection_baseline.rs`, `crates/msbuild/tests/all/main.rs`, `crates/msbuild/tests/manifests/hostile/rejection_projects.txt`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `tools/ci/corpus-sweeps.sh`, `tools/rejection-baseline.sh`

**Deletes.**

- crates/msbuild/tests/all/rejection_baseline.rs and tools/rejection-baseline.sh (keep tools/msbuild-recorder-target.sh, which the path-fixup baseline uses)
- Manifests rejection_projects_baseline.txt, rejection_projects_wrong.txt, rejection_chains_wrong.txt, rejection_arm_history_grid.txt, rejection_reach_grid_declines.txt
- The attribution code: `WITNESSES`, the strike and assignment searches, `Grading` and `Baseline`, the chain sweep, the twin-verdict comparisons and the pinned over-decline tests for 1387, 1388, 1393, 1399 and 1410
- Hostile censuses arm_history and refused_history, with their manifests. Keep judge_operands until S10 and `second_walk_site_sweep` until S08, because each grades code that still exists

**Settles.** [1095](https://github.com/WoofWare/borzoi/issues/1095), [1168](https://github.com/WoofWare/borzoi/issues/1168), [1172](https://github.com/WoofWare/borzoi/issues/1172), [1201](https://github.com/WoofWare/borzoi/issues/1201), [1377](https://github.com/WoofWare/borzoi/issues/1377)

**Suites.** borzoi-msbuild, borzoi-oracle-harness
