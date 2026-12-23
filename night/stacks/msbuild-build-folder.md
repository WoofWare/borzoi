# A build starts in the project's own folder

Stack `msbuild-build-folder`. Branch: `claude/night/msbuild-build-folder`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today: on Mac and Linux, MSBuild turns `obj\` into `obj/` only if the folder the build started in holds a directory `obj`. Borzoi doesn't look. `Concatenation::adjusted` (crates/msbuild/src/properties/mod.rs) assumes the directory is missing for project text, and declines for a global or an environment value. So for a restored project we publish `BaseIntermediateOutputPath` as `obj\`, marked certain, where MSBuild says `obj/`. The mistake reaches any condition on that value, and through it AssemblyName, TargetName and the DLL name the LSP looks for.

Change: the evaluation looks for the segment in the project's own folder. Every expansion that may read the disk already receives the `Observer`, so the folder goes there. A few conditions are decided with no file system on purpose, such as a `<When>` after an undecided one. Those now decline instead of assuming the directory is missing.

There are four stages: two fix the graders, one makes those conditions decline, and one makes the main change. The earlier stage that deleted `include_spelling` is dropped; it can follow later.

Settles 993, 80 and 79.

Declines this makes unnecessary:
- a global's or environment value's relative `\`;
- an import path or `Directory.Build.*` path that keeps such a `\` and whose first segment exists;
- item lists and `ProjectReference` identities that kept a `\` only because nobody looked.

Declines that stay, each sound:
- a `\` MSBuild really keeps in an import path or an identity;
- a property function whose result holds a `\`;
- item metadata that keeps a `\` (81);
- everything in the target executor (994);
- `$(MSBuildStartupDirectory)`;
- relative arguments to `GetFullPath` and `NormalizePath`;
- the no-conditions rule in fsc.rs.

`parse_fsproj` reads no disk and only tests call it. Its property and item values keep today's rule.

**Watch out for:**

- In flight: Nothing has to land first. The entries below edit the same files from the same commit. No ticket edits path_fixup.rs, item_spec.rs, path_fixup_diff.rs, with_imports_tests/startup_directory.rs or project_reference_remove.rs, and none names a function this plan changes, except as noted for ticket 13.
- In flight: msbuild-no-possible-rejection: ticket 1 is already pushed. It changed `contradicted` and one arm of `grade` in path_fixup_expansion_diff.rs, much of sdk_import_project_path_diff.rs, and removed 270 lines of path_fixup_pins.txt. Ticket 9 regenerates those pins too, so regenerate them after a rebase rather than merging. Ticket 13 rewrites `decide_without` and the match in `expand_for_condition` just below the line S3 changes. Ticket 4 replaces `arm_is_dead`; its replacement calls `reference_gate_decision`, so S3 covers it. Tickets 4, 5, 10, 11, 13 and 14 edit item_pass.rs or reads.rs, where S4 changes only comments. Ticket 14 edits the path fix-up plan document.
- In flight: lsp-served-frameworks: ticket 4 makes `items` and `items_uncertain` private to the crate, and `claim()` in path_fixup_expansion_diff.rs reads both. It also edits sdk_import_project_path_diff.rs, common/mod.rs, lib.rs and workspace.rs. S2 reads Compile items only through `claim()`, so the rebase touches one place.
- In flight: msbuild-package-items: ticket 2 is already pushed. Its edits to Program.fs and common/mod.rs are in the `itemsMeta` op and new helpers, away from S1's two places. Ticket 4 edits item_pass.rs, reads.rs and restore_cone_reads_fixtures.txt.
- In flight: msbuild-evaluator-reads: ticket 6 (issue 1028) adds trusted output paths and may move fsproj_msbuild_corpus_diff.txt. Tickets 5, 6 and 7 edit properties/mod.rs, and ticket 5 edits executor.rs.
- In flight: msbuild-graders: tickets 3, 7 and 8 edit `Oracle::expand`, `spawn_for_sdk` and `check_target` in common/mod.rs. S1 touches none of the three.
- In flight: lsp-project-refs: ticket 1 edits lib.rs, evaluator.rs, item_pass.rs and workspace.rs, and ticket 5 edits lib.rs and workspace.rs, all in other functions.
- In flight: lsp-confirmed-values: ticket 3 edits the stamped reads in observed.rs, not the `Observer` struct. Its confirmation_table.txt may gain a check for `obj` and `bin` after S4.
- In flight: msbuild-nuget-small-answers: tickets 4 and 5 edit code in fsc.rs. S4 changes only two comments there.
- Risk: Nothing was built or run for this plan. MSBuild's answers come from issue 993's table, from its fix-up rule as path_fixup.rs ports it, and from facts recorded on the paused branch. Whether MSBuild caches the directory check inside one process is a guess that S1's first test settles.
- Risk: The reviewer is right that a gate after an undecided `<When>` stays wrong without its own fix, and S3 is that fix. I did not take the suggested three-way type for `condition::Ctx`: it would change about a dozen call sites in files other sessions are rewriting. Changing the one place that expands an operand covers the same callers, and a third the review didn't list (`condition_trust` in item_pass.rs). The cost is that conditions in `parse_fsproj` decline too. I found no unit test, snapshot or fixture that relies on them, but only a run will show it.
- Risk: The reviewer is right that `cli_properties` was left out of S1's claim, but it needs no change. Its documents hold no relative `\` that MSBuild adjusts: the ones written in an import's `Project` become `/` before expansion, the rest are escaped, and every path the properties read is absolute. S1 is worded as the resident oracle only.
- Risk: The other review points are accepted: the F# compiler's projects must not start in their own folders, the start folder is taken from the full path, S3 as it was is dropped, the manifests that can't be regenerated tonight are named, and the overlap list is longer.
- Risk: MSBuild uses one start folder for a whole build. If App is built from App's folder, its reference Lib is evaluated against App's folder, while we use Lib's. For `obj` and `bin` the two usually agree. For a folder only Lib has, a stored `Sub\x` can differ in its slash. The maintainer's ruling puts this outside the claim, and S4 writes it down.
- Risk: We answer for the disk as it is now. In a project that was never restored, `dotnet build` creates `obj/` before the evaluation that compiles, so MSBuild ends with `obj/` while we say `obj\` until it exists. The read set notices when it appears. Issue 1029's rule, to withhold answers until a restore has run, covers most of this.
- Risk: `$(MSBuildStartupDirectory)` keeps declining, though the assumption could answer it. Declining is always correct, and about five test files use the name as their example of a value we can't know. This no longer needs a decision.
- Risk: Each evaluation gains one `stat` per different relative first segment, mostly `obj` and `bin`. Creating either folder re-evaluates the project once; writing files inside them does not.
- Risk: The start folder sits on `Observer`, so a new call to `substitute_with_fs` gets it without asking. An observer with no folder declines, so forgetting to set it can't produce a wrong answer.
- Risk: More item lists become exact in projects that write `Sub\File.fs`, so the corpus manifests may move from declines to answers. Any newly committed line that differs from MSBuild means S4 is wrong and should be parked, not pinned.
- Risk: `parse_fsproj` still answers `obj\` for a project whose folder holds `obj/`. Making it decline would drop every Compile item written as `Sub\File.fs` in the F# compiler's snapshots. Only tests call it, and S2 states the rule it is held to.
- Risk: Follow-up, not in this plan: `item_pass::msbuild_spelling` and `item_spec::include_spelling` can no longer change a value, because the expansion has already rewritten every one they would. They can be deleted once the sessions editing item_pass.rs have landed.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. msbuild tests: the resident oracle evaluates each project from that project's own folder

Stage S1 of the plan for issue [993](https://github.com/WoofWare/borzoi/issues/993). Size S; tests only, pinning what we answer today.

**Claim.** Unless a test names another start, MSBuild in the resident oracle evaluates a whole project with that project's own folder as its working directory.

Closed set: the ops whose request carries `path` or `project`, sent through `Oracle::spawn`, `spawn_with_sdks_path`, `spawn_for_sdk_with_sdks_path` and `spawn_with_locale`. Those are the constructors that pass no working directory to `spawn_in_with_env`, so that is what turns the mode on. The `eval` and `expand` ops name no project and stay where the child started. `spawn_in_dir`, `spawn_in_dir_with_env` and `spawn_for_sdk` keep the start their callers choose.

Not covered: tests that start `dotnet msbuild` themselves. The seven that set `current_dir(env!("CARGO_MANIFEST_DIR"))`, and `cli_properties` in path_spelling_generative_diff.rs, stay as they are. Two of the seven must: they evaluate the F# compiler's own projects, whose global.json would refuse the host SDK. By reading, nothing any of the eight compares can turn on a relative `\`.

How: `Oracle::request` marks the request. The dispatch loop in `main` of Program.fs takes the folder of `Path.GetFullPath` of the project path, creates it if needed, sets the current directory, and restores it in a `finally`. The full path matters: for `proj/far/../../proj`, where `far` is a link, the path as spelt leads to another folder. Edit those two places only.

`MSBuildStartupDirectory` still names the child's own start. The served walk declines that name, so nothing compares it. Say so in the wrapper's doc.

**First test.** Harness: a new test in path_fixup_diff.rs, which no running session edits, on one `Oracle::spawn()` child. Two projects hold `<P>obj\</P>`; the first has an `obj/` folder beside it and the second has none. Ask for `P` in the first, in the second, then in the first again after deleting its `obj/`.

Today the answers are `obj\` all three times, because the child runs in crates/msbuild. MSBuild started in each project's folder answers `obj/`, `obj\`, `obj\` (issue 993's table gives the first two; the third is inferred from its source). The third ask also shows whether MSBuild caches the directory check inside one process. If it does, clear that cache per request or start a child per project, and say so in the commit.

**Done when.** The new test passes. Every msbuild differential passes with no product file changed and every manifest byte-identical. If a differential goes red because the walk still assumes a missing directory, keep that one test on an explicit `spawn_in_dir` of crates/msbuild, name it in the commit, and move it in S4. I expect none.

**Files.** `tools/msbuild-condition-oracle/Program.fs`, `crates/msbuild/tests/all/common/mod.rs`, `crates/msbuild/tests/all/path_fixup_diff.rs`

**Suites.** borzoi-msbuild

## 2. msbuild tests: the served walk is held to a build started in the project's own folder

Stage S2 of the plan for issue [993](https://github.com/WoofWare/borzoi/issues/993). Size M; tests only, pinning what we answer today.

**Claim.** In path_fixup_expansion_diff and sdk_import_project_path_diff, each kind of evaluation is held to one stated start:
- served (`wi` and `rd`): MSBuild started in the project's own folder, the last entry of each point's `starts`;
- supplied (`s:<start>`): MSBuild started there, as today;
- the walk that reads no disk (`pu`): MSBuild started in `cwd-empty`, which holds none of the segments.

Today the served walk is held to every start, a contract it was never going to meet. In sdk_import_project_path_diff, also evaluate with each of the three starts supplied and hold it to that start, so no coverage is lost.

Add three hand-written projects to path_fixup_expansion_diff:
- `DefineConstants` set under a condition on `<P>obj\</P>`, read through `define_constants()`;
- `AssemblyName` set the same way, read through `target_name`;
- the `<Choose>` project of S3, read at `R` and through `target_name`.

Issue 80 names the first two consumers. Only AssemblyName is covered today, in the SDK test, and it is read there as a property and not through `target_name`. No generated site has a `<Choose>`.

The walk's wrong answers wherever the project's folder holds the segment are pinned. Add no generated site: that would change the fixed seed's points and make the recorded baseline useless.

**First test.** Harness: path_fixup_expansion_diff, hand-written, project in `proj-full`: `<PropertyGroup><P>obj\</P><DefineConstants>A</DefineConstants><DefineConstants Condition="'$(P)'=='obj/'">B</DefineConstants></PropertyGroup>`. We publish the certain list `[A]`. MSBuild started in the project's folder has `B` (from issue 993's table, `P` is `obj/` there). Pin it as a wrong claim, and pin the AssemblyName and `<Choose>` projects the same way.

**Done when.** path_fixup_pins.txt is regenerated, and every line that left it is a `wi`, `rd` or `pu` claim that is right from its new start. path_fixup_baseline.txt is byte-identical, because it records main's claims and not the contract. The fresh-seed soak still uses `check_all_absent`, so it passes on today's walk. Compile items are read only through the existing `claim()`, because another session is making the fields it reads private. No product file changed.

**Files.** `crates/msbuild/tests/all/path_fixup_expansion_diff.rs`, `crates/msbuild/tests/all/sdk_import_project_path_diff.rs`, `crates/msbuild/tests/manifests/path_fixup_pins.txt`

**Deletes.**

- The rule that a served commit must match MSBuild from every start, in both files
- The pins of `wi` and `rd` claims that only some other start contradicts, and the served rows for the start `full` in SDK_WRONG_CLAIMS

**Suites.** borzoi-msbuild

## 3. msbuild: a condition decided with no file system never rests on a relative folder being missing

Stage S3 of the plan for issue [993](https://github.com/WoofWare/borzoi/issues/993). Size S; changes behaviour.

**Claim.** When a condition is expanded without a file system, an operand whose `\` turns on a relative folder is undecided. Today the folder is taken to be missing, so the condition can be decided wrongly and marked certain.

Closed set: every call of `condition::expand_for_condition` that has no observer. In a walk that follows imports there are three:
- the gates after an undecided `<When>`, in `handle_choose`;
- `reference_gate_decision` with no directory, which `arm_is_dead` calls;
- `condition_trust` with no directory, in item_pass.rs.

It also covers every condition in `parse_fsproj` and the test-only entry points. They decline there too, which is sound.

How: one branch of `expand_for_condition` stops calling `substitute` and calls the function `substitute_in_target` is today. That function and `Relative::Undecided` lose their test-only gate, and the function gets a name that fits both users. No caller changes, and no file is read that wasn't read before.

**First test.** Harness: with_imports_tests/startup_directory.rs, pure Rust, with `obj/` beside the project: `<PropertyGroup><N>obj</N><R>before</R></PropertyGroup><Choose><When Condition="'É' == 'Ê'"/><When Condition="'obj\$(N)' == 'obj/obj'"><PropertyGroup><R>taken</R></PropertyGroup></When></Choose>`.

Today the second gate comes out false, its branch is dropped, and we publish `R=before` as certain. MSBuild started in the project's folder has `taken` (inferred from the fix-up rule; S2's row checks it against the oracle). `R` must be declined.

Two twins with the same gates: an `<AssemblyName>` in the second branch must leave `target_name` unknown, and a `<ProjectReference>` there must leave the reference list uncertain.

**Done when.** The three tests pass, and fail again when the one branch is put back. S2's `<Choose>` project goes from a wrong claim to a decline. Every snapshot and manifest is byte-identical. The tests that a gate after an undecided one adds nothing to the read set, and that `n` arms cost `n` decisions, still pass.

**Files.** `crates/msbuild/src/condition.rs`, `crates/msbuild/src/properties/mod.rs`, `crates/msbuild/src/evaluator/executor.rs`, `crates/msbuild/src/with_imports_tests/startup_directory.rs`, `crates/msbuild/tests/all/path_fixup_expansion_diff.rs`

**Deletes.**

- The test-only gates on `Relative::Undecided` and `substitute_in_target`
- The comment in `decide_text` (executor.rs) that says the condition evaluator takes a relative probe to miss

**Suites.** borzoi-msbuild

## 4. msbuild: a relative path is looked for in the project's own folder, as a build started there does

Stage S4 of the plan for issue [993](https://github.com/WoofWare/borzoi/issues/993). Size M; changes behaviour.

**Claim.** Where MSBuild's path fix-up asks whether a relative first segment is a directory, an evaluation that may read the disk asks it in the folder the build is taken to start in: the project's own, or the one a test supplies. The value is then exact, for project text and for globals, environment and toolset values alike.

Closed set: every expansion made through `substitute_with_fs`, plus `unix_adjustment_rewrites` for import paths. Outside it nothing changes: `parse_fsproj` still takes a property's or item's relative probe to miss and declines a seed's, conditions with no file system decline (S3), and targets decline every relative probe.

How:
1. `Observer` gains the start folder, set by a `started_in(dir)` that keeps only a rooted path.
2. `parse_fsproj_observed` in lib.rs calls it with the supplied start, or else the project's folder. Pass the walk the same `startup_directory` as today, so `$(MSBuildStartupDirectory)` stays undecided when none is supplied.
3. `UnixPathProbe::WorkingDirectory` carries its segment. `adjust` asks `dotnet_io::directory_exists` of the folder joined with it, which puts the answer in the read set. An observer with no folder declines.
4. `unix_adjustment_rewrites` calls `adjust`, so there is one asker.
5. `test_support::evaluate_with_exists` starts its observer in `exists_dir`.

Write the assumption on `parse_fsproj_with_imports` and in crates/msbuild/AGENTS.md. It makes no claim about a build started elsewhere, such as a solution's folder or a referencing project's: MSBuild uses one start folder for the whole build.

**First test.** Harness: with_imports_tests/startup_directory.rs, pure Rust. A project with an `obj/` folder beside it: `<P>obj\</P><R>FALSE</R><R Condition="'$(P)'=='obj/'">TRUE</R>`. We answer `obj\` and `FALSE`, both certain. MSBuild run from the project's folder answers `obj/` and `TRUE` (third row of the table in issue 993).

Then, also pure Rust:
- the same project without `obj/` keeps `obj\` and `FALSE`, and its read set goes stale once `obj/` is created;
- a global `G=obj\x` read as `$(G)`, declined today, is `obj/x` with the folder and `obj\x` without it;
- a property test that ties S3 to this stage: over generated conditions on `obj\` and `seg\`, whatever `decide_without` decides with no file system is also the answer in a folder holding neither, either and both;
- in workspace.rs, a new test beside `graph_nodes_carry_the_evaluated_output_name`: a project with `obj/` beside it whose AssemblyName is `Moved` under that condition is named `Moved`. Today it gets the project file's name.

**Done when.** - path_fixup_pins.txt holds no `wi`, `rd` or `s:` line at the soaked sites (Body, Condition, Exists, Function, Item, Identity). Anything left is at the rejection-shaped sites, which issue 1779 owns.
- S2's DefineConstants and AssemblyName projects are right from the project's folder, and the SDK test shows no wrong claim, served or supplied. The `<Choose>` project still declines.
- `sweep` runs over a tree whose extra perturbation creates the missing folder. The sweep's own rule only creates a file there, which would not move the value.
- Taking out the join with the start folder fails a test.
- `bash tools/ci/corpus-sweeps.sh msbuild` has run, and every moved line went from a decline to MSBuild's answer. If the sweep can't run on the machine, the commit says so.
- The commit says that restore_cone_reads_projects.txt, crates/corpus-diff/manifests/project_corpus.txt and project_load.txt were not regenerated and may move. Only the whole-project gate checks them, and the brief says not to run it tonight.

**Files.** `crates/msbuild/src/observed.rs`, `crates/msbuild/src/lib.rs`, `crates/msbuild/src/properties/path_fixup.rs`, `crates/msbuild/src/properties/mod.rs`, `crates/msbuild/src/evaluator.rs`, `crates/msbuild/src/evaluator/item_spec.rs`, `crates/msbuild/src/evaluator/item_pass.rs (comments only)`, `crates/msbuild/src/evaluator/reads.rs (comments only)`, `crates/msbuild/src/test_support.rs`, `crates/msbuild/src/diagnostic.rs (doc only)`, `crates/msbuild/src/fsc.rs (comments only)`, `crates/msbuild/src/with_imports_tests/startup_directory.rs`, `crates/msbuild/src/with_imports_tests/project_reference_remove.rs`, `crates/msbuild/tests/all/path_fixup_expansion_diff.rs`, `crates/msbuild/tests/all/sdk_import_project_path_diff.rs`, `crates/msbuild/tests/manifests/path_fixup_pins.txt`, `crates/msbuild/tests/manifests/fsproj_msbuild_corpus_diff.txt`, `crates/msbuild/tests/manifests/restore_cone_reads_fixtures.txt`, `crates/msbuild/AGENTS.md`, `crates/lsp/src/workspace.rs (one new test)`, `docs/msbuild-unix-path-fixup-plan.md`, `docs/msbuild-reserved-seeding-plan.md`

**Deletes.**

- The assumption that a relative probe misses, wherever the disk may be read
- SDK_WRONG_CLAIMS, wrong_where_present, check_all_absent and Start::all_absent in path_fixup_expansion_diff.rs. The soak calls `check`
- The `seed_guesses` check for the served modes. Keep it for `pu`
- The section "The provenance dimension" of docs/msbuild-unix-path-fixup-plan.md, with Milestones 1 and 2
- The reason given for NameDecline::Conditional in fsc.rs's module table and doc, that the walk cannot tell every value a condition compares. The rule itself stays
- The comments in item_pass.rs, item_spec.rs and reads.rs saying that a kept `\` means MSBuild's folder is unknown. It is now MSBuild's own spelling when the build starts in the project's folder, and we still decline to use it

**Settles.** [993](https://github.com/WoofWare/borzoi/issues/993), [80](https://github.com/WoofWare/borzoi/issues/80), [79](https://github.com/WoofWare/borzoi/issues/79)

**Suites.** borzoi-msbuild, borzoi
