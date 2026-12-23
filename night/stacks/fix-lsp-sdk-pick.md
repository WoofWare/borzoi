# Fix what the review found in `lsp-sdk-pick`

Stack `fix-lsp-sdk-pick`. Branch: `claude/night/fix-lsp-sdk-pick`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-sdk-pick.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-sdk-pick` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-sdk-pick
    git switch -c claude/night/fix-lsp-sdk-pick FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-sdk-pick`, so the coordinator knows you have finished.

## 1. A pick in an `sdk.paths` root spelt `../R` is confirmed at the kernel's path, but its Sdk.props is opened at the textually collapsed path

R2: wrong on contrived input. In `617db0812`, at `crates/lsp/src/sdk_discovery.rs:1399`.

**What goes wrong.** The real project directory is /real/w, holding App.fsproj and global.json `{"sdk":{"paths":["../R"]}}`. DOTNET_ROOT=/real/R holds SDK 10.0.200 with its own launcher and hostfxr. /home/link is a symlink to /real/w, and the client opens /home/link/App.fsproj.

The global.json walk returns the written path, so the root is `/home/link/../R`. The kernel resolves that to /real/R, so `is_the_host_root` accepts it. hostfxr, asked about /real/w, answers /real/R/sdk/10.0.200, so `confirm` commits. The SdkPaths handed over are `/home/link/../R/sdk/10.0.200/Sdks/Microsoft.NET.Sdk/Sdk/Sdk.props`.

The evaluator then collapses `..` as text and opens `/home/R/sdk/10.0.200/...`. If /home/R does not exist, a healthy project gets a false "failed to follow import /home/R/..." diagnostic and loses its SDK content. If /home/R is another install holding 10.0.200, that install's Sdk.props and Sdk.targets are read silently. A real build started there runs /real/R's SDK.

Before this commit the input declined, because the list has no `$host$` and so no host root was named. `["../R","$host$"]` already behaved this way; the commit extends it to every list without `$host$`. I traced this by reading and did not run it. The new grid layout paths-host-by-path uses `../R` from a real directory, so it cannot show the problem.

**Evidence.** - sdk_discovery.rs:1399: `SdkPathEntry::Relative(s) => Some(global_json_dir.join(s))` keeps the `..`. Line 1388 (this commit) now names the host root for every list.
- `is_the_host_root` compares `observed::canonicalize(root)` with `canonicalize(host)`, which is kernel resolution.
- msbuild global_json.rs `find_global_json_from` returns `written` where the written and physical walks agree on the directory, so the symlinked spelling survives.
- msbuild evaluator.rs:7290 `import_open_path` does `std::path::absolute(path).map_or_else(.., |p| normalise(&p))`. The comment in `walk_import_file` says: "`..` pops the segment before it whatever that segment links to, so `link/../a.props` is the `a.props` beside `link`, never the one beside `link`'s target". `sdk_paths.props` reaches it through `walk_external_file(props, ..)`, which collapses.
- msbuild sdk_resolver.rs:479 assumes "the paths here hold no `..` for .NET to collapse".
- fsproj_diagnostics.rs publishes `ImportFailed` whatever its origin.

**Suggested fix.** In `confirm`, decline where `root` holds a `..` and the real path of `normalise_lexically(root)` is not the real path of `root`. The path hostfxr confirmed is then always the path the import walk opens. Add one unit test with a symlinked project directory.

**Second reader.** I traced the scenario and found no guard that stops it. `for_project` rejects `..` only in the project path, not in `sdk.paths` entries. `find_global_json_from('/home/link')` finds that the written and physical walks reach the same directory (`same_entry` compares canonical parents), so it returns `/home/link/global.json`. `expand_sdk_paths` then joins to `/home/link/../R` without collapsing it. Discovery's own checks (`running_sdk_dir`, `runs_on_its_own_root`, `runs_its_own_files`, `sdk_directory`, `launcher_runs_from`, `is_the_host_root`) all go through the kernel, so they see /real/R. hostfxr is asked about the canonicalised project directory /real/w and answers /real/R/sdk/10.0.200, which equals `realpath(root/sdk)/<entry>`, so `confirm` commits.

`serve` returns `Sdk.props` under the uncollapsed root. The evaluator passes `sdk_paths.props` to `walk_external_file`, then `import_open_path`, which calls `normalise`. That pops `link` as text and opens /home/R/sdk/10.0.200/... If /home/R is absent, the result is `ImportFailed`, which `fsproj_diagnostics` publishes whatever its origin. If /home/R is another install holding that version, its files are read silently. A real build started in the project directory has kernel cwd /real/w and uses /real/R, so this is a wrong answer and not a decline.

At the parent commit, a list without `$host$` left `host_root` as None and declined, so this commit newly exposes the input. The `sdk_directory` comment that its paths hold no `..` is false here. No ruling or AGENTS.md line excludes it. R2 fits: it needs a symlinked project directory, a `..` entry, and a link whose parent differs from its target's. I read this and did not run it; a unit test with a symlinked project directory would confirm it.

## 2. The cross-check's assertion about the build the LSP starts now repeats the assertion before it

R3: a test checks less than it claims. In `e6296734c`, at `crates/lsp/tests/all/sdk_host_crosscheck.rs:1041`.

**What goes wrong.** Change `HostLauncher::of` or `HostLauncher::path` to name some other `dotnet`, such as the one in the pick's root. `a_committed_pick_is_the_directory_hostfxr_resolves` still passes, although its last assertion says it checks what "a build the LSP starts" runs. `the_builds_launcher` is now hard-coded to `install/dotnet`, which is the same launcher `the_launcher_resolves` runs in the assertion just above. So each committed layout starts the same process twice and compares it with the same expected value. Before this commit the helper worked out a launcher from the pick, so the two assertions could differ.

**Evidence.** Lines 857-859: `fn the_builds_launcher(tree: &Tree) -> PathBuf { tree.root().join("dotnet") }`. `the_launcher_resolves` is `launcher_resolves(tree, &tree.root().join("dotnet"))`. The test asserts `the_launcher_resolves(&tree) == Ok(Some(canonicalize(&committed)))` at 1035-1040, then `launcher_resolves(&tree, &the_builds_launcher(&tree)) == Ok(Some(canonicalize(&committed)))` at 1041-1046 with the message "which a build the LSP starts does not run". Neither uses `HostLauncher`.

**Suggested fix.** Delete `the_builds_launcher` and the second assertion. `restore_cone_globals::on_demand_restore_starts_the_host_root_s_dotnet` and `a_host_launcher_runs_from_an_absolute_host_root` already check which launcher the LSP starts.

**Second reader.** `the_builds_launcher(tree)` returns `tree.root().join("dotnet")`, the same path `the_launcher_resolves` passes to `launcher_resolves`. The last two assertions in the committed branch therefore run the same process in the same directory and compare it with the same expected value. The second cannot fail if the first passes, short of a flaky run. Its message says it checks what "a build the LSP starts" runs, but nothing in the file calls `HostLauncher`; it appears only in a doc comment. A change to `HostLauncher::of` or `path` would leave this test green. In e6296734c the helper still had a separate use in the OUTSIDE branch, but at the head the duplicate assertion is its only caller. The impact is small: `on_demand_restore_starts_the_host_root_s_dotnet` and `a_host_launcher_runs_from_an_absolute_host_root` cover the real launcher, so deleting the assertion loses nothing. One correction to the report: the old helper was also a hand-written copy of the product's rule, so the test never exercised product launcher code before either.

## 3. The rewritten comment says every case but the last commits, but three of the six are pinned to decline

R4: tidiness. In `617db0812`, at `crates/lsp/tests/all/sdk_paths_root_choice_e2e.rs:140 at the head, where 1c452f69b replaces it; lines 152-154 in 617db0812 itself`.

**What goes wrong.** Each commit lands as its own pull request, so this one would put a false statement on main about how much of the comparison with MSBuild is live. A reader would think five cases are compared with MSBuild. Only three are; the other three decline and skip the comparison.

**Evidence.** In 617db0812 the comment reads "Every case but the last commits, so the comparison below is not held by declines alone." The table right under it has three `Verdict::Commits` rows (157-159) and three `Verdict::Declines` rows (160-162): (Empty, WithName), (BelowThePin, WithName) and (BelowThePin, WithoutName).

**Suggested fix.** In this commit, say "The first three cases commit", or delete the sentence.

**Second reader.** In 617db0812 the comment says "Every case but the last commits, so the comparison below is not held by declines alone". The table directly under it has three `Verdict::Commits` rows and three `Verdict::Declines` rows: (Empty, WithName), (BelowThePin, WithName) and (BelowThePin, WithoutName). The test asserts those verdicts, so the first half of the comment is false at that commit. The conclusion that declines alone do not hold the comparison is still true. 1c452f69b later replaces the comment and makes all six commit, but the brief says each ticket becomes its own pull request, so the false sentence would reach main. It is a comment only, so R4.

## 4. The rewritten `expand_sdk_paths` doc still says a list resolves via `./alt` with no host root, which always declines

R4: tidiness. In `617db0812`, at `crates/lsp/src/sdk_discovery.rs:1355`.

**What goes wrong.** Take global.json `{"sdk":{"paths":["$host$","./alt"]}}`, no DOTNET_ROOT, no install on PATH, and an SDK in ./alt. The doc says this "still resolves via `./alt`". `SdkDiscovery::resolve` returns `UnsupportedLayout`: "discovery named no install root whose hostfxr to ask". The clause is older than this commit, but the commit rewrote the paragraph around it and changed the module docs to say the opposite.

**Evidence.** - The commit's own lines read: "`Host` entries expand to it, else are *skipped* (with a log line) so a `paths: ["$host$", "./alt"]` setup on a machine with no `$DOTNET_ROOT` and no install on `$PATH` (a shim-only `$PATH` included) still resolves via `./alt`."
- The module docs in the same commit say "a pick is committed only where one is named".
- `ask_hostfxr` returns `Err("discovery named no install root whose hostfxr to ask")` when `host_root` is `None`.
- The commit's new test `a_relative_only_paths_list_with_no_host_root_still_discovers` pins that decline for `["./alt"]`.

**Suggested fix.** Change "still resolves via `./alt`" to "still discovers, with `./alt` as its root; its pick then declines for want of a hostfxr to ask".

**Second reader.** The `expand_sdk_paths` doc, whose paragraph this commit rewrote, says `["$host$", "./alt"]` with no DOTNET_ROOT and no install on PATH "still resolves via `./alt`". In that setup `host_root` is None. `confirm` skips the launcher check, and the hostfxr question returns "discovery named no install root whose hostfxr to ask", so `resolve` returns `UnsupportedLayout`. This is so both in 617db0812 and at the head. Only discovery succeeds, with `./alt` as a root; the name never resolves. The module docs in the same commit say a pick is committed only where a host root is named, and the new test `a_relative_only_paths_list_with_no_host_root_still_discovers` pins the decline for `["./alt"]`. The clause predates the commit but was re-emitted in the rewritten paragraph, and it is still at the head. The behaviour is right and only the doc is wrong, so R4.

## 5. docs/ifdef-plan.md still says zero usable sdk.paths roots always answer NotFound

R4: tidiness. In `68dcf0aee`, at `docs/ifdef-plan.md:32`.

**What goes wrong.** Two inputs, both named in the doc's own sentence. (1) A global.json with `"paths": []` on a host whose highest hostfxr is 8 or 9. (2) A global.json with `"paths": ["$host$"]`, no DOTNET_ROOT, and no install on PATH. The doc says `SdkDiscovery::resolve` returns `NotFound` and the walker emits `SdkNotFound`. Since this commit both return `UnsupportedLayout`, so the walker emits `SdkResolutionUnsupported`. The doc is the stated reference for the behaviour that `ifdef_diagnostics_integration.rs` tests, and the commit updated the comment in that test but not the doc.

**Evidence.** docs/ifdef-plan.md:32-36: "if `global.json` `sdk.paths` resolves to zero usable roots (an explicit `paths: []`, or the sole `$host$` token failing to resolve), `SdkDiscovery::resolve` returns `NotFound` and the msbuild walker emits `SdkNotFound`". In crates/lsp/src/sdk_discovery.rs, `confirm_absence` declines at 1139-1141 when `host_root` is None ("discovery named no install root whose hostfxr to ask"), and at 1163-1180 when `paths_listed` and the hostfxr major is below 10. The manifest rows `8.0.34 paths-empty` and `9.0.23 paths-empty` read "declined: no SDK, unconfirmed: hostfxr reads no sdk.paths".

**Suggested fix.** Narrow the sentence: it returns `NotFound` only where the host's hostfxr (a release of 10 or later) confirms that it resolves no SDK, and otherwise declines.

**Second reader.** Both inputs are the ones the doc sentence names, and both now contradict it. (1) For `paths: []`, `roots` is empty, so `resolve_across_roots` returns `NoneRuns` and `confirm_absence` runs. `paths_listed` is true, so any hostfxr whose major is below 10 declines. The manifest rows `8.0.34 paths-empty` and `9.0.23 paths-empty` record that decline. (2) For a sole `$host$` with no host root, `expand_sdk_paths` returns no roots and `host_root` None, so `confirm_absence` declines at its first check. Both give `UnsupportedLayout`, which evaluator.rs:749 maps to `SdkResolutionUnsupported`, not `SdkNotFound`. Before 68dcf0aee, `NotFound` passed straight through, so this commit made the doc false. The declines themselves are correct; only the doc is wrong. The integration test cites this section as its reference, and neither this commit nor the head touches the file. `NotFound` is still right where a release hostfxr of 10 or later confirms it.

## 6. The `spawned_with` comment says a replaced launcher restarts the sidecar, but the key is only the launcher's path

R4: tidiness. In `e6296734c`, at `crates/lsp/src/sidecar_manager.rs:33`.

**What goes wrong.** DOTNET_ROOT=R, C# project references are on, and a sidecar is running. The user upgrades .NET in place, so `R/dotnet` is replaced by a new file at the same path. The env is rebuilt and `ensure_handle` is called with the same `(R/dotnet, R)` pair, so the running sidecar is reused with the MSBuild it registered at start. The comment says a replaced launcher makes us tear the handle down and respawn. The commit message itself says the opposite: "a launcher replaced in place under the same name still reuses a running sidecar".

**Evidence.** sidecar_manager.rs:29-36: "When either differs (a launcher replaced, or a separate `global.json` / `sdk.paths`), we tear the handle down and respawn rather than silently evaluate under the wrong SDK. spawned_with: Option<(PathBuf, PathBuf)>". `ensure_handle` compares only `let wanted = (dotnet_exe.to_path_buf(), dotnet_root.to_path_buf()); if self.handle.is_some() && self.spawned_with.as_ref() != Some(&wanted)`.

**Suggested fix.** Change "a launcher replaced" to "a launcher at another path", and say that one replaced in place at the same path is not noticed.

**Second reader.** `ensure_handle` compares only the pair of paths `(dotnet_exe, dotnet_root)`. `HostLauncher::path` is always `R/dotnet` as the environment spells R, so a new file at the same path gives an equal key and the live handle is reused. No stamp or content check exists in the manager. The field comment this commit wrote gives "a launcher replaced" as a case where the handle is torn down. The commit message says the opposite: "a launcher replaced in place under the same name still reuses a running sidecar". The reuse is a stated non-claim, so the behaviour is not the defect; the comment is wrong. One could read "replaced" as "another path", but the plain reading is the in-place case, which is false.

