# A library whose sources have changed since its build isn't trusted

Stack `lsp-stale-libraries`. Branch: `claude/night/lsp-stale-libraries`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** Borzoi reads three copies that can be out of date without noticing. An F# library's last DLL is accepted on its name, framework and existence alone (`fsharp_project_ref_outcome`). A C# library's metadata is refreshed only by a watch event. A project that was never restored is evaluated without its packages' build files, and the result is published as certain.

The plan has three groups, on two branches:
- **L, F# libraries (#1473), then C, C# libraries (#665), on one branch in the order listed.** L compares the source checksums in a DLL's debug file with each file as it is now, unsaved edits included. If one differs, the DLL is left out and the consumer's env is incomplete, as for a library that was never built. C has the C# helper report the files it compiled, and borzoi asks it again when one changes.
- **N, never restored (#1029), on a branch of its own.** Compile order, `#if` symbols and language version are withheld until NuGet's restore file says a restore succeeded. N1 and N2 can be done now. N3 to N5 wait until the fixes for #1600 and the diagnostics half of #1250 are on main.

Nothing was built or run for this plan. A read-only script, run for its first draft over the debug files of 137 F# builds on this machine, doesn't replace L1, but it shaped the rule:
- 403 of the 406 Compile items it could match were recorded, all with SHA-256. The other 3 were in a build whose directory had since moved, so the rule needs evidence that the DLL was built in this directory.
- 9 builds record a file called `unknown` in the project directory, with no checksum. Counting it as a missing file would decline those libraries for ever.
- In 17 builds the only file that differed was the generated `AssemblyInfo.fs`, usually because it holds the git commit. L4 handles that.

Changed after the review:
- Files are compared as raw bytes, so a source that isn't UTF-8 no longer makes its library look out of date.
- What the check reads joins the env's recorded reads, so the existing soundness sweep covers it.
- The hover stage is merged into L7, because on its own L7 would have shown an untrue message.
- 'Not restored' needs exact evidence.
- N4 is now one condition, and it doesn't change how files are parsed.

**Watch out for:**

- In flight: `sema-unread-references` stage 6 (#1600) must be on main before N3 starts. Its stages 3 and 6 also edit `definition_availability.rs`, near L7 and N3.
- In flight: `lsp-parse-inputs` ticket 1 (#1250, the diagnostics half) must be on main before N5 starts: it rewrites `withheld_notice` and `diagnostic_result_id`. Ticket 4 lists every place that may start a parse, which N5 adds to.
- In flight: `lsp-hover-reasons` tickets 1, 2 and 4 edit the reasons and `in_env`, as L7 does. Ticket 4 adds a note for `NotBuilt` alone; whoever merges second extends it to `OutOfDate`.
- In flight: `lsp-project-refs` ticket 2 (#854) changes `FsharpRefTarget` and where a library's output is looked for. L7 works on the edges afterwards. When both are in, L7's 'project directory' must be the directory #854 searches.
- In flight: `lsp-served-frameworks` stage 3 and `lsp-served-build` tickets 1 and 5 edit `served_evaluation`, `ServedFacts` and the causes in `project_deferral.rs`. N3 adds one arm to `served_defines` and one cause, and no field. Stage 3 also rewrites `enumerate_project`, which N3 leaves alone.
- In flight: `lsp-sdk-pick` stages 5 and 6 rewrite the start of `csharp_project_ref_edges` and `plan_csharp_builds`. C3 edits only the end of the loop, so expect a small merge.
- In flight: `lsp-sdk-ask` stage 5 adds a file and helpers under `csharp_sidecar/`. C2 adds its own file and one `mod` line.
- In flight: `lsp-confirmed-values` ticket 3 bounds the binary reads L3 and C3 use, and #1770 renames the digest one. Its ticket 1 pins a table of what is confirmed; add L7's third set to that table once both are in.
- In flight: `msbuild-no-possible-rejection` (#1779) deletes the 'MSBuild may reject' answer. N1's cell for it goes when that lands.
- In flight: `assembly-projection-and-readers` ticket 3 (#1728) edits two other functions in `pdb/metadata.rs`, where L1 adds one.
- In flight: No conflict tonight, but later: #1784's stage S9 rewrites `EnvEntry`, and #1782's stage 9 rewrites `build_env`. Both should start from L7.
- In flight: #1781, for #1044 only.
- Risk: Two of the reviewer's fixes were replaced by smaller ones. For the session test, a build of MiniLibFs with debug information would work, but L3's writer already makes a DLL with an id, needs no .NET, and the shortfall alone shows whether Lib was served. For N4, `compiler_floor_for_project` needn't change: only the project fold reads it, and N3 refuses that fold. The reviewer's other points held and are in the plan.
- Risk: After any edit to a library, its consumers lose every answer from any assembly until it is rebuilt. That is the ruling's accepted cost. In the 137 builds, 68 had a real source newer than the DLL, so expect to see it often.
- Risk: Each time a library goes out of date or comes back, its consumer's env is built again. `docs/incremental-lsp-plan.md` measures a cold build at 2.4 and 3.0 billion instructions on two projects. Further edits while it is already out of date don't repeat that.
- Risk: L7 hashes every recorded source of every referenced library on the first request, then costs one `stat` per source per message. After any watch event, each of those files is read again once, because a stamp is then confirmed by the file's bytes. Neither cost has been measured. Check for a superseding notification between libraries.
- Risk: L7 adds state to `confirmed_env`, where a mistake serves a stale answer without failing. L6 and the read-set sweep are the guards; don't weaken either to get L7 through.
- Risk: Generated sources count as sources. A generator that writes different text on each run, or for each target framework, would keep a library out of date after every build. None of the builds examined showed this, but L2 doesn't cover it.
- Risk: A client that normalises line endings when it opens a file with mixed ones makes that file look edited. The result is a decline.
- Risk: `sha2` isn't in `Cargo.lock`, so L1 needs the network once. The lockfile change should be that one crate.
- Risk: The C# helper takes about 14 seconds to load a project (#278). If a file it reports is rewritten on each run, C3 would ask on every request, which is why C3 must count the asks.
- Risk: N3 acts only when both properties read exactly. An unrestored project where one doesn't keeps today's answer, which may be a certain one. N1 pins those rows.
- Risk: N5 parses each file of an unrestored project once per language version, in the workspace sweep too.
- Risk: N3 to N5 can't be built on tonight's common base, because the two fixes they need are on two different branches. Tonight's N branch should stop after N2.
- Risk: L1, L2, C1, C2, C3, N1 and N2 can't be started without the .NET SDK; `nix develop` provides it. The first tests of L3, L4, L6, L7, N3 and N4 are pure Rust.

**Order.** The stages are in the order they must be done. You may not reach the end; every stage leaves its crates' tests passing, so stopping early is fine.

## 1. Measure what a real build's debug file records about its sources

Stage L1 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size M; tests only, pinning what we answer today.

**Claim.** For a closed grid of real F# builds, a manifest says for each source fsc was handed whether the debug file has a row for it, under what path, with which algorithm, and whether the checksum is that of the file's raw bytes.

Source shapes: a plain `.fs`; an `.fsi` with its `.fs`; a file with only types; an empty module; UTF-8 with a byte-order mark; UTF-16 with a mark; a stray Latin-1 byte in a comment; CRLF; a file linked from another directory; a directory name with a space and a non-ASCII letter; a `#line` naming another file; the two generated files under `obj`.

Debug options: default Debug, Release, embedded, none, `PdbChecksumAlgorithm=SHA1`, and `DeterministicSourcePaths=true`.

The only product code is an accessor nothing calls yet: `PortablePdb::document_checksum(rid) -> Result<Option<SourceChecksum>, PdbError>`, where `SourceChecksum` is Sha1 or Sha256 and can say whether given bytes are its file's.

**First test.** New group `pdb_build_documents` in borzoi-assembly. Build each cell with `borzoi_oracle_harness::msbuild_oracle::fsc_args`, which runs a real build where the project lies and returns the sources fsc was handed (`FscArguments::sources`). Smallest cell: one `Lib.fs`, default Debug. Today nothing in borzoi reads the checksum column, so the test doesn't compile. Expected: a row for `<project>/Lib.fs` whose SHA-256 is that of the file's bytes. That comes from the compiler's source (`EmitDebugDocument` in `ilwrite.fs`, and `checkSum` in `ilwritepdb.fs`, which hashes the file stream).

**Done when.** The manifest is checked in and exact in both directions. One row reads the debug file of `tools/msbuild-condition-oracle`, which records `<project>/unknown` with no checksum. If a source has no row or no checksum, pin it and add its shape to L7's list of what goes unseen; the rule still holds, because it acts only on a recorded difference. If a checksum isn't that of the file's bytes for some shape, stop the L group and report it.

**Files.** `crates/assembly/src/pdb/metadata.rs (the accessor, beside `document_name`; leave `decode_document_name` and `decode_first_sequence_point` alone)`, `crates/assembly/src/pdb/mod.rs (export)`, `Cargo.toml, crates/assembly/Cargo.toml, Cargo.lock (add `sha2` 0.10 beside `sha1`; follow the add-cargo-dependency skill)`, `crates/assembly/AGENTS.md (it lists the crate's only dependencies)`, `crates/assembly/tests/all/pdb_build_documents.rs (new)`, `crates/assembly/tests/all/main.rs`, `crates/assembly/tests/manifests/pdb_build_documents.txt (new)`, `crates/oracle-harness/src/hostile/boundaries.tsv (if the lint asks)`

**Suites.** borzoi-assembly

## 2. Pin what a consumer is told after its F# library is edited

Stage L2 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size M; tests only, pinning what we answer today.

**Claim.** Over a closed workspace built by the real `dotnet`, a manifest pins hover and go-to-definition at every byte of the consumer in each state, beside the answer after a rebuild. A wrong row is one where a state commits to something the rebuilt state doesn't say; those rows go in one KNOWN_WRONG list.

States: built; unsaved edit; saved edit in the same server; saved edit in a new server; edit undone; the generated `AssemblyInfo.fs` rewritten with another commit in its version string; rebuilt.

Libraries: referenced directly; referenced through another library; screened by an `.fsi`. A second consumer references only an unedited library.

**First test.** New group `stale_reference_answers`. Lib has `let answer = 41` and `let getAnswer () = 42`, and App uses both. Build, then change both to strings and save, with no watch event. At `Answers.answer` in App we say `int`; after a rebuild, and to FCS reading Lib from source, it is `string` (the table in #1473).

Call `handler_answers` from `project_file_answers` between `state.begin_generation()` and `state.end_generation()`, one generation per state. Outside a generation `Workspace::confirm_env` confirms nothing and any cached env is served as it is, so the row could never turn right. Don't edit `unbuilt_reference_answers.rs`: `lsp-hover-reasons` is changing it tonight.

**Done when.** KNOWN_WRONG holds the edited rows for the direct, indirect and `.fsi` libraries, and nothing for the built, undone, new-commit or rebuilt states or the second consumer. The test asserts that those still answer, so declining everything can't pass later.

**Files.** `crates/lsp/tests/all/stale_reference_answers.rs (new)`, `crates/lsp/tests/all/main.rs`, `crates/lsp/tests/manifests/stale_reference_answers.txt (new)`

**Suites.** borzoi

## 3. Decide from recorded checksums whether a library is out of date

Stage L3 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** Two functions that nothing in the product calls yet. The first reads a DLL, its debug file and each recorded source through an `Observer`, comparing raw bytes with the recorded checksum. The second is pure: from that reading and the open buffers it answers Changed (naming the file), Unchanged or NoEvidence.

- NoEvidence: no debug file; one that doesn't match the DLL; or no recorded source inside the project's directory, both sides taken by real path. The build was then made somewhere else, or its paths were mapped.
- Changed: some source that has a checksum holds different bytes now, or is gone while its directory still exists.
- Unchanged: anything else.

A source with no checksum is ignored (that is the `unknown` file), and so is one that exists but can't be read. An open buffer path-equal to the recorded path (`Vfs::path_buffer`) stands for the file, and matches if its text does with or without a byte-order mark. If the file on disk isn't UTF-8, the buffer is ignored and the disk decides.

**First test.** Unit tests in `built_from.rs`, pure Rust. Smallest case: one recorded source under the project, whose file has gained a byte; the answer must be Changed. The functions don't exist today. Two traps to pin next: a recorded `<project>/unknown` with no checksum, absent while its directory exists, must leave the answer Unchanged; and so must an unedited UTF-16 or Latin-1 source. The compiler reads both kinds of file and hashes the raw bytes.

**Done when.** A property test agrees with a naive version that hashes everything afresh. It draws file contents (UTF-8, marked UTF-8, UTF-16, Latin-1), file states (same, edited, mark added, deleted, directory gone, unreadable) and buffers (none, same, edited, edited back). The debug-file writer round-trips through `PortablePdb`, and `codeview_pdb_reference` of the written PE gives the debug file's id. Document names draw the hostile library's file-name kinds. No manifest moves. `vfs.rs` isn't touched.

**Files.** `crates/lsp/src/built_from.rs (new; finds the debug file with `pdb_image_for` and reads sources with `read_stamped`)`, `crates/lsp/src/lib.rs`, `crates/assembly/src/test_support.rs and a new submodule (writes a portable debug file with chosen documents, and a minimal PE whose CodeView entry names it)`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi-assembly, borzoi, borzoi-oracle-harness

## 4. A new commit alone doesn't make a library out of date

Stage L4 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** Take a recorded source under the library's `obj` directory whose name ends `.AssemblyInfo.fs`, and whose bytes differ from the recorded checksum. If replacing the one string in its `AssemblyInformationalVersionAttribute` line with the DLL's own informational version gives the recorded checksum, the file counts as unchanged. That proves the version string is the only difference, and no answer reads it. Every other difference still counts as changed, including a file with no such line or more than one.

It comes before L7, so the rule never lands without it.

**First test.** Unit test in `built_from.rs`, pure Rust: a recorded AssemblyInfo file holding `1.0.0+aaaa`, now holding `1.0.0+bbbb`, beside a DLL whose version is `1.0.0+aaaa`. L3 answers Changed; it must be Unchanged. Near miss: the same file with a second attribute also changed stays Changed. The recorded checksum is the reference, so nothing is inferred. Pass the version to the pure part as a value, since L3's minimal PE has no attributes. In the 137 builds, this explained 21 of the 27 AssemblyInfo files that differed.

**Done when.** A property test shows that any other one-byte change to such a file stays Changed. L2's new-commit state guards the same thing on a real build once L7 lands.

**Files.** `crates/lsp/src/built_from.rs (reads the version with `Ecma335Assembly::informational_version`, and only when such a file differs)`

**Suites.** borzoi

## 5. Hand the open buffers to where a cached env is confirmed

Stage L5 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size S; no change in behaviour: manifests stay byte-identical.

**Claim.** `cached_assembly_env`, `confirmed_env` and `env_still_served` in `semantic.rs` take `Option<&Vfs>`. The server's path (`resolved_prefix_and_env_watched`) passes its documents. The public functions that have none (`assembly_env_for_project` and the `env_*_for_project` ones) pass `None`, meaning that no documents were given, not that none are open. Nothing reads it yet.

**First test.** No new test: the compiler is the check, and the crate's tests must pass unedited.

**Done when.** No public signature, test or manifest changes. `resolve_references` and `resolve_reference_dlls` keep their signatures.

**Files.** `crates/lsp/src/semantic.rs`

**Suites.** borzoi, borzoi-corpus-diff

## 6. Hold a long session to a fresh one over edits to a library

Stage L6 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size M; tests only, pinning what we answer today.

**Claim.** Over generated scripts, two things are checked each time App is asked about: whether the long-lived server's answer to 'is Lib left out?' equals a fresh server's over the same disk and buffers, and whether it equals a model's.

Script steps: open, change, undo or close a buffer of a Lib source; write a Lib source, with or without a watch event; delete one; rebuild Lib; delete its debug file; ask about App.

Today the first holds, because Lib is never left out. The second fails wherever the model says it should be, and a single constant pins that.

**First test.** New group `stale_reference_sessions`, on SDK-less projects with an assets file as `write_app_assets` writes, so no .NET is needed. Lib's DLL and debug file both come from L3's writer. The committed MiniLibFs won't do: it is built with no debug information, so its DLL has no id for a debug file to match. A 'rebuild' writes both files again with the current checksums and a new id.

The written DLL isn't a readable assembly, which makes the shortfall tell the two cases apart: `Some(Unread)` when Lib is in the env, and a not-built shortfall when it is left out. Assert that first, by deleting the DLL and expecting `Some(NotBuilt)`. Assert too that L3's functions answer Unchanged, then Changed, on this fixture.

Smallest script: ask, edit Lib.fs on disk with no event, ask. We serve Lib both times; the model says the second ask should leave it out.

Ask only through `resolved_prefix_and_env_watched` with the real documents, each time inside a generation, and read `reference_shortfall()`. Never call the functions without documents on the long-lived server: they can't see the buffers.

**Done when.** The scripts reach every step kind, and the test fails if any kind stops being drawn. Flipping the constant makes the test fail.

**Files.** `crates/lsp/tests/all/stale_reference_sessions.rs (new)`, `crates/lsp/tests/all/main.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`

**Suites.** borzoi, borzoi-oracle-harness

## 7. A library whose sources have changed since its build is treated as not built, and hover says so

Stage L7 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size L; changes behaviour.

**Claim.** Where L3 answers Changed for an F# project in the consumer's reference closure, its DLL is left out of the env, and the env is incomplete exactly as for an unbuilt library. Unsaved edits count, and no watch event is needed. Unchanged and NoEvidence are served as today.

Where the env lacks only out-of-date libraries, a declined name's hover says that a referenced project's sources have changed since its last build, and to rebuild it. If some library is also unbuilt, the not-built sentence stands; if something also went unread, today's sentence stands. The log names the project and the file.

Write the assumption on `ReferenceOutcome::Resolved`. Not seen:
- a changed `#if` symbol, a source file added to the project, or any other project, package or compiler change;
- a library rebuilt against a newer build of its own references;
- a build with no debug file, with mapped paths, or made in another directory;
- a source that can't be read;
- an unsaved edit to a file that isn't UTF-8, or in a buffer opened through a symlinked directory (saving it is seen);
- a source edited while the compiler was running, because the checksum is taken when the debug file is written.

**First test.** Unit test in `semantic.rs`, pure Rust: `resolve_references` over an SDK-less App and Lib, where Lib's DLL and debug file come from L3's writer and Lib.fs has gained a byte. Today the edge is Resolved with the DLL; it must be OutOfDate, naming Lib.fs, with no DLL. Then L2's first row: `int` must become a decline, where a rebuild and FCS give `string`.

How to do it:
- Make the check a pass over the edges after `resolve_reference_dlls` returns, so `fsharp_project_ref_outcome`, `FsharpRefTarget` and `locate_fsharp_output_dll`, which `lsp-project-refs` is editing, stay untouched.
- Read the DLL, debug file and sources through an observer of the pass's own. Its reads join `EnvReads::reads`, and `EnvEntry` confirms them as a third set beside `resolution` and `contents`.
- When that set moves, run only the pass again. Then ask L3's pure function with the open buffers, on every call inside a generation. If the answers are the same, serve the env. If not, answer `ResolutionMoved`, and the existing code does the rest.
- Don't put these reads in `resolution`. Resolving again asks the C# helper, which loads its project even on a cache hit (#278), so every save of an F# file would pay for that.
- Outside a generation the entry is served as it is, as today. With no documents the last answer about buffers stands. If the disk has moved, decide from the disk alone; the next request with documents decides again.

**Done when.** L2 has no wrong row, its other rows still answer, and its declined rows carry the new sentence. L6 agrees with the model and with a fresh server.

`env_read_set_soundness` has a sibling whose DLL and debug file come from L3's writer and whose sources lie in the swept tree, and it fails if the pass's reads are left out. The docs of `EnvReads`, `EnvInputs` and `EnvEntry` say that open buffers are the one input that isn't a read.

A second edit to a library that is already out of date resolves nothing again (`envs.resolved_again` is 0). With nothing changed, a generation costs one `stat` per recorded source and no open, and that count is pinned. A debug file added, replaced or deleted beside an unchanged DLL is noticed. `unbuilt_reference_answers.txt`, `project_corpus.txt` and `project_load.txt` are byte-identical.

**Files.** `crates/lsp/src/semantic.rs (`ReferenceOutcome::OutOfDate`, `EnvInputs`, `EnvEntry`, `EnvReads`, `confirmed_env`, `keep_if_resolved_alike`, `build_env`, `ReferenceShortfall::OutOfDate`, the log line in `build_assembly_env`)`, `crates/lsp/src/built_from.rs`, `crates/lsp/src/handlers/definition_availability.rs (a reason beside `ReferencesNotBuilt`)`, `crates/lsp/tests/all/env_read_set_soundness.rs`, `crates/lsp/tests/all/stale_reference_answers.rs and its manifest`, `crates/lsp/tests/all/stale_reference_sessions.rs`, `docs/incremental-lsp-plan.md`, `README.md (editing a library costs its consumers their assembly answers until it is rebuilt)`

**Deletes.**

- L2's KNOWN_WRONG list
- L6's constant

**Settles.** [1473](https://github.com/WoofWare/borzoi/issues/1473)

**Suites.** borzoi, borzoi-corpus-diff

## 8. Pin which C# edits a consumer sees without a watch event

Stage C1 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size S; tests only, pinning what we answer today.

**Claim.** A closed table crosses an edit behind a C# reference with whether a watch event announces it, and pins whether the consumer's env matches a fresh server's.

Edits: the library's `.cs`; its `.csproj`; the `.cs` of a C# library it references; a new `.cs` file; a new `Directory.Build.props` above it. A control row removes the reference from App.fsproj with no event. Borzoi already records that file, so the row must be fresh today.

C# references are turned on. The unannounced rows are pinned as stale, except the control and any the test shows are not.

**First test.** Extend `csharp_ref_assembly_env_e2e`. Smallest row: the edit in `a_cs_edit_and_its_event_rebuild_only_the_env_with_a_csharp_edge`, without its `apply_watched_changes` call. The env has no `BundledE2E.Edited` namespace; a fresh server's has it.

Run every request between `state.begin_generation()` and `state.end_generation()`. The existing test opens none, and outside a generation a cached env is served without being confirmed, so the row would stay stale even after C3. The control row is what shows the table isn't measuring that.

**Done when.** Every row states both answers. The control row is fresh. The existing test is unchanged.

**Files.** `crates/lsp/tests/all/csharp_ref_assembly_env_e2e.rs`

**Suites.** borzoi

## 9. The C# helper reports the files it compiled

Stage C2 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size M; no change in behaviour: manifests stay byte-identical.

**Claim.** A successful `buildMetadata` response lists the files the helper used for every project in the closure, each with the algorithm and checksum of the bytes it compiled. The files are the project file, each source document, each additional file and each analyzer config file that has a path. A response served from the helper's cache lists them too. The protocol version becomes 0.5.0. Borzoi parses the list and does nothing with it.

Not reported: imported project files, directories searched by a glob, and referenced assemblies.

**First test.** New file `csharp_sidecar/reported_sources.rs`: a library with one `Lib.cs`. The response must list `Lib.cs` with the checksum of its bytes, and `Lib.csproj` with its own. Today the response has no such field. The reference is the file's own hash. `SourceText.GetChecksum()` should be the hash of the file's raw bytes for text loaded from disk, but that is from memory. If the test says otherwise, have the helper hash the bytes it loads.

**Done when.** The list is right for a source with a byte-order mark, for a UTF-16 source, for a closure of two projects, and on a cache hit. Content hashes and DLL paths are unchanged. `dotnet test tools/csharp-sidecar.tests` passes.

**Files.** `tools/csharp-sidecar/BuildService.cs (`EmitClosure`, `EmitOrCache`, `BuildMetadataOutcome.Built`)`, `tools/csharp-sidecar/Cache.cs (hash the project file's bytes once, for the key and the report)`, `tools/csharp-sidecar/Protocol.cs`, `tools/csharp-sidecar/Program.cs`, `tools/csharp-sidecar.tests/ (the tests that build an outcome)`, `crates/lsp/src/csharp_sidecar/protocol.rs`, `crates/lsp/src/csharp_sidecar/process.rs and crates/lsp/src/sidecar_manager.rs (the fake servers' version string)`, `crates/lsp/tests/all/csharp_sidecar/reported_sources.rs (new)`, `crates/lsp/tests/all/csharp_sidecar/mod.rs (one line)`

**Suites.** borzoi, tools/csharp-sidecar.tests

## 10. Borzoi asks the C# helper again when a file it compiled changes

Stage C3 of the plan for issue [1473](https://github.com/WoofWare/borzoi/issues/1473). Size M; changes behaviour.

**Claim.** For a C# reference the helper compiled, every file it reported is read as raw bytes through the env's observer after the answer arrives. If the bytes match the reported checksum, that read joins the env's read set, so a later change resolves the reference again with no watch event. If they don't match, the file changed during the compile: ask once more, and if it still doesn't match, the reference is unread. Its reads are still recorded, so the next change asks again.

Write down what is still seen only through an event:
- a new `.cs` file a glob would match;
- a changed import such as `Directory.Build.props`;
- a C# buffer that hasn't been saved, since the helper reads the disk;
- a failed compile, which reports nothing and stays a decline;
- what the `dotnet restore` child reads.

**First test.** C1's first row, asked inside a generation: `Lib.cs` edited with no event. Today the env lacks the new namespace; it must have it, as a fresh server's does.

**Done when.** C1's rows for a new file and a new import stay pinned as stale, with the reason. With nothing changed, a second generation asks the helper nothing, although some reported files are generated under `obj`: count the asks. A fake helper reporting a wrong checksum gives an unread reference after exactly two asks, not one ask per request.

**Files.** `crates/lsp/src/sidecar_manager.rs (`CsharpMetadata` carries the list)`, `crates/lsp/src/semantic.rs (the end of the loop in `csharp_project_ref_edges`, and the docs of `UNRECORDED_CSHARP` and `UNRECORDED_RESTORE`)`, `crates/lsp/src/observed.rs (docs of `Unobserved::CSharpSidecar`)`, `crates/lsp/tests/all/csharp_ref_assembly_env_e2e.rs`, `docs/incremental-lsp-plan.md (`CSharpSources`)`

**Deletes.**

- C1's stale rows for the library's `.cs` and `.csproj`, and for the `.cs` of a library it references

**Settles.** [665](https://github.com/WoofWare/borzoi/issues/665)

**Suites.** borzoi
