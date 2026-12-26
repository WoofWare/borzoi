# #1128, restarted: a prefixed element is never read as MSBuild's own

**Outcome: pushed. The new claim holds in every cell of the grid, and every requested check passes (see "Checks"). #2099 is not covered (see "#2099"). Codex hasn't reviewed it; that is the coordinator's.**

## Commit

- Branch `claude/prefixed-elements-are-not-msbuilds-1128`. I pushed it empty first, then pushed one commit.
- Commit `c30119a7f2f588b447ee75a741d54bf8d830e6c1`, one commit on top of `origin/main` `a143e354ddf273ecf9ac191cb14035c14333f3bd`.
- The message ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, the model this session runs as, and has no `Claude-Session` line.
- No conflicts: cut from today's `main`.
- `claude/uncertain-file-is-not-entered-1128` was left alone at `04c06a6`.

**Nothing from the earlier design came over:** no `FileEntry`, no `FileNotEntered` of either kind, no `opt_outs_undecided_by`, `SeedOverride`, `first_skippable`, `past_unsure`, pass counter or `MaySkipUnderParseConfiguration`. Nothing in `crates/lsp` or `crates/corpus-diff` changes. `rejection.rs` is untouched, so when a rejection is claimed is as on `main`.

## What MSBuild compares: probed first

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

## The code

**`document::element_name`** (public) gives an element's qualified name as written. It is the loader's `qname` moved, and `loader::qname` now calls it. It takes a `Node` or a `&Node`. A node that is not an element (text, comment, processing instruction, the root) has the empty name, as `tag_name().name()` gives it, because some sites compare the name of every child, elements or not. A unit test, `an_element_is_named_as_written_and_other_nodes_have_no_name`, pins this.

**Every** `tag_name().name()` and `has_tag_name` in `crates/msbuild` now goes through it. That is the 66 single-line sites, 3 written over several lines and 5 `has_tag_name` in `src`, plus 21 in the crate's tests, which read SDK files that have no prefixes.

**The crate's `clippy.toml` bans `roxmltree::ExpandedName::name` and `roxmltree::Node::has_tag_name`,** so a comparison by local name can't be written by accident. The crate already does the same for `Node::attribute`. This is one helper at every site, with no restructuring.

**One behavioural addition: `is_prefixed`.** `choose_shape_is_valid_at` takes a prefixed child of `Choose`, `When` or `Otherwise` as not there. Before, it was a malformed shape and so a decline. That is exact where MSBuild loads the file (it skipped the child), and where MSBuild refuses the file there is no answer to match. Without it, every `Choose` cell of the grid declined, as the grid showed.

`loader.rs`'s module comment is corrected, as before: it said no SDK reads a configuration.

**Attributes were already right.** `document::attribute` takes only an attribute with no namespace. The grid's attribute rows pass with no change: a prefixed condition on a property group, a property and a target, a prefixed `Exclude`, and a case variant (`condition`).

## Every site on `main`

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

## Tests: `parse_configuration_diff`, made stricter

**528 cells:** 22 kinds × in the project or an import × 6 placements × SDK 11 and 10.

The placements are: beside, above, named by `MSBUILD_PARSE_CONFIG`, naming something else, a directory of that name, and none.

**The rows:**
- a prefixed element under `Project`, `ImportGroup`, `Choose` (`When`, `Otherwise`), `When`, `Otherwise`, `Target` and `ItemDefinitionGroup`;
- `m:PropertyGroup` and `m:Import`, with `m` bound to MSBuild's namespace;
- listed elements holding an import (`ext:ImportGroup`), an `Sdk` element (`ext:Sdk`), and an import of a file that opts the global `P` out (`ext:Import` of `local.props`, under `-p:P=right`);
- the five attribute rows;
- `ext:P` and `ext:Compile` under `PropertyGroup` and `ItemGroup`, which every MSBuild refuses.

**Wherever MSBuild loads the project, the walk must commit.** `P`, `After` and `Last` must be exact (a decline fails), the Compile list must be exact (a decline fails), no rejection may be claimed, and `wrong.fs` must not be compiled. MSBuild's load verdict is pinned for each cell too.

All 528 pass.

## #2099: not covered

`a_project_a_build_reaches_reads_the_configuration_of_the_build` sets up this layout:

- `lib/Lib.proj` holds `<ext:PropertyGroup>` and `<ext:Import>`;
- `app/Directory.Parse.config` lists both;
- `app/start/App.proj` builds `Lib.proj` with the `MSBuild` task, as a `ProjectReference` is built.

What MSBuild does:
- SDK 11 building `App.proj` loads `Lib.proj` and skips both: `Lib.proj`'s `P` is `right`.
- A build that starts from `Lib.proj` is refused by both SDKs, since no configuration is above it.

The walk evaluates `Lib.proj` on its own. It commits nothing wrong, but it still claims the loader's `UnrecognizedChild` rejection: `rejection::judge_load_time` looks for a configuration only above `Lib.proj`. That claim is wrong for the build of `App.proj`, which is in domain ("Where MSBuild rejects from one directory and evaluates from another, the second is graded").

Fixing it means changing when a rejection is claimed, which this change was told to leave as on `main`. So the test pins the claim, and its fix will fail that assertion, which says to hold `Lib.proj` to `shortfalls` instead.

## Checks (head `c30119a7f2f588b447ee75a741d54bf8d830e6c1`)

Run on `c30119a`, in `nix develop`, with tests under `setpriv --bounding-set=-dac_override,-dac_read_search`. After the run `git status` was clean, so no manifest moved.

| Command | Result |
|---|---|
| `cargo fmt --check` | ok |
| `cargo test -p borzoi-msbuild -- --nocapture` | ok: lib 1659 passed; `all` 447 passed, 45 ignored (1579 s) |
| `cargo test -p borzoi` | ok: lib 1161 passed, 2 ignored; `all` 770 passed, 28 ignored |
| `cargo test -p borzoi-oracle-harness --lib` (for `boundaries.tsv`) | ok: 255 passed, 4 ignored |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi-oracle-harness` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` | ok |
| `bash tools/ci/corpus-sweeps.sh msbuild lsp` | ok, every step (msbuild-corpus, sdk-chain-attribution, path-equal-buffers, element-contents, definitions and hostile-text soaks, lsp-parser-corpus, inheritdoc, xml-doc-source, xml-doc-shipped) |

The census lines are the same as on all four earlier rounds' branch (the old design). I did not run them on `main` itself:
- metadata grid: 6728 orders exact, 664 projects MSBuild rejects;
- xml:space: 465 loaded by MSBuild, 760 values committed;
- load-time errors: 417 rejected by MSBuild, 406 of them claimed; 635 evaluated, 2589 values committed;
- loader schema: 7918 cases; 5168 rejected by MSBuild, 5160 claimed; 2750 evaluated.



## Mutations

Each mutation was applied to `c30119a`, followed by `cargo test -p borzoi-msbuild --test all parse_configuration_diff::`, after which the file was restored. `git status` was clean after each.

| Mutation | Result | Caught by |
|---|---|---|
| (a) `element_name` returns `tag_name().name()`, the local name: the product change undone | 2 of 2 tests fail; 169 of 528 cells | `a_prefixed_element_is_never_read_as_msbuilds_own`: on SDK 11, `P` reads `wrong` where MSBuild's is `right` for every prefixed `PropertyGroup`, `Import`, `ImportGroup`, `When` (and the opt-out import), both prefix spellings included; a prefixed `Sdk` makes the walk decline. `a_project_a_build_reaches_reads_the_configuration_of_the_build` fails as well. |
| (b) the `_ if is_prefixed(child) => continue` arm removed from `choose_shape_is_valid_at` | 1 test fails; 42 cells | the grid: a prefixed `When` or `Otherwise` under `Choose` declines with `UnsupportedChoose` where MSBuild loads |
| (c) the grandchild `is_prefixed` arm removed | 1 test fails; 42 cells | the grid: a prefixed property group under `When` and item group under `Otherwise` decline with `UnsupportedChoose` |

On (b) and (c) a decline counts as a failure, because the grid requires the walk to commit wherever SDK 11 loads the project.


## Not checked

- `bash tools/ci/project-corpus-gate.sh`.
- SDK 8 and SDK 11.0.100-rc.1 in the grid. They are in the probed comment from the earlier round, not in this grid.
- An unprefixed unrecognised child of `Choose`, `When` or `Otherwise` that a configuration lists. MSBuild skips it, and the walk still declines. That is sound, and outside this claim.
- macOS.

## Reviewer notes

1. **The first full run failed, on the first push (`bd83409`).** `fsproj_hostile_text_generative_diff::hostile_texts_commit_only_msbuilds_values` panicked in `element_name`: `start byte index 593 is not a char boundary; it is inside 'É'`. `element_name` sliced the source text from one byte past the start of a text node, as if it were a tag. Some site compares the name of a node that is not an element, and `tag_name().name()` gives such a node the empty name. `element_name` now does the same, and the unit test above pins it. The commit was amended to `c30119a7f2f588b447ee75a741d54bf8d830e6c1` and every check below was rerun on it. The first run's other steps had all passed.
2. **`is_prefixed` is the one rule added beyond the comparison.** It is a skip, not an exception to qualified-name matching. The same argument would let the shape check skip any unrecognised child, prefixed or not, which I didn't do: the claim is about prefixed elements.
3. **The clippy ban touches 21 test sites.** They now read SDK files by qualified name. Those files have no prefixes, so nothing they test moves.
4. **`ImportGroup` still pushes `UnsupportedConstruct` for a prefixed child.** That is a diagnostic only, and the grid shows the walk still commits.
