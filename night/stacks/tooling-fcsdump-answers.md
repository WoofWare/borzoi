# The F# oracle refuses where it would answer from the wrong input

Stack `tooling-fcsdump-answers`. Branch: `claude/night/tooling-fcsdump-answers`, cut from `6d7b573a1e242352b922351eeded59db2f11048c`.

Read `night/brief.md` first: it says how to work through a stack.

**Why these belong together.** All five change how fcs-dump, or sema's harness around it, answers a request, and all are checked by sema's oracle tests. Each edits a different function of tools/fcs-dump/Program.fs. 1132 goes first because it stops a loaded 4-core machine from failing sema's suite, which every later ticket has to run.

**Watch out for:**

- The oracle sandbox stream (in flight): stage 2d of docs/oracle-answer-cache-plan.md will add 'refuse on any FS3384' to the same two scriptOptions functions, and #1735 will add a sandboxed BatchChild in crates/oracle-harness/src/lib.rs. Land 1677 and 1132 first and have that stream build on them.
- tooling-fcsdump-currencies and tooling-corpusdiff-grading also edit tools/fcs-dump/Program.fs, in other functions. Expect textual conflicts at most.
- sema's 864, print's 1713 and 1571, the 1778 plan's names-in-scope stage and the parser-tables op of foundation 2's stack all add to or edit other parts of Program.fs. Sema's 108, 864, 1337 and 1367 also edit sema's common/mod.rs. None rewrites these functions.

## 1. A types-project request gets the project time limit

Issue: [1132](https://github.com/WoofWare/borzoi/issues/1132). Size S. Value: test gap.

**Claim.** In sema's test harness every types-project request is bounded by PROJECT_TIMEOUT, as the uses-project and project-graph requests are. Single-file file-batch requests keep default_timeout(). The covered set is the one request built by invoke_fcs_dump_types_project_with_refs, the only place that sends that kind.

**First test.** In crates/sema/tests/all/common/mod.rs, modelled on one_shot_children_count_against_the_budget: the test binary reruns itself with BORZOI_CHILD_TIMEOUT_SECS=1 and BORZOI_FCS_DUMP set to an sh stand-in that sleeps about 3 s and then answers a one-file types-project reply ({"Files":[{"Path":..,"Exprs":[],"Binders":[],"Errors":[],"Unconverted":[]}]}). The rerun calls invoke_fcs_dump_types_project on one file. Today it panics with 'failed 2 time(s) ... no answer within 1s'; it must return the reply. A second leg sends a single-file 'types' request to the same stand-in and must still time out. Also add a pure test to batch_recovery.rs that a request given a longer bound than its child's is answered.

**Files.** `crates/oracle-harness/src/lib.rs`, `crates/oracle-harness/tests/batch_recovery.rs`, `crates/sema/tests/all/common/mod.rs`

**Suites.** borzoi-oracle-harness, borzoi-sema

**Note.** Also settles #1174, which is a duplicate. Prefer a per-request bound (for example BatchChild::try_request_within plus a BatchPool method) to a fifth pool: a new pool changes FCS_POOLS and the child budget, and holds another FCS process. The other half of #1132, one wedge failing a second test, was already fixed by #1141. That slowness and not a deadlock is the cause is inferred from the reports. cst's harness still has .expect("fcs-dump batch mutex poisoned"); it is outside the claim, so mention it in your last message.

**What the first reader found on 1132.** Half is already fixed: since 36dde914d (#1141), sema's pool drops the child a panicking holder left and clears the mutex poison, so one wedge no longer fails a second test. The other half remains. A types-project request type-checks a whole project, but goes through the file-batch pool with the 120 s snippet bound, while every other sema project pool has 3600 s. Root cause: crates/sema/tests/all/common/mod.rs::invoke_fcs_dump_types_project_with_refs sends a project-scale check through fcs_file_batch_pool, whose children carry the snippet deadline. BatchChild's timeout is fixed per child (crates/oracle-harness/src/lib.rs::BatchChild::try_request), so a request cannot ask for more. That slowness, not a deadlock, is the cause is inferred from the reports (passes alone in about 60 s, fails at load 12 to 60); no stack was taken. Closes #1174 too. Prefer a per-request bound (for example BatchChild::try_request_within plus a BatchPool method) to a fifth pool: a new pool changes FCS_POOLS, the child budget's shares, and holds another FCS process. Out of the claim: crates/cst/tests/all/common/mod.rs still does .expect("fcs-dump batch mutex poisoned") at lines 291 and 319, so cst still has the collateral failure sema no longer has. The issue is about sema only; mention it in the PR or file it.
- crates/sema/tests/all/common/mod.rs:253: let line = fcs_file_batch_pool().request(&request); (in invoke_fcs_dump_types_project_with_refs)
- crates/sema/tests/all/common/mod.rs, fcs_file_batch_pool: BatchPool::new(Oracle::Current, "file-batch", default_timeout())
- crates/sema/tests/all/common/mod.rs, BatchPool::request_timeout doc: a large compile order (or a loaded machine) legitimately checks for longer than the per-snippet default
- crates/sema/tests/all/common/mod.rs:1237: const PROJECT_TIMEOUT: Duration = Duration::from_secs(3600);
- crates/sema/tests/all/common/mod.rs:483 and 496: slot.clear_poison(); (the half already fixed; test at 541, a_panicking_holder_gives_its_count_back)
- crates/sema/tests/all/record_label_gen_diff.rs:1664: let project = build_project(0x5EED_0707, 100); (large generated files, checked in pairs)

## 2. A transient SDK resolution failure is refused, not answered from the last SDK

Issue: [1677](https://github.com/WoofWare/borzoi/issues/1677). Size M. Value: wrong answer real code.

**Claim.** An fcs-dump or fcs-dump-legacy mode that checks a script answers through FCS's fallback SDK only when dotnet itself says no installed SDK satisfies the directory's pin. When a resolution raises FS3384, the oracle runs `dotnet --version` in the same directory under a time limit, and accepts the fallback only if that run exits 155 with hostfxr's own 'You intended to execute a .NET SDK command:' in its output. Every other case (exit 0, another exit code, a signal, a timeout, no host found) is refused in the mode's existing refusal envelope. FCS's message text is never read. Which SDK the corpus is checked against does not change.

**First test.** New group crates/sema/tests/all/fcs_dump_unresolved_sdk.rs. Input: a plain directory with A.fs = `module A\nlet a = 1\n` and no global.json. DOTNET_HOST_PATH names a script `#!/bin/sh` / `kill -KILL $$` that sits beside symlinks to the toolchain's sdk, shared and packs. Send one `file-batch` request of kind `types`. Today it answers normally, with a diagnostic of Code 3384 among its Warnings; it should reply {"BatchError": ...} naming FS3384. Control row: an unsatisfiable pin (`version` 1.0.0, `rollForward` disable) with the real dotnet must still be answered, carrying Code 3384. That FCS falls back and warns is read from FxResolver.fs; exit 155 is what the issue and the parked branch observed.

**Files.** `tools/fcs-dump/Program.fs`, `tools/fcs-dump-legacy/Program.fs`, `crates/sema/tests/all/fcs_dump_unresolved_sdk.rs`, `crates/sema/tests/all/main.rs`, `crates/sema/tests/all/common/mod.rs`, `crates/sema/tests/all/fcs_dump_sdk_resolution.rs`, `crates/oracle-harness/src/hostile/boundaries.tsv`, `docs/oracle-answer-cache-plan.md`

**Suites.** borzoi-sema, borzoi-cst, borzoi, borzoi-corpus-diff, borzoi-oracle-harness

**Note.** Find the host as FCS does (CompilerLocation.fs::getDotnetHostPath): DOTNET_HOST_PATH if that file exists, else ../../../dotnet from the runtime's own assembly directory; refuse if neither exists. Remove MSBuildSDKsPath from the probe's environment, as FCS does. Cache the verdict per directory, because the corpus has many. FCS caches a failure per directory for the life of the process, so a transient failure keeps being refused in that child until it is respawned: that is loud and acceptable.

The branch parked/fcs-dump-refuses-unresolved-sdk is on origin (dce5598ca). Lift its mode inventory, fake host, envelope-aware `outcome` and `run_oracle_once`. Don't lift `noInstalledSdkSatisfiesThePin` or the culture pinning. Its round 3 findings still apply: include the accept/refuse decision on each side of script-options-batch, require `Ok: true` from the uses-census-project control, and add the boundaries.tsv row. fcs_dump_script_resolution_site in sema's tests requires GetProjectOptionsFromScript to be named once in each oracle's source. The issue's idea of sdkDirOverride also changes where FSharp.Core comes from, so don't use it.

**What the first reader found on 1677.** Both oracles' `scriptOptions` return whatever FCS resolved and never look at FS3384, so a `dotnet --version` that is killed or times out on a loaded machine gives an answer checked against the last-sorting SDK. That is a wrong answer in an environment the tool must survive. The parked attempt failed on parsing FCS's localised message, and that parsing can be avoided by asking `dotnet` directly. Root cause: tools/fcs-dump/Program.fs::scriptOptions and tools/fcs-dump-legacy/Program.fs::scriptOptions: they hand back options resolved through FxResolver's fallback without testing the FS3384 diagnostic, so callers cannot tell a deterministic fallback from a transient failure. Neither of the issue's own candidates is needed. `sdkDirOverride` also makes FCS take FSharp.Core from the SDK (FxResolver.fs:261-268), so the options would not be equal as they stand.

Find the host as FCS does (fsharp CompilerLocation.fs::getDotnetHostPath): DOTNET_HOST_PATH if that file exists, else `../../../dotnet` from the runtime's own assembly directory. Refuse if neither exists. Remove MSBuildSDKsPath from the probe's environment, as FCS does. Cache the verdict per directory: FCS runs `dotnet` once per directory, and the pinned corpus has many.

FCS caches a failure per directory for the process's life, so a transient failure keeps being refused in that child until it is respawned. That is loud and acceptable.

Worth lifting from the parked branch: the mode inventory, the fake host, the envelope-aware `outcome` and the `run_oracle_once` helper. Do not lift `noInstalledSdkSatisfiesThePin` or the culture pinning. Its round 3 findings still apply: include the accept/refuse decision on each side of `script-options-batch`, require `Ok: true` from the `uses-census-project` control, and add the boundaries.tsv row.

The sandbox stream's stage 2d will add 'refuse on any FS3384' to the same `scriptOptions` functions, so expect a small conflict there.
- tools/fcs-dump/Program.fs:294 'checker.GetProjectOptionsFromScript(' piped straight to RunSynchronously, diagnostics returned unread
- tools/fcs-dump-legacy/Program.fs:1325 'checker.GetProjectOptionsFromScript(' likewise
- docs/oracle-answer-cache-plan.md:77 'so `dotnet --version` fails there by design and every corpus answer is'
- $BORZOI_CORPUS/src/Compiler/Driver/FxResolver.fs:184 on failure it keeps every SDK with a dotnet.runtimeconfig.json, sorts by name and takes the last
- crates/sema/tests/all/fcs_dump_sdk_resolution.rs:15 'fails there and FCS warns (FS3384). That warning is the observable'
- origin/parked/fcs-dump-refuses-unresolved-sdk (head dce5598ca) and refs/reviews/claude/fcs-dump-refuses-unresolved-sdk/1..3

## 3. file-batch refuses a reference rewritten since it first read it

Issue: [1453](https://github.com/WoofWare/borzoi/issues/1453). Size S. Value: wrong answer contrived.

**Claim.** A resident `fcs-dump file-batch` child refuses, naming the path, any request whose `refs` includes a file holding other bytes than when this child first read it through a request's `refs`. Covered: exactly the paths in the request's `refs` field, keyed by full path, whatever their suffix. Not covered, and stated as a precondition in the module doc: assemblies reached only through script resolution, files beside a reference, and a file changed during a request.

**First test.** In crates/lsp/tests/all/fcs_dump_request_lines.rs, modelled on a_real_projects_reference_rewritten_in_place_is_read in crates/lsp/tests/all/xml_doc_source_diff/oracle_history.rs. One resident file-batch child, A.fs = `module A\nlet z = FSharp.Compiler.Text.Range.Zero\n`, and <dir>/Lib.dll a copy of FSharp.Compiler.Service.dll, with <dir> absolute. Ask {kind: check-diagnostics, path: A.fs, refs: [<dir>/Lib.dll]} and expect no errors. Overwrite Lib.dll with FSharp.Core.dll, restore its modification time, and ask again with the same spelling. Today that second answer is expected to be the stale one with no error, as the issue's reproduction reports (not rerun); a fresh child reports FS0039. Wanted: a BatchError in the new refusal's own words, naming the path. Then ask with the absolute second spelling <dir>/./Lib.dll and want the same refusal. Also assert that a later request with other refs is still answered by the same child.

**Files.** `tools/fcs-dump/Program.fs`, `crates/lsp/tests/all/fcs_dump_request_lines.rs`

**Suites.** borzoi, borzoi-sema, borzoi-corpus-diff, borzoi-cst

**Note.** Only the same-spelling request is expected to be stale today. FCS keys its caches by the path as spelled (the comment on referenceDigests says so), so <dir>/./Lib.dll is probably read fresh and answered correctly today; it becomes a refusal because the claim keys by full path. Don't use a relative ./Lib.dll: file-batch already refuses any relative reference, and that refusal quotes the path, so it would pass without the fix. For the same reason match the new refusal's wording and not just the file name.

Refuse per request and don't poison the child. The regular-file check already runs first, so a FIFO is refused before hashing. assertFixtureReferencesUnchanged also refuses type providers: split that part out, because file-batch accepts them today and assembly_entities_diff may pass one. It also keys by the path as given. requestReferences is defined above the digest code, so one has to move; its doc comment says why extra statements must stay out of the batch loop. Measure the bytes hashed in a sema run, and add a stat stamp only if the cost matters. fcs-dump-legacy has its own file-batch without even the assembly check and stays outside the claim. Don't lift commit 11efa07c5.

**What the first reader found on 1453.** file-batch checks only that each `refs` entry is a regular file holding an assembly. It never compares the bytes with those the child read earlier, and keeps one warm FSharpChecker for its whole life. The project oracles already refuse a changed reference by content digest, so the same check can be applied to the references a file-batch request names, without the recording of everything FCS opens that failed to converge. Root cause: tools/fcs-dump/Program.fs::requestReferences validates each reference but does not hold it to the digest it had when the child first read it. assertFixtureReferencesUnchanged does that, but is called only from checkProjectNowWith. FCS caches imports by path and timestamp, or by path alone for framework-shaped paths, so it answers from the old bytes. Refuse per request and do not poison the child: later requests that do not name the path must still work, which removes the issue's question about replacing poisoned pool children. The regular-file check already runs first, so a FIFO is refused before hashing. Split the type-provider refusal out of assertFixtureReferencesUnchanged: adding it to file-batch would change what that op accepts, and the package-cache test (crates/sema/tests/all/assembly_entities_diff.rs:407) may pass type providers. requestReferences is defined above the digest code, so one has to move. Its doc comment explains why extra statements must stay out of the batch loop. The issue's 400 GB figure is, I think, for re-hashing every assembly FCS reads, not only `refs`; measure the bytes hashed in a sema run, and only add a stat stamp if the cost matters. tools/fcs-dump-legacy/Program.fs has its own file-batch without even the assembly check (line 1374, extraRefArgsOf); I left it out of the claim. Do not lift commit 11efa07c5: it is mixed with the inline-source work and records by suffix. Expect a small textual conflict with the oracle sandbox stream if it edits Program.fs.
- tools/fcs-dump/Program.fs:6931: requestReferences only calls requireAssemblyReference on each ref
- tools/fcs-dump/Program.fs:10243: let refs = requestReferences request.Refs (fileBatchCore, no digest)
- tools/fcs-dump/Program.fs:7035: assertFixtureReferencesUnchanged, SHA-256 per path
- tools/fcs-dump/Program.fs:7143: its only call, in checkProjectNowWith
- crates/lsp/tests/all/project_check_records.rs:393: a_fixture_reference_rewritten_in_place_is_refused (project oracles only)

## 4. A refused graph compile leaves the earlier DLL alone

Issue: [1464](https://github.com/WoofWare/borzoi/issues/1464). Size S. Value: wrong answer contrived.

**Claim.** A graph `compile` request during which FCS was refused a file leaves the destination DLL exactly as it was, and is answered with a BatchError.

**First test.** In crates/sema/tests/all/referenced_oracle.rs, beside a_planted_cross_request_cache_is_caught. Compile a one-file library into a directory and keep the DLL's bytes. Rewrite the source, then compile again into the same directory on a child started with a new planted defect, for example BORZOI_FCS_DUMP_PLANT=compile-refusal, which adds one entry to fcsRefusals after checker.Compile returns. The answer must be a BatchError holding `refused a file`, and the DLL's bytes must be unchanged. With the plant and no fix, the answer is the same BatchError but the DLL is the new one (read from the code, not run).

**Files.** `tools/fcs-dump/Program.fs`, `crates/sema/tests/all/referenced_oracle.rs`

**Suites.** borzoi-sema, borzoi-corpus-diff

**Note.** Fail with fcsRefusal's message just before File.Move, and keep the check in writeAnswer, which also clears the checkers. No request is known to reach this without a planted refusal, so the test needs the plant. plantedReferencedCache fails on any plant name but its own, so parse both plants in one place.

**What the first reader found on 1464.** respondGraphCompile still moves the DLL into place before writeAnswer asks fcsRefusal, so a compile refused only there has already replaced the earlier DLL. The code's own comment promises the opposite. I found no request that reaches this without a planted refusal. Root cause: tools/fcs-dump/Program.fs::respondGraphCompile publishes the staged DLL without asking fcsRefusal; only writeAnswer asks, after the move. The fix is to fail with fcsRefusal's message just before File.Move and to keep the check in writeAnswer, which also clears the checkers. I looked for an unplanted trigger in FCS's source. An AssemblyKeyFile attribute naming a FIFO makes the compile itself fail, so nothing is published. An XML doc `<include>` is read only with --doc, and the PDB checksum only with debug output, neither of which graphArgv passes. A FIFO given as a source or reference is refused before FCS runs. So the test needs the plant. plantedReferencedCache fails on any plant name but its own, so both plants must be parsed in one place.
- tools/fcs-dump/Program.fs:8084 `File.Move(dll, final, true)`
- tools/fcs-dump/Program.fs:413 `match fcsRefusal () with` (in writeAnswer, after the response is built)
- tools/fcs-dump/Program.fs:8010 `let private respondGraphCompile (checker: FSharpChecker) (root: JsonElement) =`, whose body says `so a refused compile never replaces an earlier good DLL`
- tools/fcs-dump/Program.fs:6890 `fcsRefusals.Add ex.Message` (a refusal FCS may swallow and go on from)

## 5. Namespaces are compared with FCS segment by segment

Issue: [1380](https://github.com/WoofWare/borzoi/issues/1380). Size M. Value: test gap.

**Claim.** For every entity and extension member that fcs-dump's `assembly-entities` and `referenced` answers list, the decoder's namespace segments equal the segments of FCS's own compilation path, compared as lists. fcs-dump fails loudly if it cannot reach that path, and never splits on a dot.

**First test.** A pure Rust test that stays, in sema's test binary beside hold_to_fcs_view (crates/sema/tests/all/common/referenced.rs). Give hold_to_fcs_view, or the comparison taken out of it, one decoded entity row at [N, a, b] and one FCS entity whose segments are [N, a.b], and require a failure. Do the same for an extension row through pickle_extension_failures in assembly_entities_diff.rs. Neither can be written today: FcsEntity and FcsExtensionMember hold only a joined string, and joined the two are equal. Then confirm it through FCS with the existing cell `namespace_quoted_segment_with_dot` in referenced_oracle.rs (namespace N.``a.b`` holding `type T = int`): plant a decoder fault in existence.rs::pickled_rows that splits each namespace fragment's logical name on the dot, see the cell fail, and restore the file. FCS's segments should be [N, a.b]; that is inferred from CompilationPath (TypedTree.fs:581) and not run.

**Files.** `tools/fcs-dump/Program.fs`, `crates/oracle-harness/src/assembly_entities.rs`, `crates/sema/tests/all/common/referenced.rs`, `crates/sema/tests/all/assembly_entities_diff.rs`

**Suites.** borzoi-sema, borzoi-oracle-harness

**Note.** The decoder is right today, so the existing cell passes before and after the change: that is expected and is not a reason to skip. The red states are the pure tests and the planted fault, and on main the cell still passes with the fault planted. The plant goes in product code (crates/assembly/src/existence.rs), so check that it is gone before you commit.

FCS rejects a dot in a namespace name with FS883 except when compiling FSharp.Core, so no compiled DLL can hold the quoted-dot shape. The issue's `graded in both` can only be met in the `referenced` op; say so in the commit. FSharpEntity's inner `entity` is internal, so read it by reflection as rawSignatureOf does. CompilationPath also lists enclosing modules: keep only the leading entries whose kind is Namespace. FcsEntity uses deny_unknown_fields, so both sides change together. FcsExtensionMember needs the segments too, for `place` in assembly_entities_diff.rs, which has three more joined comparisons in the same file.

**What the first reader found on 1380.** Both comparisons with FCS still join our namespace segments with a dot, and fcs-dump still emits only the dotted string, so a decoder that split or merged segments would pass. One part of the issue is out of date: a quoted-dot producer is already in the `referenced` inventory, though it too is compared dotted. Root cause: tools/fcs-dump/Program.fs::collectAssemblyEntityRows reads only the public `FSharpEntity.Namespace`, one dotted string, so `FcsEntity::namespace` carries no segments and crates/sema/tests/all/common/referenced.rs::hold_to_fcs_view has to join ours before comparing. FCS rejects a dot in a namespace, module or type name with FS883 (CheckDeclarations.fs:393, `CheckNamespaceModuleOrTypeName`), except when compiling FSharp.Core. So no compiled DLL can hold the quoted-dot shape, and the issue's 'graded in both' can only be met in the `referenced` op, whose producer is read from source with errors. For DLLs, the segment comparison alone is the gain. FSharpEntity's inner `entity` is internal, so read it by reflection as `rawSignatureOf` (Program.fs:7517) does. `CompilationPath` also lists enclosing modules, so keep only the leading entries whose kind is Namespace. `FcsEntity` uses `deny_unknown_fields`, so both sides change together. FcsExtensionMember needs the segments too, for `place` in assembly_entities_diff.rs:176.
- crates/sema/tests/all/common/referenced.rs:278 `namespace: r.namespace.join("."),`
- crates/sema/tests/all/assembly_entities_diff.rs:90 `r.namespace.join("."),`
- tools/fcs-dump/Program.fs:9631 `read "Namespace" (fun () -> Option.defaultValue "" e.Namespace)`
- crates/sema/tests/all/referenced_oracle.rs:76 `"namespace_quoted_segment_with_dot"`, source namespace N.``a.b``
- crates/sema/tests/manifests/referenced_oracle.txt: `namespace_quoted_segment_with_dot found entities=3 ... [FCS: FS883]`
