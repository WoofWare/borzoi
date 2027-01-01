# #2279: the plan, version 4 (round 1)

- Branch `claude/csharp-references-plan-b-2279`, commit `f3bcd02`, one
  commit on `origin/main` (`1375e0e`):
  `docs/csharp-references-from-msbuild-plan.md`.
- **Verdict: all three findings are in the plan, and the first two are also
  rows of `csharp-question`'s differential** (`f03cd2a`, whose report gives
  the numbers).

## The three findings

**P1, a source generated once (a C# target `BeforeTargets="CoreCompile"`
that writes `Generated.cs` once).**
- You asked me to consider both rules at once and to count what each costs.
  I measured on the corpus F# projects that build offline here (6 of 24):
  - **No non-SDK target anywhere in the build:** declines 6 of 6.
    Nerdbank.GitVersioning's targets run in every project before its
    compile.
  - **No file changed in the tree during the question:** declines 0 of 6.
- The plan takes the tree rule as clause 4: no file in a project's
  directory, outside `bin` and `obj`, may be made or changed while the
  question runs. It keeps the target rule, but only for the entry's targets
  from its `CoreCompile` on (clause 2), which costs 0 of 6.
- **Cost:** a pre- or post-build command that writes into its own project's
  directory declines every question. Whether to exempt such files is in
  "Not decided here".
- **Rows:** `GeneratedOnceInLib` and `Plain/GeneratingImportWithOldTime`.
  Without clause 4, the import row answers and then declines on the next
  question, so the test fails.

**P1, staleness of `.cs` files.**
- Step 4 (freshness) now watches every C# source of the projects an answer
  is for, with creation and deletion included. It says that
  `State::apply_watched_changes`'s handling of `.cs` stays, and so does its
  test in `csharp_ref_assembly_env_e2e`.
- **Row:** after every answer the differential adds `Lib/Edited.cs` and asks
  again. Every answering row declines then.

**P2, deleting the helper's folders.**
- Step 5 deletes them last, in one change with `flake.nix` (line 423 builds
  from `tools/csharp-sidecar`) and `build.rs`.
- It says that the step needs the user's permission to edit `ci.yml`
  (`test-sidecar`, 1447–1484). Without that permission the folders stay.

## The order, as you set it

1. The question, as tests (`csharp-question`).
2. This plan.
3. The server asks the question, and `corpus-diff` reads C# references that
   way. The logger gets its bundling here. The helper stays, unused.
4. Freshness.
5. The helper's deletion.

The `csharp-delete` inventory is in the plan as "What step 5 deletes, and
what it would no longer check": the server files, the tests and what each
checks now, and the `ci.yml` and `detect-changes.sh` lines. I re-checked
each line number against `1375e0e`. I've dropped `csharp-delete` from my
list, as you asked.

## Other changes in the plan

- "The question" gives the new command: `IsCrossTargetingBuild` and
  `MSBuildBinPath`, no environment variable, and the path as given.
- It gives the four clauses and why each is there.
- `MSBUILDLOGTASKINPUTS` is gone from "Not claimed".
- "What step 1 measured" has the new counts: 844 rows, no wrong answer, and
  each clause shown needed by its undo.
- It notes the 2 s slack: a question asked straight after an edit declines,
  and it is asked again later.

## Round 2: waiting for the count

The count that decides clause 4 is in `csharp-question`'s report
(`claude/cloud-report/csharp-question`, `6b15167`). The closed rule would
decline every build I can reach: 6 of 6 measured and 25 of 25 static, all
because of Nerdbank.GitVersioning. So I haven't built it. Whatever rule the
design review chooses goes into clause 4 here.

Queued for the text once the rule is settled:
- **P2 (185–188):** `a_cs_edit_and_its_event_rebuild_only_the_env_with_a_csharp_edge`
  becomes: build first, edit, see the reference go unread, build again, see
  it come back.
- **P2 (243–247):** add the logger's folder (`tools/build-question-logger`)
  to the LSP's filter in `tools/ci/detect-changes.sh` and to that script's
  own tests. This belongs on the question's branch, where the logger lives.

## Stopping here

As you said, the server's part doesn't begin until the question and this
plan have landed.
