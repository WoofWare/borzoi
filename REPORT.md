# #1128, restarted, round 2: one way to a node's children, as MSBuild sees them

**Outcome: pushed. Codex round 2 found two crashes and a referenced-project check that compared nothing. All three are fixed, at the root the coordinator named. Every requested check passes (see "Checks"). #2099 is still not covered (unchanged; see the earlier report's section, kept below).**

## Commit

- Branch `claude/prefixed-elements-are-not-msbuilds-1128`, one commit, `76c6bbf5c06258acc35daf697e6e8912f12ec049`, on `origin/main` `fa9e47c17a8c0d619b7300973e23660793599ff8`.
- It starts from the coordinator's copy, `c15d9253b`: the round-1 commit rebased onto that `main`. Its two credit lines are kept: `Co-Authored-By: Claude Opus 5.5` (this session) and `Co-Authored-By: Claude Opus 5.6`. There is no `Claude-Session` line.
- No conflicts. Nothing from the old design is in it, and `rejection.rs` is untouched, so when a rejection is claimed is as on `main`.

## The findings, and what answers each

| Finding | Cause | Answer |
|---|---|---|
| P1 `evaluator.rs:4799`: `<When Condition="'É' == 'Ê'"><ext:PropertyGroup/></When>`, listed, hits `unreachable!` in `scan_undecided_choose_branch` | the shape check skipped a prefixed child of a branch, but the undecided scan went over every child | every walk over the children of `Project`, `ImportGroup`, `Choose`, `When` and `Otherwise` now goes through one function, `document::msbuild_children`, which leaves out a prefixed child. The shape check and the undecided scan now see the same children, so the `unreachable!` holds |
| P1 `evaluator.rs:4706`: a skipped `ext:When` holding 15,000 `Choose`/`When` pairs overflows in `choose_branch_writes` | the shape check bounds nesting only along what it walks, and `choose_branch_writes` walked into the skipped arm | `choose_branch_writes` takes a nested `Choose`'s arms through `msbuild_children` too, so every recursion through `<Choose>` walks only what the shape check bounded |
| P2 `parse_configuration_diff.rs:764`: the referenced-project test compares nothing | the rejection the test requires makes every read untrusted, so both `if let`s were skipped | it now compares the walk's raw `properties["P"]` and Compile `items` with the build's unconditionally, and pins the rejection in its own assertion. Doing so found the build-side read was wrong too: the target returned `@(Compile)`, whose relative specs the caller resolves against `App.proj`'s directory. It now returns `@(Compile->'%(FullPath)')` |

## The root fix

`document.rs` now has:

- **`msbuild_children(node)`**: the child elements whose names have no prefix. It is used wherever MSBuild skips a prefixed child: the children of `Project`, `ImportGroup`, `Choose`, `When` and `Otherwise`, and every recursive scan through them.
- **`every_child(node)`** and **`every_descendant(node)`**: every node as written. They are used where a prefixed child is not skipped:
  - a `Target`'s tasks: a prefixed one is a task;
  - a `PropertyGroup`'s properties, an `ItemGroup`'s items and an item's metadata: MSBuild refuses a prefixed one even when it is listed (MSB5016);
  - an `ItemDefinitionGroup`'s definitions: a prefixed one defines a type no item can have;
  - text, the loader's schema check, and the definitions record, which must see everything.
- **`first_msbuild_child` / `next_msbuild_sibling`**: for `untaken::arm_is_dead`, which steps from one `Choose` arm to the next without rescanning.

**The crate's `clippy.toml` now bans** `roxmltree::Node::{children, descendants, first_element_child, last_element_child, next_sibling_element, prev_sibling_element, first_child, last_child, next_sibling, prev_sibling}`. That is on top of last round's local-name readers. So no walk over children can be written without saying which children it means; only the helpers carry an `#[allow]`. `is_prefixed` and its two `_ if is_prefixed(..)` arms are gone: the shape check no longer sees a prefixed child at all.

**One behaviour change beyond the three findings:** `untaken::holds_a_reference` read `branch.descendants()`, which included the content of prefixed elements. It now walks only through `msbuild_children`, iteratively. It decides only whether an untaken arm is probed for references. No test observes it (see "Mutations").

## Every loop over children, and what it uses

The new column, for every walk over children in `crates/msbuild` (line numbers on `76c6bbf5c06258acc35daf697e6e8912f12ec049`):

| Site | Parent being walked | Uses | Why |
|---|---|---|---|
| `evaluator.rs:643`, `:659` (SDK promotion: first and last child) | `Project` | `msbuild_children` | MSBuild skips a prefixed child, so the first and last are among the others |
| `evaluator.rs:823` (`<Sdk>` pre-scan), `:839` (body) | `Project` | `msbuild_children` | the same |
| `directory_build.rs:767` (an empty imported file) | `Project` | `msbuild_children` | a file of only skipped children is empty to MSBuild |
| `evaluator.rs:4250` (taken group), `:4271` (stale gate) | `ImportGroup` | `msbuild_children` | probed: a listed `ext:Import` is skipped |
| `evaluator.rs:3361`, `:3384`, `:4385`, `:4389`; `untaken.rs:130`, `:144` | `Choose` (its `When`s and `Otherwise`) | `msbuild_children` | probed: `ext:When` / `ext:Otherwise` are skipped |
| `untaken.rs:248`, `:253` | `Choose` arms, one step at a time | `first_msbuild_child`, `next_msbuild_sibling` | the same, kept linear |
| `evaluator.rs:4669` (shape check, arms), `:4692` (shape check, branch children) | `Choose`; `When` / `Otherwise` | `msbuild_children` | the same; this is what bounds the nesting |
| `evaluator.rs:3327` (Choose property pass), `:4602` (walk of the arm taken), `:4775` and `:4783` (undecided scan, P1), `:4711` and `:4713` (`choose_branch_writes`, P2); `untaken.rs:168` (`visit_branch`) | `When` / `Otherwise`, and a nested `Choose`'s arms | `msbuild_children` | probed: a listed prefixed group under a branch is skipped |
| `untaken.rs:191`, `:198` (`holds_a_reference`) | everything below an arm | `msbuild_children`, iteratively | skipped content holds no reference; a prefixed item is refused anyway |
| `evaluator.rs:4736`, `:4748` (`is_the_sdk_choose_of_trace`) | `Choose`, a branch, `PropertyGroup` | `every_child` | a positive match on the SDK's exact text: any extra child, prefixed or not, makes it not match, which only declines |
| `evaluator.rs:3331`, `:4073`, `:4156`, `:4186`, `:5198`, `:6087`, `:6098`, `:6170`; `untaken.rs:102` | `PropertyGroup` | `every_child` | a prefixed property is refused even when listed (MSB5016) |
| `evaluator.rs:3902` (built-in `UsingTask`) | `UsingTask` | `every_child` | any child element at all makes it not built in, which only declines |
| `item_pass.rs` (all 25 sites) | `ItemGroup`, an item, `ItemDefinitionGroup`, an item definition | `every_child` | prefixed items and metadata are refused (MSB5016); a prefixed definition names a type no item has |
| `executor.rs:525` | `Target` | `every_child` | a prefixed child of a target is a task |
| `executor.rs:565`, `:1611`, `:1632`, `:1669`, `:792` | a task, its `Output`, a metadatum's text | `every_child` / `every_descendant` | a task's children, and text |
| `executor.rs:744`, `:762`, `:785`, `:832` | a target's `PropertyGroup` / `ItemGroup` / item | `every_child` | refused if prefixed (MSB5016) |
| `loader.rs:374`, `:591`, `:752` | any element (the schema check) | `every_child` | the loader judges the file as written: it has to see a prefixed child to claim its rejection |
| `lib.rs:1059`, `:1347`, `:1396` (`ForeignDefinitions`) | any element | `every_child` | the record may hold more than MSBuild's, never less |
| `document.rs:390`, `:786` | an element's content | `every_child` | text |
| `test_support.rs:348`; tests (`fsc_parameter_register`, `restore_cone_census`, `sdk_directory_probe_diff`, `xml_nesting_pump`, `document.rs` units) | SDK files, fixtures | `every_child` / `every_descendant` | the SDK's own files, which hold no prefix |

The name-reading table from round 1 (in the earlier report, kept below) still stands: every element is named by `element_name`.

## Tests

### `parse_configuration_diff`: undecided conditions, and a twin per cell

**816 cells:** 34 kinds × in the project or an import × 6 placements × SDK 11 and 10. There are 12 new kinds; each puts a prefixed element inside a construct whose condition the walk can't decide.

Undecidable conditions:
- `'É' == 'Ê'`, which MSBuild reads as false;
- `'é' == 'É'`, which it reads as true.

The walk doesn't know the build's culture, so it decides neither.

The new kinds:
- a prefixed `PropertyGroup` under an undecided `When`, under both conditions (the P1 repro);
- a prefixed `ItemGroup` under an undecided `When`;
- a prefixed `Choose` under an undecided `When`;
- a prefixed `PropertyGroup` in a `Choose` nested in an undecided `When`;
- a prefixed `When` in a `Choose` nested in an undecided `When` (the undecided scan's nested loop);
- a prefixed `When`, and a prefixed `Otherwise`, after an undecided `When`;
- a prefixed `ItemGroup` under an `Otherwise` after an undecided `When`;
- a prefixed `Import` under an undecided `ImportGroup`;
- a prefixed item type under an undecided `ItemDefinitionGroup`;
- a prefixed element under an undecided `Target`.

**The twin.** For each cell MSBuild loads, the walk also evaluates the same file with the skipped construct taken out. That file is what MSBuild reads. A cell fails on:
- any value or rejection that differs from MSBuild's;
- any decline its twin doesn't share (same property, or the Compile list);
- any shortfall of the twin other than a decline.

So skipped content may cost the walk nothing. Where the walk was already strict, nothing changes: a decline still fails unless the walk declines the file without the construct too.

The grid prints the declines it excuses. There are 21 of them, all in one kind: `a prefixed import under an undecided ImportGroup`. Any `ImportGroup` whose condition the walk can't decide latches an undecided import gate (`latch_undecided_import_gate`), whatever it holds. The same file without the `ext:Import` declines identically, and so does `main`. It is a coverage limit of the walk, not about prefixes, so I left it alone rather than widen this change.

All 816 cells pass.

### The referenced-project case

See the P2 row above. It now compares the walk's raw `P` (`right`) and Compile list (`lib/a.fs`) with the build of `App.proj` unconditionally, and pins `UnrecognizedChild` (#2099) separately.

### Nesting pumps through prefixed elements

`borzoi_oracle_harness::xml_pump` now names a path by its elements' names as written, prefix and all. It keyed on the local name, so `Choose/ext:When/Choose` and `Choose/When/Choose` were one path, and the prefixed one was never pumped. Its proptest model already keyed by name as written. Its generator now has a prefixed name, `p:a`, bound on the root, so the model now checks this.

`xml_nesting_pump` has two new tests:
- **`no_pumped_path_through_a_prefixed_element_overflows_the_evaluator`** pumps `EVERY_CONSTRUCT` with a prefixed twin after every element below the root, on both routes (project and import). That is 463 paths, every three-level path through a twin among them. It asserts that `Choose/ext:When/Choose`, `When/ext:Choose/When`, `Project/ext:Choose/When`, `Otherwise/ext:Choose/When`, `ImportGroup/ext:Import`, `Project/ext:ImportGroup/Import` and `ItemDefinitionGroup/ext:Compile` are among them.
- **`a_prefixed_arm_s_nesting_is_not_walked`** is the reviewer's shape: a `Choose` nested in a `When`, whose own `When` writes `Inner`, and whose `ext:When` beside it holds 15,000 nested `Choose`/`When`. The nesting is needed: the outer gate's scan for writes (`choose_branch_writes`) is what descends into a nested `Choose`'s arms, and a first draft with the `ext:When` at the top level passed under mutation (d), since the top-level `When` filter never names `ext:When` anyway. It runs on the 2 MiB pump stack and asserts `Inner` is `reached`.

## Checks (head `76c6bbf5c06258acc35daf697e6e8912f12ec049`)

All on head `76c6bbf`, under `nix develop`, tests under `setpriv --bounding-set=-dac_override,-dac_read_search`. The long runs were on `7d782d5`, which differs from `76c6bbf` only in `xml_nesting_pump.rs`'s stack test (moved one level down after mutation (d) survived; see "Mutations"). After that change I reran fmt, clippy, the pump group and the oracle-harness and nuget tests.

| Command | Result |
|---|---|
| `cargo fmt --check` | pass (on both heads) |
| `cargo test -p borzoi-msbuild -- --nocapture` | pass, 1677 s (`7d782d5`) |
| `cargo test -p borzoi` | pass, 1017 s (`7d782d5`) |
| `cargo test -p borzoi-oracle-harness` (all targets) | pass, 257 lib + the rest (`76c6bbf`) |
| `cargo test -p borzoi-nuget --lib xml_nesting_pump` (consumer of the changed pump) | pass, 2 tests (`76c6bbf`) |
| `cargo test -p borzoi-msbuild --test all xml_nesting_pump::` | pass, 4 tests (`76c6bbf`) |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | pass (on both heads) |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | pass (`7d782d5`) |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi-oracle-harness` | pass (`7d782d5`) |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | pass (`7d782d5`) |
| `bash tools/ci/corpus-sweeps.sh msbuild lsp` | pass, 997 s (`7d782d5`); no manifest moved |

`git status` was clean after each run. The one untracked file, a proptest regression seed that mutation (e) wrote under `crates/oracle-harness/proptest-regressions/`, was deleted: it records a failure of the mutant, not of the code.


## Mutations

Each mutation was applied to the committed tree, the named tests run, and the tree restored with `git checkout`.

| Mutation | Caught by |
|---|---|
| (a) name elements by local name again (`element_name` returns the local part) | `parse_configuration_diff`: 263 of 816 cells fail; the referenced-project test fails |
| (b) `msbuild_children` keeps prefixed children (the whole round-2 fix off) | `parse_configuration_diff`: 273 of 816 cells; `xml_nesting_pump::a_prefixed_arm_s_nesting_is_not_walked` |
| (c1) the undecided scan over a branch uses `every_child` (P1, `unreachable!`) | `parse_configuration_diff`: panics at the `unreachable!` (`evaluator.rs:4787`) |
| (c2) the undecided scan's nested-arm loop uses `every_child` | `parse_configuration_diff`: 6 of 816 cells |
| (d) `choose_branch_writes`' nested-arm loop uses `every_child` (P1, overflow) | **survived the first draft of the stack test.** With the test's `ext:When` moved into a nested `Choose` (the committed version): `a_prefixed_arm_s_nesting_is_not_walked` overflows the stack and aborts the binary |
| (e) `xml_pump` keys paths by local name again | `xml_pump::tests::the_pumps_are_the_tree_models` (oracle-harness lib); `xml_nesting_pump::no_pumped_path_through_a_prefixed_element_overflows_the_evaluator` |
| `holds_a_reference` back to `descendants()` | not run: no test observes which arms are probed for references when an arm holds only prefixed content. Listed under "Not checked" |


## Not checked

- `bash tools/ci/project-corpus-gate.sh`.
- The SDK 8 grid.
- macOS.
- Whether MSBuild evaluates the condition of an `ImportGroup` that holds only skipped children (the excused kind). The walk declines there either way.
- `holds_a_reference`'s change is observed by no test (see "Mutations").

## Reviewer notes

1. **Should the walk ignore a prefixed child of a `PropertyGroup` or `ItemGroup`?** The coordinator listed these as exceptions, and they use `every_child`. MSBuild refuses them even when listed, so either choice is exact. `every_child` keeps the walk's existing behaviour there.
2. **The clippy ban is wide:** ten `roxmltree` navigation methods. Every site now names `msbuild_children` or `every_child`, so the choice is visible in review. A wrong choice still compiles; the grid and the pumps are what catch it.
3. **The twin rule.** A decline is excused only when it is the walk's own on the file without the construct, and the grid lists every excusal.

---

# Round 1, unchanged: what MSBuild compares, the name sites, #2099

### What MSBuild compares: probed first

Each probe is a `dotnet msbuild -t:Nop -getProperty:P -getItem:Compile` build, with node reuse and the server off, on SDK 11.0.100 and 10.0.401. Files are in the scratchpad's `pfx/`.

| Case | SDK 11 | SDK 10 |
|---|---|---|
| `<m:PropertyGroup>`, `m` bound to `http://schemas.microsoft.com/developer/msbuild/2003`, no configuration | MSB4067 unrecognised | MSB4067 |
| the same, listed in `Directory.Parse.config` | loads, skips it (`P=right`) | MSB4067 |
| `<m:Project …>` as the root | MSB4041 | MSB4041 |
| `<ext:Import>` under `ImportGroup`, listed / not | loads, skips / MSB4067 | MSB4067 |
| `<ext:When>` as the only `When`, listed | MSB4085 (no `When`) | MSB4067 |
| `<ext:Otherwise>`, `<ext:PropertyGroup>` under `When`, `<ext:ItemGroup>` under `Otherwise`, listed | loads, skips | MSB4067 |
| `<ext:Message>` in a target that doesn't run | loads | loads |
| `<ext:PropertyGroup><P>…` in a target, listed | MSB4067 (`P` beneath `ext:PropertyGroup`: a task's child) | MSB4067 |
| `<ext:Compile>` under `ItemDefinitionGroup`, listed or not | loads, and `Compile` gets no `M` | loads, the same |
| `<ext:P>` under `PropertyGroup`, `<ext:Compile>` under `ItemGroup`, `<ext:M>` metadata, listed or not | MSB5016 (`:` in a name) | MSB5016 |
| `<ext:Sdk>`, `<ext:Import>` under `Project`, listed | loads, skips | MSB4067 |

**So the qualified name is what MSBuild compares,** a prefix bound to its own namespace included. Nothing needed an exception.

- A prefixed element is either refused, or skipped where a configuration lists it.
- Under `ItemDefinitionGroup` it names another item type, `ext:Compile`, which no item can have (MSB5016), and that loads on every SDK with no configuration.
- Under a `Target` it is a task.

### Every site on `main`

"Today" is `main` with a prefixed element at that site. "MSBuild" is SDK 11 with a configuration listing it, otherwise a refusal, except where noted. Every site is changed to `element_name`. The last column says whether that changes an answer where MSBuild gives one.

| Site (`main`) | What it reads | Today, for a prefixed element | MSBuild | In domain? Effect of the change |
|---|---|---|---|---|
| `evaluator.rs:4053` `walk_top_level` | top-level element kind | `ext:PropertyGroup`, `ext:ItemGroup`, `ext:Import`, `ext:ImportGroup`, `ext:Choose`, `ext:ItemDefinitionGroup` walked as MSBuild's | skips | yes: the fix. Now the `_` arm ignores it |
| `evaluator.rs:824` `walk_doc_body` `<Sdk>` pre-scan | top-level `Sdk` element | `ext:Sdk` taken as an SDK the walk didn't see, so it degrades | skips | yes: a decline becomes a commit (grid row "a prefixed Sdk element") |
| `evaluator.rs:685` `canonical_sdk_import` | `Import` of an SDK's props or targets | `ext:Import` could count as the canonical import | skips | yes |
| `evaluator.rs:4253`, `:4276` | `Import` under `ImportGroup` (taken, and stale gate) | `ext:Import` followed | skips | yes: the fix. Now a non-`Import` child, which only pushes `UnsupportedConstruct` (grid passes) |
| `evaluator.rs:4258` | diagnostic text for an `ImportGroup` child | local name shown | — | text only: shows `ext:Import` |
| `evaluator.rs:4307`, `:4314` | `Target` vs `UsingTask`, and diagnostic text | only reached from the `Target` / `UsingTask` arm, which a prefixed name no longer reaches | — | no answer changes |
| `evaluator.rs:3363`, `:3387`, `:4393`, `:4398`; `untaken.rs:129`, `:141`, `:240` (`has_tag_name`) | `When` / `Otherwise` under `Choose` | `ext:When` taken as a branch | skips | yes: the fix |
| `evaluator.rs:4678`, `:4701` `choose_shape_is_valid_at` | `Choose`, `When`, `Otherwise` children | `ext:When`, `ext:Otherwise` accepted as branches; `ext:PropertyGroup` and `ext:ItemGroup` in a branch accepted | skips | yes: now skipped (`is_prefixed`), so the walk commits |
| `evaluator.rs:3328` (Choose property pass), `:4722` `choose_branch_writes`, `:4790` undecided-branch marking; `untaken.rs:97` `visit` | `PropertyGroup` / `ItemGroup` / `Choose` in a branch | prefixed group read as MSBuild's | skips | yes: the fix |
| `evaluator.rs:4752`, `:4766-4767` `is_the_sdk_choose_of_trace` | the SDK's `TRACE` `Choose` shape | could recognise a prefixed copy of it | skips | yes, though only the SDK's own file is matched |
| `evaluator.rs:3333`, `:4078`, `:4190`, `:4816`, `:5215`, `:5431`, `:6104`, `:6115`, `:6189`; `untaken.rs:100` | a property's name (child of `PropertyGroup`) | `ext:P` read as `P` | MSB5016 on every SDK, listed or not | no: out of domain. Now named `ext:P`, as MSBuild names it before refusing |
| `item_pass.rs:4630`, `:4648`, `:4677`, `:912`, `:1337`, `:1524`, `:4764` | an item's type (child of `ItemGroup`) | `ext:Compile` read as `Compile` | MSB5016 on every SDK | no: out of domain |
| the same item-kind sites, reached from `ItemDefinitionGroup` (`evaluate_item_definition_group`, `record_helper_item_definition_defaults`) | an item definition's type | `<ext:Compile>`, `<ext:ProjectReference>`, `<ext:PackageReference>` taken as the modelled types | loads on every SDK, no configuration needed; defines type `ext:…`, so `Compile` gets nothing | yes (the review's guess was right): on `main` that only added declines (a `CompileOrder` default untrusts the order; a `ProjectReference` or package definition marks those uncertain), since definition defaults aren't carried onto items. Now no decline. Grid row "a prefixed item type under ItemDefinitionGroup" |
| `item_pass.rs:538`, `:602`, `:1310`, `:1941`, `:2816`, `:3429`, `:3901`, `:4850`, `:4966`, the three written over several lines (`item_pass.rs:232`, `:4607`; `untaken.rs:184` `holds_a_reference`) | a metadatum's name, or an item named by type in a branch | `ext:CompileOrder` read as `CompileOrder` | MSB5016 | no: out of domain |
| `item_pass.rs:2516`, `:4764` (test support) | metadata names for the item table's rows | local name | MSB5016 | no: tests only |
| `item_pass.rs:365` | assert that the deferred node is the group recorded | — | — | no: the node is a group the walk matched by `element_name` |
| `item_pass.rs:392` | diagnostic text | local name | — | text only |
| `executor.rs:525` `body` | a target's child: `PropertyGroup`, `ItemGroup`, `Message`, `RemoveDuplicates`, or another task | `<ext:PropertyGroup />` in a running target run as a property group; `<ext:Message>` run as `Message` | a task named `ext:PropertyGroup` or `ext:Message`. With children MSB4067 at load (probed); otherwise it loads (probed for `ext:Message` in a target that didn't run; running one was not probed) | yes where the target runs: now an unknown task, which the executor declines (`target … runs ext:…`) |
| `executor.rs:747`, `:762`, `:834` | a property, item type or metadatum in a target | local name | MSB5016 | no: out of domain |
| `executor.rs:1331`, `:1599`, `:1611`, `:1614` | decline text, task name, a task's `Output` child | `ext:Output` read as `Output` | a task's unrecognised child (MSB4067) | no: out of domain |
| `lib.rs:1122`, `:1124`, `:1126`, `:1151` `nuget_shaped` | whether a foreign element is shaped as NuGet writes it | `ext:PropertyGroup` judged as a NuGet group | — | yes: now never NuGet-shaped, so recorded on `ForeignDefinitions`, which only moves toward declining |
| `directory_build.rs:765` (`has_tag_name`) | root is `Project` | `<m:Project>` taken as a project | MSB4041 on every SDK | no: out of domain |
| the root element itself | — | the loader reads the root by `qname` already | MSB4041 for a prefixed root | no change |
| `test_support.rs:346` | test-only element lookup by name | local name | — | tests only |
| `observed.rs:1910`, `:1916`; `document.rs:576` | unit tests' root names | — | — | tests only |

### #2099: not covered

`a_project_a_build_reaches_reads_the_configuration_of_the_build` sets up this layout:

- `lib/Lib.proj` holds `<ext:PropertyGroup>` and `<ext:Import>`;
- `app/Directory.Parse.config` lists both;
- `app/start/App.proj` builds `Lib.proj` with the `MSBuild` task, as a `ProjectReference` is built.

What MSBuild does:
- SDK 11 building `App.proj` loads `Lib.proj` and skips both: `Lib.proj`'s `P` is `right`.
- A build that starts from `Lib.proj` is refused by both SDKs, since no configuration is above it.

The walk evaluates `Lib.proj` on its own. It commits nothing wrong, but it still claims the loader's `UnrecognizedChild` rejection: `rejection::judge_load_time` looks for a configuration only above `Lib.proj`. That claim is wrong for the build of `App.proj`, which is in domain ("Where MSBuild rejects from one directory and evaluates from another, the second is graded").

Fixing it means changing when a rejection is claimed, which this change was told to leave as on `main`. So the test pins the claim, and its fix will fail that assertion, which says to hold `Lib.proj` to `shortfalls` instead.

