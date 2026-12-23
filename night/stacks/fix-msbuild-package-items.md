# Fix what the review found in `msbuild-package-items`

Stack `fix-msbuild-package-items`. Branch: `claude/night/fix-msbuild-package-items`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/msbuild-package-items.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/msbuild-package-items` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/msbuild-package-items
    git switch -c claude/night/fix-msbuild-package-items FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of msbuild-package-items`, so the coordinator knows you have finished.

## 1. A generic `Update` normalises paths for every row x fragment pair, so `Update="@(K)"` on a capped list does about 33 million path normalisations

R2: wrong on contrived input. In `2d3514a69`, at `crates/msbuild/src/evaluator/item_pass.rs:1566`.

**What goes wrong.** No answer is wrong here; the defect is cost, on contrived input. Take `<K Include="a/b" />`, then twelve `<K Include="@(K)" />` (doubling to exactly 4096 rows, which does not overflow MAX_HELPER_ITEMS, so the list stays exact), then `<K Update="@(K)" M="1" />`. The spec resolves to 4096 identities and the list has 4096 rows. `a/b` is not package-id-shaped, so each of the 16.8 million pairs goes through `update_names_item`, which builds two fresh `comparison_key`s, each allocating several strings and a segment vector. Each further `Update="@(K)"` line costs the same again. Before this commit the element just dropped the list. The evaluation should cost one key per identity, as `Remove="@(K)"` on the same list does. I read this from the code and did not time it.

**Evidence.** apply_generic_item_update: `items.iter().map(|item| spec.identities.iter().try_fold(false, |found, fragment| Some(found | update_names_item(fragment, &item.identity, &project_dir)?)))`. It does not stop at the first match. update_names_item ends in `item_spec::comparison_key(fragment, project_dir)? == item_spec::comparison_key(identity, project_dir)?`, recomputed per pair. The sibling `ItemSpec::matches` (item_pass.rs:1762) builds one HashSet of keys and one key per item. The MAX_HELPER_ITEMS comment says the cap exists to bound such self-copies. The Compile counterpart has a scaling test, `compile_update_compile_order_scales_with_a_long_update_spec` in tests.rs, whose doc says "costs a lookup per fragment, not a comparison with every earlier one".

**Suggested fix.** Compute each fragment's and each row's comparison form once before matching: whether it is package-id-shaped, whether it is decidable, and its key. Then match through sets, as `ItemSpec::matches` does. Alternatively, treat a spec that is exactly `@(T)` of the element's own type as matching every row, which is what MSBuild does.

**Second reader.** I traced the scenario and found no guard that stops it. Twelve doublings of one row end at exactly 4096: the last copy adds 2048 rows into room for 2048, so `overflowed` is false and the list stays untainted. `resolve_item_spec("@(K)")` then yields 4096 identities through `item_list_view`. `update_may_strand` is false, because the first fragment contains `@(`. `a/b` fails `is_package_id_shape`, is neither version-dependent nor compared unnormalised, and is in `comparison_key`'s domain. The `try_fold` uses `found | ...?`, so it never stops at a match. That makes 4096 x 4096 = 16.8M calls to `update_names_item`, each building two `comparison_key`s, and each of those allocates several strings and a segment vector. The same work repeats for every further such Update line. `walk_generic_item_child` is shipped code, not test-only. Before this commit the element just dropped the list. The sibling `ItemSpec::matches` builds one key per identity, and the Compile path has scaling tests against exactly this item-by-target quadratic. No answer is wrong; the harm is a likely stall of seconds on contrived input. I did not time it. A timed run, or a count of `comparison_key` calls on this project, would give the actual size.

## 2. No graded package case has two Updates that run on the same item, so the batch in #1151 is pinned as declined, not graded

R3: a test checks less than it claims. In `8ab341a5e`, at `crates/msbuild/tests/all/fsproj_item_update_generative_diff.rs:738`.

**What goes wrong.** The title says "runs of Updates are graded for the package types", and the message says it settles #1151, which asks for PackageReference's batches of repeated Updates to be held to MSBuild.

I ported the generator and its fixed seed 0x0b5e55ed to Python. The port reproduces every key in item_update_verdicts.txt and its per-type counts for naming and undecided-gate cases. I then joined it to the pinned verdicts:
- FrameworkReference, PackageVersion and GlobalPackageReference: none of the 29 exact lists has an Update that runs. They reach the comparison only in cases where every Update is skipped, so the `compared > 0` check passes on Include-only lists.
- PackageReference: 15 exact lists have an Update that certainly runs. Only cases 0755 and 0770 have two or more in a row, and in no case do two Updates match the same item. In 0755 the Updates name Delta_Pkg, Beta, Delta_Pkg and @(Source) over `Include="alpha"`, so none matches. In 0770 only `Beta.Core` matches.
- The corners hold one Update each, apart from the stranded one, which is declined.

Example of what gets through: suppose the PackageReference merge applied a run's Updates in the wrong order, or let the first write win. `<PackageReference Include="Alpha" Version="1.0"/><PackageReference Update="Alpha" Version="2.0"/><PackageReference Update="alpha" Version="3.0"/>` would then read 2.0, where MSBuild holds 3.0. exact_lists_match_msbuild_in_both_evaluations would still pass because no such case is graded. every_verdict_is_pinned would still pass because it pins row counts and unknown marks, not values. Only the older hand-written fixture multiple_updates_last_write_wins_per_key_case_insensitively in fsproj_packageref_diff would catch it.

The head of the branch is the same for PackageReference: still 0 cases with two Updates on one item. The next commit fixes this for Helper only (15 such cases).

**Evidence.** - `exact_lists_match_msbuild_in_both_evaluations` (line 738) asserts only that each type has more than 0 compared lists. It does not require that an Update ran in them.
- The only floor on Updates is `certain * 40 >= cases` (line 958). It counts lists holding one Update's value, so single Updates satisfy it.
- The manifest at this commit says `count PackageReference ... 10 exact with an update's value`, and 0 for the other four types.
- `generate` draws a run of length 1 two times in three (line 449). A multi-fragment spec or an undecided gate declines the list, so almost no longer run stays exact.
- The deleted fsproj_packageref_identity_generative_diff.rs committed 141 of 200 Update-bearing PackageReference cases, with a floor of half. A port of it, which also gives 141, finds 34 where an Update matched an earlier Include and 13 with two Updates. The message's list of what the deleted harness checked that is gone does not mention this loss.

**Suggested fix.** Narrow the claim. In the title, message and module doc, say that package-type runs are pinned, that only single PackageReference Updates are graded, and that the other three package types are graded only where no Update runs. Leave #1151 open until the package types move to the generic tables. If #1151 is to be closed here, add two or three rows to `corners()` with one Include and two plain-id Updates of it: the same name written twice, and different names.

**Second reader.** I could not refute the core of this. I ported `generate`, its helpers and seed 0x0b5e55ed separately. The port reproduces every `case` key in item_update_verdicts.txt at 8ab341a5e, and its per-type naming and undecided-gate counts.

Joined to the pinned verdicts:
- FrameworkReference has 10 exact lists, PackageVersion 8 and GlobalPackageReference 11. None has an Update that runs.
- PackageReference has 25 exact lists, 15 of them with a running Update. In none do two running Updates match the same item. The result is the same at the branch head, where only Helper gains such cases (23 by my count, not the report's 15).
- Of the corners, only corner 00 has two Updates, and it is declined.

No guard in the file catches this. `compared > 0` is met by lists where no Update runs. The one-fortieth floor is met by single Updates. The pins record row counts and unknown names, not values. So this harness passes even if the PackageReference merge applied repeated Updates in the wrong order. That is the property the title claims ('runs of Updates are graded for the package types') and the one #1151 asks for (runs with repeated identities).

The ticket's own 'Done when' is met: a fortieth for PackageReference, zero pinned for the others. The commit also discloses the zeros for the other four types. It does not disclose that no exact PackageReference list has two Updates on one item, nor that the deleted identity harness could grade that shape. This is a coverage and claim gap, not a wrong answer and not merely a decline.

Corrections that lower the severity:
1. 'Only the older hand-written fixture would catch it' is wrong. `fsproj_packageref_generative_diff` draws several PackageReference Updates over just three ids, with varying Version values, for 1000 random cases against MSBuild, so it can draw two on one item. The unit test `update_clearing_version_from_earlier_update_becomes_versionless` also covers a later Update overriding an earlier one. #1151 already discounted that generative harness because it does not deliberately generate such runs.
2. The fixture the report names writes Version in only one of its two Updates, so it checks that the merge keeps both keys. It would not catch a wrong order or first-write-wins between two Updates.
3. Some repeated-Update batches are graded. Case 0770 has `alpha`, `Beta.Core`, `alpha`, then an Include of Alpha, so it does check that nothing strands. Case 0765 is also exact with more than one running Update by my count.

The small fix is enough: add corners with one Include and two plain-id Updates writing the same name, or narrow the claim and leave #1151 open.

## 3. The doc of `update_may_strand` still says it serves only Compile and PackageReference and that its caller declines the list

R4: tidiness. In `2d3514a69`, at `crates/msbuild/src/evaluator/item_pass.rs:2815`.

**What goes wrong.** A reader of `update_may_strand` is told that it is asked only about `Compile` and `PackageReference`, and that a true answer makes the caller decline the list. This commit adds a caller, `apply_generic_item_update`, that asks it about every generic item type. On true, that caller keeps the list exact and only marks the written names unknown. Three neighbouring docs are out of date in the same way: `with_metadata_applied` (line 3965) describes only a copy by `Include="@(…)"`, and `ItemSpec` (line 1738) and `resolve_item_spec` (line 1776) name only `Remove`/`Exclude`, though all three now serve `Update` too.

**Evidence.** Lines 2815-2816: "Whether `node`, an element of an item type whose `Update`s the walk models (`Compile`, `PackageReference`), may leave entries in MSBuild's batch". Line 2835: "true here, run or not, and the caller declines the list." New caller at line 1555: `spec.filter(|_| !update_may_strand(node, state)) else { mark_update_names_unknown(node, item_type, state); return; }`. The doc of `mark_update_names_unknown` says "The list's identities stay as exact as they were."

**Suggested fix.** Drop the parenthesised type list, and replace "the caller declines the list" with wording that covers both callers, such as "the caller must not apply it in document order". Add `Update` to the other three doc comments.

**Second reader.** The doc of `update_may_strand` still limits it to `(Compile, PackageReference)` and says that on true "the caller declines the list". This commit adds a caller, `apply_generic_item_update`, for every generic item type. On true that caller runs `mark_update_names_unknown`, which leaves the identities as exact as they were, so both statements are now false. The doc text is identical in the parent commit, so the change left it stale. The neighbouring docs are stale too: `with_metadata_applied` describes only a copy by `Include="@(...)"`, `ItemSpec` says `Remove` / `Exclude`, and `resolve_item_spec` says "a `Remove`/`Exclude` value", though all three now serve `Update`. The brief and AGENTS.md require comments to describe the code as it is now. No behaviour is affected.

## 4. The commit message leaves the full suite's result to "branch notes" that don't exist, and miscounts the moved manifest lines

R4: tidiness. In `2d3514a69`, at `crates/msbuild/tests/manifests/item_update_verdicts.txt`.

**What goes wrong.** The message ends "The full borzoi-msbuild suite: see the branch notes." This is the branch's last commit, and the repository has no git notes and no notes file, so nobody can tell whether the suite passed, failed or was never run. The brief asks for that to be said plainly. The message also says "112 lines from not exact to exact (Helper 86, Copy 26)". The diff moves 111 verdict lines, 86 Helper and 25 Copy; the 112th changed line is the `count Helper` summary, which the message describes separately.

**Evidence.** `git notes list` prints nothing, and the two commits below this one carry the same "see the branch notes" sentence. Counting the added `case` lines in this commit's diff of item_update_verdicts.txt by item type gives 25 Copy and 86 Helper. All added lines, including `count Helper`, come to 112.

**Suggested fix.** In the message that lands, state the full suite's result or say that it was not run, and correct the count to 111 lines (Helper 86, Copy 25) plus the `count Helper` line.

**Second reader.** Both parts check out. The manifest diff adds 86 Helper and 25 Copy `case` lines, which is 111, plus one changed `count Helper` line. The message says "112 lines from not exact to exact (Helper 86, Copy 26)" and then describes the count line separately, so 112 and Copy 26 are each one too high. The message ends "The full borzoi-msbuild suite: see the branch notes." This commit is the tip of the branch on origin. There are no git notes locally or under `refs/notes` on origin, no notes file in the tree, and the two commits below only repeat the same pointer. The message does list the unit tests and groups that ran, but the full suite's result is not stated anywhere I could find. The brief asks for results, and to say plainly if something wasn't run. This is a commit-message problem only.

