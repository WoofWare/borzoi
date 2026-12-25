# Port of #1128: report, round 3 (the review's three findings)

**Outcome: pushed. P1, P2 and P3 are fixed, and the LSP-level grid is added. Every required check passes (see "Checks"). Codex hasn't reviewed it; that is the coordinator's.**

## Commit

- Branch `claude/uncertain-file-is-not-entered-1128`, force-pushed.
- Commit `a4e73fbcd251c815d4e7cb0a3ee992d569da4b44`, one commit on top of `origin/main` `af1b3efa06c4527a9cb7fe3ecdfe2300de7c7c9e`.
- Started, as asked, from the coordinator's `09cd8ac`, the parent of `refs/reviews/claude/uncertain-file-is-not-entered-1128/1`, which already sat on today's `main`. I amended it, so the author line is still the coordinator's.
- The message is updated for the three fixes and ends with the `Co-Authored-By: Claude Opus 5.6` line, with no `Claude-Session` line.
- No conflicts: `main` didn't move between the fetch and the push.

## P1: a file the walk doesn't enter leaves every global's opt-out undecided

**The fix.** `judge_load_time` now calls `leave_opt_outs_undecided` (in `evaluator.rs`, beside `opt_out_globals`) for a file it doesn't enter. That puts every global of the evaluation on `locally_overridable_properties`, the caller's own included (every name in `protected` that isn't reserved).

- The globals stay read-only to the walk, which the file has already latched opaque.
- `ignores_opt_outs` is respected, as in `opt_out_globals`.
- The `ParsedProject::locally_overridable_properties` doc now says a file the walk doesn't enter puts every global there.
- The root's own `TreatAsLocalProperty` is still read as before. The decompiled `ProjectParser` never verifies the root's attributes, and only attributes outside an element's valid set reach `CheckSkipAttribute`, so no configuration can skip `TreatAsLocalProperty`.

**Codex's case, reproduced and fixed.** `workspace::tests::a_seeded_pass_with_a_file_it_does_not_enter_is_not_served_as_its_seed` is Codex's shape:

- the project targets `net10.0;net8.0`;
- it imports `i.props` only under `'$(TargetFramework)' != ''`;
- `i.props` holds a configured-away `<ext:PropertyGroup />` and imports `Local.props`, which has `TreatAsLocalProperty="TargetFramework"` and writes `net8.0`.

`served_tfm_for_project` now gives `Untrusted`. With the fix disabled it gives `Tfm("net10.0")`, and the test fails. The msbuild-level twin is `a_file_the_walk_does_not_enter_leaves_every_globals_opt_out_undecided`. It checks that `{configuration, targetframework}` are listed, and that a file the walk does enter lists none.

### The other kinds of hidden content, on `main` today: three wrong answers to file

An opt-out sits only on the root of an imported file, so the question is what hides an import. I probed with a throwaway LSP test on a clean `origin/main` (`af1b3ef`) worktree, using `Workspace::default()` and no SDK. I then checked MSBuild's answer with SDK 10.0.401 and no configuration: `dotnet msbuild Sample.fsproj -p:TargetFramework=net10.0 -getProperty:TargetFramework`.

In every case `Local.props` is:

```xml
<Project TreatAsLocalProperty="TargetFramework"><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>
```

and `Sample.fsproj` is:

```xml
<Project><PropertyGroup><TargetFrameworks>net10.0;net8.0</TargetFrameworks></PropertyGroup>IMPORT</Project>
```

| IMPORT | `main` serves | MSBuild (SDK 10.0.401) ends at |
|---|---|---|
| `<Import Project="$([System.Environment]::GetEnvironmentVariable('BORZOI_PROBE_NONE'))Local.props" Condition="'$(TargetFramework)' != ''" />` | `Tfm("net10.0")` | `net8.0` |
| `<Import Project="Local.props" Condition="'$(TargetFramework)' != '' and 'É' == 'é'" />` | `Tfm("net10.0")` | `net8.0` |
| `<Import Project="$([System.Text.RegularExpressions.Regex]::Replace('Xocal.props', 'X', 'L'))" Condition="'$(TargetFramework)' != ''" />` | `Tfm("net10.0")` | `net8.0` |

These are wrong answers on `main`:

- an import path the walk can't compute (a property function it doesn't evaluate);
- an import gate the walk can't decide.

In each case the file isn't walked and the opt-out is never seen. `tfm_policy::reseed_outcome` reads only `locally_overridable_properties` and never `hidden_content`, so it takes the seed as read-only. `treat_as_local_diff` doesn't catch this, because it excuses an evaluation with hidden content (its `saw_all`). As you asked, I haven't fixed these here.

The same probe, for the rest:

- **Already declined:** `$([MSBuild]::ValueOrDefault('', 'Local.props'))`, a wildcard `Loca*.props`, and a top-level `<Sdk Name=…/>` element all serve `Untrusted`, as does the plain import (opt-out seen).
- **Can't hide an import:** an unsupported `<Choose>`. `When` and `Otherwise` take only `PropertyGroup`, `ItemGroup`, `Choose` and `ItemDefinitionGroup` (decompiled `ProjectParser`).
- **Out of domain:** an import that fails to load (malformed XML, or a missing file MSBuild reaches) makes MSBuild reject the project.
- **Not settled:** `<Import Project="Sdk.props" Sdk="Probe.Sdk" …/>` served `Tfm("net10.0")`, but only because no SDK resolves in that test, for MSBuild either. A custom SDK MSBuild resolves (an `msbuild-sdks` package) and the LSP doesn't would be the same shape. I didn't test it.

## P2: a clean file costs what it does on `main`

`judge_load_time` now runs `first_violation(root, false)` first, as `main` does:

- **No violation:** the file is entered. That is one loader pass, and the disk isn't asked about a configuration.
- **First violation relaxable, or unsure:** `first_skippable` runs. The configuration check (`parse_configuration_may_apply`) is asked only if that finds something.
- **First violation sure and not relaxable:** the result is as before. MSBuild refuses the file at that violation whatever a configuration skips, and `first_skippable` would have returned `None` there anyway.

The rest of `main`'s logic follows unchanged.

The loader now counts its passes in tests (`loader::passes()`, a `cfg(test)` thread-local, bumped by `first_violation` and `first_skippable`). The new test `a_file_that_breaks_no_rule_costs_one_loader_pass_and_no_configuration_query` evaluates an entry with two clean nested imports through the reference entry point. It does so with no configuration, one beside, and one above, and asserts:

- exactly 3 passes;
- no `Directory.Parse.config` read in `read_set`.

Under round 2's order (`first_skippable` first, unconditionally), the same tree costs 6 passes (mutation (d)). I didn't take a timing.

## P3: the open file's diagnostic names the construct and the cause

A new `DiagnosticKind::MaySkipUnderParseConfiguration { construct: LoadTimeError }` replaces the `UnsupportedConstruct { element }` that `judge_load_time` used to push. The loader's relaxed pass now keeps the whole first skipped `Violation`, not only its span, so the attribute is named.

For `<PropertyGroup ext:Condition="false">` in the open project file, the LSP now says:

> this file holds an attribute `ext:Condition` that `<PropertyGroup>` does not take. MSBuild skips such an element or attribute where a `Directory.Parse.config` or `MSBUILD_PARSE_CONFIG` lists it, and refuses the file where none does; I don't read that list, so I didn't read the file

For an import, the warning at the `<Import>` is unchanged. It comes from the coordinator's `FileNotEntered` rendering.

- `project_deferral` and corpus-diff render the new kind too.
- The msbuild test `a_file_a_parse_configuration_may_skip_some_of_is_not_entered` now pins the construct for each of its four files, in both walkers and as an import, including `UnrecognizedAttribute { element: "PropertyGroup", attribute: "ext:Condition" }`.
- The LSP test `fsproj_diagnostics::tests::a_file_a_parse_configuration_may_skip_some_of_says_why_it_was_not_read` checks the entry message and the import warning.

## The grid at the level of what the LSP serves

The new `crates/lsp/tests/all/parse_configuration_served_diff.rs` runs on the released SDK 11 (`BORZOI_DOTNET_ROOT_SDK11_RELEASE`, 11.0.100, pinned by `global.json`). It has 16 cells: 4 nested kinds × 2 gates × 2 placements.

**The tree.** An SDK-less `App.fsproj` targets `net11.0;net10.0` and imports `i.props`. The import is either unconditional or behind `'$(TargetFramework)' != ''`, which only the seeded pass sees. `i.props` holds `<ext:PropertyGroup><DefineConstants>WRONG…`, which a `Directory.Parse.config` (beside the project or above it) lists, and imports `nested.props`. `nested.props` holds one of:

- an opt-out: `TreatAsLocalProperty="TargetFramework"`, writing `net10.0`;
- a property: `DefineConstants` = `NESTED`;
- an item: `Compile Include="Nested.fs"`;
- an SDK: `<Project Sdk="Microsoft.NET.Sdk">`. The probe showed it moving `DefineConstants` from empty to `TRACE;DEBUG`.

**What it compares.** The LSP side is a real `Workspace` on that root. Its served answers are:

- `served_tfm_for_project`;
- the `Certain` defines from `project_evaluation`;
- the Compile order of `SemanticState::parses_for_project`.

MSBuild runs `dotnet msbuild -t:BorzoiNop` (so the build path reads the configuration) with the server and node reuse off. It gets the workspace's `build_properties()`, plus `-p:TargetFramework=<served>` wherever a TFM is served, and reports `TargetFramework`, `DefineConstants` and `Compile`'s `FullPath`. MSBuild must load every cell.

**What it asserts.**

- Any committed answer MSBuild doesn't give is wrong.
- Each cell's served answers are pinned: every cell serves `Untrusted`, no certain defines and no fold.

**Results.** Passes; 16 cells in about 2 s on 4 threads. With the P1 fix disabled, 10 of 16 cells fail:

- both opt-out inner-build cells with a wrong answer: `serves the TFM net11.0, and MSBuild seeded with it ends at net10.0`;
- the other six inner-build cells only against the pin.

**The cost.** P1 discards the seeded pass for *every* file not entered in it, whatever it imports, so the inner build's TFM is withheld even where the nested file only writes a property. That is the rule as given: every global's opt-out is undecided.

## Checks (head `a4e73fbcd251c815d4e7cb0a3ee992d569da4b44`)

All commands ran through `nix develop --command`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`. Logs are in the session scratchpad (`run3/`).

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo test -p borzoi-msbuild -- --nocapture` | pass: 2108 passed, 0 failed, 45 ignored (1605 s). The metadata grid printed `6728 orders exact, 664 projects MSBuild rejects`, and xml:space printed `465 loaded by MSBuild, 760 values committed`, both as in round 2 |
| `cargo test -p borzoi` | pass: 1939 passed, 0 failed, 32 ignored (1035 s), the new `parse_configuration_served_diff` among them |
| `cargo test -p borzoi-corpus-diff --lib` | pass: 103 passed, 1 ignored |
| `cargo test -p borzoi-oracle-harness --lib` (for the `boundaries.tsv` row) | pass: 255 passed, 4 ignored |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi -p borzoi-corpus-diff -p borzoi-oracle-harness` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | pass |
| `bash tools/ci/corpus-sweeps.sh msbuild lsp` | pass (1010 s). Steps: msbuild-corpus, sdk-chain-attribution, hostile-text-soak, element-contents-soak, definitions-soak, lsp-parser-corpus, path-equal-buffers, xml-doc-shipped, xml-doc-source, inheritdoc |

No manifest moved, and `git status` was clean after the run.

## Mutations

Each was put in, run, and then restored; the tree was clean afterwards.

The script is in the scratchpad (`mut3.sh`). Each mutation ran these tests:

- the msbuild lib tests matching `rejection`, and `import_group_with_unknown_child`;
- `--test all parse_configuration_diff::` (msbuild);
- the three LSP unit tests;
- `--test all parse_configuration_served_diff::`.

| Mutation | Caught by |
|---|---|
| (a) The not-entered branch is disabled (`if false && …`): `main`'s behaviour | 4 msbuild unit tests (`import_group_with_unknown_child_flags_unsupported_construct`, `a_file_a_parse_configuration_may_skip_some_of_is_not_entered`, `a_file_the_walk_does_not_enter_leaves_every_globals_opt_out_undecided`, `a_rule_a_parse_configuration_may_relax_is_claimed_only_where_none_can_apply`); `parse_configuration_diff`; `fsproj_diagnostics::…says_why_it_was_not_read`; `parse_configuration_served_diff` |
| (b) `first_skippable` stops at an unsure violation (`past_unsure: false`) | only `a_file_a_parse_configuration_may_skip_some_of_is_not_entered`. Neither grid has a cell with an unsure violation before the skippable construct |
| (c) `leave_opt_outs_undecided` is not called (P1) | `a_file_the_walk_does_not_enter_leaves_every_globals_opt_out_undecided`; `workspace::…a_seeded_pass_with_a_file_it_does_not_enter_is_not_served_as_its_seed`; `parse_configuration_served_diff` (10 of 16 cells, as above). `parse_configuration_diff` passes: it grades the walk, not what is served |
| (d) Round 2's cost (P2): `first_skippable` and the configuration check run first, for every file | only `a_file_that_breaks_no_rule_costs_one_loader_pass_and_no_configuration_query`: `None: one pass for each of three files`, left 6, right 3 |

`git status` was clean after each one.

## Not checked

- `bash tools/ci/project-corpus-gate.sh`.
- `MSBUILD_PARSE_CONFIG` placement in the LSP grid. The LSP takes its environment from the process, and setting a process variable in a parallel test binary isn't safe. The msbuild grid covers that placement at the walk's level.
- A custom SDK that MSBuild resolves and the LSP doesn't, as a hider (see P1).
- SDK 11.0.100-rc.1, a solution or traversal build, and macOS.

## Reviewer notes

1. **The three `main` defects in the P1 table** are for you to file. They share a root: `reseed_outcome` trusts `locally_overridable_properties` without asking whether content was hidden. One fix for the class would be to treat any `hidden_content` in the seeded pass as `Overridable`, which is what this change does for the one kind it introduces.
2. **The traversal gap from round 2 still stands.** The configuration comes from the build's starting directory, not the evaluated project's ancestors.
3. **Round 2's attribute-only cost stands.** A file whose only skippable thing is an attribute is not entered where a configuration may apply. P1 makes that cost reach the TFM in a seeded pass too.
4. **`count_pass` costs nothing outside tests.** It is an empty function, and the counter exists only under `cfg(test)`.
