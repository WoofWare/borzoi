# One rule for confirming a cached value: the graders, and bounded reads

Stack `lsp-confirmed-values`. Branch: `claude/night/lsp-confirmed-values`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Today seven caches in `crates/lsp` each decide for themselves when a cached value may be served again: `CachedEvaluation`, `Owner`, `DirListing` and `BufferChecks` in `workspace.rs`, and `CachedParses`, `EnvEntry` and the PDB images in `semantic.rs`. `ReadChecks` already gives one answer to "does this read still hold?". What differs is the bookkeeping around it: which watch event puts installed files in doubt, what happens outside a generation, and when the reads were dated.

The copies have drifted. After a watch event that isn't about project files, an assembly env re-checks the installed files it trusts, but an evaluation doesn't. The env then finds that an installed import moved, resolves its references again from the stale evaluation, and marks the old answer as confirmed.

The plan:
- pin today's answers in tables;
- fix the two rules that are wrong: any event puts trusted files in doubt (S4), and a package is trusted only while its commit marker reads the same (S5);
- delete the env drop that matches an event by spelling (S11);
- move the bookkeeping, one record at a time, into one small type, `Confirmed<T>` (S6 to S10), then make the checker's own question private (S14).

S12 (tell the client what moved), S3 (bounded reads) and S15 and S16 (the on-disk cache's writer) sit beside that chain.

**What the review changed.** S13 is cut. S11 now comes before the refactor, so there is less to move. `Confirmed<T>` is smaller: it no longer holds the identities of other cached values. Issues 1276, 1289, 1291, 1293 and 698 are no longer claimed as settled.

**What can start now:** S1, S2 and S3. S1 needs a rebase after #1768, and S3 after #1770 and #1730. S15 needs only #1770. Everything else follows S4. In `after`, an entry like `#1768` is an issue the other session owns. Nothing waits for #1277, because the read it caches exists only in PR 1243.

For every stage the reference answer is a fresh session over the same disk (plan decision D7). Nothing was built or run: statements about today's behaviour come from reading the code.

**Watch out for:**

- The later stages wait for work another session is doing on the LSP's caches. Stop after these three.
- In flight: #1768: S4 and S6 use its dated read set; S1 must be rebased on it
- In flight: #1770 (branch claude/nuget-dll-cache-marker): S5, S9, S15 and S16 edit the same functions; S3 must be rebased on it
- In flight: #1771 (with #1798): S5 needs its classifier
- In flight: #1667: land it before S11, ideally with only its DiskCache half, and with #698's symlink case added
- In flight: #1730: edits read_checks.rs; land it before S6
- In flight: #1782: changes how `build_env` in semantic.rs is told what is missing, next to S9's code; agree an order before S9
- In flight: PR 1243 (issue 1201): S4 makes the same change as its `note_watch_event`, and S12 is the alternative to its `names_an_evaluation_input`
- In flight: #1277: caches a read that exists only in PR 1243. Nothing here waits for it; afterwards it should use `Confirmed`
- Risk: **Where I did not follow the review.** (1) It asks for a stale row for every kind in S1. A PDB image trusts no installed file, so none can exist without forging a stamp; every other kind has one. (2) It asks for the ignored cache round-trip test to be ported with `--ignored`. S16 deletes it, because a default-suite test already covers the same FSharp.Core. (3) It asks S3 to state its claim over `stamped_bytes`. Text reads use that function too, and the LSP's own text reader has no bound, so bounding both would make a huge text import look moved in every generation. The bound is a parameter instead. (4) It suggests a third answer, 'stands under a new identity', for S10. Comparing the evaluation's identity before `confirm`, as today, needs no such answer.
- Risk: **Faults the review missed, fixed here.** S4 was to be measured with the save scripts, which already force the check it adds; `unrelated-build` is the one that shows it. The old S6 rule 'another checker's value has moved' would have broken tests that pass a new `Vfs` on every call. S14 would not have compiled, because an integration test in `sdk_host_crosscheck.rs` calls `check` and `holds` directly.
- Risk: Names from in-flight work may differ. The dated read set (#1768) and the classifier (#1771) are known only from their issues, and #1770 from an unfinished branch. Read what landed before starting S4 or S5.
- Risk: S4's cost is not measured. #758 recorded about 370 `stat`s for the event message of a project-file save on WoofWare.Incremental, so expect at most that order per event for each evaluation read. An env confirmed in the same generation shares most of them. If it is too much, revert S4 alone; the refactor would then need a second, structural event count.
- Risk: S5 reads one small file per package version each time an evaluation or env is computed, and swaps a directory check for a file `stat` in each generation. I expect no net change per keystroke, but only `edit_counts` can say.
- Risk: S5 treats two extractions with the same marker text as the same contents. Nix-built package caches write an empty `contentHash`, so their markers cannot tell contents apart; those files are read-only in practice.
- Risk: S11 changes when a refresh goes out in one case: a referenced assembly whose name is not `.dll` (an `.exe`), named by an event. Its env is dropped at the next read instead of at once, so the refresh waits until then. The server's own watcher patterns do not name `.exe`.
- Risk: S11 edits two existing tests. Check that each passes on the old code, inside a generation, before deleting anything; otherwise the edit could hide a regression.
- Risk: S12's benefit on main is small. The server's own watcher patterns never name a file like `defs.xml`, and the next message that reads the project finds the change anyway. It mostly matters as a replacement for PR 1243's scan, and it adds one confirmation of each open buffer's project per event. If you want less work, drop S2 and S12 together; nothing else depends on them.
- Risk: S13 (XML doc files) is cut, because #1784 excludes changes to what is read again. The gap it covered remains: a doc file rewritten on a file system whose stamps do not move is served stale even after its event. If that matters, file it as its own issue, with a forged-digest test as the repro.
- Risk: The easiest preserving stage to get wrong is S10: the parses follow the `Vfs`'s generation, not the workspace's. The mistake shows only in tests that open one of the two, since the server always opens both.
- Risk: Much of the borzoi suite needs `DOTNET_ROOT`. `env_validation`, `evaluation_cutoff` and `incremental_state_machine` need the reference `System.Runtime.dll`, and the last also uses a real hostfxr. A machine without .NET can run S1, S2, the unit tests of S6, and the first tests of S3, S5 and S15, but not the guards of S8 to S11.
- Risk: `edit_counts` is not run by CI, counts instructions only on macOS, and needs a restored WoofWare.Incremental. Until someone runs it, 'no extra work per keystroke' rests on `observed_counts` alone, and #1784 stays open.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Pin which cached values each watch event makes the server check again

Stage S1 of the plan for issue [1784](https://github.com/WoofWare/borzoi/issues/1784). Size L; tests only, pinning what we answer today.

**Claim.** An exact manifest says, for every cell of a closed table, whether a cached value is kept or computed again, and whether the value served is current or stale against a fresh `State` over the same disk. The table crosses:
- Kind: evaluation, owner, `.fsproj` buffer diagnostics, env resolution, env contents, parses, PDB image.
- Event: none; source save; structural; assembly input; a file of no class; a notification whose params do not parse (only `watch_event()`). Each event names a path nobody read; a second set names the moved path itself.
- When it arrives: between generations; for buffers, also between computing the diagnostics and delivering them.
- What moved: nothing; a confirmed read; a file in an installed version under the dotnet root; a file in a package version with its marker unchanged; a package version extracted again with a new marker.

A cell that cannot occur is a row saying why. An event inside a generation that has already confirmed the value is left out, with the reason in the manifest's header: the server gives every message its own generation and takes the event as its first act (`handle_other_notification`). XML doc files are left out too, since no stage changes them.

**First test.** New group `confirmation_table::`. Copy the layout of `env_validation::fixture`, but put junk bytes in the framework pack's DLL and in Lib.dll, so no .NET is needed. The installed import `<root>/dotnet/sdk/10.0.100/Sdks/Stub/refs.props` supplies a define, a Compile item and the reference to Lib, and its rewrite changes all three.

Smallest cell: rewrite `refs.props` in place, then send an event naming `Elsewhere/NOTHING.dll`. Expected pins today:
- evaluation: kept, stale;
- env resolution: `envs.resolved_again` is 1 and still stale, because `project_graph_impl` reuses the stale evaluation and `env_reference_dlls_for_project` still lists Lib.dll.

A fresh session reads the new file in both.

**Done when.** The manifest is committed and fails on movement in either direction. How each kind is judged:
- Env contents: compare the digest that `env_reads_for_project(..).reads` holds for the moved DLL with `bytes_digest` of the file on disk, not entities, since junk DLLs give none.
- Owner: only the served owner is pinned; whether it was walked again cannot be seen from outside.
- Parses: kept means `is_same_build`.

Rows hold outcomes and file opens, never `stat` counts, which differ between macOS and Linux. Every kind has a row that is kept and one that moved. Every kind except the PDB image has a stale row; a PDB image trusts no installed file, so it has none.

Put each call into the server behind one small adapter function per kind (`reads_begin`, `buffer_reads`, `pdb_image` and so on). Later stages may edit an adapter, never a row they do not name. Lay every world down first and wait out the 2 s racy window once. Hold the temp directory's ancestors with `hold_ancestors_still`. Rebase once #1768 lands, since it changes `reads_begin`.

**Files.** `crates/lsp/tests/all/confirmation_table.rs (new)`, `crates/lsp/tests/all/main.rs`, `crates/lsp/tests/manifests/confirmation_table.txt (new)`, `crates/oracle-harness/src/hostile/boundaries.tsv (only if the lint asks for a row)`

**Suites.** borzoi

## 2. Pin what each watch event makes the server send before anyone asks

Stage S2 of the plan for issue [1784](https://github.com/WoofWare/borzoi/issues/1784). Size M; tests only, pinning what we answer today.

**Claim.** An exact manifest says, for each row of a closed table, which messages follow a `workspace/didChangeWatchedFiles` before any request (publishDiagnostics, diagnostic refresh, token refresh), and whether the diagnostics the client then shows equal a fresh session's. The client is push or pull. Rows:
- an import with an unclassified name (`defs.xml`), moved and unmoved;
- a `.props` import, moved and unmoved;
- a source the project only tests with `Exists`, saved with new content;
- a glob-listed source, saved and created;
- an entry with an unclassified name (`B.inc`) created in a directory the project globs with `*.inc`;
- a directory holding the open file and a nearer project that lists it, renamed into place, with the event naming only the directory;
- the `.fsproj` rewritten with the same bytes;
- a file nobody read.

**First test.** New group `watch_event_responses::`, driving `run_inbox` over an in-memory connection as `observed_counts::Client` does, with SDK-less projects and no `dotnet`.

Smallest input: App.fsproj has `<Import Project="defs.xml"/>` and compiles A.fs, whose `#if FLAG` branch does not parse. A push client opens A.fs and sees no errors. Rewrite defs.xml to define FLAG and send an event naming it.

Today `classify_change` gives `Ignored`, nothing confirms the evaluation, nothing is sent, and the client keeps showing no error. A fresh session reports the parse error.

**Done when.** The manifest is committed, exact in both directions, with the moved `defs.xml`, `B.inc` and renamed-directory rows pinned as sent-nothing and stale. No row needs .NET or a hostfxr and none is ever skipped: the `*.inc` row stands in for a new SDK version directory, since both move only a directory listing.

**Files.** `crates/lsp/tests/all/watch_event_responses.rs (new)`, `crates/lsp/tests/all/main.rs`, `crates/lsp/tests/manifests/watch_event_responses.txt (new)`

**Suites.** borzoi

## 3. Bound every whole-file binary read, and never read more to confirm than was read

Stage S3 of the plan for issue [1784](https://github.com/WoofWare/borzoi/issues/1784). Size M; changes behaviour.

**Claim.** Every binary read that goes through `observed::stamped_bytes` takes at most one fixed bound, 256 MiB. That covers `read_stamped`, its digest-returning twin (`read_stamped_digest`, renamed `read_stamped_whole` by #1770), `read_stamped_now` and `racy_content_now`. A larger file is recorded as `StampedRead::Unreadable`, exactly as one too large for memory is today, and its reader declines.

Confirming a recorded read opens nothing when a `stat` already shows it moved: another length for a read of bytes, any other stamp field for one recorded as unreadable. Otherwise it reads at most the recorded length plus one byte, or for an unreadable one at most the bound.

Text reads also go through `stamped_bytes` (`read_text`). They keep no bound, so the bound is a parameter.

**First test.** Three tests:
- `read_checks/content_tests.rs`: read a 4-byte file while its stamp is racy, replace its content in place with a longer one, and confirm. Today that opens and reads the whole file. It must fail with 0 opens.
- The same module: a read recorded `Unreadable`, whose file is then made readable and grown. Today `holds` goes straight to `read_stamped` and reads it whole. It must fail on the `stat`, with 0 opens.
- `crates/msbuild/src/observed.rs`: a sparse file one byte over a small test bound, made with `File::set_len`. Today it is read whole. It must be recorded `Unreadable`, and `read_stamped_now` must give the same record without reading it.

The first two answers do not change, since a fresh session would read other bytes; only the cost does.

**Done when.** All three pass, and `a_stamp_check_is_sound_exact_and_cheap` still passes. A test asserting `opens == 1` moves to 0 only where its rewrite changes the length; the two in `content_tests.rs` keep the length, so they stay. Rebase after #1770, which renames the digest reader, and after #1730, which also edits `read_checks.rs`.

**Files.** `crates/msbuild/src/observed.rs (stamped_bytes, racy_content_now, read_stamped_now, Read::still_holds)`, `crates/msbuild/src/observed/reuse.rs (only if its count of opens moves)`, `crates/lsp/src/observed.rs (HostDisk::racy_content, HostDisk::read_stamped)`, `crates/lsp/src/read_checks.rs (Probe::racy_content, holds, stamp_holds)`, `crates/lsp/src/read_checks/content_tests.rs`

**Settles.** [1259](https://github.com/WoofWare/borzoi/issues/1259)

**Suites.** borzoi-msbuild, borzoi
