# CI runs the right jobs, and test trees are made where nothing leaks in

Stack `tooling-ci-guards`. Branch: `claude/night/tooling-ci-guards`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** 1478 and 1165 edit the same two change-detection scripts. 1442 and 1441 both edit temp_root.rs. 1652 and 1674 are small fixes in the same crate. None needs .NET for its first test, and none touches .github/workflows, which tonight's brief puts off limits.

**Watch out for:**

- Many branches add a `mod` line to the four tests/all/main.rs files that 1442 edits. Expect one-line conflicts; keep both sides.
- Foundation 1779's stage S06 changes what the evaluator does where parse_configuration_may_apply holds. If it lands first, check that 1441's fixture still makes the probe.

## 1. A row in the hostile table runs its own crate's jobs, not all of them

Issue: [1478](https://github.com/WoofWare/borzoi/issues/1478). Size M. Value: performance.

**Claim.** When a pull request or merge-queue diff changes boundaries.tsv only by adding, removing or editing well-formed rows whose paths are under a crates/<name>/ that some filter owns, the table counts as a change to each such row's path, old and new. Any other change to it (a comment, a blank or malformed line, a row whose path no filter owns, a diff that cannot be read) still selects everything.

**First test.** In the real-git section of tools/ci/detect-changes.test.sh: commit a repo whose crates/oracle-harness/src/hostile/boundaries.tsv has one row, then a commit that adds `crates/nuget/tests/all/new_sweep.rs<TAB>pending<TAB>2` and nothing else. Running with GITHUB_EVENT_NAME=pull_request gives workspace=true today, so every job runs; it must give lsp, msbuild and nuget true and workspace false. Companion cases that must keep workspace=true: an edited `#` comment line, a row with two fields, a row for crates/corpus-diff/ (no filter owns it), a row for crates/oracle-harness/, and the row edit together with a change to coverage.rs.

**Files.** `tools/ci/detect-changes.sh`, `tools/ci/detect-changes.test.sh`

**Suites.** 

**Note.** Simplest shape: before `classify`, replace the table's name in the changed list with the paths of its changed rows, taken from `git diff --no-ext-diff --no-renames -U0 <base> HEAD -- <table>`, and keep the table's own name if any changed line isn't a well-formed row with an owned path. `classify` then does the owner mapping unchanged. The issue asks for a shadow run first: replay the old and new selectors over the last 100 commits and put every dropped job in the commit message. The clone is shallow, so fetch the history first. A cst row still selects the sema and lsp jobs, since ci.yml gates those on cst. Leave out the crates/print cousin, which needs ci.yml changes. The script runs outside `nix develop`.

**What the first reader found on 1478.** `crates/oracle-harness` is still a `workspace` prefix and the table still lives under it, so one row edit selects every job. I replayed the prefix list (most of it, leaving out some tools/mutants scripts) over the last 100 commits: 54 match `workspace`, 46 touch the table, and in 34 the table is the only `workspace` match, more than the 26 in the issue. Root cause: `tools/ci/detect-changes.sh::main` passes `git diff --name-only` output to `classify`, so the table is just another path under the `crates/oracle-harness` prefix, though a row is read only by its own file's harness and by the `hostile::` tests that lint always runs. Simplest shape: before `classify`, replace the table's name in the changed list with the paths of its changed rows, taken from `git diff --no-ext-diff --no-renames -U0 <base> HEAD -- <table>`, and keep the table's own name if any changed line isn't a well-formed row with an owned path. `classify` then does the owner mapping unchanged. The issue asks for a shadow run first: replay old and new selectors over the last 100 commits and put every dropped job in the pull request description, instead of building a shadow mode into CI. A cst row still selects sema and lsp jobs, since ci.yml gates those on cst. Leave out the printer cousin (crates/print under cst's filter); it needs ci.yml changes. Worth doing early, as it eases the contended CI. Same files as 1165 and 1382, so use one branch or sequence them.
- tools/ci/detect-changes.sh:70: `workspace) echo "Cargo.toml … crates/spawn crates/oracle-harness crates/verdict …"`
- tools/ci/detect-changes.sh:81: `classify()` sees only file names, never which rows changed
- crates/oracle-harness/src/hostile/coverage.rs:40: `pub const BOUNDARIES: &str = include_str!("boundaries.tsv")`
- crates/oracle-harness/src/hostile/coverage.rs:210: `pub fn declared(table: &str, file: &str, census: &str)` looks up one file's own row, called with `file!()` by the harnesses I looked at
- .github/workflows/ci.yml:232: the ungated lint job runs `--lib hostile::`, which includes `the_checked_in_table_matches_the_workspace`
- tools/ci/detect-changes.test.sh: `oracle-harness is workspace` pins only `crates/oracle-harness/src/lib.rs`

## 2. Every workspace member's tests are run by some CI job

Issue: [1165](https://github.com/WoofWare/borzoi/issues/1165). Size S. Value: test gap.

**Claim.** The lint job fails if any member of the root Cargo.toml's workspace has no whole-package `cargo test -p <package>` in a `test-*` job of ci.yml, unless it is on an explicit exemption list with a reason. Runs narrowed by --lib, --test, a name filter or --no-run do not count.

**First test.** In tools/ci/detect-changes.test.sh, write the check as a function of a Cargo.toml root and a workflow file, and call it three times. On the real tree it must report nothing. On a temporary copy of ci.yml with the line `cargo test -p borzoi-verdict --verbose` removed it must report borzoi-verdict; no existing check would report that today. On a copy in which borzoi-oracle-harness has only lint's `--lib hostile::` run, it must report borzoi-oracle-harness.

**Files.** `tools/ci/detect-changes.test.sh`

**Suites.** 

**Note.** All members are covered today, so this guards the next crate. The script runs outside `nix develop`: read members from the root Cargo.toml and each member's `name = ` line, and don't call cargo; crates/lsp is `borzoi`. Two traps in ci.yml: one command names two packages (-p borzoi-cst -p borzoi-print), and one build is --no-run. Exempt corpus-diff with the reason that the ungated corpus-diff job runs its tests through project-corpus-gate.sh, and correct the existing exemption comment, which says the crate has no test job. The lint job already runs this script, so no workflow file changes.

**What the first reader found on 1165.** `detect-changes.test.sh` checks that each `crates/*` directory routes to a filter and that each declared `test-*` job is in the required aggregate, but nothing checks that a job runs a crate's tests. All workspace members are covered today, so this guards the next crate and does not uncover a present gap. Root cause: `tools/ci/detect-changes.test.sh` derives routing and aggregation from the tree and ci.yml, but never the set of packages whose tests run. The script runs in the lint job outside `nix develop`, so read members from the root Cargo.toml and each member's `name = ` line and do not call cargo; the names sit on line 2 of each manifest, and crates/lsp is `borzoi`. Two traps: ci.yml:424 names two packages in one command (`-p borzoi-cst -p borzoi-print`), and ci.yml:436 is a `--no-run` build. Exempt corpus-diff with the reason that the ungated corpus-diff job runs its tests through project-corpus-gate.sh, and correct the existing exemption comment in the script, which says the crate has no test job. No workflow file changes. Same file as 1382 and 1478.
- tools/ci/detect-changes.test.sh:229 onward, 'coverage guard': `for cdir in "$repo_root"/crates/*/; do` asserts only `routes to a filter`
- tools/ci/detect-changes.test.sh, 'required-check aggregate coverage': `declared_test_jobs=` compares job names only
- Cargo.toml:3: `members = [` lists 13 packages, including tools/astgen and tools/stats, which the crates/* loop never visits
- .github/workflows/ci.yml:1425: `cargo test -p borzoi-verdict --verbose`; removing that job and its aggregate entry fails nothing
- .github/workflows/ci.yml:424, 588, 681, 752, 804, 868, 941, 1171, 1374, 1425, 1477: whole-package runs for the twelve members other than corpus-diff
- tools/ci/project-corpus-gate.sh:81: `cargo test -p borzoi-corpus-diff --features surface-reference` covers corpus-diff in its own job

## 3. An offset inside a leading byte-order mark is line 1, column 0

Issue: [1652](https://github.com/WoofWare/borzoi/issues/1652). Size S. Value: wrong answer contrived.

**Claim.** LineIndex::position(byte) returns (1, 0) for every byte offset 0, 1 and 2 of a text that starts with U+FEFF. Every other offset answers as it does now, and an offset inside any other multi-byte character stays unclaimed.

**First test.** In mod tests of crates/oracle-harness/src/fcs_position.rs add an_offset_inside_the_mark_is_line_one_column_zero: LineIndex::new("\u{feff}a"), and for byte in 0..3 assert position(byte) == (1, 0). Today byte 1 panics with 'start byte index 1 is not a char boundary'. The expected value is our own documented contract.

**Files.** `crates/oracle-harness/src/fcs_position.rs`

**Suites.** borzoi-oracle-harness

**Note.** Prefer the code fix to narrowing the doc comment: it is one early return before the slice, when byte <= starts[1].

**What the first reader found on 1652.** LineIndex::position still slices source[base..byte] with base clamped to byte, so byte 1 or 2 of a text starting with a byte-order mark slices inside the three-byte character and panics. Its doc comment promises line 1, column 0 there. Root cause: crates/oracle-harness/src/fcs_position.rs::LineIndex::position: for a byte before starts[1] it sets base = byte and slices the empty range source[byte..byte], but byte 1 or 2 is not a character boundary of the mark, so str indexing panics. Answer (1, 0) before slicing when byte <= starts[1]. Prefer the code fix to narrowing the doc comment: it is one early return.
- crates/oracle-harness/src/fcs_position.rs:78 'An offset inside a leading byte-order mark is line 1, column 0.'
- crates/oracle-harness/src/fcs_position.rs:82 'let base = self.starts[line].min(byte);'
- crates/oracle-harness/src/fcs_position.rs:83 'let col = self.source[base..byte].encode_utf16().count();'

## 4. The cargo target directory is checked for stray project files too

Issue: [1442](https://github.com/WoofWare/borzoi/issues/1442). Size S. Value: test gap.

**Claim.** An unfiltered run of the tests/all binary of borzoi, borzoi-msbuild, borzoi-assembly or borzoi-sema, the four crates that use the harness and make trees under CARGO_TARGET_TMPDIR, with a SEARCHED_NAMES entry in or above that directory, fails one test whose message names the file and the directory. Literal paths such as /tmp stay a stated non-claim, as does a directory chosen by a selector variable (BORZOI_PATH_SPELLING_ROOT, BORZOI_IMPORT_GRAPH_ROOT).

**First test.** In temp_root's unit tests: plant global.json one level above a fixture directory and call a new assert_target_tmpdir_clean(root) under catch_unwind. It must panic with a message naming the file, the directory and CARGO_TARGET_DIR. The function does not exist today, so this fails to compile. End to end: with CARGO_TARGET_DIR=<scratch>/t and an empty <scratch>/global.json, `cargo test -p borzoi-assembly --test all target_tmpdir` matches no test today; afterwards target_tmpdir_holds_no_searched_file fails, naming <scratch>/global.json.

**Files.** `crates/oracle-harness/src/temp_root.rs`, `crates/oracle-harness/AGENTS.md`, `crates/lsp/tests/all/main.rs`, `crates/msbuild/tests/all/main.rs`, `crates/assembly/tests/all/main.rs`, `crates/sema/tests/all/main.rs`

**Suites.** borzoi-oracle-harness

**Note.** The change in the four consumer crates is one new test each, so run only that test there (`--test all target_tmpdir`) and not their whole suites; say so in the commit. cst's and nuget's tests make nothing under CARGO_TARGET_TMPDIR, so leave them out. borzoi-verdict's do, but that crate does not use the harness and its fixture is a copy of a Rust crate: leave it out too and say so in the module doc. env!("CARGO_TARGET_TMPDIR") exists only when cargo compiles an integration test, so each main.rs passes it in, beside this_binary_unwinds. Generalise `check` to take the root's name and the variable that moves it. Don't add .git to SEARCHED_NAMES: the target directory is inside the repository.

**What the first reader found on 1442.** The `tempdir` module the issue describes never landed; #1459 merged a sentinel over the temporary directory instead. The gap is still there: about a dozen suites in lsp, msbuild, assembly and sema build real project trees under CARGO_TARGET_TMPDIR, which nothing checks and which sits under /private/tmp when an agent sets CARGO_TARGET_DIR there. One check of that root per test binary covers existing and new trees with no source scan. Root cause: crates/oracle-harness/src/temp_root.rs::assert_clean checks only std::env::temp_dir(). Nothing calls temp_root::check on the other directory test trees are rooted in, and check's message speaks only of the temporary directory and TMPDIR. env!("CARGO_TARGET_TMPDIR") exists only when cargo compiles an integration test, so each tests/all/main.rs must pass it in, beside this_binary_unwinds. Generalise check to take the name of the root and the variable that moves it. The new test names the cause; it does not run first, so other tests in the binary may fail beside it, which is the same guarantee the library sentinel gives. In a normal checkout it passes: I found no listed name in the repository's root, ~/Documents/GitHub, ~/Documents, the home directory or /. Do not add .git to SEARCHED_NAMES (see #1441): the target directory is inside the repository. borzoi-verdict's tests also use CARGO_TARGET_TMPDIR, but the crate does not depend on the harness and its fixture is a copy of a Rust crate, so leave it out. The only test I found that roots a tree at a literal path is the macOS sandbox test (crates/oracle-harness/tests/sandbox.rs:267), which starts shell scripts, not .NET.
- crates/oracle-harness/src/temp_root.rs:39 '(`CARGO_TARGET_TMPDIR`, a literal path) is not checked (#1442)'
- crates/lsp/tests/all/reference_set_msbuild_diff.rs:438 'PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("refset-{label}-{nonce}"))'
- crates/msbuild/tests/all/fsproj_packageref_generative_diff.rs:555 'Path::new(env!("CARGO_TARGET_TMPDIR"))'
- crates/msbuild/tests/all/common/compile_order.rs:529 'Path::new(env!("CARGO_TARGET_TMPDIR"))'
- crates/assembly/tests/all/common/mod.rs:1010 'PathBuf::from(env!("CARGO_TARGET_TMPDIR"))'
- crates/oracle-harness/src/tempdir.rs does not exist; its commits (263e337a1 and later) are on claude/1193-hermetic-upward-walks only

## 5. The searched names include every file our own evaluator looks upward for

Issue: [1441](https://github.com/WoofWare/borzoi/issues/1441). Size S. Value: test gap.

**Claim.** Every file name that borzoi-msbuild's evaluator probes in a directory above a project's own tree is in SEARCHED_NAMES, checked against the probes its Observer records over a fixed set of fixture projects. The list also holds the names the pinned SDK's own targets search upward for: .editorconfig and .globalconfig. borzoi-nuget's settings walk is outside the check; the three names it looks for are already in the list. Names looked up only inside dotnet's binaries stay a stated non-claim.

**First test.** In borzoi-msbuild's with_imports_tests/read_set.rs: evaluate a project two directories deep, with imports followed, whose file breaks a rule a parse configuration may relax (copy the input of a_rule_a_parse_configuration_may_relax_is_claimed_only_where_none_can_apply). Collect every path the Observer recorded whose parent is a strict ancestor of the fixture's root, leaving out a path that is itself an ancestor of the root, and assert that each file name is in temp_root::SEARCHED_NAMES. Today it should fail on Directory.Parse.config. A companion in temp_root's tests plants Directory.Parse.config above a root: check(root) returns Ok(()) today and should be an error naming the file.

**Files.** `crates/oracle-harness/src/temp_root.rs`, `crates/oracle-harness/AGENTS.md`, `crates/msbuild/src/with_imports_tests/read_set.rs`

**Suites.** borzoi-oracle-harness, borzoi-msbuild

**Note.** The test goes in read_set.rs and not in with_imports_tests/rejection.rs, because foundation 1779 rewrites that file; its plan keeps the upward probe itself. A query about an ancestor directory, a listing or a stat of it, also has a parent above the fixture's root, which is why the test leaves those paths out. borzoi-nuget has no Observer: its walk reads through the SettingsFs trait and probes only WALK_FILE_NAMES.

This answers less than the issue asks, which is a trace of every dotnet child, so say so and leave the issue open. First confirm which paths the Observer records: that was not traced. FixtureStore::open uses the same list over $HOME/.cache, so a developer with ~/.editorconfig would have the store refuse to open: check the two new names in a separate list that the store does not read, or say that you accepted it. State why .git is excluded.

**What the first reader found on 1441.** SEARCHED_NAMES is still a hand list, and it is incomplete today. Our own evaluator looks for Directory.Parse.config in every directory above a project, and the SDK's targets look for .editorconfig and .globalconfig the same way; none of the three is listed. The full trace of every dotnet child that the issue asks for is not a closed claim, so this narrows it to our own probes plus names read from the SDK's targets. Root cause: crates/oracle-harness/src/temp_root.rs::SEARCHED_NAMES is written by hand and compared with nothing. It misses Directory.Parse.config, which rejection.rs::parse_configuration_may_apply searches for upward. Confidence is low because this answers less than the issue asks. A trace of the dotnet children needs root for fs_usage on macOS, or strace on Linux with the .NET SDK, and strace is not in flake.nix; run it later as a one-off measurement if wanted. Do not add .git: FixtureStore::open uses the same list over $HOME/.cache, where a dotfiles repository in $HOME is normal, and the check #1442 wants over CARGO_TARGET_TMPDIR would always find this repository's own .git. State that exclusion with its reason. A developer with ~/.editorconfig would have the fixture store refuse to open, so either check that list separately or accept it knowingly (this machine has none). SEARCHED_NAMES pairs each name with the reader named in the failure message. #1779 rewrites rejection.rs but keeps the load-time judgement that uses this probe, so check that the probe still exists. Confirm which paths the Observer records before relying on it; I did not trace that code.
- crates/oracle-harness/src/temp_root.rs SEARCHED_NAMES: global.json, Directory.Build.props, .targets and .rsp, Directory.Packages.props, and three nuget.config spellings; nothing else
- crates/msbuild/src/evaluator/rejection.rs:1000 'state.entry_project_dir.ancestors().any(|dir| {' and :1002 'dir.join("Directory.Parse.config")'
- SDK 10.0.203 Roslyn/Microsoft.Managed.Core.targets:139 '_AllDirectoriesAbove Include="@(Compile->GetPathsOfAllDirectoriesAbove())"', :142 "Combine('.editorconfig')", :145 "Combine('.globalconfig')"
- SDK 10.0.203 Sdks/Microsoft.Build.Tasks.Git/build/Microsoft.Build.Tasks.Git.targets:25 '<Microsoft.Build.Tasks.Git.LocateRepository' (looks for a repository above the project)

## 6. An overflowing pump names its case, and the comments say how

Issue: [1674](https://github.com/WoofWare/borzoi/issues/1674). Size S. Value: test gap.

**Claim.** On macOS and Linux, when a callback run by on_pump_stack overflows its stack, the process's stderr names the case under libtest's default capture, through the pump thread's name. A test holds this. The captured `eprintln!` and the comments that credit it are gone. An abort that is not a stack overflow (process::abort(), a failed allocation) names no case, and the doc comment says so.

**First test.** In the tests of crates/oracle-harness/src/xml_pump.rs, a new `overflow` case of `child` that recurses without end inside on_pump_stack("the overflow", ..). Run the child without --nocapture, expect it to die, and require both `pump the overflow` and `has overflowed its stack` on its stderr. By Rust's std source (sys/pal/unix/stack_overflow.rs prints the thread's recorded name to the real stderr) this passes today, so show it red by removing `.name(..)` from on_pump_stack.

**Files.** `crates/oracle-harness/src/xml_pump.rs`, `crates/msbuild/tests/all/xml_nesting_pump.rs`, `crates/nuget/src/dgspec/xml_nesting_pump.rs`

**Suites.** borzoi-oracle-harness

**Note.** Passing at first is expected and is not a reason to skip: the red state is the mutation. The issue proposes writing the label uncaptured; don't, because it would print a line for every pumped path in every ordinary `cargo test` run. run_child asserts success, so the overflow case needs a runner that accepts a failing child. The existing test the_label_is_printed_before_the_callback_runs and its `label` case go with the eprintln. The module docs of the msbuild and nuget pumps both say the last `pump:` line names the path; correct them. Say in the commit that the issue's abort() case is left as a stated non-claim, so that the maintainer can decide whether to close it.

**What the first reader found on 1674.** The `eprintln!` label is captured, as the issue says, but a stack overflow does not lose the case's name. `on_pump_stack` names the thread `pump {label}`, and Rust's overflow handler prints that thread name to the process's own stderr, which libtest does not capture, before it aborts. So the one abort the pumps exist to show already names its case; I read this from source and did not run it. Before closing, confirm with one run: a child case that recurses without end inside `on_pump_stack`, without `--nocapture`, should print `thread 'pump <label>' (...) has overflowed its stack`.

What remains is wording. The doc comment at xml_pump.rs:90-92 credits the printed line, not the thread name, and so does the comment on `the_label_is_printed_before_the_callback_runs`. A callback that ends the process some other way (`abort()`, a failed allocation) does still lose the label.

The issue's proposed fix, an uncaptured write, would print a line for every pumped path in every ordinary `cargo test` run. If anything is changed, a better one-commit cleanup is to drop the `eprintln!`, correct the comments and add the overflow child case as the test. It is pure Rust and under 100 lines.
- crates/oracle-harness/src/xml_pump.rs:96 '.name(format!("pump {label}"))', there since 74281a80f (2026-11-09), before the issue was filed
- Rust std (the /nix/store/1a09fybb...-rust-lib-src copy) std/src/sys/pal/unix/stack_overflow.rs:129 'rtprintpanic!("\nthread '{name}' ({tid}) has overflowed its stack\n")'
- same source, std/src/rt.rs:43 rtprintpanic writes to 'crate::sys::stdio::panic_output()', not the capturable stream
- crates/oracle-harness/src/stack_probe.rs:43 'const OVERFLOW_MESSAGE: &str = "has overflowed its stack"': the repo already relies on this message from spawned threads
- crates/oracle-harness/src/xml_pump.rs:94 'eprintln!("pump: {label}");' is the captured line the issue is about
