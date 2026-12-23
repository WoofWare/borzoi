# Fix what the review found in `lsp-stale-libraries`

Stack `fix-lsp-stale-libraries`. Branch: `claude/night/fix-lsp-stale-libraries`.

Read `night/brief.md` first, for how the code is written and what this machine needs. The original tickets are in `night/stacks/lsp-stale-libraries.md`.

**This stack starts somewhere else.** The session that wrote `claude/night/lsp-stale-libraries-fo0oz1` has finished. Start from the tip of its branch and leave that branch alone:

    git fetch origin claude/night/lsp-stale-libraries-fo0oz1
    git switch -c claude/night/fix-lsp-stale-libraries FETCH_HEAD
    git push -u origin HEAD

An independent reviewer read those commits, and a second agent tried to refute each finding below and couldn't. Neither of them ran anything, so a finding can still be wrong.

For each one, in order:

1. **Reproduce it.** Write or strengthen the test that shows it. If it doesn't reproduce, leave the code alone and say so in your last message.
2. **Make the smallest fix that is certainly right.** Declining to answer, deleting, or narrowing the claim all count. Don't widen a claim to answer a finding.
3. **Fold it into the commit it belongs to**, with `git commit --fixup <commit>` and `git rebase --autosquash`, so the branch stays one commit for each ticket. Correct that commit's message if it now says something untrue.

Tidiness findings can go in without a test. When all are dealt with, run the suites the original tickets list and push. Then push one empty commit titled `done: review of lsp-stale-libraries`, so the coordinator knows you have finished.

## 1. A library source deleted together with its folder counts as Unchanged, so the stale DLL is still served

R1: wrong on realistic code. In `b1a385fc5`, at `crates/lsp/src/built_from.rs:329`.

**What goes wrong.** Lib compiles Lib.fs and Feature/New.fs and is built on a feature branch. `git switch main` removes Feature/New.fs, and git also removes the emptied Feature/ folder. Lib.fs is the same on both branches.

read_build records Lib.fs as Same and Feature/New.fs as AbsentWithDirectory, with in_project = true. freshness then answers Unchanged. At the head of the branch, LibraryBuilds::freshness therefore leaves the feature-branch DLL in App's env. `New.thing` in App hovers with its old type, where the compiler says it is not defined. If New.fs held an [<AutoOpen>] module, it can also shadow a name in valid App code.

Had New.fs sat beside Lib.fs, the same switch would answer Changed. The maintainer's ruling is to decline when the files on disk prove the last build is out of date. A recorded in-project source that no longer exists proves that. The 'Not seen' list on ReferenceOutcome::Resolved does not name this case either.

**Evidence.** built_from.rs:185-191 maps an absent file whose parent is not a directory to OnDisk::AbsentWithDirectory. Line 329 maps `OnDisk::Same { .. } | OnDisk::AbsentWithDirectory | OnDisk::Unreadable => false`.

The plan added the exemption for builds whose directory had moved. The guard `if !sources.iter().any(|source| source.in_project) { return NoEvidence }` already returns before this match for those, because a moved build's recorded paths are not inside the project's real directory.

The property test cannot catch it: naive() (about line 983) encodes the same exemption, `path.parent().is_some_and(|dir| ... m.is_dir())`.

**Suggested fix.** Delete OnDisk::AbsentWithDirectory and its is_dir read, so any recorded source with a checksum that is absent counts as Changed. The in_project guard still covers moved builds. Update naive() and the module docs to match. The cost is a decline when a library's obj folder is deleted but its bin is kept.

**Second reader.** I traced this and found no guard that stops it. With Feature/ gone, read_stamped on Feature/New.fs fails as absent and is_dir(parent) is false, so the source is recorded as OnDisk::AbsentWithDirectory. real_path falls back to the deepest ancestor that resolves, so in_project is still true, and Lib.fs is in the project anyway. The NoEvidence guard is therefore skipped. In freshness, the AbsentWithDirectory arm answers false, so the result is Unchanged. LibraryBuilds::leave_out_changed acts only on Changed, so the feature-branch DLL stays in App's env. Nothing else compares the Compile list with the recorded documents.

The ticket and the module docs do state the rule 'gone while its directory still exists'. The maintainer's ruling is to decline when files on disk prove the last build is out of date, and a missing recorded in-project source is that proof. The result is a wrong answer, not a decline. The 'Not seen' list on ReferenceOutcome::Resolved covers an added file but not this case. The property test's naive() encodes the same exemption, so it cannot catch it. A git switch that removes a folder is ordinary use, so R1 is right.

The exemption isn't needed for moved builds, which the in_project check already covers. Its only other effect is to tolerate a deleted obj folder, and declining there is allowed.

## 2. A library whose source folder was renamed or removed since its build is still served as current, and the 'Not seen' list omits this

R1: wrong on realistic code. In `0d6dd886b77f92155d8c3d33b9709ddc007e88fa`, at `crates/lsp/src/semantic.rs:3794`.

**What goes wrong.** Lib has `Core/Answers.fs` (`module Answers`, `let answer = 41`) and is built. The user then runs `git mv Lib/Core Lib/Kernel`, updates the Compile item in Lib.fsproj, and changes the value to `let answer = "41"`, without rebuilding. Checking out a branch that lacks the folder does the same to the old path, because git removes emptied directories.

The debug file still records `Lib/Core/Answers.fs`. That file and its directory are both gone, so it is graded `AbsentWithDirectory`, which never counts as changed. The generated `obj/.../Lib.AssemblyInfo.fs` is still there and unchanged. `freshness` therefore answers `Unchanged`, the old DLL stays in App's env, and the env is marked complete.

Hover on `Answers.answer` in App says `int`. A rebuild, or FCS reading Lib from source, says `string`. It should decline, because a recorded source inside the project is provably no longer there.

**Evidence.** - built_from.rs:186-189 maps an absent file whose directory is also absent to `OnDisk::AbsentWithDirectory`.
- built_from.rs:329 returns `false` (not changed) for it.
- `real_path` still places the file inside the project, so `in_project` holds and the answer is `Unchanged`, not `NoEvidence`.
- The assumption on `ReferenceOutcome::Resolved` (semantic.rs:3790-3802) says each recorded source is checked against the file. Its 'Not seen' list has 'a source that cannot be read' but not a source gone with its directory. The commit message's list omits it too.
- README.md:30 says that editing one of the library's sources costs its consumers their assembly answers.

Caveat: the rule itself comes from the earlier `built_from` commit, whose module doc states it (line 30). The list's 'any other project ... change' covers the .fsproj edit, but not the missing recorded source.

**Suggested fix.** Count a source gone with its directory as Changed when it is `in_project` and not under the project's `obj` (cleaning `obj` is the case the exemption is needed for). If that is not wanted, add 'a source gone together with its directory' to the 'Not seen' list on `ReferenceOutcome::Resolved`.

**Second reader.** I traced it and it happens. After `git mv Lib/Core Lib/Kernel`, reading the recorded path fails as absent and `is_dir(Lib/Core)` is false. read_build therefore grades it `AbsentWithDirectory` (built_from.rs:186-189), and freshness returns false for that grade (line 329). `real_path` goes through the deepest ancestor that resolves, so `in_project` is still true. The answer is `Unchanged`, not `NoEvidence`. `fsharp_project_ref_outcome` looks only at output name, framework and existence, so the old DLL is served in an env marked complete, and hover says `int` where a rebuild says `string`.

Best defence: the ticket and the `built_from` module doc both choose this rule, and the list on `Resolved` disclaims 'a source file added' and 'any other project change'. That does not cover it. The maintainer's ruling is to decline when the files on disk prove a copy is out of date. A recorded source inside the project and outside `obj` that no longer exists proves that, and the same deletion with the folder left in place is already treated as Changed. The 'Not seen' list omits the case, and README.md:30 promises a decline after an edit to a source. Renaming a folder is ordinary, so R1 stands. The rule itself comes from b1a385fc5; this commit makes it affect answers.

## 3. No test covers the claim that a buffer over AssemblyInfo.fs is held to the new-commit rule

R3: a test checks less than it claims. In `bd7a70db901d57c3c0915885fbc8d7d578b71e60`, at `crates/lsp/src/built_from.rs:321`.

**What goes wrong.** Delete `|| new_commit(source, bytes)` from the buffer arm of `freshness`. A buffer over `obj/Debug/net10.0/Lib.AssemblyInfo.fs` that differs only in the version string then answers Changed instead of Unchanged, and every test still passes. The commit message says "An open buffer over such a file is held to the same rule, with or without a byte-order mark", and its mutation list mentions only the `*.AssemblyInfo.fs` gate on that route. The failure direction is a decline, so this is a coverage gap and not a wrong answer.

**Evidence.** `assembly_info_answer`, which every positive and near-miss case and both property tests use, ends in `freshness(&reading, |_| None)`, so it never supplies a buffer. The only test that injects a version and also supplies a buffer is `a_new_commit_in_a_buffer_of_another_source_is_a_change`. Its source is `<project>/Info.fs`, so `assembly_info` is false and it expects Changed. The generated test `the_rule_agrees_with_hashing_everything_afresh` uses the minimal PE, which names no version, so `informational_version` is None and `new_commit` is always false. At the head of the branch, the NewCommit state in `stale_reference_answers.rs` rewrites the file on disk only (`rewrite_assembly_info`).

**Suggested fix.** Drop the rule from the buffer arm: keep only `source.checksum.is_checksum_of(bytes)` there, and delete the buffer sentence from the claim. An edited buffer over a generated file then counts as changed, which is a decline. Otherwise, add one assertion with a buffer over the `INFO` path, with and without the mark in the recorded bytes.

**Second reader.** The buffer arm of `freshness` does apply `new_commit`, and the commit message claims it ("An open buffer over such a file is held to the same rule, with or without a byte-order mark"). I found no test that would fail if it were removed. `assembly_info_answer` always ends in `freshness(&reading, |_| None)`. `a_new_commit_in_a_buffer_of_another_source_is_a_change` uses `<project>/Info.fs`, where `assembly_info` is false, and expects Changed either way. The generated test's sources are all named `Lib.fs` or a hostile name in `d{i}` directories, over a PE that names no version. In stale_reference_answers.rs, NewCommit rewrites the file on disk only, and the buffer states open the libraries' sources through `open_sources`. stale_reference_sessions.rs buffers only `Lib.fs`. Precondition the report leaves implicit: the file on disk must differ too, because otherwise the DLL's version is never read. The commit states that limit. With the rule removed the result is only a decline, so this is a coverage gap and not a wrong answer. Settled by reading; running the suite with that disjunct deleted would confirm it.

## 4. The unit test says each reported file is read every time, but every answer it uses reports one file

R3: a test checks less than it claims. In `fd13c7568`, at `crates/lsp/src/semantic.rs:8887`.

**What goes wrong.** Change the loop in `ask_until_compiled_as_on_disk` to stop at the first file that differs, for example `meta.compiled_files.iter().all(|file| …)`. An answer whose first file differs then records none of the files after it, which is what the code comment says must not happen ("Every file is read, past the first that differs, so that each joins the read set"). The unit test still passes, because each fake answer holds exactly one `CompiledFile`. The end-to-end table never produces a mismatch, so it doesn't notice either. The result of the mutation is a reference that stays unread after a later edit to one of the skipped files, not a wrong answer.

**Evidence.** - Test doc, semantic.rs:8886-8887: "Each reported file is read through the observer every time." The commit message says of this test: "each reported file is in the read set".
- The `answer` closure builds `compiled_files: vec![CompiledFile { … path: source.clone(), … }]`, one element.
- The only check on reads is `reads.reads().iter().any(|read| read.path == source)`, which one read of that one file satisfies.

**Suggested fix.** Have the fake answer report a second file, listed after the one that differs, and assert that both paths are in the read set. Otherwise drop the sentence from the test's doc and from the message.

**Second reader.** Confirmed by reading; I did not run the mutation. The `answer` closure in `a_csharp_reference_is_asked_again_once_where_a_compiled_file_moved` builds a `compiled_files` vector with one element. The only check on reads is `reads.reads().iter().any(|read| read.path == source)`. With one file, `iter().all(...)` and the full loop read exactly the same thing, so a version that stops at the first mismatch passes all three cases.

No other test calls the function with a mismatch. The rows of `CS_EDITS` edit files between generations, not during a compile, so every reported file matches and a short-circuiting `all` still reads them all. reported_sources.rs tests only the helper's report.

The code comment ("Every file is read, past the first that differs, so that each joins the read set"), the test's doc ("Each reported file is read through the observer every time") and the commit message ("each reported file is in the read set") all claim a property that no test checks. The product code is correct today, so R3 is right. Running the mutation would settle it finally.

## 5. The `#line` row only covers a target that does not exist, but the claim is that `#line` targets have no checksum

R3: a test checks less than it claims. In `3931efd77`, at `crates/assembly/tests/all/pdb_build_documents.rs:161`.

**What goes wrong.** A project uses FsLex, so the generated Lexer.fs holds `# 1 "Lexer.fsl"` and Lexer.fsl exists in the project. fsc opens the named file and records its SHA-256.

read_build therefore keeps Lexer.fsl as a recorded source, and editing it answers Changed. The L1 message ("the file a `#line` directive names gets a row of its own with no checksum"), the L3 message and the built_from.rs module docs all say such a document has no checksum and is ignored.

If the generated file is checked in and the .fsl is not a build input, an ordinary rebuild does not recompile, because CoreCompile's Inputs list only the Compile items. The library then stays Changed after the user rebuilds it.

**Evidence.** The fixture's directive is `# 1 "Elsewhere.fs"`, and shapes() writes no Elsewhere.fs. The pinned `<project>/Elsewhere.fs no checksum` row is therefore the missing-file case.

In ilwritepdb.fs, checkSum does `use file = FileSystem.OpenFileForReadShim(url) ... Some(guid, checkSum) with _ -> None`. There is no checksum only when the open fails.

The Shape struct has a `compiled` field for a file that is written but not compiled, yet every shape sets it to true. built_from.rs:27-29 repeats the claim: "ignored (fsc records `<project>/unknown` so, and the file a `#line` names)".

**Suggested fix.** Narrow the claim in built_from.rs to "a file a `#line` names that did not exist at the build". Then either add one existing `#line` target with compiled: false and pin its row, or delete the unused `compiled` field.

**Second reader.** The compiler source confirms it. IlxGen applies line directives and gets the document from memoize_file, which resolves the named path against the project directory. The PDB writer then calls checkSum doc.File, which opens that file and returns None only if opening or hashing throws. An existing `#line` target therefore gets a real checksum.

The fixture names Elsewhere.fs, which shapes() never writes, so the pinned `<project>/Elsewhere.fs no checksum` rows show only the missing-file case. Every shape sets compiled: true, so the field that could express 'written but not compiled' is unused.

The L1 and L3 commit messages and built_from.rs lines 27-29 at the head of the branch all state without qualification that a `#line` target has no checksum and is ignored. That is false for an existing Lexer.fsl. The product effect is only an extra Changed, which is a decline, so this is a test and doc claim wider than what was checked. R3 is right.

## 6. No test shows that an indirectly referenced library, or an edit to an `.fsi`-screened one, is noticed on its own

R3: a test checks less than it claims. In `0d6dd886b77f92155d8c3d33b9709ddc007e88fa`, at `crates/lsp/tests/all/stale_reference_answers.rs:125`.

**What goes wrong.** Restrict `LibraryBuilds::read` to App's own direct `<ProjectReference>`s, so that `Deep` (reached through `Mid`) is never checked. Every test still passes.

Each edited state edits Lib, Deep and Screened together. Once Lib alone is left out the env is incomplete, and an incomplete env declines every name read from any assembly. The `DeepAnswers.*` and `ScreenedAnswers.*` rows therefore read `declined` even if stale Deep and Screened DLLs are still being served.

With that mutation, a user who edits only Deep would still be told `int` for `DeepAnswers.answer`.

**Evidence.** - `const EDITED: [&Library; 3] = [&LIB, &DEEP, &SCREENED]` is what every edited state writes or opens. No state edits one of them alone.
- `seal_assembly_readings` (crates/sema/src/resolve.rs) demotes every assembly-rooted resolution when `identities_incomplete()`.
- The test's own `System.String` assertion relies on this: 'no edited library declares it, and an env short of one declines it all the same'.
- The module doc still presents the three libraries as three covered cases: direct, through `Mid`, and `.fsi`-screened.
- The other tests of the pass each have one directly referenced library: `stale_reference_sessions` (App to Lib), `a_library_build_read_is_in_the_env_read_set` (P to Q), and the unit test (App to MiniLibFs).

**Suggested fix.** Add a state that edits only Deep's source and asserts the out-of-date hover, or give the .NET-free sessions fixture an App to Mid to Lib chain. Otherwise, say in the module doc that the edited states do not tell the libraries apart.

**Second reader.** Every edited state writes or opens the edited text of Lib, Deep and Screened together (`EDITED`, `write_sources`, `open_sources`). Once Lib alone is left out, the env is incomplete, and `seal_assembly_readings` demotes every Entity, Member and UnionCase reading. The `DeepAnswers.*` and `ScreenedAnswers.*` rows would then read `declined` even if those DLLs were still served. The test's own `System.String` assertion relies on that effect. In the built, new-commit, undone and rebuilt states the libraries should be served anyway, so skipping Deep changes no row there.

The other tests of the pass (the unit test in semantic.rs, `stale_reference_sessions`, and the sibling in `env_read_set_soundness`) each have one directly referenced library. Nothing would fail if `LibraryBuilds::read` skipped indirect edges, although the commit claims the whole 'reference closure' and the module doc presents direct, indirect and `.fsi`-screened as covered cases. The product code is right today, because it iterates over all edges, so this is only a test gap.

## 7. Nothing checks that additional files and analyzer config files are reported

R3: a test checks less than it claims. In `ee84580f5eb61b40dccb0546227294fa4bce10b2`, at `crates/lsp/tests/all/csharp_sidecar/reported_sources.rs:43`.

**What goes wrong.** Delete `.Concat(project.AdditionalDocuments).Concat(project.AnalyzerConfigDocuments)` from `BuildService.CompiledFiles`. Both new tests still pass, although the claim, the protocol docs and the test file's header all say these files are listed.

The next commit on the branch relies on the list to notice edits. With those files missing from it, an edit to an `<AdditionalFiles>` input or an `.editorconfig` would go unseen without a watch event, and no test would say so.

**Evidence.** - `a_library_reports_its_sources_and_project_file` asserts presence only for `[&csproj, &plain, &bom, &utf16]`.
- `a_closure_reports_every_projects_files` asserts presence only for the two project files and two `.cs` files.
- `mismatches` checks only the files that were reported, so a missing category passes.
- Neither fixture declares an additional file or writes an `.editorconfig`.
- A search of `tools/csharp-sidecar.tests` finds no use of `CompiledFiles`.
- The test file's header says the response lists 'additional files and analyzer config files that have a path'.

**Suggested fix.** In the first test's fixture, write an `.editorconfig` and one `<AdditionalFiles Include="extra.txt" />`, and add both paths to the list of files that must be reported.

**Second reader.** `BuildService.CompiledFiles` concatenates `AdditionalDocuments` and `AnalyzerConfigDocuments`, and no test requires either. The first test asserts presence only for the csproj and three `.cs` files. The closure test asserts two project files and two `.cs` files. `mismatches` checks only files that were reported, and the cache-hit check compares the two responses with each other, so a missing category passes all of them.

Neither fixture declares an `<AdditionalFiles>` item or writes an `.editorconfig`. In `tools/csharp-sidecar.tests`, the only `.editorconfig` mention is in `CacheKeyTests`, which tests the key and not the report. The next commit's tests edit `.cs`, `.csproj` and import files, or use a fake answer. The commit's claim and the test file's header both name these two categories, so the test checks less than it says.

## 8. The boundaries.tsv row says the session test runs under a clock ahead of every stamp, but it runs on the host's clock

R4: tidiness. In `5a5427d288a3462878f8408ac0ff5668a9a25296`, at `crates/oracle-harness/src/hostile/boundaries.tsv:194`.

**What goes wrong.** The row for `stale_reference_sessions.rs` justifies `not-applicable` with "under a clock ahead of every stamp" and "a change a stamp cannot see is the incremental state machine's to draw". The test does the opposite. It uses the host's clock so that same-size writes inside the racy window are read again, and it draws such writes. A reader of the table would conclude that this harness hides racy stamps and excludes those changes.

**Evidence.** `server()` in stale_reference_sessions.rs sets `state.clock = Clock::Host;`. Its doc says "Its clock is the host's: the scripts change the disk while it runs, and a rebuild writes files of the same sizes, so a stamp taken within the racy window must be read again." The commit message also says "The server runs on the host's clock". `TEXTS[0]` and `TEXTS[1]` have the same length. The doc of `Clock::HostAhead` in vfs.rs says it is "Only for a test whose disk does not change while the server runs".

**Suggested fix.** In the row, delete "under a clock ahead of every stamp," and the final clause "and a change a stamp cannot see is the incremental state machine's to draw".

**Second reader.** The row, at the commit and at the head, says "under a clock ahead of every stamp". `server()` in stale_reference_sessions.rs sets `state.clock = Clock::Host`, also at both. Its doc says the clock is the host's so that a stamp taken within the racy window is read again, and the commit message says the same. `HostAhead`, the clock the row describes, is documented as only for a test whose disk does not change while the server runs, and this test's disk does change. The final clause is misleading too: the scripts do draw same-size writes with no watch event (`TEXTS[0]` and `TEXTS[1]` are the same length). The `not-applicable` verdict still stands on its other reasons, so only the wording is wrong.

## 9. The module doc still says `read_build` keeps no bytes, but it now keeps a differing AssemblyInfo.fs's bytes

R4: tidiness. In `bd7a70db901d57c3c0915885fbc8d7d578b71e60`, at `crates/lsp/src/built_from.rs:12`.

**What goes wrong.** The module doc describes `read_build` with "It keeps the verdicts, not the bytes." For a generated AssemblyInfo.fs that differs on disk, this commit makes `read_build` return the file's whole contents in the reading, and `freshness` hashes them again.

**Evidence.** Lines 12-13 of built_from.rs, unchanged by the commit: "It keeps the verdicts, not the bytes." The commit adds `pub differing_bytes: Option<Vec<u8>>` to `RecordedSource`, sets it with `if assembly_info { differing_bytes = Some(bytes); }`, and reads it in `freshness`.

**Suggested fix.** Change the sentence to: "It keeps the verdicts, and the bytes only of a generated `AssemblyInfo.fs` that differs."

**Second reader.** The module doc says of `read_build`: "It keeps the verdicts, not the bytes." This commit adds `differing_bytes: Option<Vec<u8>>` to `RecordedSource`. `read_build` fills it with the whole file for an `assembly_info` source that differs, and `freshness` hashes those bytes again through `new_commit`. The sentence is still there at the head. The field's own doc and the commit message state the exception, but the module doc's paragraph on a new commit does not say that bytes are kept, so the unqualified sentence is false.

## 10. The comment "A second attribute changed too." sits above the backslash case, not the case it describes

R4: tidiness. In `bd7a70db901d57c3c0915885fbc8d7d578b71e60`, at `crates/lsp/src/built_from.rs:592`.

**What goes wrong.** In `a_new_commit_alone_leaves_a_library_unchanged`, the comment "A second attribute changed too." is directly above the assertion about a string ending in a backslash. The assertion that does change a second attribute (`both`, with file version 2.0.0.0) has no comment.

**Evidence.** Lines 592-594: `// A second attribute changed too.` / `// A backslash ending the new string escapes its closing quote.` / `let escaped = assembly_info("1.0.0+aaa\\", "1.0.0.0");`. Line 599 is `let both = assembly_info("1.0.0+bbbb", "2.0.0.0");`, with no comment above it.

**Suggested fix.** Move `// A second attribute changed too.` down to just above `let both = ...`.

**Second reader.** Confirmed at the commit and at the head. In `a_new_commit_alone_leaves_a_library_unchanged`, "// A second attribute changed too." is directly above "// A backslash ending the new string escapes its closing quote." and the `escaped` case, which changes only the version string. The `both` case, which does change a second attribute (file version 2.0.0.0), follows with no comment. The comment is misplaced; the assertions themselves are correct.

## 11. The list of what is "still seen only through an event" names a restore child the helper doesn't have and leaves out referenced assemblies

R4: tidiness. In `fd13c7568`, at `crates/lsp/src/semantic.rs:3486`.

**What goes wrong.** The list is written as complete ("what stays unrecorded is the rest of what it read: …"), in three places and in the commit message. It is wrong in three ways.

1. It leaves out the assemblies the C# project references. Example: Lib.csproj has `<Reference Include="Dep"><HintPath>..\dep\Dep.dll</HintPath></Reference>` and Lib.cs has `public const int N = Dep.K.N;`. Rebuild Dep.dll with a new value for K.N and send no watch event. The helper does not report Dep.dll, so no read of it joins the env's read set, and App keeps Lib's old metadata. The staleness is older than this commit, but the new text says only five other things are unrecorded.

2. It names "what its `dotnet restore` child reads". The C# helper starts no restore. The on-demand restore is borzoi's own, for the F# entry project, and is already covered by `UNRECORDED_RESTORE`.

3. It lists an unsaved C# buffer among things "still seen only through a watch event". The helper reads the disk, so no event makes it see the buffer.

**Evidence.** - semantic.rs:3485-3489: "what stays unrecorded is the rest of what it read: a new `.cs` file a glob would match, a changed import such as `Directory.Build.props`, the disk where a C# buffer is unsaved, everything behind a failed compile (which reports nothing), and what its `dotnet restore` child reads."
- The same list is at observed.rs:345-348 and docs/incremental-lsp-plan.md:428-432.
- tools/csharp-sidecar/Protocol.cs, on `CompiledFileDto`: "Not reported: imported project files, directories a glob searched, and referenced assemblies." The Rust `CompiledFile` doc says the same.
- Searching tools/csharp-sidecar/*.cs for `Process` and `Restore` finds no process start and no restore call. docs/completed/csharp-sidecar-plan.md, "Out of scope": "Running `dotnet restore`. Caller must restore."

**Suggested fix.** In all three places, replace the `dotnet restore` clause with "the assemblies the C# projects reference". Move the unsaved buffer out of the "seen through an event" list and say it isn't seen at all until it is saved.

**Second reader.** I could not refute this; all three parts check out, and it is only documentation.

1. Referenced assemblies are left out. `CompiledFileDto` in Protocol.cs and `CompiledFile` in protocol.rs both say "Not reported: imported project files, directories a glob searched, and referenced assemblies". `ask_until_compiled_as_on_disk` reads only `meta.compiled_files`, so a rebuilt Dep.dll never joins the env's read set. The helper's own cache key does include reference MVIDs, but that only matters once the helper is asked. semantic.rs:3485-3489 and docs/incremental-lsp-plan.md:428-432 are written as the whole remainder ("what stays unrecorded is the rest of what it read: ...") and omit this. The staleness is older than the commit and the env still names an unrecorded reader, so only the text is wrong.

2. The helper starts no restore. tools/csharp-sidecar/*.cs has no process start and no restore call; it opens projects with `MSBuildWorkspace.OpenProjectAsync`. The completed sidecar plan puts restore out of scope. The restore child belongs to borzoi's restore.rs and is covered by `UNRECORDED_RESTORE`. The ticket did ask for "what the `dotnet restore` child reads" to be written down, but it named the docs of both constants. Calling it the helper's child is the commit's own mistake.

3. The plan and the commit message list an unsaved C# buffer as "seen only through a watch event". No event makes the helper see a buffer, and once saved it is a reported file that is seen with no event. The ticket's own list has this error too. semantic.rs only calls it "unrecorded", and observed.rs doesn't mention it, so this part applies to the plan and the message, not to all three places.

## 12. Comments and docs the commit didn't touch still say nothing records the C# sources

R4: tidiness. In `fd13c7568`, at `crates/lsp/src/semantic.rs:4654`.

**What goes wrong.** Someone reading `plan_csharp_builds`, the C# end-to-end test or the plan's per-env guarantee is told that a `.cs` or `.csproj` edit with no watch event serves stale metadata, and that nothing records what the helper read. After this commit those files are read through the env's observer and confirmed in each generation, and `CS_EDITS` pins the edits as fresh. The same files now state both.

**Evidence.** - semantic.rs:4653-4655, on `plan_csharp_builds`: "what the sidecar reads once asked is not (the `CSharpSources` input class, unwitnessed by design)".
- semantic.rs:831-834, on `invalidate_assembly_state`: "a reader that records nothing (… the C# sidecar) … Nothing records what those readers read".
- csharp_ref_assembly_env_e2e.rs:80-82: "the sidecar reads the C# sources itself, so nothing records them."
- docs/incremental-lsp-plan.md:2588-2589, under "The guarantee, stated per env": "A `.cs` or `.csproj` edit with no watch event serves stale C# metadata (the `CSharpSources` class, unwitnessed by design)".
- docs/incremental-lsp-plan.md:2429-2431: "A C# edit with no watch event serves stale metadata until the sidecar reports its read set".

**Suggested fix.** Delete the "unwitnessed by design" and "nothing records them" clauses, or point each one at `UNRECORDED_CSHARP`, which holds the current statement.

**Second reader.** The cited passages are all still there at the head, which is fd13c7568 itself, and the commit makes them wrong.

- semantic.rs:4653-4655 says what the sidecar reads once asked is not confirmed ("unwitnessed by design"). The reported files now are, through the same observer.
- csharp_ref_assembly_env_e2e.rs:80-82 says "the sidecar reads the C# sources itself, so nothing records them". `CS_EDITS` in the same file now pins `LibSource`, `LibProject` and `ReferencedLibSource` as fresh with no event.
- docs/incremental-lsp-plan.md:2588-2589, in the per-env guarantee, says a `.cs` or `.csproj` edit with no watch event serves stale metadata. That is now false for existing sources and project files.
- semantic.rs:831-834 says "Nothing records what those readers read", which is now only partly true of the sidecar.

The weakest citation is plan lines 2429-2431: "until the sidecar reports its read set" is a condition the previous commit partly met, so it reads as out of date more than false. Lines 647 and 2518-2519 of the plan have the same leftover "unwitnessed" wording.

The brief and AGENTS.md require comments to describe the code as it is now. No behaviour is affected, so R4 is right.

## 13. SourceChecksum's doc says it hashes the bytes the compiler read, but fsc re-reads the file when it writes the debug file

R4: tidiness. In `3931efd77`, at `crates/assembly/src/pdb/metadata.rs:87`.

**What goes wrong.** Lib.fs is saved while fsc is compiling it, after parsing and before the debug file is written. The recorded checksum is that of the new text, while the DLL holds the old text. Every later check answers Unchanged.

The type's doc comment promises the opposite: "the hash, under the row's algorithm, of the bytes the compiler read". A reader relying on it would take a matching checksum as proof that the DLL was compiled from those bytes. The branch's own note on ReferenceOutcome::Resolved in semantic.rs lists this race as unseen, "since the checksum is taken when the debug file is written", so the two comments contradict each other.

**Evidence.** checkSum in ilwritepdb.fs opens the file itself (`use file = FileSystem.OpenFileForReadShim(url)`), called from PortablePdbGenerator while it builds the Document table. Parsing opens it separately and earlier (ParseAndCheckInputs.fs:682).

**Suggested fix.** Change the sentence to "of the file's raw bytes when the compiler wrote the debug file", and say that this can differ from what it parsed.

**Second reader.** The compiler source confirms it. parseInputFileAux in ParseAndCheckInputs.fs opens and reads the source to parse it. checkSum in ilwritepdb.fs later opens the file again by path while the Document table is written, and hashes whatever is there then. If the file is saved in between, the recorded hash is not of the bytes that were parsed.

The SourceChecksum doc says the hash is 'of the bytes the compiler read', which a reader will take to mean the compiled text. The 'Not seen' note on ReferenceOutcome::Resolved in semantic.rs says the opposite: a source edited while the compiler was running is unseen, 'since the checksum is taken when the debug file is written'. The product limitation is already disclosed there, so only the wording of this doc comment is wrong. R4 is right.

## 14. README says hover gives the out-of-date reason wherever it declines, but declined type names blame an `open` instead

R4: tidiness. In `0d6dd886b77f92155d8c3d33b9709ddc007e88fa`, at `README.md:30`.

**What goes wrong.** App contains `let twice (n: int) = n * 2`, and its referenced Lib has been edited since its build. Hover over `int` used to describe the type. It now declines with 'This type name could be shadowed by an `open` the analyzer can't see through', even when App has no `open`. The README says 'Hover says so where it declines', meaning it says that the library's sources changed.

**Evidence.** - `in_env` (definition_availability.rs:128-140) maps `OutOfDate` only for `IncompleteAssemblies`. `ShadowableType` falls through unchanged.
- An incomplete env gives type-position names `ShadowableType`: `unbuilt_reference_answers.txt` has `name at 11:20-11:23 "int" declined unbuilt: deferred: ShadowableType`. An out-of-date library marks the env incomplete in the same way in `build_env`.
- The commit message limits the new reason to 'an incomplete-assemblies decline'. The README does not.

**Suggested fix.** Narrow the README sentence, for example 'Hover says so for most of the names it declines', or delete it.

**Second reader.** `in_env` maps `OutOfDate` only from `IncompleteAssemblies`; `ShadowableType` is rewritten only for `Declined`. An out-of-date library marks the env incomplete, which calls `existence.mark_unknowable()`. `decide_type_path` then declines through its dropped-type gate, which does not depend on any `open`, and records `ShadowableType`. `unbuilt_reference_answers.txt` shows this for `int` under the same marks.

Hover on such a type name therefore says it 'could be shadowed by an `open`' and never mentions the changed library. README.md:30 says without qualification 'Hover says so where it declines'. The commit message limits the new reason to an incomplete-assemblies decline, but the README does not. The answer is still a decline, so this is only wording.

## 15. Three doc comments and a test name still describe the behaviour before this change

R4: tidiness. In `0d6dd886b77f92155d8c3d33b9709ddc007e88fa`, at `crates/lsp/src/semantic.rs:4066`.

**What goes wrong.** Reading the code at the head of the branch:
- The doc of `resolve_reference_dlls` says its result is '**exactly** the list `build_assembly_env` folds into the env'. When a library has changed since its build, `served_libraries` removes that library's DLL between the two calls.
- The doc of `assembly_env_for_project` says each F# project's output 'is folded in when present' and gives only the unbuilt case as skipped.
- The doc of `in_env` lists the reasons it rewrites and ends 'and every other explanation stands'. It now also rewrites the out-of-date case.
- The test `a_consumer_is_answered_from_an_edited_librarys_last_build` now asserts that the consumer is not answered from that build.

**Evidence.** - semantic.rs:4065-4066 has the 'exactly' claim. `served_libraries(&mut refs, docs)` runs after `resolve_references` and calls `refs.dlls.retain(...)` in `leave_out_changed`.
- semantic.rs:1002-1007 is the degradation rule for F# edges. It names `NotBuilt` and not `OutOfDate`.
- definition_availability.rs:119-127 is the `in_env` doc, and lines 133-135 are the new arm.
- stale_reference_answers.rs:581 is the test name. Its body now asserts `wrong.is_empty()` and that the edited states decline.

**Suggested fix.** Say 'the list before out-of-date libraries are left out' in the first doc, mention `OutOfDate` in the other two, and rename the test, for example `an_edited_librarys_last_build_answers_nothing`.

**Second reader.** All four are as reported at the head of the branch.
- The doc of `resolve_reference_dlls` still says its result is '**exactly** the list `build_assembly_env` folds into the env'. `cached_assembly_env` runs `served_libraries(&mut refs, docs)` in between, and `leave_out_changed` removes DLLs from `refs.dlls`.
- The degradation rule for F# edges on `assembly_env_for_project` says the output 'is folded in when present' and gives only the missing or unbuilt case as skipped.
- The doc of `in_env` lists its rewrites and ends 'and every other explanation stands', but the new `OutOfDate` arm is not in the list.
- The test `a_consumer_is_answered_from_an_edited_librarys_last_build` now asserts that no such answer is given.

The commit did update the docs of the neighbouring uncached functions, so these were missed. None of it changes behaviour, so R4 is right.

