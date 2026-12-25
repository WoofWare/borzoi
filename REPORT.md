# Port of #1128 — report

**Outcome: blocked. The port is pushed but fails a required check, and must not be merged as it stands.**

The faithful port of `70aafce7a` makes main's own
`fsproj_compile_order_generative_diff::a_metadatum_leaves_the_order_msbuild_gives`
fail. Sixteen cells that main answers exactly, for projects MSBuild loads, now decline (details below).

The brief says not to weaken a test to get a pass. It also says that where the change's approach no longer fits today's main, I should stop and say so rather than invent a new design. So I have not narrowed the change. A possible narrowing is sketched at the end for the coordinator to decide on.

## Commit

- Branch `claude/uncertain-file-is-not-entered-1128`
- Commit `76f61764f3b6aca9b68d2fcd469629168bf665af`
- One commit on top of `origin/main` `15a59e8273c3072eebb5a56daa1081c88bd7ab10`
- Message: "msbuild: a file the loader port is not sure MSBuild accepts is not entered (#1128)"

## The defect still reproduces on main

On main, `judge_load_time` claims a rejection only for a violation it is sure of (`found.sure && reach_is_certain`). It otherwise walks the file. The walk reads elements by local name, so with a parse configuration present,

```
<Project xmlns:ext="urn:x"><ext:PropertyGroup><P>wrong</P></ext:PropertyGroup></Project>
```

serves `P` as the exact value `wrong`.

To reproduce, I restored main's behaviour in `rejection.rs` (`if false && !found.sure`, plus `if found.sure && reach_is_certain(state)`). The new test `a_file_the_port_is_unsure_of_is_not_entered` then reports `entry, imports: <Project xmlns:ext…>: P reads Value("wrong")`, with its `is_partial` assertion disabled so it gets that far.

## Conflicts and how they were resolved

- **`crates/msbuild/src/evaluator.rs`:** main added `opt_out_globals` (the new `TreatAsLocalProperty` handling) and replaced the `protected` set.
  - I dropped the commit's `for name in unprotected { state.protected.insert(name) }` loop, because that mechanism no longer exists.
  - `opt_out_globals` runs unconditionally right after `judge_load_time` in `pure_walk`, `walk_imported` and `walk_import_file`, as the commit's message argues ("MSBuild reads it wherever it loads the file"). With the walk latched opaque, an undecided opt-out then marks `GlobalOptOutUndecided`, which is main's own logic.
  - `latch_default_targets` stays unconditional in `walk_imported`, as on main. In `walk_import_file` it is inside the `Entered` branch, as in the commit.
  - The brief asked for a small diff here, because another session is changing `TreatAsLocalProperty` and `#if`. The `evaluator.rs` diff is +36/−19, entirely gating existing calls on `FileEntry`.
- **`crates/msbuild/src/diagnostic.rs`:** `FileNotEntered { file }` is added to both `StructuralCompileItemUncertainty` and `StructuralPackageReferenceUncertainty`, beside main's `GlobalOptOutUndecided`.
- **`crates/msbuild/src/evaluator/rejection.rs`:** main uses `HiddenContent { construct: HidingConstruct::Skipped(..), .. }` where the commit's era used `UntrustedCause::Unentered`. The skip goes through `mark_structural_skip`, and the tests match it structurally.
- **`crates/corpus-diff/src/lib.rs` and `crates/lsp/src/project_deferral.rs`:** render arms are added after `GlobalOptOutUndecided`.
- **`crates/msbuild/tests/all/fsproj_msbuild_corpus_diff.rs`:** main still has the package-uncertainty renderer, which the original commit had removed, so I added a `FileNotEntered` arm to it.
- **Test files where I took main's side:**
  - Main (#1893) deleted the possible-rejection tests, and `without_judged_rejections`, that the commit edited. So I took main's version of `tests/all/common/compile_order.rs`, `condition_diff.rs`, `fsproj_compile_order_generative_diff.rs` and `metadata_property_value_diff.rs`.
  - Main deleted `tests/all/using_task_registration_diff.rs`, so I ran `git rm` on it.
  - In `with_imports_tests/rejection.rs` I kept only the commit's new test, plus the `assert_not_entered` helper. The commit's other appended tests targeted the deleted machinery.
- **`crates/msbuild/src/tests.rs`:** `import_group_with_unknown_child_flags_unsupported_construct` expects `UnsupportedConstruct{Whatever}`, no rejection, and a `FileNotEntered` skip.

## Does the argument still hold on today's main?

**Only partly**, which is why the port now fails.

At the commit's parent (22 December), an unsure violation was already treated as a *possible rejection*, which withdrew everything. "Not entered" therefore cost nothing extra; it only stopped the walk from reading content that a config-reading MSBuild would skip.

Main has since adopted the #1779/#1893 rule: a project MSBuild rejects is out of domain, and "that MSBuild *might* reject a project withdraws nothing". Main dropped `RejectionCertainty::Possible`. So on main an unsure violation withdraws nothing, and this change now newly declines, whole, every file whose first violation is unsure. The loader marks four kinds of violation as unsure:

1. **A relaxable violation where a parse configuration may apply.** This is the case the ticket is about, and the argument still holds for it. However, `loader.rs` says neither SDK 10 nor SDK 11 reads parse configurations (probed). Against today's SDKs such a file is rejected, which is out of domain, so the defect is live only against a future MSBuild that reads `Directory.Parse.config` or `MSBUILD_PARSE_CONFIG`. I did not probe that.
2. **A root with `xml:space` other than `default`.** Main handles this per body: `document::element_content` returns `None` under preserve. I measured `fsproj_property_table_diff::bodies_under_xml_space_are_exact_or_declined` both ways, and it gave "465 loaded by MSBuild, 760 values committed" on the branch and under main's behaviour alike. So no cost showed in that census.
3. **An unsure CDATA section.** I did not measure this separately.
4. **An item list in an item definition's metadatum, read only approximately.** Here the only doubt is whether MSBuild rejects, which is out of domain on main. **This is where the regression is.**

## The failing check and its cost

`cargo test -p borzoi-msbuild` failed: 440 passed and 1 failed, the failure being `fsproj_compile_order_generative_diff::a_metadatum_leaves_the_order_msbuild_gives`. That test is main's, and it passes under main's behaviour.

| | exact | rejected | declined (failures) |
|---|---|---|---|
| main's behaviour (mutation) | 6728 | 664 | 0 |
| branch | 6712 | 440 | 240 |

To compare cell by cell, I temporarily instrumented the test to print each `ItemDefinitionGroup`/`@` cell's verdict, then reverted it.

- **16 cells go from exact to declined.** These are projects MSBuild loads and main answers exactly. Each has an `ItemDefinitionGroup` metadatum of `a@(b`, on a `Compile` and an `Other` definition, under all 4 SDKs (8.0.131, 8.0.425, 10.0.112, 10.0.401), in the project and in the SDK props. These are the real answer-to-decline rows.
- **224 cells go from rejected to declined.** These are projects MSBuild rejects, in 14 texts: `@(Compile, ',')` and its spacing and separator variants, `@(Compile->…)`, `@(Missing, ',')`, `a@(Other, ';')b` and `&lt;@(Compile->Substring(0,5))`, each × 2 item types × 4 SDKs × 2 places. They are out of domain. They count as failures only because `common::compile_order::grade` returns `Declined` on `items_uncertain` *before* asking MSBuild whether it rejects.
- `@$(Plain)` and `x@y` stay exact, and `@(Compile)` stays rejected.

Corpus sweeps: `bash tools/ci/corpus-sweeps.sh msbuild lsp` passed with every manifest unchanged. That includes `msbuild-corpus`, so **no corpus project or manifest row goes from an answer to a decline**. The only measured cost is the 16 generated cells above.

## Commands run (Linux container, as root)

All cargo commands ran under `nix develop --command`. Tests also ran under `setpriv --bounding-set=-dac_override,-dac_read_search`.

| Command | Result |
|---|---|
| `cargo fmt --check` | clean, after a `cargo fmt` that fixed a misplaced brace from my edit |
| `cargo test -p borzoi-msbuild` (all) | **FAILED**: unit tests 1658/1658 pass. Integration: 440 pass, 1 fails (above), 45 ignored. 1667s |
| `cargo test -p borzoi` | ok, 1178s |
| `cargo test -p borzoi-corpus-diff --lib` | ok |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ok |
| `cargo clippy -p borzoi-msbuild --lib -- -D warnings` (featureless) | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features --document-private-items -p borzoi-msbuild -p borzoi -p borzoi-corpus-diff` | ok |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p borzoi-msbuild --no-deps --document-private-items` (featureless) | ok |
| `setpriv … bash tools/ci/corpus-sweeps.sh msbuild lsp` (outside `nix develop`; the script enters it per step) | ok: msbuild-corpus, sdk-chain-attribution, hostile-text-soak, element-contents-soak, definitions-soak, lsp-parser-corpus, path-equal-buffers, xml-doc-shipped, xml-doc-source and inheritdoc all pass, with no manifest movement |
| `cargo test -p borzoi-msbuild --test all fsproj_property_table_diff::bodies_under_xml_space -- --nocapture`, branch and mutation | both pass, both report 760 values committed |
| `… fsproj_compile_order_generative_diff::a_metadatum_leaves -- --nocapture` under the mutation | passes, 6728 exact / 664 rejected |
| Same, instrumented, branch vs mutation | per-cell diff as above |

## Mutation

I replaced the product change with main's behaviour in `rejection.rs`: `if false && !found.sure { … }` and `if found.sure && reach_is_certain(state)`. These three tests then failed, and passed again once the change was put back:

- `tests::import_group_with_unknown_child_flags_unsupported_construct`
- `with_imports_tests::rejection::a_file_the_port_is_unsure_of_is_not_entered`
- `with_imports_tests::rejection::a_rule_a_parse_configuration_may_relax_is_claimed_only_where_none_can_apply`

The tree is clean, at `76f6176`.

## Not checked

- Whether any MSBuild reads parse configurations. I relied on loader.rs's "probed" note for SDK 10 and 11.
- `tools/ci/project-corpus-gate.sh` (the whole-project gate), which was not in the brief's required list.
- A separate measurement of the cost from unsure CDATA.
- macOS: everything ran on Linux. No manifest moved, so there was nothing Linux-specific to report.

## For the reviewer / coordinator

- The change is right only for unsure kind (1), the relaxable violation under a possible parse configuration. On main, kinds (2)–(4) are doubts about *rejection* only, which is out of domain, so not entering those files gives away answers for nothing. Kind (4) is the one main's test catches.
- One possible narrowing, which I have **not** implemented because it would be a new design: return `NotEntered` only when the first violation is relaxable, a configuration may apply, and no violation is sure under strict reading.
  - Caveat: a file with both `ext:` elements and `xml:space` gets a strict first violation of `whitespace_kept`, which is unsure. So the narrowing has to look past it.
  - Separately, when the first violation is a non-relaxable unsure one, the loader never reports a later `ext:` element. The walk would then still read `<ext:PropertyGroup>` by local name. That is a residual hole, which the faithful port closes only by over-declining.
- Alternatively, the coordinator may decide that the 224 rejected-cell failures should be graded as rejected, since `grade` asks `items_uncertain` before MSBuild, and that the 16 `a@(b` cells are an acceptable price. That is the coordinator's call, not mine: it means changing main's test.
