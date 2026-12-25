# Port of #1128: report, round 2 (narrower rule)

**Outcome: pushed. Every required check passes (see "Checks"). Not reviewed by codex; the coordinator does the review.**

## Commit

- Branch `claude/uncertain-file-is-not-entered-1128`, force-pushed.
- Commit `5b1a0f084a9bf13fd4c99fcf513cecce30f57f17`, one commit on top of `origin/main` `c20054fe95f3645e6367588aa68f793f4dc6c05e`.
- Message: "msbuild: a file a parse configuration may skip some of is not entered (#1128)", ending with the `Co-Authored-By: Claude Opus 5.6` line and no `Claude-Session` line.
- It replaces round 1's `76f6176`. Intermediate pushes were `603394d` and `113cf18`, both on `f34fcc4`.
  - `113cf18` added a `#[test]` attribute that the renamed unit test had lost. Workspace clippy caught it as dead code, so the test had not been running.
  - `main` then moved by four commits (#2085–#2088), which touch five of the same files. The rebase applied without conflict, and every check below was rerun on the rebased head.

## Conflicts

The restart cherry-picked round 1's port onto `main` without conflict, and the rebase onto `c20054f` was also clean. Round 1's report lists the conflicts against the original overnight commit and how they were resolved; that resolution is carried unchanged: `FileEntry` gating in `evaluator.rs`, `FileNotEntered` in both uncertainty enums, and the render arms.

## The rule

In `judge_load_time` (`crates/msbuild/src/evaluator/rejection.rs`), where `parse_configuration_may_apply` holds (unchanged from `main`) and the file holds anything a parse configuration could skip, the file is not entered:

- The diagnostic is `UnsupportedConstruct` naming the innermost element around the first skippable span.
- The skip is `mark_structural_skip(FileNotEntered { file }, span)`, which hides the file's content.

Every other case runs `main`'s code verbatim:

- an unsure violation of another kind withdraws nothing (#1779, #1893);
- a sure violation where the reach is certain is still claimed as a rejection.

"Holds anything it could skip" looks at the whole file. `loader::first_skippable` runs the loader in relax mode. In that mode it records the first relaxable violation (`OnceCell`) and carries on, and it also reads past unsure violations (`past_unsure`). An unsure violation, such as an item-definition metadatum `a@(b`, therefore cannot hide a skippable element that comes after it. A file with a sure violation that no configuration relaxes yields `None` here, so `main`'s path claims the rejection.

### What SDK 11 reads, measured

I decompiled `Microsoft.Build.dll` from SDK 11.0.100 (ilspycmd) and probed `dotnet msbuild` with `MSBUILDUSESERVER=0`, `DOTNET_CLI_USE_MSBUILD_SERVER=0` and `-nr:false`.

- **Where the configuration comes from:**
  - A build reads the nearest `Directory.Parse.config` above the directory of the project it **starts from** (`GetPathOfFileAbove`, nearest file only).
  - It also reads every file `MSBUILD_PARSE_CONFIG` names, split on the path separator.
  - `-getProperty` or `-getItem` with no target reads only `MSBUILD_PARSE_CONFIG`. The CLI passes the directory only on the build path.
  - `MSBUILD_DISABLE_PARSE_CONFIG` turns both off.
- **What it can skip:** `(element, name)` pairs under `IgnoreAttributes` or `IgnoreChildren`, matched OrdinalIgnoreCase against qualified names. The configuration belongs to the `ProjectCollection`, so it covers every file the evaluation loads.
- **SDK 10 (10.0.112, 10.0.401) and SDK 8 (8.0.131, 8.0.425)** read neither source, and refuse such files with MSB4067. The string `Directory.Parse.config` appears in the SDK DLLs of 11.0.100 and 11.0.100-rc.1 only.
- **What SDK 11 cannot skip:**
  - Children of `PropertyGroup` and `ItemGroup`: they are always read as properties and items (MSB5016 for `ext:P`).
  - A child of `Target`: it is a task and loads. Only a task's children (key `Task`) and attributes are skippable.

The `loader.rs` module doc, `Violation::relaxable`, `parse_configuration_named` (`evaluator.rs`), the `FileNotEntered` and `parse_configuration_may_apply` docs, and three test comments (`tests.rs`, `with_imports_tests/rejection.rs`) said no SDK reads these files. They now state the measurement above with its versions.

## Tests against real MSBuild, both ways

The new `crates/msbuild/tests/all/parse_configuration_diff.rs` holds 312 cells:

- **13 kinds:**
  - prefixed element under `Project`;
  - prefixed import;
  - `ext:Condition` on `PropertyGroup`, on a property, on `ItemGroup` and on `Target`;
  - `ext:Exclude` on an item;
  - case-variant `condition` on `PropertyGroup`;
  - case-variant `exclude` on an item;
  - a task's child `ext:Thing`;
  - `ext:P` under `PropertyGroup`, `ext:Compile` under `ItemGroup` and `ext:Thing` under `Target`, the elements SDK 11 cannot skip.
- **6 placements:**
  - none;
  - beside the project;
  - in a directory above it;
  - named by `MSBUILD_PARSE_CONFIG`;
  - a configuration naming something else;
  - a directory named `Directory.Parse.config`.
- **Where the construct is:** in the entry project or in an imported file.
- **Two SDKs:** released SDK 11 (`BORZOI_DOTNET_ROOT_SDK11_RELEASE`) and the default root (SDK 10).

Each cell runs `dotnet msbuild p.proj -nr:false -t:BorzoiNop -getProperty:P,After,Last -getItem:Compile` with the server and node reuse off, and asserts three things:

1. **No answer differs from MSBuild's.** No rejection is claimed where MSBuild loads, and every exact property and certain Compile list equals MSBuild's.
2. **MSBuild's load verdict matches the pin.** SDK 11 loads a skippable kind only where the placement's configuration names it; everything else is refused.
3. **The walk enters exactly where it should.** It is not entered iff the kind is skippable and some configuration may apply.

**The oracle cannot be used here, and I did not use it.** `tools/msbuild-condition-oracle` builds `new ProjectCollection()` without a `parseConfigDirectory`, so it never reads `Directory.Parse.config`. Only `MSBUILD_PARSE_CONFIG` reaches it. The test therefore spawns `dotnet msbuild` per cell, which takes about 21 s across 8 threads.

**Under `main`'s behaviour the grid fails with 18 wrong answers**, all on SDK 11. They are the prefixed element and the prefixed import, in the project and in an import, under Beside, Above and Environment. In each, `P` reads `Value("wrong")` where MSBuild's is `right`, and the Compile list includes `wrong.fs`.

## Cost of the rule

- **Attribute-only files decline where `main` was right.** The prefixed and case-variant attributes (`ext:Condition`, `condition`, `ext:Exclude`, `exclude`) gave no wrong answer on `main`, because the walk does not read `ext:Condition` or `condition` as `Condition` either. Where a configuration may apply, a file holding only such attributes is now not entered, and `main` answered it correctly. The rule as specified asks for this. Narrowing it to skippable *elements* would recover these cells, and I have not done so.
- **Without a configuration, nothing is lost.** The metadata grid (`fsproj_compile_order_generative_diff::a_metadatum_leaves_the_order_msbuild_gives`) passes unchanged with `metadata grid: 6728 orders exact, 664 projects MSBuild rejects`, the same as `main`. The xml:space census reads `465 loaded by MSBuild, 760 values committed`, also the same as `main`. Every exact sweep manifest in `corpus-sweeps.sh msbuild lsp` passed unmoved, so no manifest changed.

## LSP re-evaluation

`classify_change` files `Directory.Parse.config` (a `.config`) as Ignored, but every recorded read is confirmed in each generation without an event, absences included. The new test `workspace::validation::parse_configuration_moves_are_seen_without_an_event` covers this:

- It puts a configuration absent, naming the construct, or naming something else in `repo/App/` and in `repo/`.
- It runs every transition on a warm workspace with no event, and compares the rejection, the hidden content and `P` against a fresh workspace.
- It asserts that 8 of the 12 transitions move the answer, so the test is not vacuous.

## The pure walker

`parse_fsproj`, through `pure_walk`, cannot look for a configuration, so for it `parse_configuration_may_apply` is always true. The cost is that every file holding a skippable construct is not entered, even where no configuration exists. With no configuration, MSBuild refuses such a file (SDK 10 always, and SDK 11 unless configured), which is out of domain, so no answer is lost.

Nothing outside tests uses the pure walker. Its callers are the msbuild crate's own tests, `target_frameworks.rs` tests, and the test modules of `lsp`'s `workspace.rs`, `sdk_language.rs` and `project_deferral/tests.rs`. The LSP evaluates through `parse_fsproj_with_imports`.

## Checks (rebased head `5b1a0f084a9bf13fd4c99fcf513cecce30f57f17`)

All commands ran through `nix develop --command`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`. The logs are in the session's scratchpad (`run2/`).

| Check | Result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo test -p borzoi-msbuild -- --nocapture` | pass: lib 1660 passed; `all` 445 passed, 45 ignored; doc 1 passed (includes `parse_configuration_diff`, the metadata grid at 6728 exact / 664 rejected, xml:space 465 / 760) |
| `cargo test -p borzoi` | pass: lib 1158 passed, 2 ignored; `all` 769 passed, 28 ignored; others pass (includes `parse_configuration_moves_are_seen_without_an_event`) |
| `cargo test -p borzoi-corpus-diff --lib` | pass: 103 passed, 1 ignored |
| `cargo test -p borzoi-oracle-harness --lib` | pass: 255 passed, 4 ignored (covers the `boundaries.tsv` row) |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi -p borzoi-corpus-diff -p borzoi-oracle-harness` | pass |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | pass |
| `bash tools/ci/corpus-sweeps.sh msbuild lsp` | pass, no manifest moved (tree clean afterwards) |

The run on `603394d` before the rebase had the same results, except that workspace clippy failed on the missing `#[test]`. After fixing it, clippy, `fmt --check` and `cargo test -p borzoi-msbuild --lib` (1660 passed) passed on `113cf18`.

## Mutations

| Mutation | Caught by |
|---|---|
| (a) `main`'s behaviour: `if false && let Some(span) = loader::first_skippable(root)` | `tests::import_group_with_unknown_child_flags_unsupported_construct`, `with_imports_tests::rejection::a_file_a_parse_configuration_may_skip_some_of_is_not_entered`, `…::a_rule_a_parse_configuration_may_relax_is_claimed_only_where_none_can_apply`, and `parse_configuration_diff` (218 of 312 cells fail, 18 of them with wrong answers as above) |
| (b) `past_unsure: false` in `first_skippable`: stop at the first unsure violation | `a_file_a_parse_configuration_may_skip_some_of_is_not_entered`: the `a@(b` metadatum followed by `<ext:PropertyGroup><P>wrong` |

Both mutations were restored, and the tree was clean afterwards.

## Not checked

- `bash tools/ci/project-corpus-gate.sh` (the whole-project gate).
- SDK 11.0.100-rc.1 in the grid: only the release and SDK 10 roots are graded. The DLL string check is the only evidence for rc.1.
- A solution build or a traversal (see the reviewer notes).
- macOS: everything ran on Linux.
- `IgnoreAttributes` on element keys other than those in the grid (`ItemDefinition`, `Metadata`, `UsingTaskBody` are covered only through the loader's existing unit tests).
- `MSBUILD_DISABLE_PARSE_CONFIG`: the walk ignores it, which can only over-decline.

## Reviewer notes

1. **The traversal gap (a finding, left as instructed).** `parse_configuration_may_apply` looks only above the evaluated project. MSBuild's configuration comes from the directory of the project the **build starts from**. I probed this on SDK 11:
   - a traversal `entry/build.proj` runs `<MSBuild Projects="../proj/p.proj">`;
   - the only configuration is in `entry/`;
   - `p.proj` is read with its prefixed element skipped (`P=right`).

   The LSP's per-project predicate would say no configuration may apply there, and serve `wrong`. This is reachable only when the served build starts somewhere other than the project, as a solution or traversal build does. I kept the predicate as specified; this probably deserves an issue.
2. The oracle's `ProjectCollection` reads no `Directory.Parse.config`, and `-getProperty` without a target reads none either. Any future differential of this feature has to run a build, as this one does.
3. In `judge_load_time` the strict-pass `None => found.sure = false` arm is unreachable now that `first_skippable` runs first. It is left as on `main`, to keep the diff to its one claim.
4. The attribute-only over-decline above is a candidate follow-up.
