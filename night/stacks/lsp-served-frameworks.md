# Which inner build is served, and the Compile list as a verdict

Stack `lsp-served-frameworks`. Branch: `claude/night/lsp-served-frameworks`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** **Converted today.** `crates/verdict` has `Verdict` and `Lookup`, with laws and a source pin. Three lookups use them: `ParsedProject::define_constants()`, `ParsedProject::project_references()` (both folded into the served build in `lsp/src/workspace.rs`) and sema's `attribute_candidate`. `PropertyRead`, `ItemMetadataValue`, `BaseEdge` and `StaticLookup` already keep "absent" and "can't tell" apart in enums of their own, so they stay.

**What is wrong.** I read the code and ran nothing.
- Inference reads a type by dotted path from an index where the first assembly listed wins. `lookup_type_if_certain` checks for dropped types but not for two assemblies declaring the same path. A member access on a property of such a type can bind the other assembly's member.
- Member completion reads the same index with no check at all.
- `tfm_choice` seeds the first entry of `TargetFrameworks` even when the evaluator says the value may be wrong. The LSP can then serve an inner build MSBuild doesn't have.
- An assembly env claims to be complete until the host corrects it (1782).
- The Compile list is a public value beside a public flag, and the LSP sets that flag on a copy to say something the evaluator didn't.

**What changes.** The three wrong answers become declines, each with a grader stage before it or a failing test. The env is told what it lacks when it is built. The Compile list becomes a verdict and its raw fields go private. Then a test lists every remaining `Option` or `bool` lookup with a written reason, and sema's unread public methods are removed.

**What I cut after the review.** I cut four pieces with no wrong answer behind them:
- the three-valued `type_at`: all four of its callers decline on `None` and none reads the difference;
- hiding the raw property values;
- the verdict over the facts read off the documents;
- the half of 1120's scan that asks for a grader.

**Which of the six are worth doing now.**
- **1782:** all of it, and it closes.
- **1112:** the Compile list only.
- **1120:** sema's half of the reader check.
- **1122, 1123 and 1124:** not now.

1121 itself stays open. It can close when 1778 has removed the rows marked `raw` for the resolver, 1112's rest is done, and the maintainer accepts a test in place of a clippy failure.

**Watch out for:**

- In flight: 1779 (delete possible rejections): it edits `ParsedProject`, `evaluator.rs`, `project_deferral.rs` and several of the msbuild tests in `compile-private`. If its branch exists, start `compile-verdict` from its tip. If not, go ahead, but leave `rejection`, its docs and `rejection.rs` alone.
- In flight: 1781 (delete the package capture): it removes six fields of the same struct. Don't convert, rename or re-document them here.
- In flight: The LSP's stamps and caches (1770, 1771, 1768, 1730, 1667, 1277, then PR 1243): they edit `semantic.rs` and `workspace.rs`. `env-missing` changes the signature of `build_env_from_dll_paths`, and `compile-verdict` changes `workspace.rs`, so expect conflicts. Neither touches stamps, read sets or cache keys.
- In flight: 1778 (one ordered list of contributors): it should start from `env-missing` and `contested`. This plan leaves every raw index read under `crates/sema/src/resolve/` alone and lists them for it.
- In flight: PRs 1787 and 1795 touch msbuild but none of the types here. No wait is needed.
- Risk: I read the code and ran nothing. The wrong answers behind `contested` and `tfm-plural` come from following the code, so each has a grader stage first. If a grader shows no wrong cell, drop the change and keep the grader.
- Risk: I left the reviewer's fix aside in one place. For a path whose only type is internal they asked for a third cause and a decline. No other type could be meant there, so I found no wrong answer to prevent, and it answers as today. An internal type beside a public one does decline, as `sole_type_referenced` already does. No new cause is needed.
- Risk: `contested` could cost real answers where a package carries an internal copy of a public type, as older packages do for some BCL types. The corpus manifests and the whole-project gate are the check, and both need .NET.
- Risk: Overload arguments keep their own check in `overload.rs`. It catches two public types of one path and a dropped type, but not an internal type listed first, nor a type compiled to that name under another source name. That is the same kind of wrong answer and isn't fixed here. File it when `contested` lands.
- Risk: `tfm-plural` costs a consumer every assembly answer when a project it references has a doubted plural, even if the restored framework is right. The grid pins that cost, and the whole-project gate shows whether real code pays it.
- Risk: `tfm-plural` makes the `.fsproj` buffer's diagnostics read the outer build, where they read a wrong inner build today. Both are wrong, and 1233 is the fix. Don't fix it inside this stage.
- Risk: Between `compile-verdict` and `compile-private` the raw flag is still public but no longer says that an inner build was discarded. A new reader added in that gap would be wrong and nothing would stop it, so do the two back to back.
- Risk: Most stages can be written and first tested on a machine without .NET. The preserving ones are proved only by manifests whose sweeps need .NET, so run those sweeps before relying on a stage as preserving.
- Risk: `env-missing` and `compile-private` each edit 25 to 31 files, mostly tests. Do each in one sitting. `env-missing` and `contested` also share `assembly_env.rs`, in different functions.
- Risk: The inventory's reasons are prose that no test can check. A wrong `decline` or `held` label would hide the kind of bug 1121 is about, so a reviewer should read the `raw` and `decline` rows rather than skim them.
- Risk: `compile-verdict` leaves the "no specific cause was recorded" message alone on purpose. The new verdict carries the cause, so 1180 becomes a small follow-up.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. lsp tests: which inner build is served, held to the frameworks MSBuild declares

Stage tfm-grid of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size M; tests only, pinning what we answer today.

**Claim.** Over a closed grid, the target framework the LSP serves a project under is one MSBuild's `TargetFrameworks` holds, or none; and so is the framework it gives that project as a node when another project references it. The grid crosses the plural's first write (absent, `net9.0;net10.0`) with a second write of `net8.0;net10.0` under each gate: none, true, false, `'$(TargetFramework)' == ''`, on a name the walk refuses, on a name behind an import it can't follow. Each cell is asked on its own and through a consumer restored against each of the three frameworks. Cells that are wrong today are pinned as wrong.

**First test.** New group `served_framework_grid`. Each cell states MSBuild's answer as data. One test compares the LSP with that column and is pure Rust: it reads `served_tfm_for_project`, the defines verdict of `project_evaluation`, and the node's framework and edges from `project_graph_with_producer_tfms`. A second test holds the column to MSBuild through the condition oracle's `project` op, which the LSP's test support already drives.

Smallest wrong cell: `<Tfms>net8.0</Tfms><Pick>$(Tfms.Substring(0))</Pick><TargetFrameworks>net9.0;net10.0</TargetFrameworks><TargetFrameworks Condition="'$(Pick)' == 'net8.0'">net8.0;net10.0</TargetFrameworks>`, with a define `NINE` gated on `net9.0`.

From the code, today the walk skips the second write, doubts the property, and `tfm_choice` still seeds `net9.0`, so `NINE` is a certain define. MSBuild's list is `net8.0;net10.0`, so no `net9.0` build exists (inferred from `Substring(0)` being the identity; the oracle test confirms it). Give the group a `not-applicable` row in `boundaries.tsv`: it is a closed table.

**Done when.** Both tests pass with the wrong cells listed. The cell gated on `'$(TargetFramework)' == ''` is recorded as served today. For each consumer cell the node's framework and edges are pinned. If the refused-name cell turns out not to be wrong, drop `tfm-plural` and keep the grid.

**Files.** `crates/lsp/tests/all/served_framework_grid.rs`, `crates/lsp/tests/all/main.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi, borzoi-oracle-harness

## 2. lsp: a doubted TargetFrameworks serves no inner build

Stage tfm-plural of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size S; changes behaviour.

**Claim.** `tfm_choice` seeds a framework only from a plural the evaluator doesn't doubt. Where `plural_untrusted` holds, the choice is `PluralUnknown`, whether or not the walk holds a list: the Compile items, defines and references are withheld and no framework is named. Covers both callers of `tfm_choice`.

The cost, stated: a project that references one with a doubted plural loses that reference even where the framework it restored is right. The node becomes `Unresolved`, so the consumer's env is incomplete and declines. Not claimed: that the `.fsproj` buffer's own diagnostics say so, which is 1233.

**First test.** Remove the refused-name cell from the known-wrong list. It fails: we serve `net9.0` and MSBuild has no such build. After the change we serve none.

The fix is to ask `plural_untrusted` before taking the first entry in `tfm_choice`. No new type is needed. Update the docs that say the plural's provenance isn't asked: on `tfm_choice`, on `tfm_untrusted`, and on `EvaluatedProject::tfm_untrusted`.

The cell gated on `'$(TargetFramework)' == ''` must keep its answer. By the code an undefined `TargetFramework` is an exact read, so that plural is trusted. The `msbuild-trust-audit` skill says it is unpinned by construction, so trust the grid over both and correct the skill's entry 11.

**Done when.** The grid's known-wrong list is empty, and the consumer cells that changed are the ones the claim names. `unseeded_outer_gated_plural_still_intersects_edges`, `stale_producer_tfm_seed_is_not_injected` and the other multi-target tests in `workspace.rs` pass unchanged. The whole-project gate and `project_load.txt` lose no project. If one is lost, stop: its plural is doubted for a reason this plan didn't foresee, and that needs its own look.

**Files.** `crates/lsp/src/tfm_policy.rs`, `crates/lsp/src/workspace.rs`, `crates/lsp/tests/all/served_framework_grid.rs`, `.claude/skills/msbuild-trust-audit/SKILL.md`

**Deletes.**

- The wrong cells of `tfm-grid`

**Suites.** borzoi, borzoi-corpus-diff

## 3. msbuild, lsp: the Compile list is served as a verdict

Stage compile-verdict of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** The LSP and corpus-diff read the Compile items from the served evaluation, as a `Verdict` whose `Unknown` says either the evaluator's recorded causes or that the list belongs to a discarded inner build. Nothing outside `borzoi-msbuild` reads `items_uncertain` or the two cause lists. Covers the Compile axis only. The fields stay public until the next stage.

**First test.** Extend `served_verdicts_decide_as_the_flags_did` in the deferral tests, pure Rust. Over the evaluator's two states and the served-build states, the new verdict is `Certain` exactly where the flag is false after `discarded_inner_build` today. It fails to compile today because `ProjectEvaluation` has no Compile verdict. The reference is today's flag; there is no outside tool.

Add `ParsedProject::compile_items()` and a `compile_items` field on `BestGuess`. Fold the first in `served_evaluation` as `served_defines` does: the evaluator's doubt first, then the discarded build.

The deferral tests build their states by writing the flag and the cause lists. Give `served_evaluation_for_tests` a Compile-doubt parameter, as it has `defines_doubt`, and use that in place of the writes. `a_structural_reference_deferral_borrows_the_compile_cause` records Compile causes on a project whose Compile list is certain. The evaluator never does that, since each recorded cause also raises the flag, so the test must doubt the Compile verdict too. That doesn't loosen it.

In corpus-diff, take the verdict from `workspace.project_evaluation(project)`, as the defines are, never from `parsed.compile_items()`: the clippy ban lives in the LSP's own config and doesn't reach that crate. Add a test to `project_resolution.rs`: a project whose `TargetFrameworks` is `$(Tfms.Substring(0))` is still skipped as `LoadSkip::ItemsUncertain`.

Keep the message for a discarded build as it is ("no specific cause was recorded"): 1180 changes that wording. `enumerate_project` lists an uncertain project's files so each can be diagnosed on its own, so it reads `best_guess()` and says why.

**Done when.** `rg 'items_uncertain|compile_item_uncertainties|compile_condition_uncertainties' crates/lsp crates/corpus-diff` finds only comments and test names. `crates/lsp/clippy.toml` bans the evaluator's own `compile_items` outside `served_evaluation`, and the test in `observed.rs` names it. The new corpus-diff test fails if the read there is changed to the evaluator's own verdict. Every msbuild and LSP manifest is byte-identical.

**Files.** `crates/msbuild/src/lib.rs`, `crates/lsp/clippy.toml`, `crates/lsp/src/observed.rs`, `crates/lsp/src/workspace.rs`, `crates/lsp/src/project_deferral.rs`, `crates/lsp/src/project_deferral/tests.rs`, `crates/lsp/src/semantic.rs`, `crates/lsp/src/handlers/workspace_diagnostic.rs`, `crates/corpus-diff/src/lib.rs`, `crates/corpus-diff/tests/project_resolution.rs`

**Deletes.**

- `workspace::discarded_inner_build`, which sets the flag on a copy of the evaluation

**Suites.** borzoi-msbuild, borzoi, borzoi-corpus-diff

## 4. msbuild: the raw Compile fields are private to the crate

Stage compile-private of the plan for issue [1121](https://github.com/WoofWare/borzoi/issues/1121). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** `items`, `items_uncertain`, `compile_item_uncertainties` and `compile_condition_uncertainties` can't be read outside `borzoi-msbuild` except through `compile_items()` or `best_guess()`, which clippy bans without a reason in msbuild and the LSP.

**First test.** No new test: the compiler is the check. Make the fields `pub(crate)` and build every target, which finds any file this list misses.

In the integration tests, read the verdict where the test grades a commit. Where it checks the walk's own list, go through one helper in `tests/all/common` that holds the single `#[expect]` for `best_guess()`. In the LSP's tests and examples, take the served verdict from `project_evaluation` wherever the project came from a `Workspace`: `Workspace::project` returns the evaluator's own view, which doesn't know about a discarded build.

**Done when.** The four fields are `pub(crate)`. No test grades less than before: each one that skipped an uncertain project still skips the same ones. The skill's entry 12 no longer lists `items` among the fields with no trust attached. Every msbuild and LSP manifest is byte-identical.

**Files.** `crates/msbuild/src/lib.rs`, `crates/msbuild/clippy.toml`, `crates/msbuild/tests/all/common/mod.rs`, `crates/msbuild/tests/all/common/compile_order.rs`, `crates/msbuild/tests/all/all_projects_property_diff.rs`, `crates/msbuild/tests/all/fsproj_compile_order_generative_diff.rs`, `crates/msbuild/tests/all/fsproj_corpus.rs`, `crates/msbuild/tests/all/fsproj_extract.rs`, `crates/msbuild/tests/all/fsproj_glob_case_generative_diff.rs`, `crates/msbuild/tests/all/fsproj_global_perturbation_diff.rs`, `crates/msbuild/tests/all/fsproj_item_escape_generative_diff.rs`, `crates/msbuild/tests/all/fsproj_msbuild_corpus_diff.rs`, `crates/msbuild/tests/all/fsproj_msbuild_diff.rs`, `crates/msbuild/tests/all/fsproj_sdk_default_compile_diff.rs`, `crates/msbuild/tests/all/fsproj_sdk_import_graph_generative_diff.rs`, `crates/msbuild/tests/all/gate_axis_agreement_grid.rs`, `crates/msbuild/tests/all/glob_msbuild_diff.rs`, `crates/msbuild/tests/all/item_expression_separator_grid.rs`, `crates/msbuild/tests/all/path_fixup_baseline.rs`, `crates/msbuild/tests/all/path_fixup_expansion_diff.rs`, `crates/msbuild/tests/all/restore_cone_census.rs`, `crates/msbuild/tests/all/sdk_import_project_path_diff.rs`, `crates/msbuild/tests/all/startup_directory_diff.rs`, `crates/msbuild/tests/all/taint_closure_metamorphic.rs`, `crates/lsp/src/workspace.rs`, `crates/lsp/src/sdk_discovery/tests.rs`, `crates/lsp/examples/edit_counts.rs`, `crates/lsp/examples/eval_counts.rs`, `crates/lsp/tests/all/csharp_sidecar_bundled_e2e.rs`, `crates/lsp/tests/all/evaluation_cutoff.rs`, `.claude/skills/msbuild-trust-audit/SKILL.md`

**Deletes.**

- Public access to the four fields. Make them `pub(crate)`, as 1232 did for the defines, so the crate's own unit tests don't change

**Suites.** borzoi-msbuild, borzoi
