# Fix what the review found in `msbuild-graders`

Stack `fix-msbuild-graders`. Branch: `claude/night/fix-msbuild-graders`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/msbuild-graders.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/msbuild-graders` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/msbuild-graders
    git switch -c claude/night/fix-msbuild-graders FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of msbuild-graders`, so the coordinator knows you have finished.

## 1. `every_installed_msbuild_reserves_our_names` says it asks every devshell SDK, but SDK 8's root is left out

R3: a test checks less than it claims. In `df392654f`, at `crates/msbuild/tests/all/reserved_global_diff.rs:203`.

**What goes wrong.** The devshell exports three dotnet roots: DOTNET_ROOT, BORZOI_DOTNET_ROOT_SDK11 and BORZOI_DOTNET_ROOT_SDK8 (which adds SDK 8.0.425). `installed_sdks` reads only the first two. Suppose SDK 8's MSBuild reserved a different set, or an SDK added to the SDK 8 root reserved a new name. The test would still pass, although its comment says such an SDK "fails here". I haven't checked whether SDK 8's set differs from ours. The gap is in what the test claims; I know of no wrong answer.

**Evidence.** The new doc at reserved_global_diff.rs:203-206 says "Every SDK under the devshell's two dotnet roots, the default one and the corpus root". The body at :211 iterates `[common::dotnet_root_from_env(), sdk11_root]`. The comment at :228-230 says "Each SDK of the devshell is asked, so an SDK added to it that reserves a new name fails here." flake.nix:494 has `export BORZOI_DOTNET_ROOT_SDK8=${dotnet-sdk-sdk8}/share/dotnet`, and flake.nix:244-248 puts `sdk_8_0` in that root. The module doc at :11-14 is accurate: it names only the default and corpus roots.

**Suggested fix.** Narrow the wording. Make :203 "Every SDK under two of the devshell's dotnet roots, the default one and the corpus root". Make the comment at :229 "Each SDK of those two roots is asked", and say that SDK 8's root (BORZOI_DOTNET_ROOT_SDK8) is not.

**Second reader.** Confirmed by reading. flake.nix exports three dotnet roots: DOTNET_ROOT, BORZOI_DOTNET_ROOT_SDK11 and BORZOI_DOTNET_ROOT_SDK8. Only the last contains sdk_8_0. `installed_sdks` iterates `[dotnet_root_from_env(), sdk11_root]`, so no SDK 8 MSBuild is ever asked. No other test covers it: `spawn_for_sdk(..).reserved_names()` is called only here, and `our_reserved_names_are_msbuilds` asks only the MSBuild that `dotnet` resolves. The commit's new doc says "the devshell's two dotnet roots", which is false. The test comment says "Each SDK of the devshell is asked, so an SDK added to it that reserves a new name fails here", which is false for the SDK 8 root. That comment predates the commit, which kept it while redefining the list. Mitigation: the commit message's claim and the module doc name only the default and corpus roots, and both are accurate. So only the wording overclaims, and no wrong product answer is shown. Whether SDK 8's reserved set differs from ours is not settled by reading; running the `reservedNames` op on SDK 8.0.4xx would settle it. The finding does not depend on that.

## 2. The new doc on a relative start says the lookup declines where the code answers

R4: tidiness. In `1d17bfeb4`, at `crates/msbuild/src/sdk_resolver/global_json.rs:769`.

**What goes wrong.** `find_global_json(Path::new("."), &observer)` with a regular `global.json` in the working directory /w. The doc says a `global.json` in or above the working directory makes the two walks disagree, so the lookup declines with `WalksDisagree`. The code answers `Ok(Some("./global.json"))`: the written walk finds `./global.json`, whose parent is `.`, which canonicalises to /w; the physical walk finds `/w/global.json`; `same_entry` holds.

The claim is false for other relative starts too. `./src` with `global.json` in /w finds `./global.json`, parent `.`. `../lib` from /w/app with `/w/global.json` finds `../global.json`, parent `..`, so the walk also doesn't stop at the working directory. `src` with one `global.json` in `src` and another in /w agrees on `src/global.json`.

The decline happens only when the written walk ends at the empty path (a bare `src` with the nearest file in /w), or when the nearest file is above every directory the spelling names. No wrong answer results. The doc and the commit message state a rule the code doesn't keep.

**Evidence.** global.json.rs:769-774: "A relative one is read against the process's working directory and its written walk stops there, so a `global.json` in or above that directory makes the two walks disagree, and the lookup declines ([`Undecided::WalksDisagree`])". `walk_for_global_json` tries `dir.join("global.json")` and then `dir.parent()`, so a start of `.` yields `./global.json`. `same_entry` compares `observed::canonicalize(a.parent())` with `observed::canonicalize(b.parent())`, which fails only for the empty parent, not for `.` or `..`. The commit message repeats it: "a relative written walk stops at the working directory, so a `global.json` in or above it declines with `WalksDisagree`".

**Suggested fix.** Narrow the paragraph to: "`start_dir` must be rooted. A relative one's written walk follows only the directories its spelling names, so the two walks may disagree, and the lookup decline, where a rooted spelling would answer." Correct the same sentence in the commit message.

**Second reader.** Traced by reading, not run. For a start of `.`, walk_for_global_json tries `./global.json` and returns it. canonicalize(`.`) gives /w, which differs from `.`, so the physical walk also runs and finds /w/global.json. same_entry compares canonicalize(parent `.`) = /w with /w, so the walks agree and the result is Ok(Some(`./global.json`)), not WalksDisagree. canonical_of has no guard that rejects `.` or `..`. `./src` (parent `.`), `../lib` (parent `..`, which is also above the working directory) and a bare `src` with its own global.json agree in the same way. Only the empty parent, reached from a bare `src` with the nearest file in /w, fails to canonicalise; a nearest file above every directory the spelling names also disagrees. So the doc's 'a global.json in or above that directory makes the two walks disagree' and 'its written walk stops there' are false as general statements, and the commit message repeats them. The ticket asked only for a note that start_dir must be rooted, and that part is right. Nothing answers wrongly and no caller passes a relative start, so this is documentation tidiness only. No later commit on the branch changes the text.

## 3. The new test's doc comment says a link to the file counts as the file, which the function and the test's last assertion reject

R4: tidiness. In `1d17bfeb4`, at `crates/msbuild/tests/all/global_json_lookup_diff.rs:216`.

**What goes wrong.** The doc on `the_named_global_json_is_compared_by_file_and_directory` ends "while a link to the file from a linked directory is [the file]". Take `other/global.json`, a symlink to `real/global.json`, reached through a directory link `view2` -> `other`. That is a link to the file from a linked directory, and `same_global_json(view2/global.json, real/global.json)` returns false because the canonical directories are `other` and `real`. The case the test accepts is different: `view/global.json`, where `view` links to `real`, is the same directory entry reached through a linked directory, with no link to the file.

**Evidence.** Lines 216-218: "another entry in the right directory, or a name that does not exist there, is not the file, while a link to the file from a linked directory is." The accepting assertion uses `base.join("view").join("global.json")` after `symlink(&real, base.join("view"))`. The last assertion makes `symlink(&found, other.join("global.json"))`, a link to the file, and asserts `!same_global_json(...)`. `same_global_json` requires `directory(ours) == directory(theirs)`.

**Suggested fix.** Change the last clause to "while the same entry reached through a linked directory is".

**Second reader.** The doc comment ends 'while a link to the file from a linked directory is [the file]'. The accepting assertion uses view/global.json, where `view` is a directory link to `real`: that is the same directory entry reached through a linked directory, and there is no link to the file. The only link to the file from another directory in the test is other/global.json, and the last assertion requires same_global_json to be false for it, because the canonical directories `other` and `real` differ. A link to the file reached through a directory link to `other` is refused for the same reason. A charitable reader could take 'link to the file' loosely as the path through `view`, but the plain reading contradicts the function's own doc ('two links to one shared file from different directories differ') and the test's last assertion. The code and assertions are correct, so only the comment's wording is wrong. No later commit on the branch changes it.

## 4. The `spawn_for_sdk` doc says `oracle_environment` does not hold DOTNET_ROOT, but it does, with another root's value

R4: tidiness. In `df392654f`, at `crates/msbuild/tests/all/common/mod.rs:313`.

**What goes wrong.** In the devshell, take a future caller that runs an environment-reading op through `spawn_for_sdk` on SDK 11 and gives our evaluator `oracle_environment()`. For `$(DOTNET_ROOT)`, MSBuild sees SDK 11's own root. Our side has a defined value, the default root, not a missing one. The doc tells that caller the name is absent from our map. Its conclusion, that the answers differ, still holds, but the stated reason is wrong for one of the three variables.

**Evidence.** The new doc at common/mod.rs:313-318 says "MSBuild reads those three variables as properties too, and [`oracle_environment`] does not hold them". `oracle_environment` copies every variable that satisfies `key.starts_with("DOTNET_") || key.starts_with("NUGET_")`. flake.nix:487 has `export DOTNET_ROOT=${dotnet-sdk}/share/dotnet`. The commit message repeats the claim: "MSBuild reads those three as properties, which `oracle_environment` does not hold".

**Suggested fix.** Say "and [`oracle_environment`] does not hold these values (its DOTNET_ROOT is the default root's)", in the doc and in the commit message.

**Second reader.** Confirmed by reading. `oracle_environment` copies every variable whose name starts with `DOTNET_`, and the devshell exports DOTNET_ROOT as the default root. The map therefore does hold DOTNET_ROOT, with a different value from the one `spawn_for_sdk` gives an SDK 11 child. The doc's "MSBuild reads those three variables as properties too, and `oracle_environment` does not hold them" is literally false for that one. It is true for the two roll-forward variables, which the devshell does not set. The doc's warning, that an op reading the environment differs on such an SDK, is still correct, and the only op used on SDK 11 does not read the environment. This is a wording error only, with no effect on any test.

## 5. The commit message says the caller of `spawn_for_sdk_with_sdks_path` is SDK 10 only, but it also runs SDK 8

R4: tidiness. In `df392654f`, at `crates/msbuild/tests/all/common/compile_order.rs:543`.

**What goes wrong.** The message's "Left out" paragraph justifies not rolling forward in `spawn_for_sdk_with_sdks_path` with "its one caller is SDK 10 only". That caller spawns one oracle for each SDK from `sdk_dirs()`, which includes SDK 8.0.425. The conclusion that no roll-forward is needed still holds, because no SDK there has a major above 10. The stated fact is wrong.

**Evidence.** compile_order.rs:496 has `for var in ["DOTNET_ROOT", "BORZOI_DOTNET_ROOT_SDK8"]`. Its doc at :488-490 says the second root "adds SDK 8". Line 543 calls `Oracle::spawn_for_sdk_with_sdks_path(&dir, &sdks)` for each of those SDKs.

**Suggested fix.** Change the message to "its one caller runs SDKs 8 and 10 only".

**Second reader.** Confirmed by reading. The only caller of `spawn_for_sdk_with_sdks_path` is `shared()` in common/compile_order.rs:543. It spawns one oracle for each entry of `sdk_dirs()`, which lists both DOTNET_ROOT and BORZOI_DOTNET_ROOT_SDK8, and the latter contains sdk_8_0. fsproj_compile_order_generative_diff.rs:260-272 even asserts that an SDK 8 and an SDK 10 are both present. So the commit message's "its one caller is SDK 10 only" is false. The conclusion that no roll-forward is needed there still holds, because no SDK in those roots has a major above 10. This is an error in the commit message only; the code is unaffected.

